//! Transcripts the Host follows for its clients: a session whose transcript another process
//! writes (a terminal, Claude's desktop app, a Codex thread held elsewhere) has that file
//! watched while a connection subscribes to its Conversation, so the subscription is told
//! each change and a re-read shows what was written; nothing else is told of it.

use super::external_view::{claude_file, file_session, project, write_claude};
use super::fixtures::page_texts as texts;
use super::fixtures::{ask, checked, request_of};
use super::fixtures::{connect, request, submit};
use super::publication::{keys, subscribe};
use super::*;
use crate::agent_history::{Origin, Session};
use crate::application::{ConnectionId, MAX_FOLLOWED_TRANSCRIPTS};
use crate::live::{CodexLive, LiveSnapshot};
use crate::runtime::Provider;
use meerkat_protocol::view::{
    ClientOperation as O, GlobalResource, Provider as WireProvider, ResourceKey, SessionAddress,
    SessionResource, SubscriptionOperation,
};
use std::collections::BTreeSet;

/// A Host whose Agents keep their files in `<dir>/agent-home`, its window closed: nothing
/// is shown, so only what clients subscribe to is followed.
fn state(dir: &Path) -> HostCore {
    let mut core = fixtures::core(dir);
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.join("agent-home"));
    core
}

fn address(provider: WireProvider, id: &str) -> SessionAddress {
    SessionAddress::new(provider, id).unwrap()
}

fn conversation(id: &str) -> ResourceKey {
    fixtures::conversation_key(address(WireProvider::Claude, id))
}

fn unsubscribe(core: &mut HostCore, connection: ConnectionId, id: &str) {
    let operation = O::Subscriptions(SubscriptionOperation::Unsubscribe {
        subscription_id: id.into(),
    });
    assert!(super::fixtures::acknowledged(&request(
        core, connection, "unsub", operation
    )));
}

fn watched(core: &HostCore) -> BTreeSet<PathBuf> {
    core.watched_transcripts()
}

/// Claude sessions `ids` of `<dir>/project`, each saved as two messages and listed; those
/// in `live` run in a terminal. Returns their files.
fn sessions(core: &mut HostCore, dir: &Path, ids: &[&str], live: &[&str]) -> Vec<PathBuf> {
    let project = project(dir, "project");
    let mut listed = Vec::new();
    let files = ids
        .iter()
        .map(|id| {
            let path = claude_file(dir, &project, id);
            write_claude(&path, id, &["first", "reply"]);
            listed.push(file_session(id, &project, path.clone()));
            path
        })
        .collect();
    fixtures::load(core, &listed);
    let terminals = live
        .iter()
        .map(|id| fixtures::terminal(id, &project, true))
        .collect();
    core.input(fixtures::live(terminals, Vec::new()));
    files
}

#[test]
fn a_session_running_elsewhere_is_followed_while_a_client_subscribes_to_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = state(dir.path());
    let files = sessions(&mut core, dir.path(), &["c-1", "s"], &["c-1"]);
    assert!(watched(&core).is_empty(), "nobody looks at it");
    let a = connect(&mut core);
    // Saved history nothing runs is not followed: no process writes it.
    subscribe(
        &mut core,
        a,
        "s",
        vec![conversation("c-1"), conversation("s")],
    );
    assert_eq!(watched(&core), BTreeSet::from([files[0].clone()]));
    // Its watch never climbs above Claude's config directory.
    assert_eq!(
        core.watch_boundary(&files[0]),
        dir.path().join("agent-home")
    );

    unsubscribe(&mut core, a, "s");
    assert!(watched(&core).is_empty(), "unsubscribed: let go");

    subscribe(&mut core, a, "again", vec![conversation("c-1")]);
    assert_eq!(watched(&core).len(), 1);
    core.disconnect(a);
    assert!(watched(&core).is_empty(), "its connection closed");

    let b = connect(&mut core);
    subscribe(&mut core, b, "s", vec![conversation("c-1")]);
    assert_eq!(watched(&core).len(), 1);
    // Its terminal stopped: saved history now, which nothing writes.
    core.input(Input::LiveChanged(LiveSnapshot::default()));
    assert!(watched(&core).is_empty());
    // A terminal runs it again: followed again, still subscribed.
    let project = dir.path().join("project");
    core.input(fixtures::live(
        vec![fixtures::terminal("c-1", &project, false)],
        Vec::new(),
    ));
    assert_eq!(watched(&core), BTreeSet::from([files[0].clone()]));
}

#[test]
fn what_the_host_runs_or_reads_from_codex_itself_is_not_followed() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, _job) = fixtures::running(dir.path(), Provider::Claude);
    core.agent_chat.sessions[index].native_id = Some("own".into());
    let project = dir.path().join("project");
    let own = claude_file(dir.path(), &project, "own");
    write_claude(&own, "own", &["go"]);
    // A Codex thread held elsewhere whose rollout the live info does not name: it is read
    // from Codex's app-server, with no file to watch.
    let held = Session {
        provider: Provider::Codex,
        id: "t-1".into(),
        title: "t".into(),
        cwd: String::new(),
        source: None,
        source_raw: None,
        origin: Origin::AppServer,
        updated: std::time::UNIX_EPOCH,
    };
    fixtures::load(&mut core, &[held]);
    // meerkat's own process is listed as running too.
    core.input(fixtures::live(
        vec![fixtures::terminal("own", &project, true)],
        vec![CodexLive {
            thread_id: "t-1".into(),
            running: true,
            ..Default::default()
        }],
    ));
    let a = connect(&mut core);
    let mine = ResourceKey::Session {
        session: address(WireProvider::Claude, &core.service_session_id(index)),
        resource: SessionResource::Conversation,
    };
    let thread = ResourceKey::Session {
        session: address(WireProvider::Codex, "t-1"),
        resource: SessionResource::Conversation,
    };
    subscribe(&mut core, a, "s", vec![mine, thread]);
    assert!(watched(&core).is_empty(), "{:?}", watched(&core));
}

#[test]
fn a_codex_thread_held_elsewhere_is_followed_through_its_rollout() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = state(dir.path());
    let rollout = dir.path().join("agent-home/sessions/rollout-t-1.jsonl");
    std::fs::create_dir_all(rollout.parent().unwrap()).unwrap();
    std::fs::write(&rollout, "").unwrap();
    core.input(fixtures::live(
        Vec::new(),
        vec![CodexLive {
            thread_id: "t-1".into(),
            running: true,
            rollout: Some(rollout.clone()),
            ..Default::default()
        }],
    ));
    let a = connect(&mut core);
    let thread = ResourceKey::Session {
        session: address(WireProvider::Codex, "t-1"),
        resource: SessionResource::Conversation,
    };
    subscribe(&mut core, a, "s", vec![thread]);
    assert_eq!(watched(&core), BTreeSet::from([rollout]));
}

/// How many of the history worker's reads for protocol clients ran.
fn run_detail_reads(core: &mut HostCore) -> usize {
    fixtures::run_detail_reads(core).len()
}

/// Reads Claude session `id`'s last page as a protocol client does: off the Host's thread.
fn read_page(core: &mut HostCore, connection: ConnectionId, id: &str) -> Vec<String> {
    let session = address(WireProvider::Claude, id);
    let (read, page) = fixtures::read_unopened(core, connection, session);
    assert_eq!(read.len(), 1, "read anew: its process writes it");
    texts(page)
}

#[test]
fn a_followed_transcript_that_changes_tells_only_its_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = state(dir.path());
    let files = sessions(&mut core, dir.path(), &["c-1", "c-2", "s"], &["c-1", "c-2"]);
    let a = connect(&mut core);
    let global = ResourceKey::Global;
    subscribe(
        &mut core,
        a,
        "s",
        vec![
            global(GlobalResource::Root),
            global(GlobalResource::Attention),
            global(GlobalResource::History),
            global(GlobalResource::Projects),
            conversation("c-1"),
            conversation("c-2"),
            conversation("s"),
        ],
    );
    assert!(core.take_resource_changes().is_empty());
    assert_eq!(read_page(&mut core, a, "c-1"), ["first", "reply"]);
    assert!(
        core.take_resource_changes().is_empty(),
        "a read tells nothing"
    );

    // The terminal writes on and the watch reports it.
    write_claude(&files[0], "c-1", &["first", "reply", "second", "again"]);
    core.input(Input::TranscriptChanged(files[0].clone()));
    assert_eq!(
        keys(&core.take_resource_changes()),
        vec![conversation("c-1")]
    );
    assert!(core.take_resource_changes().is_empty(), "told once");
    // Re-read, it shows what was written; reading tells nothing again.
    assert_eq!(
        read_page(&mut core, a, "c-1"),
        ["first", "reply", "second", "again"]
    );
    assert!(core.take_resource_changes().is_empty());

    // A report of saved history nothing writes, or of a file nobody follows, tells nothing.
    core.input(Input::TranscriptChanged(files[2].clone()));
    core.input(Input::TranscriptChanged(dir.path().join("other.jsonl")));
    assert!(core.take_resource_changes().is_empty());
    assert_eq!(run_detail_reads(&mut core), 0, "nothing is read for it");
}

#[test]
fn a_read_out_before_its_transcript_changed_does_not_answer_a_request_after_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = state(dir.path());
    let files = sessions(&mut core, dir.path(), &["c-1"], &["c-1"]);
    let a = connect(&mut core);
    subscribe(&mut core, a, "s", vec![conversation("c-1")]);
    let page = || O::ReadConversation {
        session: address(WireProvider::Claude, "c-1"),
        before: None,
        limit: 50,
    };
    let before = request_of(&core, a, "before", page());
    let mut before = submit(&mut core, before);
    // Written while that read is out: it may have read the file before.
    write_claude(&files[0], "c-1", &["first", "reply", "second", "again"]);
    core.input(Input::TranscriptChanged(files[0].clone()));
    let after = request_of(&core, a, "after", page());
    let mut after = submit(&mut core, after);
    assert_eq!(
        run_detail_reads(&mut core),
        2,
        "the later request reads anew"
    );
    checked(before.try_recv().expect("answered"), "before");
    let shown = texts(checked(after.try_recv().expect("answered"), "after"));
    assert_eq!(shown, ["first", "reply", "second", "again"]);
}

#[test]
fn a_conversation_continued_elsewhere_is_read_again_when_its_transcript_changes() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = state(dir.path());
    let project = project(dir.path(), "project");
    let path = claude_file(dir.path(), &project, "c-1");
    write_claude(&path, "c-1", &["first", "reply"]);
    // A conversation of meerkat's whose process has gone, nowhere shown.
    let session = file_session("c-1", &project, path.clone());
    let index = core
        .agent_chat
        .open_history(
            Provider::Claude,
            &session,
            fixtures::saved(&["first", "reply"]),
        )
        .0;
    assert!(core.agent_chat.sessions[index].ended());
    // A terminal continues it.
    write_claude(&path, "c-1", &["first", "reply", "in the terminal", "ok"]);
    core.input(fixtures::live(
        vec![fixtures::terminal("c-1", &project, true)],
        Vec::new(),
    ));
    assert!(
        core.agent_chat.take_reads().is_empty(),
        "nobody looks at it"
    );
    let a = connect(&mut core);
    let session = address(WireProvider::Claude, &core.service_session_id(index));
    let page = ResourceKey::Session {
        session: session.clone(),
        resource: SessionResource::Conversation,
    };
    subscribe(&mut core, a, "s", vec![page.clone()]);
    assert_eq!(watched(&core), BTreeSet::from([path.clone()]));
    // A watch reports later changes only: what the file holds now is read once followed.
    assert_eq!(fixtures::run_conversation_reads(&mut core).len(), 1);
    assert_eq!(keys(&core.take_resource_changes()), vec![page.clone()]);
    let read = |core: &mut HostCore| {
        texts(ask(
            core,
            a,
            "page",
            O::ReadConversation {
                session: session.clone(),
                before: None,
                limit: 50,
            },
        ))
    };
    assert_eq!(read(&mut core).len(), 4);

    write_claude(
        &path,
        "c-1",
        &["first", "reply", "in the terminal", "ok", "more", "done"],
    );
    core.input(Input::TranscriptChanged(path.clone()));
    assert!(
        core.take_resource_changes().is_empty(),
        "told once it is read, not before"
    );
    assert_eq!(fixtures::run_conversation_reads(&mut core).len(), 1);
    assert_eq!(keys(&core.take_resource_changes()), vec![page]);
    assert_eq!(read(&mut core).len(), 6);
    assert!(core.take_resource_changes().is_empty());
}

#[test]
fn at_most_eight_transcripts_are_followed_and_those_followed_stay() {
    assert_eq!(MAX_FOLLOWED_TRANSCRIPTS, 8);
    let dir = tempfile::tempdir().unwrap();
    let mut core = state(dir.path());
    let ids: Vec<String> = (0..=MAX_FOLLOWED_TRANSCRIPTS)
        .map(|n| format!("c-{n}"))
        .collect();
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let files = sessions(&mut core, dir.path(), &ids, &ids);
    let (a, b) = (connect(&mut core), connect(&mut core));
    // A later client's session waits for a free place: none followed is let go for it.
    subscribe(&mut core, b, "late", vec![conversation(ids[8])]);
    assert_eq!(watched(&core), BTreeSet::from([files[8].clone()]));
    let first: Vec<_> = ids[..8].iter().map(|id| conversation(id)).collect();
    subscribe(&mut core, a, "first", first);
    let followed = watched(&core);
    assert_eq!(followed.len(), MAX_FOLLOWED_TRANSCRIPTS);
    assert!(followed.contains(&files[8]), "followed before them");
    assert!(!followed.contains(&files[7]), "{followed:?}");
    // Beyond the bound a change is not told: its page is told only as its row moves.
    core.input(Input::TranscriptChanged(files[7].clone()));
    assert!(core.take_resource_changes().is_empty());
    // A place frees up: the session waiting is followed.
    unsubscribe(&mut core, b, "late");
    assert!(watched(&core).contains(&files[7]));
    assert_eq!(watched(&core).len(), MAX_FOLLOWED_TRANSCRIPTS);
    core.input(Input::TranscriptChanged(files[7].clone()));
    assert_eq!(
        keys(&core.take_resource_changes()),
        vec![conversation(ids[7])]
    );
}
