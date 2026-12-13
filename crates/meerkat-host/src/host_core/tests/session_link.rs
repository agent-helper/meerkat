//! Which conversation of the Host runs a native session: resumed, forked or joined by a
//! client, read as saved before it goes on, one owner per native session, and its unseen
//! turns marked.

use super::fixtures::{self, acknowledged, address, connect, failure, request, submitted};
use super::*;
use crate::agent_chat::{Start, Update};
use crate::application::ConnectionId;
use crate::{
    agent_history::{Job, Loaded, Origin, Session, Transcript},
    domain::{AttemptContext, ProviderEvent},
    live::Place,
    runtime::Provider,
};
use meerkat_protocol::view::{
    ClientOperation as O, ClientReplyPayload as R, InputState, SessionAddress, SessionLocation,
    SessionOperation, SubmitMode,
};

fn session(id: &str, cwd: &std::path::Path) -> Session {
    Session {
        provider: Provider::Codex,
        id: id.into(),
        title: format!("{id} title"),
        cwd: cwd.to_string_lossy().into_owned(),
        source: None,
        source_raw: None,
        origin: Origin::AppServer,
        updated: std::time::UNIX_EPOCH,
    }
}

/// A core listing `sessions` as `provider`'s (the other Agent lists none), which new
/// conversations use too; its provider directory is `<dir>/agent-home`, and its login
/// environment is known.
fn history_state(dir: &std::path::Path, provider: Provider, sessions: Vec<Session>) -> HostCore {
    let settings = HostSettings {
        chat_agent: provider,
        ..Default::default()
    };
    let mut core = HostCore::new(CoreOptions {
        settings,
        ..fixtures::options(dir)
    });
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.join("agent-home"));
    let sessions: Vec<_> = sessions
        .into_iter()
        .map(|session| Session {
            provider,
            ..session
        })
        .collect();
    fixtures::load(&mut core, &sessions);
    core
}

/// Completes the conversations' reads of saved sessions with `transcript`, as the
/// history worker would, and returns the session ids read.
fn finish_reads(core: &mut HostCore, transcript: &Transcript) -> Vec<String> {
    let read = fixtures::answer_reads(core, transcript);
    read.into_iter().map(|session| session.id).collect()
}

/// `c` resumes `provider`'s session `id` as request `resume`, sending `text` as its next
/// message when there is one: the reply.
fn resume(
    core: &mut HostCore,
    c: ConnectionId,
    provider: Provider,
    id: &str,
    text: Option<&str>,
) -> R {
    let resume = O::Sessions(SessionOperation::Resume {
        session: address(provider, id),
        input: text.map(submitted),
    });
    request(core, c, "resume", resume)
}

/// `c` forks `session` whole as request `fork`, starting the Fork with `text`: the reply.
fn fork(core: &mut HostCore, c: ConnectionId, session: SessionAddress, text: &str) -> R {
    let fork = O::Sessions(SessionOperation::Fork {
        session,
        through: None,
        input: submitted(text),
    });
    request(core, c, "fork", fork)
}

/// `c` sends `text` to `session` as request `id`: the reply.
fn send(core: &mut HostCore, c: ConnectionId, id: &str, session: &SessionAddress, text: &str) -> R {
    fixtures::submit_input(core, c, id, session, text, SubmitMode::Send)
}

/// How many conversations of the Host run native session `native`.
fn owners(core: &HostCore, native: &str) -> usize {
    core.agent_chat
        .sessions
        .iter()
        .filter(|chat| !chat.dropped && chat.native_id.as_deref() == Some(native))
        .count()
}

/// The conversation that runs native session `native`.
fn owner(core: &HostCore, native: &str) -> usize {
    let sessions = &core.agent_chat.sessions;
    sessions
        .iter()
        .position(|chat| !chat.dropped && chat.native_id.as_deref() == Some(native))
        .unwrap_or_else(|| panic!("no conversation runs {native}"))
}

fn texts(core: &HostCore, index: usize) -> Vec<&str> {
    let messages = &core.agent_chat.sessions[index].transcript.messages;
    messages.iter().map(|m| m.text.as_str()).collect()
}

/// Resumed with a message, a history session becomes the Host's conversation, and the
/// message resumes it.
#[test]
fn resuming_with_a_message_sends_it() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let mut core = history_state(dir.path(), Provider::Codex, vec![session("t-1", &project)]);
    let c = connect(&mut core);
    let reply = resume(&mut core, c, Provider::Codex, "t-1", Some("go on"));
    assert!(acknowledged(&reply), "{reply:?}");
    let index = owner(&core, "t-1");
    assert!(core.agent_chat.sessions[index].busy, "the message goes");
    let saved = fixtures::saved(&["earlier", "reply"]);
    assert_eq!(finish_reads(&mut core, &saved), ["t-1"]);
    let jobs = core.agent_chat.take_jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].start, Start::Resume("t-1".into()));
}

/// A Claude session another process holds is not resumed: a Fork of it goes on instead,
/// from what that process has saved so far. Once it exits, the session resumes.
#[test]
fn held_claude_session_is_forked_instead_of_resumed() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let mut core = history_state(dir.path(), Provider::Claude, vec![session("s-1", &project)]);
    let registry = dir.path().join("agent-home").join("sessions");
    std::fs::create_dir_all(&registry).unwrap();
    let pid = std::process::id();
    std::fs::write(
        registry.join(format!("{pid}.json")),
        format!(r#"{{"pid":{pid},"sessionId":"s-1","status":"idle"}}"#),
    )
    .unwrap();
    let c = connect(&mut core);
    let refused = resume(&mut core, c, Provider::Claude, "s-1", Some("keep going"));
    assert_eq!(failure(&refused), "external_control_unsupported");
    assert!(!core.agent_chat.has_pending_jobs(), "no Resume while held");
    assert!(!core.agent_chat.has_pending_reads());
    assert_eq!(owners(&core, "s-1"), 0);
    // Forked, it shows the session as the terminal has saved it so far, then starts.
    let forked = fork(&mut core, c, address(Provider::Claude, "s-1"), "keep going");
    assert!(acknowledged(&forked), "{forked:?}");
    let fork = core.agent_chat.sessions.len() - 1;
    let terminal = fixtures::saved(&["earlier", "reply", "in the terminal", "terminal reply"]);
    assert_eq!(finish_reads(&mut core, &terminal), ["s-1"]);
    let jobs = core.agent_chat.take_jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].start, Start::Fork("s-1".into(), None));
    let forked = &core.agent_chat.sessions[fork];
    assert!(forked.busy);
    assert_eq!(forked.transcript.messages.len(), 5);
    assert_eq!(forked.transcript.messages[2].text, "in the terminal");
    assert_eq!(forked.transcript.messages[4].text, "keep going");
    assert_eq!(owners(&core, "s-1"), 0, "the Fork is a session of its own");

    // Once the terminal exits, resuming the original goes.
    std::fs::remove_file(registry.join(format!("{pid}.json"))).unwrap();
    let resumed = resume(
        &mut core,
        c,
        Provider::Claude,
        "s-1",
        Some("back to the original"),
    );
    assert!(acknowledged(&resumed), "{resumed:?}");
    assert_eq!(finish_reads(&mut core, &terminal), ["s-1"]);
    let jobs = core.agent_chat.take_jobs();
    assert_eq!(jobs[0].start, Start::Resume("s-1".into()));
}

/// A session whose folder is gone, or is the root, is not resumed: its message does not
/// go, nothing starts, and the reply says which of the two it is. Nor does a new session
/// start in the root.
#[test]
fn resume_with_missing_cwd_sends_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let root_dir = dir.path().ancestors().last().unwrap();
    for (cwd, why) in [
        (dir.path().join("renamed"), "directory_missing"),
        (root_dir.to_path_buf(), "directory_root"),
        #[cfg(unix)]
        ("/usr/..".into(), "directory_root"),
    ] {
        let mut core = history_state(dir.path(), Provider::Codex, vec![session("t-1", &cwd)]);
        let c = connect(&mut core);
        let refused = resume(&mut core, c, Provider::Codex, "t-1", Some("keep me"));
        assert_eq!(failure(&refused), why, "{cwd:?}");
        assert!(!core.agent_chat.has_pending_jobs(), "{cwd:?}");
        assert!(!core.agent_chat.has_pending_reads(), "{cwd:?}");
        assert_eq!(owners(&core, "t-1"), 0, "{cwd:?}");
    }
    // A new session may not start in `/` either: it is no project.
    let mut core = history_state(dir.path(), Provider::Codex, Vec::new());
    let c = connect(&mut core);
    let root = root_dir.to_string_lossy().into_owned();
    assert_eq!(
        failure(&fixtures::add_project(&mut core, c, &root)),
        "project_root"
    );
    let create = fixtures::create_operation(
        fixtures::wire_provider(Provider::Codex),
        SessionLocation::Project(root),
        "hello",
        false,
    );
    let refused = request(&mut core, c, "create", create);
    assert_eq!(failure(&refused), "project_unavailable");
    assert!(!core.agent_chat.has_pending_jobs());
}

#[test]
fn active_writer_failure_turns_into_fork_offer() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let mut core = history_state(dir.path(), Provider::Codex, vec![session("t-1", &project)]);
    let c = connect(&mut core);
    let reply = resume(&mut core, c, Provider::Codex, "t-1", Some("next step"));
    assert!(acknowledged(&reply), "{reply:?}");
    assert_eq!(
        finish_reads(&mut core, &fixtures::saved(&["earlier", "reply"])),
        ["t-1"]
    );
    let jobs = core.agent_chat.take_jobs();
    assert_eq!(jobs[0].start, Start::Resume("t-1".into()));
    let index = owner(&core, "t-1");
    assert!(core.agent_chat.sessions[index].busy);
    core.input(Input::AgentEvent(ProviderEvent::Failure {
        context: AttemptContext {
            session_id: index.to_string(),
            attempt: 1,
        },
        message: "Codex thread t-1 already has an active writer".into(),
    }));
    let chat = &core.agent_chat.sessions[index];
    assert!(chat.fork_offer);
    assert!(!chat.busy && chat.error.is_none());
    assert_eq!(chat.transcript.messages.len(), 2, "the prompt was not sent");
    // The message did not go, for why the Agent said; a Fork is offered instead.
    let session = fixtures::owned(&core, index);
    let input = fixtures::input_record(&mut core, c, &session, "resume");
    assert_eq!(input.status, InputState::Failed);
    let error = input.error.expect("why it did not go");
    assert_eq!(error.code, "provider_execution_failed");
    assert!(error.message.contains("active writer"), "{error:?}");
    let snapshot = fixtures::snapshot(&mut core, c);
    let row = fixtures::row(&snapshot, "t-1");
    assert!(row.presentation.as_ref().unwrap().fork_offer, "{row:?}");
    let again = send(&mut core, c, "again", &session, "next step");
    assert_eq!(failure(&again), "external_control_unsupported");

    // The Fork takes the message, and sends it.
    let forked = fork(&mut core, c, session, "next step\n\ntyped meanwhile");
    assert!(acknowledged(&forked), "{forked:?}");
    assert_eq!(
        finish_reads(&mut core, &fixtures::saved(&["earlier", "reply"])),
        ["t-1"]
    );
    let jobs = core.agent_chat.take_jobs();
    assert_eq!(jobs[0].start, Start::Fork("t-1".into(), None));
    let forked = core.agent_chat.sessions.last().unwrap();
    assert_eq!(
        forked.transcript.messages.last().unwrap().text,
        "next step\n\ntyped meanwhile"
    );
}

/// A conversation the Host no longer runs, which a terminal continued, shows what it added
/// once a client looks at it, and once a message resumes it: each reads the saved session
/// again, and a read out before is stale.
#[test]
fn ended_conversation_shows_what_a_terminal_added_once_resumed() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let mut core = history_state(dir.path(), Provider::Codex, vec![session("t-1", &project)]);
    let c = fixtures::desktop(&mut core);
    // Resumed without a message, its saved session is read.
    let resumed = resume(&mut core, c, Provider::Codex, "t-1", None);
    assert!(acknowledged(&resumed), "{resumed:?}");
    let index = owner(&core, "t-1");
    let session = fixtures::owned(&core, index);
    let first = core.agent_chat.take_reads();
    assert_eq!(first.len(), 1, "resuming reads the saved session");
    // Sending before that read is back reads anew; the earlier is stale.
    assert!(acknowledged(&send(
        &mut core, c, "first", &session, "first"
    )));
    let Job::Conversation(_, stale, _) = &first[0] else {
        panic!("a conversation read")
    };
    core.input(Input::AgentHistoryLoaded(Loaded::Conversation(
        *stale,
        Ok(fixtures::saved(&["outdated"])),
    )));
    // The Resume waits for the saved session, read by the history worker.
    assert!(core.agent_chat.take_jobs().is_empty());
    let jobs = core.take_agent_history_jobs();
    let [Job::Conversation(Provider::Codex, ticket, read)] = &jobs[..] else {
        panic!("one conversation read: {jobs:?}")
    };
    assert_eq!(read.id, "t-1");
    core.input(Input::AgentHistoryLoaded(Loaded::Conversation(
        *ticket,
        Ok(fixtures::saved(&["earlier", "reply"])),
    )));
    assert_eq!(
        texts(&core, index),
        ["earlier", "reply", "first"],
        "stale read ignored"
    );
    let jobs = core.take_agent_chat_jobs();
    assert_eq!(jobs[0].start, Start::Resume("t-1".into()));
    let context = jobs[0].context.clone();
    core.input(Input::AgentEvent(ProviderEvent::TurnResult {
        context: context.clone(),
        provider: "codex",
        payload: serde_json::json!({}),
    }));
    assert_eq!(core.agent_chat.sessions[index].transcript.messages.len(), 3);

    // The idle process is released, and a terminal continues the session.
    core.input(Input::AgentUpdate(Update::Released {
        context: context.clone(),
    }));
    core.input(Input::AgentUpdate(Update::Closed { context }));
    assert!(core.agent_chat.take_reads().is_empty());
    // A client looking at it reads it again: what the terminal added shows.
    fixtures::look_at(&mut core, c, Some(session.clone()));
    let terminal = fixtures::saved(&[
        "earlier",
        "reply",
        "first",
        "in the terminal",
        "terminal reply",
    ]);
    assert_eq!(finish_reads(&mut core, &terminal), ["t-1"]);
    assert_eq!(
        texts(&core, index),
        [
            "earlier",
            "reply",
            "first",
            "in the terminal",
            "terminal reply"
        ]
    );
    // Sending reads it as saved once more, then resumes it.
    assert!(acknowledged(&send(
        &mut core, c, "second", &session, "second"
    )));
    assert_eq!(finish_reads(&mut core, &terminal), ["t-1"]);
    assert_eq!(
        texts(&core, index),
        [
            "earlier",
            "reply",
            "first",
            "in the terminal",
            "terminal reply",
            "second"
        ]
    );
    assert!(core.agent_chat.sessions[index].busy);
    let jobs = core.take_agent_chat_jobs();
    assert_eq!(jobs[0].start, Start::Resume("t-1".into()));
    // A conversation the Host runs is not read again when looked at.
    fixtures::look_at(&mut core, c, None);
    fixtures::look_at(&mut core, c, Some(session));
    assert!(core.agent_chat.take_reads().is_empty());
}

/// The saved session of a conversation the Host started is found by its id, without a
/// listing, when a client looks at it.
#[test]
fn created_conversation_is_reread_without_listing() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = history_state(dir.path(), Provider::Claude, Vec::new());
    let c = fixtures::desktop(&mut core);
    let project = dir.path().join("agent-home/projects/x");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("c-1.jsonl"), "").unwrap();
    let conv = core
        .agent_chat
        .new_session(Provider::Claude, dir.path().to_string_lossy().into_owned());
    let index = conv.0;
    core.agent_chat.sessions[index].started = true;
    core.agent_chat.sessions[index].native_id = Some("c-1".into());
    let session = fixtures::owned(&core, index);
    fixtures::look_at(&mut core, c, Some(session));
    let jobs = core.take_agent_history_jobs();
    let [Job::Conversation(Provider::Claude, _, read)] = &jobs[..] else {
        panic!("one conversation read: {jobs:?}")
    };
    assert_eq!(read.id, "c-1");
    assert_eq!(
        read.origin,
        crate::agent_history::Origin::File(project.join("c-1.jsonl"))
    );
}

#[test]
fn history_row_and_live_conversation_merge() {
    use crate::live::{CodexLive, LiveSnapshot};
    use crate::session_list::RowKind;
    use tokio::sync::oneshot::error::TryRecvError;
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let mut core = history_state(
        dir.path(),
        Provider::Codex,
        vec![session("t-1", &project), session("t-2", &project)],
    );
    let rows = |core: &HostCore| {
        let mut rows: Vec<_> = core
            .session_rows(std::time::SystemTime::now())
            .into_iter()
            .map(|row| (row.key.0, row.key.1, row.kind))
            .collect();
        rows.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        rows
    };
    let codex = |id: &str, kind| (Provider::Codex, id.to_owned(), kind);
    assert_eq!(
        rows(&core),
        [codex("t-1", RowKind::Ended), codex("t-2", RowKind::Ended)]
    );
    let c = connect(&mut core);
    fixtures::list_project(&mut core, &project.to_string_lossy());
    let location = SessionLocation::Project(project.to_string_lossy().into_owned());
    fixtures::create(
        &mut core,
        c,
        fixtures::wire_provider(Provider::Codex),
        location,
        "hello",
    );
    let index = core.agent_chat.sessions.len() - 1;
    core.input(Input::AgentUpdate(Update::Bound {
        context: AttemptContext {
            session_id: index.to_string(),
            attempt: 1,
        },
        native_id: "t-1".into(),
        daemon: false,
    }));
    assert_eq!(
        rows(&core),
        [
            codex("t-1", RowKind::Owned(ConversationId(index))),
            codex("t-2", RowKind::Ended)
        ]
    );
    // A history session is read from what is saved, off the Host's thread; the Host's
    // conversation is answered as the Host holds it.
    let read = |core: &mut HostCore, provider, id: &str| {
        let page = O::ReadConversation {
            session: address(provider, id),
            before: None,
            limit: 10,
        };
        let request = fixtures::request_of(core, c, "page", page);
        let mut reply = fixtures::submit(core, request);
        let reads: Vec<_> = core
            .take_agent_history_jobs()
            .into_iter()
            .filter_map(|job| match job {
                Job::Detail(provider, _, session) => Some((provider, session.id)),
                _ => None,
            })
            .collect();
        let waits = matches!(reply.try_recv(), Err(TryRecvError::Empty));
        (waits, reads)
    };
    assert_eq!(
        read(&mut core, Provider::Codex, "t-2"),
        (true, vec![(Provider::Codex, "t-2".into())])
    );
    assert_eq!(read(&mut core, Provider::Codex, "t-1"), (false, Vec::new()));
    // The other Agent's session of the same id is not merged with this conversation.
    let mut claude = session("t-1", &project);
    claude.provider = Provider::Claude;
    fixtures::load(&mut core, &[session("t-1", &project), claude]);
    assert_eq!(
        rows(&core),
        [
            codex("t-1", RowKind::Owned(ConversationId(index))),
            (Provider::Claude, "t-1".into(), RowKind::Ended)
        ]
    );
    assert_eq!(
        read(&mut core, Provider::Claude, "t-1"),
        (true, vec![(Provider::Claude, "t-1".into())])
    );

    // A thread running elsewhere that the listing missed is listed, and read from its
    // saved session.
    core.input(Input::LiveChanged(LiveSnapshot {
        agy_present: Default::default(),
        agy_running: Default::default(),
        claude: Vec::new(),
        codex: vec![CodexLive {
            session: None,
            thread_id: "t-9".into(),
            running: true,
            rollout: None,
            ..Default::default()
        }],
    }));
    assert!(rows(&core).contains(&codex("t-9", RowKind::External(Place::Unknown))));
    assert_eq!(
        read(&mut core, Provider::Codex, "t-9"),
        (true, vec![(Provider::Codex, "t-9".into())])
    );
}

/// `c` resumes `t-1` with a message and its reads are answered, leaving a turn in flight:
/// the conversation, and the turn's attempt.
fn turn_in_flight(core: &mut HostCore, c: ConnectionId) -> (usize, AttemptContext) {
    let reply = resume(core, c, Provider::Codex, "t-1", Some("next"));
    assert!(acknowledged(&reply), "{reply:?}");
    let index = owner(core, "t-1");
    finish_reads(core, &fixtures::saved(&["earlier", "reply"]));
    assert!(core.agent_chat.sessions[index].busy);
    let context = AttemptContext {
        session_id: index.to_string(),
        attempt: 1,
    };
    (index, context)
}

fn finish_turn(core: &mut HostCore, context: AttemptContext) {
    core.input(Input::AgentEvent(ProviderEvent::TurnResult {
        context,
        provider: "codex",
        payload: serde_json::json!({}),
    }));
}

#[test]
fn turn_end_refreshes_only_its_agents_fresh_usage_once_without_a_watcher() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let mut core = history_state(dir.path(), Provider::Codex, vec![session("t-1", &project)]);
    let c = fixtures::desktop(&mut core);
    let (_, context) = turn_in_flight(&mut core, c);
    let now = std::time::SystemTime::now();
    core.account_usage
        .read(Provider::Codex, Err("offline".into()), now);
    finish_turn(&mut core, context.clone());
    assert_eq!(core.account_usage.take_reads(), [Provider::Codex]);
    core.account_usage
        .read(Provider::Codex, Err("offline".into()), now);
    finish_turn(&mut core, context);
    assert!(core.account_usage.take_reads().is_empty());
}

#[test]
fn turn_finishing_while_unviewed_marks_to_review_and_viewing_clears_it() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let mut core = history_state(dir.path(), Provider::Codex, vec![session("t-1", &project)]);
    let c = fixtures::desktop(&mut core);
    let (index, context) = turn_in_flight(&mut core, c);
    let key = (Provider::Codex, "t-1".to_string());
    // Nobody looks at it: the turn ends unseen.
    finish_turn(&mut core, context);
    assert!(core.marks.unread.contains(&key));
    let row = core.session_rows(std::time::SystemTime::now());
    assert_eq!(row[0].status, crate::session_list::RowStatus::ToReview);
    assert_eq!(
        crate::session_marks::Marks::load(&core.marks_path()).unwrap(),
        *core.marks
    );
    // A client looking at it is viewing it.
    let session = fixtures::owned(&core, index);
    fixtures::look_at(&mut core, c, Some(session));
    assert!(core.marks.unread.is_empty());
    // Looking at it again, by its native id, clears it too.
    fixtures::set_marks(&mut core, c, &key, None, Some(true));
    assert!(core.marks.unread.contains(&key));
    fixtures::look_at(&mut core, c, None);
    fixtures::look_at(&mut core, c, Some(address(key.0, &key.1)));
    assert!(core.marks.unread.is_empty());
}

#[test]
fn turn_finishing_while_viewed_is_not_to_review() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let mut core = history_state(dir.path(), Provider::Codex, vec![session("t-1", &project)]);
    let c = fixtures::desktop(&mut core);
    let reply = resume(&mut core, c, Provider::Codex, "t-1", Some("next"));
    assert!(acknowledged(&reply), "{reply:?}");
    let index = owner(&core, "t-1");
    let session = fixtures::owned(&core, index);
    fixtures::look_at(&mut core, c, Some(session));
    finish_reads(&mut core, &fixtures::saved(&["earlier", "reply"]));
    assert!(core.agent_chat.sessions[index].busy);
    let context = AttemptContext {
        session_id: index.to_string(),
        attempt: 1,
    };
    finish_turn(&mut core, context.clone());
    assert!(core.marks.unread.is_empty());
    // A stray result of an idle conversation marks nothing either, looked at or not.
    finish_turn(&mut core, context.clone());
    fixtures::look_at(&mut core, c, None);
    finish_turn(&mut core, context);
    assert!(core.marks.unread.is_empty());
    let saved = crate::session_marks::Marks::load(&dir.path().join(crate::storage::FILE)).unwrap();
    assert!(saved.unread.is_empty());
    assert_eq!(saved.managed, [(Provider::Codex, "t-1".into())].into());
}

#[test]
fn desktop_snapshot_tracks_native_titles_after_opening_a_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let mut original = session("t-title", dir.path());
    original.title = String::new();
    let mut core = history_state(dir.path(), Provider::Codex, vec![original.clone()]);
    core.agent_chat
        .open_history(Provider::Codex, &original, Transcript::default());
    let mut listed = original.clone();
    listed.title = "Explain the build failure".into();
    fixtures::load(&mut core, &[listed]);
    let c = connect(&mut core);
    let title = |core: &mut HostCore| {
        let snapshot = fixtures::snapshot(core, c);
        assert_eq!(snapshot.sessions.len(), 1, "{:?}", snapshot.sessions);
        fixtures::row(&snapshot, "t-title").title.clone()
    };
    assert_eq!(title(&mut core), "Explain the build failure");
    Arc::make_mut(&mut core.codex_titles).insert(original.id, "Renamed in Codex".into());
    assert_eq!(title(&mut core), "Renamed in Codex");
}

mod protocol_clients {
    use super::*;

    /// Clients resume and join the same saved session: one conversation runs it, and
    /// another client resuming it with a message lands there too.
    #[test]
    fn resume_join_same_native_id_cannot_run_twice() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let mut core = history_state(dir.path(), Provider::Codex, vec![session("t-1", &project)]);
        let (a, b, c) = (connect(&mut core), connect(&mut core), connect(&mut core));
        let address = address(Provider::Codex, "t-1");
        let join = O::Sessions(SessionOperation::Join(address.clone()));
        assert!(acknowledged(&resume(
            &mut core,
            a,
            Provider::Codex,
            "t-1",
            None
        )));
        assert!(acknowledged(&request(&mut core, b, "b-join", join)));
        assert_eq!(owners(&core, "t-1"), 1);
        let resume = O::Sessions(SessionOperation::Resume {
            session: address,
            input: Some(submitted("go on")),
        });
        let resumed = request(&mut core, c, "c-resume", resume);
        assert!(acknowledged(&resumed), "{resumed:?}");
        assert_eq!(
            owners(&core, "t-1"),
            1,
            "another client's resume joins the same owner"
        );
    }

    /// A conversation the Agent names after a session another conversation already runs
    /// is not bound to it: two owners of one native session would race its writer.
    #[test]
    fn native_id_binding_rejects_collision() {
        let dir = tempfile::tempdir().unwrap();
        let mut core = fixtures::core(dir.path());
        let cwd = dir.path().to_string_lossy().into_owned();
        for provider in [
            Provider::Codex,
            Provider::Codex,
            Provider::Claude,
            Provider::Claude,
        ] {
            core.agent_chat.new_session(provider, cwd.clone());
        }
        core.agent_chat.sessions[0].native_id = Some("t-9".into());
        core.agent_chat.sessions[2].native_id = Some("c-9".into());
        let codex = core.agent_chat.sessions[1].context.clone();
        core.input(Input::AgentUpdate(Update::Bound {
            context: codex,
            native_id: "t-9".into(),
            daemon: false,
        }));
        let claude = core.agent_chat.sessions[3].context.clone();
        core.input(Input::AgentEvent(ProviderEvent::Message {
            context: claude,
            provider: "claude",
            payload: serde_json::json!({"type": "system", "subtype": "init", "session_id": "c-9"}),
        }));
        for (taken, refused) in [(0, 1), (2, 3)] {
            let refused = &core.agent_chat.sessions[refused];
            assert_eq!(
                refused.native_id, None,
                "conversation {taken}'s session stays its own"
            );
            assert!(refused.error.is_some(), "the refusal is shown");
        }
        assert_eq!(owners(&core, "t-9"), 1);
        assert_eq!(owners(&core, "c-9"), 1);
    }

    /// A Fork from another client gets its own execution identity: a new conversation and
    /// address, never the original's native session.
    #[test]
    fn fork_has_distinct_execution_identity() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let mut core = history_state(dir.path(), Provider::Codex, vec![session("t-1", &project)]);
        let (a, b) = (connect(&mut core), connect(&mut core));
        assert!(acknowledged(&resume(
            &mut core,
            a,
            Provider::Codex,
            "t-1",
            None
        )));
        finish_reads(&mut core, &fixtures::saved(&["earlier", "reply"]));
        let original = owner(&core, "t-1");
        let reply = fork(&mut core, b, address(Provider::Codex, "t-1"), "branch");
        assert!(acknowledged(&reply), "{reply:?}");
        let forked = core.agent_chat.sessions.len() - 1;
        assert_ne!(forked, original);
        let (original, forked) = (
            &core.agent_chat.sessions[original],
            &core.agent_chat.sessions[forked],
        );
        assert_ne!(forked.session.id, original.session.id);
        assert_ne!(forked.native_id.as_deref(), Some("t-1"));
        assert_ne!(forked.context, original.context);
        assert_eq!(owners(&core, "t-1"), 1);
    }
}
