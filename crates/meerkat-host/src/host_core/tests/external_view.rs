//! Sessions another process runs or holds (a terminal, the Codex app, a thread on Codex's
//! shared daemon), as clients see them over the protocol: listed read-only with where and
//! since when, read from the file that process writes and followed while subscribed to,
//! forked now or once their turn has ended; and the Host's own conversations such a process
//! continues, takes over, lets go of, or shares on the daemon.

use super::fixtures::{
    self, acknowledged, address, failure, look_at, owned, page_texts, read_unopened, request,
    submitted,
};
use super::publication::{keys, subscribe};
use super::*;
use crate::application::ConnectionId;
use crate::{
    agent_chat::Start,
    session_list::{RowKind, RowStatus},
};
use crate::{
    agent_history::{Job, Loaded, Origin, Session},
    daemon::DaemonSnapshot,
    live::{ClaudeLive, CodexLive, LiveSnapshot, Place},
    runtime::{Provider, RuntimePaths},
};
use codex_app_server::{DaemonThread, ThreadStatus};
use meerkat_protocol::view::{
    ClientOperation as O, ClientReplyPayload as R, DeferredForkIntent, DeferredForkState,
    NoticeLocation, ObservationOperation as Ob, SessionAddress, SessionOperation,
    SessionOriginKind, SessionSummary, SubmitMode,
};
use std::collections::BTreeSet;

/// An English Host whose Agents' config directory is `<dir>/agent-home`, its login
/// environment known; no client is connected yet.
fn external_state(dir: &Path) -> HostCore {
    let mut core = HostCore::new(CoreOptions {
        locale: crate::language::Language::English.resolve(None),
        ..fixtures::options(dir)
    });
    core.provider_root_override = Some(dir.join("agent-home"));
    core.login_env = LoginEnvStatus::Ready;
    core
}

/// Where Claude Code keeps session `id` of a terminal in `cwd`.
pub(super) fn claude_file(dir: &Path, cwd: &Path, id: &str) -> PathBuf {
    let project: String = cwd
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    dir.join("agent-home/projects")
        .join(project)
        .join(format!("{id}.jsonl"))
}

/// Saves Claude session `id` at `path` as `texts`, alternately the user's and the Agent's.
pub(super) fn write_claude(path: &Path, id: &str, texts: &[&str]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let rows: String = texts
        .iter()
        .enumerate()
        .map(|(i, text)| {
            let parent = match i {
                0 => serde_json::Value::Null,
                i => format!("m{}", i - 1).into(),
            };
            let row = if i % 2 == 0 {
                serde_json::json!({"type":"user","uuid":format!("m{i}"),"parentUuid":parent,
                    "sessionId":id,"message":{"content":text}})
            } else {
                serde_json::json!({"type":"assistant","uuid":format!("m{i}"),"parentUuid":parent,
                    "sessionId":id,"message":{"content":[{"type":"text","text":text}]}})
            };
            format!("{row}\n")
        })
        .collect();
    std::fs::write(path, rows).unwrap();
}

fn key(id: &str) -> crate::session_marks::Key {
    (Provider::Claude, id.into())
}

fn row(core: &HostCore, key: &crate::session_marks::Key) -> (RowKind, RowStatus) {
    let rows = core.session_rows(std::time::SystemTime::now());
    let row = rows
        .iter()
        .find(|row| &row.key == key)
        .unwrap_or_else(|| panic!("{key:?} not listed: {rows:#?}"));
    (row.kind, row.status)
}

/// Session `id` (its address, or its native id) as connection `c` reads it in the snapshot.
fn summary(core: &mut HostCore, c: ConnectionId, id: &str) -> SessionSummary {
    fixtures::row(&fixtures::snapshot(core, c), id).clone()
}

/// Milliseconds since the epoch, as the protocol says when something began.
fn ms(at: std::time::SystemTime) -> i64 {
    at.duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

pub(super) fn project(dir: &Path, name: &str) -> PathBuf {
    let project = dir.join(name);
    std::fs::create_dir_all(&project).unwrap();
    project
}

fn chat_id(core: &HostCore, index: usize) -> String {
    core.agent_chat.sessions[index].session.id.clone()
}

/// A listed Claude session `id` in `cwd`, saved at `path`.
pub(super) fn file_session(id: &str, cwd: &Path, path: PathBuf) -> Session {
    Session {
        provider: Provider::Claude,
        id: id.into(),
        title: "t".into(),
        cwd: cwd.to_string_lossy().into_owned(),
        source: None,
        source_raw: None,
        origin: Origin::File(path),
        updated: std::time::UNIX_EPOCH,
    }
}

/// `provider`'s session `id` in `cwd` titled "Fix the build", saved at `path`.
fn titled(provider: Provider, id: &str, cwd: &Path, path: &Path) -> Session {
    Session {
        provider,
        id: id.into(),
        title: "Fix the build".into(),
        cwd: cwd.to_string_lossy().into_owned(),
        source: None,
        source_raw: None,
        origin: Origin::File(path.to_path_buf()),
        updated: std::time::UNIX_EPOCH,
    }
}

/// The Host's conversation of saved session `session`, listed, which `c` resumes without a
/// message: its saved session is read, and no process runs it.
fn reopened(core: &mut HostCore, c: ConnectionId, session: Session) -> usize {
    let (provider, id) = (session.provider, session.id.clone());
    fixtures::list(core, session);
    let resume = O::Sessions(SessionOperation::Resume {
        session: address(provider, &id),
        input: None,
    });
    let reply = request(core, c, &format!("resume-{id}"), resume);
    assert!(acknowledged(&reply), "{reply:?}");
    assert_eq!(
        fixtures::run_conversation_reads(core).len(),
        1,
        "resuming reads it"
    );
    let index = core.agent_chat.native(provider, &id).expect("opened");
    assert!(core.agent_chat.sessions[index].ended());
    index
}

#[test]
fn a_conversation_continued_in_a_terminal_is_alive_there() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = external_state(dir.path());
    let project = project(dir.path(), "project");
    let path = claude_file(dir.path(), &project, "c-1");
    write_claude(&path, "c-1", &["first", "reply"]);
    let c = fixtures::desktop(&mut core);
    let index = reopened(
        &mut core,
        c,
        titled(Provider::Claude, "c-1", &project, &path),
    );
    assert!(!core.facts().conversation_alive(index));
    let before = summary(&mut core, c, "c-1");
    assert!(!before.state.read_only);
    assert_eq!(
        before.presentation.unwrap().location,
        NoticeLocation::Meerkat
    );
    let t0 = std::time::UNIX_EPOCH + Duration::from_secs(100);
    let t1 = std::time::UNIX_EPOCH + Duration::from_secs(160);
    core.input(fixtures::live(
        vec![ClaudeLive {
            waiting: true,
            turn_since: Some(t0),
            waiting_since: Some(t1),
            ..fixtures::terminal("c-1", &project, true)
        }],
        Vec::new(),
    ));
    // The Host knows what runs there, and since when.
    assert!(core.facts().continued_elsewhere(index));
    let live = &core.live;
    assert_eq!(live.status(Provider::Claude, "c-1"), Some(true));
    assert!(live.waiting(Provider::Claude, "c-1"));
    assert_eq!(live.turn_since(Provider::Claude, "c-1"), Some(t0));
    assert_eq!(live.waiting_since(Provider::Claude, "c-1"), Some(t1));
    assert!(core.facts().conversation_alive(index));
    // Clients read it held in the terminal, taking nothing, and what runs there, since when,
    // as a session running elsewhere says it: waiting on the user there.
    let after = summary(&mut core, c, "c-1");
    assert!(after.state.read_only);
    assert_eq!(
        after.presentation.unwrap().location,
        NoticeLocation::Terminal
    );
    let state = &after.state;
    assert!(
        !state.running && state.waiting_input && !state.waiting_approval,
        "{state:?}"
    );
    assert_eq!(state.running_since_ms, Some(ms(t0)));
    assert_eq!(state.waiting_since_ms, Some(ms(t1)));
    // Its turn there goes on: running, since when it began.
    core.input(fixtures::live(
        vec![ClaudeLive {
            turn_since: Some(t0),
            ..fixtures::terminal("c-1", &project, true)
        }],
        Vec::new(),
    ));
    let state = summary(&mut core, c, "c-1").state;
    assert!(state.running && !state.waiting_input, "{state:?}");
    assert_eq!(
        (state.running_since_ms, state.waiting_since_ms),
        (Some(ms(t0)), None)
    );
}

#[test]
fn a_session_running_elsewhere_says_when_its_turn_and_wait_began() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = external_state(dir.path());
    let project = project(dir.path(), "project");
    let path = claude_file(dir.path(), &project, "s");
    write_claude(&path, "s", &["first", "reply"]);
    let session = file_session("s", &project, path);
    let t0 = std::time::UNIX_EPOCH + Duration::from_secs(100);
    let t1 = std::time::UNIX_EPOCH + Duration::from_secs(160);
    core.input(fixtures::live(
        vec![ClaudeLive {
            waiting: true,
            turn_since: Some(t0),
            waiting_since: Some(t1),
            ..fixtures::terminal("s", &project, false)
        }],
        Vec::new(),
    ));
    fixtures::load(&mut core, &[session]);
    let c = fixtures::connect(&mut core);
    let live = summary(&mut core, c, "s");
    assert_eq!(
        live.presentation.as_ref().unwrap().kind,
        SessionOriginKind::External
    );
    assert!(live.state.read_only);
    assert!(!live.state.running && live.state.waiting_input);
    assert_eq!(live.state.running_since_ms, Some(ms(t0)));
    assert_eq!(live.state.waiting_since_ms, Some(ms(t1)));
    core.input(Input::LiveChanged(LiveSnapshot::default()));
    let ended = summary(&mut core, c, "s");
    assert_eq!(
        ended.presentation.as_ref().unwrap().kind,
        SessionOriginKind::History
    );
    assert!(!ended.state.running && !ended.state.waiting_input);
    assert_eq!(
        (ended.state.running_since_ms, ended.state.waiting_since_ms),
        (None, None)
    );
}

#[test]
fn terminal_claude_session_is_viewed_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = external_state(dir.path());
    let project = project(dir.path(), "project");
    let path = claude_file(dir.path(), &project, "s");
    write_claude(&path, "s", &["first", "reply"]);
    core.input(fixtures::live(
        vec![fixtures::terminal("s", &project, true)],
        Vec::new(),
    ));
    let session = Session {
        provider: Provider::Claude,
        id: "s".into(),
        title: "t".into(),
        cwd: project.to_string_lossy().into_owned(),
        source: None,
        source_raw: None,
        origin: Origin::File(path.clone()),
        updated: std::time::UNIX_EPOCH,
    };
    fixtures::load(&mut core, &[session]);
    let c = fixtures::connect(&mut core);
    let (read, page) = read_unopened(&mut core, c, address(Provider::Claude, "s"));
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].origin, Origin::File(path));
    assert_eq!(page_texts(page), ["first", "reply"]);
    let listed = summary(&mut core, c, "s");
    assert!(listed.state.read_only && listed.state.running);
    assert!(!listed.capabilities.send);
    assert_eq!(
        row(&core, &key("s")),
        (RowKind::External(Place::Terminal), RowStatus::Running)
    );
    assert!(core.agent_chat.sessions.is_empty(), "read, not opened");
    assert!(core.agent_chat.take_jobs().is_empty(), "nothing joins it");
}

#[test]
fn unlisted_sessions_elsewhere_keep_the_date_first_seen() {
    use std::time::{Duration, SystemTime};
    let dir = tempfile::tempdir().unwrap();
    let mut core = external_state(dir.path());
    let project = project(dir.path(), "project");
    let before = SystemTime::now();
    core.input(fixtures::live(
        vec![fixtures::terminal("c-1", &project, false)],
        Vec::new(),
    ));
    core.input(fixtures::daemon(&project, &[("t-1", ThreadStatus::Idle)]));
    let seen = SystemTime::now();
    let dated = |core: &HostCore, now: SystemTime| {
        let rows = core.session_rows(now);
        [key("c-1"), codex_key("t-1")].map(|key| {
            rows.iter()
                .find(|row| row.key == key)
                .unwrap_or_else(|| panic!("{key:?} not listed: {rows:#?}"))
                .updated
        })
    };
    let first = dated(&core, seen);
    assert!(
        first.iter().all(|at| (before..=seen).contains(at)),
        "{first:?}"
    );
    // Not `now`: a later projection is the same, so the catalog stays unchanged.
    assert_eq!(dated(&core, seen + Duration::from_secs(60)), first);

    // Gone and back: dated anew.
    core.input(fixtures::live(Vec::new(), Vec::new()));
    let back = SystemTime::now();
    core.input(fixtures::live(
        vec![fixtures::terminal("c-1", &project, false)],
        Vec::new(),
    ));
    let [claude, codex] = dated(&core, back + Duration::from_secs(60));
    assert!(claude >= back);
    assert_eq!(codex, first[1], "the daemon still holds it");
}

/// A session a terminal runs, which no listing names yet, is read from the file the terminal
/// writes without the Host opening it, and followed while a client subscribes to it.
#[test]
fn external_session_shows_live_transcript_and_rereads_on_change() {
    let dir = tempfile::tempdir().unwrap();
    let project = project(dir.path(), "project");
    let mut core = external_state(dir.path());
    let path = claude_file(dir.path(), &project, "c-1");
    write_claude(&path, "c-1", &["first", "reply"]);
    core.input(fixtures::live(
        vec![fixtures::terminal("c-1", &project, true)],
        Vec::new(),
    ));
    let c = fixtures::connect(&mut core);
    let session = address(Provider::Claude, "c-1");
    let page = fixtures::conversation_key(session.clone());
    subscribe(&mut core, c, "s", vec![page.clone()]);
    core.take_resource_changes();
    assert_eq!(core.watched_transcripts(), BTreeSet::from([path.clone()]));
    // Its watch never climbs above Claude's config directory.
    assert_eq!(core.watch_boundary(&path), dir.path().join("agent-home"));
    // Reading it makes no conversation of it: it reads what the terminal saves.
    let (read, first) = read_unopened(&mut core, c, session.clone());
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].origin, Origin::File(path.clone()));
    assert_eq!(page_texts(first), ["first", "reply"]);
    assert!(core.agent_chat.sessions.is_empty());
    assert_eq!(
        row(&core, &key("c-1")).0,
        RowKind::External(Place::Terminal)
    );

    // The terminal writes on and the watcher reports it: its page is told, and read anew.
    write_claude(&path, "c-1", &["first", "reply", "second", "again"]);
    core.input(Input::TranscriptChanged(path.clone()));
    assert_eq!(keys(&core.take_resource_changes()), vec![page.clone()]);
    let (_, again) = read_unopened(&mut core, c, session);
    assert_eq!(page_texts(again).len(), 4);
    // A late report of a file nobody follows tells and reads nothing.
    core.input(Input::TranscriptChanged(dir.path().join("other.jsonl")));
    assert!(core.take_resource_changes().is_empty());
    assert!(fixtures::run_detail_reads(&mut core).is_empty());

    // No longer subscribed to, it is let go.
    let unsubscribe =
        O::Subscriptions(meerkat_protocol::view::SubscriptionOperation::Unsubscribe {
            subscription_id: "s".into(),
        });
    assert!(acknowledged(&request(&mut core, c, "unsub", unsubscribe)));
    assert!(core.watched_transcripts().is_empty());
}

/// A conversation of the Host's continued elsewhere is read again as its transcript changes,
/// one read at a time: changes while a read is out are read once it is back.
#[test]
fn rereads_do_not_pile_up() {
    let dir = tempfile::tempdir().unwrap();
    let project = project(dir.path(), "project");
    let mut core = external_state(dir.path());
    let none = RuntimePaths::default();
    let other = claude_file(dir.path(), &project, "c-2");
    write_claude(&other, "c-2", &["one", "two"]);
    let c = fixtures::connect(&mut core);
    let index = reopened(
        &mut core,
        c,
        titled(Provider::Claude, "c-2", &project, &other),
    );
    let page = fixtures::conversation_key(address(Provider::Claude, "c-2"));
    subscribe(&mut core, c, "s", vec![page]);
    core.input(fixtures::live(
        vec![fixtures::terminal("c-2", &project, true)],
        Vec::new(),
    ));
    let out = core.agent_chat.take_reads();
    assert_eq!(out.len(), 1, "following it reads it");
    let read = out.into_iter().next().unwrap().run(&none, &none);
    write_claude(&other, "c-2", &["one", "two", "three", "four"]);
    core.input(Input::TranscriptChanged(other.clone()));
    core.input(Input::TranscriptChanged(other.clone()));
    assert!(!core.agent_chat.has_pending_reads(), "one read at a time");
    core.input(Input::AgentHistoryLoaded(read));
    let count = |core: &HostCore| core.agent_chat.sessions[index].transcript.messages.len();
    assert_eq!(count(&core), 2);
    assert_eq!(
        fixtures::run_conversation_reads(&mut core).len(),
        1,
        "one follow-up"
    );
    assert_eq!(count(&core), 4);
    assert!(!core.agent_chat.has_pending_reads());
}

#[test]
fn codex_external_view_reads_the_rollout_not_app_server() {
    let dir = tempfile::tempdir().unwrap();
    let project = project(dir.path(), "project");
    let cwd = project.to_string_lossy().into_owned();
    let mut core = external_state(dir.path());
    let rollout = |id: &str, prompt: &str| {
        let path = dir.path().join(format!(
            "agent-home/sessions/2026/10/18/rollout-2026-10-18T01-02-03-{id}.jsonl"
        ));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let rows = [
            serde_json::json!({"type":"session_meta","payload":{"id":id,"cwd":cwd,"source":"cli"}}),
            serde_json::json!({"type":"event_msg","payload":{"type":"user_message","message":prompt}}),
            serde_json::json!({"type":"event_msg","payload":{"type":"agent_message","message":"On it"}}),
        ];
        let text: String = rows.iter().map(|row| format!("{row}\n")).collect();
        std::fs::write(&path, text).unwrap();
        path
    };
    let (first, second) = (
        rollout("t-1", "Fix the build"),
        rollout("t-2", "Second thread"),
    );
    // Listed through app-server, as Codex Desktop lists it.
    fixtures::load(
        &mut core,
        &[Session {
            provider: Provider::Codex,
            id: "t-1".into(),
            title: "Listed title".into(),
            cwd: cwd.clone(),
            source: None,
            source_raw: None,
            origin: Origin::AppServer,
            updated: std::time::UNIX_EPOCH,
        }],
    );
    let held = |id: &str, rollout: &Path| CodexLive {
        session: None,
        thread_id: id.into(),
        running: true,
        rollout: Some(rollout.to_path_buf()),
        ..Default::default()
    };
    core.input(Input::LiveChanged(LiveSnapshot {
        agy_present: Default::default(),
        agy_running: Default::default(),
        claude: Vec::new(),
        codex: vec![held("t-1", &first), held("t-2", &second)],
    }));
    let c = fixtures::connect(&mut core);
    let (read, page) = read_unopened(&mut core, c, address(Provider::Codex, "t-1"));
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].origin, Origin::File(first.clone()));
    assert_eq!(read[0].title, "Listed title");
    assert_eq!(page_texts(page), ["Fix the build", "On it"]);
    let thread = fixtures::conversation_key(address(Provider::Codex, "t-1"));
    subscribe(&mut core, c, "s", vec![thread]);
    assert_eq!(core.watched_transcripts(), BTreeSet::from([first]));
    // A thread the listing lacks is described by its rollout.
    let (read, _) = read_unopened(&mut core, c, address(Provider::Codex, "t-2"));
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].origin, Origin::File(second));
    assert_eq!(
        (read[0].title.as_str(), read[0].cwd.as_str()),
        ("Second thread", cwd.as_str())
    );
}

/// A transcript its process has briefly removed, emptied or cut short is not taken for the
/// session's end: gone, the read fails, and what was read before is the client's to keep;
/// emptied or cut short, what was read before comes back, said to be stale. A terminal's
/// transcript not written yet is awaited in its project's folder.
#[test]
fn an_unreadable_transcript_is_read_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let project = project(dir.path(), "project");
    let fresh = self::project(dir.path(), "fresh");
    let mut core = external_state(dir.path());
    let path = claude_file(dir.path(), &project, "c-1");
    write_claude(&path, "c-1", &["first", "reply"]);
    core.input(fixtures::live(
        vec![
            fixtures::terminal("c-1", &project, true),
            fixtures::terminal("c-2", &fresh, true),
        ],
        Vec::new(),
    ));
    let c = fixtures::connect(&mut core);
    let session = address(Provider::Claude, "c-1");
    let page = |core: &mut HostCore| {
        let (read, page) = read_unopened(core, c, session.clone());
        assert_eq!(read.len(), 1, "read anew: its process writes it");
        page
    };
    assert_eq!(page_texts(page(&mut core)), ["first", "reply"]);
    // Briefly gone (rotated), emptied, then cut short.
    std::fs::remove_file(&path).unwrap();
    assert_eq!(failure(&page(&mut core)), "read_failed");
    std::fs::write(&path, "").unwrap();
    let R::Conversation(emptied) = page(&mut core) else {
        panic!("a page")
    };
    assert!(emptied.stale);
    assert_eq!(page_texts(R::Conversation(emptied)), ["first", "reply"]);
    write_claude(&path, "c-1", &["first"]);
    let R::Conversation(cut) = page(&mut core) else {
        panic!("a page")
    };
    assert!(cut.stale);
    assert_eq!(page_texts(R::Conversation(cut)), ["first", "reply"]);
    // Readable again: the latest messages.
    write_claude(&path, "c-1", &["first", "reply", "second"]);
    let R::Conversation(again) = page(&mut core) else {
        panic!("a page")
    };
    assert!(!again.stale);
    assert_eq!(
        page_texts(R::Conversation(again)),
        ["first", "reply", "second"]
    );

    // A terminal whose transcript is not written yet: its project file is awaited.
    let awaited = claude_file(dir.path(), &fresh, "c-2");
    let waiting = fixtures::conversation_key(address(Provider::Claude, "c-2"));
    subscribe(&mut core, c, "s", vec![waiting.clone()]);
    assert_eq!(
        core.watched_transcripts(),
        BTreeSet::from([awaited.clone()])
    );
    core.take_resource_changes();
    let (_, unread) = read_unopened(&mut core, c, address(Provider::Claude, "c-2"));
    assert_eq!(failure(&unread), "read_failed");
    write_claude(&awaited, "c-2", &["hello"]);
    core.input(Input::TranscriptChanged(awaited));
    assert_eq!(keys(&core.take_resource_changes()), vec![waiting]);
    let (_, written) = read_unopened(&mut core, c, address(Provider::Claude, "c-2"));
    assert_eq!(page_texts(written), ["hello"]);
}

/// The fork ids of a page of a session running elsewhere are those after its turns that have
/// ended; a Fork through one reads the session as saved by its first message.
#[test]
fn a_session_running_elsewhere_forks_from_a_turn_that_has_ended() {
    let dir = tempfile::tempdir().unwrap();
    let project = project(dir.path(), "project");
    let mut core = external_state(dir.path());
    let path = claude_file(dir.path(), &project, "c-1");
    write_claude(&path, "c-1", &["first", "reply", "second", "again"]);
    fixtures::load(
        &mut core,
        &[titled(Provider::Claude, "c-1", &project, &path)],
    );
    // Its last turn still runs in the terminal: no place to fork yet.
    core.input(fixtures::live(
        vec![fixtures::terminal("c-1", &project, true)],
        Vec::new(),
    ));
    let c = fixtures::connect(&mut core);
    let session = address(Provider::Claude, "c-1");
    let R::Conversation(page) = read_unopened(&mut core, c, session.clone()).1 else {
        panic!("a page")
    };
    let fork_ids: Vec<_> = page
        .transcript
        .messages
        .iter()
        .map(|m| m.fork_id.as_deref())
        .collect();
    assert_eq!(fork_ids, [None, Some("m1"), None, None]);
    let fork = |core: &mut HostCore, id: &str, through: &str| {
        let fork = O::Sessions(SessionOperation::Fork {
            session: session.clone(),
            through: Some(through.into()),
            input: submitted("try this"),
        });
        request(core, c, id, fork)
    };
    // Neither ends a turn here: taken before the session is read, each first message finds
    // so once it has read it, and does not go.
    for (id, through) in [("m3", "m3"), ("m0", "m0")] {
        let taken = fork(&mut core, id, through);
        assert!(acknowledged(&taken), "{taken:?}");
    }
    assert_eq!(core.agent_chat.sessions.len(), 2);
    fixtures::run_conversation_reads(&mut core);
    assert!(core.agent_chat.take_jobs().is_empty(), "no worker starts");
    for (index, id) in [(0, "m3"), (1, "m0")] {
        let session = fixtures::owned(&core, index);
        let input = fixtures::input_record(&mut core, c, &session, id);
        assert_eq!(input.status, meerkat_protocol::view::InputState::Failed);
        let error = input.error.expect("why it did not go");
        assert_eq!(error.code, "fork_point_unavailable");
    }
    let opened = fork(&mut core, "m1", "m1");
    assert!(acknowledged(&opened), "{opened:?}");
    let fork = core.agent_chat.sessions.len() - 1;
    let texts = |core: &HostCore| -> Vec<String> {
        let messages = &core.agent_chat.sessions[fork].transcript.messages;
        messages.iter().map(|m| m.text.clone()).collect()
    };
    // Its first message reads the original as saved by then, through where it branches.
    assert_eq!(fixtures::run_conversation_reads(&mut core).len(), 1);
    assert_eq!(texts(&core), ["first", "reply", "try this"]);
    let jobs = core.agent_chat.take_jobs();
    assert_eq!(jobs[0].start, Start::Fork("c-1".into(), Some("m1".into())));
}

/// A session a terminal holds idle takes no message; a Fork of it runs where it does, from
/// what the terminal has saved by its first message.
#[test]
fn idle_external_session_is_forked_by_its_button() {
    let dir = tempfile::tempdir().unwrap();
    let project = project(dir.path(), "project");
    let mut core = external_state(dir.path());
    let path = claude_file(dir.path(), &project, "c-1");
    write_claude(&path, "c-1", &["first", "reply"]);
    fixtures::load(
        &mut core,
        &[titled(Provider::Claude, "c-1", &project, &path)],
    );
    core.input(fixtures::live(
        vec![fixtures::terminal("c-1", &project, false)],
        Vec::new(),
    ));
    let c = fixtures::desktop(&mut core);
    let session = address(Provider::Claude, "c-1");
    let listed = summary(&mut core, c, "c-1");
    assert!(listed.state.read_only && !listed.state.running);
    assert!(listed.capabilities.fork);
    // It takes no messages.
    let sent = fixtures::submit_input(&mut core, c, "send", &session, "try this", SubmitMode::Send);
    assert_eq!(failure(&sent), "external_control_unsupported");
    assert!(core.agent_chat.sessions.is_empty());
    assert!(!core.agent_chat.has_pending_jobs() && !core.agent_chat.has_pending_reads());

    // Its first message shows the original as the terminal has saved it by then.
    write_claude(&path, "c-1", &["first", "reply", "in the terminal", "ok"]);
    let fork = O::Sessions(SessionOperation::Fork {
        session,
        through: None,
        input: submitted("try this"),
    });
    let opened = request(&mut core, c, "fork", fork);
    assert!(acknowledged(&opened), "{opened:?}");
    assert_eq!(
        core.agent_chat.sessions.len(),
        1,
        "only the Fork is meerkat's"
    );
    let fork = 0;
    let chat = &core.agent_chat.sessions[fork];
    assert_eq!(
        chat.title(crate::language::Locale::English),
        "Fix the build (Fork)"
    );
    assert!(!chat.fork_offer);
    let read = fixtures::run_conversation_reads(&mut core);
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].id, "c-1");
    assert_eq!(read[0].origin, Origin::File(path));
    let jobs = core.agent_chat.take_jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].start, Start::Fork("c-1".into(), None));
    assert_eq!(
        core.agent_chat.sessions[fork].session.cwd,
        project.to_string_lossy(),
        "the Fork runs where the original does"
    );
    let texts: Vec<_> = core.agent_chat.sessions[fork]
        .transcript
        .messages
        .iter()
        .map(|m| m.text.as_str())
        .collect();
    assert_eq!(
        texts,
        ["first", "reply", "in the terminal", "ok", "try this"]
    );
    // The original stays the terminal's; the Fork is a new row of meerkat's.
    assert_eq!(
        row(&core, &key("c-1")).0,
        RowKind::External(Place::Terminal)
    );
    let fork_key = (Provider::Claude, chat_id(&core, fork));
    assert_eq!(
        row(&core, &fork_key),
        (RowKind::Owned(ConversationId(fork)), RowStatus::Running)
    );
}

/// The deferred Fork `id` that `c` asks for of `session`, once its turn ends.
fn defer(
    core: &mut HostCore,
    c: ConnectionId,
    id: &str,
    session: SessionAddress,
) -> DeferredForkIntent {
    let defer = O::Observe(Ob::DeferFork {
        session,
        through: None,
    });
    intent(request(core, c, id, defer))
}

/// Deferred Fork `id` of `c`, as `c` reads it now.
fn intent_of(core: &mut HostCore, c: ConnectionId, id: &str) -> DeferredForkIntent {
    let read = O::Observe(Ob::ReadDeferredFork {
        intent_id: id.into(),
    });
    intent(request(core, c, "read-intent", read))
}

fn intent(payload: R) -> DeferredForkIntent {
    match payload {
        R::DeferredFork(intent) => *intent,
        other => panic!("not a deferred fork: {other:?}"),
    }
}

/// While a session runs a turn elsewhere, a Fork now forks through its last turn that has
/// ended, leaving what runs, once its first message has read the session as saved; with no
/// turn ended yet, that message has nothing to fork and waits, saying so. A Fork once it
/// finishes waits, opening nothing.
#[test]
fn running_external_session_offers_wait_or_fork_now() {
    let dir = tempfile::tempdir().unwrap();
    let project = project(dir.path(), "project");
    let mut core = external_state(dir.path());
    write_claude(
        &claude_file(dir.path(), &project, "c-1"),
        "c-1",
        &["first", "reply", "second", "again"],
    );
    write_claude(
        &claude_file(dir.path(), &project, "c-2"),
        "c-2",
        &["first", "reply"],
    );
    core.input(fixtures::live(
        vec![
            fixtures::terminal("c-1", &project, true),
            fixtures::terminal("c-2", &project, true),
        ],
        Vec::new(),
    ));
    let c = fixtures::desktop(&mut core);
    let running = summary(&mut core, c, "c-1");
    assert!(running.state.running && running.capabilities.fork);
    let fork_now = |core: &mut HostCore, id: &str, text: &str| {
        let now = O::Sessions(SessionOperation::Fork {
            session: address(Provider::Claude, id),
            through: None,
            input: submitted(text),
        });
        request(core, c, id, now)
    };
    // Fork now: through the turn that has ended.
    let opened = fork_now(&mut core, "c-1", "now please");
    assert!(acknowledged(&opened), "{opened:?}");
    fixtures::run_conversation_reads(&mut core);
    let jobs = core.agent_chat.take_jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].start, Start::Fork("c-1".into(), Some("m1".into())));
    let texts = |core: &HostCore, index: usize| -> Vec<String> {
        let chat = &core.agent_chat.sessions[index];
        chat.transcript
            .messages
            .iter()
            .map(|m| m.text.clone())
            .collect()
    };
    assert_eq!(texts(&core, 0), ["first", "reply", "now please"]);
    // No turn of c-2 has ended: nothing to fork yet.
    let opened = fork_now(&mut core, "c-2", "too soon");
    assert!(acknowledged(&opened), "{opened:?}");
    fixtures::run_conversation_reads(&mut core);
    assert!(core.agent_chat.take_jobs().is_empty(), "no worker starts");
    let fork = &core.agent_chat.sessions[1];
    let error = fork.shown_error().expect("it says why");
    assert_eq!(error.code(), "fork_unavailable");
    assert!(!fork.busy);
    // The message did not go, and its record says why.
    let session = fixtures::owned(&core, 1);
    let input = fixtures::input_record(&mut core, c, &session, "c-2");
    assert_eq!(input.status, meerkat_protocol::view::InputState::Failed);
    let error = input.error.expect("why it did not go");
    assert_eq!(error.code, "fork_unavailable");

    // Fork when it finishes: nothing opens yet.
    let waiting = defer(&mut core, c, "w1", address(Provider::Claude, "c-1"));
    assert_eq!(waiting.state, DeferredForkState::Waiting);
    assert_eq!(core.agent_chat.sessions.len(), 2, "nothing forked yet");
    // One wait at a time is the desktop's: the Host keeps each intent asked for.
    let other = defer(&mut core, c, "w2", address(Provider::Claude, "c-2"));
    assert_eq!(other.state, DeferredForkState::Waiting);
    assert_eq!(
        intent_of(&mut core, c, "w1").state,
        DeferredForkState::Waiting
    );
}

/// A Fork waiting for a session running elsewhere keeps the Host busy for maintenance: the
/// wait lives in the Host's memory alone, and a restart would lose it. Ready, for the client
/// to make, it no longer does.
#[test]
fn a_waiting_deferred_fork_keeps_the_host_busy() {
    let dir = tempfile::tempdir().unwrap();
    let project = project(dir.path(), "project");
    let mut core = external_state(dir.path());
    write_claude(
        &claude_file(dir.path(), &project, "c-1"),
        "c-1",
        &["first", "reply"],
    );
    core.input(fixtures::live(
        vec![fixtures::terminal("c-1", &project, true)],
        Vec::new(),
    ));
    let c = fixtures::desktop(&mut core);
    assert!(core.busy_reasons().is_empty(), "{:?}", core.busy_reasons());
    let made = defer(&mut core, c, "w", address(Provider::Claude, "c-1"));
    assert_eq!(made.state, DeferredForkState::Waiting);
    assert_eq!(core.busy_reasons(), ["deferred_fork"]);
    // The terminal exits.
    core.input(fixtures::live(Vec::new(), Vec::new()));
    assert_eq!(intent_of(&mut core, c, "w").state, DeferredForkState::Ready);
    assert!(core.busy_reasons().is_empty(), "{:?}", core.busy_reasons());
}

/// A deferred Fork of a session running elsewhere is ready once that session stops running
/// (its turn ended, or its process exited); cancelled, it never is. The Fork itself is made
/// with the message it is committed with.
#[test]
fn a_waiting_fork_is_ready_once_the_original_stops_and_cancel_ends_the_wait() {
    let dir = tempfile::tempdir().unwrap();
    let project = project(dir.path(), "project");
    let waiting = |id: &str| {
        let mut core = external_state(dir.path());
        write_claude(
            &claude_file(dir.path(), &project, id),
            id,
            &["first", "reply"],
        );
        core.input(fixtures::live(
            vec![fixtures::terminal(id, &project, true)],
            Vec::new(),
        ));
        let c = fixtures::desktop(&mut core);
        let made = defer(&mut core, c, "w", address(Provider::Claude, id));
        assert_eq!(made.state, DeferredForkState::Waiting);
        (core, c, made)
    };

    // The terminal exits.
    let (mut core, c, _) = waiting("c-1");
    core.input(fixtures::live(
        vec![fixtures::terminal("c-1", &project, true)],
        Vec::new(),
    ));
    assert_eq!(
        intent_of(&mut core, c, "w").state,
        DeferredForkState::Waiting
    );
    assert!(
        core.agent_chat.sessions.is_empty(),
        "still running: no Fork"
    );
    core.input(fixtures::live(Vec::new(), Vec::new()));
    let ready = intent_of(&mut core, c, "w");
    assert_eq!(ready.state, DeferredForkState::Ready);
    assert!(core.agent_chat.sessions.is_empty(), "made once committed");
    assert!(!core.agent_chat.has_pending_jobs());
    assert_eq!(row(&core, &key("c-1")).0, RowKind::Ended);
    let commit = O::Observe(Ob::CommitDeferredFork {
        intent_id: "w".into(),
        expected_revision: ready.revision,
        input: submitted("after you"),
    });
    let done = intent(request(&mut core, c, "commit", commit));
    assert_eq!(done.state, DeferredForkState::Consumed);
    let fork = core
        .conversation_index(&done.result_session.unwrap())
        .unwrap();
    assert_eq!(fixtures::run_conversation_reads(&mut core)[0].id, "c-1");
    let jobs = core.agent_chat.take_jobs();
    assert_eq!(jobs[0].start, Start::Fork("c-1".into(), None));
    let fork_key = (Provider::Claude, chat_id(&core, fork));
    assert_eq!(
        row(&core, &fork_key),
        (RowKind::Owned(ConversationId(fork)), RowStatus::Running)
    );

    // The turn ends while the terminal stays.
    let (mut core, c, _) = waiting("c-2");
    core.input(fixtures::live(
        vec![fixtures::terminal("c-2", &project, false)],
        Vec::new(),
    ));
    assert_eq!(intent_of(&mut core, c, "w").state, DeferredForkState::Ready);
    assert!(core.agent_chat.sessions.is_empty());
    assert!(!core.agent_chat.has_pending_jobs());

    // Cancel: no Fork.
    let (mut core, c, made) = waiting("c-3");
    let cancel = O::Observe(Ob::CancelDeferredFork {
        intent_id: "w".into(),
        expected_revision: made.revision,
    });
    let cancelled = intent(request(&mut core, c, "cancel", cancel));
    assert_eq!(cancelled.state, DeferredForkState::Cancelled);
    core.input(fixtures::live(Vec::new(), Vec::new()));
    assert_eq!(
        intent_of(&mut core, c, "w").state,
        DeferredForkState::Cancelled
    );
    assert!(core.agent_chat.sessions.is_empty());
    assert!(!core.agent_chat.has_pending_reads());
}

/// Whether `job`'s worker was told to let its process go since the last call.
fn yields(job: &mut crate::agent_chat::Job) -> bool {
    std::iter::from_fn(|| job.commands.try_recv().ok())
        .any(|command| matches!(command, crate::agent_chat::Command::Yield))
}

/// `c` resumes ended Claude session `c-1` of `<dir>/project` with a message and looks at it;
/// the Host runs it in a process named `pid`.
fn resumed(
    core: &mut HostCore,
    c: ConnectionId,
    dir: &Path,
    pid: u32,
) -> (usize, crate::agent_chat::Job) {
    let project = project(dir, "project");
    let path = claude_file(dir, &project, "c-1");
    write_claude(&path, "c-1", &["first", "reply"]);
    fixtures::list(core, titled(Provider::Claude, "c-1", &project, &path));
    let resume = O::Sessions(SessionOperation::Resume {
        session: address(Provider::Claude, "c-1"),
        input: Some(submitted("again")),
    });
    let reply = request(core, c, "again", resume);
    assert!(acknowledged(&reply), "{reply:?}");
    let index = core.agent_chat.native(Provider::Claude, "c-1").unwrap();
    let session = address(Provider::Claude, "c-1");
    look_at(core, c, Some(session));
    fixtures::run_conversation_reads(core);
    let job = core.agent_chat.take_jobs().remove(0);
    assert_eq!(job.start, Start::Resume("c-1".into()));
    core.input(Input::AgentUpdate(crate::agent_chat::Update::Spawned {
        context: job.context.clone(),
        pid,
    }));
    (index, job)
}

#[test]
fn terminal_opening_a_session_meerkat_runs_takes_it_over() {
    use crate::agent_chat::Update;
    let dir = tempfile::tempdir().unwrap();
    let mut core = external_state(dir.path());
    let c = fixtures::desktop(&mut core);
    let (index, mut job) = resumed(&mut core, c, dir.path(), 7);
    let cwd = project(dir.path(), "project");
    // Run by the SDK, meerkat's own process does not say where it is open.
    let own = ClaudeLive {
        pid: 7,
        place: Place::Unknown,
        ..fixtures::terminal("c-1", &cwd, false)
    };
    // meerkat's own process registers the session: that is not elsewhere.
    core.input(fixtures::live(vec![own.clone()], Vec::new()));
    assert!(!core.facts().continued_elsewhere(index));
    assert!(!yields(&mut job));
    // A terminal resumes it: the process goes once idle, though the user is in it.
    core.input(fixtures::live(
        vec![own, fixtures::terminal("c-1", &cwd, false)],
        Vec::new(),
    ));
    assert!(yields(&mut job));
    assert!(core.agent_chat.sessions[index].elsewhere);
    // Clients are told where.
    assert_eq!(
        core.owned_control_states(index).held_in(),
        meerkat_protocol::v1::Place::Terminal
    );
    let held = summary(&mut core, c, "c-1");
    assert!(held.state.read_only);
    assert_eq!(
        held.presentation.unwrap().location,
        NoticeLocation::Terminal
    );
    // Gone, its registration is forgotten at once; the terminal's stays, viewed read-only.
    let context = job.context.clone();
    core.input(Input::AgentUpdate(Update::Released {
        context: context.clone(),
    }));
    core.input(Input::AgentUpdate(Update::Closed { context }));
    assert_eq!(core.live.claude, [fixtures::terminal("c-1", &cwd, false)]);
    assert!(core.facts().continued_elsewhere(index), "viewed read-only");
}

/// A conversation a terminal runs now takes no message: what is sent or steered goes
/// nowhere, neither resumed nor joined, and is refused (the desktop sends none; see
/// `state::sessions_tests::a_session_open_elsewhere_takes_no_message`).
#[test]
fn a_conversation_viewed_read_only_takes_no_prompt() {
    use crate::agent_chat::Update;
    let dir = tempfile::tempdir().unwrap();
    let mut core = external_state(dir.path());
    let c = fixtures::desktop(&mut core);
    let (index, mut job) = resumed(&mut core, c, dir.path(), 7);
    let cwd = project(dir.path(), "project");
    let own = ClaudeLive {
        pid: 7,
        ..fixtures::terminal("c-1", &cwd, false)
    };
    let terminal = fixtures::terminal("c-1", &cwd, false);
    core.input(fixtures::live(vec![own, terminal], Vec::new()));
    assert!(yields(&mut job));
    let context = job.context.clone();
    core.input(Input::AgentUpdate(Update::Released {
        context: context.clone(),
    }));
    core.input(Input::AgentUpdate(Update::Closed { context }));
    assert!(core.facts().continued_elsewhere(index), "viewed read-only");
    assert!(!core.agent_chat.has_pending_reads());
    let session = address(Provider::Claude, "c-1");
    for (id, text, mode) in [
        ("more", "more", SubmitMode::Send),
        ("faster", "faster", SubmitMode::Steer),
    ] {
        let refused = fixtures::submit_input(&mut core, c, id, &session, text, mode);
        assert_eq!(failure(&refused), "external_control_unsupported", "{id}");
    }
    assert!(core.agent_chat.take_jobs().is_empty());
    assert!(!core.agent_chat.has_pending_reads());
    assert!(
        core.facts().continued_elsewhere(index),
        "still viewed read-only"
    );
}

#[test]
fn own_process_just_gone_is_not_taken_for_one_elsewhere() {
    use crate::agent_chat::Update;
    let dir = tempfile::tempdir().unwrap();
    let mut core = external_state(dir.path());
    let c = fixtures::desktop(&mut core);
    let (index, job) = resumed(&mut core, c, dir.path(), 7);
    let cwd = project(dir.path(), "project");
    core.input(fixtures::live(
        vec![ClaudeLive {
            pid: 7,
            ..fixtures::terminal("c-1", &cwd, false)
        }],
        Vec::new(),
    ));
    let context = job.context.clone();
    core.input(Input::AgentUpdate(Update::Released {
        context: context.clone(),
    }));
    core.input(Input::AgentUpdate(Update::Closed { context }));
    // Its registration may outlast it until the next scan; meerkat knows better.
    assert!(core.live.claude.is_empty());
    assert!(!core.facts().continued_elsewhere(index));
    let session = address(Provider::Claude, "c-1");
    let sent = fixtures::submit_input(&mut core, c, "more", &session, "more", SubmitMode::Send);
    assert!(acknowledged(&sent), "{sent:?}");
    fixtures::run_conversation_reads(&mut core);
    assert_eq!(
        core.agent_chat.take_jobs()[0].start,
        Start::Resume("c-1".into())
    );
}

#[test]
fn own_codex_process_just_gone_leaves_its_thread_unheld() {
    use crate::agent_chat::Update;
    let dir = tempfile::tempdir().unwrap();
    let mut core = external_state(dir.path());
    let c = fixtures::desktop(&mut core);
    let index = fixtures::start(&mut core, c, dir.path(), Provider::Codex, "hello");
    let job = core.agent_chat.take_jobs().remove(0);
    let context = job.context.clone();
    core.input(Input::AgentUpdate(Update::Bound {
        context: context.clone(),
        native_id: "t-1".into(),
        daemon: false,
    }));
    // Its app-server holds the writer lock, as the scan sees.
    let held = CodexLive {
        session: None,
        thread_id: "t-1".into(),
        running: false,
        rollout: None,
        ..Default::default()
    };
    core.input(Input::LiveChanged(LiveSnapshot {
        agy_present: Default::default(),
        agy_running: Default::default(),
        claude: Vec::new(),
        codex: vec![held],
    }));
    core.input(Input::AgentUpdate(Update::Released {
        context: context.clone(),
    }));
    core.input(Input::AgentUpdate(Update::Closed { context }));
    assert!(core.live.codex.is_empty());
    assert!(!core.facts().continued_elsewhere(index));
}

/// A deferred Fork of the Host's conversation that a terminal continues waits while the
/// terminal runs a turn, and committing it then is refused; once that turn has ended, it is
/// ready, and the message it is committed with forks the session as saved by then.
#[test]
fn a_deferred_fork_of_a_conversation_continued_elsewhere_goes_once_its_turn_ends() {
    let dir = tempfile::tempdir().unwrap();
    let project = project(dir.path(), "project");
    let mut core = external_state(dir.path());
    let path = claude_file(dir.path(), &project, "c-1");
    write_claude(&path, "c-1", &["first", "reply"]);
    let c = fixtures::desktop(&mut core);
    let index = reopened(
        &mut core,
        c,
        titled(Provider::Claude, "c-1", &project, &path),
    );
    let session = address(Provider::Claude, "c-1");
    subscribe(
        &mut core,
        c,
        "s",
        vec![fixtures::conversation_key(session.clone())],
    );
    // The terminal runs a turn: its file is followed, and read now.
    core.input(fixtures::live(
        vec![fixtures::terminal("c-1", &project, true)],
        Vec::new(),
    ));
    assert_eq!(core.watched_transcripts(), BTreeSet::from([path.clone()]));
    let read = fixtures::run_conversation_reads(&mut core);
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].origin, Origin::File(path.clone()));
    let made = defer(&mut core, c, "w1", session.clone());
    assert_eq!(made.state, DeferredForkState::Waiting);
    // Cancelled, nothing waits.
    let cancel = O::Observe(Ob::CancelDeferredFork {
        intent_id: "w1".into(),
        expected_revision: made.revision,
    });
    let cancelled = intent(request(&mut core, c, "cancel", cancel));
    assert_eq!(cancelled.state, DeferredForkState::Cancelled);
    let early = defer(&mut core, c, "w2", session.clone());
    assert_eq!(early.state, DeferredForkState::Waiting);
    core.input(fixtures::live(
        vec![fixtures::terminal("c-1", &project, true)],
        Vec::new(),
    ));
    let commit = |revision| {
        O::Observe(Ob::CommitDeferredFork {
            intent_id: "w2".into(),
            expected_revision: revision,
            input: submitted("after you"),
        })
    };
    let refused = request(&mut core, c, "early", commit(early.revision));
    assert_eq!(failure(&refused), "not_ready");
    assert_eq!(core.agent_chat.sessions.len(), 1, "still running: no Fork");

    // The turn ends: ready, and nothing is made until it is committed.
    write_claude(&path, "c-1", &["first", "reply", "terminal", "done"]);
    core.input(fixtures::live(
        vec![fixtures::terminal("c-1", &project, false)],
        Vec::new(),
    ));
    let ready = intent_of(&mut core, c, "w2");
    assert_eq!(ready.state, DeferredForkState::Ready);
    assert_eq!(core.agent_chat.sessions.len(), 1);
    // The original stays meerkat's own row.
    assert_eq!(
        row(&core, &key("c-1")).0,
        RowKind::Owned(ConversationId(index))
    );
    // Its first message forks the session as saved by then.
    let done = intent(request(&mut core, c, "commit", commit(ready.revision)));
    assert_eq!(done.state, DeferredForkState::Consumed);
    let forked = done.result_session.unwrap();
    let fork = core.conversation_index(&forked).unwrap();
    assert_ne!(fork, index);
    let chat = &core.agent_chat.sessions[fork];
    assert_eq!(
        chat.title(crate::language::Locale::English),
        "Fix the build (Fork)"
    );
    look_at(&mut core, c, Some(forked));
    assert_eq!(fixtures::run_conversation_reads(&mut core)[0].id, "c-1");
    let jobs = core.agent_chat.take_jobs();
    assert_eq!(jobs[0].start, Start::Fork("c-1".into(), None));
    assert!(jobs[0].hold, "the user is in the Fork");
    let fork_key = (Provider::Claude, chat_id(&core, fork));
    assert_eq!(
        row(&core, &fork_key),
        (RowKind::Owned(ConversationId(fork)), RowStatus::Running)
    );
}

/// The Host's Codex conversation that the Codex app takes over is followed through the
/// thread's rollout, not read from app-server; let go again, it is read once more.
#[test]
fn owned_codex_conversation_running_elsewhere_reads_its_rollout() {
    let dir = tempfile::tempdir().unwrap();
    let project = project(dir.path(), "project");
    let mut core = external_state(dir.path());
    let rollout = dir
        .path()
        .join("agent-home/sessions/2026/10/18/rollout-2026-10-18T01-02-03-t-1.jsonl");
    std::fs::create_dir_all(rollout.parent().unwrap()).unwrap();
    std::fs::write(&rollout, "").unwrap();
    // Opened from an app-server listing, as Codex Desktop lists threads.
    let session = Session {
        provider: Provider::Codex,
        id: "t-1".into(),
        title: "Fix the build".into(),
        cwd: project.to_string_lossy().into_owned(),
        source: None,
        source_raw: None,
        origin: Origin::AppServer,
        updated: std::time::UNIX_EPOCH,
    };
    fixtures::list(&mut core, session);
    let c = fixtures::desktop(&mut core);
    let resume = O::Sessions(SessionOperation::Resume {
        session: address(Provider::Codex, "t-1"),
        input: None,
    });
    assert!(acknowledged(&request(&mut core, c, "resume", resume)));
    let index = core.agent_chat.native(Provider::Codex, "t-1").unwrap();
    // Resuming reads it as listed (through app-server, answered here).
    for job in core.agent_chat.take_reads() {
        let Job::Conversation(_, ticket, _) = job else {
            panic!("a conversation read")
        };
        let loaded = Loaded::Conversation(ticket, Ok(Default::default()));
        core.input(Input::AgentHistoryLoaded(loaded));
    }
    let page = fixtures::conversation_key(address(Provider::Codex, "t-1"));
    subscribe(&mut core, c, "s", vec![page]);
    // The Codex app takes the thread: its rollout is followed and read, not app-server.
    core.input(Input::LiveChanged(LiveSnapshot {
        agy_present: Default::default(),
        agy_running: Default::default(),
        claude: Vec::new(),
        codex: vec![CodexLive {
            session: None,
            thread_id: "t-1".into(),
            running: true,
            rollout: Some(rollout.clone()),
            ..Default::default()
        }],
    }));
    assert!(core.facts().continued_elsewhere(index));
    assert_eq!(
        core.watched_transcripts(),
        BTreeSet::from([rollout.clone()])
    );
    assert_eq!(
        fixtures::run_conversation_reads(&mut core)[0].origin,
        Origin::File(rollout.clone())
    );
    core.input(Input::TranscriptChanged(rollout.clone()));
    assert_eq!(
        fixtures::run_conversation_reads(&mut core)[0].origin,
        Origin::File(rollout)
    );
    // The Codex app lets it go: no longer followed, and read once more, as listed.
    core.input(Input::LiveChanged(LiveSnapshot::default()));
    assert!(core.watched_transcripts().is_empty());
    let read = fixtures::answer_reads(&mut core, &Default::default());
    assert_eq!(read.len(), 1);
    assert_eq!(
        (read[0].id.as_str(), &read[0].origin),
        ("t-1", &Origin::AppServer)
    );
}

/// A session that ends while followed stays listed, as saved history, and its subscribers
/// are told: a re-read shows its last words. A message resumes it.
#[test]
fn a_followed_session_that_ends_is_listed_as_history_to_resume() {
    let dir = tempfile::tempdir().unwrap();
    let project = project(dir.path(), "project");
    let mut core = external_state(dir.path());
    let path = claude_file(dir.path(), &project, "c-1");
    write_claude(&path, "c-1", &["first", "reply"]);
    // Started after the list was read: only the live info knows it.
    core.input(fixtures::live(
        vec![fixtures::terminal("c-1", &project, true)],
        Vec::new(),
    ));
    let c = fixtures::desktop(&mut core);
    let session = address(Provider::Claude, "c-1");
    let page = fixtures::conversation_key(session.clone());
    subscribe(&mut core, c, "s", vec![page.clone()]);
    let (_, shown) = read_unopened(&mut core, c, session.clone());
    assert_eq!(page_texts(shown), ["first", "reply"]);
    core.take_resource_changes();
    write_claude(&path, "c-1", &["first", "reply", "last words", "bye"]);
    core.input(fixtures::live(Vec::new(), Vec::new()));
    // Ended: still listed, as saved history now, no longer followed.
    assert_eq!(row(&core, &key("c-1")).0, RowKind::Ended);
    assert_eq!(
        summary(&mut core, c, "c-1").presentation.unwrap().kind,
        SessionOriginKind::History
    );
    assert!(core.watched_transcripts().is_empty());
    // Its subscribers are told, and its final words read.
    assert!(keys(&core.take_resource_changes()).contains(&page));
    let (read, last) = read_unopened(&mut core, c, session.clone());
    assert_eq!(read.len(), 1);
    assert_eq!(page_texts(last).len(), 4);

    // Resumed, its first message resumes it.
    let resume = O::Sessions(SessionOperation::Resume {
        session,
        input: Some(submitted("keep me")),
    });
    assert!(acknowledged(&request(&mut core, c, "keep", resume)));
    let index = core
        .agent_chat
        .native(Provider::Claude, "c-1")
        .expect("opened as a conversation");
    assert_eq!(fixtures::run_conversation_reads(&mut core)[0].id, "c-1");
    let jobs = core.agent_chat.take_jobs();
    assert_eq!(jobs[0].start, Start::Resume("c-1".into()));
    let last = core.agent_chat.sessions[index].transcript.messages.last();
    assert_eq!(last.unwrap().text, "keep me");
}

fn codex_key(id: &str) -> crate::session_marks::Key {
    (Provider::Codex, id.into())
}

/// Writes the rollout of Codex thread `id` in `cwd` under the Agent's home.
fn codex_rollout(dir: &Path, cwd: &Path, id: &str) -> PathBuf {
    let path = dir.join(format!(
        "agent-home/sessions/2026/10/18/rollout-2026-10-18T01-02-03-{id}.jsonl"
    ));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let cwd = cwd.to_string_lossy();
    let rows = [
        serde_json::json!({"type":"session_meta","payload":{"id":id,"cwd":cwd,"source":"cli"}}),
        serde_json::json!({"type":"event_msg","payload":{"type":"user_message","message":"Fix the build"}}),
        serde_json::json!({"type":"event_msg","payload":{"type":"agent_message","message":"On it"}}),
    ];
    let text: String = rows.iter().map(|row| format!("{row}\n")).collect();
    std::fs::write(&path, text).unwrap();
    path
}

/// Holds Codex thread `id`'s writer lock until dropped, as the process loading it does.
fn writer_lock(dir: &Path, id: &str) -> std::fs::File {
    let locks = dir.join("agent-home/thread-writer-locks");
    std::fs::create_dir_all(&locks).unwrap();
    let file = std::fs::File::create(locks.join(format!("{id}.lock"))).unwrap();
    file.lock().unwrap();
    file
}

/// The live scan finding these Codex threads held: `(id, running, rollout)`.
fn held(threads: &[(&str, bool, &Path)]) -> Input {
    let codex = threads
        .iter()
        .map(|&(id, running, rollout)| CodexLive {
            session: None,
            thread_id: id.into(),
            running,
            rollout: Some(rollout.to_path_buf()),
            ..Default::default()
        })
        .collect();
    fixtures::live(Vec::new(), codex)
}

#[test]
fn released_own_daemon_thread_is_not_viewed_as_external() {
    let dir = tempfile::tempdir().unwrap();
    let project = project(dir.path(), "project");
    let mut core = external_state(dir.path());
    let rollout = codex_rollout(dir.path(), &project, "t-1");
    let c = fixtures::desktop(&mut core);
    let index = reopened(
        &mut core,
        c,
        titled(Provider::Codex, "t-1", &project, &rollout),
    );
    let session = address(Provider::Codex, "t-1");
    subscribe(
        &mut core,
        c,
        "s",
        vec![fixtures::conversation_key(session.clone())],
    );
    // meerkat ran it on the daemon and let it go: the daemon keeps it loaded, and its
    // writer lock.
    let _lock = writer_lock(dir.path(), "t-1");
    core.input(fixtures::daemon(&project, &[("t-1", ThreadStatus::Idle)]));
    core.input(held(&[("t-1", false, &rollout)]));
    assert!(!core.facts().continued_elsewhere(index));
    assert!(core.watched_transcripts().is_empty());
    assert!(!summary(&mut core, c, "t-1").state.read_only);
    assert_eq!(
        row(&core, &codex_key("t-1")),
        (RowKind::Owned(ConversationId(index)), RowStatus::Done)
    );
    // Sending continues it; no Fork is offered.
    let sent = fixtures::submit_input(&mut core, c, "again", &session, "again", SubmitMode::Send);
    assert!(acknowledged(&sent), "{sent:?}");
    assert!(!core.agent_chat.sessions[index].fork_offer);
    assert_eq!(fixtures::run_conversation_reads(&mut core)[0].id, "t-1");
    let jobs = core.agent_chat.take_jobs();
    assert_eq!(jobs[0].start, Start::Resume("t-1".into()));
}

#[test]
fn new_codex_conversations_run_on_the_daemon_when_connected() {
    let dir = tempfile::tempdir().unwrap();
    let project = project(dir.path(), "project");
    let mut core = external_state(dir.path());
    let socket = crate::daemon::control_socket(&dir.path().join("agent-home"));
    let c = fixtures::desktop(&mut core);
    let cwd = project.to_string_lossy().into_owned();
    fixtures::list_project(&mut core, &cwd);
    let mut created = 0;
    let mut create = |core: &mut HostCore, provider| {
        created += 1;
        let location = meerkat_protocol::view::SessionLocation::Project(cwd.clone());
        let new =
            fixtures::create_operation(fixtures::wire_provider(provider), location, "hello", false);
        let opened = request(core, c, &format!("create-{created}"), new);
        assert!(acknowledged(&opened), "{opened:?}");
    };
    let send = |core: &mut HostCore, create: &mut dyn FnMut(&mut HostCore, Provider), provider| {
        create(core, provider);
        let mut jobs = core.take_agent_chat_jobs();
        assert_eq!(jobs.len(), 1);
        jobs.remove(0)
    };
    // Without the daemon, a private app-server as before.
    assert_eq!(send(&mut core, &mut create, Provider::Codex).daemon, None);
    // Reached when the job is dispatched: Codex runs there, Claude Code never does.
    create(&mut core, Provider::Codex);
    core.input(fixtures::daemon(&project, &[]));
    let queued = core.take_agent_chat_jobs().remove(0);
    assert_eq!(
        (queued.provider, queued.start, queued.daemon),
        (Provider::Codex, Start::New, Some(socket.clone()))
    );
    assert_eq!(send(&mut core, &mut create, Provider::Claude).daemon, None);
    // A Fork of a conversation runs there too.
    let original = core.agent_chat.sessions.len();
    let job = send(&mut core, &mut create, Provider::Codex);
    let context = job.context.clone();
    core.input(Input::AgentUpdate(crate::agent_chat::Update::Bound {
        context: context.clone(),
        native_id: "t-1".into(),
        daemon: true,
    }));
    core.input(Input::AgentEvent(
        crate::domain::ProviderEvent::TurnResult {
            context,
            provider: "codex",
            payload: serde_json::json!({}),
        },
    ));
    let fork = O::Sessions(SessionOperation::Fork {
        session: owned(&core, original),
        through: None,
        input: submitted("branch"),
    });
    let opened = request(&mut core, c, "fork", fork);
    assert!(acknowledged(&opened), "{opened:?}");
    // It first reads the original, through app-server by its id.
    let [Job::Conversation(Provider::Codex, ticket, _)] = &core.agent_chat.take_reads()[..] else {
        panic!("one read of the original")
    };
    core.input(Input::AgentHistoryLoaded(Loaded::Conversation(
        *ticket,
        Ok(Default::default()),
    )));
    let job = core.take_agent_chat_jobs().remove(0);
    assert_eq!(
        (job.start, job.daemon),
        (Start::Fork("t-1".into(), None), Some(socket))
    );
    // Gone again: back to a private app-server.
    core.input(Input::DaemonChanged(DaemonSnapshot::default()));
    assert_eq!(send(&mut core, &mut create, Provider::Codex).daemon, None);
}

#[test]
fn released_daemon_thread_resumes_on_the_daemon() {
    use crate::agent_chat::Update;
    let dir = tempfile::tempdir().unwrap();
    let project = project(dir.path(), "project");
    let mut core = external_state(dir.path());
    let socket = crate::daemon::control_socket(&dir.path().join("agent-home"));
    let rollout = codex_rollout(dir.path(), &project, "t-1");
    let c = fixtures::desktop(&mut core);
    let index = reopened(
        &mut core,
        c,
        titled(Provider::Codex, "t-1", &project, &rollout),
    );
    let session = address(Provider::Codex, "t-1");
    look_at(&mut core, c, Some(session.clone()));
    // meerkat ran it on the daemon and let it go: the daemon keeps it loaded, and its
    // writer lock.
    let _lock = writer_lock(dir.path(), "t-1");
    core.input(fixtures::daemon(&project, &[("t-1", ThreadStatus::Idle)]));
    core.input(held(&[("t-1", false, &rollout)]));
    for attempt in 1..=2 {
        // Sending joins it on the daemon again; no Fork is offered.
        let id = format!("again-{attempt}");
        let sent = fixtures::submit_input(&mut core, c, &id, &session, "again", SubmitMode::Send);
        assert!(acknowledged(&sent), "{sent:?}");
        assert!(!core.agent_chat.sessions[index].fork_offer);
        assert_eq!(fixtures::run_conversation_reads(&mut core)[0].id, "t-1");
        let jobs = core.take_agent_chat_jobs();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].start, Start::Resume("t-1".into()));
        assert_eq!(jobs[0].context.attempt, attempt);
        assert_eq!(jobs[0].daemon, Some(socket.clone()));
        // Its worker joins, finishes the turn and lets the thread go again.
        let context = jobs[0].context.clone();
        core.input(Input::AgentUpdate(Update::Bound {
            context: context.clone(),
            native_id: "t-1".into(),
            daemon: true,
        }));
        core.input(Input::AgentEvent(
            crate::domain::ProviderEvent::TurnResult {
                context: context.clone(),
                provider: "codex",
                payload: serde_json::json!({}),
            },
        ));
        core.input(Input::AgentUpdate(Update::Released {
            context: context.clone(),
        }));
        core.input(Input::AgentUpdate(Update::Closed { context }));
        // The daemon still holds the lock: the live scan's finding stands.
        assert_eq!(core.live.status(Provider::Codex, "t-1"), Some(false));
        assert_eq!(
            row(&core, &codex_key("t-1")),
            (RowKind::Owned(ConversationId(index)), RowStatus::Done)
        );
    }
}

/// Codex's shared daemon reached, with thread `t-1` of `project` idle on it, its rollout at
/// `rollout`.
fn shared(project: &Path, rollout: &Path) -> Input {
    Input::DaemonChanged(DaemonSnapshot {
        connected: true,
        threads: vec![DaemonThread {
            originator: None,
            id: "t-1".into(),
            cwd: project.to_string_lossy().into_owned(),
            path: Some(rollout.to_path_buf()),
            preview: "Fix the build".into(),
            status: ThreadStatus::Idle,
        }],
    })
}

/// What the rollout of thread `t-1` holds (see [`codex_rollout`]), as Codex's app-server
/// reads it.
fn thread_saved() -> crate::agent_history::Transcript {
    fixtures::saved(&["Fix the build", "On it"])
}

/// `c` joins thread `t-1` on the shared daemon and looks at it: the Host's conversation of it.
fn joined(core: &mut HostCore, c: ConnectionId) -> usize {
    let join = O::Sessions(SessionOperation::Join(address(Provider::Codex, "t-1")));
    let opened = request(core, c, "join", join);
    let R::SessionOpened(opened) = opened else {
        panic!("not opened: {opened:?}")
    };
    look_at(core, c, Some(opened.session.clone()));
    core.conversation_index(&opened.session).unwrap()
}

/// A message sent while the join was on its way waits in the queue for it; the daemon gone by
/// the time the join is dispatched, the conversation ends with the join's failure and the
/// message stays first in the queue, not sent, the queue paused saying why.
#[test]
fn a_send_that_was_to_go_with_an_unreached_join_waits_in_the_queue() {
    let dir = tempfile::tempdir().unwrap();
    let project = project(dir.path(), "project");
    let mut core = external_state(dir.path());
    let rollout = codex_rollout(dir.path(), &project, "t-1");
    core.input(shared(&project, &rollout));
    let c = fixtures::desktop(&mut core);
    let index = joined(&mut core, c);
    let session = address(Provider::Codex, "t-1");
    let sent = fixtures::submit_input(&mut core, c, "go", &session, "go", SubmitMode::Send);
    let R::Input(sent) = sent else {
        panic!("not an input: {sent:?}")
    };
    assert_eq!(
        sent.status,
        meerkat_protocol::view::InputState::Queued,
        "waits for the join"
    );
    core.input(Input::DaemonChanged(DaemonSnapshot::default()));
    assert_eq!(fixtures::answer_reads(&mut core, &thread_saved()).len(), 1);
    assert!(core.take_agent_chat_jobs().is_empty());
    let chat = &core.agent_chat.sessions[index];
    assert!(!chat.busy);
    assert_eq!(chat.error, Some(crate::agent_chat::ChatError::Join(None)));
    let record = fixtures::input_record(&mut core, c, &session, &sent.id);
    assert_eq!(record.status, meerkat_protocol::view::InputState::Queued);
    // It waits first in the queue, which waits for the user, saying why.
    let queue = fixtures::queue(&mut core, c, &session);
    let waiting: Vec<_> = queue.items.iter().map(|item| item.text.as_str()).collect();
    assert_eq!(waiting, ["go"]);
    assert!(queue.paused);
    assert_eq!(queue.pause_error.unwrap().code, "join_failed");
}

/// Joining a thread a terminal runs on Codex's shared daemon makes it the Host's
/// conversation, titled by the daemon's preview, read from the rollout the daemon names and
/// then joined there, held, before anything is sent. Looked at once it has let the thread
/// go, it joins again.
#[test]
fn joining_a_shared_thread_attaches_on_the_daemon() {
    use crate::agent_chat::{ChatError, Update};
    use crate::domain::ProviderEvent;
    let dir = tempfile::tempdir().unwrap();
    let project = project(dir.path(), "project");
    let mut core = external_state(dir.path());
    let socket = crate::daemon::control_socket(&dir.path().join("agent-home"));
    let rollout = codex_rollout(dir.path(), &project, "t-1");
    // A terminal's TUI runs t-1 on the daemon; meerkat has never seen it.
    core.input(shared(&project, &rollout));
    assert_eq!(row(&core, &codex_key("t-1")).0, RowKind::Shared);
    let c = fixtures::desktop(&mut core);
    assert!(summary(&mut core, c, "t-1").capabilities.join);
    let index = joined(&mut core, c);
    let chat = &core.agent_chat.sessions[index];
    assert_eq!(chat.native_id.as_deref(), Some("t-1"));
    assert_eq!(
        chat.title(crate::language::Locale::English),
        "Fix the build"
    );
    let listed = summary(&mut core, c, "t-1");
    assert_eq!(listed.title, "Fix the build");
    assert!(core.take_agent_chat_jobs().is_empty(), "joined once read");
    // It reads the thread from the rollout the daemon names, then joins the thread there,
    // held, before anything is sent.
    let read = fixtures::answer_reads(&mut core, &thread_saved());
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].origin, Origin::File(rollout.clone()));
    let jobs = core.take_agent_chat_jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(
        (&jobs[0].start, &jobs[0].daemon, jobs[0].hold),
        (&Start::Resume("t-1".into()), &Some(socket.clone()), true)
    );
    let chat = &core.agent_chat.sessions[index];
    assert_eq!(
        chat.transcript.messages.len(),
        2,
        "{:?}",
        chat.transcript.messages
    );
    assert!(!chat.busy);
    // The client is in it, and it is not read-only.
    assert_eq!(core.held_conversation(), Some(ConversationId(index)));
    assert!(!core.facts().continued_elsewhere(index));
    assert!(!summary(&mut core, c, "t-1").state.read_only);
    let context = jobs[0].context.clone();
    core.input(Input::AgentUpdate(Update::Bound {
        context: context.clone(),
        native_id: "t-1".into(),
        daemon: true,
    }));
    // Joined again, it is the same conversation; nothing more starts.
    look_at(&mut core, c, None);
    let again = O::Sessions(SessionOperation::Join(address(Provider::Codex, "t-1")));
    let R::SessionOpened(opened) = request(&mut core, c, "join-again", again) else {
        panic!("not opened")
    };
    assert_eq!(core.conversation_index(&opened.session), Some(index));
    assert!(!core.agent_chat.has_pending_reads() && core.take_agent_chat_jobs().is_empty());

    // The terminal's turn ends while the client looks elsewhere: not one to review.
    core.input(Input::AgentEvent(ProviderEvent::TurnFollowed {
        context: context.clone(),
        started_at: None,
    }));
    assert_eq!(
        row(&core, &codex_key("t-1")),
        (RowKind::Owned(ConversationId(index)), RowStatus::Running)
    );
    core.input(Input::AgentEvent(ProviderEvent::TurnResult {
        context: context.clone(),
        provider: "codex",
        payload: serde_json::json!({"params": {"turn": {"status": "completed"}}}),
    }));
    assert!(!core.marks.unread.contains(&codex_key("t-1")));
    assert_eq!(
        row(&core, &codex_key("t-1")),
        (RowKind::Owned(ConversationId(index)), RowStatus::Done)
    );
    // Left, its worker lets the thread go; then the daemon goes and comes back.
    core.input(Input::AgentUpdate(Update::Released {
        context: context.clone(),
    }));
    core.input(Input::AgentUpdate(Update::Closed { context }));
    core.agent_chat.sessions[index].error = Some(ChatError::DaemonLost);
    // Looked at again, it joins again: read from the rollout, then joined, held. Joined
    // again meanwhile, nothing more starts.
    look_at(&mut core, c, Some(opened.session.clone()));
    let rejoin = O::Sessions(SessionOperation::Join(address(Provider::Codex, "t-1")));
    assert!(acknowledged(&request(&mut core, c, "rejoin", rejoin)));
    let read = fixtures::answer_reads(&mut core, &thread_saved());
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].origin, Origin::File(rollout.clone()));
    let jobs = core.take_agent_chat_jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(
        (&jobs[0].start, &jobs[0].daemon, jobs[0].hold),
        (&Start::Resume("t-1".into()), &Some(socket.clone()), true)
    );

    // A join the daemon refuses says so.
    let mut core = external_state(dir.path());
    core.input(shared(&project, &rollout));
    let c = fixtures::desktop(&mut core);
    let index = joined(&mut core, c);
    assert_eq!(fixtures::answer_reads(&mut core, &thread_saved()).len(), 1);
    let jobs = core.take_agent_chat_jobs();
    assert_eq!(
        (&jobs[0].start, &jobs[0].daemon, jobs[0].hold),
        (&Start::Resume("t-1".into()), &Some(socket.clone()), true)
    );
    let context = jobs[0].context.clone();
    core.input(Input::AgentEvent(ProviderEvent::Failure {
        context: context.clone(),
        message: "CLI rejected a control request".into(),
    }));
    core.input(Input::AgentUpdate(Update::Closed { context }));
    let failed = &core.agent_chat.sessions[index];
    assert_eq!(
        failed.error,
        Some(ChatError::Join(Some(
            "CLI rejected a control request".into()
        )))
    );
    assert!(failed.ended() && !failed.fork_offer);

    // The daemon goes before the join is dispatched: no private app-server takes the
    // thread instead.
    let mut core = external_state(dir.path());
    core.input(shared(&project, &rollout));
    let c = fixtures::desktop(&mut core);
    let index = joined(&mut core, c);
    core.input(Input::DaemonChanged(DaemonSnapshot::default()));
    assert_eq!(fixtures::answer_reads(&mut core, &thread_saved()).len(), 1);
    assert!(core.take_agent_chat_jobs().is_empty());
    let unreached = &core.agent_chat.sessions[index];
    assert_eq!(unreached.error, Some(ChatError::Join(None)));
    assert!(unreached.ended() && !unreached.busy);
}

#[test]
fn desktop_app_and_embedded_threads_stay_external() {
    let dir = tempfile::tempdir().unwrap();
    let project = project(dir.path(), "project");
    let mut core = external_state(dir.path());
    let [app, tui, shared] =
        ["t-app", "t-tui", "t-shared"].map(|id| codex_rollout(dir.path(), &project, id));
    // meerkat's conversation, which a terminal then resumed in an embedded app-server.
    let c = fixtures::desktop(&mut core);
    let own = reopened(
        &mut core,
        c,
        titled(Provider::Codex, "t-tui", &project, &tui),
    );
    // The daemon has another thread; the Codex app and the embedded TUI hold their own.
    core.input(fixtures::daemon(
        &project,
        &[("t-shared", ThreadStatus::Idle)],
    ));
    core.input(held(&[
        ("t-app", true, &app),
        ("t-tui", false, &tui),
        ("t-shared", false, &shared),
    ]));
    assert_eq!(
        row(&core, &codex_key("t-app")),
        (RowKind::External(Place::Unknown), RowStatus::Running)
    );
    assert_eq!(
        row(&core, &codex_key("t-shared")),
        (RowKind::Shared, RowStatus::Done)
    );
    assert_eq!(
        row(&core, &codex_key("t-tui")).0,
        RowKind::Owned(ConversationId(own))
    );
    // Each is read-only (it takes no message: the desktop's; see
    // `state::sessions_tests::a_session_open_elsewhere_takes_no_message`).
    assert!(
        core.facts().continued_elsewhere(own),
        "the TUI's, viewed read-only"
    );
    let chat = &core.agent_chat.sessions[own];
    assert_eq!(chat.native_id.as_deref(), Some("t-tui"));
    assert!(summary(&mut core, c, "t-tui").state.read_only);
    let app = summary(&mut core, c, "t-app");
    assert_eq!(
        app.presentation.as_ref().unwrap().kind,
        SessionOriginKind::External
    );
    assert!(app.state.read_only && app.state.running);
    let shared = summary(&mut core, c, "t-shared");
    assert!(shared.capabilities.join);
}

/// While Codex's shared daemon is gone, the locks say again which threads run elsewhere; back,
/// the Host's conversation on it is neither read-only nor followed, and is read once more.
#[test]
fn daemon_disconnect_falls_back_to_lock_classification() {
    let dir = tempfile::tempdir().unwrap();
    let project = project(dir.path(), "project");
    let mut core = external_state(dir.path());
    let [terminal, released] = ["t-1", "t-2"].map(|id| codex_rollout(dir.path(), &project, id));
    let c = fixtures::desktop(&mut core);
    let own = reopened(
        &mut core,
        c,
        titled(Provider::Codex, "t-2", &project, &released),
    );
    // A terminal's TUI runs t-1 on the daemon and waits on an approval there; meerkat
    // let t-2 go on it.
    let asks = ThreadStatus::Active {
        approval: true,
        input: false,
    };
    core.input(fixtures::daemon(
        &project,
        &[("t-1", asks), ("t-2", ThreadStatus::Idle)],
    ));
    core.input(held(&[("t-1", true, &terminal), ("t-2", false, &released)]));
    assert_eq!(
        row(&core, &codex_key("t-1")),
        (RowKind::Shared, RowStatus::NeedsInput)
    );
    assert!(!core.facts().continued_elsewhere(own));

    // The daemon goes (stopped, restarted, upgraded) while the locks are still held:
    // they decide again.
    core.input(Input::DaemonChanged(DaemonSnapshot::default()));
    assert_eq!(
        row(&core, &codex_key("t-1")),
        (RowKind::External(Place::Unknown), RowStatus::Running)
    );
    let elsewhere = summary(&mut core, c, "t-1");
    assert!(elsewhere.state.read_only && elsewhere.state.running);
    assert!(core.facts().continued_elsewhere(own), "viewed read-only");
    assert_eq!(
        row(&core, &codex_key("t-2")),
        (RowKind::Owned(ConversationId(own)), RowStatus::Done)
    );
    let pages = vec![
        fixtures::conversation_key(address(Provider::Codex, "t-1")),
        fixtures::conversation_key(address(Provider::Codex, "t-2")),
    ];
    subscribe(&mut core, c, "s", pages);
    assert_eq!(
        core.watched_transcripts(),
        BTreeSet::from([terminal.clone(), released.clone()])
    );
    fixtures::run_conversation_reads(&mut core);

    // The daemon is back: the conversation is no longer read-only, nor followed, and is
    // read once more.
    core.input(fixtures::daemon(&project, &[("t-2", ThreadStatus::Idle)]));
    assert!(!core.facts().continued_elsewhere(own));
    assert_eq!(core.watched_transcripts(), BTreeSet::from([terminal]));
    assert!(!summary(&mut core, c, "t-2").state.read_only);
    let read: Vec<_> = fixtures::run_conversation_reads(&mut core)
        .into_iter()
        .map(|session| session.id)
        .collect();
    assert_eq!(read, ["t-2"]);
}
