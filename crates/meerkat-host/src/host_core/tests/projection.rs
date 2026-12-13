//! What protocol clients read: the desktop snapshot in bounded pages, built without touching
//! what any client looks at, and each queue at a revision its changes must name.

use super::fixtures::{acknowledged, connect, failure, owned, queue, request};
use super::*;
use crate::agent_history::{Origin, Session};
use meerkat_protocol::view::{
    ClientOperation, ClientReplyPayload, DesktopSnapshot, HistoryPreview, HistoryQuery,
    HistoryScope, HistorySessionFilter, HistorySlice, Provider as WireProvider, SessionAddress,
    SubmitMode,
};

fn history(dir: &Path, count: usize) -> Vec<Session> {
    let now = std::time::SystemTime::now();
    (0..count)
        .map(|i| Session {
            provider: crate::runtime::Provider::Claude,
            id: format!("saved-{i}"),
            title: format!("Saved {i}"),
            cwd: dir.to_string_lossy().into(),
            source: None,
            source_raw: None,
            origin: Origin::File(dir.join(format!("saved-{i}.jsonl"))),
            updated: now - Duration::from_secs(i as u64),
        })
        .collect()
}

fn snapshot(
    core: &mut HostCore,
    c: ConnectionId,
    id: &str,
    cursor: Option<String>,
) -> DesktopSnapshot {
    match request(
        core,
        c,
        id,
        ClientOperation::ReadSnapshot {
            source_filter: Default::default(),
            cursor,
            limit: 2,
        },
    ) {
        ClientReplyPayload::Snapshot(snapshot) => *snapshot,
        other => panic!("not a snapshot: {other:?}"),
    }
}

use crate::application::ConnectionId;

#[test]
fn desktop_history_queries_page_only_selected_sessions_and_keep_group_counts() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app");
    std::fs::create_dir(&app).unwrap();
    let mut core = fixtures::core(dir.path());
    let project = app.to_string_lossy().into_owned();
    fixtures::list_project(&mut core, &project);
    let now = std::time::SystemTime::now();
    let mut rows = history(&app, 12);
    for (index, row) in rows.iter_mut().enumerate() {
        row.updated = now - Duration::from_secs(3600 + index as u64 * 43_200);
    }
    let mut loose = history(dir.path(), 1).pop().unwrap();
    loose.id = "loose".into();
    rows.push(loose);
    fixtures::load(&mut core, &rows);
    let client = connect(&mut core);
    let mut read = |id, cursor, query| {
        request(
            &mut core,
            client,
            id,
            ClientOperation::ReadHistorySnapshot {
                cursor,
                limit: 4,
                source_filter: Default::default(),
                query,
            },
        )
    };
    let old = SessionAddress::new(WireProvider::Claude, "saved-11").unwrap();
    let query = HistoryQuery {
        include_sessions: vec![old.clone()],
        ..HistoryQuery::default()
    };
    let ClientReplyPayload::Snapshot(first) = read("history-first", None, query.clone()) else {
        panic!("expected the first history page");
    };
    let group = first
        .history_groups
        .iter()
        .find(|g| g.project.as_ref() == Some(&project))
        .unwrap();
    assert_eq!((group.total, group.preview), (12, 5));
    assert_eq!(first.sessions.len(), 4);
    assert!(
        first
            .sessions
            .iter()
            .any(|row| row.address.session_id == "loose")
    );
    let cursor = first.next_cursor.clone();
    let ClientReplyPayload::Snapshot(second) = read("history-next", cursor.clone(), query.clone())
    else {
        panic!("expected the next history page");
    };
    assert!(second.history_groups.is_empty() && second.next_cursor.is_none());
    assert_eq!(second.sessions.len(), 3);
    assert!(second.sessions.iter().any(|row| row.address == old));
    assert!(
        !first
            .sessions
            .iter()
            .chain(&second.sessions)
            .any(|row| row.address.session_id == "saved-7")
    );

    let query = HistoryQuery {
        preview: HistoryPreview::ActiveDays(1),
        slices: vec![HistorySlice {
            scope: HistoryScope::Project(project.clone()),
            query: "saved 7".into(),
            max_sessions: Some(1),
            status: HistorySessionFilter::All,
        }],
        ..HistoryQuery::default()
    };
    let stale = read("history-wrong-cursor", cursor, query.clone());
    assert_eq!(failure(&stale), "cursor_stale");
    let ClientReplyPayload::Snapshot(active) = read("history-active", None, query) else {
        panic!("expected date and search matches");
    };
    let group = active
        .history_groups
        .iter()
        .find(|g| g.project.as_ref() == Some(&project))
        .unwrap();
    assert_eq!((group.total, group.preview), (12, 2));
    assert_eq!(active.sessions.len(), 4);
    assert!(
        active
            .sessions
            .iter()
            .any(|row| row.address.session_id == "saved-7")
    );

    let query = HistoryQuery {
        preview: HistoryPreview::ActiveDays(1),
        slices: vec![HistorySlice {
            scope: HistoryScope::Project(project),
            query: String::new(),
            max_sessions: Some(2),
            status: HistorySessionFilter::All,
        }],
        ..HistoryQuery::default()
    };
    let ClientReplyPayload::Snapshot(capped) = read("history-capped", None, query) else {
        panic!("expected an initial search batch");
    };
    assert!(capped.history_has_more);
    assert_eq!(capped.sessions.len(), 3);
    assert!(capped.next_cursor.is_none());
}

#[test]
fn snapshot_pages_are_bounded_and_complete() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    fixtures::load(&mut core, &history(dir.path(), 5));
    // A desktop looks at a session.
    let viewer = fixtures::desktop(&mut core);
    let shown = SessionAddress::new(WireProvider::Claude, "saved-0").unwrap();
    fixtures::look_at(&mut core, viewer, Some(shown.clone()));
    let locale = core.locale;
    let client = connect(&mut core);

    let mut seen = Vec::new();
    let mut cursor = None;
    for page in 0.. {
        let snapshot = snapshot(&mut core, client, &format!("page-{page}"), cursor);
        assert!(
            snapshot.sessions.len() <= 2,
            "a page holds at most its limit"
        );
        seen.extend(
            snapshot
                .sessions
                .iter()
                .map(|s| s.address.session_id.clone()),
        );
        cursor = snapshot.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    let expected: Vec<String> = (0..5).map(|i| format!("saved-{i}")).collect();
    assert_eq!(seen, expected, "newest first, each once");
    // Reading is no presence: no client's view, and no language, is touched.
    let viewer = core.client(viewer).unwrap();
    assert_eq!(viewer.view, Some(shown));
    assert!(viewer.list_open && !viewer.notifications_open);
    let reader = core.client(client).unwrap();
    assert_eq!(reader.view, None);
    assert!(!reader.list_open);
    assert_eq!(reader.context.locale, None);
    assert_eq!(core.locale, locale);
}

#[test]
fn desktop_snapshot_and_subscription_use_the_same_client_filter() {
    use meerkat_protocol::view::{
        GlobalResource, ResourceKey, SessionSource, SessionSourceFilter, SubscriptionOperation,
    };

    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let mut sessions = history(dir.path(), 3);
    sessions[0].source = Some(SessionSource::ClaudeOfficial);
    sessions[1].source = Some(SessionSource::ClaudeThirdParty);
    sessions[2].source = Some(SessionSource::Meerkat);
    fixtures::load(&mut core, &sessions);
    let all = connect(&mut core);
    let filtered = connect(&mut core);
    let filter = SessionSourceFilter {
        hide_claude_official: true,
        ..Default::default()
    };
    for (client, source_filter) in [(all, SessionSourceFilter::default()), (filtered, filter)] {
        let reply = request(
            &mut core,
            client,
            "watch",
            ClientOperation::Subscriptions(SubscriptionOperation::Subscribe {
                subscription_id: "root".into(),
                resources: vec![ResourceKey::Global(GlobalResource::Root)],
                after: None,
                source_filter,
            }),
        );
        assert!(matches!(reply, ClientReplyPayload::Subscription(_)));
    }

    let read = |cursor, source_filter| ClientOperation::ReadSnapshot {
        cursor,
        limit: 1,
        source_filter,
    };
    let ClientReplyPayload::Snapshot(first) =
        request(&mut core, filtered, "first", read(None, filter))
    else {
        panic!("expected a snapshot");
    };
    assert_eq!(first.sessions[0].address.session_id, "saved-1");
    let stale = request(
        &mut core,
        filtered,
        "different-filter",
        read(first.next_cursor.clone(), SessionSourceFilter::default()),
    );
    assert_eq!(failure(&stale), "cursor_stale");
    sessions[0].title = "Hidden title change".into();
    fixtures::load(&mut core, &sessions);
    let changes = core.take_resource_changes();
    assert_eq!(
        changes
            .iter()
            .map(|(client, _)| *client)
            .collect::<Vec<_>>(),
        [all]
    );
    let ClientReplyPayload::Snapshot(second) = request(
        &mut core,
        filtered,
        "second",
        read(first.next_cursor, filter),
    ) else {
        panic!("expected a second snapshot");
    };
    assert_eq!(second.sessions[0].address.session_id, "saved-2");
    assert!(second.next_cursor.is_none());
}

#[test]
fn stale_snapshot_cursor_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    fixtures::load(&mut core, &history(dir.path(), 5));
    let client = connect(&mut core);
    let first = snapshot(&mut core, client, "first", None);
    let cursor = first.next_cursor.expect("more pages");
    // The listing changes between pages: the old cursor would mix two versions.
    fixtures::load(&mut core, &history(dir.path(), 4));
    let reply = request(
        &mut core,
        client,
        "second",
        ClientOperation::ReadSnapshot {
            source_filter: Default::default(),
            cursor: Some(cursor),
            limit: 2,
        },
    );
    assert_eq!(failure(&reply), "cursor_stale");
}

#[test]
fn stale_queue_revision_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, _job) = fixtures::running(dir.path(), crate::runtime::Provider::Claude);
    let (a, b) = (connect(&mut core), connect(&mut core));
    let session = owned(&core, index);
    let enqueue = |text: &str| ClientOperation::SubmitInput {
        session: session.clone(),
        text: text.into(),
        attachments: Vec::new(),
        mode: SubmitMode::Enqueue,
    };
    assert!(acknowledged(&request(&mut core, a, "q1", enqueue("first"))));
    let read = queue(&mut core, b, &session);
    assert_eq!(read.items.len(), 1);
    assert_eq!(read.items[0].text, "first");
    // A queues another message after B read the queue: B's edit is against a stale queue.
    assert!(acknowledged(&request(
        &mut core,
        a,
        "q2",
        enqueue("second")
    )));
    let edit = |revision| ClientOperation::EditQueued {
        session: session.clone(),
        queue_id: "local:q1".into(),
        expected_revision: revision,
        text: "edited".into(),
    };
    assert_eq!(
        failure(&request(&mut core, b, "edit-stale", edit(read.revision))),
        "revision_conflict"
    );
    assert_eq!(
        core.agent_chat.sessions[index].queue[0].prompt.text,
        "first"
    );
    let fresh = queue(&mut core, b, &session).revision;
    assert_ne!(fresh, read.revision);
    assert!(acknowledged(&request(&mut core, b, "edit", edit(fresh))));
    assert_eq!(
        core.agent_chat.sessions[index].queue[0].prompt.text,
        "edited"
    );
    // The other queue changes check the revision too.
    let cancel = ClientOperation::CancelQueued {
        session: session.clone(),
        queue_id: "local:q2".into(),
        expected_revision: fresh,
    };
    assert_eq!(
        failure(&request(&mut core, b, "cancel", cancel)),
        "revision_conflict"
    );
}

/// A session the Host made keeps the address it was first exposed under once its Agent
/// names the native session: clients key drafts, caches and notices by it. History sessions
/// are addressed by their native ID from the start.
#[test]
fn session_address_survives_native_binding() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let index = core
        .agent_chat
        .new_session(
            crate::runtime::Provider::Claude,
            dir.path().to_string_lossy().into(),
        )
        .0;
    // Listed once its first message went.
    core.agent_chat.sessions[index].started = true;
    let a = connect(&mut core);
    let exposed = owned(&core, index);
    let listed = |core: &mut HostCore| {
        snapshot(core, a, "snap", None)
            .sessions
            .into_iter()
            .find(|s| s.cwd == dir.path().to_string_lossy())
            .expect("listed")
    };
    assert_eq!(listed(&mut core).address, exposed);

    let context = core.agent_chat.sessions[index].context.clone();
    core.input(Input::AgentEvent(crate::domain::ProviderEvent::Message {
        context,
        provider: "claude",
        payload: serde_json::json!({"type": "system", "subtype": "init", "session_id": "c-77"}),
    }));
    assert_eq!(
        core.agent_chat.sessions[index].native_id.as_deref(),
        Some("c-77")
    );
    let summary = listed(&mut core);
    assert_eq!(summary.address, exposed, "binding keeps the address");
    assert_eq!(summary.native_id.as_deref(), Some("c-77"));
    // Both the address and the native ID still reach the same session.
    for session in [
        exposed,
        SessionAddress::new(WireProvider::Claude, "c-77").unwrap(),
    ] {
        let read = ClientOperation::ReadQueue {
            session,
            cursor: None,
            limit: 10,
        };
        assert!(acknowledged(&request(&mut core, a, "q", read)));
    }
}
