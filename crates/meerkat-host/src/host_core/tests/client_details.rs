//! Conversation detail, deferred Forks, attention, input lookup and fresh steering through
//! the dispatcher: each answered with its typed reply, valid on the wire, under the same Host
//! rules the desktop's commands and the phone's changes follow.

use super::fixtures::*;
use super::*;
use crate::application::ConnectionId;
use meerkat_protocol::view::{
    ClientOperation as O, ClientReplyPayload as R, DeferredForkState, InputState,
    ObservationOperation as Ob, Provider as WireProvider, SessionAddress, SessionOperation,
    SubmitMode,
};
use serde_json::json;

/// A listed Claude history session `s` of two turns, not running.
fn history(dir: &Path) -> HostCore {
    super::control::two_turn_state(dir)
}

fn intent(payload: R) -> meerkat_protocol::view::DeferredForkIntent {
    match payload {
        R::DeferredFork(intent) => *intent,
        other => panic!("not a deferred fork: {other:?}"),
    }
}

#[test]
fn deferred_fork_is_ready_and_committed_once_by_its_principal() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = history(dir.path());
    let a = connect(&mut core);
    let phone = phone_device(&mut core, "phone-1");
    let source = SessionAddress::new(WireProvider::Claude, "s").unwrap();
    let defer = Ob::DeferFork {
        session: source.clone(),
        through: Some("a1".into()),
    };
    let made = intent(ask(&mut core, a, "f1", O::Observe(defer)));
    assert_eq!(made.id, "f1");
    assert_eq!(made.state, DeferredForkState::Ready, "nothing runs in it");
    assert!(
        core.agent_chat.sessions.is_empty(),
        "readiness alone runs nothing"
    );
    // Another principal does not see it.
    let read = |id: &str| {
        O::Observe(Ob::ReadDeferredFork {
            intent_id: id.into(),
        })
    };
    assert_eq!(
        failure(&ask(&mut core, phone, "r", read("f1"))),
        "not_found"
    );
    let commit = |revision| {
        O::Observe(Ob::CommitDeferredFork {
            intent_id: "f1".into(),
            expected_revision: revision,
            input: submitted("branch"),
        })
    };
    assert_eq!(
        failure(&ask(&mut core, a, "stale", commit(made.revision + 1))),
        "revision_conflict"
    );
    let done = intent(ask(&mut core, a, "c1", commit(made.revision)));
    assert_eq!(done.state, DeferredForkState::Consumed);
    let result = done.result_session.clone().unwrap();
    assert_ne!(result, source);
    assert_eq!(core.agent_chat.sessions.len(), 1, "one Fork");
    // Consumed: a second commit, even against the new revision, forks nothing more.
    assert_eq!(
        failure(&ask(&mut core, a, "c2", commit(done.revision))),
        "not_ready"
    );
    assert_eq!(core.agent_chat.sessions.len(), 1);
    assert_eq!(intent(ask(&mut core, a, "r2", read("f1"))), done);
}

#[test]
fn deferred_fork_waits_for_a_running_turn_and_cancels() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, _job) = fixtures::running(dir.path(), crate::runtime::Provider::Claude);
    let a = connect(&mut core);
    let session = owned(&core, index);
    let made = intent(ask(
        &mut core,
        a,
        "f1",
        O::Observe(Ob::DeferFork {
            session,
            through: None,
        }),
    ));
    assert_eq!(made.state, DeferredForkState::Waiting);
    let commit = O::Observe(Ob::CommitDeferredFork {
        intent_id: "f1".into(),
        expected_revision: made.revision,
        input: submitted("later"),
    });
    assert_eq!(failure(&ask(&mut core, a, "c", commit)), "not_ready");
    let cancelled = intent(ask(
        &mut core,
        a,
        "x",
        O::Observe(Ob::CancelDeferredFork {
            intent_id: "f1".into(),
            expected_revision: made.revision,
        }),
    ));
    assert_eq!(cancelled.state, DeferredForkState::Cancelled);
    assert_eq!(core.agent_chat.sessions.len(), 1, "no Fork was made");
}

#[test]
fn attention_pages_and_acknowledges_explicit_ids() {
    use crate::attention::{Kind, Location};
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let now = std::time::SystemTime::now();
    for id in ["s1", "s2", "s3"] {
        core.attention.raise(
            (crate::runtime::Provider::Claude, id.into()),
            Kind::TurnDone,
            format!("{id} done"),
            "/tmp".into(),
            Location::Unknown,
            now,
        );
    }
    let a = connect(&mut core);
    let read = |cursor, include_handled| {
        O::Observe(Ob::ReadAttention {
            source_filter: Default::default(),
            cursor,
            limit: 2,
            include_handled,
        })
    };
    let page = |payload| match payload {
        R::Attention(page) => *page,
        other => panic!("not attention: {other:?}"),
    };
    let first = page(ask(&mut core, a, "p1", read(None, false)));
    assert_eq!(first.notices.len(), 2);
    let rest = page(ask(
        &mut core,
        a,
        "p2",
        read(first.next_cursor.clone(), false),
    ));
    assert_eq!(rest.notices.len(), 1);
    assert_eq!(rest.next_cursor, None);
    let mobile = core.mobile_attention();
    assert_eq!(mobile.notices.len(), 3);
    assert_eq!(mobile.notices[0].summary, first.notices[0].summary);
    assert_eq!(mobile.notices[0].id, first.notices[0].id);
    let target = first.notices[0].id.clone();
    let ack = |revision| {
        O::Observe(Ob::AcknowledgeAttention {
            source_filter: Default::default(),
            expected_revision: revision,
            ids: vec![target.clone()],
        })
    };
    assert_eq!(
        failure(&ask(&mut core, a, "stale", ack(first.revision + 1))),
        "revision_conflict"
    );
    let after = page(ask(&mut core, a, "ack", ack(first.revision)));
    assert_ne!(after.revision, first.revision);
    assert_eq!(core.attention.pending(), 2, "only the one named");
    let open = page(ask(&mut core, a, "p3", read(None, false)));
    assert!(open.notices.iter().all(|n| n.id != target && !n.handled));
    assert!(
        core.mobile_attention()
            .notices
            .iter()
            .any(|n| n.id == target && n.handled)
    );
    let all = page(ask(&mut core, a, "p4", read(None, true)));
    assert!(all.notices.iter().any(|n| n.id == target && n.handled));
}

#[test]
fn input_lookup_is_the_principals_own_and_missing_is_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, _job) = fixtures::running(dir.path(), crate::runtime::Provider::Claude);
    let a = connect(&mut core);
    let phone = phone_device(&mut core, "phone-1");
    let session = owned(&core, index);
    let enqueue = O::SubmitInput {
        session: session.clone(),
        text: "later".into(),
        attachments: Vec::new(),
        mode: SubmitMode::Enqueue,
    };
    assert!(matches!(ask(&mut core, a, "q1", enqueue), R::Input(_)));
    let lookup = |session, id: &str| {
        O::Sessions(SessionOperation::ReadInput {
            session,
            input_id: id.into(),
        })
    };
    // Without the session: a lost reply leaves the caller only its request ID.
    match ask(&mut core, a, "l1", lookup(None, "q1")) {
        R::Input(record) => {
            assert_eq!(record.status, InputState::Queued);
            assert_eq!(record.context.session, session);
        }
        other => panic!("not an input: {other:?}"),
    }
    assert!(matches!(
        ask(
            &mut core,
            a,
            "l2",
            lookup(Some(session.clone()), "local:q1")
        ),
        R::Input(_)
    ));
    // Another principal's input, or none at all, is not known: never proof it was not sent.
    assert_eq!(
        failure(&ask(&mut core, phone, "l3", lookup(None, "q1"))),
        "outcome_unknown"
    );
    assert_eq!(
        failure(&ask(&mut core, a, "l4", lookup(None, "missing"))),
        "outcome_unknown"
    );
}

#[test]
fn fresh_steer_goes_into_the_running_turn_under_its_own_id() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, mut job) =
        fixtures::running(dir.path(), crate::runtime::Provider::Claude);
    while job.commands.try_recv().is_ok() {}
    let a = connect(&mut core);
    let session = owned(&core, index);
    let steer = O::SubmitInput {
        session: session.clone(),
        text: "and also".into(),
        attachments: Vec::new(),
        mode: SubmitMode::Steer,
    };
    match ask(&mut core, a, "s1", steer.clone()) {
        R::Input(record) => {
            assert_eq!(record.id, "local:s1");
            assert_eq!(record.status, InputState::Accepted);
            assert_eq!(record.queue_id, None);
        }
        other => panic!("not an input: {other:?}"),
    }
    assert!(
        core.agent_chat.sessions[index].queue.is_empty(),
        "nothing left waiting"
    );
    assert!(matches!(
        job.commands.try_recv(),
        Ok(crate::agent_chat::Command::Steer { .. })
    ));
    // A retry is the same request: nothing is steered twice.
    assert!(matches!(ask(&mut core, a, "s1", steer), R::Input(_)));
    assert!(job.commands.try_recv().is_err());
}

#[test]
fn fresh_steer_without_a_turn_sends() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = history(dir.path());
    let a = connect(&mut core);
    let steer = O::SubmitInput {
        session: SessionAddress::new(WireProvider::Claude, "s").unwrap(),
        text: "hello".into(),
        attachments: Vec::new(),
        mode: SubmitMode::Steer,
    };
    match ask(&mut core, a, "s1", steer) {
        R::Input(record) => assert_eq!(record.status, InputState::Accepted),
        other => panic!("not an input: {other:?}"),
    }
    assert_eq!(
        core.agent_chat.sessions.len(),
        1,
        "sending joined the session"
    );
}

/// The resumed history session `s`, its four messages read.
fn resumed(core: &mut HostCore, a: ConnectionId) -> SessionAddress {
    let session = SessionAddress::new(WireProvider::Claude, "s").unwrap();
    assert!(matches!(
        ask(
            core,
            a,
            "resume",
            O::Sessions(SessionOperation::Resume {
                session,
                input: None,
            })
        ),
        R::SessionOpened(_)
    ));
    fixtures::run_conversation_reads(core);
    assert_eq!(core.agent_chat.sessions[0].transcript.messages.len(), 4);
    owned(core, 0)
}

#[test]
fn conversation_pages_count_messages_from_the_end() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = history(dir.path());
    let a = connect(&mut core);
    let session = resumed(&mut core, a);
    let read = |before| O::ReadConversation {
        session: session.clone(),
        before,
        limit: 3,
    };
    let page = |payload| match payload {
        R::Conversation(detail) => *detail,
        other => panic!("not a conversation: {other:?}"),
    };
    let last = page(ask(&mut core, a, "c1", read(None)));
    assert_eq!(last.session, session);
    let texts: Vec<_> = last.transcript.messages.iter().map(|m| &m.text).collect();
    assert_eq!(texts, ["one", "second", "two"]);
    assert_eq!(last.transcript.start, 1);
    assert_eq!(last.transcript.previous_before, Some(1));
    let first = page(ask(&mut core, a, "c2", read(Some(1))));
    assert_eq!(first.transcript.messages.len(), 1);
    assert_eq!(first.transcript.messages[0].text, "first");
    assert_eq!(first.transcript.previous_before, None);
    assert_eq!(first.revision, last.revision, "nothing changed");
    // A session the Host neither holds nor lists is not found; a listed one it has not
    // opened is read off its thread (see `client_deferred`).
    let other = SessionAddress::new(WireProvider::Claude, "elsewhere").unwrap();
    assert_eq!(
        failure(&ask(
            &mut core,
            a,
            "c3",
            O::ReadConversation {
                session: other,
                before: None,
                limit: 3,
            }
        )),
        "not_found"
    );
}

#[test]
fn images_are_read_whole_by_their_reference() {
    use meerkat_presentation::images::{Image, ImageData};
    let dir = tempfile::tempdir().unwrap();
    let mut core = history(dir.path());
    let a = connect(&mut core);
    let session = resumed(&mut core, a);
    let bytes: std::sync::Arc<[u8]> = vec![1u8, 2, 3].into();
    let image = Image {
        id: "img1".into(),
        data: Some(ImageData {
            media_type: "image/png",
            bytes: bytes.clone(),
            width: 2,
            height: 3,
        }),
    };
    let messages = &mut core.agent_chat.sessions[0].transcript.messages;
    std::sync::Arc::make_mut(&mut messages[0])
        .images
        .push(image);
    let read = |id: &str| O::ReadImage {
        session: session.clone(),
        image_id: id.into(),
    };
    match ask(&mut core, a, "i1", read("img1")) {
        R::Image(payload) => {
            assert_eq!(payload.data, &bytes[..]);
            assert_eq!(payload.image.metadata.unwrap().width, 2);
        }
        other => panic!("not an image: {other:?}"),
    }
    assert_eq!(failure(&ask(&mut core, a, "i2", read("none"))), "not_found");
}

#[test]
fn tool_output_the_host_never_kept_is_not_found() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = history(dir.path());
    let a = connect(&mut core);
    let session = resumed(&mut core, a);
    let read = O::ReadToolOutput {
        session,
        tool_id: "t1".into(),
        cursor: None,
        max_bytes: 1024,
    };
    assert_eq!(failure(&ask(&mut core, a, "t", read)), "not_found");
}

/// A running Claude conversation waiting on one `Bash` approval of `command`.
fn waiting_approval(
    dir: &Path,
    command: &str,
) -> (
    HostCore,
    SessionAddress,
    String,
    Vec<crate::agent_chat::Job>,
) {
    use crate::adapters::claude::ClaudeEventMapper;
    use crate::domain::AttemptContext;
    use claude_code_sdk::{ApprovalToken, Event};
    let mut core = fixtures::core(dir);
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.into());
    core.agent_chat.new_session(
        crate::runtime::Provider::Claude,
        dir.to_string_lossy().into(),
    );
    let a = connect(&mut core);
    let session = owned(&core, 0);
    let send = O::SubmitInput {
        session: session.clone(),
        text: "hello".into(),
        attachments: Vec::new(),
        mode: SubmitMode::Send,
    };
    assert!(matches!(ask(&mut core, a, "send", send), R::Input(_)));
    let jobs = core.take_agent_chat_jobs();
    let mut mapper = ClaudeEventMapper::new(AttemptContext {
        session_id: "0".into(),
        attempt: 1,
    });
    core.input(Input::AgentEvent(mapper.map(Event::Approval {
        token: ApprovalToken {
            request_id: "req".into(),
            generation: 1,
        },
        request: json!({"tool_name":"Bash","input":{"command":command}}),
    })));
    let detail = match ask(
        &mut core,
        a,
        "read",
        O::ReadConversation {
            session: session.clone(),
            before: None,
            limit: 10,
        },
    ) {
        R::Conversation(detail) => *detail,
        other => panic!("not a conversation: {other:?}"),
    };
    assert_eq!(detail.pending.len(), 1);
    let pending = detail.pending[0].clone();
    assert!(pending.choices.iter().any(|c| c.id == "approve"));
    (core, session, pending.id, jobs)
}

#[test]
fn pending_detail_is_read_in_chunks_and_reviewed_at_its_end() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, session, pending, _jobs) = waiting_approval(dir.path(), &"x".repeat(3000));
    let a = connect(&mut core);
    let mut cursor = None;
    let mut json = String::new();
    let token = loop {
        let read = O::ReadPendingDetail {
            session: session.clone(),
            pending_id: pending.clone(),
            cursor: cursor.clone(),
            max_bytes: 1024,
        };
        let page = match ask(&mut core, a, "d", read) {
            R::PendingDetail(page) => *page,
            other => panic!("not a pending detail: {other:?}"),
        };
        assert!(page.json_chunk.len() <= 1024);
        json.push_str(&page.json_chunk);
        match page.next_cursor {
            Some(next) => {
                assert_eq!(page.review_token, None);
                cursor = Some(next);
            }
            None => break page.review_token.unwrap(),
        }
    };
    let detail: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert!(detail["content"].as_str().unwrap().contains("xxx"));
    let approve = O::RespondChoice {
        session: session.clone(),
        pending_id: pending.clone(),
        choice_id: "approve".into(),
        review_token: Some(token),
        feedback: None,
    };
    let approved = ask(&mut core, a, "ok", approve);
    assert!(!matches!(approved, R::Failure(_)), "{approved:?}");
    assert!(core.agent_chat.sessions[0].approvals.is_empty());
}

#[test]
fn answers_go_only_to_questions() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, session, pending, _jobs) = waiting_approval(dir.path(), "pwd");
    let a = connect(&mut core);
    let answer = |pending_id: &str| O::RespondAnswers {
        session: session.clone(),
        pending_id: pending_id.into(),
        answers: vec![meerkat_protocol::view::QuestionAnswer {
            index: 0,
            answers: vec!["yes".into()],
        }],
    };
    assert_eq!(
        failure(&ask(&mut core, a, "a1", answer(&pending))),
        "not_a_question"
    );
    assert_eq!(
        core.agent_chat.sessions[0].approvals.len(),
        1,
        "still waits"
    );
    assert_eq!(
        failure(&ask(&mut core, a, "a2", answer("gone"))),
        "stale_pending"
    );
}

#[test]
fn mobile_attention_uses_the_catalog_session_id_after_native_binding() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, _job) = fixtures::running(dir.path(), crate::runtime::Provider::Codex);
    core.agent_chat.sessions[index].native_id = Some("native-session".into());
    core.attention.raise(
        (crate::runtime::Provider::Codex, "native-session".into()),
        crate::attention::Kind::TurnDone,
        "done".into(),
        "/tmp".into(),
        crate::attention::Location::Unknown,
        std::time::SystemTime::now(),
    );
    assert_eq!(
        core.mobile_attention().notices[0]
            .session
            .as_ref()
            .unwrap()
            .session_id,
        core.control_id(index)
    );
}

/// The question Claude Code 2.1.317 asked with `AskUserQuestion`: its `can_use_tool`
/// request, as the design records it.
fn claude_color() -> serde_json::Value {
    json!({"subtype":"can_use_tool","tool_name":"AskUserQuestion","display_name":"AskUserQuestion",
        "input":{"questions":[{"question":"Which color do you prefer?","header":"Color",
            "options":[{"label":"Red","description":"Choose red"},{"label":"Blue","description":"Choose blue"}],
            "multiSelect":false}]},
        "tool_use_id":"toolu_01SmPYj1ZywS86yktt8x36uR","requires_user_interaction":true})
}

/// The question Codex 0.166.0 asked with `item/tool/requestUserInput`: its params, as the
/// design records them.
fn codex_color() -> serde_json::Value {
    json!({"threadId":"t-1","turnId":"turn-1","itemId":"call_5a0fcc2a86044770b7cb522ee54701b5",
        "questions":[{"id":"preferred_color","header":"Color","question":"Which color do you prefer?",
            "isOther":true,"isSecret":false,
            "options":[{"label":"Red","description":"Choose Red."},{"label":"Blue","description":"Choose Blue."}]}],
        "isBlocking":true})
}

/// Codex's request method for questions.
const USER_INPUT: &str = "item/tool/requestUserInput";

/// Conversation `index`'s Claude asks `request` (its `can_use_tool` request) as native
/// request `native`: the Host's id of it, and the event by which Claude withdraws it.
fn claude_asks(
    core: &mut HostCore,
    index: usize,
    native: u64,
    request: serde_json::Value,
) -> (crate::domain::ApprovalId, Input) {
    use claude_code_sdk::{ApprovalToken, Event};
    let context = core.agent_chat.sessions[index].context.clone();
    let mut mapper = crate::adapters::claude::ClaudeEventMapper::new(context);
    let token = ApprovalToken {
        request_id: format!("r-{native}"),
        generation: 1,
    };
    let asked = mapper.map(Event::Approval {
        token: token.clone(),
        request,
    });
    let withdrawn = mapper.map(Event::ApprovalCancelled { token });
    let crate::domain::ProviderEvent::ApprovalRequested { id, .. } = &asked else {
        panic!("not asked: {asked:?}")
    };
    let id = id.clone();
    core.input(Input::AgentEvent(asked));
    (id, Input::AgentEvent(withdrawn))
}

/// Conversation `index`'s Codex sends request `method` with `params` as native request
/// `native`: the Host's id of it, and the event by which Codex withdraws it.
fn codex_asks(
    core: &mut HostCore,
    index: usize,
    native: u64,
    method: &str,
    params: serde_json::Value,
) -> (crate::domain::ApprovalId, Input) {
    use codex_app_server::{ApprovalToken, Event, RequestId};
    let context = core.agent_chat.sessions[index].context.clone();
    let mut mapper = crate::adapters::codex::CodexEventMapper::new(context);
    let token = ApprovalToken {
        request_id: RequestId::Number(native as i64),
        generation: 1,
        sequence: native,
    };
    let asked = mapper.map(Event::Approval {
        token: token.clone(),
        method: method.into(),
        request: params,
    });
    let withdrawn = mapper.map(Event::ApprovalCancelled { token });
    let crate::domain::ProviderEvent::ApprovalRequested { id, .. } = &asked else {
        panic!("not asked: {asked:?}")
    };
    let id = id.clone();
    core.input(Input::AgentEvent(asked));
    (id, Input::AgentEvent(withdrawn))
}

/// Conversation `index`'s worker reports native session `native`, as it does once
/// connected: what it waits for is then listed.
fn bind(core: &mut HostCore, index: usize, native: &str) {
    let context = core.agent_chat.sessions[index].context.clone();
    core.input(Input::AgentUpdate(crate::agent_chat::Update::Bound {
        context,
        native_id: native.into(),
        daemon: false,
    }));
}

/// The answers handed to `job`'s worker since the last call, by the pending they answer.
fn answers_sent(
    job: &mut crate::agent_chat::Job,
) -> Vec<(crate::domain::ApprovalId, crate::agent_chat::Answers)> {
    std::iter::from_fn(|| job.commands.try_recv().ok())
        .filter_map(|command| match command {
            crate::agent_chat::Command::Answer(id, answers) => Some((id, answers)),
            _ => None,
        })
        .collect()
}

/// `answers` as the Host sends them: each question's key with its answers.
fn sent(answers: &[(&str, &[&str])]) -> crate::agent_chat::Answers {
    answers
        .iter()
        .map(|(key, texts)| {
            (
                (*key).to_owned(),
                texts.iter().map(|text| (*text).to_owned()).collect(),
            )
        })
        .collect()
}

/// The answers to pending `pending_id` of `session`, by question index.
fn answer_op(session: &SessionAddress, pending_id: &str, answers: &[(u32, &[&str])]) -> O {
    O::RespondAnswers {
        session: session.clone(),
        pending_id: pending_id.into(),
        answers: answers
            .iter()
            .map(|(index, texts)| meerkat_protocol::view::QuestionAnswer {
                index: *index,
                answers: texts.iter().map(|text| (*text).to_owned()).collect(),
            })
            .collect(),
    }
}

/// The pending requests of `session` that connection `c` reads.
fn pendings(
    core: &mut HostCore,
    c: ConnectionId,
    session: &SessionAddress,
) -> Vec<meerkat_protocol::view::PendingRequest> {
    let read = O::ReadConversation {
        session: session.clone(),
        before: None,
        limit: 10,
    };
    match ask(core, c, "read", read) {
        R::Conversation(detail) => detail.pending,
        other => panic!("not a conversation: {other:?}"),
    }
}

fn option(label: &str, description: &str) -> meerkat_protocol::view::QuestionOption {
    meerkat_protocol::view::QuestionOption {
        label: label.into(),
        description: description.into(),
    }
}

#[test]
fn a_claude_question_is_answered_by_text() {
    use meerkat_protocol::view::{PendingKind, PendingQuestion};
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, mut job) =
        fixtures::running(dir.path(), crate::runtime::Provider::Claude);
    bind(&mut core, index, "c-1");
    let (id, _) = claude_asks(&mut core, index, 1, claude_color());
    assert_eq!(core.attention.pending(), 1, "the question is listed");
    let a = connect(&mut core);
    let session = owned(&core, index);
    let pending = pendings(&mut core, a, &session).remove(0);
    assert_eq!(pending.kind, PendingKind::Question);
    assert!(pending.choices.is_empty(), "{:?}", pending.choices);
    assert_eq!(pending.unavailable_reason, None);
    assert_eq!(
        pending.questions,
        [PendingQuestion {
            header: "Color".into(),
            question: "Which color do you prefer?".into(),
            options: vec![option("Red", "Choose red"), option("Blue", "Choose blue")],
            multi_select: false,
            other: true,
            secret: false,
        }]
    );
    let answer = answer_op(&session, &pending.id, &[(0, &["Blue"])]);
    let answered = ask(&mut core, a, "answer", answer.clone());
    assert!(matches!(answered, R::Acknowledged(_)), "{answered:?}");
    assert_eq!(
        answers_sent(&mut job),
        [(id, sent(&[("Which color do you prefer?", &["Blue"])]))]
    );
    assert!(core.agent_chat.sessions[index].approvals.is_empty());
    assert!(pendings(&mut core, a, &session).is_empty());
    assert_eq!(core.attention.pending(), 0, "nothing waits");
    // A retry of the same request is the same answer: nothing goes twice.
    let again = ask(&mut core, a, "answer", answer);
    assert!(matches!(again, R::Acknowledged(_)), "{again:?}");
    assert!(answers_sent(&mut job).is_empty());
}

#[test]
fn a_codex_question_is_answered_by_id() {
    use meerkat_protocol::view::{PendingKind, PendingQuestion};
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, mut job) = fixtures::running(dir.path(), crate::runtime::Provider::Codex);
    bind(&mut core, index, "t-1");
    let (id, _) = codex_asks(&mut core, index, 0, USER_INPUT, codex_color());
    assert_eq!(core.attention.pending(), 1, "the question is listed");
    let a = connect(&mut core);
    let session = owned(&core, index);
    let pending = pendings(&mut core, a, &session).remove(0);
    assert_eq!(pending.kind, PendingKind::Question);
    assert!(pending.choices.is_empty(), "{:?}", pending.choices);
    assert_eq!(pending.unavailable_reason, None);
    assert_eq!(
        pending.questions,
        [PendingQuestion {
            header: "Color".into(),
            question: "Which color do you prefer?".into(),
            options: vec![option("Red", "Choose Red."), option("Blue", "Choose Blue.")],
            multi_select: false,
            other: true,
            secret: false,
        }]
    );
    let answer = answer_op(&session, &pending.id, &[(0, &["Blue"])]);
    let answered = ask(&mut core, a, "answer", answer);
    assert!(matches!(answered, R::Acknowledged(_)), "{answered:?}");
    assert_eq!(
        answers_sent(&mut job),
        [(id, sent(&[("preferred_color", &["Blue"])]))]
    );
    assert!(core.agent_chat.sessions[index].approvals.is_empty());
    assert_eq!(core.attention.pending(), 0, "nothing waits");
}

#[test]
fn answers_are_checked_against_the_questions() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, mut job) =
        fixtures::running(dir.path(), crate::runtime::Provider::Claude);
    let two = json!({"tool_name":"AskUserQuestion","input":{"questions":[
        {"question":"Which color do you prefer?","header":"Color","multiSelect":false,
            "options":[{"label":"Red","description":""},{"label":"Blue","description":""}]},
        {"question":"Which sizes?","header":"Size","multiSelect":true,
            "options":[{"label":"S","description":""},{"label":"M","description":""},{"label":"L","description":""}]}]}});
    let (id, _) = claude_asks(&mut core, index, 1, two);
    let a = connect(&mut core);
    let session = owned(&core, index);
    let pending = pendings(&mut core, a, &session).remove(0);
    assert!(pending.questions[1].multi_select && pending.questions[1].other);
    let long = "x".repeat(16385);
    let refused: [&[(u32, &[&str])]; 9] = [
        // None at all.
        &[],
        // A question unanswered.
        &[(0, &["Blue"])],
        // Two answers to a single choice.
        &[(0, &["Red", "Blue"]), (1, &["S"])],
        // No question there.
        &[(0, &["Blue"]), (2, &["S"])],
        // One question twice.
        &[(0, &["Blue"]), (0, &["Red"])],
        &[(0, &["Blue"]), (1, &["S"]), (1, &["M"])],
        // An empty answer, a blank one, one too long.
        &[(0, &["Blue"]), (1, &[])],
        &[(0, &["  "]), (1, &["S"])],
        &[(0, &[long.as_str()]), (1, &["S"])],
    ];
    for (n, answers) in refused.into_iter().enumerate() {
        let answer = answer_op(&session, &pending.id, answers);
        let reply = ask(&mut core, a, &format!("bad-{n}"), answer);
        assert_eq!(failure(&reply), "invalid_input", "{answers:?}");
    }
    assert!(answers_sent(&mut job).is_empty(), "nothing went");
    assert_eq!(core.agent_chat.sessions[index].approvals.len(), 1);
    // In any order; Claude takes words of the user's own for any question.
    let answer = answer_op(&session, &pending.id, &[(1, &["S", "L"]), (0, &["Green"])]);
    assert!(matches!(
        ask(&mut core, a, "ok", answer),
        R::Acknowledged(_)
    ));
    assert_eq!(
        answers_sent(&mut job),
        [(
            id,
            sent(&[
                ("Which color do you prefer?", &["Green"]),
                ("Which sizes?", &["S", "L"])
            ])
        )]
    );

    // Codex takes words of the user's own only where it says so, or where it lists no
    // option; it asks for one answer each.
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, mut job) = fixtures::running(dir.path(), crate::runtime::Provider::Codex);
    let params = json!({"threadId":"t-1","turnId":"turn-1","itemId":"i","isBlocking":true,"questions":[
        {"id":"color","header":"Color","question":"Which color?","isOther":false,"isSecret":false,
            "options":[{"label":"Red","description":""},{"label":"Blue","description":""}]},
        {"id":"name","header":"Name","question":"What name?","isOther":false,"isSecret":false,"options":null}]});
    let (id, _) = codex_asks(&mut core, index, 0, USER_INPUT, params);
    let a = connect(&mut core);
    let session = owned(&core, index);
    let pending = pendings(&mut core, a, &session).remove(0);
    let other: Vec<_> = pending.questions.iter().map(|q| q.other).collect();
    assert_eq!(other, [false, true]);
    assert!(pending.questions.iter().all(|q| !q.multi_select));
    let refused: [&[(u32, &[&str])]; 2] = [
        &[(0, &["Green"]), (1, &["Ann"])],
        &[(0, &["Blue", "Red"]), (1, &["Ann"])],
    ];
    for (n, answers) in refused.into_iter().enumerate() {
        let answer = answer_op(&session, &pending.id, answers);
        let reply = ask(&mut core, a, &format!("bad-{n}"), answer);
        assert_eq!(failure(&reply), "invalid_input", "{answers:?}");
    }
    assert!(answers_sent(&mut job).is_empty(), "nothing went");
    let answer = answer_op(&session, &pending.id, &[(0, &["Blue"]), (1, &["Ann"])]);
    assert!(matches!(
        ask(&mut core, a, "ok", answer),
        R::Acknowledged(_)
    ));
    assert_eq!(
        answers_sent(&mut job),
        [(id, sent(&[("color", &["Blue"]), ("name", &["Ann"])]))]
    );
}

#[test]
fn an_answer_goes_only_to_the_pending_it_names() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, mut job) =
        fixtures::running(dir.path(), crate::runtime::Provider::Claude);
    bind(&mut core, index, "c-1");
    let (color, _) = claude_asks(&mut core, index, 1, claude_color());
    let bash = json!({"tool_name":"Bash","input":{"command":"ls"}});
    let (bash, _) = claude_asks(&mut core, index, 2, bash);
    let size = json!({"tool_name":"AskUserQuestion","input":{"questions":[
        {"question":"Which size?","header":"Size","multiSelect":false,
            "options":[{"label":"S","description":""},{"label":"M","description":""}]}]}});
    let (size, _) = claude_asks(&mut core, index, 3, size);
    let a = connect(&mut core);
    let session = owned(&core, index);
    let key = |core: &HostCore, id| core.pending_key(index, id);
    // The approval takes no answers.
    let answer = answer_op(&session, &key(&core, &bash), &[(0, &["M"])]);
    assert_eq!(
        failure(&ask(&mut core, a, "bash", answer)),
        "not_a_question"
    );
    // The later question, answered: the other question and the approval still wait.
    let answer = answer_op(&session, &key(&core, &size), &[(0, &["M"])]);
    assert!(matches!(
        ask(&mut core, a, "size", answer),
        R::Acknowledged(_)
    ));
    assert_eq!(
        answers_sent(&mut job),
        [(size.clone(), sent(&[("Which size?", &["M"])]))]
    );
    let waiting: Vec<_> = core.agent_chat.sessions[index]
        .approvals
        .iter()
        .map(|(id, _)| id.clone())
        .collect();
    assert_eq!(waiting, [color.clone(), bash.clone()]);
    assert_eq!(core.attention.pending(), 1, "it still waits");
    let shown: Vec<_> = pendings(&mut core, a, &session)
        .into_iter()
        .map(|p| p.id)
        .collect();
    assert_eq!(shown, [key(&core, &color), key(&core, &bash)]);
    // The first, by its own questions.
    let answer = answer_op(&session, &key(&core, &color), &[(0, &["Red"])]);
    assert!(matches!(
        ask(&mut core, a, "color", answer),
        R::Acknowledged(_)
    ));
    assert_eq!(
        answers_sent(&mut job),
        [(color, sent(&[("Which color do you prefer?", &["Red"])]))]
    );
    let waiting: Vec<_> = core.agent_chat.sessions[index]
        .approvals
        .iter()
        .map(|(id, _)| id.clone())
        .collect();
    assert_eq!(waiting, [bash]);
}

#[test]
fn a_withdrawn_question_takes_no_answer_and_nothing_reaches_the_agent() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, mut job) = fixtures::running(dir.path(), crate::runtime::Provider::Codex);
    bind(&mut core, index, "t-1");
    let a = connect(&mut core);
    let session = owned(&core, index);
    // Withdrawn before the answer: the answer is stale, and nothing is sent.
    let (id, withdrawn) = codex_asks(&mut core, index, 0, USER_INPUT, codex_color());
    let pending = core.pending_key(index, &id);
    core.input(withdrawn);
    let answer = answer_op(&session, &pending, &[(0, &["Blue"])]);
    assert_eq!(failure(&ask(&mut core, a, "late", answer)), "stale_pending");
    assert!(answers_sent(&mut job).is_empty(), "nothing went");
    assert!(pendings(&mut core, a, &session).is_empty());
    // Answered here while another client of the shared thread (the TUI) answered first:
    // Codex withdraws it, and the answer that then fails brings no question back.
    let (id, withdrawn) = codex_asks(&mut core, index, 1, USER_INPUT, codex_color());
    let pending = core.pending_key(index, &id);
    let answer = answer_op(&session, &pending, &[(0, &["Blue"])]);
    assert!(matches!(
        ask(&mut core, a, "first", answer),
        R::Acknowledged(_)
    ));
    assert_eq!(answers_sent(&mut job).len(), 1);
    core.input(withdrawn);
    let context = core.agent_chat.sessions[index].context.clone();
    core.input(Input::AgentUpdate(
        crate::agent_chat::Update::ApprovalFailed {
            context,
            id,
            error: "stale approval".into(),
        },
    ));
    assert!(core.agent_chat.sessions[index].approvals.is_empty());
    assert!(pendings(&mut core, a, &session).is_empty());
    assert_eq!(core.attention.pending(), 0, "nothing waits");
}

/// What the `log` macros of the Host and its Agent SDKs wrote while this test binary ran,
/// once the first call set the logger that keeps it (other crates' records are dropped
/// unread).
fn logged() -> Vec<String> {
    use std::sync::Mutex;
    struct Kept(Mutex<Vec<String>>);
    impl log::Log for Kept {
        fn enabled(&self, metadata: &log::Metadata) -> bool {
            ["meerkat", "claude_code_sdk", "codex_app_server"]
                .iter()
                .any(|own| metadata.target().starts_with(own))
        }
        fn log(&self, record: &log::Record) {
            if !self.enabled(record.metadata()) {
                return;
            }
            let line = format!("{} {}", record.target(), record.args());
            self.0.lock().unwrap_or_else(|e| e.into_inner()).push(line);
        }
        fn flush(&self) {}
    }
    static KEPT: Kept = Kept(Mutex::new(Vec::new()));
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| {
        log::set_logger(&KEPT).expect("no other logger in this test binary");
        log::set_max_level(log::LevelFilter::Trace);
    });
    KEPT.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[test]
fn a_secret_answer_is_not_logged_listed_or_shown_back() {
    use meerkat_protocol::view::PendingQuestion;
    const SECRET: &str = "sk-meerkat-secret-4242";
    logged();
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, mut job) = fixtures::running(dir.path(), crate::runtime::Provider::Codex);
    bind(&mut core, index, "t-1");
    let token = json!({"threadId":"t-1","turnId":"turn-1","itemId":"i","isBlocking":true,"questions":[
        {"id":"token","header":"Token","question":"Paste your API token","isOther":true,"isSecret":true,"options":null}]});
    let (id, _) = codex_asks(&mut core, index, 0, USER_INPUT, token);
    let a = connect(&mut core);
    let session = owned(&core, index);
    let pending = pendings(&mut core, a, &session).remove(0);
    assert_eq!(
        pending.questions,
        [PendingQuestion {
            header: "Token".into(),
            question: "Paste your API token".into(),
            options: Vec::new(),
            multi_select: false,
            other: true,
            secret: true,
        }]
    );
    let answer = answer_op(&session, &pending.id, &[(0, &[SECRET])]);
    assert!(matches!(
        ask(&mut core, a, "answer", answer),
        R::Acknowledged(_)
    ));
    assert_eq!(
        answers_sent(&mut job),
        [(id.clone(), sent(&[("token", &[SECRET])]))]
    );
    // The Agent refuses the answer: the question is back, as it was asked.
    let context = core.agent_chat.sessions[index].context.clone();
    core.input(Input::AgentUpdate(
        crate::agent_chat::Update::ApprovalFailed {
            context,
            id,
            error: "refused".into(),
        },
    ));
    let back = pendings(&mut core, a, &session);
    assert_eq!(back.len(), 1);
    let detail = O::ReadPendingDetail {
        session: session.clone(),
        pending_id: back[0].id.clone(),
        cursor: None,
        max_bytes: 65536,
    };
    let detail = ask(&mut core, a, "detail", detail);
    assert!(matches!(detail, R::PendingDetail(_)), "{detail:?}");
    let phone = fixtures::conversation(&mut core, "codex", &session.session_id).unwrap();
    let shown = format!("{back:?}{detail:?}{phone:?}");
    assert!(!shown.contains(SECRET), "shown back: {shown}");
    let listed = format!("{:?}", core.attention.notifications());
    assert!(listed.contains("Paste your API token") && !listed.contains(SECRET));
    let logs = logged();
    assert!(!logs.iter().any(|line| line.contains(SECRET)), "{logs:?}");
}
