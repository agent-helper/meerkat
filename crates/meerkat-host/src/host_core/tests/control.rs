use super::fixtures;
use super::*;
use crate::{
    remote::control::{Change, Request},
    runtime::Provider,
};
use meerkat_protocol::v1 as pb;
use meerkat_protocol::view::{ClientOperation, SubmitMode};
use serde_json::json;

#[test]
fn remote_create_is_deduplicated_and_preserves_desktop_draft() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_string_lossy().into_owned();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().to_owned());
    fixtures::list_project(&mut core, &cwd);
    core.agent_chat.new_session(Provider::Claude, cwd.clone());
    let request = Change::Create {
        place: Default::default(),
        id: "once".into(),
        epoch: core.remote_control_epoch.clone(),
        project: cwd,
        provider: "codex".into(),
        text: "phone prompt".into(),
        permission: None,
        model: None,
        effort: None,
        attachments: Vec::new(),
        worktree: false,
    };
    let reply = core.phone_change("phone", request.clone());
    assert_eq!(
        fixtures::receipt(&reply).session.unwrap().session_id,
        format!("remote:{}:live-1", core.remote_control_epoch)
    );
    assert_eq!(core.phone_change("phone", request), reply);
    assert_eq!(core.agent_chat.sessions.len(), 2);
    assert_eq!(core.agent_chat.sessions[1].transcript.messages.len(), 1);
    assert_eq!(core.take_agent_chat_jobs().len(), 1);
    core.agent_chat.sessions[1].native_id = Some("native-id".into());
    let id = format!("remote:{}:live-1", core.remote_control_epoch);
    let detail = fixtures::conversation(&mut core, "codex", &id).unwrap();
    assert_eq!(fixtures::texts(&detail)[0], "phone prompt");
}

#[test]
fn remote_rejects_unknown_projects_empty_prompts_and_conflicting_retry_ids() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_string_lossy().into_owned();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().to_owned());
    fixtures::list_project(&mut core, &cwd);
    core.agent_chat.new_session(Provider::Claude, cwd.clone());
    for (project, text, error) in [
        ("/arbitrary".into(), "hello", "project_unavailable"),
        (cwd.clone(), "  ", "invalid_input"),
    ] {
        let response = core.phone_change(
            "phone",
            Change::Create {
                place: Default::default(),
                id: "invalid".into(),
                epoch: core.remote_control_epoch.clone(),
                project,
                provider: "codex".into(),
                text: text.into(),
                permission: None,
                model: None,
                effort: None,
                attachments: Vec::new(),
                worktree: false,
            },
        );
        assert_eq!(response.error(), error);
    }
    let request = Change::Create {
        place: Default::default(),
        id: "once".into(),
        epoch: core.remote_control_epoch.clone(),
        project: cwd.clone(),
        provider: "codex".into(),
        text: "hello".into(),
        permission: None,
        model: None,
        effort: None,
        attachments: Vec::new(),
        worktree: false,
    };
    core.phone_change("phone", request);
    let conflict = Change::Create {
        place: Default::default(),
        id: "once".into(),
        epoch: core.remote_control_epoch.clone(),
        project: cwd,
        provider: "codex".into(),
        text: "different".into(),
        permission: None,
        model: None,
        effort: None,
        attachments: Vec::new(),
        worktree: false,
    };
    assert_eq!(
        core.phone_change("phone", conflict).refused(),
        Some("id_conflict")
    );
    let busy = Change::Send {
        id: "next".into(),
        epoch: core.remote_control_epoch.clone(),
        provider: "codex".into(),
        session_id: format!("remote:{}:live-1", core.remote_control_epoch),
        text: "again".into(),
        attachments: Vec::new(),
    };
    assert_eq!(core.phone_change("phone", busy).error(), "session_busy");
}

#[test]
fn same_id_different_content_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.agent_chat
        .new_session(Provider::Claude, dir.path().to_string_lossy().into());
    core.agent_chat.sessions[0].busy = true;
    let send = |text: &str| Change::Enqueue {
        id: "same".into(),
        epoch: core.remote_control_epoch.clone(),
        provider: "claude".into(),
        session_id: core.control_id(0),
        text: text.into(),
        attachments: Vec::new(),
    };
    let (first, again, other) = (send("one"), send("one"), send("two"));
    let receipt = core.phone_change("phone", first);
    assert_eq!(receipt.result(), "queued", "{receipt}");
    // The same request again gets the first receipt, and is not queued twice.
    assert_eq!(core.phone_change("phone", again), receipt);
    assert_eq!(core.agent_chat.sessions[0].queue.len(), 1);
    // Other content under the id is refused as a request, not failed as a change.
    let conflict = core.phone_change("phone", other);
    assert_eq!(conflict.refused(), Some("id_conflict"), "{conflict}");
    assert_eq!(core.agent_chat.sessions[0].queue.len(), 1);
}

#[test]
fn receipts_keep_the_newest_and_let_the_oldest_go() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.agent_chat
        .new_session(Provider::Claude, dir.path().to_string_lossy().into());
    let resume = |core: &HostCore, id: &str| Change::ResumeQueue {
        id: id.into(),
        epoch: core.remote_control_epoch.clone(),
        provider: "claude".into(),
        session_id: core.control_id(0),
    };
    let first = core.phone_change("phone", resume(&core, "0"));
    assert_eq!(first.result(), "accepted", "{first}");
    // A long-running Host carries out more changes than it keeps receipts of: each is still
    // carried out, the oldest receipt going to make room.
    let mut last = first.clone();
    for at in 1..=2048 {
        last = core.phone_change("phone", resume(&core, &at.to_string()));
        assert_eq!(last.result(), "accepted", "change {at}: {last}");
    }
    // The oldest is gone: its id is carried out anew, not answered with its first receipt.
    let again = core.phone_change("phone", resume(&core, "0"));
    assert_eq!(again.result(), "accepted", "{again}");
    assert_ne!(again, first);
    // A recent one still gets its receipt, and other content under its id a conflict.
    assert_eq!(core.phone_change("phone", resume(&core, "2048")), last);
    let other = Change::Interrupt {
        id: "2048".into(),
        epoch: core.remote_control_epoch.clone(),
        provider: "claude".into(),
        session_id: core.control_id(0),
    };
    let conflict = core.phone_change("phone", other);
    assert_eq!(conflict.refused(), Some("id_conflict"), "{conflict}");
}

#[test]
fn control_snapshot_preserves_long_escaped_text() {
    use crate::agent_history::{Message, Role};
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.agent_chat
        .new_session(Provider::Claude, dir.path().to_string_lossy().into_owned());
    for _ in 0..5 {
        core.agent_chat.sessions[0]
            .transcript
            .messages
            .push(Message::new(Role::Assistant, "\u{0001}".repeat(16000)).into());
    }
    let id = format!("remote:{}:live-0", core.remote_control_epoch);
    let result = fixtures::conversation(&mut core, "claude", &id).unwrap();
    assert_eq!(result.messages.len(), 5);
    for text in fixtures::texts(&result) {
        assert_eq!(text, "\u{0001}".repeat(16000));
    }
    assert!(!result.truncated);
}

#[test]
fn remote_create_preserves_large_unicode_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_string_lossy().into_owned();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().to_owned());
    fixtures::list_project(&mut core, &cwd);
    core.agent_chat.new_session(Provider::Claude, cwd.clone());
    let text = "中文🙂".repeat(20000);
    let reply = core.phone_change(
        "phone",
        Change::Create {
            place: Default::default(),
            id: "large".into(),
            epoch: core.remote_control_epoch.clone(),
            project: cwd,
            provider: "codex".into(),
            text: text.clone(),
            permission: None,
            model: None,
            effort: None,
            attachments: Vec::new(),
            worktree: false,
        },
    );
    assert!(reply.error().is_empty(), "{reply}");
    assert_eq!(
        core.agent_chat.sessions[1].transcript.messages[0].text,
        text
    );
}

#[test]
fn desktop_restart_cannot_reuse_a_phone_conversation_or_replay_its_mutation() {
    let dir = tempfile::tempdir().unwrap();
    let mut old = fixtures::core(dir.path());
    old.login_env = LoginEnvStatus::Ready;
    old.provider_root_override = Some(dir.path().into());
    old.agent_chat
        .new_session(Provider::Claude, dir.path().to_string_lossy().into_owned());
    let id = format!("remote:{}:live-0", old.remote_control_epoch);
    let before = fixtures::conversation(&mut old, "claude", &id).unwrap();
    let mut new = fixtures::core(dir.path());
    new.agent_chat
        .new_session(Provider::Claude, dir.path().to_string_lossy().into_owned());
    let session_id = before.session.unwrap().session_id;
    assert_eq!(
        fixtures::conversation(&mut new, "claude", &session_id),
        Err("read_only".into())
    );
    let request = Change::Create {
        place: Default::default(),
        id: "old-request".into(),
        epoch: old.remote_control_epoch.clone(),
        project: dir.path().to_string_lossy().into_owned(),
        provider: "codex".into(),
        text: "hello".into(),
        permission: None,
        model: None,
        effort: None,
        attachments: Vec::new(),
        worktree: false,
    };
    assert_eq!(new.phone_change("phone", request).error(), "host_restarted");
    assert_eq!(new.agent_chat.sessions.len(), 1);
}

#[test]
fn options_reports_attachment_capabilities() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let options = fixtures::phone_options(&mut core);
    let caps = options.attachments.expect("photos are taken");
    assert_eq!(caps, crate::remote::attachments::capabilities());
    assert_eq!(caps.max_count, 4);
    assert_eq!(caps.chunk_bytes, crate::remote::attachments::CHUNK as u64);
}

#[test]
fn photo_uploads_are_refused_with_bare_codes() {
    use crate::remote::{attachments, control::Reply};
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let delete = |epoch: &str| Request::Attachment {
        epoch: epoch.into(),
        request: attachments::Request::Delete {
            attachment_id: "missing".into(),
        },
    };
    assert_eq!(
        core.control("phone", delete("old")),
        Reply::Refused("host_restarted".into())
    );
    let epoch = core.remote_control_epoch.clone();
    assert_eq!(
        core.control("phone", delete(&epoch)),
        Reply::Refused("attachment_not_found".into())
    );
    assert_eq!(
        fixtures::phone_put(&mut core, "phone", "u", b"not a png"),
        Err("invalid_image".into())
    );
}

#[test]
fn options_publish_host_epoch_and_existing_projects() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    fixtures::list_project(&mut core, &dir.path().to_string_lossy());
    core.agent_chat
        .new_session(Provider::Claude, dir.path().to_string_lossy().into_owned());
    let options = fixtures::phone_options(&mut core);
    assert_eq!(options.control_version, 1);
    assert_eq!(options.epoch, core.remote_control_epoch);
    assert_eq!(
        options.projects[0].id,
        dir.path().to_string_lossy().as_ref()
    );
}

#[test]
fn remote_followup_sends_once_and_keeps_the_desktop_selection() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().to_owned());
    fixtures::list_project(&mut core, &dir.path().to_string_lossy());
    core.agent_chat
        .new_session(Provider::Claude, dir.path().to_string_lossy().into_owned());
    let first = core.phone_change(
        "phone",
        Change::Create {
            place: Default::default(),
            id: "create".into(),
            epoch: core.remote_control_epoch.clone(),
            project: dir.path().to_string_lossy().into_owned(),
            provider: "codex".into(),
            text: "first".into(),
            permission: None,
            model: None,
            effort: None,
            attachments: Vec::new(),
            worktree: false,
        },
    );
    let jobs = core.take_agent_chat_jobs();
    core.agent_chat.sessions[1].busy = false;
    let request = Change::Send {
        id: "followup".into(),
        epoch: core.remote_control_epoch.clone(),
        provider: "codex".into(),
        session_id: fixtures::receipt(&first).session.unwrap().session_id,
        text: "second".into(),
        attachments: Vec::new(),
    };
    let reply = core.phone_change("phone", request.clone());
    assert_eq!(fixtures::texts(&fixtures::receipt(&reply))[1], "second");
    assert_eq!(core.phone_change("phone", request), reply);
    assert_eq!(core.agent_chat.sessions[1].transcript.messages.len(), 2);
    drop(jobs);
}

#[test]
#[ignore = "real Claude Code; uses the user's login in a temporary project"]
fn live_remote_controls_claude() {
    live_remote_controls("claude");
}

#[test]
#[ignore = "real Codex; uses the user's login in a temporary project"]
fn live_remote_controls_codex() {
    live_remote_controls("codex");
}

fn live_remote_controls(provider: &str) {
    use crate::runtime::login_env;
    use std::time::{Duration, Instant};
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    login_env::install(
        login_env::capture(std::path::Path::new(&shell), Duration::from_secs(10)).unwrap(),
    );
    {
        let project = crate::live_test::Project::new();
        let dir = tempfile::tempdir().unwrap();
        let mut core = fixtures::core(dir.path());
        core.login_env = LoginEnvStatus::Ready;
        core.agent_chat
            .new_session(Provider::Claude, project.cwd.to_string_lossy().into_owned());
        let (tx, rx) = std::sync::mpsc::channel();
        let mut workers = Vec::new();
        let created = core.phone_change("live-test-phone",Change::Create {
            place: Default::default(),
            id:"first".into(),epoch:core.remote_control_epoch.clone(),project:project.cwd.to_string_lossy().into_owned(),provider:provider.into(),
            text:"Reply with the single word ALPHA. Do not read or modify any files or use tools.".into(),permission:None,model:None,effort:None,attachments:Vec::new(), worktree: false,
        });
        assert!(created.error().is_empty(), "{created}");
        let session_id = fixtures::receipt(&created).session.unwrap().session_id;
        for (round, word) in [(1, "ALPHA"), (2, "BETA")] {
            if round == 2 {
                let response = core.phone_change("live-test-phone",Change::Send {
                    id:"second".into(),epoch:core.remote_control_epoch.clone(),provider:provider.into(),session_id:session_id.clone(),
                    text:"Reply with the single word BETA. Do not read or modify any files or use tools.".into(),
                 attachments: Vec::new(),
});
                assert!(response.error().is_empty(), "{response}");
            }
            let deadline = Instant::now() + Duration::from_secs(150);
            loop {
                for job in core.take_agent_history_jobs() {
                    core.input(Input::AgentHistoryLoaded(
                        job.run(&core.settings.runtime_paths, &core.settings.runtime_cache),
                    ));
                }
                for job in core.take_agent_chat_jobs() {
                    let tx = tx.clone();
                    workers.push(job.spawn(move |update| {
                        let _ = tx.send(update);
                    }));
                }
                let chat = &core.agent_chat.sessions[1];
                assert!(
                    chat.error.is_none(),
                    "{provider} round {round}: {:?}",
                    chat.error
                );
                if !chat.busy
                    && chat
                        .transcript
                        .messages
                        .iter()
                        .filter(|m| m.role == crate::agent_history::Role::Assistant)
                        .count()
                        >= round
                {
                    break;
                }
                assert!(Instant::now() < deadline, "{provider} timed out");
                if let Ok(update) = rx.recv_timeout(Duration::from_millis(250)) {
                    match update {
                        crate::agent_chat::Update::Event(event) => {
                            core.input(Input::AgentEvent(event));
                        }
                        update => {
                            core.input(Input::AgentUpdate(update));
                        }
                    }
                }
            }
            let detail = fixtures::conversation(&mut core, provider, &session_id).unwrap();
            let last = detail
                .messages
                .iter()
                .map(fixtures::message_of)
                .rev()
                .find(|m| m.role() == pb::Role::Assistant)
                .unwrap();
            assert!(last.text.contains(word), "{provider}: {last:?}");
            println!("{provider} remote round {round}: {word} verified");
        }
        drop(workers);
    }
}

/// What the live question test asks Claude: one question, asked with `AskUserQuestion`,
/// whose answer it then repeats.
const COLOR_PROMPT: &str = "Before doing anything else, use the AskUserQuestion tool to ask \
    me one question: which color do I prefer, with exactly two options, Red and Blue. After I \
    answer, reply with only the color I chose, one word, nothing else.";

/// A real Claude Code session (haiku) the Host started for a desktop client asks a question
/// with `AskUserQuestion`; the client answers it through the protocol's `RespondAnswers`,
/// and Claude goes on with that answer.
#[test]
#[ignore = "real Claude Code (haiku); uses the user's login in a temporary project"]
fn claude_question_is_answered_through_the_host() {
    use crate::agent_chat::{Conversation, Update};
    use crate::runtime::login_env;
    use meerkat_protocol::view::{
        ClientReplyPayload as R, ConversationDetail, MessageBody, MessageRole, PendingKind,
        Provider as WireProvider, QuestionAnswer, SessionLocation, SessionOperation,
        SubmittedPrompt,
    };
    use std::time::{Duration, Instant};
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    login_env::install(
        login_env::capture(std::path::Path::new(&shell), Duration::from_secs(10)).unwrap(),
    );
    // Declared before the workers, dropped after them: Claude has stopped before the
    // session it saved is deleted.
    let project = crate::live_test::Project::new();
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    // Claude Code's models, read as the Host reads them before a new session names one.
    let models = crate::adapters::read_models(
        Provider::Claude,
        &core.settings.runtime_paths,
        &core.settings.runtime_cache,
        None,
    )
    .expect("Claude Code's models");
    let ids: Vec<String> = models.iter().map(|o| o.id.clone()).collect();
    let haiku = ids
        .iter()
        .find(|id| *id == "haiku")
        .unwrap_or_else(|| panic!("Claude Code offers no haiku: {ids:?}"))
        .clone();
    core.input(Input::ModelsRead(Provider::Claude, Ok(models)));
    let desktop = fixtures::connect(&mut core);
    let path = project.cwd.to_string_lossy().into_owned();
    let listed = fixtures::add_project(&mut core, desktop, &path);
    assert!(matches!(listed, R::Projects(_)), "{listed:?}");
    let create = ClientOperation::Sessions(SessionOperation::Create {
        provider: WireProvider::Claude,
        location: SessionLocation::Project(path),
        source: None,
        input: SubmittedPrompt {
            text: COLOR_PROMPT.into(),
            attachments: Vec::new(),
        },
        permission: None,
        model: Some(haiku),
        effort: None,
        worktree: false,
    });
    let session = match fixtures::request(&mut core, desktop, "create", create) {
        R::SessionOpened(opened) => opened.session,
        other => panic!("not opened: {other:?}"),
    };
    let index = core.conversation_index(&session).unwrap();
    // The conversation as the desktop reads it.
    let read = |core: &mut HostCore| -> ConversationDetail {
        let read = ClientOperation::ReadConversation {
            session: session.clone(),
            before: None,
            limit: 50,
        };
        match fixtures::ask(core, desktop, "read", read) {
            R::Conversation(detail) => *detail,
            other => panic!("not a conversation: {other:?}"),
        }
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let mut workers = Vec::new();
    // Does the Host's work, taking in what its workers report, until `done` holds of the
    // conversation; at most 150 seconds.
    let mut run_until = |core: &mut HostCore, what: &str, done: &dyn Fn(&Conversation) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(150);
        loop {
            for job in core.take_agent_history_jobs() {
                core.input(Input::AgentHistoryLoaded(
                    job.run(&core.settings.runtime_paths, &core.settings.runtime_cache),
                ));
            }
            for job in core.take_agent_chat_jobs() {
                let tx = tx.clone();
                workers.push(job.spawn(move |update| {
                    let _ = tx.send(update);
                }));
            }
            let chat = &core.agent_chat.sessions[index];
            assert!(chat.error.is_none(), "waiting for {what}: {:?}", chat.error);
            if done(chat) {
                return;
            }
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            if let Ok(update) = rx.recv_timeout(Duration::from_millis(250)) {
                match update {
                    Update::Event(event) => core.input(Input::AgentEvent(event)),
                    update => core.input(Input::AgentUpdate(update)),
                }
            }
        }
    };
    let started = Instant::now();
    run_until(&mut core, "the question", &|chat| {
        !chat.approvals.is_empty() || !chat.busy
    });
    let detail = read(&mut core);
    let [pending] = detail.pending.as_slice() else {
        panic!("Claude did not wait for one answer: {detail:?}")
    };
    assert_eq!(pending.kind, PendingKind::Question, "{pending:?}");
    let [question] = pending.questions.as_slice() else {
        panic!("not one question: {pending:?}")
    };
    let labels: Vec<&str> = question.options.iter().map(|o| o.label.as_str()).collect();
    let is = |label: &str, color: &str| label.trim().eq_ignore_ascii_case(color);
    assert!(labels.iter().any(|l| is(l, "red")), "{labels:?}");
    let blue = labels
        .iter()
        .find(|l| is(l, "blue"))
        .unwrap_or_else(|| panic!("no Blue among {labels:?}"));
    println!(
        "Claude asked {:?} with {labels:?} after {:.1?}",
        question.question,
        started.elapsed()
    );
    let answer = ClientOperation::RespondAnswers {
        session: session.clone(),
        pending_id: pending.id.clone(),
        answers: vec![QuestionAnswer {
            index: 0,
            answers: vec![(*blue).to_owned()],
        }],
    };
    let answered = fixtures::ask(&mut core, desktop, "answer", answer);
    assert!(matches!(answered, R::Acknowledged(_)), "{answered:?}");
    assert!(
        read(&mut core).pending.is_empty(),
        "the question is answered"
    );
    run_until(&mut core, "the reply", &|chat| {
        !chat.approvals.is_empty() || !chat.busy
    });
    assert!(
        core.agent_chat.sessions[index].approvals.is_empty(),
        "Claude asked again: {:?}",
        read(&mut core).pending
    );
    let detail = read(&mut core);
    let reply = detail
        .transcript
        .messages
        .iter()
        .rev()
        .find(|m| {
            m.role == MessageRole::Assistant
                && matches!(m.body, MessageBody::Plain)
                && !m.text.trim().is_empty()
        })
        .expect("Claude replied");
    let word = reply.text.trim().trim_end_matches('.');
    assert!(is(word, "blue"), "Claude replied {:?}", reply.text);
    println!(
        "Claude replied {:?} after {:.1?}",
        reply.text,
        started.elapsed()
    );
    drop(workers);
}

/// What became of phone message `id` sent to conversation `index`, as the phone reads it:
/// its status and error.
fn receipt(core: &mut HostCore, index: usize, id: &str) -> (pb::InputStatus, Option<pb::Failure>) {
    let provider = match core.agent_chat.sessions[index].provider {
        Provider::Claude => "claude",
        Provider::Antigravity => "antigravity",
        Provider::Codex => "codex",
    };
    let session_id = core.control_id(index);
    let message = fixtures::message(core, "phone", provider, &session_id, id)
        .unwrap()
        .message
        .unwrap();
    (message.status(), message.error)
}

/// A failure as the snapshot carries it.
fn failure(code: &str, message: &str) -> pb::Failure {
    pb::Failure {
        code: code.into(),
        message: message.into(),
    }
}

/// The paired phone's change, written as `control.json` wrote it, in the current epoch.
fn phone(core: &mut HostCore, value: serde_json::Value) -> crate::remote::control::Answer {
    let mut value = value;
    value["epoch"] = json!(core.remote_control_epoch);
    let change = serde_json::from_value(value).expect("a change");
    core.phone_change("phone", change)
}

#[test]
fn phone_resume_joins_without_running_anything() {
    use crate::agent_history::{Origin, Session};
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().into());
    fixtures::list(
        &mut core,
        Session {
            provider: Provider::Claude,
            id: "saved".into(),
            title: "saved".into(),
            cwd: dir.path().to_string_lossy().into(),
            source: None,
            source_raw: None,
            origin: Origin::AppServer,
            updated: std::time::SystemTime::now(),
        },
    );
    let read = fixtures::conversation(&mut core, "claude", "saved").unwrap();
    assert!(read.capabilities.unwrap().resume);
    assert!(core.agent_chat.sessions.is_empty());
    let resumed = phone(
        &mut core,
        json!({"type":"resume","id":"r","provider":"claude","session_id":"saved"}),
    );
    assert!(resumed.error().is_empty(), "{resumed}");
    assert!(!core.agent_chat.has_pending_jobs());
    let sent = phone(
        &mut core,
        json!({"type":"send","id":"s","provider":"claude","session_id":"saved","text":"phone"}),
    );
    assert_eq!(sent.result(), "accepted", "{sent}");
}

#[test]
fn phone_queue_cancel_stop_and_epoch_are_explicit() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.agent_chat
        .new_session(Provider::Claude, dir.path().to_string_lossy().into());
    core.agent_chat.sessions[0].busy = true;
    let sid = format!("remote:{}:live-0", core.remote_control_epoch);
    let queued = phone(
        &mut core,
        json!({"type":"enqueue","id":"q","provider":"claude","session_id":sid,"text":"later"}),
    );
    assert_eq!(queued.result(), "queued", "{queued}");
    let cancelled = phone(
        &mut core,
        json!({"type":"cancel_queued","id":"c","provider":"claude","session_id":sid,"queue_id":"phone:q"}),
    );
    assert_eq!(
        fixtures::receipt(&cancelled).queue[0].status(),
        pb::InputStatus::Cancelled,
        "{cancelled}"
    );
    let stale = phone(
        &mut core,
        json!({"type":"respond","id":"a","provider":"claude","session_id":sid,"pending_id":"old","operation":"approve"}),
    );
    assert_eq!(stale.error(), "stale_pending");
    let request = serde_json::from_value(
        json!({"type":"interrupt","id":"stop","epoch":"old","provider":"claude","session_id":sid}),
    )
    .unwrap();
    assert_eq!(
        core.phone_change("phone", request).error(),
        "host_restarted"
    );
}

#[test]
fn phone_failed_delivery_never_overwrites_desktop_draft() {
    use crate::domain::ProviderEvent;
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().into());
    core.agent_chat
        .new_session(Provider::Claude, dir.path().to_string_lossy().into());
    let sid = format!("remote:{}:live-0", core.remote_control_epoch);
    let response = phone(
        &mut core,
        json!({"type":"send","id":"s","provider":"claude","session_id":sid,"text":"phone"}),
    );
    assert_eq!(response.result(), "accepted");
    let context = core.agent_chat.sessions[0].context.clone();
    core.input(Input::AgentUpdate(crate::agent_chat::Update::Rejected {
        context: context.clone(),
        message: "not sent".into(),
        input: Some(crate::agent_chat::Prompt {
            text: "phone".into(),
            images: Vec::new(),
        }),
    }));
    let snapshot = fixtures::conversation(&mut core, "claude", &sid).unwrap();
    assert_eq!(
        snapshot.queue[0].status(),
        pb::InputStatus::Failed,
        "{snapshot:?}"
    );
    core.input(Input::AgentEvent(ProviderEvent::ProcessExited {
        context,
        code: None,
        forced: false,
    }));
}

#[test]
fn phone_stop_pauses_queue_and_preserves_desktop_state() {
    use crate::agent_chat::{Command, Update};
    use crate::domain::ProviderEvent;
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().into());
    core.agent_chat
        .new_session(Provider::Claude, dir.path().to_string_lossy().into());
    let sid = format!("remote:{}:live-0", core.remote_control_epoch);
    phone(
        &mut core,
        json!({"type":"send","id":"s","provider":"claude","session_id":sid,"text":"same"}),
    );
    let mut job = core.take_agent_chat_jobs().remove(0);
    assert!(
        matches!(job.commands.try_recv().unwrap(),Command::RemoteSend {id,..} if id=="phone:s")
    );
    let context = core.agent_chat.sessions[0].context.clone();
    core.input(Input::AgentUpdate(Update::RemoteDelivery {
        context: context.clone(),
        id: "phone:s".into(),
        error: None,
    }));
    phone(
        &mut core,
        json!({"type":"enqueue","id":"q","provider":"claude","session_id":sid,"text":"same"}),
    );
    let stop = phone(
        &mut core,
        json!({"type":"interrupt","id":"stop","provider":"claude","session_id":sid}),
    );
    assert_eq!(stop.result(), "accepted");
    assert!(matches!(
        job.commands.try_recv().unwrap(),
        Command::Interrupt
    ));
    // Claude Code reports a stopped turn as an error result, aborted.
    core.input(Input::AgentEvent(ProviderEvent::TurnResult {
        context,
        provider: "claude",
        payload: json!({"type":"result","subtype":"error_during_execution","is_error":true,"terminal_reason":"aborted_tools","errors":[]}),
    }));
    let stopped = core
        .remote_inputs
        .iter()
        .find(|q| q.id == "phone:s")
        .unwrap();
    assert_eq!(stopped.status, "interrupted");
    assert!(stopped.error.is_none());
    assert!(!core.agent_chat.sessions[0].busy);
    assert!(job.commands.try_recv().is_err());
    phone(
        &mut core,
        json!({"type":"resume_queue","id":"go","provider":"claude","session_id":sid}),
    );
    core.advance_queues();
    assert!(
        matches!(job.commands.try_recv().unwrap(),Command::RemoteSend {id,..} if id=="phone:q")
    );
}

#[test]
fn desktop_and_phone_claim_approvals_once() {
    use crate::adapters::claude::ClaudeEventMapper;
    use crate::domain::AttemptContext;
    use claude_code_sdk::{ApprovalToken, Event};
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().into());
    core.agent_chat
        .new_session(Provider::Claude, dir.path().to_string_lossy().into());
    let sid = format!("remote:{}:live-0", core.remote_control_epoch);
    phone(
        &mut core,
        json!({"type":"send","id":"s","provider":"claude","session_id":sid,"text":"hello"}),
    );
    let mut jobs = core.take_agent_chat_jobs();
    let mut mapper = ClaudeEventMapper::new(AttemptContext {
        session_id: "0".into(),
        attempt: 1,
    });
    let event = mapper.map(Event::Approval {
        token: ApprovalToken {
            request_id: "req".into(),
            generation: 1,
        },
        request: json!({"tool_name":"Bash","input":{"command":"pwd"}}),
    });
    assert!(matches!(
        event,
        crate::domain::ProviderEvent::ApprovalRequested { .. }
    ));
    core.input(Input::AgentEvent(event));
    let snap = fixtures::conversation(&mut core, "claude", &sid).unwrap();
    let pending = snap.pending[0].id.clone();
    // The desktop answers first.
    let desktop = fixtures::connect(&mut core);
    let respond = ClientOperation::RespondChoice {
        session: fixtures::owned(&core, 0),
        pending_id: pending.clone(),
        choice_id: "approve".into(),
        review_token: None,
        feedback: None,
    };
    let answered = fixtures::request(&mut core, desktop, "approve", respond);
    assert!(fixtures::acknowledged(&answered), "{answered:?}");
    let stale = phone(
        &mut core,
        json!({"type":"respond","id":"answer","provider":"claude","session_id":sid.clone(),"pending_id":pending,"operation":"approve"}),
    );
    assert_eq!(stale.error(), "stale_pending", "{stale}");
    core.input(Input::AgentEvent(mapper.map(Event::Approval {
        token: ApprovalToken {
            request_id: "req2".into(),
            generation: 1,
        },
        request: json!({"tool_name":"Bash","input":{"command":"pwd"}}),
    })));
    let snap = fixtures::conversation(&mut core, "claude", &sid).unwrap();
    let request: Change = serde_json::from_value(json!({"type":"respond","id":"mobile-answer","epoch":core.remote_control_epoch,"provider":"claude","session_id":sid,"pending_id":snap.pending[0].id,"operation":"reject"})).unwrap();
    let accepted = core.phone_change("phone", request.clone());
    assert_eq!(accepted.result(), "accepted");
    assert_eq!(core.phone_change("phone", request), accepted);
    assert!(core.agent_chat.sessions[0].approvals.is_empty());
    let mut decisions = Vec::new();
    while let Ok(command) = jobs[0].commands.try_recv() {
        if let crate::agent_chat::Command::Approval(_, allow) = command {
            decisions.push(allow);
        }
    }
    assert_eq!(decisions, vec![true, false]);
}

#[test]
fn phone_snapshot_carries_turn_and_wait_start() {
    use crate::adapters::claude::ClaudeEventMapper;
    use crate::domain::{AttemptContext, ProviderEvent};
    use claude_code_sdk::{ApprovalToken, Event};
    let now_ms = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    };
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().into());
    core.agent_chat
        .new_session(Provider::Claude, dir.path().to_string_lossy().into());
    let sid = format!("remote:{}:live-0", core.remote_control_epoch);
    let snapshot = |core: &mut HostCore| fixtures::conversation(core, "claude", &sid).unwrap();
    let before = now_ms();
    phone(
        &mut core,
        json!({"type":"send","id":"s","provider":"claude","session_id":sid,"text":"hello"}),
    );
    let _jobs = core.take_agent_chat_jobs();
    let snap = snapshot(&mut core).states.unwrap();
    let running = snap.running_since_ms.unwrap() as u64;
    assert!(before <= running && running <= now_ms(), "{snap:?}");
    assert!(snap.waiting_since_ms.is_none());

    let context = AttemptContext {
        session_id: "0".into(),
        attempt: 1,
    };
    let mut mapper = ClaudeEventMapper::new(context.clone());
    core.input(Input::AgentEvent(mapper.map(Event::Approval {
        token: ApprovalToken {
            request_id: "req".into(),
            generation: 1,
        },
        request: json!({"tool_name":"Bash","input":{"command":"pwd"}}),
    })));
    let snap = snapshot(&mut core).states.unwrap();
    let waiting = snap.waiting_since_ms.unwrap() as u64;
    assert!(waiting >= running);
    // Fixed for the turn: reading again changes nothing, so the catalog has nothing to push.
    assert_eq!(snapshot(&mut core).states.unwrap(), snap);

    core.input(Input::AgentEvent(ProviderEvent::TurnResult {
        context,
        provider: "claude",
        payload: json!({"type":"result","result":"done"}),
    }));
    let snap = snapshot(&mut core).states.unwrap();
    assert!(snap.running_since_ms.is_none(), "{snap:?}");
    assert!(snap.waiting_since_ms.is_none());
}

#[test]
fn phone_can_lookup_message_outside_snapshot_window() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.agent_chat
        .new_session(Provider::Claude, dir.path().to_string_lossy().into());
    core.agent_chat.sessions[0].busy = true;
    let sid = format!("remote:{}:live-0", core.remote_control_epoch);
    let queued = phone(
        &mut core,
        json!({"type":"enqueue","id":"q","provider":"claude","session_id":sid,"text":"later"}),
    );
    let id = queued.message_id();
    let response = fixtures::message(&mut core, "phone", "claude", &sid, id).unwrap();
    assert_eq!(response.message.unwrap().status(), pb::InputStatus::Queued);
}

fn pump_remote(
    core: &mut HostCore,
    rx: &std::sync::mpsc::Receiver<crate::agent_chat::Update>,
    tx: &std::sync::mpsc::Sender<crate::agent_chat::Update>,
    workers: &mut Vec<crate::agent_chat::Worker>,
    done: impl Fn(&HostCore) -> bool,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    loop {
        for job in core.take_agent_history_jobs() {
            if matches!(job, crate::agent_history::Job::List(..)) {
                continue;
            }
            core.input(Input::AgentHistoryLoaded(
                job.run(&core.settings.runtime_paths, &core.settings.runtime_cache),
            ));
        }
        for job in core.take_agent_chat_jobs() {
            let tx = tx.clone();
            workers.push(job.spawn(move |update| {
                let _ = tx.send(update);
            }));
        }
        if done(core) {
            return;
        }
        assert!(
            core.agent_chat.sessions.iter().all(|c| c.error.is_none()),
            "provider failed: {:?}; inputs: {:?}",
            core.agent_chat
                .sessions
                .iter()
                .map(|c| &c.error)
                .collect::<Vec<_>>(),
            core.remote_inputs
                .iter()
                .map(|q| (&q.id, q.status, &q.error))
                .collect::<Vec<_>>()
        );
        assert!(
            std::time::Instant::now() < deadline,
            "provider timed out: {:?}",
            core.agent_chat.sessions.last().map(|c| &c.error)
        );
        if let Ok(update) = rx.recv_timeout(std::time::Duration::from_millis(100)) {
            match update {
                crate::agent_chat::Update::Event(event) => {
                    core.input(Input::AgentEvent(event));
                }
                update => {
                    core.input(Input::AgentUpdate(update));
                }
            }
        }
    }
}

#[test]
#[ignore = "real Codex login and network, dedicated temporary session"]
fn live_remote_codex_stop_queue_and_historical_resume() {
    use crate::runtime::login_env;
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    login_env::install(
        login_env::capture(
            std::path::Path::new(&shell),
            std::time::Duration::from_secs(10),
        )
        .unwrap(),
    );
    let project = crate::live_test::Project::new();
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.agent_chat
        .new_session(Provider::Claude, project.cwd.to_string_lossy().into());
    let created = phone(
        &mut core,
        json!({"type":"create","id":"start","provider":"codex","project":project.cwd,"text":"Print the numbers 1 through 5000, one per line. Do not use tools or access files."}),
    );
    assert_eq!(created.result(), "accepted", "{created}");
    let sid = fixtures::receipt(&created).session.unwrap().session_id;
    let (tx, rx) = std::sync::mpsc::channel();
    let mut workers = Vec::new();
    pump_remote(&mut core, &rx, &tx, &mut workers, |s| {
        s.remote_inputs[0].status == "sent" || s.remote_inputs[0].status == "failed"
    });
    assert_eq!(
        core.remote_inputs[0].status, "sent",
        "{:?}",
        core.remote_inputs[0].error
    );
    println!("Codex: initial input delivered");
    let queued = phone(
        &mut core,
        json!({"type":"enqueue","id":"next","provider":"codex","session_id":sid,"text":"Reply with only QUEUED. Do not use tools."}),
    );
    assert_eq!(queued.result(), "queued", "{queued}");
    let stop = phone(
        &mut core,
        json!({"type":"interrupt","id":"stop","provider":"codex","session_id":sid}),
    );
    assert_eq!(stop.result(), "accepted", "{stop}");
    pump_remote(&mut core, &rx, &tx, &mut workers, |s| {
        !s.agent_chat.sessions[1].busy
    });
    assert_eq!(core.remote_inputs[1].status, "queued");
    println!("Codex: interrupt ended current turn, queue stayed paused");
    phone(
        &mut core,
        json!({"type":"resume_queue","id":"go","provider":"codex","session_id":sid}),
    );
    core.advance_queues();
    pump_remote(&mut core, &rx, &tx, &mut workers, |s| {
        matches!(s.remote_inputs[1].status, "completed" | "failed")
    });
    assert_eq!(
        core.remote_inputs[1].status, "completed",
        "{:?}",
        core.remote_inputs[1].error
    );
    assert!(
        core.agent_chat.sessions[1]
            .transcript
            .messages
            .iter()
            .any(|m| m.role == crate::agent_history::Role::Assistant && m.text.contains("QUEUED"))
    );
    println!("Codex: queued input sent after explicit queue resume");
    pump_remote(&mut core, &rx, &tx, &mut workers, |s| {
        s.agent_chat.sessions[1].ended()
    });
    let native = core.agent_chat.sessions[1].native_id.clone().unwrap();
    let saved = core
        .continued_session(Provider::Codex, &native, &project.cwd.to_string_lossy())
        .unwrap();
    drop(workers);
    let mut resumed = fixtures::core(dir.path());
    resumed.login_env = LoginEnvStatus::Ready;
    fixtures::list(&mut resumed, saved);
    let reply = phone(
        &mut resumed,
        json!({"type":"resume","id":"resume","provider":"codex","session_id":native}),
    );
    assert_eq!(reply.result(), "accepted", "{reply}");
    assert!(!resumed.agent_chat.has_pending_jobs());
    let reply = phone(
        &mut resumed,
        json!({"type":"send","id":"continue","provider":"codex","session_id":native,"text":"Reply with only RESUMED. Do not use tools."}),
    );
    assert_eq!(reply.result(), "accepted", "{reply}");
    let (tx, rx) = std::sync::mpsc::channel();
    let mut workers = Vec::new();
    pump_remote(&mut resumed, &rx, &tx, &mut workers, |s| {
        matches!(s.remote_inputs[0].status, "completed" | "failed")
    });
    assert_eq!(
        resumed.remote_inputs[0].status, "completed",
        "{:?}",
        resumed.remote_inputs[0].error
    );
    assert!(
        resumed.agent_chat.sessions[0]
            .transcript
            .messages
            .iter()
            .any(|m| m.role == crate::agent_history::Role::Assistant && m.text.contains("RESUMED"))
    );
    println!("Codex: explicit historical resume and idle follow-up succeeded");
}

#[test]
fn paired_devices_with_same_mutation_id_have_distinct_queue_items() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.agent_chat
        .new_session(Provider::Codex, dir.path().to_string_lossy().into());
    core.agent_chat.sessions[0].busy = true;
    let sid = format!("remote:{}:live-0", core.remote_control_epoch);
    let request: Change = serde_json::from_value(json!({"type":"enqueue","id":"same","epoch":core.remote_control_epoch,"provider":"codex","session_id":sid,"text":"hello"})).unwrap();
    let a = core.phone_change("a", request.clone());
    let b = core.phone_change("b", request);
    assert_ne!(a.queue_id(), b.queue_id());
    phone(
        &mut core,
        json!({"type":"cancel_queued","id":"cancel","provider":"codex","session_id":sid,"queue_id":b.queue_id()}),
    );
    assert_eq!(core.remote_inputs[0].status, "queued");
    assert_eq!(core.remote_inputs[1].status, "cancelled");
}

#[test]
fn escaped_truncated_approval_cannot_be_approved() {
    use crate::adapters::claude::ClaudeEventMapper;
    use claude_code_sdk::{ApprovalToken, Event};
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().into());
    core.agent_chat
        .new_session(Provider::Claude, dir.path().to_string_lossy().into());
    let sid = format!("remote:{}:live-0", core.remote_control_epoch);
    phone(
        &mut core,
        json!({"type":"send","id":"s","provider":"claude","session_id":sid,"text":"hello"}),
    );
    let _jobs = core.take_agent_chat_jobs();
    let mut mapper = ClaudeEventMapper::new(core.agent_chat.sessions[0].context.clone());
    let event = mapper.map(Event::Approval {
        token: ApprovalToken {
            request_id: "req".into(),
            generation: 1,
        },
        request: json!({"tool_name":"Bash","input":{"command":"\\".repeat(300)}}),
    });
    core.input(Input::AgentEvent(event));
    assert!(core.agent_chat.sessions[0].approvals[0].1.len() < 1024);
    let snap = fixtures::conversation(&mut core, "claude", &sid).unwrap();
    assert_eq!(
        snap.pending[0].operations().collect::<Vec<_>>(),
        [pb::Operation::Reject]
    );
    let answer = phone(
        &mut core,
        json!({"type":"respond","id":"answer","provider":"claude","session_id":sid,"pending_id":snap.pending[0].id,"operation":"approve"}),
    );
    assert_eq!(answer.error(), "pending_content_truncated");
    let rejected = phone(
        &mut core,
        json!({"type":"respond","id":"reject-long","provider":"claude","session_id":sid,"pending_id":snap.pending[0].id,"operation":"reject"}),
    );
    assert_eq!(rejected.result(), "accepted");
}

#[test]
fn queued_desktop_message_has_no_previous_phone_delivery_id() {
    use crate::agent_chat::{ChatError, Command, Pause, Update};
    use crate::domain::ProviderEvent;
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().into());
    core.agent_chat
        .new_session(Provider::Codex, dir.path().to_string_lossy().into());
    let sid = format!("remote:{}:live-0", core.remote_control_epoch);
    phone(
        &mut core,
        json!({"type":"send","id":"s","provider":"codex","session_id":sid,"text":"phone"}),
    );
    let mut job = core.take_agent_chat_jobs().remove(0);
    assert!(matches!(
        job.commands.try_recv(),
        Ok(Command::RemoteSend { .. })
    ));
    let desktop = crate::agent_chat::Prompt {
        text: "desktop".into(),
        images: Vec::new(),
    };
    assert_eq!(
        core.agent_chat.sessions[0].enqueue_prompt("desktop:1".into(), desktop),
        Ok(())
    );
    let context = core.agent_chat.sessions[0].context.clone();
    core.input(Input::AgentEvent(ProviderEvent::TurnResult {
        context: context.clone(),
        provider: "codex",
        payload: json!({"params":{"turn":{"status":"completed"}}}),
    }));
    assert_eq!(core.remote_inputs[0].status, "completed");
    // The queued desktop message goes as the queue goes on once no turn runs: the
    // desktop's own, not under the phone's id.
    assert!(matches!(job.commands.try_recv(),Ok(Command::Send(prompt)) if prompt.text=="desktop"));
    assert_eq!(core.agent_chat.sessions[0].remote_input, None);
    core.input(Input::AgentUpdate(Update::Rejected {
        context,
        message: "rejected".into(),
        input: Some(crate::agent_chat::Prompt {
            text: "desktop".into(),
            images: Vec::new(),
        }),
    }));
    // Refused before it reached the Agent, it waits first in the queue, saying why.
    let chat = &core.agent_chat.sessions[0];
    let queued: Vec<_> = chat.queue.iter().map(|q| q.id.as_str()).collect();
    assert_eq!(queued, ["desktop:1"]);
    let refusal = ChatError::Agent("rejected".into());
    assert_eq!(chat.paused, Some(Pause::Failed(refusal)));
    assert_eq!(core.remote_inputs.len(), 1, "no receipt for the desktop's");
}

#[test]
fn cancelling_phone_send_before_history_read_keeps_desktop_queue() {
    use crate::agent_history::{Origin, Session};
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().into());
    fixtures::list(
        &mut core,
        Session {
            provider: Provider::Codex,
            id: "saved".into(),
            title: "saved".into(),
            cwd: dir.path().to_string_lossy().into(),
            source: None,
            source_raw: None,
            origin: Origin::AppServer,
            updated: std::time::SystemTime::now(),
        },
    );
    phone(
        &mut core,
        json!({"type":"resume","id":"r","provider":"codex","session_id":"saved"}),
    );
    phone(
        &mut core,
        json!({"type":"send","id":"s","provider":"codex","session_id":"saved","text":"phone"}),
    );
    let desktop = crate::agent_chat::Prompt {
        text: "desktop".into(),
        images: Vec::new(),
    };
    assert_eq!(
        core.agent_chat.sessions[0].enqueue_prompt("desktop:1".into(), desktop),
        Ok(())
    );
    let desktop = fixtures::connect(&mut core);
    let stop = ClientOperation::Interrupt(fixtures::owned(&core, 0));
    let stopped = fixtures::request(&mut core, desktop, "stop", stop);
    assert!(fixtures::acknowledged(&stopped), "{stopped:?}");
    let chat = &core.agent_chat.sessions[0];
    assert!(!chat.busy);
    let queued: Vec<_> = chat.queue.iter().map(|q| q.prompt.text.as_str()).collect();
    assert_eq!(queued, ["desktop"]);
    assert_eq!(chat.paused, Some(crate::agent_chat::Pause::Stopped));
    assert_eq!(core.remote_inputs[0].status, "cancelled");
}

#[test]
fn a_queued_phone_message_stopped_while_it_waits_for_a_read_waits_first_again() {
    use crate::agent_history::{Origin, Session};
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().into());
    fixtures::list(
        &mut core,
        Session {
            provider: Provider::Codex,
            id: "saved".into(),
            title: "saved".into(),
            cwd: dir.path().to_string_lossy().into(),
            source: None,
            source_raw: None,
            origin: Origin::AppServer,
            updated: std::time::SystemTime::now(),
        },
    );
    phone(
        &mut core,
        json!({"type":"resume","id":"r","provider":"codex","session_id":"saved"}),
    );
    // Queued while nothing runs, it goes at once, after a read of the saved session.
    let queued = phone(
        &mut core,
        json!({"type":"enqueue","id":"q","provider":"codex","session_id":"saved","text":"later"}),
    );
    assert_eq!(queued.result(), "queued", "{queued}");
    core.advance_queues();
    assert!(core.agent_chat.sessions[0].busy);
    assert_eq!(core.remote_inputs[0].status, "accepted");
    let stop = phone(
        &mut core,
        json!({"type":"interrupt","id":"stop","provider":"codex","session_id":"saved"}),
    );
    assert_eq!(stop.result(), "accepted", "{stop}");
    // It never went: first in the queue again, which waits for the user.
    let chat = &core.agent_chat.sessions[0];
    assert!(!chat.busy);
    let queued: Vec<_> = chat.queue.iter().map(|q| q.id.as_str()).collect();
    assert_eq!(queued, ["phone:q"]);
    assert_eq!(chat.paused, Some(crate::agent_chat::Pause::Stopped));
    let receipt = fixtures::receipt(&stop);
    assert_eq!(receipt.queue[0].id, "phone:q", "{stop}");
    assert_eq!(receipt.queue[0].status(), pb::InputStatus::Queued);
    assert!(receipt.queue_paused);
    core.advance_queues();
    assert_eq!(core.remote_inputs[0].status, "queued");
}

#[test]
fn a_phone_stop_the_worker_cannot_take_leaves_the_queue_going() {
    use crate::agent_chat::Command;
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().into());
    core.agent_chat
        .new_session(Provider::Claude, dir.path().to_string_lossy().into());
    let sid = core.control_id(0);
    phone(
        &mut core,
        json!({"type":"send","id":"s","provider":"claude","session_id":sid,"text":"go"}),
    );
    let _jobs = core.take_agent_chat_jobs();
    phone(
        &mut core,
        json!({"type":"enqueue","id":"q","provider":"claude","session_id":sid,"text":"later"}),
    );
    // The worker's commands are full: the stop does not reach it.
    while core.agent_chat.sessions[0].command(Command::Hold(true)) {}
    core.agent_chat.sessions[0].error = None;
    let stop = phone(
        &mut core,
        json!({"type":"interrupt","id":"stop","provider":"claude","session_id":sid}),
    );
    assert_eq!(stop.error(), "control_unavailable", "{stop}");
    let snapshot = core.control_snapshot(0);
    assert!(!snapshot.queue_paused, "{snapshot:?}");
    assert!(snapshot.running);
}

#[test]
fn desktop_and_phone_share_one_queue() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().into());
    core.agent_chat
        .new_session(Provider::Codex, dir.path().to_string_lossy().into());
    let sid = core.control_id(0);
    phone(
        &mut core,
        json!({"type":"send","id":"s","provider":"codex","session_id":sid,"text":"go"}),
    );
    let _jobs = core.take_agent_chat_jobs();
    let desktop = fixtures::connect(&mut core);
    let session = fixtures::owned(&core, 0);
    let queued =
        fixtures::submit_input(&mut core, desktop, "a", &session, "a", SubmitMode::Enqueue);
    assert!(fixtures::acknowledged(&queued), "{queued:?}");
    let queued = phone(
        &mut core,
        json!({"type":"enqueue","id":"b","provider":"codex","session_id":sid,"text":"b"}),
    );
    assert_eq!(queued.result(), "queued", "{queued}");
    let ids: Vec<_> = core.agent_chat.sessions[0]
        .queue
        .iter()
        .map(|q| q.id.as_str())
        .collect();
    assert_eq!(ids, ["local:a", "phone:b"]);
    let snapshot = core.control_snapshot(0);
    let listed: Vec<_> = snapshot
        .queue
        .iter()
        .map(|q| (q.id.as_str(), q.status()))
        .collect();
    assert_eq!(
        listed,
        [
            ("local:a", pb::InputStatus::Queued),
            ("phone:b", pb::InputStatus::Queued),
            ("phone:s", pb::InputStatus::Accepted)
        ]
    );
    assert!(snapshot.states.unwrap().queued);
    // The phone deletes what the desktop queued; the desktop what the phone did.
    let cancelled = phone(
        &mut core,
        json!({"type":"cancel_queued","id":"c","provider":"codex","session_id":sid,"queue_id":"local:a"}),
    );
    assert!(cancelled.error().is_empty(), "{cancelled}");
    let cancelled = fixtures::cancel_queued(&mut core, desktop, "c", &session, "phone:b");
    assert!(fixtures::acknowledged(&cancelled), "{cancelled:?}");
    assert!(core.agent_chat.sessions[0].queue.is_empty());
    let status = |id: &str| {
        let input = core.remote_inputs.iter().find(|q| q.id == id).unwrap();
        input.status
    };
    assert_eq!([status("local:a"), status("phone:b")], ["cancelled"; 2]);
    assert!(!core.control_snapshot(0).states.unwrap().queued);
}

#[test]
fn phone_steer_marks_its_receipt_sent() {
    use crate::agent_chat::{Command, Update};
    use crate::domain::ProviderEvent;
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().into());
    core.agent_chat
        .new_session(Provider::Claude, dir.path().to_string_lossy().into());
    let sid = core.control_id(0);
    phone(
        &mut core,
        json!({"type":"send","id":"s","provider":"claude","session_id":sid,"text":"go"}),
    );
    let mut job = core.take_agent_chat_jobs().remove(0);
    assert!(matches!(
        job.commands.try_recv(),
        Ok(Command::RemoteSend { .. })
    ));
    for id in ["q", "r"] {
        phone(
            &mut core,
            json!({"type":"enqueue","id":id,"provider":"claude","session_id":sid,"text":id}),
        );
    }
    let context = core.agent_chat.sessions[0].context.clone();
    // Steered from the desktop, the phone's message goes into the turn.
    let desktop = fixtures::connect(&mut core);
    let session = fixtures::owned(&core, 0);
    for id in ["phone:q", "phone:r"] {
        let request = format!("steer-{id}");
        let steer = fixtures::steer_queued(&mut core, desktop, &request, &session, id);
        assert!(fixtures::acknowledged(&steer), "{steer:?}");
        assert!(
            matches!(job.commands.try_recv(), Ok(Command::Steer { id: steered, .. }) if steered == id)
        );
        assert_eq!(receipt(&mut core, 0, id), (pb::InputStatus::Accepted, None));
    }
    core.input(Input::AgentUpdate(Update::Steered {
        context: context.clone(),
        id: "phone:q".into(),
    }));
    assert_eq!(
        receipt(&mut core, 0, "phone:q"),
        (pb::InputStatus::Sent, None)
    );
    // Refused, the other is queued again, saying why.
    core.input(Input::AgentUpdate(Update::SteerRefused {
        context: context.clone(),
        id: "phone:r".into(),
        message: "reviewing".into(),
        ended: false,
    }));
    let why = failure("agent_error", "reviewing");
    assert_eq!(
        receipt(&mut core, 0, "phone:r"),
        (pb::InputStatus::Queued, Some(why.clone()))
    );
    let snapshot = core.control_snapshot(0);
    assert_eq!(snapshot.queue[0].id, "phone:r", "{snapshot:?}");
    assert_eq!(snapshot.queue[0].error, Some(why));
    // The turn ends: the steered message with it; the other goes next.
    core.input(Input::AgentEvent(ProviderEvent::TurnResult {
        context,
        provider: "claude",
        payload: json!({"type":"result","is_error":false,"result":"done"}),
    }));
    assert_eq!(
        receipt(&mut core, 0, "phone:q").0,
        pb::InputStatus::Completed
    );
    assert_eq!(
        receipt(&mut core, 0, "phone:r"),
        (pb::InputStatus::Accepted, None)
    );
    assert!(matches!(
        job.commands.try_recv(),
        Ok(Command::RemoteSend { id, .. }) if id == "phone:r"
    ));
}

#[test]
fn a_phone_message_steered_as_the_turn_ends_is_not_done_before_it_goes() {
    use crate::agent_chat::{Command, Update};
    use crate::domain::ProviderEvent;
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().into());
    core.agent_chat
        .new_session(Provider::Codex, dir.path().to_string_lossy().into());
    let sid = core.control_id(0);
    phone(
        &mut core,
        json!({"type":"send","id":"s","provider":"codex","session_id":sid,"text":"go"}),
    );
    let mut job = core.take_agent_chat_jobs().remove(0);
    let _sent = job.commands.try_recv();
    phone(
        &mut core,
        json!({"type":"enqueue","id":"q","provider":"codex","session_id":sid,"text":"q"}),
    );
    let desktop = fixtures::connect(&mut core);
    let session = fixtures::owned(&core, 0);
    let steer = fixtures::steer_queued(&mut core, desktop, "steer", &session, "phone:q");
    assert!(fixtures::acknowledged(&steer), "{steer:?}");
    assert!(matches!(job.commands.try_recv(), Ok(Command::Steer { .. })));
    // The turn ends before Codex answers the steer: the turn's own message is done, the
    // steered one not yet.
    let context = core.agent_chat.sessions[0].context.clone();
    core.input(Input::AgentEvent(ProviderEvent::TurnResult {
        context: context.clone(),
        provider: "codex",
        payload: json!({"params":{"turn":{"status":"completed"}}}),
    }));
    assert_eq!(
        receipt(&mut core, 0, "phone:s").0,
        pb::InputStatus::Completed
    );
    assert_eq!(
        receipt(&mut core, 0, "phone:q").0,
        pb::InputStatus::Accepted
    );
    // Refused as the turn ended, it goes as the next turn.
    core.input(Input::AgentUpdate(Update::SteerRefused {
        context,
        id: "phone:q".into(),
        message: "no active turn".into(),
        ended: true,
    }));
    assert!(matches!(
        job.commands.try_recv(),
        Ok(Command::RemoteSend { id, .. }) if id == "phone:q"
    ));
    assert_eq!(
        receipt(&mut core, 0, "phone:q").0,
        pb::InputStatus::Accepted
    );
}

#[test]
fn a_phone_message_refused_after_it_went_returns_to_the_queue() {
    use crate::agent_chat::{ChatError, Command, Pause, Prompt, Update};
    use crate::domain::ProviderEvent;
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().into());
    core.agent_chat
        .new_session(Provider::Codex, dir.path().to_string_lossy().into());
    let sid = core.control_id(0);
    phone(
        &mut core,
        json!({"type":"send","id":"s","provider":"codex","session_id":sid,"text":"go"}),
    );
    let mut job = core.take_agent_chat_jobs().remove(0);
    let _sent = job.commands.try_recv();
    phone(
        &mut core,
        json!({"type":"enqueue","id":"q","provider":"codex","session_id":sid,"text":"later"}),
    );
    let context = core.agent_chat.sessions[0].context.clone();
    core.input(Input::AgentEvent(ProviderEvent::TurnResult {
        context: context.clone(),
        provider: "codex",
        payload: json!({"params":{"turn":{"status":"completed"}}}),
    }));
    assert!(matches!(
        job.commands.try_recv(),
        Ok(Command::RemoteSend { id, .. }) if id == "phone:q"
    ));
    // On the shared daemon another client's turn runs: the worker turns the phone's
    // message back.
    let busy = "a turn is already active";
    core.input(Input::AgentUpdate(Update::RemoteDelivery {
        context: context.clone(),
        id: "phone:q".into(),
        error: Some(busy.into()),
    }));
    core.input(Input::AgentUpdate(Update::Rejected {
        context,
        message: busy.into(),
        input: Some(Prompt {
            text: "later".into(),
            images: Vec::new(),
        }),
    }));
    let chat = &core.agent_chat.sessions[0];
    let queued: Vec<_> = chat.queue.iter().map(|q| q.id.as_str()).collect();
    assert_eq!(queued, ["phone:q"]);
    assert_eq!(
        chat.paused,
        Some(Pause::Failed(ChatError::Agent(busy.into())))
    );
    let why = failure("agent_error", busy);
    assert_eq!(
        receipt(&mut core, 0, "phone:q"),
        (pb::InputStatus::Queued, Some(why))
    );
    assert!(job.commands.try_recv().is_err(), "it waits for the user");
}

#[test]
fn a_phone_message_that_cannot_go_waits_first_with_the_reason() {
    use crate::agent_chat::Command;
    use crate::domain::ProviderEvent;
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().into());
    core.agent_chat
        .new_session(Provider::Claude, project.to_string_lossy().into());
    let sid = core.control_id(0);
    phone(
        &mut core,
        json!({"type":"send","id":"s","provider":"claude","session_id":sid,"text":"go"}),
    );
    let mut job = core.take_agent_chat_jobs().remove(0);
    let _sent = job.commands.try_recv();
    phone(
        &mut core,
        json!({"type":"enqueue","id":"q","provider":"claude","session_id":sid,"text":"later"}),
    );
    std::fs::remove_dir_all(&project).unwrap();
    core.input(Input::AgentEvent(ProviderEvent::TurnResult {
        context: core.agent_chat.sessions[0].context.clone(),
        provider: "claude",
        payload: json!({"type":"result","is_error":false,"result":"done"}),
    }));
    assert!(!matches!(
        job.commands.try_recv(),
        Ok(Command::RemoteSend { .. })
    ));
    let why = failure("project_unavailable", "");
    assert_eq!(
        receipt(&mut core, 0, "phone:q"),
        (pb::InputStatus::Queued, Some(why))
    );
    let snapshot = core.control_snapshot(0);
    assert_eq!(snapshot.queue[0].id, "phone:q", "{snapshot:?}");
    assert_eq!(snapshot.queue[0].status(), pb::InputStatus::Queued);
    assert!(snapshot.queue_paused);
}

#[test]
fn phone_can_attach_daemon_thread_missing_from_history_without_selecting_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rollout.jsonl");
    std::fs::write(&path, "").unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().into());
    let daemon = std::sync::Arc::make_mut(&mut core.daemon);
    daemon.connected = true;
    daemon.threads.push(codex_app_server::DaemonThread {
        originator: None,
        id: "native".into(),
        cwd: dir.path().to_string_lossy().into(),
        path: Some(path),
        preview: "shared".into(),
        status: codex_app_server::ThreadStatus::Active {
            approval: false,
            input: false,
        },
    });
    let snapshot = fixtures::conversation(&mut core, "codex", "native").unwrap();
    assert!(snapshot.capabilities.unwrap().resume);
    assert!(core.agent_chat.sessions.is_empty());
    let resumed = phone(
        &mut core,
        json!({"type":"resume","id":"r","provider":"codex","session_id":"native"}),
    );
    assert_eq!(resumed.result(), "accepted", "{resumed}");
    let jobs = core.take_agent_history_jobs();
    let read = jobs
        .into_iter()
        .find(|j| matches!(j, crate::agent_history::Job::Conversation(..)))
        .unwrap();
    if let crate::agent_history::Job::Conversation(_, ticket, _) = read {
        core.input(Input::AgentHistoryLoaded(
            crate::agent_history::Loaded::Conversation(ticket, Ok(Default::default())),
        ));
    }
    let jobs = core.take_agent_chat_jobs();
    assert_eq!(jobs.len(), 1);
    assert!(jobs[0].attach);
    assert_eq!(
        jobs[0].start,
        crate::agent_chat::Start::Resume("native".into())
    );
}

#[test]
#[ignore = "real Codex daemon, login and network; dedicated temporary session"]
fn live_remote_codex_attaches_and_stops_external_daemon_turn() {
    use crate::{daemon, runtime::login_env};
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    login_env::install(
        login_env::capture(
            std::path::Path::new(&shell),
            std::time::Duration::from_secs(10),
        )
        .unwrap(),
    );
    let project = crate::live_test::Project::new();
    let dir = tempfile::tempdir().unwrap();
    let mut origin = fixtures::core(dir.path());
    origin.login_env = LoginEnvStatus::Ready;
    let (snap_tx, snap_rx) = std::sync::mpsc::channel();
    let _watcher = daemon::watch_daemon(origin.provider_root(Provider::Codex).unwrap(), move |s| {
        let _ = snap_tx.send(s);
    })
    .unwrap();
    let initial = snap_rx
        .recv_timeout(std::time::Duration::from_secs(15))
        .expect("daemon monitor initial snapshot");
    assert!(initial.connected, "existing shared daemon required");
    origin.input(Input::DaemonChanged(initial));
    origin
        .agent_chat
        .new_session(Provider::Claude, project.cwd.to_string_lossy().into());
    let created = phone(
        &mut origin,
        json!({"type":"create","id":"start","provider":"codex","project":project.cwd,"text":"Print numbers 1 through 5000 one per line. Do not use tools."}),
    );
    assert_eq!(created.result(), "accepted", "{created}");
    let (tx, rx) = std::sync::mpsc::channel();
    let mut origin_workers = Vec::new();
    pump_remote(&mut origin, &rx, &tx, &mut origin_workers, |s| {
        matches!(s.remote_inputs[0].status, "sent" | "failed")
    });
    assert_eq!(origin.remote_inputs[0].status, "sent");
    let native = origin.agent_chat.sessions[1].native_id.clone().unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    let snapshot = loop {
        assert!(
            std::time::Instant::now() < deadline,
            "thread not loaded on shared daemon"
        );
        if let Ok(s) = snap_rx.recv_timeout(std::time::Duration::from_millis(100))
            && s.threads.iter().any(|t| t.id == native)
        {
            break s;
        }
    };
    let mut attached = fixtures::core(dir.path());
    attached.login_env = LoginEnvStatus::Ready;
    attached.input(Input::DaemonChanged(snapshot));
    let resumed = phone(
        &mut attached,
        json!({"type":"resume","id":"attach","provider":"codex","session_id":native}),
    );
    assert_eq!(resumed.result(), "accepted", "{resumed}");
    let (tx2, rx2) = std::sync::mpsc::channel();
    let mut attached_workers = Vec::new();
    pump_remote(&mut attached, &rx2, &tx2, &mut attached_workers, |s| {
        s.agent_chat.sessions[0].busy
    });
    let stop = phone(
        &mut attached,
        json!({"type":"interrupt","id":"stop","provider":"codex","session_id":native}),
    );
    assert_eq!(stop.result(), "accepted", "{stop}");
    pump_remote(&mut attached, &rx2, &tx2, &mut attached_workers, |s| {
        !s.agent_chat.sessions[0].busy
    });
    pump_remote(&mut origin, &rx, &tx, &mut origin_workers, |s| {
        !s.agent_chat.sessions[1].busy
    });
    println!(
        "Codex: attached external daemon turn by native ID, followed it and interrupted it without desktop selection"
    );
}

#[test]
fn pending_detail_pages_bind_full_review_to_device_and_current_content() {
    use crate::adapters::claude::ClaudeEventMapper;
    use claude_code_sdk::{ApprovalToken, Event};
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().into());
    core.agent_chat
        .new_session(Provider::Claude, dir.path().to_string_lossy().into());
    let sid = format!("remote:{}:live-0", core.remote_control_epoch);
    phone(
        &mut core,
        json!({"type":"send","id":"s","provider":"claude","session_id":sid,"text":"hello"}),
    );
    let _jobs = core.take_agent_chat_jobs();
    let mut mapper = ClaudeEventMapper::new(core.agent_chat.sessions[0].context.clone());
    core.input(Input::AgentEvent(mapper.map(Event::Approval {
        token: ApprovalToken {
            request_id: "review".into(),
            generation: 1,
        },
        request: json!({"tool_name":"Bash","input":{"command":"你好\n\\\"".repeat(3000)}}),
    })));
    let snap = fixtures::conversation(&mut core, "claude", &sid).unwrap();
    let pending = snap.pending[0].id.clone();
    let original_content = core.agent_chat.sessions[0].approvals[0].1.clone();
    core.agent_chat.sessions[0].approvals[0].1 = "x".repeat(262145);
    let too_large = fixtures::pending_detail(&mut core, "phone", "claude", &sid, &pending, 0, None);
    assert_eq!(too_large, Err("pending_detail_too_large".into()));
    core.agent_chat.sessions[0].approvals[0].1 = original_content;
    let mut offset = 0;
    let mut token: Option<String> = None;
    let mut full = String::new();
    loop {
        let page = fixtures::pending_detail(
            &mut core,
            "phone",
            "claude",
            &sid,
            &pending,
            offset,
            token.as_deref(),
        )
        .unwrap();
        assert!(prost::Message::encoded_len(&page) < 12000);
        full.push_str(&page.chunk);
        token = Some(page.review_token.clone());
        if offset == 0 {
            assert!(page.operations.is_empty());
            let unicode_offset = page.chunk.find('你').unwrap() + 1;
            let invalid_utf8 = fixtures::pending_detail(
                &mut core,
                "phone",
                "claude",
                &sid,
                &pending,
                unicode_offset,
                token.as_deref(),
            );
            assert_eq!(invalid_utf8, Err("invalid_offset".into()));
            let skipped = fixtures::pending_detail(
                &mut core,
                "phone",
                "claude",
                &sid,
                &pending,
                page.total_bytes as usize,
                token.as_deref(),
            );
            assert_eq!(skipped, Err("invalid_offset".into()));
        }
        offset = page.next_offset as usize;
        if page.complete {
            assert_eq!(
                page.operations().collect::<Vec<_>>(),
                [pb::Operation::Approve, pb::Operation::Reject]
            );
            assert_eq!(page.total_bytes, full.len() as u64);
            break;
        }
        let answer = phone(
            &mut core,
            json!({"type":"respond","id":"early","provider":"claude","session_id":sid,"pending_id":pending,"operation":"approve","review_token":token}),
        );
        assert_eq!(answer.error(), "pending_content_truncated");
    }
    let full: serde_json::Value = serde_json::from_str(&full).unwrap();
    assert_eq!(full["content"], core.agent_chat.sessions[0].approvals[0].1);
    assert_eq!(
        full["detail"],
        core.agent_chat.sessions[0]
            .pending_details
            .values()
            .next()
            .unwrap()
            .clone()
    );
    let request = json!({"type":"respond","id":"approve","epoch":core.remote_control_epoch,"provider":"claude","session_id":sid,"pending_id":pending,"operation":"approve","review_token":token});
    let other = core.phone_change("other", serde_json::from_value(request.clone()).unwrap());
    assert_eq!(other.error(), "pending_content_truncated");
    core.agent_chat.sessions[0].approvals[0]
        .1
        .push_str(" changed");
    let changed = phone(&mut core, request.clone());
    assert_eq!(changed.error(), "pending_content_truncated");
    core.agent_chat.sessions[0].approvals[0]
        .1
        .truncate(full["content"].as_str().unwrap().len());
    let original_detail = core.agent_chat.sessions[0].pending_details.clone();
    core.agent_chat.sessions[0]
        .pending_details
        .values_mut()
        .next()
        .unwrap()["input"]["command"] = json!("changed detail");
    let changed_detail = phone(&mut core, request.clone());
    assert_eq!(changed_detail.error(), "pending_content_truncated");
    core.agent_chat.sessions[0].pending_details = original_detail;
    let accepted = phone(&mut core, request.clone());
    assert_eq!(accepted.result(), "accepted");
    let mut stale = request;
    stale["id"] = json!("stale-approve");
    assert_eq!(phone(&mut core, stale).error(), "stale_pending");
}

#[test]
fn updates_cover_owned_text_queue_receipts_and_unabridged_approvals_but_not_reads() {
    use crate::adapters::claude::ClaudeEventMapper;
    use crate::remote::{
        catalog::Catalog,
        updates::{Change, Scope},
    };
    use claude_code_sdk::{ApprovalToken, Event};
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().into());
    core.agent_chat
        .new_session(Provider::Claude, dir.path().to_string_lossy().into());
    let sid = core.control_id(0);
    phone(
        &mut core,
        json!({"type":"send","id":"s","provider":"claude","session_id":sid,"text":"hello"}),
    );
    let _jobs = core.take_agent_chat_jobs();
    let catalog = Catalog::default();
    core.publish_remote_catalog(&catalog);
    let mut events = catalog.subscribe_updates();
    fixtures::conversation(&mut core, "claude", &sid).unwrap();
    fixtures::phone_options(&mut core);
    core.publish_remote_catalog(&catalog);
    assert!(events.try_recv().is_err(), "snapshots must remain silent");
    let scope = Scope::Conversation {
        provider: "claude".into(),
        session_id: sid.clone(),
    };
    let dirty = |events: &mut tokio::sync::broadcast::Receiver<Change>| {
        let mut found = false;
        while let Ok(event) = events.try_recv() {
            if matches!(event, Change::Scope(s) | Change::ConversationSource { scope: s, .. } if s == scope)
            {
                found = true;
            }
        }
        assert!(found, "missing conversation invalidation");
    };
    phone(
        &mut core,
        json!({"type":"enqueue","id":"q","provider":"claude","session_id":sid,"text":"queued"}),
    );
    core.publish_remote_catalog(&catalog);
    dirty(&mut events);
    std::sync::Arc::make_mut(&mut core.agent_chat.sessions[0].transcript.messages[0])
        .text
        .push_str(" changed");
    core.publish_remote_catalog(&catalog);
    dirty(&mut events);
    let mut mapper = ClaudeEventMapper::new(core.agent_chat.sessions[0].context.clone());
    core.input(Input::AgentEvent(mapper.map(Event::Approval {
        token: ApprovalToken {
            request_id: "req".into(),
            generation: 1,
        },
        request: json!({"tool_name":"Bash","input":{"command":"x".repeat(4000)}}),
    })));
    core.publish_remote_catalog(&catalog);
    dirty(&mut events);
    let approval = core.agent_chat.sessions[0].approvals[0].0.clone();
    core.agent_chat.sessions[0]
        .pending_details
        .get_mut(&approval)
        .unwrap()["extra"] = json!("content beyond the clipped snapshot");
    core.publish_remote_catalog(&catalog);
    dirty(&mut events);
    core.agent_chat.sessions[0].busy = false;
    core.advance_queues();
    core.publish_remote_catalog(&catalog);
    dirty(&mut events);
    assert_eq!(core.remote_inputs[0].status, "completed");
    // Queued behind a request still unanswered, the message waits for it, not paused.
    let chat = &core.agent_chat.sessions[0];
    assert_eq!((chat.queue.len(), &chat.paused), (1, &None));
    assert_eq!(core.remote_inputs[1].status, "queued");
}

#[test]
fn history_updates_wait_for_the_listing_out() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.agent_history.refresh();
    let out = core.agent_history.take_jobs();
    assert_eq!(out.len(), 2, "{out:?}");
    core.input(Input::HistoryChanged(
        crate::remote::updates::history::HistoryChange {
            agy: false,
            claude: true,
            codex: true,
            republish: false,
        },
        std::time::Instant::now(),
    ));
    assert!(
        core.agent_history.take_jobs().is_empty(),
        "one listing per Agent at a time"
    );
}

#[test]
fn history_changes_relist_only_the_agent_that_changed() {
    use crate::agent_history::{Job, Listing, Loaded, RELIST_INTERVAL};
    use crate::remote::updates::history::HistoryChange;
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    fixtures::desktop(&mut core);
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
    core.input(Input::HistoryChanged(
        HistoryChange {
            codex: true,
            ..Default::default()
        },
        std::time::Instant::now(),
    ));
    let later = std::time::Instant::now() + RELIST_INTERVAL;
    core.agent_history.schedule(true, later);
    let jobs = core.agent_history.take_jobs();
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    assert!(matches!(jobs[0], Job::List(Provider::Codex, _)));
    let revision = core.remote_catalog_revision;
    core.input(Input::HistoryChanged(
        HistoryChange {
            republish: true,
            ..Default::default()
        },
        std::time::Instant::now(),
    ));
    assert_ne!(core.remote_catalog_revision, revision);
    core.agent_history
        .schedule(true, later + RELIST_INTERVAL * 3);
    assert!(
        !core
            .agent_history
            .take_jobs()
            .iter()
            .any(|job| matches!(job, Job::List(..))),
        "republishing lists nothing"
    );
}

#[test]
fn remote_photos_image_only_queue_retry_and_text_compatibility() {
    use crate::agent_chat::Command;
    for (provider, p) in [
        (Provider::Claude, "claude"),
        (Provider::Codex, "codex"),
        (Provider::Antigravity, "antigravity"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut core = fixtures::core(dir.path());
        core.login_env = LoginEnvStatus::Ready;
        core.provider_root_override = Some(dir.path().into());
        core.agent_chat
            .new_session(provider, dir.path().to_string_lossy().into());
        let session = core.control_id(0);
        let epoch = core.remote_control_epoch.clone();
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(2, 2)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let bytes = bytes.into_inner();
        let photo = fixtures::phone_put(&mut core, "phone", "one", &bytes)
            .unwrap()
            .attachment_id;
        let caption = if provider == Provider::Antigravity {
            "这是应用真实样式"
        } else {
            ""
        };
        let send: Change = serde_json::from_value(json!({"type":"send","id":"image","epoch":epoch,"provider":p,"session_id":session,"text":caption,"attachments":[photo]})).unwrap();
        let response = core.phone_change("phone", send.clone());
        assert!(response.error().is_empty(), "{response}");
        assert_eq!(core.phone_change("phone", send), response);
        let rejected: Change = serde_json::from_value(json!({"type":"send","id":"busy-text","epoch":epoch,"provider":p,"session_id":session,"text":"should reject"})).unwrap();
        assert_eq!(core.phone_change("phone", rejected).error(), "session_busy");
        let shown = core.agent_chat.sessions[0]
            .transcript
            .messages
            .last()
            .unwrap();
        assert_eq!((shown.text.as_str(), shown.images.len()), (caption, 1));
        let mut jobs = core.take_agent_chat_jobs();
        assert_eq!(jobs.len(), 1);
        assert!(
            matches!(jobs[0].commands.try_recv().unwrap(),Command::RemoteSend{prompt,..} if prompt.text == caption && prompt.images.len()==1)
        );
        let snapshot = core.control_snapshot(0);
        let shown_id = core.agent_chat.sessions[0]
            .transcript
            .messages
            .last()
            .unwrap()
            .images[0]
            .id
            .clone();
        let last = fixtures::message_of(snapshot.messages.last().unwrap());
        assert_eq!(last.images[0].id, shown_id);
        let queued: Change = serde_json::from_value(json!({"type":"enqueue","id":"queued","epoch":epoch,"provider":p,"session_id":session,"text":"Describe","attachments":[photo]})).unwrap();
        let reply = core.phone_change("phone", queued.clone());
        assert_eq!(reply.result(), "queued");
        assert_eq!(core.phone_change("phone", queued), reply);
        core.remote_attachments
            .request(
                "phone",
                &crate::remote::attachments::Request::Delete {
                    attachment_id: photo,
                },
            )
            .unwrap();
        core.agent_chat.sessions[0].busy = false;
        core.advance_queues();
        assert!(
            matches!(jobs[0].commands.try_recv().unwrap(),Command::RemoteSend{prompt,..} if prompt.text=="Describe" && prompt.images.len()==1 && prompt.images[0].data.is_some())
        );
        let old: Change = serde_json::from_value(json!({"type":"send","id":"old","epoch":epoch,"provider":p,"session_id":session,"text":"text only"})).unwrap();
        assert!(matches!(old,Change::Send{attachments,..} if attachments.is_empty()));
    }
}

#[test]
fn phone_send_leaves_desktop_draft_images_alone() {
    use crate::agent_chat::Command;
    use meerkat_presentation::images::Image;
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().into());
    core.agent_chat
        .new_session(Provider::Claude, dir.path().to_string_lossy().into());
    let png = |shade| {
        let pixels = image::RgbaImage::from_pixel(2, 2, image::Rgba([shade, 0, 0, 255]));
        meerkat_presentation::images::encode_png(&pixels)
    };
    let bytes = png(2);
    let photo = fixtures::phone_put(&mut core, "phone", "one", &bytes)
        .unwrap()
        .attachment_id;
    let sid = core.control_id(0);
    let response = phone(
        &mut core,
        json!({"type":"send","id":"s","provider":"claude","session_id":sid,"text":"phone","attachments":[photo]}),
    );
    assert_eq!(response.result(), "accepted", "{response}");
    // The phone's photo, under the id its bytes give, as the saved session will.
    let sent = Image::from_bytes(bytes.into());
    let mut job = core.take_agent_chat_jobs().remove(0);
    let command = job.commands.try_recv();
    assert!(
        matches!(&command, Ok(Command::RemoteSend { prompt, .. })
            if prompt.text == "phone" && prompt.images == [sent.clone()]),
        "{command:?}"
    );
    let chat = &core.agent_chat.sessions[0];
    assert_eq!(chat.transcript.messages.last().unwrap().images, [sent]);
}

#[test]
fn phone_sees_a_terminal_claude_session_as_external() {
    use crate::live::{ClaudeLive, LiveSnapshot, Place};
    let dir = tempfile::tempdir().unwrap();
    let mut core = saved_session_state(dir.path());
    let cwd = dir.path().join("project").to_string_lossy().into_owned();
    core.input(Input::LiveChanged(LiveSnapshot {
        agy_present: Default::default(),
        agy_running: Default::default(),
        claude: vec![ClaudeLive {
            pid: 1,
            session_id: "s".into(),
            cwd,
            busy: false,
            place: Place::Terminal,
            ..Default::default()
        }],
        codex: Vec::new(),
    }));
    let resumed = phone(
        &mut core,
        json!({"type":"resume","id":"r","provider":"claude","session_id":"s"}),
    );
    assert_eq!(resumed.error(), "external_control_unsupported", "{resumed}");
    let sent = phone(
        &mut core,
        json!({"type":"send","id":"m","provider":"claude","session_id":"s","text":"hi"}),
    );
    assert_eq!(sent.error(), "external_control_unsupported", "{sent}");
    let snap = conversation(&mut core, "s");
    let states = snap.states.unwrap();
    assert!(states.read_only, "{snap:?}");
    assert_eq!(states.held_in(), pb::Place::Terminal, "it says where");
    let capabilities = snap.capabilities.as_ref().unwrap();
    for operation in ["send", "enqueue", "resume", "answer", "images"] {
        assert!(
            !fixtures::allows(capabilities, operation),
            "{capabilities:?}"
        );
    }
    for operation in ["send", "resume"] {
        assert_eq!(
            fixtures::reason(capabilities, operation),
            Some("external_control_unsupported"),
            "{capabilities:?}"
        );
    }
    assert!(
        core.take_agent_chat_jobs().is_empty(),
        "nothing resumed or joined"
    );
    assert!(core.agent_chat.sessions.is_empty(), "nothing opened");
}

/// A history session nothing holds takes a message as it is: sending it joins it, as
/// `resume` does, and the message goes.
#[test]
fn phone_send_joins_a_history_session() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = saved_session_state(dir.path());
    fixtures::list(
        &mut core,
        crate::agent_history::Session {
            provider: Provider::Claude,
            id: "s".into(),
            title: "saved".into(),
            cwd: dir.path().join("project").to_string_lossy().into(),
            source: None,
            source_raw: None,
            origin: crate::agent_history::Origin::File(
                dir.path().join("agent-home/projects/project/s.jsonl"),
            ),
            updated: std::time::SystemTime::now(),
        },
    );
    let snap = conversation(&mut core, "s");
    let capabilities = snap.capabilities.as_ref().unwrap();
    for operation in ["send", "resume", "images"] {
        assert!(
            fixtures::allows(capabilities, operation),
            "{capabilities:?}"
        );
    }
    assert!(
        fixtures::reason(capabilities, "send").is_none(),
        "{capabilities:?}"
    );
    assert!(capabilities.image_reason.is_none(), "{capabilities:?}");
    // Its mode and model are taken once it is joined.
    assert!(!capabilities.set_permission, "{capabilities:?}");
    assert!(core.agent_chat.sessions.is_empty(), "reading joins nothing");

    let sent = phone(
        &mut core,
        json!({"type":"send","id":"m","provider":"claude","session_id":"s","text":"go on"}),
    );
    assert_eq!(sent.result(), "accepted", "{sent}");
    let [chat] = core.agent_chat.sessions.as_slice() else {
        panic!("one conversation: {:?}", core.agent_chat.sessions.len())
    };
    assert_eq!(chat.native_id.as_deref(), Some("s"));
    assert!(chat.busy, "the message goes");
    let snap = conversation(&mut core, "s");
    assert!(!snap.capabilities.unwrap().resume, "joined");
}

/// A thread on the shared daemon is joined where it runs, which takes a moment: a message
/// sent to it meanwhile waits in its queue, and goes once it is joined.
#[test]
fn phone_send_to_a_daemon_thread_waits_for_the_join() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rollout.jsonl");
    std::fs::write(&path, "").unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().into());
    let daemon = std::sync::Arc::make_mut(&mut core.daemon);
    daemon.connected = true;
    daemon.threads.push(codex_app_server::DaemonThread {
        originator: None,
        id: "native".into(),
        cwd: dir.path().to_string_lossy().into(),
        path: Some(path),
        preview: "shared".into(),
        status: codex_app_server::ThreadStatus::Idle,
    });
    let sent = phone(
        &mut core,
        json!({"type":"send","id":"m","provider":"codex","session_id":"native","text":"later"}),
    );
    assert_eq!(sent.result(), "queued", "{sent}");
    let chat = &core.agent_chat.sessions[0];
    assert!(chat.remote_connecting(), "joining");
    assert!(!chat.busy);
    assert_eq!(chat.queue.len(), 1, "it waits in the queue");
    assert_eq!(chat.queue[0].id, "phone:m");
}

#[test]
fn phone_times_a_terminal_claude_turn_and_its_wait() {
    use crate::live::{ClaudeLive, LiveSnapshot};
    let dir = tempfile::tempdir().unwrap();
    let mut core = saved_session_state(dir.path());
    let at = |ms: u64| std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms);
    let working = ClaudeLive {
        pid: 1,
        session_id: "s".into(),
        cwd: dir.path().join("project").to_string_lossy().into_owned(),
        busy: true,
        turn_since: Some(at(1_792_946_760_694)),
        ..Default::default()
    };
    let mut states = |terminal: ClaudeLive| {
        core.input(Input::LiveChanged(LiveSnapshot {
            agy_present: Default::default(),
            agy_running: Default::default(),
            claude: vec![terminal],
            codex: Vec::new(),
        }));
        conversation(&mut core, "s").states.unwrap()
    };
    let running = states(working.clone());
    assert!(running.running, "{running:?}");
    assert_eq!(running.running_since_ms, Some(1_792_946_760_694));
    assert!(running.waiting_since_ms.is_none(), "{running:?}");
    // A permission prompt is open in the terminal: the turn waits on the user.
    let waiting = states(ClaudeLive {
        busy: false,
        waiting: true,
        waiting_since: Some(at(1_792_946_800_000)),
        ..working.clone()
    });
    assert!(waiting.needs_input, "{waiting:?}");
    assert_eq!(waiting.running_since_ms, Some(1_792_946_760_694));
    assert_eq!(waiting.waiting_since_ms, Some(1_792_946_800_000));
    let idle = states(ClaudeLive {
        busy: false,
        turn_since: None,
        ..working
    });
    assert!(!idle.running, "{idle:?}");
    assert!(idle.running_since_ms.is_none() && idle.waiting_since_ms.is_none());
}

#[test]
fn phone_times_a_turn_of_a_codex_thread_held_elsewhere() {
    use crate::live::{CodexLive, LiveSnapshot};
    let dir = tempfile::tempdir().unwrap();
    let mut core = saved_session_state(dir.path());
    core.input(Input::LiveChanged(LiveSnapshot {
        agy_present: Default::default(),
        agy_running: Default::default(),
        claude: Vec::new(),
        codex: vec![CodexLive {
            thread_id: "t".into(),
            running: true,
            turn_since: Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_792_773_011)),
            ..Default::default()
        }],
    }));
    let snap = fixtures::conversation(&mut core, "codex", "t").unwrap();
    let states = snap.states.unwrap();
    assert!(states.running, "{states:?}");
    assert_eq!(states.running_since_ms, Some(1_792_773_011_000));
    assert!(states.waiting_since_ms.is_none(), "{states:?}");
}

/// A core whose Agents' config directory is `<dir>/agent-home`, where Claude session "s"
/// of project `<dir>/project` is saved as "first", "reply"; the login environment is known.
fn saved_session_state(dir: &std::path::Path) -> HostCore {
    let mut core = fixtures::core(dir);
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.join("agent-home"));
    let (project, saved) = (dir.join("project"), dir.join("agent-home/projects/project"));
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&saved).unwrap();
    let rows = [
        json!({"type":"user","uuid":"m0","parentUuid":null,"sessionId":"s","message":{"content":"first"}}),
        json!({"type":"assistant","uuid":"m1","parentUuid":"m0","sessionId":"s","message":{"content":[{"type":"text","text":"reply"}]}}),
    ];
    let rows: String = rows.iter().map(|row| format!("{row}\n")).collect();
    std::fs::write(saved.join("s.jsonl"), rows).unwrap();
    core
}

fn conversation(core: &mut HostCore, session_id: &str) -> pb::Snapshot {
    fixtures::conversation(core, "claude", session_id).unwrap()
}

/// The Agent of conversation `index` asks to use `tool` with `input`.
fn ask(
    core: &mut HostCore,
    index: usize,
    tool: &str,
    input: serde_json::Value,
) -> crate::domain::ApprovalId {
    use claude_code_sdk::{ApprovalToken, Event};
    let context = core.agent_chat.sessions[index].context.clone();
    let event = crate::adapters::claude::ClaudeEventMapper::new(context).map(Event::Approval {
        token: ApprovalToken {
            request_id: tool.into(),
            generation: 1,
        },
        request: json!({"tool_name": tool, "input": input}),
    });
    let crate::domain::ProviderEvent::ApprovalRequested { id, .. } = &event else {
        panic!("{event:?}")
    };
    let id = id.clone();
    core.input(Input::AgentEvent(event));
    id
}

/// A Claude conversation of meerkat's that the phone started in `dir`: the core, the
/// phone's session id of it, its epoch and the jobs started for it.
fn phone_started_claude(
    dir: &std::path::Path,
) -> (HostCore, String, String, Vec<crate::agent_chat::Job>) {
    let mut core = fixtures::core(dir);
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.into());
    core.agent_chat
        .new_session(Provider::Claude, dir.to_string_lossy().into());
    let epoch = core.remote_control_epoch.clone();
    let sid = format!("remote:{epoch}:live-0");
    let sent = phone(
        &mut core,
        json!({"type":"send","id":"s","provider":"claude","session_id":sid,"text":"hello"}),
    );
    assert_eq!(sent.result(), "accepted", "{sent}");
    let jobs = core.take_agent_chat_jobs();
    (core, sid, epoch, jobs)
}

#[test]
fn approval_results_carry_no_decision_sent() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, sid, epoch, _jobs) = phone_started_claude(dir.path());
    let id = ask(&mut core, 0, "Bash", json!({"command":"pwd"}));
    let pending = conversation(&mut core, &sid).pending[0].id.clone();
    let accepted = phone(
        &mut core,
        json!({"type":"respond","id":"ok","epoch":epoch,"provider":"claude","session_id":sid,"pending_id":pending,"operation":"approve"}),
    );
    assert_eq!(accepted.result(), "accepted", "{accepted}");
    let context = core.agent_chat.sessions[0].context.clone();
    core.input(Input::AgentUpdate(
        crate::agent_chat::Update::ApprovalResolved { context, id },
    ));
    let result = &conversation(&mut core, &sid).approval_results[0];
    assert_eq!(result.status(), pb::ApprovalStatus::Resolved, "{result:?}");
    assert!(result.error.is_none(), "{result:?}");
}

#[test]
fn the_phone_answers_a_question() {
    use crate::agent_chat::Command;
    let dir = tempfile::tempdir().unwrap();
    let (mut core, sid, epoch, mut jobs) = phone_started_claude(dir.path());
    let id = ask(
        &mut core,
        0,
        "AskUserQuestion",
        json!({"questions":[{"question":"Which color do you prefer?","header":"Color",
            "options":[{"label":"Red","description":"Choose red"},{"label":"Blue","description":"Choose blue"}],
            "multiSelect":false}]}),
    );
    let snap = conversation(&mut core, &sid);
    let pending = snap.pending[0].clone();
    assert_eq!(pending.kind(), pb::PendingKind::Question, "{snap:?}");
    assert_eq!(pending.operations, [pb::Operation::Answer as i32]);
    assert_eq!(pending.reason, None);
    let option = |label: &str, description: &str| pb::pending_question::Option {
        label: label.into(),
        description: description.into(),
    };
    assert_eq!(
        pending.questions,
        [pb::PendingQuestion {
            header: "Color".into(),
            question: "Which color do you prefer?".into(),
            options: vec![option("Red", "Choose red"), option("Blue", "Choose blue")],
            multi_select: false,
            other: true,
            secret: false,
        }]
    );
    let capabilities = snap.capabilities.as_ref().unwrap();
    assert!(capabilities.answer, "{capabilities:?}");
    assert_eq!(fixtures::reason(capabilities, "answer"), None);
    assert!(!capabilities.approve, "a question is no approval");
    // Its full text reads as an approval's does, ending with its one operation.
    let detail =
        fixtures::pending_detail(&mut core, "phone", "claude", &sid, &pending.id, 0, None).unwrap();
    assert!(detail.complete);
    assert_eq!(detail.operations, [pb::Operation::Answer as i32]);
    assert_eq!(
        core.remote_approval_reviews.len(),
        1,
        "the read is a review"
    );
    // Neither approved nor rejected; answers go only with `answer`.
    let respond = |id: &str, operation: &str, answers: serde_json::Value| {
        json!({"type":"respond","id":id,"epoch":epoch,"provider":"claude","session_id":sid,
            "pending_id":pending.id,"operation":operation,"answers":answers})
    };
    let approved = phone(&mut core, respond("a", "approve", json!([])));
    assert_eq!(approved.error(), "operation_unsupported", "{approved}");
    let blue = json!([{"index":0,"answers":["Blue"]}]);
    let rejected = phone(&mut core, respond("r", "reject", blue.clone()));
    assert_eq!(rejected.error(), "invalid_input", "{rejected}");
    let unlisted = phone(
        &mut core,
        respond("u", "answer", json!([{"index":1,"answers":["Blue"]}])),
    );
    assert_eq!(unlisted.error(), "invalid_input", "{unlisted}");
    let mut with_feedback = respond("f", "answer", blue.clone());
    with_feedback["feedback"] = json!("and why");
    let with_feedback = phone(&mut core, with_feedback);
    assert_eq!(with_feedback.error(), "invalid_input", "{with_feedback}");
    let answered = phone(&mut core, respond("ok", "answer", blue.clone()));
    assert_eq!(answered.result(), "accepted", "{answered}");
    assert!(core.remote_approval_reviews.is_empty(), "its review goes");
    let after = answered.snapshot();
    assert!(after.pending.is_empty(), "{after:?}");
    let capabilities = after.capabilities.as_ref().unwrap();
    assert!(!capabilities.answer);
    assert_eq!(
        fixtures::reason(capabilities, "answer"),
        Some("no_pending_question")
    );
    let answers: Vec<_> = std::iter::from_fn(|| jobs[0].commands.try_recv().ok())
        .filter_map(|command| match command {
            Command::Answer(answered, answers) => Some((answered, answers)),
            _ => None,
        })
        .collect();
    let expected = vec![(
        "Which color do you prefer?".to_owned(),
        vec!["Blue".to_owned()],
    )];
    assert_eq!(answers, [(id, expected)]);
    // A retry is the same change: the first receipt, nothing sent twice.
    let again = phone(&mut core, respond("ok", "answer", blue));
    assert_eq!(again.result(), "accepted", "{again}");
    assert!(jobs[0].commands.try_recv().is_err());
}

#[test]
fn a_receipt_keeps_no_copy_of_the_answers() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, sid, epoch, _jobs) = phone_started_claude(dir.path());
    ask(
        &mut core,
        0,
        "AskUserQuestion",
        json!({"questions":[{"question":"Which word?","header":"Word",
            "options":[{"label":"One","description":""}],"multiSelect":false}]}),
    );
    let pending = conversation(&mut core, &sid).pending[0].id.clone();
    let typed = "hunter2, typed in";
    let respond = |typed: &str| {
        json!({"type":"respond","id":"ok","epoch":epoch,"provider":"claude","session_id":sid,
            "pending_id":pending,"operation":"answer","answers":[{"index":0,"answers":[typed]}]})
    };
    let answered = phone(&mut core, respond(typed));
    assert_eq!(answered.result(), "accepted", "{answered}");
    // What tells a retry apart is a digest of the change, not the change.
    let kept: Vec<u8> = core
        .remote_receipts
        .values()
        .flat_map(|(change, receipt)| {
            change
                .iter()
                .copied()
                .chain(prost::Message::encode_to_vec(receipt))
        })
        .collect();
    assert!(!kept.is_empty());
    assert!(
        !kept.windows(typed.len()).any(|w| w == typed.as_bytes()),
        "the answer is kept"
    );
    // A retry still gets the first receipt, and other answers under its id a conflict.
    assert_eq!(phone(&mut core, respond(typed)), answered);
    let other = phone(&mut core, respond("another"));
    assert_eq!(other.refused(), Some("id_conflict"), "{other}");
}

/// A core whose Agents' config directory is `<dir>/agent-home`, where Claude session "s"
/// of project `<dir>/project`, listed, is saved as two turns: "first" answered "one" (its
/// reply's uuid "a1"), "second" answered "two" ("a2").
pub(super) fn two_turn_state(dir: &std::path::Path) -> HostCore {
    use crate::agent_history::{Origin, Session};
    let mut core = fixtures::core(dir);
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.join("agent-home"));
    let (project, saved) = (dir.join("project"), dir.join("agent-home/projects/project"));
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&saved).unwrap();
    let rows = [
        json!({"type":"user","uuid":"u1","parentUuid":null,"sessionId":"s","message":{"content":"first"}}),
        json!({"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"s","message":{"content":[{"type":"text","text":"one"}]}}),
        json!({"type":"user","uuid":"u2","parentUuid":"a1","sessionId":"s","message":{"content":"second"}}),
        json!({"type":"assistant","uuid":"a2","parentUuid":"u2","sessionId":"s","message":{"content":[{"type":"text","text":"two"}]}}),
    ];
    let rows: String = rows.iter().map(|row| format!("{row}\n")).collect();
    std::fs::write(saved.join("s.jsonl"), rows).unwrap();
    fixtures::list(
        &mut core,
        Session {
            provider: Provider::Claude,
            id: "s".into(),
            title: "Two turns".into(),
            cwd: project.to_string_lossy().into(),
            source: None,
            source_raw: None,
            origin: Origin::File(saved.join("s.jsonl")),
            updated: std::time::SystemTime::now(),
        },
    );
    core
}

/// Runs the conversations' reads of saved sessions, as the history worker would.
fn texts(core: &HostCore, index: usize) -> Vec<&str> {
    let messages = &core.agent_chat.sessions[index].transcript.messages;
    messages.iter().map(|m| m.text.as_str()).collect()
}

#[test]
fn phone_resume_shows_the_history_session_as_saved() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = two_turn_state(dir.path());
    let resumed = phone(
        &mut core,
        json!({"type":"resume","id":"r","provider":"claude","session_id":"s"}),
    );
    assert_eq!(resumed.result(), "accepted", "{resumed}");
    fixtures::run_conversation_reads(&mut core);
    assert_eq!(texts(&core, 0), ["first", "one", "second", "two"]);
    let snap = conversation(&mut core, "s");
    assert_eq!(
        fixtures::texts(&snap),
        ["first", "one", "second", "two"],
        "{snap:?}"
    );
    assert!(
        core.take_agent_chat_jobs().is_empty(),
        "nothing runs before the phone sends"
    );
}

#[test]
fn phone_resume_keeps_the_saved_detail_until_it_is_read() {
    use crate::remote::catalog::{Catalog, ReadRequest};
    let dir = tempfile::tempdir().unwrap();
    let mut core = two_turn_state(dir.path());
    phone(
        &mut core,
        json!({"type":"resume","id":"r","provider":"claude","session_id":"s"}),
    );
    let catalog = Catalog::default();
    let detail = |core: &HostCore| {
        core.publish_remote_catalog(&catalog);
        let reply = catalog
            .read(ReadRequest::Detail {
                provider: Provider::Claude,
                session_id: "s".into(),
                before: None,
                limit: 50,
                activity: false,
                since: None,
            })
            .unwrap();
        match reply.kind {
            Some(crate::remote::protocol::pb::catalog_reply::Kind::Detail(page)) => page,
            other => panic!("{other:?}"),
        }
    };
    let unread = detail(&core);
    let session = unread.session.as_ref().unwrap();
    assert_eq!(
        session.kind(),
        crate::remote::protocol::pb::SessionKind::Owned,
        "{unread:?}"
    );
    assert_eq!(unread.messages.len(), 4, "{unread:?}");
    fixtures::run_conversation_reads(&mut core);
    let read = detail(&core);
    assert_eq!(read.messages, unread.messages, "{read:?}");
}

#[test]
fn phone_forks_a_history_session_through_a_turn() {
    use crate::agent_chat::Start;
    let dir = tempfile::tempdir().unwrap();
    let mut core = two_turn_state(dir.path());
    let desktop = fixtures::desktop(&mut core);
    let snap = conversation(&mut core, "s");
    assert!(snap.capabilities.unwrap().fork);
    let forked = phone(
        &mut core,
        json!({"type":"fork","id":"f","provider":"claude","session_id":"s","fork_id":"a1","text":"branch"}),
    );
    assert_eq!(forked.result(), "accepted", "{forked}");
    let epoch = core.remote_control_epoch.clone();
    assert_eq!(
        fixtures::receipt(&forked).session.unwrap().session_id,
        format!("remote:{epoch}:live-0")
    );
    assert_eq!(forked.message_id(), "phone:f");
    assert_eq!(
        core.client(desktop).unwrap().view,
        None,
        "the desktop stays where it is"
    );
    // The Fork reads its original as saved, and shows it through where it branches.
    assert!(
        core.take_agent_chat_jobs().is_empty(),
        "the read comes first"
    );
    fixtures::run_conversation_reads(&mut core);
    assert_eq!(texts(&core, 0), ["first", "one", "branch"]);
    let jobs = core.take_agent_chat_jobs();
    assert_eq!(jobs[0].start, Start::Fork("s".into(), Some("a1".into())));
    // The turn it kept can be forked again while the Fork's own runs.
    let snap = conversation(&mut core, &format!("remote:{epoch}:live-0"));
    let fork_id = |i: usize| fixtures::message_of(&snap.messages[i]).fork_id.as_deref();
    assert_eq!(fork_id(1), Some("a1"), "{snap:?}");
    assert!(fork_id(2).is_none());
}

#[test]
fn phone_forks_a_conversation_through_an_ended_turn_only() {
    use crate::agent_chat::Start;
    let dir = tempfile::tempdir().unwrap();
    let mut core = two_turn_state(dir.path());
    let session = core.agent_history.sessions[0].clone();
    let transcript = crate::agent_history::read(Provider::Claude, &session).unwrap();
    core.agent_chat
        .open_history(Provider::Claude, &session, transcript);
    let snap = conversation(&mut core, "s");
    let fork_ids: Vec<_> = snap
        .messages
        .iter()
        .map(|m| fixtures::message_of(m).fork_id.as_deref())
        .collect();
    assert_eq!(fork_ids, [None, Some("a1"), None, Some("a2")], "{snap:?}");
    assert!(snap.capabilities.as_ref().unwrap().fork);
    let fork = |core: &mut HostCore, id: &str, fork_id: Option<&str>| {
        phone(
            core,
            json!({"type":"fork","id":id,"provider":"claude","session_id":"s","fork_id":fork_id,"text":"branch"}),
        )
    };
    assert_eq!(
        fork(&mut core, "x", Some("u1")).error(),
        "fork_point_unavailable"
    );
    assert_eq!(fork(&mut core, "x", Some("-a1")).error(), "invalid_input");
    // While a turn runs, only a turn that has ended is a place to fork: a Fork with none
    // named forks through the last one, leaving what runs.
    core.agent_chat.sessions[0].busy = true;
    assert_eq!(
        fork(&mut core, "x", Some("a2")).error(),
        "fork_point_unavailable"
    );
    let now = fork(&mut core, "n", None);
    assert_eq!(now.result(), "accepted", "{now}");
    fixtures::run_conversation_reads(&mut core);
    assert_eq!(texts(&core, 1), ["first", "one", "branch"]);
    let jobs = core.take_agent_chat_jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].start, Start::Fork("s".into(), Some("a1".into())));
    let forked = fork(&mut core, "f", Some("a1"));
    assert_eq!(forked.result(), "accepted", "{forked}");
    assert_eq!(texts(&core, 0).len(), 4, "the original stays whole");
    assert_eq!(
        fork(&mut core, "f", Some("a1")),
        forked,
        "a retry is answered alike"
    );
    fixtures::run_conversation_reads(&mut core);
    assert_eq!(texts(&core, 2), ["first", "one", "branch"]);
    let jobs = core.take_agent_chat_jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].start, Start::Fork("s".into(), Some("a1".into())));
    // Once its turn has ended, all of it forks.
    core.agent_chat.sessions[0].busy = false;
    let whole = fork(&mut core, "w", None);
    assert_eq!(whole.result(), "accepted", "{whole}");
    fixtures::run_conversation_reads(&mut core);
    assert_eq!(texts(&core, 3), ["first", "one", "second", "two", "branch"]);
    // While its first turn runs, nothing has ended to fork.
    core.agent_chat.sessions[0].transcript.messages.truncate(1);
    core.agent_chat.sessions[0].busy = true;
    assert_eq!(fork(&mut core, "e", None).error(), "fork_unavailable");
    let jobs = core.take_agent_chat_jobs();
    assert_eq!(jobs[0].start, Start::Fork("s".into(), None));
}

/// The phone's `conversation` read `{provider, session_id}`.
fn phone_read(core: &mut HostCore, request: serde_json::Value) -> pb::Snapshot {
    assert_eq!(request["type"], "conversation");
    let provider = request["provider"].as_str().unwrap();
    let session_id = request["session_id"].as_str().unwrap();
    fixtures::conversation(core, provider, session_id).unwrap()
}

/// A Host ready for phone requests, in `dir`.
fn phone_host(dir: &std::path::Path) -> HostCore {
    let mut core = fixtures::core(dir);
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.into());
    core
}

#[test]
fn antigravity_accepts_model_and_permission_changes() {
    use crate::{agent_chat::Command, domain::Permission};
    use pb::PermissionId as Id;
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_string_lossy().into_owned();
    let mut core = phone_host(dir.path());
    fixtures::list_project(&mut core, &cwd);
    let created = phone(
        &mut core,
        json!({"type":"create","id":"create","project":cwd,"provider":"antigravity","text":"go","permission":"acceptEdits"}),
    );
    assert_eq!(created.result(), "accepted", "{created}");
    let mut job = core.take_agent_chat_jobs().pop().unwrap();
    assert_eq!(
        job.permission,
        Some(Permission::Antigravity("accept-edits".into()))
    );
    let receipt = fixtures::receipt(&created);
    let caps = receipt.capabilities.unwrap();
    assert!(caps.set_permission);
    assert!(caps.set_model && !caps.set_effort);
    let permission = receipt.permission.unwrap();
    assert_eq!(permission.pending(), Id::AcceptEdits);
    assert_eq!(
        permission
            .options
            .iter()
            .map(|p| p.id())
            .collect::<Vec<_>>(),
        [Id::Default, Id::AcceptEdits, Id::Auto, Id::Plan]
    );
    let sid = receipt.session.unwrap().session_id;
    core.agent_chat.models_read(
        Provider::Antigravity,
        Ok(vec![crate::domain::ModelOption {
            id: "gemini-high".into(),
            name: "Gemini (High)".into(),
            ..Default::default()
        }]),
    );
    let changed = phone(
        &mut core,
        json!({"type":"set_model","id":"model","provider":"antigravity","session_id":sid,"option":"gemini-high"}),
    );
    assert_eq!(changed.result(), "accepted", "{changed}");
    let accepted = phone(
        &mut core,
        json!({"type":"set_permission","id":"plan","provider":"antigravity","session_id":sid,"option":"plan"}),
    );
    assert_eq!(accepted.result(), "accepted", "{accepted}");
    assert_eq!(
        fixtures::receipt(&accepted).permission.unwrap().pending(),
        Id::Plan
    );
    let mut commands = Vec::new();
    while let Ok(command) = job.commands.try_recv() {
        commands.push(command);
    }
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::SetModel(id) if id == "gemini-high"))
    );
    assert!(commands.iter().any(
        |c| matches!(c, Command::SetPermission(Permission::Antigravity(mode)) if mode == "plan")
    ));
    let invalid = phone(
        &mut core,
        json!({"type":"set_permission","id":"invalid","provider":"antigravity","session_id":sid,"option":"full_access"}),
    );
    assert_eq!(invalid.error(), "invalid_input");
}

#[test]
fn phone_reads_and_sets_the_approval_mode() {
    use crate::agent_chat::{Command, Update, permission::Preset};
    use crate::domain::Permission;
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_string_lossy().into_owned();
    let mut core = phone_host(dir.path());
    // Listed, the folder is a project the phone may create in.
    fixtures::list_project(&mut core, &cwd);
    core.agent_chat.new_session(Provider::Claude, cwd.clone());
    assert_eq!(fixtures::phone_options(&mut core).permission_version, 1);
    // An id of the other Agent's is no choice of this one's.
    let wrong = phone(
        &mut core,
        json!({"type":"create","id":"bad","project":cwd,"provider":"codex","text":"hi","permission":"auto"}),
    );
    assert_eq!(wrong.error(), "invalid_input");
    let created = phone(
        &mut core,
        json!({"type":"create","id":"c","project":cwd,"provider":"codex","text":"hi","permission":"auto_review"}),
    );
    assert_eq!(created.result(), "accepted", "{created}");
    let mut jobs = core.take_agent_chat_jobs();
    let Some(Permission::Codex(launched)) = &jobs[0].permission else {
        panic!("{:?}", jobs[0].permission)
    };
    assert_eq!(launched.reviewer, "auto_review");
    let receipt = fixtures::receipt(&created);
    let permission = receipt.permission.as_ref().unwrap();
    assert_eq!(
        (permission.current(), permission.pending()),
        (pb::PermissionId::Config, pb::PermissionId::AutoReview)
    );
    let ids: Vec<_> = permission.options.iter().map(|o| o.id()).collect();
    use pb::PermissionId as Id;
    assert_eq!(ids, [Id::Ask, Id::AutoReview, Id::FullAccess, Id::Config]);
    assert!(permission.options[2].risk);
    assert!(receipt.capabilities.as_ref().unwrap().set_permission);

    let sid = receipt.session.unwrap().session_id;
    let set = |core: &mut HostCore, id: &str, option: &str| {
        phone(
            core,
            json!({"type":"set_permission","id":id,"provider":"codex","session_id":sid,"option":option}),
        )
    };
    let index = core.agent_chat.sessions.len() - 1;
    let context = core.agent_chat.sessions[index].context.clone();
    // Managed policy rules auto-review out: refused, and nothing set on the desktop.
    core.input(Input::AgentUpdate(Update::Requirements {
        context: context.clone(),
        requirements: json!({"allowedApprovalsReviewers":["user"]}),
    }));
    let refused = set(&mut core, "r", "auto_review");
    assert_eq!(refused.error(), "policy_disallowed");
    assert_eq!(core.agent_chat.sessions[index].permission_error, None);
    let accepted = set(&mut core, "f", "full_access");
    assert_eq!(accepted.result(), "accepted", "{accepted}");
    let permission = fixtures::receipt(&accepted).permission.unwrap();
    assert_eq!(permission.pending(), pb::PermissionId::FullAccess);
    assert_eq!(permission.applies(), pb::Applies::NextTurn);
    let mut commands = Vec::new();
    while let Ok(command) = jobs[0].commands.try_recv() {
        commands.push(command);
    }
    assert!(commands.iter().any(|c| matches!(c,
        Command::SetPermission(p) if Preset::FullAccess.matches(p, None))));

    // A session the phone may not drive has no mode to read or set.
    core.agent_chat.sessions[index].fork_offer = true;
    let read_only = phone_read(
        &mut core,
        json!({"type":"conversation","provider":"codex","session_id":sid}),
    );
    assert!(read_only.permission.is_none());
    assert!(!read_only.capabilities.unwrap().set_permission);
    assert_eq!(
        set(&mut core, "x", "ask").error(),
        "external_control_unsupported"
    );
    // One the Host does not run is resumed first, as its capabilities say.
    let saved = phone(
        &mut core,
        json!({"type":"set_permission","id":"h","provider":"codex","session_id":"saved","option":"ask"}),
    );
    assert_eq!(saved.error(), "resume_required");
}

#[test]
fn phone_reads_and_sets_the_model() {
    use crate::agent_chat::{Command, Update};
    use crate::domain::{ModelOption, ProviderEvent};
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_string_lossy().into_owned();
    let mut core = phone_host(dir.path());
    fixtures::list_project(&mut core, &cwd);
    core.agent_chat.new_session(Provider::Claude, cwd.clone());
    // Not read yet: null, and asking reads them.
    let options = fixtures::phone_options(&mut core);
    assert!(options.agents[1].models.is_none());
    let reads = core.agent_chat.take_model_reads();
    assert!(reads.contains(&Provider::Claude) && reads.contains(&Provider::Codex));
    let create = |core: &mut HostCore, id: &str, model: &str| {
        phone(
            core,
            json!({"type":"create","id":id,"project":cwd,"provider":"codex","text":"hi","model":model}),
        )
    };
    assert_eq!(
        create(&mut core, "early", "gpt-b").error(),
        "models_loading"
    );
    let model = |id: &str, name: &str| ModelOption {
        id: id.into(),
        name: name.into(),
        description: format!("{name}, described"),
        resolved: None,
        ..Default::default()
    };
    core.input(Input::ModelsRead(
        Provider::Codex,
        Ok(vec![model("gpt-a", "GPT A"), model("gpt-b", "GPT B")]),
    ));
    let options = fixtures::phone_options(&mut core);
    assert_eq!(
        options.agents[1].models.as_ref().unwrap().items[1],
        meerkat_protocol::v1::ModelOption {
            id: "gpt-b".into(),
            name: "GPT B".into(),
            description: "GPT B, described".into(),
            efforts: vec![],
            default: false,
        }
    );
    assert_eq!(create(&mut core, "bad", "gpt-z").error(), "invalid_input");

    let created = create(&mut core, "c", "gpt-b");
    assert_eq!(created.result(), "accepted", "{created}");
    let mut jobs = core.take_agent_chat_jobs();
    assert_eq!(jobs[0].model.as_deref(), Some("gpt-b"));
    let receipt = fixtures::receipt(&created);
    assert_eq!(
        receipt.model.as_ref().unwrap().pending.as_deref(),
        Some("gpt-b")
    );
    assert!(receipt.capabilities.as_ref().unwrap().set_model);
    let index = core.agent_chat.sessions.len() - 1;
    let context = core.agent_chat.sessions[index].context.clone();
    core.input(Input::AgentEvent(ProviderEvent::ModelChanged {
        context: context.clone(),
        model: "gpt-b".into(),
    }));
    let sid = receipt.session.unwrap().session_id;
    let read = |core: &mut HostCore| {
        phone_read(
            core,
            json!({"type":"conversation","provider":"codex","session_id":sid}),
        )
        .model
        .unwrap()
    };
    assert_eq!(
        read(&mut core),
        pb::Model {
            current: Some("gpt-b".into()),
            name: Some("GPT B".into()),
            pending: None,
            applies: pb::Applies::NextTurn as i32,
            error: None,
        }
    );

    let set = |core: &mut HostCore, id: &str, option: &str| {
        phone(
            core,
            json!({"type":"set_model","id":id,"provider":"codex","session_id":sid,"option":option}),
        )
    };
    assert_eq!(set(&mut core, "z", "gpt-z").error(), "invalid_input");
    let accepted = set(&mut core, "a", "gpt-a");
    assert_eq!(accepted.result(), "accepted", "{accepted}");
    assert_eq!(
        fixtures::receipt(&accepted)
            .model
            .unwrap()
            .pending
            .as_deref(),
        Some("gpt-a")
    );
    let mut commands = Vec::new();
    while let Ok(command) = jobs[0].commands.try_recv() {
        commands.push(command);
    }
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::SetModel(id) if id == "gpt-a"))
    );
    // Refused with its turn: the Agent's reason, and the old model.
    core.input(Input::AgentUpdate(Update::ModelFailed {
        context,
        error: "model unavailable".into(),
    }));
    let failed = read(&mut core);
    assert_eq!(failed.current.as_deref(), Some("gpt-b"));
    assert_eq!(
        failed.error,
        Some(failure("model_refused", "model unavailable"))
    );

    // A session the phone may not drive has no model to read or set.
    core.agent_chat.sessions[index].fork_offer = true;
    let read_only = phone_read(
        &mut core,
        json!({"type":"conversation","provider":"codex","session_id":sid}),
    );
    assert!(read_only.model.is_none());
    assert!(!read_only.capabilities.unwrap().set_model);
    assert_eq!(
        set(&mut core, "x", "gpt-a").error(),
        "external_control_unsupported"
    );
    let saved = phone(
        &mut core,
        json!({"type":"set_model","id":"h","provider":"codex","session_id":"saved","option":"gpt-a"}),
    );
    assert_eq!(saved.error(), "resume_required");
}

#[test]
fn phone_reads_and_sets_the_effort_its_model_takes() {
    use crate::agent_chat::Command;
    use crate::domain::{ModelOption, ProviderEvent};
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_string_lossy().into_owned();
    let mut core = phone_host(dir.path());
    fixtures::list_project(&mut core, &cwd);
    core.agent_chat.new_session(Provider::Claude, cwd.clone());
    let model = |id: &str, efforts: &[&str], default: bool| ModelOption {
        id: id.into(),
        name: id.to_uppercase(),
        efforts: efforts.iter().map(|e| e.to_string()).collect(),
        default,
        ..Default::default()
    };
    core.input(Input::ModelsRead(
        Provider::Claude,
        Ok(vec![
            model("default", &["low", "high"], true),
            model("haiku", &[], false),
        ]),
    ));
    let options = fixtures::phone_options(&mut core);
    let claude = &options.agents[0].models.as_ref().unwrap().items[0];
    assert_eq!(claude.efforts, ["low", "high"]);
    assert!(claude.default);
    let create = |core: &mut HostCore, id: &str, extra: serde_json::Value| {
        let mut body =
            json!({"type":"create","id":id,"project":cwd,"provider":"claude","text":"hi"});
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        phone(core, body)
    };
    // Haiku takes none; the default takes high.
    let none = create(&mut core, "h", json!({"model":"haiku","effort":"high"}));
    assert_eq!(none.error(), "invalid_input");
    let created = create(&mut core, "c", json!({"effort":"high"}));
    assert_eq!(created.result(), "accepted", "{created}");
    let mut jobs = core.take_agent_chat_jobs();
    assert_eq!(jobs[0].effort.as_deref(), Some("high"));
    let receipt = fixtures::receipt(&created);
    assert_eq!(
        receipt.effort,
        Some(pb::Effort {
            current: None,
            pending: Some("high".into()),
            applies: pb::Applies::Now as i32,
            options: vec!["low".into(), "high".into()],
            error: None,
        })
    );
    assert!(receipt.capabilities.as_ref().unwrap().set_effort);

    let index = core.agent_chat.sessions.len() - 1;
    let context = core.agent_chat.sessions[index].context.clone();
    for event in [
        ProviderEvent::ModelChanged {
            context: context.clone(),
            model: "default".into(),
        },
        ProviderEvent::EffortChanged {
            context: context.clone(),
            effort: Some("high".into()),
        },
    ] {
        core.input(Input::AgentEvent(event));
    }
    let sid = receipt.session.unwrap().session_id;
    let set = |core: &mut HostCore, id: &str, option: &str| {
        phone(
            core,
            json!({"type":"set_effort","id":id,"provider":"claude","session_id":sid,"option":option}),
        )
    };
    assert_eq!(set(&mut core, "m", "max").error(), "invalid_input");
    let accepted = set(&mut core, "l", "low");
    assert_eq!(accepted.result(), "accepted", "{accepted}");
    let effort = fixtures::receipt(&accepted).effort.unwrap();
    assert_eq!(effort.current.as_deref(), Some("high"));
    assert_eq!(effort.pending.as_deref(), Some("low"));
    let commands: Vec<_> = std::iter::from_fn(|| jobs[0].commands.try_recv().ok()).collect();
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::SetEffort(level) if level == "low"))
    );

    core.agent_chat.sessions[index].fork_offer = true;
    let read_only = phone_read(
        &mut core,
        json!({"type":"conversation","provider":"claude","session_id":sid}),
    );
    assert!(read_only.effort.is_none());
    assert!(!read_only.capabilities.unwrap().set_effort);
    assert_eq!(
        set(&mut core, "x", "low").error(),
        "external_control_unsupported"
    );
}

#[test]
fn phone_starts_a_plan_keeps_on_planning_and_reads_a_long_one_first() {
    use crate::adapters::claude::ClaudeEventMapper;
    use crate::agent_chat::{Command, approval::ApprovalChoice};
    use claude_code_sdk::{ApprovalDecision, ApprovalToken, Event};
    let dir = tempfile::tempdir().unwrap();
    let mut core = phone_host(dir.path());
    core.agent_chat
        .new_session(Provider::Claude, dir.path().to_string_lossy().into());
    let sid = format!("remote:{}:live-0", core.remote_control_epoch);
    phone(
        &mut core,
        json!({"type":"send","id":"s","provider":"claude","session_id":sid,"text":"plan it"}),
    );
    let mut jobs = core.take_agent_chat_jobs();
    let _ = jobs[0].commands.try_recv();
    let mut mapper = ClaudeEventMapper::new(core.agent_chat.sessions[0].context.clone());
    let mut ask = |core: &mut HostCore, request: &str, input: serde_json::Value, tool: &str| {
        core.input(Input::AgentEvent(mapper.map(Event::Approval {
            token: ApprovalToken {
                request_id: request.into(),
                generation: 1,
            },
            request: json!({"tool_name":tool,"input":input}),
        })));
        let snapshot = phone_read(
            core,
            json!({"type":"conversation","provider":"claude","session_id":sid}),
        );
        snapshot.pending.last().unwrap().clone()
    };
    let respond = |core: &mut HostCore,
                   id: &str,
                   pending: &pb::Pending,
                   extra: serde_json::Value| {
        let mut request = json!({"type":"respond","id":id,"provider":"claude","session_id":sid,"pending_id":pending.id});
        request
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        phone(core, request)
    };
    let plan = json!({"plan":"# Plan\n- one step","planFilePath":"/plans/p.md"});
    let pending = ask(&mut core, "plan-1", plan.clone(), "ExitPlanMode");
    assert_eq!(
        (pending.kind(), pending.plan),
        (pb::PendingKind::Approval, true)
    );
    use pb::Operation as Op;
    assert_eq!(
        pending.operations().collect::<Vec<_>>(),
        [Op::StartAcceptEdits, Op::Start, Op::Approve, Op::Reject]
    );
    // Feedback goes only with keeping on planning.
    let mixed = respond(
        &mut core,
        "m",
        &pending,
        json!({"operation":"start","feedback":"no"}),
    );
    assert_eq!(mixed.error(), "invalid_input");
    let started = respond(
        &mut core,
        "a",
        &pending,
        json!({"operation":"start_accept_edits"}),
    );
    assert_eq!(started.result(), "accepted", "{started}");
    assert!(matches!(jobs[0].commands.try_recv(),
        Ok(Command::ApprovePlan(_, mode)) if mode == "acceptEdits"));

    let pending = ask(&mut core, "plan-2", plan, "ExitPlanMode");
    let kept = respond(
        &mut core,
        "k",
        &pending,
        json!({"operation":"reject","feedback":"Smaller steps"}),
    );
    assert_eq!(kept.result(), "accepted", "{kept}");
    let Ok(Command::ApprovalChoice(_, ApprovalChoice::Claude(ApprovalDecision::Deny { message }))) =
        jobs[0].commands.try_recv()
    else {
        panic!("no decline")
    };
    assert!(
        message.ends_with("Their feedback: Smaller steps"),
        "{message}"
    );

    // Any other approval takes no feedback.
    let bash = ask(&mut core, "bash", json!({"command":"pwd"}), "Bash");
    assert!(!bash.plan);
    let feedback = respond(
        &mut core,
        "b",
        &bash,
        json!({"operation":"reject","feedback":"no"}),
    );
    assert_eq!(feedback.error(), "invalid_input");
    respond(&mut core, "b2", &bash, json!({"operation":"reject"}));

    // A plan too long for the snapshot is read in full before it starts.
    let long = json!({"plan":"- step\n".repeat(400),"planFilePath":"/plans/p.md"});
    let pending = ask(&mut core, "plan-3", long, "ExitPlanMode");
    assert!(pending.truncated);
    assert_eq!(pending.operations().collect::<Vec<_>>(), [Op::Reject]);
    let unread = respond(&mut core, "u", &pending, json!({"operation":"start"}));
    assert_eq!(unread.error(), "pending_content_truncated");
}

#[test]
fn a_reply_too_large_to_send_leaves_the_receipt_an_empty_window() {
    use crate::agent_history::{Body, Message, Role};
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.agent_chat
        .new_session(Provider::Claude, dir.path().to_string_lossy().into_owned());
    // Plain, so the test does not read it as Markdown first.
    let huge = Message {
        role: Role::Assistant,
        text: "x".repeat(crate::remote::protocol::MAX_CONTENT_BYTES),
        body: Body::Plain,
        turn_start: false,
        anchor: None,
        images: Vec::new(),
        annotations: Vec::new(),
    };
    let messages = &mut core.agent_chat.sessions[0].transcript.messages;
    messages.extend([Message::new(Role::User, "ask".into()), huge].map(std::sync::Arc::new));
    let request = Change::ResumeQueue {
        id: "r".into(),
        epoch: core.remote_control_epoch.clone(),
        provider: "claude".into(),
        session_id: core.control_id(0),
    };
    let receipt = core.phone_change("phone", request.clone());
    assert!(receipt.error().is_empty(), "{receipt}");
    assert_eq!(receipt.result(), "accepted");
    let snapshot = fixtures::receipt(&receipt);
    assert!(snapshot.messages.is_empty());
    assert_eq!(snapshot.messages_start, Some(2));
    assert!(snapshot.truncated);
    assert_eq!(core.phone_change("phone", request), receipt);
}

#[test]
fn a_failed_turn_tells_the_phone_its_code_and_the_agents_words() {
    use crate::domain::ProviderEvent;
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().to_owned());
    core.agent_chat
        .new_session(Provider::Claude, dir.path().to_string_lossy().into_owned());
    let sid = core.control_id(0);
    let sent = phone(
        &mut core,
        json!({"type":"send","id":"s","provider":"claude","session_id":sid,"text":"go"}),
    );
    assert_eq!(sent.result(), "accepted", "{sent}");
    let context = core.agent_chat.sessions[0].context.clone();
    core.input(Input::AgentEvent(ProviderEvent::Failure {
        context,
        message: "Overloaded".into(),
    }));
    let id = sent.message_id();
    let lookup = fixtures::message(&mut core, "phone", "claude", &sid, id).unwrap();
    let failed = failure("provider_execution_failed", "Overloaded");
    assert_eq!(lookup.message.unwrap().error, Some(failed.clone()));
    let snapshot = fixtures::conversation(&mut core, "claude", &sid).unwrap();
    assert_eq!(snapshot.queue[0].error, Some(failed), "{snapshot:?}");
    assert_eq!(
        snapshot.execution_error,
        Some(failure("agent_error", "Overloaded"))
    );
}

#[test]
fn remote_create_starts_with_the_phones_photos() {
    use crate::agent_chat::Command;
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_string_lossy().into_owned();
    let mut core = phone_host(dir.path());
    fixtures::list_project(&mut core, &cwd);
    core.agent_chat.new_session(Provider::Claude, cwd.clone());
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(2, 2)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    let bytes = bytes.into_inner();
    let photo = fixtures::phone_put(&mut core, "phone", "one", &bytes)
        .unwrap()
        .attachment_id;
    // Another device's photo is not this one's to start with.
    let stranger = core.phone_change("other",
        serde_json::from_value(json!({"type":"create","id":"x","epoch":core.remote_control_epoch,"project":cwd,"provider":"claude","text":"hi","attachments":[photo]})).unwrap(),
    );
    assert_eq!(stranger.error(), "attachment_not_found");
    assert_eq!(core.agent_chat.sessions.len(), 1);
    let create = json!({"type":"create","id":"c","project":cwd,"provider":"claude","text":"","attachments":[photo]});
    let created = phone(&mut core, create.clone());
    assert_eq!(created.result(), "accepted", "{created}");
    assert_eq!(phone(&mut core, create), created);
    assert_eq!(core.agent_chat.sessions.len(), 2);
    let shown = core.agent_chat.sessions[1]
        .transcript
        .messages
        .last()
        .unwrap();
    assert_eq!((shown.text.as_str(), shown.images.len()), ("", 1));
    let mut jobs = core.take_agent_chat_jobs();
    assert!(
        matches!(jobs[0].commands.try_recv().unwrap(), Command::RemoteSend { prompt, .. } if prompt.text.is_empty() && prompt.images.len() == 1)
    );
}

/// A Claude conversation with a phone turn running, and its worker's job.
fn running_claude(dir: &std::path::Path) -> (HostCore, String, crate::agent_chat::Job) {
    let mut core = fixtures::core(dir);
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.into());
    core.agent_chat
        .new_session(Provider::Claude, dir.to_string_lossy().into());
    let sid = core.control_id(0);
    phone(
        &mut core,
        json!({"type":"send","id":"s","provider":"claude","session_id":sid,"text":"go"}),
    );
    let job = core.take_agent_chat_jobs().remove(0);
    (core, sid, job)
}

#[test]
fn phone_steer_by_queue_id_steers_the_running_turn() {
    use crate::agent_chat::Command;
    let dir = tempfile::tempdir().unwrap();
    let (mut core, sid, mut job) = running_claude(dir.path());
    let _sent = job.commands.try_recv();
    for id in ["a", "b"] {
        phone(
            &mut core,
            json!({"type":"enqueue","id":id,"provider":"claude","session_id":sid,"text":id}),
        );
    }
    // Not the first: the one named goes into the turn, the other stays.
    let reply = phone(
        &mut core,
        json!({"type":"steer","id":"st","provider":"claude","session_id":sid,"queue_id":"phone:b"}),
    );
    assert_eq!(reply.result(), "accepted", "{reply}");
    assert!(matches!(
        job.commands.try_recv(),
        Ok(Command::Steer { id, .. }) if id == "phone:b"
    ));
    let queued: Vec<_> = core.agent_chat.sessions[0]
        .queue
        .iter()
        .map(|q| q.id.as_str())
        .collect();
    assert_eq!(queued, ["phone:a"]);
    assert_eq!(
        receipt(&mut core, 0, "phone:b").0,
        pb::InputStatus::Accepted
    );
    // Gone from the queue, it cannot be steered again.
    let again = phone(
        &mut core,
        json!({"type":"steer","id":"st2","provider":"claude","session_id":sid,"queue_id":"phone:b"}),
    );
    assert_eq!(again.error(), "queue_item_not_pending", "{again}");
}

#[test]
fn phone_edit_replaces_text_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, sid, _job) = running_claude(dir.path());
    for id in ["a", "b"] {
        phone(
            &mut core,
            json!({"type":"enqueue","id":id,"provider":"claude","session_id":sid,"text":id}),
        );
    }
    let reply = phone(
        &mut core,
        json!({"type":"edit_queued","id":"e","provider":"claude","session_id":sid,"queue_id":"phone:a","text":"better"}),
    );
    assert_eq!(reply.result(), "accepted", "{reply}");
    let texts: Vec<_> = core.agent_chat.sessions[0]
        .queue
        .iter()
        .map(|q| (q.id.as_str(), q.prompt.text.as_str()))
        .collect();
    assert_eq!(texts, [("phone:a", "better"), ("phone:b", "b")]);
    assert_eq!(fixtures::receipt(&reply).queue[0].text, "better", "{reply}");
    // Without images the text cannot be blank.
    let blank = phone(
        &mut core,
        json!({"type":"edit_queued","id":"e2","provider":"claude","session_id":sid,"queue_id":"phone:a","text":"  "}),
    );
    assert_eq!(blank.error(), "invalid_input", "{blank}");
    assert_eq!(core.agent_chat.sessions[0].queue[0].prompt.text, "better");
}

#[test]
fn phone_edit_after_it_went_says_not_pending() {
    use crate::agent_chat::Update;
    let dir = tempfile::tempdir().unwrap();
    let (mut core, sid, _job) = running_claude(dir.path());
    phone(
        &mut core,
        json!({"type":"enqueue","id":"a","provider":"claude","session_id":sid,"text":"a"}),
    );
    let desktop = fixtures::connect(&mut core);
    let session = fixtures::owned(&core, 0);
    let steer = fixtures::steer_queued(&mut core, desktop, "steer", &session, "phone:a");
    assert!(fixtures::acknowledged(&steer), "{steer:?}");
    let context = core.agent_chat.sessions[0].context.clone();
    core.input(Input::AgentUpdate(Update::Steered {
        context,
        id: "phone:a".into(),
    }));
    let edit = phone(
        &mut core,
        json!({"type":"edit_queued","id":"e","provider":"claude","session_id":sid,"queue_id":"phone:a","text":"late"}),
    );
    assert_eq!(edit.error(), "queue_item_not_pending", "{edit}");
    let unknown = phone(
        &mut core,
        json!({"type":"edit_queued","id":"e2","provider":"claude","session_id":sid,"queue_id":"phone:zzz","text":"late"}),
    );
    assert_eq!(unknown.error(), "queue_item_not_pending", "{unknown}");
}

#[test]
fn snapshot_lists_pending_first_in_send_order() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, sid, _job) = running_claude(dir.path());
    // A finished phone input, then a desktop item with an image, then a long phone one.
    core.remote_inputs[0].status = "completed";
    let desk = crate::agent_chat::Prompt {
        text: "desk".into(),
        images: Vec::new(),
    };
    core.agent_chat.sessions[0]
        .enqueue_prompt("desktop:1".into(), desk)
        .unwrap();
    core.agent_chat.sessions[0].queue[0].prompt.images =
        vec![meerkat_presentation::images::Image::from_bytes(
            vec![1u8, 2, 3].into(),
        )];
    let long = "x".repeat(5000);
    phone(
        &mut core,
        json!({"type":"enqueue","id":"long","provider":"claude","session_id":sid,"text":long}),
    );
    let snapshot = core.control_snapshot(0);
    let queue = &snapshot.queue;
    let listed: Vec<_> = queue.iter().map(|q| (q.id.as_str(), q.status())).collect();
    assert_eq!(
        listed,
        [
            ("desktop:1", pb::InputStatus::Queued),
            ("phone:long", pb::InputStatus::Queued),
            ("phone:s", pb::InputStatus::Completed)
        ]
    );
    assert_eq!(queue[0].image_count, 1);
    assert!(!queue[0].text_truncated);
    assert_eq!(queue[1].text.len(), 4096);
    assert!(queue[1].text_truncated);
    assert_eq!(queue[2].image_count, 0);
    let capabilities = snapshot.capabilities.as_ref().unwrap();
    assert!(capabilities.steer);
    assert!(fixtures::reason(capabilities, "steer").is_none());
}

#[test]
fn snapshot_tolerates_more_than_the_limit_pending() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, _sid, _job) = running_claude(dir.path());
    for n in 0..20 {
        let item = crate::agent_chat::Queued::new(
            format!("desktop:{n}"),
            crate::agent_chat::Prompt {
                text: n.to_string(),
                images: Vec::new(),
            },
        );
        core.agent_chat.sessions[0].put_back_queued(item, None);
    }
    let snapshot = core.control_snapshot(0);
    assert_eq!(snapshot.queue.len(), 16);
    assert!(snapshot.queue_truncated);
}

#[test]
fn pause_reason_reaches_the_phone() {
    use crate::agent_chat::{ChatError, Pause};
    let dir = tempfile::tempdir().unwrap();
    let (mut core, sid, _job) = running_claude(dir.path());
    let snapshot = core.control_snapshot(0);
    assert!(!snapshot.queue_paused);
    assert!(snapshot.queue_pause.is_none(), "{snapshot:?}");
    phone(
        &mut core,
        json!({"type":"enqueue","id":"a","provider":"claude","session_id":sid,"text":"a"}),
    );
    core.agent_chat.sessions[0].paused = Some(Pause::Stopped);
    let snapshot = core.control_snapshot(0);
    assert!(snapshot.queue_paused);
    assert_eq!(snapshot.queue_pause, Some(failure("stopped", "")));
    core.agent_chat.sessions[0].paused = Some(Pause::Failed(ChatError::Agent("overloaded".into())));
    let snapshot = core.control_snapshot(0);
    assert!(snapshot.queue_paused);
    assert_eq!(
        snapshot.queue_pause,
        Some(failure("agent_error", "overloaded"))
    );
}

#[test]
fn listed_detail_keeps_what_a_card_shows_of_a_long_request() {
    use crate::host_core::control::listed_detail;
    let small = json!({"tool":"Bash","input":{"command":"pwd"},"request":{"x":1}});
    assert_eq!(listed_detail(&small), small);
    // Codex's request repeats its input: without it, the rest fits.
    let params =
        json!({"command":"git status","cwd":"/repo","commandActions":[{"x":"y".repeat(900)}]});
    let codex =
        json!({"tool":"item/commandExecution/requestApproval","input":params,"request":params});
    assert_eq!(
        listed_detail(&codex),
        json!({"tool":"item/commandExecution/requestApproval","input":params})
    );
    let long = json!({"tool":"item/commandExecution/requestApproval","input":{
        "command":format!("echo \"{}\"", "你好".repeat(400)),"cwd":"/repo","reason":"look",
        "availableDecisions":["accept","cancel"],"threadId":"t"}});
    let listed = listed_detail(&long);
    assert!(
        listed.to_string().len() <= 1500,
        "{}",
        listed.to_string().len()
    );
    assert_eq!(listed["tool"], "item/commandExecution/requestApproval");
    let command = listed["input"]["command"].as_str().unwrap();
    assert!(command.starts_with("echo \"你好你好") && command.ends_with('…'));
    assert_eq!(listed["input"]["cwd"], "/repo");
    assert_eq!(listed["input"]["reason"], "look");
    assert!(listed["input"].get("threadId").is_none());
}

#[test]
fn phone_options_list_only_the_projects_still_there() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name).to_string_lossy().into_owned();
    let mut core = fixtures::core(dir.path());
    for name in ["a", "b", "c"] {
        std::fs::create_dir(dir.path().join(name)).unwrap();
    }
    fixtures::list_project(&mut core, &path("a"));
    fixtures::list_project(&mut core, &path("b"));
    fixtures::check_projects(&mut core, &[path("b")]);
    fixtures::load(
        &mut core,
        &[crate::agent_history::Session {
            provider: Provider::Codex,
            id: "s".into(),
            title: "s".into(),
            cwd: path("c"),
            source: None,
            source_raw: None,
            origin: crate::agent_history::Origin::AppServer,
            updated: std::time::SystemTime::UNIX_EPOCH,
        }],
    );
    let options = fixtures::phone_options(&mut core);
    let ids: Vec<_> = options.projects.iter().map(|row| row.id.clone()).collect();
    assert_eq!(ids, vec![path("a")]);
}

#[test]
fn phone_create_refuses_a_folder_outside_the_list() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name).to_string_lossy().into_owned();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().to_owned());
    for name in ["a", "c"] {
        std::fs::create_dir(dir.path().join(name)).unwrap();
    }
    fixtures::list_project(&mut core, &path("a"));
    let mut create = |id: &str, project: String| {
        let request = Change::Create {
            place: Default::default(),
            id: id.into(),
            epoch: core.remote_control_epoch.clone(),
            project,
            provider: "codex".into(),
            text: "hi".into(),
            permission: None,
            model: None,
            effort: None,
            attachments: Vec::new(),
            worktree: false,
        };
        core.phone_change("phone", request)
    };
    assert_eq!(create("one", path("c")).error(), "project_unavailable");
    assert!(create("two", path("a")).error().is_empty());
}

/// A Host with a git repository `repo` listed as a project, ready to launch Agents.
fn phone_worktree_core(dir: &std::path::Path) -> (HostCore, std::path::PathBuf) {
    let repo = super::worktrees::repository(dir);
    let mut core = fixtures::core(dir);
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.join("agent-home"));
    fixtures::list_project(&mut core, &repo.to_string_lossy());
    (core, repo)
}

fn phone_create(
    core: &mut HostCore,
    id: &str,
    project: &std::path::Path,
    worktree: bool,
) -> crate::remote::control::Answer {
    let request = Change::Create {
        place: Default::default(),
        id: id.into(),
        epoch: core.remote_control_epoch.clone(),
        project: project.to_string_lossy().into_owned(),
        provider: "codex".into(),
        text: "hi".into(),
        permission: None,
        model: None,
        effort: None,
        attachments: Vec::new(),
        worktree,
    };
    core.phone_change("phone", request)
}

fn phone_snapshot(core: &mut HostCore, reply: &crate::remote::control::Answer) -> pb::Snapshot {
    let session_id = fixtures::receipt(reply).session.unwrap().session_id;
    fixtures::conversation(core, "codex", &session_id).unwrap()
}

#[test]
fn phone_create_in_a_worktree_is_accepted_then_starts_in_it() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, repo) = phone_worktree_core(dir.path());
    let reply = phone_create(&mut core, "wt", &repo, true);
    assert_eq!(reply.result(), "accepted", "{reply}");
    assert!(core.take_agent_chat_jobs().is_empty());
    let snapshot = phone_snapshot(&mut core, &reply);
    assert_eq!(
        snapshot.worktree.unwrap().state(),
        pb::WorktreeState::Creating
    );
    let record = super::worktrees::create(&mut core);
    let jobs = core.take_agent_chat_jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].cwd(), std::path::Path::new(&record.path));
    let snapshot = phone_snapshot(&mut core, &reply);
    assert_eq!(
        snapshot.worktree,
        Some(pb::Worktree {
            state: pb::WorktreeState::Ready as i32,
            branch: Some(record.branch),
            path: Some(record.path),
            error: None,
        })
    );
    assert_eq!(fixtures::texts(&snapshot)[0], "hi");
}

#[test]
fn phone_create_refuses_a_worktree_outside_git() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, _) = phone_worktree_core(dir.path());
    let plain = dir.path().join("plain");
    std::fs::create_dir(&plain).unwrap();
    fixtures::list_project(&mut core, &plain.to_string_lossy());
    let before = core.agent_chat.sessions.len();
    let reply = phone_create(&mut core, "no", &plain, true);
    // Read but not carried out: a `Failure`, not a refusal of the request.
    assert_eq!(
        reply.0,
        crate::remote::control::Reply::Control(pb::ControlReply {
            kind: Some(pb::control_reply::Kind::Failure(failure(
                "not_a_git_repository",
                ""
            ))),
        })
    );
    assert_eq!(core.agent_chat.sessions.len(), before);
    assert!(
        phone_create(&mut core, "yes", &plain, false)
            .error()
            .is_empty()
    );
}

#[test]
fn phone_create_retry_does_not_make_a_second_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, repo) = phone_worktree_core(dir.path());
    let first = phone_create(&mut core, "again", &repo, true);
    let second = phone_create(&mut core, "again", &repo, true);
    assert_eq!(first, second);
    assert_eq!(core.take_worktree_jobs().len(), 1);
}

#[test]
fn a_failed_phone_worktree_shows_in_the_snapshot() {
    use crate::worktrees::git::CreateError;
    let dir = tempfile::tempdir().unwrap();
    let (mut core, repo) = phone_worktree_core(dir.path());
    let reply = phone_create(&mut core, "bad", &repo, true);
    let jobs = core.take_worktree_jobs();
    let crate::host_core::worktrees::WorktreeJob::Create {
        conversation,
        record,
    } = jobs[0].clone()
    else {
        panic!("{:?}", jobs[0])
    };
    core.input(Input::WorktreeCreated(
        conversation,
        record.id,
        Err(CreateError::Git("boom".into())),
    ));
    let worktree = phone_snapshot(&mut core, &reply).worktree.unwrap();
    assert_eq!(worktree.state(), pb::WorktreeState::Failed);
    assert_eq!(worktree.error, Some(failure("worktree_failed", "boom")));
    assert!(core.take_agent_chat_jobs().is_empty());
}

/// What became of the message `create` sent, as the phone reads it.
fn phone_message(
    core: &mut HostCore,
    reply: &crate::remote::control::Answer,
) -> pb::message_result::Input {
    let session_id = fixtures::receipt(reply).session.unwrap().session_id;
    let id = reply.message_id();
    let result = fixtures::message(core, "phone", "codex", &session_id, id).unwrap();
    result.message.unwrap()
}

#[test]
fn a_phone_message_waiting_for_its_worktree_stays_accepted_until_it_fails() {
    use crate::host_core::worktrees::WorktreeJob;
    use crate::worktrees::git::CreateError;
    let dir = tempfile::tempdir().unwrap();
    let (mut core, repo) = phone_worktree_core(dir.path());
    let reply = phone_create(&mut core, "bad", &repo, true);
    core.advance_queues();
    assert_eq!(
        phone_message(&mut core, &reply).status(),
        pb::InputStatus::Accepted
    );
    let (job, record) = super::worktrees::queued_record(&mut core);
    let WorktreeJob::Create { conversation, .. } = job else {
        panic!("{job:?}")
    };
    core.input(Input::WorktreeCreated(
        conversation,
        record.id,
        Err(CreateError::Git("boom".into())),
    ));
    let failed = failure("worktree_failed", "boom");
    let message = phone_message(&mut core, &reply);
    assert_eq!(message.status(), pb::InputStatus::Failed, "{message:?}");
    assert_eq!(message.error, Some(failed.clone()));
    let snapshot = phone_snapshot(&mut core, &reply);
    assert_eq!(
        snapshot.queue[0].status(),
        pb::InputStatus::Failed,
        "{snapshot:?}"
    );
    assert_eq!(snapshot.queue[0].error, Some(failed));
}

#[test]
fn a_phone_message_sent_in_its_new_worktree_follows_its_turn() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, repo) = phone_worktree_core(dir.path());
    let reply = phone_create(&mut core, "good", &repo, true);
    core.advance_queues();
    assert_eq!(
        phone_message(&mut core, &reply).status(),
        pb::InputStatus::Accepted
    );
    super::worktrees::create(&mut core);
    let jobs = core.take_agent_chat_jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(
        phone_message(&mut core, &reply).status(),
        pb::InputStatus::Accepted
    );
    core.input(Input::AgentEvent(
        crate::domain::ProviderEvent::TurnResult {
            context: jobs[0].context.clone(),
            provider: "codex",
            payload: json!({"method": "turn/completed", "params": {"turn":
            {"status": "completed", "error": null}}}),
        },
    ));
    assert_eq!(
        phone_message(&mut core, &reply).status(),
        pb::InputStatus::Completed
    );
}

#[test]
fn options_projects_say_which_are_git_repositories() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, repo) = phone_worktree_core(dir.path());
    let plain = dir.path().join("plain");
    std::fs::create_dir(&plain).unwrap();
    fixtures::list_project(&mut core, &plain.to_string_lossy());
    let options = fixtures::phone_options(&mut core);
    let git_of = |path: &std::path::Path| {
        options
            .projects
            .iter()
            .find(|row| row.id == path.to_string_lossy().as_ref())
            .map(|row| row.git)
    };
    assert_eq!(git_of(&repo), Some(true));
    assert_eq!(git_of(&plain), Some(false));
}

/// The reads answer in protobuf: states, capabilities and the queue as flags and enums. A
/// read naming a provider this Host does not know is `unsupported`, one naming none
/// `invalid_input`, and a review read of an earlier run `host_restarted`.
#[test]
fn phone_reads_the_snapshot_in_protobuf() {
    use crate::remote::control::Reply;
    let dir = tempfile::tempdir().unwrap();
    let (mut core, sid, _job) = running_claude(dir.path());
    phone(
        &mut core,
        json!({"type":"enqueue","id":"q","provider":"claude","session_id":sid,"text":"later"}),
    );
    let snapshot = fixtures::conversation(&mut core, "claude", &sid).unwrap();
    assert!(snapshot.states.unwrap().running);
    let capabilities = snapshot.capabilities.as_ref().unwrap();
    assert!(!capabilities.send && capabilities.enqueue);
    assert_eq!(
        fixtures::reason(capabilities, "send"),
        Some("session_running")
    );
    assert_eq!(snapshot.queue[0].status(), pb::InputStatus::Queued);
    assert_eq!(snapshot.queue[1].status(), pb::InputStatus::Accepted);
    let session = snapshot.session.as_ref().unwrap();
    assert_eq!(
        (session.kind(), session.status()),
        (pb::SessionKind::Owned, pb::SessionStatus::Running)
    );
    assert_eq!(snapshot.messages_source(), pb::MessagesSource::Snapshot);
    assert_eq!(snapshot.epoch, core.remote_control_epoch);

    let read = |provider: i32| pb::ControlRequest {
        kind: Some(pb::control_request::Kind::Conversation(pb::Conversation {
            provider,
            session_id: sid.clone(),
            since: None,
        })),
    };
    assert_eq!(Request::try_from(read(99)), Err("unsupported"));
    assert_eq!(Request::try_from(read(0)), Err("invalid_input"));
    let request = Request::try_from(read(pb::Provider::Claude as i32)).unwrap();
    assert!(matches!(
        core.control("phone", request),
        Reply::Control(pb::ControlReply {
            kind: Some(pb::control_reply::Kind::Conversation(_))
        })
    ));
    let earlier = Request::PendingDetail {
        epoch: "earlier".into(),
        provider: "claude".into(),
        session_id: sid,
        pending_id: "p".into(),
        offset: 0,
        review_token: None,
    };
    assert_eq!(
        core.control("phone", earlier),
        Reply::Refused("host_restarted".into())
    );
}

#[test]
fn the_phone_reads_each_agents_account_usage_from_the_shared_read() {
    use pb::control_reply::Kind;
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let ask = |core: &mut HostCore, refresh| match core
        .control("phone", Request::AccountUsage { refresh })
    {
        crate::remote::control::Reply::Control(pb::ControlReply {
            kind: Some(Kind::AccountUsage(result)),
        }) => result,
        other => panic!("not account usage: {other:?}"),
    };
    let state = |result: &pb::AccountUsageResult| -> Vec<i32> {
        result.agents.iter().map(|agent| agent.state).collect()
    };
    let loading = pb::AccountUsageState::Loading as i32;
    let first = ask(&mut core, false);
    assert_eq!(state(&first), [loading, loading, loading]);
    assert_eq!(first.poll_after_ms, 1_500, "asked again for the outcome");
    assert_eq!(
        core.account_usage.take_reads(),
        [Provider::Codex, Provider::Claude, Provider::Antigravity]
    );
    let now = std::time::SystemTime::now();
    let answer = json!({"rateLimits": {
        "limitId": "codex", "planType": "plus",
        "primary": {"usedPercent": 2, "windowDurationMins": 300, "resetsAt": 5}
    }});
    core.input(Input::AccountUsageRead(
        Provider::Codex,
        crate::account_usage::from_codex(&answer, now),
    ));
    core.input(Input::AccountUsageRead(
        Provider::Claude,
        Err("Claude Code: not logged in".into()),
    ));
    core.input(Input::AccountUsageRead(
        Provider::Antigravity,
        crate::account_usage::from_antigravity(
            &json!({"quota":{"gemini-weekly":{"remaining_fraction":0.75}}}),
            now,
        ),
    ));
    let read = ask(&mut core, false);
    let agy = &read.agents[2];
    assert_eq!(agy.provider, pb::Provider::Antigravity as i32);
    assert_eq!(agy.state, pb::AccountUsageState::Ready as i32);
    let window = &agy.usage.as_ref().unwrap().windows[0];
    assert_eq!(
        (window.scope.as_str(), window.used_percent),
        ("Gemini", 25.0)
    );
    assert_eq!(read.poll_after_ms, 0);
    assert!(
        core.account_usage.take_reads().is_empty(),
        "fresh: not read again"
    );
    let codex = &read.agents[0];
    assert_eq!(codex.provider, pb::Provider::Codex as i32);
    assert_eq!(codex.state, pb::AccountUsageState::Ready as i32);
    let usage = codex.usage.as_ref().unwrap();
    assert_eq!((usage.plan.as_str(), usage.plan_limits), ("plus", true));
    assert_eq!(usage.windows[0].used_percent, 2.);
    assert_eq!(usage.windows[0].kind, pb::UsageWindowKind::FiveHour as i32);
    let claude = &read.agents[1];
    assert_eq!(claude.state, pb::AccountUsageState::Failed as i32);
    assert_eq!(
        claude.error.as_ref().map(|e| e.code.as_str()),
        Some("account_usage_unavailable")
    );
    let refreshed = ask(&mut core, true);
    assert_eq!(state(&refreshed), [loading, loading, loading]);
    assert!(
        refreshed.agents[0].usage.is_some(),
        "the last usage shows while it is read again"
    );
}
