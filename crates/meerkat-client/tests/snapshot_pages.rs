//! A watched session list is read whole: the client follows the snapshot's page cursors
//! and keeps one snapshot of every session, starting over when the list moved meanwhile.

mod support;

use std::time::Duration;

use meerkat_client::{Client, ClientEvent, ClientOptions};
use meerkat_protocol::view::{
    ClientOperation, ClientReplyPayload, DesktopSnapshot, GlobalResource, HistoryPreview,
    HistoryQuery, HostIdentity, OperationFailure, Provider, ResourceKey, SessionAddress,
    SessionCapabilities, SessionSourceFilter, SessionState, SessionSummary, SubscriptionOperation,
    SubscriptionReady,
};
use support::{FakeHost, Network, WAIT, identity};

fn summary(id: &str) -> SessionSummary {
    SessionSummary {
        address: SessionAddress::new(Provider::Claude, id).unwrap(),
        native_id: Some(id.into()),
        presentation: None,
        source: None,
        title: id.into(),
        cwd: "/p".into(),
        project_id: None,
        updated_ms: 0,
        state: SessionState {
            running: false,
            waiting_approval: false,
            waiting_input: false,
            read_only: true,
            closing: false,
            archived: false,
            unread: false,
            running_since_ms: None,
            waiting_since_ms: None,
            background: false,
        },
        capabilities: SessionCapabilities {
            send: false,
            steer: false,
            enqueue: false,
            interrupt: false,
            approve: false,
            answer: false,
            fork: true,
            join: false,
            resume: true,
        },
        error: None,
    }
}

fn page(
    id: &HostIdentity,
    revision: u64,
    sessions: &[&str],
    next: Option<&str>,
) -> ClientReplyPayload {
    ClientReplyPayload::Snapshot(Box::new(DesktopSnapshot {
        identity: id.clone(),
        revision,
        projects: Vec::new(),
        sessions: sessions.iter().map(|s| summary(s)).collect(),
        attention: Vec::new(),
        settings: None,
        next_cursor: next.map(Into::into),
        history_groups: Vec::new(),
        history_has_more: false,
    }))
}

async fn subscribed(host: &mut FakeHost, id: &HostIdentity) -> String {
    let request = host.recv_request().await;
    let ClientOperation::Subscriptions(SubscriptionOperation::Subscribe {
        subscription_id, ..
    }) = request.operation
    else {
        panic!("expected subscribe, got {:?}", request.operation);
    };
    host.reply(
        id,
        &request.id,
        ClientReplyPayload::Subscription(Box::new(SubscriptionReady {
            identity: id.clone(),
            subscription_id: subscription_id.clone(),
            revision: 1,
        })),
    )
    .await;
    subscription_id
}

/// The next read, which must be of the session list from `cursor`; returns its ID.
async fn read_from(host: &mut FakeHost, cursor: Option<&str>) -> String {
    let request = host.recv_request().await;
    match request.operation {
        ClientOperation::ReadSnapshot {
            cursor: asked,
            limit,
            ..
        } => {
            assert_eq!(asked.as_deref(), cursor);
            assert_eq!(limit, 2, "every page as the watch asks");
        }
        other => panic!("expected a snapshot read, got {other:?}"),
    }
    request.id
}

async fn watch(net: &Network) -> (Client, meerkat_client::EventStream) {
    watch_read(
        net,
        ClientOperation::ReadSnapshot {
            cursor: None,
            limit: 2,
            source_filter: SessionSourceFilter::default(),
        },
    )
    .await
}

async fn watch_read(net: &Network, read: ClientOperation) -> (Client, meerkat_client::EventStream) {
    let client = Client::connect_with(
        net.connector(),
        ClientOptions {
            request_timeout: Duration::from_secs(2),
            ..ClientOptions::default()
        },
    )
    .await
    .unwrap();
    let events = client.take_events().unwrap();
    let root = ResourceKey::Global(GlobalResource::Root);
    client.watch(vec![(root, read)]).await.unwrap();
    (client, events)
}

fn sessions(client: &Client) -> Vec<String> {
    let cached = client
        .cached(&ResourceKey::Global(GlobalResource::Root))
        .expect("read");
    match &*cached.payload {
        ClientReplyPayload::Snapshot(snapshot) => {
            assert_eq!(snapshot.next_cursor, None, "read whole");
            snapshot
                .sessions
                .iter()
                .map(|s| s.address.session_id.clone())
                .collect()
        }
        other => panic!("not a snapshot: {other:?}"),
    }
}

async fn changed(events: &mut meerkat_client::EventStream) {
    loop {
        match tokio::time::timeout(WAIT, events.recv()).await.unwrap() {
            Some(ClientEvent::Changed(_)) => return,
            Some(ClientEvent::Connected { .. }) => {}
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test]
async fn a_watched_session_list_is_read_page_by_page_into_one() {
    let net = Network::default();
    let mut host = net.host(64 * 1024);
    let id = identity("h1", "e1");
    let served = id.clone();
    let server = tokio::spawn(async move {
        host.handshake(&served).await;
        subscribed(&mut host, &served).await;
        let first = read_from(&mut host, None).await;
        host.reply(
            &served,
            &first,
            page(&served, 7, &["a", "b"], Some("s:7:2")),
        )
        .await;
        let second = read_from(&mut host, Some("s:7:2")).await;
        host.reply(&served, &second, page(&served, 7, &["c"], None))
            .await;
        host
    });
    let (client, mut events) = watch(&net).await;
    let _host = server.await.unwrap();
    changed(&mut events).await;
    assert_eq!(sessions(&client), ["a", "b", "c"]);
}

#[tokio::test]
async fn a_list_that_moved_between_pages_is_read_again_from_the_start() {
    let net = Network::default();
    let mut host = net.host(64 * 1024);
    let id = identity("h1", "e1");
    let served = id.clone();
    let server = tokio::spawn(async move {
        host.handshake(&served).await;
        subscribed(&mut host, &served).await;
        let first = read_from(&mut host, None).await;
        host.reply(
            &served,
            &first,
            page(&served, 7, &["a", "b"], Some("s:7:2")),
        )
        .await;
        let stale = read_from(&mut host, Some("s:7:2")).await;
        host.reply(
            &served,
            &stale,
            ClientReplyPayload::Failure(Box::new(OperationFailure {
                code: "cursor_stale".into(),
                message: "The list changed; read it from the start".into(),
            })),
        )
        .await;
        // Never two versions mixed: the first page again, of the list as it is now.
        let again = read_from(&mut host, None).await;
        host.reply(&served, &again, page(&served, 8, &["new", "a"], None))
            .await;
        host
    });
    let (client, mut events) = watch(&net).await;
    let _host = server.await.unwrap();
    changed(&mut events).await;
    assert_eq!(sessions(&client), ["new", "a"]);
}

#[tokio::test]
async fn changing_the_source_filter_refreshes_the_watch_and_all_pages() {
    let net = Network::default();
    let mut host = net.host(64 * 1024);
    let id = identity("h1", "e1");
    let filter = SessionSourceFilter {
        hide_claude_official: true,
        ..Default::default()
    };
    let (refresh, wait_for_refresh) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        host.handshake(&id).await;
        subscribed(&mut host, &id).await;
        let initial = read_from(&mut host, None).await;
        host.reply(&id, &initial, page(&id, 7, &["hidden"], None))
            .await;
        wait_for_refresh.await.unwrap();

        let request = host.recv_request().await;
        let ClientOperation::Subscriptions(SubscriptionOperation::Subscribe {
            subscription_id,
            source_filter,
            ..
        }) = request.operation
        else {
            panic!("expected a replacement subscription");
        };
        assert_eq!(source_filter, filter);
        host.reply(
            &id,
            &request.id,
            ClientReplyPayload::Subscription(Box::new(SubscriptionReady {
                identity: id.clone(),
                subscription_id,
                revision: 2,
            })),
        )
        .await;
        for (cursor, next, session) in [
            (None, Some("s:8:1"), "visible-one"),
            (Some("s:8:1"), None, "visible-two"),
        ] {
            let request = host.recv_request().await;
            assert_eq!(
                request.operation,
                ClientOperation::ReadSnapshot {
                    cursor: cursor.map(Into::into),
                    limit: 2,
                    source_filter: filter,
                }
            );
            host.reply(&id, &request.id, page(&id, 8, &[session], next))
                .await;
        }
        host
    });
    let (client, mut events) = watch(&net).await;
    changed(&mut events).await;
    assert_eq!(sessions(&client), ["hidden"]);
    client.set_session_source_filter(filter);
    refresh.send(()).unwrap();
    let _host = server.await.unwrap();
    changed(&mut events).await;
    assert_eq!(sessions(&client), ["visible-one", "visible-two"]);
}

#[tokio::test]
async fn history_watch_preserves_its_query_on_continuations_and_refreshes_in_place() {
    let net = Network::default();
    let mut host = net.host(64 * 1024);
    let id = identity("history", "one");
    let server = tokio::spawn(async move {
        host.handshake(&id).await;
        subscribed(&mut host, &id).await;
        for (preview, cursor, sessions, next) in [
            (
                HistoryPreview::Recent(5),
                None,
                &["first", "second"][..],
                Some("s:1:2"),
            ),
            (
                HistoryPreview::Recent(5),
                Some("s:1:2"),
                &["third"][..],
                None,
            ),
            (HistoryPreview::ActiveDays(3), None, &["active"][..], None),
        ] {
            let req = host.recv_request().await;
            let ClientOperation::ReadHistorySnapshot {
                query,
                cursor: asked,
                ..
            } = req.operation
            else {
                panic!("expected scoped snapshot");
            };
            assert_eq!(query.preview, preview);
            assert_eq!(asked.as_deref(), cursor);
            host.reply(&id, &req.id, page(&id, 1, sessions, next)).await;
        }
        host
    });
    let (client, mut events) = watch_read(
        &net,
        ClientOperation::ReadHistorySnapshot {
            cursor: None,
            limit: 2,
            source_filter: Default::default(),
            query: HistoryQuery::default(),
        },
    )
    .await;
    changed(&mut events).await;
    assert_eq!(sessions(&client), ["first", "second", "third"]);
    client.set_history_query(HistoryQuery {
        preview: HistoryPreview::ActiveDays(3),
        ..HistoryQuery::default()
    });
    changed(&mut events).await;
    assert_eq!(sessions(&client), ["active"]);
    let _host = server.await.unwrap();
}

#[tokio::test]
async fn a_superseded_history_query_stops_before_requesting_its_next_page() {
    let net = Network::default();
    let mut host = net.host(64 * 1024);
    let id = identity("history", "one");
    let (received, first_received) = tokio::sync::oneshot::channel();
    let (release, release_first) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        host.handshake(&id).await;
        subscribed(&mut host, &id).await;
        let first = host.recv_request().await;
        received.send(()).unwrap();
        release_first.await.unwrap();
        host.reply(&id, &first.id, page(&id, 1, &["old"], Some("s:1:1")))
            .await;

        let current = host.recv_request().await;
        let ClientOperation::ReadHistorySnapshot {
            cursor: None,
            query,
            ..
        } = current.operation
        else {
            panic!("the superseded query must not read another page");
        };
        assert_eq!(query.preview, HistoryPreview::ActiveDays(7));
        host.reply(&id, &current.id, page(&id, 2, &["new"], None))
            .await;
        host
    });
    let client = Client::connect_with(net.connector(), ClientOptions::default())
        .await
        .unwrap();
    let mut events = client.take_events().unwrap();
    let watching = {
        let client = client.clone();
        tokio::spawn(async move {
            client
                .watch(vec![(
                    ResourceKey::Global(GlobalResource::Root),
                    ClientOperation::ReadHistorySnapshot {
                        cursor: None,
                        limit: 2,
                        source_filter: Default::default(),
                        query: HistoryQuery::default(),
                    },
                )])
                .await
                .unwrap();
        })
    };
    tokio::time::timeout(WAIT, first_received)
        .await
        .unwrap()
        .unwrap();
    client.set_history_query(HistoryQuery {
        preview: HistoryPreview::ActiveDays(7),
        ..HistoryQuery::default()
    });
    release.send(()).unwrap();
    changed(&mut events).await;
    assert_eq!(sessions(&client), ["new"]);
    watching.await.unwrap();
    let _host = server.await.unwrap();
}

#[tokio::test]
async fn opening_a_cached_session_uses_the_next_publication_to_refresh_its_summary() {
    use meerkat_protocol::view::{ResourceChange, ResourceChanges};
    use support::FromHost;

    let net = Network::default();
    let mut host = net.host(64 * 1024);
    let id = identity("history", "one");
    let initial = HistoryQuery::default();
    let setup = tokio::spawn({
        let id = id.clone();
        async move {
            host.handshake(&id).await;
            let subscription = subscribed(&mut host, &id).await;
            let first = host.recv_request().await;
            host.reply(&id, &first.id, page(&id, 1, &["visible"], None))
                .await;
            (host, subscription)
        }
    });
    let (client, mut events) = watch_read(
        &net,
        ClientOperation::ReadHistorySnapshot {
            cursor: None,
            limit: 2,
            source_filter: Default::default(),
            query: initial.clone(),
        },
    )
    .await;
    changed(&mut events).await;
    let (mut host, subscription_id) = setup.await.unwrap();
    let mut selected = initial;
    selected.include_sessions.push(summary("visible").address);
    client.set_history_query(selected.clone());
    assert!(
        host.try_recv(Duration::from_millis(100)).await.is_none(),
        "opening a cached row issued a request"
    );

    host.send(FromHost::ResourceChanges(
        ResourceChanges {
            identity: id.clone(),
            subscription_id,
            from_revision: 1,
            to_revision: 2,
            changes: vec![ResourceChange {
                key: ResourceKey::Global(GlobalResource::Root),
                revision: 2,
            }],
        }
        .into(),
    ))
    .await;
    let update = host.recv_request().await;
    assert!(
        matches!(update.operation, ClientOperation::ReadHistorySnapshot { query, .. } if query == selected)
    );
    host.reply(&id, &update.id, page(&id, 2, &["new", "visible"], None))
        .await;
    changed(&mut events).await;
    assert_eq!(sessions(&client), ["new", "visible"]);

    selected.include_sessions.push(summary("uncached").address);
    client.set_history_query(selected.clone());
    let missing = host.recv_request().await;
    assert!(
        matches!(missing.operation, ClientOperation::ReadHistorySnapshot { query, .. } if query == selected)
    );
    // A second tab opens while that read is in flight. The previous cache covers
    // it, but the pending reply was allowed to omit its row.
    selected.include_sessions.push(summary("new").address);
    client.set_history_query(selected.clone());
    host.reply(
        &id,
        &missing.id,
        page(&id, 3, &["visible", "uncached"], None),
    )
    .await;
    let retry = host.recv_request().await;
    assert!(
        matches!(retry.operation, ClientOperation::ReadHistorySnapshot { query, .. } if query == selected)
    );
    host.reply(
        &id,
        &retry.id,
        page(&id, 3, &["new", "visible", "uncached"], None),
    )
    .await;
    changed(&mut events).await;
    assert_eq!(sessions(&client), ["new", "visible", "uncached"]);
}
