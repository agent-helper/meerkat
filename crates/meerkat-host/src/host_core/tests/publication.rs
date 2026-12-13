//! Subscription deltas: what a connection subscribed to is told of when it changes, in
//! bounded change sets whose revisions follow on from each other per subscription.

use super::fixtures::{connect, request};
use super::*;
use crate::application::ConnectionId;
use meerkat_protocol::view::{
    ClientOperation, ClientReplyPayload, GlobalResource, MAX_CHANGESET_BYTES, Provider,
    ResourceChanges, ResourceKey, SessionAddress, SessionResource, SubscriptionOperation,
};
use prost::Message as _;

pub(super) fn subscribe(
    core: &mut HostCore,
    connection: ConnectionId,
    id: &str,
    keys: Vec<ResourceKey>,
) -> u64 {
    let reply = request(
        core,
        connection,
        &format!("sub-{id}"),
        ClientOperation::Subscriptions(SubscriptionOperation::Subscribe {
            source_filter: Default::default(),
            subscription_id: id.into(),
            resources: keys,
            after: None,
        }),
    );
    match reply {
        ClientReplyPayload::Subscription(ready) => ready.revision,
        other => panic!("not subscribed: {other:?}"),
    }
}

fn projects() -> ResourceKey {
    ResourceKey::Global(GlobalResource::Projects)
}

fn conversation(id: &str) -> ResourceKey {
    ResourceKey::Session {
        session: SessionAddress::new(Provider::Codex, id).unwrap(),
        resource: SessionResource::Conversation,
    }
}

/// The owner adds folder `name` of `dir` to the project list, on a connection of its own.
fn add_project(core: &mut HostCore, dir: &Path, name: &str) {
    let path = dir.join(name);
    std::fs::create_dir_all(&path).unwrap();
    let owner = connect(core);
    let reply = fixtures::add_project(core, owner, &path.to_string_lossy());
    assert!(
        matches!(reply, ClientReplyPayload::Projects(_)),
        "{reply:?}"
    );
}

fn only(changes: Vec<(ConnectionId, ResourceChanges)>) -> (ConnectionId, ResourceChanges) {
    assert_eq!(changes.len(), 1, "{changes:?}");
    changes.into_iter().next().unwrap()
}

#[test]
fn a_change_after_subscribing_is_published_once_from_the_ready_revision() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let a = connect(&mut core);
    let ready = subscribe(&mut core, a, "s", vec![projects()]);
    assert!(
        core.take_resource_changes().is_empty(),
        "nothing changed yet"
    );

    add_project(&mut core, dir.path(), "one");
    let (to, first) = only(core.take_resource_changes());
    assert_eq!(to, a);
    assert_eq!(first.subscription_id, "s");
    assert_eq!(first.from_revision, ready);
    assert!(first.to_revision > first.from_revision);
    assert_eq!(first.changes.len(), 1);
    assert_eq!(first.changes[0].key, projects());
    assert_eq!(first.identity, core.identity());
    assert!(core.take_resource_changes().is_empty(), "told once");

    add_project(&mut core, dir.path(), "two");
    let (_, second) = only(core.take_resource_changes());
    assert_eq!(
        second.from_revision, first.to_revision,
        "contiguous per subscription"
    );
}

/// Codex sessions of these IDs, listed as saved history.
fn listed(core: &mut HostCore, ids: &[String]) {
    let sessions: Vec<_> = ids
        .iter()
        .map(|id| crate::agent_history::Session {
            provider: crate::runtime::Provider::Codex,
            id: id.clone(),
            title: id.clone(),
            cwd: String::new(),
            source: None,
            source_raw: None,
            origin: crate::agent_history::Origin::AppServer,
            updated: std::time::SystemTime::UNIX_EPOCH,
        })
        .collect();
    fixtures::load(core, &sessions);
}

#[test]
fn a_session_resource_is_told_when_what_its_read_shows_moves() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let a = connect(&mut core);
    subscribe(
        &mut core,
        a,
        "s",
        vec![projects(), conversation("thread-1")],
    );
    assert!(core.take_resource_changes().is_empty());
    // Listed now: its page reads as its row says, the projects are as they were.
    listed(&mut core, &["thread-1".into()]);
    let (_, changes) = only(core.take_resource_changes());
    assert_eq!(
        changes
            .changes
            .iter()
            .map(|c| c.key.clone())
            .collect::<Vec<_>>(),
        vec![conversation("thread-1")]
    );
    assert!(core.take_resource_changes().is_empty(), "told once");
}

#[test]
fn subscriptions_have_their_own_cursors_and_go_with_their_connection() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let a = connect(&mut core);
    let b = connect(&mut core);
    subscribe(&mut core, a, "same-id", vec![projects()]);
    add_project(&mut core, dir.path(), "one");
    let (_, first) = only(core.take_resource_changes());
    let ready_b = subscribe(&mut core, b, "same-id", vec![projects()]);
    add_project(&mut core, dir.path(), "two");
    let mut changes = core.take_resource_changes();
    changes.sort_by_key(|(connection, _)| *connection);
    assert_eq!(changes.len(), 2, "{changes:?}");
    assert_eq!(changes[0].0, a);
    assert_eq!(changes[0].1.from_revision, first.to_revision);
    assert_eq!(changes[1].0, b);
    assert_eq!(changes[1].1.from_revision, ready_b);

    core.disconnect(a);
    request(
        &mut core,
        b,
        "unsub",
        ClientOperation::Subscriptions(SubscriptionOperation::Unsubscribe {
            subscription_id: "same-id".into(),
        }),
    );
    add_project(&mut core, dir.path(), "three");
    assert!(core.take_resource_changes().is_empty());
}

#[test]
fn change_sets_stay_within_the_protocol_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let a = connect(&mut core);
    let keys: Vec<_> = (0..64)
        .map(|n| conversation(&format!("{n:0>250}")))
        .collect();
    let ready = subscribe(&mut core, a, "s", keys);
    // All 64 are listed at once: each one's page moves.
    let ids: Vec<String> = (0..64).map(|n| format!("{n:0>250}")).collect();
    listed(&mut core, &ids);
    let changes = core.take_resource_changes();
    let mut from = ready;
    let mut told = 0;
    for (_, set) in changes {
        let wire = meerkat_protocol::v1::DesktopResourceChanges::from(set.clone());
        assert!(wire.encoded_len() <= MAX_CHANGESET_BYTES);
        // Each set is one a client accepts.
        ResourceChanges::try_from(wire).unwrap();
        assert_eq!(set.from_revision, from);
        from = set.to_revision;
        told += set.changes.len();
    }
    assert_eq!(told, 64);
}

fn global(resource: GlobalResource) -> ResourceKey {
    ResourceKey::Global(resource)
}

pub(super) fn keys(changes: &[(ConnectionId, ResourceChanges)]) -> Vec<ResourceKey> {
    changes
        .iter()
        .flat_map(|(_, set)| set.changes.iter().map(|c| c.key.clone()))
        .collect()
}

/// A listed history session `s` the Host has not opened, watched with the Host's own
/// resources by a desktop: what it re-reads on every change.
fn watched(dir: &Path) -> (HostCore, ConnectionId, ResourceKey) {
    let mut core = super::control::two_turn_state(dir);
    let a = connect(&mut core);
    let listed = ResourceKey::Session {
        session: SessionAddress::new(Provider::Claude, "s").unwrap(),
        resource: SessionResource::Conversation,
    };
    subscribe(
        &mut core,
        a,
        "s",
        vec![
            global(GlobalResource::Root),
            global(GlobalResource::Attention),
            global(GlobalResource::History),
            global(GlobalResource::Projects),
            global(GlobalResource::Worktrees),
            global(GlobalResource::Runtimes),
            global(GlobalResource::Integrations),
            listed.clone(),
        ],
    );
    (core, a, listed)
}

#[test]
fn reads_and_their_deferred_answers_change_nothing_a_client_is_told_of() {
    use meerkat_protocol::view::ObservationOperation;
    let dir = tempfile::tempdir().unwrap();
    let (mut core, a, listed) = watched(dir.path());
    // Each re-read is a Host batch of its own: nothing it shows moved.
    let session = SessionAddress::new(Provider::Claude, "s").unwrap();
    for _ in 0..3 {
        for (id, read) in [
            (
                "snapshot",
                ClientOperation::ReadSnapshot {
                    source_filter: Default::default(),
                    cursor: None,
                    limit: 200,
                },
            ),
            (
                "attention",
                ClientOperation::Observe(ObservationOperation::ReadAttention {
                    source_filter: Default::default(),
                    cursor: None,
                    limit: 200,
                    include_handled: false,
                }),
            ),
            (
                "history",
                ClientOperation::Observe(ObservationOperation::ReadHistoryStatus),
            ),
        ] {
            request(&mut core, a, id, read);
            assert!(
                core.take_resource_changes().is_empty(),
                "a read of {id} told a change"
            );
        }
        // A page of the listed session is read off the Host's thread and answered later.
        let request = super::fixtures::request_of(
            &core,
            a,
            "page",
            ClientOperation::ReadConversation {
                session: session.clone(),
                before: None,
                limit: 10,
            },
        );
        let mut reply = super::fixtures::submit(&mut core, request);
        let root = core.provider_root_override.clone();
        // Only the read it asked for: a listing the browser queued would move the list.
        let reads = core.take_agent_history_jobs().into_iter();
        for job in reads.filter(|job| matches!(job, crate::agent_history::Job::Detail(..))) {
            let loaded = job.run_in(&Default::default(), &Default::default(), root.as_deref());
            core.input(Input::AgentHistoryLoaded(loaded));
        }
        assert!(reply.try_recv().is_ok(), "answered");
        assert!(
            core.take_resource_changes().is_empty(),
            "a read's answer told a change of {listed:?}"
        );
    }
}

#[test]
fn what_a_client_shows_changing_is_still_told() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, _a, listed) = watched(dir.path());
    // The listing moves: the session list and the listed session's page.
    let mut session = core.agent_history.sessions[0].clone();
    session.updated += Duration::from_secs(5);
    fixtures::load(&mut core, &[session]);
    let told = keys(&core.take_resource_changes());
    assert!(told.contains(&global(GlobalResource::Root)), "{told:?}");
    assert!(told.contains(&listed), "{told:?}");
    assert!(
        !told.contains(&global(GlobalResource::Attention)),
        "{told:?}"
    );
    // A notice is raised: attention, and the snapshot's first page that lists it.
    core.attention.raise(
        (crate::runtime::Provider::Claude, "s".into()),
        crate::attention::Kind::TurnDone,
        "done".into(),
        String::new(),
        crate::attention::Location::Meerkat,
        std::time::SystemTime::now(),
    );
    let told = keys(&core.take_resource_changes());
    assert!(
        told.contains(&global(GlobalResource::Attention)),
        "{told:?}"
    );
    assert!(told.contains(&global(GlobalResource::Root)), "{told:?}");
    assert!(!told.contains(&listed), "{told:?}");
    assert!(core.take_resource_changes().is_empty(), "told once");
}

#[test]
fn a_conversation_streaming_tells_its_page_not_the_session_list() {
    use crate::agent_history::{Message, Role};
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, _job) = fixtures::running(dir.path(), crate::runtime::Provider::Claude);
    let a = connect(&mut core);
    let session = SessionAddress::new(Provider::Claude, core.service_session_id(index)).unwrap();
    let page = ResourceKey::Session {
        session,
        resource: SessionResource::Conversation,
    };
    subscribe(
        &mut core,
        a,
        "s",
        vec![global(GlobalResource::Root), page.clone()],
    );
    let transcript = &mut core.agent_chat.sessions[index].transcript;
    transcript.messages.push(std::sync::Arc::new(Message::new(
        Role::Assistant,
        "Hel".into(),
    )));
    assert_eq!(keys(&core.take_resource_changes()), vec![page.clone()]);
    // The reply grows in place, as a stream writes it.
    let last = core.agent_chat.sessions[index]
        .transcript
        .messages
        .last_mut()
        .unwrap();
    std::sync::Arc::make_mut(last).text.push_str("lo");
    assert_eq!(keys(&core.take_resource_changes()), vec![page]);
    assert!(core.take_resource_changes().is_empty());
}

/// An import's outcomes are only in its job, so its end is told to the project list's
/// watchers even when it added nothing: they read the job then, never by polling it.
#[test]
fn an_import_that_adds_nothing_still_tells_the_project_list_it_ended() {
    use meerkat_protocol::view::ProjectOperation;
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let a = connect(&mut core);
    subscribe(&mut core, a, "s", vec![projects()]);
    let read = |core: &mut HostCore, id: &str| match request(
        core,
        a,
        id,
        ClientOperation::Projects(ProjectOperation::Read {
            cursor: None,
            limit: 10,
        }),
    ) {
        ClientReplyPayload::Projects(page) => page.revision,
        other => panic!("not projects: {other:?}"),
    };
    let revision = read(&mut core, "read");
    request(
        &mut core,
        a,
        "import",
        ClientOperation::Projects(ProjectOperation::Import {
            sources: vec![Provider::Claude],
            expected_revision: revision,
        }),
    );
    assert!(core.take_project_import().is_some(), "the import runs");
    core.take_resource_changes();
    // Every project it found is listed already: the list is as it was.
    core.input(Input::ProjectsImported(vec![(
        crate::projects::ProjectSource::Claude,
        Ok(crate::projects::Imported {
            paths: Vec::new(),
            already_listed: 3,
            unavailable: 0,
        }),
    )]));
    assert_eq!(keys(&core.take_resource_changes()), [projects()]);
    // The revision a change is made against did not move.
    assert_eq!(read(&mut core, "again"), revision);
    assert!(core.take_resource_changes().is_empty(), "told once");
}

/// What the remote side could not save shows in the remote status: its watchers are told
/// when it fails and when the next change clears it, and nothing when there is none.
#[test]
fn a_remote_save_failure_and_its_clearing_are_told_to_the_status_watchers() {
    use crate::remote::{RemoteCommand, RemoteError, RemoteErrorKind, RemoteEvent};
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let a = connect(&mut core);
    let remote = global(GlobalResource::Remote);
    let devices = global(GlobalResource::Devices);
    subscribe(&mut core, a, "s", vec![remote.clone(), devices]);
    core.take_resource_changes();
    let fail = |core: &mut HostCore| {
        core.input(Input::Remote(RemoteEvent::Error(RemoteError::new(
            RemoteErrorKind::RevokeNotSaved,
            "disk full",
        ))));
    };
    fail(&mut core);
    assert_eq!(
        keys(&core.take_resource_changes()),
        std::slice::from_ref(&remote)
    );
    core.remote_command(RemoteCommand::Revoke("phone".into()));
    assert_eq!(
        keys(&core.take_resource_changes()),
        std::slice::from_ref(&remote),
        "cleared"
    );
    core.remote_command(RemoteCommand::Revoke("phone".into()));
    assert!(core.take_resource_changes().is_empty(), "nothing to clear");
}
