//! Handshake, request correlation, failure classification, backpressure and read model,
//! against a scripted fake Host.

mod support;

use std::time::Duration;

use meerkat_client::{
    Client, ClientError, ClientEvent, ClientOptions, NotSentReason, UnknownReason,
};
use meerkat_protocol::v1 as pb;
use meerkat_protocol::view::{
    ClientOperation, ClientReplyPayload, GlobalResource, ObservationOperation, OperationFailure,
    Provider, ResourceChange, ResourceChanges, ResourceKey, SessionAddress, SubmitMode,
    SubscriptionInvalidated, SubscriptionOperation, SubscriptionReady,
};
use support::{FakeHost, FromHost, Network, WAIT, identity};

fn options() -> ClientOptions {
    ClientOptions {
        request_timeout: Duration::from_secs(2),
        ..ClientOptions::default()
    }
}

fn read_snapshot() -> ClientOperation {
    ClientOperation::ReadSnapshot {
        cursor: None,
        limit: 10,
        source_filter: Default::default(),
    }
}

fn read_attention() -> ClientOperation {
    ClientOperation::Observe(ObservationOperation::ReadAttention {
        cursor: None,
        limit: 10,
        include_handled: false,
        source_filter: Default::default(),
    })
}

fn send_text(text: &str) -> ClientOperation {
    ClientOperation::SubmitInput {
        session: SessionAddress::new(Provider::Claude, "s1").unwrap(),
        text: text.into(),
        attachments: vec![],
        mode: SubmitMode::Send,
    }
}

fn acked_revision(payload: &ClientReplyPayload) -> Option<u64> {
    match payload {
        ClientReplyPayload::Acknowledged(ack) => ack.revision,
        _ => None,
    }
}

async fn connect(net: &Network, options: ClientOptions) -> Client {
    Client::connect_with(net.connector(), options)
        .await
        .unwrap()
}

async fn next_event(events: &mut meerkat_client::EventStream) -> ClientEvent {
    tokio::time::timeout(WAIT, events.recv())
        .await
        .expect("event in time")
        .expect("event stream open")
}

#[cfg(not(any(unix, windows)))]
#[tokio::test]
async fn local_endpoint_is_unsupported_on_other_platforms() {
    use meerkat_client::Endpoint;
    use meerkat_service_manager::{InstancePaths, InstanceSpec};
    let dir = tempfile::tempdir().unwrap();
    let paths = InstancePaths::resolve_in(
        &InstanceSpec {
            config_dir: dir.path().join("config"),
            is_default: false,
        },
        &dir.path().join("run"),
    )
    .unwrap();
    let result = Client::connect(Endpoint::Local(paths), options()).await;
    assert!(matches!(result, Err(ClientError::Unsupported(_))));
}

#[cfg(unix)]
#[tokio::test]
async fn local_endpoint_connects_over_unix_socket() {
    use meerkat_client::Endpoint;
    use meerkat_protocol::ipc::{read_frame, write_frame};
    use meerkat_protocol::{decode_frame, encode_frame};
    use meerkat_service_manager::{InstancePaths, InstanceSpec};
    use prost::Message as _;
    use support::FromClient;

    let dir = tempfile::tempdir().unwrap();
    let paths = InstancePaths::resolve_in(
        &InstanceSpec {
            config_dir: dir.path().join("config"),
            is_default: false,
        },
        &dir.path().join("run"),
    )
    .unwrap();
    let listener = tokio::net::UnixListener::bind(&paths.endpoint).unwrap();
    let host = identity("h1", "e1");
    let served = host.clone();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let bytes = read_frame(&mut stream).await.unwrap();
        let message = pb::ClientMessage::decode(decode_frame(&bytes).unwrap().as_slice()).unwrap();
        let Some(FromClient::ServiceHello(hello)) = message.kind else {
            panic!("expected hello");
        };
        let welcome = pb::HostMessage {
            kind: Some(FromHost::ServiceWelcome(pb::ServiceWelcome {
                managed_connection: None,
                host_name: None,
                relay_qad: None,
                request_id: hello.request_id,
                identity: Some(served.into()),
                profile: hello.profile,
                role: pb::DeviceRole::Owner as i32,
                capabilities: Some(pb::ServiceCapabilities {
                    github: true,
                    github_icon_refresh: true,
                    host_metrics: true,
                    desktop: true,
                    management: true,
                }),
            })),
        };
        write_frame(&mut stream, &encode_frame(&welcome))
            .await
            .unwrap();
        // Keep the connection open until the client goes away.
        let _ = read_frame(&mut stream).await;
    });
    let client = Client::connect(Endpoint::Local(paths), options())
        .await
        .unwrap();
    assert_eq!(client.welcome().unwrap().identity, host);
}

#[tokio::test]
async fn handshake_reports_identity_role_and_capabilities() {
    let net = Network::default();
    let mut host = net.host(64 * 1024);
    let id = identity("h1", "e1");
    let served = id.clone();
    let server = tokio::spawn(async move {
        let hello = host.handshake(&served).await;
        (host, hello)
    });
    let client = connect(&net, options()).await;
    let (_host, hello) = server.await.unwrap();
    assert_eq!(
        hello.protocol_revision,
        meerkat_protocol::view::ProtocolRevision::CURRENT.0
    );
    assert_eq!(hello.profile, pb::ClientProfile::Desktop as i32);
    let mut events = client.take_events().unwrap();
    let ClientEvent::Connected {
        welcome,
        machine,
        restarted,
    } = next_event(&mut events).await
    else {
        panic!("expected Connected");
    };
    assert!(!restarted);
    assert_eq!(machine, None, "local IPC is this computer");
    assert_eq!(welcome.identity, id);
    assert!(welcome.capabilities.management);
    assert!(client.take_events().is_none(), "single event consumer");
}

#[tokio::test]
async fn revision_mismatch_is_incompatible() {
    let net = Network::default();
    let mut host = net.host(64 * 1024);
    tokio::spawn(async move {
        let mut wire: pb::HostIdentity = identity("h1", "e1").into();
        wire.protocol_revision = 2;
        host.handshake_with(wire).await;
        host
    });
    let result = Client::connect_with(net.connector(), options()).await;
    assert!(
        matches!(result, Err(ClientError::Incompatible(_))),
        "{result:?}"
    );
}

#[tokio::test]
async fn client_surfaces_revision_mismatch_with_host_identity() {
    let net = Network::default();
    let mut host = net.host(64 * 1024);
    tokio::spawn(async move {
        let _ = host.recv().await;
        let mut wire: pb::HostIdentity = identity("h1", "e1").into();
        wire.protocol_revision = 7;
        wire.service_version = "0.7.0".into();
        host.send(FromHost::Error(pb::ConnectionError {
            code: "revision_mismatch".into(),
            identity: Some(wire),
        }))
        .await;
        host
    });
    let result = Client::connect_with(net.connector(), options()).await;
    match result {
        Err(error @ ClientError::RevisionMismatch { .. }) => {
            assert!(error.is_incompatible());
            let ClientError::RevisionMismatch {
                host_revision,
                host_version,
            } = &error
            else {
                unreachable!()
            };
            assert_eq!((*host_revision, host_version.as_str()), (7, "0.7.0"));
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn concurrent_requests_match_out_of_order_replies() {
    let net = Network::default();
    let mut host = net.host(64 * 1024);
    let id = identity("h1", "e1");
    let served = id.clone();
    let server = tokio::spawn(async move {
        host.handshake(&served).await;
        let mut ids = Vec::new();
        for _ in 0..3 {
            ids.push(host.recv_request().await.id);
        }
        // Reply in reverse order; each reply's revision encodes which request it answers.
        for (index, request_id) in ids.iter().enumerate().rev() {
            host.ack(&served, request_id, index as u64).await;
        }
        (host, ids)
    });
    let client = connect(&net, options()).await;
    let (a, b, c) = tokio::join!(
        client.request(read_snapshot()),
        async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            client.request(read_attention()).await
        },
        async {
            tokio::time::sleep(Duration::from_millis(40)).await;
            client.request(read_snapshot()).await
        },
    );
    let (_host, ids) = server.await.unwrap();
    let (a, b, c) = (a.unwrap(), b.unwrap(), c.unwrap());
    assert_eq!(
        (a.id.as_str(), acked_revision(&a.payload)),
        (ids[0].as_str(), Some(0))
    );
    assert_eq!(
        (b.id.as_str(), acked_revision(&b.payload)),
        (ids[1].as_str(), Some(1))
    );
    assert_eq!(
        (c.id.as_str(), acked_revision(&c.payload)),
        (ids[2].as_str(), Some(2))
    );
    let unique: std::collections::HashSet<_> = ids.iter().collect();
    assert_eq!(unique.len(), 3);
}

#[tokio::test]
async fn writes_carry_the_connection_epoch() {
    let net = Network::default();
    let mut host = net.host(64 * 1024);
    let id = identity("h1", "e1");
    let served = id.clone();
    let server = tokio::spawn(async move {
        host.handshake(&served).await;
        let request = host.recv_request().await;
        host.ack(&served, &request.id, 1).await;
        request
    });
    let client = connect(&net, options()).await;
    client.request(send_text("hi")).await.unwrap();
    let request = server.await.unwrap();
    assert_eq!(request.epoch, Some(id.epoch));
}

#[tokio::test]
async fn failure_reply_is_definite() {
    let net = Network::default();
    let mut host = net.host(64 * 1024);
    let id = identity("h1", "e1");
    let served = id.clone();
    tokio::spawn(async move {
        host.handshake(&served).await;
        let request = host.recv_request().await;
        host.reply(
            &served,
            &request.id,
            ClientReplyPayload::Failure(Box::new(OperationFailure {
                code: "session_busy".into(),
                message: "busy".into(),
            })),
        )
        .await;
        host
    });
    let client = connect(&net, options()).await;
    let error = client.request(send_text("hi")).await.unwrap_err();
    let ClientError::Failed { failure, .. } = error else {
        panic!("expected Failed, got {error:?}");
    };
    assert_eq!(failure.code, "session_busy");
}

#[tokio::test]
async fn failure_before_write_is_not_sent() {
    let net = Network::default();
    let mut host = net.host(64 * 1024);
    let id = identity("h1", "e1");
    let served = id.clone();
    let server = tokio::spawn(async move {
        host.handshake(&served).await;
        host
    });
    let mut client_options = options();
    client_options.reconnect.initial = Duration::from_secs(60);
    let client = connect(&net, client_options).await;
    let mut events = client.take_events().unwrap();
    next_event(&mut events).await;
    drop(server.await.unwrap());
    let ClientEvent::Disconnected { pending, .. } = next_event(&mut events).await else {
        panic!("expected Disconnected");
    };
    assert!(pending.is_empty());
    let error = client.request(send_text("hi")).await.unwrap_err();
    assert!(
        matches!(
            error,
            ClientError::NotSent {
                reason: NotSentReason::Disconnected
            }
        ),
        "{error:?}"
    );
}

#[tokio::test]
async fn timeout_after_write_is_unknown_but_queued_timeout_is_not_sent() {
    let net = Network::default();
    // A pipe smaller than one large write: the first request's write blocks mid-frame,
    // so the second one never leaves the send queue.
    let mut host = net.host(256);
    let id = identity("h1", "e1");
    let served = id.clone();
    let server = tokio::spawn(async move {
        host.handshake(&served).await;
        host
    });
    let client = connect(
        &net,
        ClientOptions {
            request_timeout: Duration::from_millis(300),
            ..ClientOptions::default()
        },
    )
    .await;
    let _host = server.await.unwrap();
    let big = "x".repeat(16 * 1024);
    let (first, second) = tokio::join!(client.request(send_text(&big)), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        client.request(send_text("small")).await
    });
    let first = first.unwrap_err();
    assert!(
        matches!(
            &first,
            ClientError::OutcomeUnknown {
                reason: UnknownReason::Timeout,
                epoch,
                ..
            } if epoch == &id.epoch
        ),
        "{first:?}"
    );
    let second = second.unwrap_err();
    assert!(
        matches!(
            second,
            ClientError::NotSent {
                reason: NotSentReason::Timeout
            }
        ),
        "{second:?}"
    );
}

#[tokio::test]
async fn slow_transport_cannot_grow_unbounded() {
    let net = Network::default();
    let mut host = net.host(64);
    let id = identity("h1", "e1");
    let served = id.clone();
    let server = tokio::spawn(async move {
        host.handshake(&served).await;
        host // never reads again
    });
    let client = connect(
        &net,
        ClientOptions {
            request_timeout: Duration::from_millis(500),
            send_queue: 4,
            ..ClientOptions::default()
        },
    )
    .await;
    let _host = server.await.unwrap();
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..50 {
        let client = client.clone();
        tasks.spawn(async move { client.request(read_snapshot()).await });
    }
    let mut queue_full = 0;
    while let Some(result) = tasks.join_next().await {
        if let Err(ClientError::NotSent {
            reason: NotSentReason::SendQueueFull,
        }) = result.unwrap()
        {
            queue_full += 1;
        }
    }
    // Queue (4) + the frame blocked in the writer + what fits in a 64-byte pipe.
    assert!(queue_full >= 40, "only {queue_full} requests were refused");
}

/// Subscribes to Root + Attention and answers the first reads; returns the host and the
/// subscription ID.
async fn watched(
    net: &Network,
) -> (
    Client,
    meerkat_client::EventStream,
    FakeHost,
    meerkat_protocol::view::HostIdentity,
    String,
) {
    let mut host = net.host(64 * 1024);
    let id = identity("h1", "e1");
    let served = id.clone();
    let server = tokio::spawn(async move {
        host.handshake(&served).await;
        let subscription = serve_subscribe(&mut host, &served, 5).await;
        serve_reads(&mut host, &served, 2, 100).await;
        (host, subscription)
    });
    let client = connect(net, options()).await;
    let mut events = client.take_events().unwrap();
    assert!(matches!(
        next_event(&mut events).await,
        ClientEvent::Connected { .. }
    ));
    client
        .watch(vec![
            (ResourceKey::Global(GlobalResource::Root), read_snapshot()),
            (
                ResourceKey::Global(GlobalResource::Attention),
                read_attention(),
            ),
        ])
        .await
        .unwrap();
    let (host, subscription) = server.await.unwrap();
    let ClientEvent::Changed(keys) = next_event(&mut events).await else {
        panic!("expected Changed after first reads");
    };
    assert_eq!(keys.len(), 2);
    (client, events, host, id, subscription)
}

async fn serve_subscribe(
    host: &mut FakeHost,
    id: &meerkat_protocol::view::HostIdentity,
    revision: u64,
) -> String {
    let request = host.recv_request().await;
    let ClientOperation::Subscriptions(SubscriptionOperation::Subscribe {
        subscription_id,
        after,
        ..
    }) = request.operation
    else {
        panic!("expected subscribe, got {:?}", request.operation);
    };
    assert_eq!(after, None);
    host.reply(
        id,
        &request.id,
        ClientReplyPayload::Subscription(Box::new(SubscriptionReady {
            identity: id.clone(),
            subscription_id: subscription_id.clone(),
            revision,
        })),
    )
    .await;
    subscription_id
}

/// Answers `count` reads; Root reads get `revision`, Attention reads `revision + 1`.
async fn serve_reads(
    host: &mut FakeHost,
    id: &meerkat_protocol::view::HostIdentity,
    count: usize,
    revision: u64,
) -> Vec<ClientOperation> {
    let mut operations = Vec::new();
    for _ in 0..count {
        let request = host.recv_request().await;
        let revision = match request.operation {
            ClientOperation::ReadSnapshot { .. } => revision,
            _ => revision + 1,
        };
        host.ack(id, &request.id, revision).await;
        operations.push(request.operation);
    }
    operations
}

fn cached_revision(client: &Client, key: &ResourceKey) -> Option<u64> {
    acked_revision(&client.cached(key)?.payload)
}

#[tokio::test]
async fn same_revision_delta_rereads_changed_resource() {
    let net = Network::default();
    let (client, mut events, mut host, id, subscription) = watched(&net).await;
    let root = ResourceKey::Global(GlobalResource::Root);
    let attention = ResourceKey::Global(GlobalResource::Attention);
    assert_eq!(cached_revision(&client, &root), Some(100));
    assert_eq!(cached_revision(&client, &attention), Some(101));
    host.send(FromHost::ResourceChanges(
        ResourceChanges {
            identity: id.clone(),
            subscription_id: subscription.clone(),
            from_revision: 5,
            to_revision: 6,
            changes: vec![ResourceChange {
                key: root.clone(),
                revision: 6,
            }],
        }
        .into(),
    ))
    .await;
    let reads = serve_reads(&mut host, &id, 1, 200).await;
    assert!(matches!(reads[0], ClientOperation::ReadSnapshot { .. }));
    assert_eq!(
        next_event(&mut events).await,
        ClientEvent::Changed(vec![root.clone()])
    );
    assert_eq!(cached_revision(&client, &root), Some(200));
    assert_eq!(cached_revision(&client, &attention), Some(101));
    assert!(!client.cached(&root).unwrap().stale);
    assert!(
        host.try_recv(Duration::from_millis(200)).await.is_none(),
        "no extra reads for unchanged resources"
    );
}

/// A change being read again is no trouble reading: the cache is not stale meanwhile, nor
/// when a further change arrives while the read is out (it is simply read again).
#[tokio::test]
async fn a_change_being_reread_does_not_mark_the_cache_stale() {
    let net = Network::default();
    let (client, mut events, mut host, id, subscription) = watched(&net).await;
    let root = ResourceKey::Global(GlobalResource::Root);
    let change = |from: u64| {
        FromHost::ResourceChanges(
            ResourceChanges {
                identity: id.clone(),
                subscription_id: subscription.clone(),
                from_revision: from,
                to_revision: from + 1,
                changes: vec![ResourceChange {
                    key: root.clone(),
                    revision: from + 1,
                }],
            }
            .into(),
        )
    };
    host.send(change(5)).await;
    let first = host.recv_request().await;
    assert_eq!(cached_revision(&client, &root), Some(100));
    assert!(
        !client.cached(&root).unwrap().stale,
        "while the read is out"
    );

    host.send(change(6)).await;
    host.ack(&id, &first.id, 200).await;
    assert_eq!(
        next_event(&mut events).await,
        ClientEvent::Changed(vec![root.clone()])
    );
    assert_eq!(cached_revision(&client, &root), Some(200));
    assert!(
        !client.cached(&root).unwrap().stale,
        "a later change is read again, not shown as unreadable"
    );
    serve_reads(&mut host, &id, 1, 300).await;
    assert_eq!(
        next_event(&mut events).await,
        ClientEvent::Changed(vec![root.clone()])
    );
    assert_eq!(cached_revision(&client, &root), Some(300));
    assert!(!client.cached(&root).unwrap().stale);
}

#[tokio::test]
async fn revision_gap_rereads_all_watched_resources() {
    let net = Network::default();
    let (client, mut events, mut host, id, subscription) = watched(&net).await;
    host.send(FromHost::ResourceChanges(
        ResourceChanges {
            identity: id.clone(),
            subscription_id: subscription,
            from_revision: 9,
            to_revision: 10,
            changes: vec![ResourceChange {
                key: ResourceKey::Global(GlobalResource::Root),
                revision: 10,
            }],
        }
        .into(),
    ))
    .await;
    serve_reads(&mut host, &id, 2, 300).await;
    let ClientEvent::Changed(keys) = next_event(&mut events).await else {
        panic!("expected Changed");
    };
    assert_eq!(keys.len(), 2);
    assert_eq!(
        cached_revision(&client, &ResourceKey::Global(GlobalResource::Attention)),
        Some(301)
    );
}

#[tokio::test]
async fn invalidated_subscription_resubscribes_and_rereads() {
    let net = Network::default();
    let (client, mut events, mut host, id, subscription) = watched(&net).await;
    host.send(FromHost::SubscriptionInvalidated(
        SubscriptionInvalidated {
            identity: id.clone(),
            subscription_id: subscription,
            revision: 7,
            reason: "backpressure".into(),
        }
        .into(),
    ))
    .await;
    serve_subscribe(&mut host, &id, 8).await;
    serve_reads(&mut host, &id, 2, 400).await;
    let ClientEvent::Changed(keys) = next_event(&mut events).await else {
        panic!("expected Changed");
    };
    assert_eq!(keys.len(), 2);
    assert_eq!(
        cached_revision(&client, &ResourceKey::Global(GlobalResource::Root)),
        Some(400)
    );
}

#[tokio::test]
async fn external_approval_request_keeps_device_id_and_host_epoch() {
    let net = Network::default();
    let mut host = net.host(64 * 1024);
    let identity = identity("h1", "e1");
    let served = identity.clone();
    let id = "6df1ec2f571d4868ad7a12b89161c4d3";
    let server = tokio::spawn(async move {
        host.handshake(&served).await;
        let request = host.recv_request().await;
        assert_eq!(request.id, id);
        assert_eq!(request.epoch.as_ref(), Some(&served.epoch));
        assert!(matches!(
            request.operation,
            ClientOperation::RespondChoice { ref choice_id, .. } if choice_id == "reject"
        ));
        host.ack(&served, id, 7).await;
        host
    });
    let client = connect(&net, options()).await;
    let operation = ClientOperation::RespondChoice {
        session: SessionAddress::new(Provider::Claude, "s1").unwrap(),
        pending_id: "pending".into(),
        choice_id: "reject".into(),
        review_token: None,
        feedback: None,
    };
    let reply = client
        .request_with_id_for(&identity.epoch, operation, id.into())
        .await
        .unwrap();
    let _host = server.await.unwrap();
    assert_eq!(reply.id, id);
    assert_eq!(acked_revision(&reply.payload), Some(7));
}
