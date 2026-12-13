//! Reconnect: restore handshake/subscriptions/reads, never resend writes of unknown outcome.

mod support;

use std::time::Duration;

use meerkat_client::{
    Backoff, Client, ClientError, ClientEvent, ClientOptions, ConnectionState, EventStream,
    NotSentReason, Outcome, UnknownReason,
};
use meerkat_protocol::view::{
    ClientOperation, ClientReplyPayload, GlobalResource, HostIdentity, Provider, ResourceKey,
    SessionAddress, SessionSourceFilter, SubmitMode, SubscriptionOperation, SubscriptionReady,
};
use support::{FakeHost, FromClient, Network, WAIT, identity};

fn options() -> ClientOptions {
    ClientOptions {
        request_timeout: Duration::from_secs(2),
        reconnect: Backoff {
            initial: Duration::from_millis(30),
            max: Duration::from_millis(120),
        },
        ..ClientOptions::default()
    }
}

fn send_text(text: &str) -> ClientOperation {
    ClientOperation::SubmitInput {
        session: SessionAddress::new(Provider::Claude, "s1").unwrap(),
        text: text.into(),
        attachments: vec![],
        mode: SubmitMode::Send,
    }
}

fn read_snapshot() -> ClientOperation {
    ClientOperation::ReadSnapshot {
        cursor: None,
        limit: 10,
        source_filter: Default::default(),
    }
}

async fn next_event(events: &mut EventStream) -> ClientEvent {
    tokio::time::timeout(WAIT, events.recv())
        .await
        .expect("event in time")
        .expect("event stream open")
}

/// Answers a subscribe and one read; panics on anything else.
async fn serve_watch(host: &mut FakeHost, id: &HostIdentity, revision: u64) {
    serve_filtered_watch(host, id, revision, SessionSourceFilter::default()).await;
}

async fn serve_filtered_watch(
    host: &mut FakeHost,
    id: &HostIdentity,
    revision: u64,
    filter: SessionSourceFilter,
) {
    let request = host.recv_request().await;
    let ClientOperation::Subscriptions(SubscriptionOperation::Subscribe {
        subscription_id,
        source_filter,
        ..
    }) = request.operation
    else {
        panic!("expected subscribe, got {:?}", request.operation);
    };
    assert_eq!(source_filter, filter);
    host.reply(
        id,
        &request.id,
        ClientReplyPayload::Subscription(Box::new(SubscriptionReady {
            identity: id.clone(),
            subscription_id,
            revision: 1,
        })),
    )
    .await;
    let read = host.recv_request().await;
    assert_eq!(
        read.operation,
        ClientOperation::ReadSnapshot {
            cursor: None,
            limit: 10,
            source_filter: filter,
        },
    );
    host.ack(id, &read.id, revision).await;
}

fn root() -> ResourceKey {
    ResourceKey::Global(GlobalResource::Root)
}

fn cached_revision(client: &Client) -> Option<u64> {
    match &*client.cached(&root())?.payload {
        ClientReplyPayload::Acknowledged(ack) => ack.revision,
        _ => None,
    }
}

#[tokio::test]
async fn disconnect_after_execution_does_not_resend() {
    let net = Network::default();
    let id = identity("h1", "e1");
    let mut first = net.host(64 * 1024);
    let served = id.clone();
    let first_host = tokio::spawn(async move {
        first.handshake(&served).await;
        serve_watch(&mut first, &served, 10).await;
        // The Host executes the write, then the connection drops before the reply.
        let write = first.recv_request().await;
        drop(first);
        write
    });
    let client = Client::connect_with(net.connector(), options())
        .await
        .unwrap();
    let mut events = client.take_events().unwrap();
    assert!(matches!(
        next_event(&mut events).await,
        ClientEvent::Connected { .. }
    ));
    client.watch(vec![(root(), read_snapshot())]).await.unwrap();
    assert!(matches!(
        next_event(&mut events).await,
        ClientEvent::Changed(_)
    ));

    let mut second = net.host(64 * 1024);
    let error = client.request(send_text("run tests")).await.unwrap_err();
    let write = first_host.await.unwrap();
    let ClientError::OutcomeUnknown {
        request_id,
        epoch,
        reason: UnknownReason::Disconnected,
    } = error
    else {
        panic!("expected OutcomeUnknown, got {error:?}");
    };
    assert_eq!(request_id, write.id);
    assert_eq!(epoch, id.epoch);

    let ClientEvent::Disconnected { pending, .. } = next_event(&mut events).await else {
        panic!("expected Disconnected");
    };
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, write.id);
    assert!(pending[0].write);
    assert_eq!(pending[0].outcome, Outcome::OutcomeUnknown);

    // The reconnect restores handshake, subscription and read — and nothing else.
    second.handshake(&id).await;
    serve_watch(&mut second, &id, 20).await;
    let ClientEvent::Connected { restarted, .. } = next_event(&mut events).await else {
        panic!("expected Connected");
    };
    assert!(!restarted);
    assert!(matches!(
        next_event(&mut events).await,
        ClientEvent::Changed(_)
    ));
    assert_eq!(cached_revision(&client), Some(20));
    match second.try_recv(Duration::from_millis(300)).await {
        None => {}
        Some(FromClient::DesktopRequest(request)) => {
            assert_ne!(request.id, write.id, "write of unknown outcome was resent");
            panic!("unexpected request after reconnect: {request:?}");
        }
        Some(other) => panic!("unexpected message after reconnect: {other:?}"),
    }
}

#[tokio::test]
async fn epoch_change_invalidates_pending_writes() {
    let net = Network::default();
    let old = identity("h1", "e1");
    let new = identity("h1", "e2");
    let mut first = net.host(64 * 1024);
    let served = old.clone();
    let first_host = tokio::spawn(async move {
        first.handshake(&served).await;
        let write = first.recv_request().await;
        drop(first);
        write
    });
    let client = Client::connect_with(net.connector(), options())
        .await
        .unwrap();
    let mut events = client.take_events().unwrap();
    next_event(&mut events).await;
    let mut second = net.host(64 * 1024);
    let error = client.request(send_text("deploy")).await.unwrap_err();
    first_host.await.unwrap();
    assert!(
        matches!(&error, ClientError::OutcomeUnknown { epoch, .. } if epoch == &old.epoch),
        "{error:?}"
    );
    assert!(matches!(
        next_event(&mut events).await,
        ClientEvent::Disconnected { .. }
    ));

    second.handshake(&new).await;
    let ClientEvent::Connected {
        restarted, welcome, ..
    } = next_event(&mut events).await
    else {
        panic!("expected Connected");
    };
    assert!(restarted, "a new epoch means the Host restarted");
    assert_eq!(welcome.identity.epoch, new.epoch);

    // A write composed against the old run is refused locally and never reaches the Host.
    let stale = client
        .request_for(&old.epoch, send_text("deploy"))
        .await
        .unwrap_err();
    let ClientError::NotSent {
        reason: NotSentReason::EpochChanged { expected, current },
    } = stale
    else {
        panic!("expected EpochChanged, got {stale:?}");
    };
    assert_eq!((expected, current), (old.epoch.clone(), new.epoch.clone()));
    assert!(second.try_recv(Duration::from_millis(200)).await.is_none());

    // A write explicitly made against the new run carries the new epoch.
    let served = new.clone();
    let reply = tokio::spawn(async move {
        let request = second.recv_request().await;
        second.ack(&served, &request.id, 1).await;
        request
    });
    client
        .request_for(&new.epoch, send_text("deploy"))
        .await
        .unwrap();
    assert_eq!(reply.await.unwrap().epoch, Some(new.epoch));
}

#[tokio::test]
async fn disconnected_cache_is_stale_and_read_only() {
    let net = Network::default();
    let id = identity("h1", "e1");
    let mut first = net.host(64 * 1024);
    let served = id.clone();
    let first_host = tokio::spawn(async move {
        first.handshake(&served).await;
        serve_watch(&mut first, &served, 10).await;
        first
    });
    let client = Client::connect_with(
        net.connector(),
        ClientOptions {
            reconnect: Backoff {
                initial: Duration::from_millis(300),
                max: Duration::from_millis(300),
            },
            ..options()
        },
    )
    .await
    .unwrap();
    let mut events = client.take_events().unwrap();
    next_event(&mut events).await;
    client.watch(vec![(root(), read_snapshot())]).await.unwrap();
    next_event(&mut events).await;
    assert!(!client.cached(&root()).unwrap().stale);

    drop(first_host.await.unwrap());
    assert!(matches!(
        next_event(&mut events).await,
        ClientEvent::Disconnected { .. }
    ));
    assert_eq!(client.state(), ConnectionState::Reconnecting);
    let cached = client.cached(&root()).unwrap();
    assert!(cached.stale, "disconnected cache is marked stale");
    assert_eq!(cached_revision(&client), Some(10), "but still readable");
    let refused = client.request(send_text("x")).await.unwrap_err();
    assert!(
        matches!(
            refused,
            ClientError::NotSent {
                reason: NotSentReason::Disconnected
            }
        ),
        "{refused:?}"
    );

    let filter = SessionSourceFilter {
        hide_codex_official: true,
        ..Default::default()
    };
    client.set_session_source_filter(filter);
    assert!(
        client.cached(&root()).is_none(),
        "the cache used the previous filter"
    );
    let mut second = net.host(64 * 1024);
    second.handshake(&id).await;
    serve_filtered_watch(&mut second, &id, 11, filter).await;
    assert!(matches!(
        next_event(&mut events).await,
        ClientEvent::Connected { .. }
    ));
    assert!(matches!(
        next_event(&mut events).await,
        ClientEvent::Changed(_)
    ));
    assert_eq!(client.state(), ConnectionState::Connected);
    assert!(!client.cached(&root()).unwrap().stale);
    assert_eq!(cached_revision(&client), Some(11));
}

#[tokio::test]
async fn reconnect_backoff_waits_on_deadline() {
    let net = Network::default();
    let id = identity("h1", "e1");
    let mut first = net.host(64 * 1024);
    let served = id.clone();
    let first_host = tokio::spawn(async move {
        first.handshake(&served).await;
        first
    });
    let client = Client::connect_with(
        net.connector(),
        ClientOptions {
            reconnect: Backoff {
                initial: Duration::from_millis(50),
                max: Duration::from_millis(200),
            },
            ..options()
        },
    )
    .await
    .unwrap();
    let mut events = client.take_events().unwrap();
    next_event(&mut events).await;
    drop(first_host.await.unwrap());
    next_event(&mut events).await;
    tokio::time::sleep(Duration::from_millis(900)).await;
    let attempts = net.attempts.lock().unwrap().clone();
    // Attempt 0 is the initial connection; the rest are reconnects with no Host up.
    let retries = &attempts[1..];
    assert!(
        (3..=8).contains(&retries.len()),
        "{} reconnect attempts in 900ms",
        retries.len()
    );
    for pair in retries.windows(2) {
        assert!(
            pair[1] - pair[0] >= Duration::from_millis(45),
            "{attempts:?}"
        );
    }
    assert!(retries[retries.len() - 1] - retries[retries.len() - 2] >= Duration::from_millis(180));

    let mut second = net.host(64 * 1024);
    second.handshake(&id).await;
    assert!(matches!(
        next_event(&mut events).await,
        ClientEvent::Connected { .. }
    ));
}

#[tokio::test]
async fn host_change_on_reconnect_is_incompatible() {
    let net = Network::default();
    let mut first = net.host(64 * 1024);
    let first_host = tokio::spawn(async move {
        first.handshake(&identity("h1", "e1")).await;
        first
    });
    let client = Client::connect_with(net.connector(), options())
        .await
        .unwrap();
    let mut events = client.take_events().unwrap();
    next_event(&mut events).await;
    let mut second = net.host(64 * 1024);
    drop(first_host.await.unwrap());
    next_event(&mut events).await;
    second.handshake(&identity("h2", "e1")).await;
    assert!(matches!(
        next_event(&mut events).await,
        ClientEvent::Incompatible { .. }
    ));
    assert_eq!(client.state(), ConnectionState::Incompatible);
    let attempts = net.attempt_count();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        net.attempt_count(),
        attempts,
        "no reconnect after Incompatible"
    );
    let refused = client.request(read_snapshot()).await.unwrap_err();
    assert!(matches!(
        refused,
        ClientError::NotSent {
            reason: NotSentReason::Incompatible
        }
    ));
}
