use super::fixtures;
use super::*;
use crate::{
    agent_history::Role,
    domain::{AttemptContext, ProviderEvent},
    runtime::Provider,
};
use meerkat_protocol::view::SubmitMode;
use serde_json::json;

/// A session's first message goes once; the Agent's replies reach that session whatever its
/// client looks at meanwhile.
#[test]
fn new_chat_sends_once_and_routes_replies_after_browsing_away() {
    use meerkat_protocol::view::{HostSettingsPatch, Provider as WireProvider, SessionLocation};
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().join("agent-home"));
    let project = dir.path().to_string_lossy().into_owned();
    fixtures::list_project(&mut core, &project);
    let c = fixtures::desktop(&mut core);
    let location = SessionLocation::Project(project);
    let session = fixtures::create(&mut core, c, WireProvider::Codex, location, "  hello  ");
    fixtures::look_at(&mut core, c, Some(session.clone()));
    // A second message with nothing in it is refused: nothing to send, nor to queue.
    let again = fixtures::submit_input(&mut core, c, "again", &session, "", SubmitMode::Enqueue);
    assert_eq!(fixtures::failure(&again), "invalid_input");
    assert!(core.agent_chat.sessions[0].queue.is_empty());
    assert_eq!(core.agent_chat.sessions[0].transcript.messages.len(), 1);
    assert_eq!(
        core.agent_chat.sessions[0].transcript.messages[0].text,
        "hello"
    );
    assert!(core.agent_chat.sessions[0].busy);
    assert_eq!(core.agent_chat.take_jobs().len(), 1);
    // Claude is chosen for new sessions, and the client browses away.
    let patch = HostSettingsPatch {
        default_provider: Some(WireProvider::Claude),
        ..Default::default()
    };
    let chosen = fixtures::update_settings(&mut core, c, patch);
    assert!(fixtures::acknowledged(&chosen), "{chosen:?}");
    fixtures::look_at(&mut core, c, None);
    let context = core.agent_chat.sessions[0].context.clone();
    core.input(Input::AgentEvent(ProviderEvent::Message {
        context: context.clone(),
        provider: "codex",
        payload: json!({"method":"item/agentMessage/delta","params":{"itemId":"a","delta":"Hi"}}),
    }));
    core.input(Input::AgentEvent(ProviderEvent::Message { context: context.clone(), provider: "codex", payload: json!({"method":"item/completed","params":{"item":{"id":"a","type":"agentMessage","text":"Hi!"}}}) }));
    core.input(Input::AgentEvent(ProviderEvent::TurnResult {
        context,
        provider: "codex",
        payload: json!({"params":{"turn":{"status":"completed"}}}),
    }));
    let reply = &core.agent_chat.sessions[0];
    assert!(!reply.busy);
    assert_eq!(reply.transcript.messages.len(), 2);
    assert_eq!(reply.transcript.messages[1].role, Role::Assistant);
    assert_eq!(reply.transcript.messages[1].text, "Hi!");
    fixtures::look_at(&mut core, c, Some(session));
    // Looking at a Codex session keeps the Agent chosen for new ones.
    assert_eq!(core.settings.chat_agent, Provider::Claude);
}

/// The folder of a session without a project is no project: adding it is refused, and one
/// listed by hand is none to start in, unlike a project listed with it.
#[test]
fn a_folder_of_a_session_without_a_project_is_none_to_start_in() {
    use meerkat_protocol::view::{Provider as WireProvider, SessionLocation};
    let dir = tempfile::tempdir().unwrap();
    let scratch = dir.path().join("Meerkat/2026-10-18/chat");
    let existing = dir.path().join("project");
    for folder in [&scratch, &existing] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let (scratch, existing) = (
        scratch.to_string_lossy().into_owned(),
        existing.to_string_lossy().into_owned(),
    );
    // A list written by hand can hold the folder of a conversation without a project.
    let mut listed = crate::projects::ProjectList::default();
    listed.add(&scratch);
    listed.add(&existing);
    listed
        .save(&dir.path().join(crate::projects::FILE))
        .unwrap();
    let mut core = HostCore::new(CoreOptions {
        documents: Some(dir.path().to_path_buf()),
        ..fixtures::options(dir.path())
    });
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().join("agent-home"));
    // Adding one is refused.
    let owner = fixtures::connect(&mut core);
    let refused = fixtures::add_project(&mut core, owner, &scratch);
    assert_eq!(fixtures::failure(&refused), "project_projectless");
    let start = |location| fixtures::create_operation(WireProvider::Codex, location, "hi", false);
    let create = start(SessionLocation::Project(scratch));
    let refused = fixtures::request(&mut core, owner, "scratch", create);
    assert_eq!(fixtures::failure(&refused), "project_unavailable");
    assert!(core.agent_chat.sessions.is_empty());
    fixtures::create(
        &mut core,
        owner,
        WireProvider::Codex,
        SessionLocation::Project(existing.clone()),
        "hi",
    );
    assert_eq!(
        core.agent_chat.sessions[0].session.cwd, existing,
        "the project, not a folder of a conversation without one"
    );
}

#[test]
fn sending_without_a_project_runs_in_a_new_folder_named_after_the_message() {
    use meerkat_protocol::view::{Provider as WireProvider, SessionLocation};
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().join("agent-home"));
    core.documents = Some(dir.path().to_path_buf());
    let c = fixtures::desktop(&mut core);
    let location = SessionLocation::Default;
    fixtures::create(
        &mut core,
        c,
        WireProvider::Codex,
        location,
        "Fix the login bug",
    );
    let today = crate::agent_history::local_date(
        std::time::SystemTime::now(),
        crate::agent_history::utc_offset(),
    );
    let folder = dir
        .path()
        .join("Meerkat")
        .join(today)
        .join("fix-the-login-bug");
    let chat = &core.agent_chat.sessions[0];
    assert_eq!(chat.session.cwd, folder.to_string_lossy());
    assert!(folder.is_dir());
    assert!(chat.error.is_none(), "{:?}", chat.error);
    assert_eq!(core.agent_chat.take_jobs().len(), 1, "the message is sent");
}

/// The Hold commands queued for `job`'s worker since the last call.
fn holds(job: &mut crate::agent_chat::Job) -> Vec<bool> {
    std::iter::from_fn(|| job.commands.try_recv().ok())
        .filter_map(|command| match command {
            crate::agent_chat::Command::Hold(hold) => Some(hold),
            _ => None,
        })
        .collect()
}

/// A worker is held while a desktop client with its list open looks at its session, and let
/// go once the client looks elsewhere or closes its window; a Fork the client goes to takes
/// the hold from its original. Started before the client could look at it, a session's
/// worker starts let go and is held at once (one looked at before its first message starts
/// held: see `client_context::the_conversation_a_desktop_client_shows_keeps_its_process`).
#[test]
fn release_hold_follows_selection_and_chat_window() {
    use meerkat_protocol::view::{
        ClientOperation, ClientReplyPayload, SessionOperation, SubmittedPrompt,
    };
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().join("agent-home"));
    let c = fixtures::desktop(&mut core);
    let index = fixtures::start(&mut core, c, dir.path(), Provider::Codex, "hello");
    let mut first = core.agent_chat.take_jobs().remove(0);
    assert!(!first.hold, "started before the client looked at it");
    assert_eq!(holds(&mut first), [true]);
    let session = fixtures::owned(&core, index);
    // The window closes and opens again; the client goes to a new draft and back.
    fixtures::set_presence(&mut core, c, false, false);
    fixtures::set_presence(&mut core, c, true, false);
    fixtures::look_at(&mut core, c, None);
    fixtures::look_at(&mut core, c, Some(session.clone()));
    assert_eq!(holds(&mut first), [false, true, false, true]);
    // Once its turn ended (a client forks no running session), a fork is shown in place of
    // its original.
    core.input(Input::AgentUpdate(crate::agent_chat::Update::Bound {
        context: first.context.clone(),
        native_id: "t-1".into(),
        daemon: false,
    }));
    core.input(Input::AgentEvent(ProviderEvent::TurnResult {
        context: first.context.clone(),
        provider: "codex",
        payload: json!({"params": {"turn": {"status": "completed"}}}),
    }));
    let fork = ClientOperation::Sessions(SessionOperation::Fork {
        session,
        through: None,
        input: SubmittedPrompt {
            text: "branch".into(),
            attachments: Vec::new(),
        },
    });
    let forked = match fixtures::request(&mut core, c, "fork", fork) {
        ClientReplyPayload::SessionOpened(opened) => opened.session,
        other => panic!("not opened: {other:?}"),
    };
    fixtures::look_at(&mut core, c, Some(forked));
    // Its first message reads the saved original, found by its id without a listing.
    for read in core.agent_chat.take_reads() {
        let crate::agent_history::Job::Conversation(_, ticket, _) = read else {
            panic!("a conversation read")
        };
        core.input(Input::AgentHistoryLoaded(
            crate::agent_history::Loaded::Conversation(ticket, Err("none".into())),
        ));
    }
    let fork = core.agent_chat.take_jobs().remove(0);
    assert!(fork.hold);
    assert_eq!(holds(&mut first), [false]);
}

#[test]
fn blank_messages_and_unknown_events_do_not_create_work() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let cwd = dir.path().to_string_lossy().into_owned();
    let index = core.agent_chat.new_session(Provider::Codex, cwd).0;
    let c = fixtures::desktop(&mut core);
    let session = fixtures::owned(&core, index);
    let blank = fixtures::submit_input(&mut core, c, "blank", &session, " \n ", SubmitMode::Send);
    assert_eq!(fixtures::failure(&blank), "invalid_input");
    assert!(core.agent_chat.take_jobs().is_empty());
    core.input(Input::AgentEvent(ProviderEvent::Failure {
        context: AttemptContext {
            session_id: "999".into(),
            attempt: 1,
        },
        message: "stale".into(),
    }));
    assert!(core.agent_chat.sessions[index].error.is_none());
}

mod protocol_clients {
    use super::*;

    /// A completion from an earlier worker generation, reported after a client started the
    /// next turn, does not end the new one.
    #[test]
    fn old_generation_completion_cannot_end_new_turn() {
        let dir = tempfile::tempdir().unwrap();
        let (mut core, index, job) =
            fixtures::running(dir.path(), crate::runtime::Provider::Claude);
        let old = core.agent_chat.sessions[index].context.clone();
        let finished = |context| {
            Input::AgentEvent(crate::domain::ProviderEvent::TurnResult {
                context,
                provider: "claude",
                payload: serde_json::json!({"type": "result", "is_error": false, "result": "done"}),
            })
        };
        core.input(finished(old.clone()));
        assert!(!core.agent_chat.sessions[index].busy);
        let client = fixtures::connect(&mut core);
        let session = fixtures::owned(&core, index);
        let sent = fixtures::submit_input(
            &mut core,
            client,
            "next",
            &session,
            "next",
            SubmitMode::Send,
        );
        assert!(fixtures::acknowledged(&sent));
        assert!(core.agent_chat.sessions[index].busy);
        // A worker of an earlier attempt (replaced after a restart) reports its turn ended.
        let stale = crate::domain::AttemptContext {
            attempt: old.attempt - 1,
            ..old
        };
        core.input(finished(stale));
        assert!(
            core.agent_chat.sessions[index].busy,
            "the stale completion is ignored"
        );
        drop(job);
    }
}
