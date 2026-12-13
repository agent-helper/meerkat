use super::fixtures::{self, acknowledged};
use super::*;
use crate::agent_chat::Update;
use crate::application::ConnectionId;
use crate::{
    agent_history::{Origin, Session},
    attention::{HookEvent, Kind, Location},
    daemon::DaemonSnapshot,
    domain::{ApprovalId, AttemptContext, ProviderEvent},
    live::CodexLive,
    runtime::Provider,
};
use codex_app_server::ThreadStatus;
use meerkat_protocol::view::{
    ClientOperation, ClientReplyPayload, ObservationOperation, SessionAddress, SubmitMode,
};
use serde_json::{Value, json};

/// A core whose Agents' config directory is `<dir>/agent-home`, with no client yet.
fn attention_state(dir: &Path) -> HostCore {
    let mut core = HostCore::new(fixtures::options(dir));
    core.provider_root_override = Some(dir.join("agent-home"));
    core
}

fn key(provider: Provider, id: &str) -> crate::session_marks::Key {
    (provider, id.into())
}

/// A located hook report of `provider`'s session `id`, as the link thread sends it.
fn hook(provider: Provider, id: &str, location: Location, mut hook: Value) -> Input {
    hook["session_id"] = json!(id);
    hook["cwd"] = json!("/work/app");
    Input::Hook(HookEvent {
        key: key(provider, id),
        hook,
        location,
    })
}

fn stop(provider: Provider, id: &str, location: Location) -> Input {
    let stop = json!({"hook_event_name": "Stop", "last_assistant_message": "All done."});
    hook(provider, id, location, stop)
}

/// Claude asks to run `command` in session `id` and shows the prompt.
fn claude_approval(core: &mut HostCore, id: &str, location: Location, command: &str) {
    let request = json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash",
        "tool_input": {"command": command}});
    core.input(hook(Provider::Claude, id, location.clone(), request));
    let prompt = json!({"hook_event_name": "Notification",
        "notification_type": "permission_prompt", "message": "Claude needs your permission"});
    core.input(hook(Provider::Claude, id, location, prompt));
}

fn codex_approval(id: &str, location: Location, command: &str) -> Input {
    let request = json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash",
        "tool_input": {"command": command}});
    hook(Provider::Codex, id, location, request)
}

/// Each notification's session id, kind, location and whether it is handled, newest
/// first.
fn listed(core: &HostCore) -> Vec<(String, Kind, Location, bool)> {
    core.attention
        .notifications()
        .iter()
        .map(|n| (n.key.1.clone(), n.kind, n.location.clone(), n.done))
        .collect()
}

/// The newest notification of session `id`.
fn newest(core: &HostCore, id: &str) -> u64 {
    let notifications = core.attention.notifications();
    notifications.iter().find(|n| n.key.1 == id).unwrap().id
}

fn row(core: &HostCore, id: &str) -> (String, Kind, Location, bool) {
    let found = listed(core).into_iter().find(|(listed, ..)| listed == id);
    found.unwrap_or_else(|| panic!("{id} not listed: {:?}", listed(core)))
}

/// meerkat's Claude conversation on session `id`, whose process has gone: a terminal
/// may continue it. Not selected.
fn ended_conversation(core: &mut HostCore, id: &str) -> usize {
    let session = Session {
        provider: Provider::Claude,
        id: id.into(),
        title: "Fix the build".into(),
        cwd: "/work/app".into(),
        source: None,
        source_raw: None,
        origin: Origin::File(format!("/work/{id}.jsonl").into()),
        updated: std::time::UNIX_EPOCH,
    };
    let index = core
        .agent_chat
        .open_history(Provider::Claude, &session, Default::default());
    assert!(core.agent_chat.sessions[index.0].ended());
    index.0
}

/// A new session of `provider`'s in `<dir>/project`, which desktop client `c` started and
/// looks at (see [`fixtures::start`]), running its first turn. The login environment is
/// known: only then does the protocol take a message.
fn start_turn(
    core: &mut HostCore,
    c: ConnectionId,
    dir: &Path,
    provider: Provider,
) -> (usize, AttemptContext) {
    core.login_env = LoginEnvStatus::Ready;
    let index = fixtures::start(core, c, dir, provider, "go");
    let chat = &core.agent_chat.sessions[index];
    assert!(chat.busy && !chat.ended(), "meerkat runs it");
    let context = AttemptContext {
        session_id: index.to_string(),
        attempt: 1,
    };
    (index, context)
}

/// [`start_turn`] on native session `id`, as its worker reports once connected.
fn own_turn(
    core: &mut HostCore,
    c: ConnectionId,
    dir: &Path,
    provider: Provider,
    id: &str,
) -> (usize, AttemptContext) {
    let (index, context) = start_turn(core, c, dir, provider);
    core.input(Input::AgentUpdate(Update::Bound {
        context: context.clone(),
        native_id: id.into(),
        daemon: false,
    }));
    (index, context)
}

/// `c` goes into conversation `index`, off the notification list: it looks at it, then
/// tells its list open and the notification list closed.
fn enter(core: &mut HostCore, c: ConnectionId, index: usize) {
    let session = fixtures::owned(core, index);
    fixtures::look_at(core, c, Some(session));
    fixtures::set_presence(core, c, true, false);
}

/// `c` selects the session with `key`, which the Host runs no conversation of, off the
/// notification list: it looks at it, tells its list open and the notification list
/// closed, and marks it read.
fn view_session(core: &mut HostCore, c: ConnectionId, key: crate::session_marks::Key) {
    let session = SessionAddress::new(fixtures::wire_provider(key.0), key.1.clone()).unwrap();
    fixtures::look_at(core, c, Some(session));
    fixtures::set_presence(core, c, true, false);
    fixtures::set_marks(core, c, &key, None, Some(false));
}

/// `c` sends `text` as request `id` to conversation `index`, which takes it.
fn send(core: &mut HostCore, c: ConnectionId, id: &str, index: usize, text: &str) {
    let session = fixtures::owned(core, index);
    let sent = fixtures::submit_input(core, c, id, &session, text, SubmitMode::Send);
    assert!(acknowledged(&sent), "{sent:?}");
}

/// `c` queues `text` as request `id` in conversation `index`, while its turn runs.
fn enqueue(core: &mut HostCore, c: ConnectionId, id: &str, index: usize, text: &str) {
    let session = fixtures::owned(core, index);
    let queued = fixtures::submit_input(core, c, id, &session, text, SubmitMode::Enqueue);
    assert!(acknowledged(&queued), "{queued:?}");
}

/// `c` approves conversation `index`'s pending `approval` as request `id`: the reply.
fn approve(
    core: &mut HostCore,
    c: ConnectionId,
    id: &str,
    index: usize,
    approval: &ApprovalId,
) -> ClientReplyPayload {
    let respond = ClientOperation::RespondChoice {
        session: fixtures::owned(core, index),
        pending_id: core.pending_key(index, approval),
        choice_id: "approve".into(),
        review_token: None,
        feedback: None,
    };
    fixtures::request(core, c, id, respond)
}

/// `c` answers conversation `index`'s pending `question`, of one question, with `text` as
/// request `id`: the reply.
fn answer(
    core: &mut HostCore,
    c: ConnectionId,
    id: &str,
    index: usize,
    question: &ApprovalId,
    text: &str,
) -> ClientReplyPayload {
    let respond = ClientOperation::RespondAnswers {
        session: fixtures::owned(core, index),
        pending_id: core.pending_key(index, question),
        answers: vec![meerkat_protocol::view::QuestionAnswer {
            index: 0,
            answers: vec![text.into()],
        }],
    };
    fixtures::request(core, c, id, respond)
}

/// `c` acknowledges notification `id`, against the attention list it reads first.
fn acknowledge(core: &mut HostCore, c: ConnectionId, id: u64) {
    let read = ClientOperation::Observe(ObservationOperation::ReadAttention {
        source_filter: Default::default(),
        cursor: None,
        limit: 50,
        include_handled: true,
    });
    let expected_revision = match fixtures::request(core, c, "attention", read) {
        ClientReplyPayload::Attention(page) => page.revision,
        other => panic!("not attention: {other:?}"),
    };
    let acknowledge = ClientOperation::Observe(ObservationOperation::AcknowledgeAttention {
        source_filter: Default::default(),
        expected_revision,
        ids: vec![id.to_string()],
    });
    let reply = fixtures::request(core, c, "acknowledge", acknowledge);
    assert!(acknowledged(&reply), "{reply:?}");
}

#[test]
fn filtered_attention_can_be_acknowledged_after_a_hidden_notice_arrives() {
    use crate::attention::{Kind, Location};
    use meerkat_protocol::view::SessionSourceFilter;

    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let client = fixtures::desktop(&mut core);
    let now = std::time::SystemTime::now();
    core.attention.raise(
        (Provider::Codex, "visible".into()),
        Kind::Approval,
        "Visible".into(),
        "/p".into(),
        Location::Meerkat,
        now,
    );
    let source_filter = SessionSourceFilter {
        hide_claude_official: true,
        ..Default::default()
    };
    let read = ClientOperation::Observe(ObservationOperation::ReadAttention {
        source_filter,
        cursor: None,
        limit: 50,
        include_handled: false,
    });
    let ClientReplyPayload::Attention(page) = fixtures::request(&mut core, client, "read", read)
    else {
        panic!("expected attention");
    };
    assert_eq!(page.notices.len(), 1);
    core.attention.raise(
        (Provider::Claude, "hidden".into()),
        Kind::Approval,
        "Hidden".into(),
        "/p".into(),
        Location::Terminal,
        now,
    );
    let operation = ClientOperation::Observe(ObservationOperation::AcknowledgeAttention {
        expected_revision: page.revision,
        ids: vec![page.notices[0].id.clone()],
        source_filter,
    });
    let reply = fixtures::request(&mut core, client, "ack", operation);
    assert!(matches!(reply, ClientReplyPayload::Attention(page) if page.notices.is_empty()));
    assert!(
        core.attention
            .notifications()
            .iter()
            .any(|n| n.key.1 == "hidden" && !n.done)
    );
}

/// The Agent of attempt `context` asks to use `tool`; returns the event withdrawing it.
fn ask(core: &mut HostCore, context: &AttemptContext, tool: &str, input: Value) -> Input {
    use claude_code_sdk::{ApprovalToken, Event};
    let mut mapper = crate::adapters::claude::ClaudeEventMapper::new(context.clone());
    let token = ApprovalToken {
        request_id: tool.into(),
        generation: 1,
    };
    let request = json!({"tool_name": tool, "input": input});
    core.input(Input::AgentEvent(mapper.map(Event::Approval {
        token: token.clone(),
        request,
    })));
    Input::AgentEvent(mapper.map(Event::ApprovalCancelled { token }))
}

fn finish(core: &mut HostCore, context: &AttemptContext, result: &str) {
    core.input(Input::AgentEvent(ProviderEvent::TurnResult {
        context: context.clone(),
        provider: "claude",
        payload: json!({"type": "result", "is_error": false, "result": result}),
    }));
}

#[test]
fn hook_events_reach_the_notification_list() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = attention_state(dir.path());
    claude_approval(&mut core, "c-1", Location::Terminal, "cargo test");
    assert_eq!(
        listed(&core),
        [("c-1".into(), Kind::Approval, Location::Terminal, false)]
    );
    let item = &core.attention.notifications()[0];
    assert_eq!(
        (item.summary.as_str(), item.cwd.as_str()),
        ("Bash: cargo test", "/work/app")
    );
    assert_eq!(core.attention.pending(), 1);
    // Approved in the terminal: the tool runs, then the turn ends.
    let ran = json!({"hook_event_name": "PostToolUse"});
    core.input(hook(Provider::Claude, "c-1", Location::Terminal, ran));
    assert_eq!(core.attention.pending(), 0);
    core.input(stop(Provider::Claude, "c-1", Location::Terminal));
    assert_eq!(
        listed(&core),
        [
            ("c-1".into(), Kind::TurnDone, Location::Terminal, false),
            ("c-1".into(), Kind::Approval, Location::Terminal, true),
        ]
    );
}

#[test]
fn an_approval_reaches_attention_without_listing() {
    use crate::agent_history::{Job, Listing, Loaded};
    let dir = tempfile::tempdir().unwrap();
    let mut core = attention_state(dir.path());
    core.schedule_history();
    for job in core.agent_history.take_jobs() {
        if let Job::List(provider, generation) = job {
            core.input(Input::AgentHistoryLoaded(Loaded::List(
                provider,
                generation,
                Ok(Listing::default()),
            )));
        }
    }
    claude_approval(&mut core, "c-1", Location::Terminal, "cargo test");
    assert_eq!(core.attention.pending(), 1);
    assert!(
        !core
            .agent_history
            .take_jobs()
            .iter()
            .any(|job| matches!(job, Job::List(..)))
    );
}

#[test]
fn own_session_link_events_are_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = attention_state(dir.path());
    let c = fixtures::desktop(&mut core);
    let (_, context) = own_turn(&mut core, c, dir.path(), Provider::Claude, "c-1");
    // The client's window closes.
    fixtures::set_presence(&mut core, c, false, false);
    // The user's hooks run in meerkat's process too and report the same session.
    claude_approval(&mut core, "c-1", Location::Terminal, "cargo test");
    core.input(stop(Provider::Claude, "c-1", Location::Terminal));
    assert!(listed(&core).is_empty(), "{:?}", listed(&core));
    finish(&mut core, &context, "All done.");
    core.input(stop(Provider::Claude, "c-1", Location::Terminal));
    assert_eq!(
        listed(&core),
        [("c-1".into(), Kind::TurnDone, Location::Meerkat, false)]
    );
}

#[test]
fn own_session_continued_elsewhere_lists_link_events() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = attention_state(dir.path());
    ended_conversation(&mut core, "c-1");
    // A terminal resumed it: that process is the one waiting.
    core.input(fixtures::live(
        vec![fixtures::terminal("c-1", "/work/app", true)],
        Vec::new(),
    ));
    core.input(stop(Provider::Claude, "c-1", Location::Terminal));
    assert_eq!(
        listed(&core),
        [("c-1".into(), Kind::TurnDone, Location::Terminal, false)]
    );

    // Without live info of it (its watch may have failed), a terminal's report of c-2
    // lists too.
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let index = ended_conversation(&mut core, "c-2");
    core.agent_chat.sessions[index].session.cwd = project.to_string_lossy().into_owned();
    claude_approval(&mut core, "c-2", Location::Terminal, "cargo test");
    assert_eq!(
        row(&core, "c-2"),
        ("c-2".into(), Kind::Approval, Location::Terminal, false)
    );
    // Resumed from meerkat, it waits for nothing: sent from a client, it runs a new turn,
    // and what it waited for in the terminal is past.
    let c = fixtures::desktop(&mut core);
    core.login_env = LoginEnvStatus::Ready;
    enter(&mut core, c, index);
    send(&mut core, c, "go-on", index, "go on");
    assert!(core.agent_chat.sessions[index].busy);
    assert!(row(&core, "c-2").3, "handled");
    assert_eq!(core.attention.pending(), 1, "c-1's finished turn waits");
}

#[test]
fn own_session_approval_and_unviewed_turn_end_are_listed_at_meerkat() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = attention_state(dir.path());
    let c = fixtures::desktop(&mut core);
    // Until its native id is known, a conversation lists nothing.
    let (_, unbound) = start_turn(&mut core, c, dir.path(), Provider::Claude);
    ask(&mut core, &unbound, "Bash", json!({"command": "ls"}));
    assert!(listed(&core).is_empty());

    let (index, context) = own_turn(&mut core, c, dir.path(), Provider::Claude, "c-1");
    let cwd = core.agent_chat.sessions[index].session.cwd.clone();
    ask(
        &mut core,
        &context,
        "Bash",
        json!({"command": "cargo test"}),
    );
    assert_eq!(
        listed(&core),
        [("c-1".into(), Kind::Approval, Location::Meerkat, false)]
    );
    let item = &core.attention.notifications()[0];
    assert_eq!(
        (item.summary.as_str(), item.cwd.as_str()),
        ("Bash: cargo test", cwd.as_str())
    );
    // Answered by the client: handled when it is given.
    let approval = core.agent_chat.sessions[index].approvals[0].0.clone();
    let answered = approve(&mut core, c, "approve", index, &approval);
    assert!(acknowledged(&answered), "{answered:?}");
    assert_eq!(core.attention.pending(), 0);
    core.input(Input::AgentUpdate(Update::ApprovalResolved {
        context: context.clone(),
        id: approval,
    }));
    assert_eq!(core.attention.pending(), 0);
    // A question, withdrawn by the Agent.
    let question = json!({"questions": [{"question": "Which one?"}]});
    let withdrawn = ask(&mut core, &context, "AskUserQuestion", question);
    assert_eq!(
        listed(&core)[0],
        ("c-1".into(), Kind::Question, Location::Meerkat, false)
    );
    assert_eq!(core.attention.notifications()[0].summary, "Which one?");
    core.input(withdrawn);
    assert_eq!(core.attention.pending(), 0);
    // Asked again, and the turn ends in view (stopped): what it asked is past.
    let remove = json!({"command": "rm -rf build"});
    ask(&mut core, &context, "Bash", remove);
    finish(&mut core, &context, "Stopped.");
    assert_eq!(
        listed(&core)[0],
        ("c-1".into(), Kind::Approval, Location::Meerkat, true)
    );

    // The user leaves during the next turn (the client's window closes); it ends unseen.
    send(&mut core, c, "again", index, "again");
    fixtures::set_presence(&mut core, c, false, false);
    finish(&mut core, &context, "All done.");
    assert_eq!(
        listed(&core)[0],
        ("c-1".into(), Kind::TurnDone, Location::Meerkat, false)
    );
    assert_eq!(core.attention.notifications()[0].summary, "All done.");
    // Back in it, a new turn; it fails unseen.
    fixtures::set_presence(&mut core, c, true, false);
    assert_eq!(core.attention.pending(), 0);
    send(&mut core, c, "once-more", index, "once more");
    fixtures::set_presence(&mut core, c, false, false);
    core.input(Input::AgentEvent(ProviderEvent::Failure {
        context,
        message: "rate limited".into(),
    }));
    assert_eq!(
        listed(&core)[0],
        ("c-1".into(), Kind::Failed, Location::Meerkat, false)
    );
    assert_eq!(core.attention.notifications()[0].summary, "rate limited");
}

#[test]
fn queued_turn_end_is_listed_by_how_that_turn_ended() {
    use crate::agent_chat::ChatError;
    for (outcome, kind, summary) in [
        ("completed", Kind::TurnDone, "All set."),
        ("failed", Kind::Failed, "Rate limited"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut core = attention_state(dir.path());
        let c = fixtures::desktop(&mut core);
        let (index, context) = own_turn(&mut core, c, dir.path(), Provider::Codex, "t-1");
        // A message queued while the turn runs waits for its end; the user leaves.
        enqueue(&mut core, c, "then-this", index, "then this");
        assert_eq!(core.agent_chat.sessions[index].queue.len(), 1);
        fixtures::set_presence(&mut core, c, false, false);
        let ended = |status: &str, error: &str| {
            Input::AgentEvent(ProviderEvent::TurnResult {
                context: context.clone(),
                provider: "codex",
                payload: json!({"method": "turn/completed", "params": {"turn":
                    {"status": status, "error": {"message": error}}}}),
            })
        };
        // The turn fails: the message goes next, so nothing is listed: the conversation
        // runs on, and why the turn before failed shows while the message's turn runs.
        core.input(ended("failed", "Overloaded"));
        assert!(listed(&core).is_empty(), "{:?}", listed(&core));
        let running = &core.agent_chat.sessions[index];
        assert!(running.busy && running.queue.is_empty());
        let overloaded = ChatError::Agent("Overloaded".into());
        assert_eq!(running.shown_error(), Some(&overloaded));
        assert!(listed(&core).is_empty(), "{:?}", listed(&core));
        // Its turn replies and ends unseen: listed once, by how this turn ended.
        core.input(Input::AgentEvent(ProviderEvent::Message {
            context: context.clone(),
            provider: "codex",
            payload: json!({"method": "item/completed", "params": {"item":
                {"id": "b", "type": "agentMessage", "text": "All set."}}}),
        }));
        core.input(ended(outcome, "Rate limited"));
        assert_eq!(
            listed(&core),
            [("t-1".into(), kind, Location::Meerkat, false)],
            "{outcome}"
        );
        assert_eq!(core.attention.notifications()[0].summary, summary);
        // The failure before it is past.
        let failed = (outcome == "failed").then(|| ChatError::Agent("Rate limited".into()));
        let ended = &core.agent_chat.sessions[index];
        assert_eq!(ended.error, failed);
        assert_eq!(ended.shown_error(), failed.as_ref());
    }
}

#[test]
fn a_turn_end_is_listed_after_all_when_the_message_queued_after_it_cannot_go() {
    use crate::agent_chat::{ACTIVE_WRITER, Prompt};
    for way in ["gone", "refused", "held"] {
        for outcome in ["completed", "failed"] {
            let dir = tempfile::tempdir().unwrap();
            let mut core = attention_state(dir.path());
            let c = fixtures::desktop(&mut core);
            let (index, context) = own_turn(&mut core, c, dir.path(), Provider::Codex, "t-1");
            enqueue(&mut core, c, "then-this", index, "then this");
            fixtures::set_presence(&mut core, c, false, false);
            core.input(Input::AgentEvent(ProviderEvent::Message {
                context: context.clone(),
                provider: "codex",
                payload: json!({"method": "item/completed", "params": {"item":
                    {"id": "a", "type": "agentMessage", "text": "All set."}}}),
            }));
            // The project is gone: the message queued after the turn cannot go.
            if way == "gone" {
                std::fs::remove_dir_all(dir.path().join("project")).unwrap();
            }
            core.input(Input::AgentEvent(ProviderEvent::TurnResult {
                context: context.clone(),
                provider: "codex",
                payload: json!({"method": "turn/completed", "params": {"turn":
                    {"status": outcome, "error": {"message": "Rate limited"}}}}),
            }));
            // Else it goes, and the conversation runs on, until it does not reach the
            // Agent after all: refused, or the session held elsewhere.
            if way != "gone" {
                assert!(core.agent_chat.sessions[index].busy, "{way}");
                assert!(listed(&core).is_empty(), "{way} {outcome}");
            }
            match way {
                "refused" => core.input(Input::AgentUpdate(Update::Rejected {
                    context: context.clone(),
                    message: "refused".into(),
                    input: Some(Prompt {
                        text: "then this".into(),
                        images: Vec::new(),
                    }),
                })),
                "held" => core.input(Input::AgentEvent(ProviderEvent::Failure {
                    context: context.clone(),
                    message: format!("thread t-1 {ACTIVE_WRITER}"),
                })),
                _ => {}
            };
            // The turn's end is what the conversation stopped at; refused, it stopped
            // at the refusal.
            let (kind, summary) = match (way, outcome) {
                ("refused", _) => (Kind::Failed, "refused"),
                (_, "completed") => (Kind::TurnDone, "All set."),
                _ => (Kind::Failed, "Rate limited"),
            };
            let chat = &core.agent_chat.sessions[index];
            assert!(!chat.busy && chat.paused.is_some(), "{way} {outcome}");
            assert_eq!(
                listed(&core),
                [("t-1".into(), kind, Location::Meerkat, false)],
                "{way} {outcome}"
            );
            assert_eq!(core.attention.notifications()[0].summary, summary);
            assert!(core.marks.unread.contains(&key(Provider::Codex, "t-1")));
            // Listed once, whatever the client tells next.
            fixtures::set_presence(&mut core, c, false, false);
            assert_eq!(listed(&core).len(), 1);
        }
    }
}

#[test]
fn own_session_waits_while_any_of_its_approvals_is_unanswered() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = attention_state(dir.path());
    let c = fixtures::desktop(&mut core);
    let (index, context) = own_turn(&mut core, c, dir.path(), Provider::Claude, "c-1");
    ask(&mut core, &context, "Bash", json!({"command": "ls"}));
    let edit = json!({"file_path": "/work/app/a.rs"});
    let withdrawn = ask(&mut core, &context, "Edit", edit);
    let waiting = |core: &HostCore| {
        let notifications = core.attention.notifications();
        let pending: Vec<_> = notifications.iter().filter(|n| !n.done).collect();
        pending
            .iter()
            .map(|n| (n.kind, n.summary.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        waiting(&core),
        [(Kind::Approval, "Edit: /work/app/a.rs".into())]
    );
    // The Agent withdraws one: the other still waits.
    core.input(withdrawn);
    assert_eq!(waiting(&core), [(Kind::Approval, "Bash: ls".into())]);
    // Asked once more, then one answered by the client: the other still waits.
    let question = json!({"questions": [{"question": "Which one?"}]});
    let withdrawn = ask(&mut core, &context, "AskUserQuestion", question);
    let approvals = &core.agent_chat.sessions[index].approvals;
    let bash = approvals[0].0.clone();
    let asked = approvals[1].0.clone();
    let answered = approve(&mut core, c, "approve-bash", index, &bash);
    assert!(acknowledged(&answered), "{answered:?}");
    assert_eq!(waiting(&core), [(Kind::Question, "Which one?".into())]);
    // The answer lands; the question still waits.
    core.input(Input::AgentUpdate(Update::ApprovalResolved {
        context: context.clone(),
        id: bash,
    }));
    assert_eq!(waiting(&core), [(Kind::Question, "Which one?".into())]);
    // A question takes no approval; answered by the client, nothing waits, and nothing
    // comes back once the Agent no longer asks it.
    let refused = approve(&mut core, c, "approve-question", index, &asked);
    assert_eq!(fixtures::failure(&refused), "operation_unsupported");
    assert_eq!(waiting(&core), [(Kind::Question, "Which one?".into())]);
    let answered = answer(&mut core, c, "answer-question", index, &asked, "This one");
    assert!(acknowledged(&answered), "{answered:?}");
    assert_eq!(waiting(&core), []);
    core.input(withdrawn);
    assert_eq!(waiting(&core), []);
}

#[test]
fn own_codex_question_is_listed_as_a_question_until_answered() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = attention_state(dir.path());
    let c = fixtures::desktop(&mut core);
    let (index, context) = own_turn(&mut core, c, dir.path(), Provider::Codex, "t-1");
    let mut mapper = crate::adapters::codex::CodexEventMapper::new(context);
    let asked = mapper.map(codex_app_server::Event::Approval {
        token: codex_app_server::ApprovalToken {
            request_id: codex_app_server::RequestId::Number(0),
            generation: 1,
            sequence: 1,
        },
        method: "item/tool/requestUserInput".into(),
        request: json!({"threadId": "t-1", "turnId": "turn-1", "itemId": "i", "isBlocking": true,
            "questions": [{"id": "pick", "header": "Pick", "question": "Which one?",
                "isOther": true, "isSecret": false, "options": null}]}),
    });
    core.input(Input::AgentEvent(asked));
    assert_eq!(
        listed(&core),
        [("t-1".into(), Kind::Question, Location::Meerkat, false)]
    );
    assert_eq!(core.attention.notifications()[0].summary, "Which one?");
    let question = core.agent_chat.sessions[index].approvals[0].0.clone();
    let answered = answer(&mut core, c, "answer", index, &question, "That one");
    assert!(acknowledged(&answered), "{answered:?}");
    assert_eq!(core.attention.pending(), 0);
    let summaries = format!("{:?}", core.attention.notifications());
    assert!(!summaries.contains("That one"), "{summaries}");
}

#[test]
fn own_session_waits_no_more_once_its_last_answer_lands() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = attention_state(dir.path());
    let c = fixtures::desktop(&mut core);
    let (index, context) = own_turn(&mut core, c, dir.path(), Provider::Claude, "c-1");
    ask(&mut core, &context, "Bash", json!({"command": "ls"}));
    ask(&mut core, &context, "Edit", json!({"file_path": "a.rs"}));
    let approvals = &core.agent_chat.sessions[index].approvals;
    let (bash, edit) = (approvals[0].0.clone(), approvals[1].0.clone());
    // One answered, the other is what waits; both answered before the first answer lands,
    // nothing waits, and nothing comes back as the answers land.
    let answered = approve(&mut core, c, "approve-bash", index, &bash);
    assert!(acknowledged(&answered), "{answered:?}");
    let notifications = core.attention.notifications();
    let waits: Vec<_> = notifications.iter().filter(|n| !n.done).collect();
    assert_eq!(waits.len(), 1);
    assert_eq!(waits[0].summary, "Edit: a.rs");
    let answered = approve(&mut core, c, "approve-edit", index, &edit);
    assert!(acknowledged(&answered), "{answered:?}");
    assert_eq!(core.attention.pending(), 0);
    for id in [bash, edit] {
        core.input(Input::AgentUpdate(Update::ApprovalResolved {
            context: context.clone(),
            id,
        }));
    }
    assert_eq!(core.attention.pending(), 0);
}

#[test]
fn a_client_showing_a_session_leaves_its_turn_end_listed_for_every_client() {
    use super::fixtures::{acknowledged, connect, request};
    use meerkat_protocol::view::{ClientOperation, Provider as WireProvider, SessionAddress};
    let dir = tempfile::tempdir().unwrap();
    let mut core = attention_state(dir.path());
    core.input(fixtures::live(
        vec![fixtures::terminal("c-2", "/work/app", true)],
        Vec::new(),
    ));
    // A desktop (or phone) shows the session, its list open: that is the client's own.
    let viewer = connect(&mut core);
    let address = SessionAddress::new(WireProvider::Claude, "c-2").unwrap();
    for (id, operation) in [
        (
            "view",
            ClientOperation::SetClientView(Some(address.clone())),
        ),
        (
            "presence",
            ClientOperation::SetClientPresence {
                list_open: true,
                notifications_open: false,
            },
        ),
    ] {
        assert!(acknowledged(&request(&mut core, viewer, id, operation)));
    }
    assert_eq!(core.client(viewer).unwrap().view, Some(address));
    // Its turn's end is listed for every client: each marks what it views itself.
    core.input(stop(Provider::Claude, "c-2", Location::Terminal));
    assert_eq!(
        row(&core, "c-2"),
        ("c-2".into(), Kind::TurnDone, Location::Terminal, false)
    );
    assert_eq!(core.attention.pending(), 1);
}

/// The session a desktop client with its list open looks at is the one the user is in:
/// its turn's end is seen there, neither listed nor unread. (Whether a desktop on Settings
/// tells the Host its list is open is the desktop's.)
#[test]
fn the_conversation_a_desktop_client_is_in_sees_its_turn_end() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = attention_state(dir.path());
    let c = fixtures::desktop(&mut core);
    let (index, context) = own_turn(&mut core, c, dir.path(), Provider::Claude, "c-1");
    assert_eq!(core.held_conversation(), Some(ConversationId(index)));
    finish(&mut core, &context, "All done.");
    assert!(listed(&core).is_empty());
    assert_eq!(core.attention.pending(), 0);
    assert!(!core.marks.unread.contains(&key(Provider::Claude, "c-1")));
}

#[test]
fn notifications_list_is_not_viewing() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = attention_state(dir.path());
    let c = fixtures::desktop(&mut core);
    // meerkat's conversation, its turn ending while the client shows the notification list.
    let (index, context) = own_turn(&mut core, c, dir.path(), Provider::Claude, "c-1");
    assert_eq!(core.held_conversation(), Some(ConversationId(index)));
    fixtures::set_presence(&mut core, c, true, true);
    assert_eq!(core.held_conversation(), None);
    finish(&mut core, &context, "All done.");
    assert_eq!(
        row(&core, "c-1"),
        ("c-1".into(), Kind::TurnDone, Location::Meerkat, false)
    );
    assert_eq!(core.attention.pending(), 1);
    assert!(core.marks.unread.contains(&key(Provider::Claude, "c-1")));

    // A terminal's session the client looks at, then the list shown over it: its turn's
    // end is listed.
    core.input(fixtures::live(
        vec![fixtures::terminal("c-2", "/work/app", true)],
        Vec::new(),
    ));
    view_session(&mut core, c, key(Provider::Claude, "c-2"));
    fixtures::set_presence(&mut core, c, true, true);
    core.input(stop(Provider::Claude, "c-2", Location::Terminal));
    assert_eq!(
        row(&core, "c-2"),
        ("c-2".into(), Kind::TurnDone, Location::Terminal, false)
    );
    assert_eq!(core.attention.pending(), 2);
}

#[test]
fn vanished_live_session_settles_its_pending_items() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = attention_state(dir.path());
    let thread = CodexLive {
        session: None,
        thread_id: "t-1".into(),
        running: true,
        rollout: None,
        ..Default::default()
    };
    core.input(fixtures::live(
        vec![
            fixtures::terminal("c-1", "/work/app", true),
            fixtures::terminal("c-2", "/work/app", true),
        ],
        vec![thread.clone()],
    ));
    claude_approval(&mut core, "c-1", Location::Terminal, "cargo test");
    core.input(stop(Provider::Claude, "c-2", Location::Terminal));
    core.input(codex_approval("t-1", Location::CodexApp, "rm -rf build"));
    let timers = core.take_attention_timers();
    assert_eq!(timers.len(), 1);
    // c-1's terminal is killed: no SessionEnd, it just leaves the live info.
    core.input(fixtures::live(
        vec![fixtures::terminal("c-2", "/work/app", true)],
        vec![thread],
    ));
    assert_eq!(
        listed(&core),
        [
            ("c-2".into(), Kind::TurnDone, Location::Terminal, false),
            ("c-1".into(), Kind::Approval, Location::Terminal, true),
        ]
    );
    // So is the Codex thread's process, before its approval was due.
    core.input(fixtures::live(
        vec![fixtures::terminal("c-2", "/work/app", true)],
        Vec::new(),
    ));
    core.input(Input::AttentionDue(timers[0].key.clone(), timers[0].seq));
    assert_eq!(core.attention.pending(), 1, "{:?}", listed(&core));
    // c-2's terminal is closed after its turn ended: the user has not seen that yet.
    core.input(fixtures::live(Vec::new(), Vec::new()));
    assert_eq!(
        row(&core, "c-2"),
        ("c-2".into(), Kind::TurnDone, Location::Terminal, false)
    );
}

#[test]
fn own_codex_approval_names_what_it_asks_for() {
    use codex_app_server::{ApprovalToken, Event, RequestId};
    let dir = tempfile::tempdir().unwrap();
    let mut core = attention_state(dir.path());
    let c = fixtures::desktop(&mut core);
    let (_, context) = own_turn(&mut core, c, dir.path(), Provider::Codex, "t-1");
    let mut mapper = crate::adapters::codex::CodexEventMapper::new(context);
    let token = ApprovalToken {
        request_id: RequestId::Number(1),
        generation: 1,
        sequence: 1,
    };
    let request = json!({"threadId": "t-1", "turnId": "u-1", "itemId": "i-1",
        "command": "cargo test", "cwd": "/work/app"});
    core.input(Input::AgentEvent(mapper.map(Event::Approval {
        token,
        method: "item/commandExecution/requestApproval".into(),
        request,
    })));
    assert_eq!(
        listed(&core),
        [("t-1".into(), Kind::Approval, Location::Meerkat, false)]
    );
    assert_eq!(
        core.attention.notifications()[0].summary,
        "Bash: cargo test"
    );
}

#[test]
fn own_turn_end_stays_listed_when_its_process_leaves_the_live_info() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = attention_state(dir.path());
    let c = fixtures::desktop(&mut core);
    // meerkat's own process registers its session too: the live info lists it.
    let (_, context) = own_turn(&mut core, c, dir.path(), Provider::Claude, "c-1");
    core.input(fixtures::live(
        vec![fixtures::terminal("c-1", "/work/app", true)],
        Vec::new(),
    ));
    // The client goes to a new draft, which is no session of the Host's.
    fixtures::look_at(&mut core, c, None);
    finish(&mut core, &context, "All done.");
    // The idle process is released (or dies): it leaves the live info, unseen still.
    core.input(fixtures::live(Vec::new(), Vec::new()));
    assert_eq!(
        listed(&core),
        [("c-1".into(), Kind::TurnDone, Location::Meerkat, false)]
    );

    // A terminal that continued meerkat's conversation leaves: what it waited for is
    // handled.
    ended_conversation(&mut core, "c-2");
    core.input(fixtures::live(
        vec![fixtures::terminal("c-2", "/work/app", true)],
        Vec::new(),
    ));
    claude_approval(&mut core, "c-2", Location::Terminal, "cargo test");
    core.input(fixtures::live(Vec::new(), Vec::new()));
    assert_eq!(
        row(&core, "c-2"),
        ("c-2".into(), Kind::Approval, Location::Terminal, true)
    );
    assert_eq!(core.attention.pending(), 1);
}

#[test]
fn codex_permission_request_queues_a_timer_and_due_lists_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = attention_state(dir.path());
    // Claude asks only once its dialog has waited: no timer.
    claude_approval(&mut core, "c-1", Location::Terminal, "cargo test");
    assert!(core.take_attention_timers().is_empty());
    core.input(codex_approval("t-1", Location::CodexApp, "mkdir build"));
    assert!(
        listed(&core).iter().all(|(id, ..)| id != "t-1"),
        "Codex may approve it itself"
    );
    let timers = core.take_attention_timers();
    assert_eq!(timers.len(), 1);
    assert_eq!(timers[0].key, key(Provider::Codex, "t-1"));
    assert!(core.take_attention_timers().is_empty());
    core.input(Input::AttentionDue(timers[0].key.clone(), timers[0].seq));
    assert_eq!(
        listed(&core)[0],
        ("t-1".into(), Kind::Approval, Location::CodexApp, false)
    );
    assert_eq!(
        core.attention.notifications()[0].summary,
        "Bash: mkdir build"
    );
}

/// Going back to where a notification's session waits handles a finished turn: the client
/// acknowledges it (the jumps, and how one failed, are the desktop's; see
/// `state::sessions_tests::notices_are_counted_dismissed_and_jumped_to_only_where_this_machine_can`
/// and `chat_ui::notification_tests::handled_rows_are_marked_and_jump_errors_are_shown_under_their_row`).
#[test]
fn opening_a_notification_handles_a_finished_turn() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = attention_state(dir.path());
    core.input(stop(Provider::Claude, "c-1", Location::Terminal));
    core.input(stop(Provider::Codex, "t-1", Location::CodexApp));
    let (pane, app) = (newest(&core, "c-1"), newest(&core, "t-1"));
    assert!(!core.attention.get(app).unwrap().done);
    let c = fixtures::desktop(&mut core);
    acknowledge(&mut core, c, app);
    // Going to a finished turn handles it, and only it.
    assert!(core.attention.get(app).unwrap().done);
    assert!(!core.attention.get(pane).unwrap().done);

    // meerkat's own: the client goes into its session, which sees it.
    let (index, context) = own_turn(&mut core, c, dir.path(), Provider::Claude, "c-3");
    fixtures::look_at(&mut core, c, None);
    finish(&mut core, &context, "All done.");
    let own = newest(&core, "c-3");
    assert!(!core.attention.get(own).unwrap().done);
    fixtures::set_presence(&mut core, c, true, true);
    enter(&mut core, c, index);
    assert!(core.attention.get(own).unwrap().done);
}

#[test]
fn selecting_a_session_marks_its_turn_done_handled() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = attention_state(dir.path());
    core.input(fixtures::live(
        vec![
            fixtures::terminal("c-1", "/work/app", true),
            fixtures::terminal("c-2", "/work/app", true),
        ],
        Vec::new(),
    ));
    core.input(stop(Provider::Claude, "c-1", Location::Terminal));
    claude_approval(&mut core, "c-2", Location::Terminal, "cargo test");
    let c = fixtures::desktop(&mut core);
    fixtures::set_presence(&mut core, c, true, true);
    view_session(&mut core, c, key(Provider::Claude, "c-1"));
    assert_eq!(
        listed(&core),
        [
            ("c-2".into(), Kind::Approval, Location::Terminal, false),
            ("c-1".into(), Kind::TurnDone, Location::Terminal, true),
        ]
    );
    // Opening a session answers none of its approvals.
    fixtures::set_presence(&mut core, c, true, true);
    view_session(&mut core, c, key(Provider::Claude, "c-2"));
    assert_eq!(core.attention.pending(), 1);

    // meerkat's conversation, finished unseen, then selected from the list.
    let (index, context) = own_turn(&mut core, c, dir.path(), Provider::Claude, "c-3");
    fixtures::look_at(&mut core, c, None);
    finish(&mut core, &context, "All done.");
    assert_eq!(core.attention.pending(), 2);
    fixtures::set_presence(&mut core, c, true, true);
    enter(&mut core, c, index);
    assert_eq!(core.attention.pending(), 1);
}

#[test]
#[cfg(any(unix, windows))]
fn link_starts_once_the_login_environment_is_known() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = attention_state(dir.path());
    assert!(core.take_link_start().is_none(), "waits for the login env");
    core.input(Input::LoginEnvCaptured(Ok(())));
    let start = core.take_link_start().expect("starts");
    // Away from the real per-user directory unless main says otherwise.
    assert_eq!(start.socket, dir.path().join("link.sock"));
    assert!(core.take_link_start().is_none());
}

#[test]
#[cfg(not(any(unix, windows)))]
fn unsupported_local_links_do_not_start_or_affect_remote_control() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = attention_state(dir.path());
    core.input(Input::LoginEnvCaptured(Ok(())));
    assert!(core.take_link_start().is_none());
    assert!(!core.link_requested);
    assert!(core.take_link_start().is_none());
    assert!(core.remote.error.is_none());
}

const RUNNING: ThreadStatus = ThreadStatus::Active {
    approval: false,
    input: false,
};
const APPROVAL: ThreadStatus = ThreadStatus::Active {
    approval: true,
    input: false,
};
const ANSWER: ThreadStatus = ThreadStatus::Active {
    approval: false,
    input: true,
};

/// Codex asks the user `question` in session `id`.
fn codex_question(id: &str, location: Location, question: &str) -> Input {
    let ask = json!({"hook_event_name": "PreToolUse", "tool_name": "request_user_input",
        "tool_input": {"questions": [{"question": question}]}});
    hook(Provider::Codex, id, location, ask)
}

#[test]
fn daemon_hosted_codex_approval_uses_daemon_status_not_timer() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = attention_state(dir.path());
    // Terminals' TUIs run these threads on the shared daemon. t-1's hooks say what it
    // asks to run, and where; Codex may approve it itself, so that alone lists nothing.
    let threads =
        |t1, t3| fixtures::daemon("/work/app", &[("t-1", t1), ("t-2", RUNNING), ("t-3", t3)]);
    core.input(threads(RUNNING, RUNNING));
    core.input(codex_approval("t-1", Location::Terminal, "ls"));
    assert!(core.take_attention_timers().is_empty(), "no 6 s guess");
    assert!(listed(&core).is_empty());
    // Its next tool's report is not located; the daemon says it waits before the
    // (located, so slower) approval report comes: listed at once, with that tool, where
    // the hooks last placed it.
    let tool = json!({"hook_event_name": "PreToolUse", "tool_name": "Bash",
        "tool_input": {"command": "cargo test"}});
    core.input(hook(Provider::Codex, "t-1", Location::Unknown, tool));
    core.input(threads(APPROVAL, RUNNING));
    core.input(codex_approval("t-1", Location::Terminal, "cargo test"));
    assert!(core.take_attention_timers().is_empty());
    assert_eq!(
        listed(&core),
        [("t-1".into(), Kind::Approval, Location::Terminal, false)]
    );
    assert_eq!(
        core.attention.notifications()[0].summary,
        "Bash: cargo test"
    );
    // Codex asking a question lists nothing by itself either; the daemon's flag does.
    core.input(codex_question("t-3", Location::Terminal, "Which one?"));
    assert_eq!(listed(&core).len(), 1);
    core.input(threads(APPROVAL, ANSWER));
    assert_eq!(
        listed(&core),
        [
            ("t-3".into(), Kind::Question, Location::Terminal, false),
            ("t-1".into(), Kind::Approval, Location::Terminal, false),
        ],
        "t-1's wait is listed once"
    );
    assert_eq!(core.attention.notifications()[0].summary, "Which one?");
    // A thread no hook reported on: what it asks is not known, nor where.
    core.input(fixtures::daemon(
        "/work/app",
        &[("t-1", APPROVAL), ("t-2", APPROVAL), ("t-3", ANSWER)],
    ));
    assert_eq!(
        listed(&core)[0],
        ("t-2".into(), Kind::Approval, Location::Terminal, false)
    );
    assert_eq!(core.attention.notifications()[0].summary, "");

    // A timer started before its thread was listed (its first turn, before its rollout
    // was written) is the daemon's to decide once it is.
    core.input(codex_approval("t-4", Location::Terminal, "ls"));
    let timers = core.take_attention_timers();
    assert_eq!(timers.len(), 1);
    core.input(fixtures::daemon(
        "/work/app",
        &[
            ("t-1", APPROVAL),
            ("t-2", APPROVAL),
            ("t-3", ANSWER),
            ("t-4", RUNNING),
        ],
    ));
    core.input(Input::AttentionDue(timers[0].key.clone(), timers[0].seq));
    assert!(
        listed(&core).iter().all(|(id, ..)| id != "t-4"),
        "approved: {:?}",
        listed(&core)
    );
}

#[test]
fn daemon_flag_cleared_settles_the_notification() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = attention_state(dir.path());
    core.input(fixtures::daemon(
        "/work/app",
        &[("t-1", APPROVAL), ("t-2", APPROVAL), ("t-3", ANSWER)],
    ));
    assert_eq!(core.attention.pending(), 3, "{:?}", listed(&core));
    // Answered in the terminal: t-1 runs on.
    core.input(fixtures::daemon(
        "/work/app",
        &[("t-1", RUNNING), ("t-2", APPROVAL), ("t-3", ANSWER)],
    ));
    assert_eq!(
        row(&core, "t-1"),
        ("t-1".into(), Kind::Approval, Location::Terminal, true)
    );
    // t-2's turn ends as it is answered, its Stop reported before the daemon says so:
    // how the turn ended stays.
    core.input(stop(Provider::Codex, "t-2", Location::Terminal));
    core.input(fixtures::daemon(
        "/work/app",
        &[
            ("t-1", RUNNING),
            ("t-2", ThreadStatus::Idle),
            ("t-3", ANSWER),
        ],
    ));
    assert_eq!(
        row(&core, "t-2"),
        ("t-2".into(), Kind::TurnDone, Location::Terminal, false)
    );
    // t-3 leaves the daemon while it waits; t-1 asks again, a new wait.
    core.input(fixtures::daemon(
        "/work/app",
        &[("t-1", APPROVAL), ("t-2", ThreadStatus::Idle)],
    ));
    assert_eq!(
        row(&core, "t-3"),
        ("t-3".into(), Kind::Question, Location::Terminal, true)
    );
    assert_eq!(
        row(&core, "t-1"),
        ("t-1".into(), Kind::Approval, Location::Terminal, false)
    );
    // The daemon goes: what it listed is settled; the finished turn stays.
    core.input(Input::DaemonChanged(DaemonSnapshot::default()));
    assert_eq!(core.attention.pending(), 1, "{:?}", listed(&core));
    assert!(!core.attention.get(newest(&core, "t-2")).unwrap().done);
}

#[test]
fn codex_outside_the_daemon_keeps_the_timer() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = attention_state(dir.path());
    // The daemon is reached with another thread on it; t-1 runs in the Codex app.
    core.input(fixtures::daemon("/work/app", &[("t-shared", RUNNING)]));
    core.input(codex_approval("t-shared", Location::Terminal, "ls"));
    core.input(codex_approval("t-1", Location::CodexApp, "mkdir build"));
    let timers = core.take_attention_timers();
    let keys: Vec<_> = timers.iter().map(|arm| arm.key.clone()).collect();
    assert_eq!(keys, [key(Provider::Codex, "t-1")]);
    core.input(Input::AttentionDue(timers[0].key.clone(), timers[0].seq));
    assert_eq!(
        listed(&core),
        [("t-1".into(), Kind::Approval, Location::CodexApp, false)]
    );
    assert_eq!(
        core.attention.notifications()[0].summary,
        "Bash: mkdir build"
    );
    // Its question is listed at once.
    core.input(codex_question("t-1", Location::CodexApp, "Which one?"));
    assert_eq!(
        listed(&core)[0],
        ("t-1".into(), Kind::Question, Location::CodexApp, false)
    );
    // Once the daemon is gone, a thread that was on it is guessed at again.
    core.input(Input::DaemonChanged(DaemonSnapshot::default()));
    core.input(codex_approval("t-shared", Location::Terminal, "ls"));
    assert_eq!(core.take_attention_timers().len(), 1);
}

#[test]
fn daemon_thread_meerkat_runs_lists_each_wait_once() {
    use codex_app_server::{ApprovalToken, Event, RequestId};
    let dir = tempfile::tempdir().unwrap();
    let mut core = attention_state(dir.path());
    // A terminal's TUI on t-1 waits on an approval before meerkat joins the thread; no
    // hook said what, nor where.
    core.input(fixtures::daemon("/work/app", &[("t-1", APPROVAL)]));
    let waits = |location| vec![("t-1".to_string(), Kind::Approval, location, false)];
    assert_eq!(listed(&core), waits(Location::Terminal));
    assert_eq!(core.attention.notifications()[0].summary, "");
    // meerkat's conversation, which a desktop client is in, runs t-1 on the shared daemon,
    // as once joined.
    let c = fixtures::desktop(&mut core);
    let (index, context) = own_turn(&mut core, c, dir.path(), Provider::Codex, "t-1");
    let mut mapper = crate::adapters::codex::CodexEventMapper::new(context.clone());
    let token = |sequence| ApprovalToken {
        request_id: RequestId::Number(sequence as i64),
        generation: 1,
        sequence,
    };
    let approval = |sequence| Event::Approval {
        token: token(sequence),
        method: "item/commandExecution/requestApproval".into(),
        request: json!({"threadId": "t-1", "turnId": "u-1", "itemId": "i-1",
            "command": "cargo test", "cwd": "/work/app"}),
    };
    let answered = |sequence| Event::ApprovalCancelled {
        token: token(sequence),
    };
    // Joined, meerkat receives the same approval and shows it: the one entry moves to
    // meerkat, where it is shown and answered, as meerkat shows it.
    core.input(Input::AgentEvent(mapper.map(approval(1))));
    assert_eq!(listed(&core), waits(Location::Meerkat));
    assert_eq!(
        core.attention.notifications()[0].summary,
        "Bash: cargo test"
    );
    // Moved there, the flag clearing first leaves it to meerkat's own events.
    core.input(fixtures::daemon("/work/app", &[("t-1", RUNNING)]));
    assert_eq!(core.attention.pending(), 1);
    // Answered by the client: handled when it is given.
    let id = core.agent_chat.sessions[index].approvals[0].0.clone();
    let reply = approve(&mut core, c, "approve", index, &id);
    assert!(acknowledged(&reply), "{reply:?}");
    assert_eq!(core.attention.pending(), 0);
    core.input(Input::AgentUpdate(Update::ApprovalResolved { context, id }));
    assert_eq!(
        listed(&core),
        [("t-1".into(), Kind::Approval, Location::Meerkat, true)]
    );
    assert_eq!(core.attention.pending(), 0);
    // The user goes elsewhere while the turn runs. The daemon's flag comes first: listed
    // at the terminal, as meerkat shows nothing yet. Then the request reaches meerkat,
    // which shows it: the entry moves to meerkat, where it is answered, one still.
    fixtures::look_at(&mut core, c, None);
    core.input(fixtures::daemon("/work/app", &[("t-1", APPROVAL)]));
    assert_eq!(listed(&core)[0], waits(Location::Terminal)[0]);
    assert_eq!(core.attention.pending(), 1);
    core.input(Input::AgentEvent(mapper.map(approval(2))));
    assert_eq!(listed(&core)[0], waits(Location::Meerkat)[0]);
    assert_eq!(core.attention.notifications().len(), 2);
    assert_eq!(
        core.attention.notifications()[0].summary,
        "Bash: cargo test"
    );
    // The flag clears before meerkat hears the terminal answered: its item waits for that.
    core.input(fixtures::daemon("/work/app", &[("t-1", RUNNING)]));
    assert_eq!(core.attention.pending(), 1);
    core.input(Input::AgentEvent(mapper.map(answered(2))));
    assert_eq!(core.attention.pending(), 0);
    // The next request reaches meerkat first: one entry still.
    core.input(Input::AgentEvent(mapper.map(approval(3))));
    core.input(fixtures::daemon("/work/app", &[("t-1", APPROVAL)]));
    assert_eq!(core.attention.notifications().len(), 3);
    assert_eq!(core.attention.pending(), 1);
    core.input(Input::AgentEvent(mapper.map(answered(3))));
    core.input(fixtures::daemon("/work/app", &[("t-1", RUNNING)]));
    assert_eq!(core.attention.pending(), 0);

    // An answer only the terminal gives, asked while the client looks at the conversation:
    // listed all the same, where the hooks placed it. What the shared daemon waits for does
    // not follow what a client looks at; only the end of a turn the Host runs does (see
    // `the_conversation_a_desktop_client_is_in_sees_its_turn_end`).
    enter(&mut core, c, index);
    core.input(codex_question("t-1", Location::Terminal, "Which one?"));
    core.input(fixtures::daemon("/work/app", &[("t-1", ANSWER)]));
    assert_eq!(
        listed(&core)[0],
        ("t-1".into(), Kind::Question, Location::Terminal, false)
    );
    assert_eq!(core.attention.pending(), 1);
    // Answered there; asked again once the user went elsewhere: listed again.
    core.input(fixtures::daemon("/work/app", &[("t-1", RUNNING)]));
    assert_eq!(core.attention.pending(), 0);
    fixtures::look_at(&mut core, c, None);
    core.input(fixtures::daemon("/work/app", &[("t-1", ANSWER)]));
    assert_eq!(
        listed(&core)[0],
        ("t-1".into(), Kind::Question, Location::Terminal, false)
    );
    assert_eq!(core.attention.notifications()[0].summary, "Which one?");
    assert_eq!(core.attention.pending(), 1);
}

#[test]
fn daemon_approval_meerkat_does_not_show_is_listed() {
    use codex_app_server::{ApprovalToken, Event, RequestId};
    let dir = tempfile::tempdir().unwrap();
    let mut core = attention_state(dir.path());
    // meerkat's conversation runs t-1 on the shared daemon; the user goes elsewhere.
    let c = fixtures::desktop(&mut core);
    let (index, context) = own_turn(&mut core, c, dir.path(), Provider::Codex, "t-1");
    core.input(fixtures::daemon("/work/app", &[("t-1", RUNNING)]));
    fixtures::look_at(&mut core, c, None);
    // The daemon says t-1 waits on an approval meerkat's conversation never gets (one it
    // may not answer, such as a permission grant): listed, at the terminal, which can.
    core.input(fixtures::daemon("/work/app", &[("t-1", APPROVAL)]));
    let waits = |location| vec![("t-1".to_string(), Kind::Approval, location, false)];
    assert_eq!(listed(&core), waits(Location::Terminal));
    assert!(core.agent_chat.sessions[index].approvals.is_empty());
    // Answered there: settled.
    core.input(fixtures::daemon("/work/app", &[("t-1", RUNNING)]));
    assert_eq!(core.attention.pending(), 0);
    // Another flag, and then the request reaches meerkat, which shows it: the entry
    // moves to meerkat, one still.
    core.input(fixtures::daemon("/work/app", &[("t-1", APPROVAL)]));
    assert_eq!(listed(&core)[0], waits(Location::Terminal)[0]);
    let mut mapper = crate::adapters::codex::CodexEventMapper::new(context);
    let token = ApprovalToken {
        request_id: RequestId::Number(1),
        generation: 1,
        sequence: 1,
    };
    core.input(Input::AgentEvent(mapper.map(Event::Approval {
        token,
        method: "item/commandExecution/requestApproval".into(),
        request: json!({"threadId": "t-1", "turnId": "u-1", "itemId": "i-1",
            "command": "cargo test", "cwd": "/work/app"}),
    })));
    assert_eq!(listed(&core)[0], waits(Location::Meerkat)[0]);
    assert_eq!(core.attention.notifications().len(), 2);
    assert_eq!(core.attention.pending(), 1);
    assert_eq!(
        core.attention.notifications()[0].summary,
        "Bash: cargo test"
    );
}
