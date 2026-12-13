//! What a desktop renders from the protocol read model, filled from Host facts: where a
//! session belongs and stands (its presentation, project and error), what its turn does now,
//! the reports and choices it shows, its native permission mode and queue limit, and where
//! a session without a listed project starts.

use super::fixtures::{ask, phone_device};
use super::fixtures::{connect, failure, list_project, row, snapshot};
use super::*;
use crate::agent_history::{Loaded, Origin, Session};
use crate::application::ConnectionId;
use meerkat_protocol::view::{
    ApprovalChoiceKind, ApprovalScope, ClientOperation as O, ClientReplyPayload as R,
    ConversationDetail, DirectoryClass, InFlightCall, InFlightKind, MessageBody, MessageNotice,
    NoticeLocation, PermissionValue, Provider as WireProvider, SessionAddress, SessionLocation,
    SessionOperation, SessionOriginKind, SessionReportView, SubmittedPrompt, WorktreeAvailability,
};
use serde_json::json;
use std::time::{Duration, SystemTime};

/// The address protocol clients know conversation `index` by.
fn owned(core: &HostCore, index: usize) -> SessionAddress {
    let provider = match core.agent_chat.sessions[index].provider {
        crate::runtime::Provider::Antigravity => WireProvider::Antigravity,
        crate::runtime::Provider::Claude => WireProvider::Claude,
        crate::runtime::Provider::Codex => WireProvider::Codex,
    };
    SessionAddress::new(provider, core.service_session_id(index)).unwrap()
}

fn path(dir: &Path, name: &str) -> String {
    let path = dir.join(name);
    std::fs::create_dir_all(&path).unwrap();
    path.to_string_lossy().into_owned()
}

fn saved(provider: crate::runtime::Provider, id: &str, cwd: &str, age: u64) -> Session {
    Session {
        provider,
        id: id.into(),
        title: id.into(),
        cwd: cwd.into(),
        source: None,
        source_raw: None,
        origin: Origin::File(format!("/saved/{id}.jsonl").into()),
        updated: SystemTime::now() - Duration::from_secs(age),
    }
}

/// Lists `sessions` as an Agent's listing does, which found the folders `gone` missing.
fn list_with_gone(core: &mut HostCore, sessions: &[Session], gone: &[&str]) {
    use crate::agent_history::{Job, Listing};
    core.agent_history.refresh();
    for job in core.agent_history.take_jobs() {
        let Job::List(provider, generation) = job else {
            panic!("refresh queues listings")
        };
        core.input(Input::AgentHistoryLoaded(Loaded::List(
            provider,
            generation,
            Ok(Listing {
                sessions: sessions
                    .iter()
                    .filter(|s| s.provider == provider)
                    .cloned()
                    .collect(),
                gone_dirs: gone.iter().map(|g| (*g).to_owned()).collect(),
                ..Default::default()
            }),
        )));
    }
}

fn conversation(
    core: &mut HostCore,
    c: ConnectionId,
    session: &SessionAddress,
) -> ConversationDetail {
    let read = O::ReadConversation {
        session: session.clone(),
        before: None,
        limit: 50,
    };
    match ask(core, c, "read", read) {
        R::Conversation(detail) => *detail,
        other => panic!("not a conversation: {other:?}"),
    }
}

/// A Host whose documents and temp folders are `<dir>/Documents` and `<dir>/tmp`.
fn core_with_folders(dir: &Path) -> HostCore {
    let mut core = HostCore::new(CoreOptions {
        documents: Some(dir.join("Documents")),
        temp_dirs: vec![dir.join("tmp")],
        ..fixtures::options(dir)
    });
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.join("agent-home"));
    core
}

#[test]
fn history_rows_say_where_they_belong_and_whether_their_folder_is_there() {
    use crate::runtime::Provider::Claude;
    let dir = tempfile::tempdir().unwrap();
    let mut core = core_with_folders(dir.path());
    let project = path(dir.path(), "work/app");
    list_project(&mut core, &project);
    let inside = path(dir.path(), "work/app/sub");
    let scratch = path(dir.path(), "Documents/Meerkat/2026-10-31/chat");
    let temp = path(dir.path(), "tmp/x");
    let other = path(dir.path(), "elsewhere");
    let gone = dir.path().join("gone").to_string_lossy().into_owned();
    // A folder deleted inside a project: its sessions stay the project's.
    let removed = dir
        .path()
        .join("work/app/removed")
        .to_string_lossy()
        .into_owned();
    list_with_gone(
        &mut core,
        &[
            saved(Claude, "in-project", &inside, 1),
            saved(Claude, "scratch", &scratch, 2),
            saved(Claude, "temp", &temp, 3),
            saved(Claude, "other", &other, 4),
            saved(Claude, "gone", &gone, 5),
            saved(Claude, "removed", &removed, 6),
        ],
        &[&gone, &removed],
    );
    let c = connect(&mut core);
    let read = snapshot(&mut core, c);
    assert_eq!(
        read.projects[0].id, project,
        "a project is known by its path"
    );
    let class = |id: &str| {
        let row = row(&read, id);
        let presentation = row.presentation.as_ref().expect("presented");
        assert_eq!(presentation.kind, SessionOriginKind::History);
        assert!(presentation.started && presentation.ended && !presentation.closed);
        (
            row.project_id.clone(),
            presentation.directory_class,
            presentation.cwd_availability,
        )
    };
    assert_eq!(
        class("in-project"),
        (
            Some(project.clone()),
            DirectoryClass::Project,
            WorktreeAvailability::Available
        )
    );
    assert_eq!(
        class("scratch"),
        (
            None,
            DirectoryClass::Documents,
            WorktreeAvailability::Available
        )
    );
    assert_eq!(
        class("temp"),
        (
            None,
            DirectoryClass::Temporary,
            WorktreeAvailability::Available
        )
    );
    assert_eq!(
        class("other"),
        (None, DirectoryClass::Other, WorktreeAvailability::Available)
    );
    assert_eq!(
        class("gone"),
        (None, DirectoryClass::Other, WorktreeAvailability::Missing)
    );
    assert_eq!(
        class("removed"),
        (
            Some(project.clone()),
            DirectoryClass::Project,
            WorktreeAvailability::Missing
        )
    );
}

#[test]
fn a_worktree_session_belongs_to_its_main_project() {
    use crate::runtime::Provider::Codex;
    let dir = tempfile::tempdir().unwrap();
    let mut core = core_with_folders(dir.path());
    let project = path(dir.path(), "repo");
    list_project(&mut core, &project);
    let worktree = path(dir.path(), "worktrees/repo-1");
    std::sync::Arc::make_mut(&mut core.worktrees).insert(crate::worktrees::Record {
        id: "w1".into(),
        path: worktree.clone(),
        main: project.clone(),
        sub: String::new(),
        branch: "meerkat/one".into(),
        created_ms: 0,
        state: crate::worktrees::RecordState::Ready,
        owner: None,
    });
    list_with_gone(&mut core, &[saved(Codex, "in-worktree", &worktree, 1)], &[]);
    let c = connect(&mut core);
    let read = snapshot(&mut core, c);
    let row = row(&read, "in-worktree");
    assert_eq!(row.project_id.as_deref(), Some(project.as_str()));
    assert_eq!(
        row.presentation.as_ref().unwrap().directory_class,
        DirectoryClass::Project
    );
}

#[test]
fn a_session_running_in_claude_desktop_says_so_and_since_when() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core_with_folders(dir.path());
    let cwd = path(dir.path(), "app");
    let mut held = fixtures::terminal("desk", &cwd, true);
    held.place = crate::live::Place::ClaudeDesktop;
    core.input(fixtures::live(vec![held], Vec::new()));
    let c = connect(&mut core);
    let read = snapshot(&mut core, c);
    let presentation = row(&read, "desk").presentation.clone().unwrap();
    assert_eq!(presentation.kind, SessionOriginKind::External);
    assert_eq!(presentation.location, NoticeLocation::ClaudeDesktop);
    let since = core.live_since[&(crate::runtime::Provider::Claude, "desk".to_owned())];
    assert_eq!(
        presentation.live_since_ms,
        Some(
            since
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_millis() as i64
        )
    );
    let mut terminal = fixtures::terminal("term", &cwd, false);
    terminal.pid = 2;
    core.input(fixtures::live(vec![terminal], Vec::new()));
    let read = snapshot(&mut core, c);
    assert_eq!(
        row(&read, "term").presentation.as_ref().unwrap().location,
        NoticeLocation::Terminal
    );
}

#[test]
fn a_terminal_session_left_with_a_background_command_says_so_apart_from_its_turn() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core_with_folders(dir.path());
    let cwd = path(dir.path(), "app");
    // Its turn has ended; a Monitor or a Bash run in the background goes on.
    let mut terminal = fixtures::terminal("term", &cwd, false);
    terminal.shell = true;
    core.input(fixtures::live(vec![terminal.clone()], Vec::new()));
    let c = connect(&mut core);
    let state = row(&snapshot(&mut core, c), "term").state.clone();
    assert!(state.background && !state.running, "{state:?}");
    assert!(state.running_since_ms.is_none(), "{state:?}");
    // A Fork and the phone's catalog go by the turn alone.
    let status = |core: &HostCore| {
        let rows = core.session_rows(SystemTime::now());
        rows.into_iter().find(|r| r.key.1 == "term").unwrap().status
    };
    assert_ne!(status(&core), crate::session_list::RowStatus::Running);
    // The phone is told the same, apart from its turn.
    let phone = |core: &HostCore| {
        core.external_control_states(crate::runtime::Provider::Claude, "term", status(core))
    };
    let states = phone(&core);
    assert!(states.background && !states.running, "{states:?}");
    // A turn runs: running, not background.
    terminal.busy = true;
    terminal.shell = false;
    core.input(fixtures::live(vec![terminal.clone()], Vec::new()));
    let state = row(&snapshot(&mut core, c), "term").state.clone();
    assert!(state.running && !state.background, "{state:?}");
    let states = phone(&core);
    assert!(states.running && !states.background, "{states:?}");
    // The command ended with the turn.
    terminal.busy = false;
    core.input(fixtures::live(vec![terminal], Vec::new()));
    let state = row(&snapshot(&mut core, c), "term").state.clone();
    assert!(!state.running && !state.background, "{state:?}");
}

#[test]
fn an_owned_conversation_shows_its_state_and_error_by_code() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core_with_folders(dir.path());
    let cwd = path(dir.path(), "app");
    list_project(&mut core, &cwd);
    let index = core
        .agent_chat
        .new_session(crate::runtime::Provider::Claude, cwd.clone())
        .0;
    let chat = &mut core.agent_chat.sessions[index];
    chat.started = true;
    chat.error = Some(crate::agent_chat::ChatError::Exited(Some(3)));
    let c = connect(&mut core);
    let address = owned(&core, index);
    let summary = |core: &mut HostCore| {
        let read = snapshot(core, c);
        read.sessions
            .into_iter()
            .find(|s| s.address == address)
            .expect("listed")
    };
    let row = summary(&mut core);
    let presentation = row.presentation.as_ref().unwrap();
    assert_eq!(presentation.kind, SessionOriginKind::Owned);
    assert_eq!(presentation.location, NoticeLocation::Meerkat);
    assert!(presentation.started && presentation.ended && !presentation.fork_offer);
    assert!(!presentation.closed && !presentation.replying && !presentation.forked);
    assert_eq!(row.project_id.as_deref(), Some(cwd.as_str()));
    let error = row.error.as_ref().expect("its error");
    assert_eq!(error.code, "agent_exited");
    assert!(error.message.contains('3'), "English, as said: {error:?}");
    // Opened elsewhere meanwhile: a Fork is offered, and meerkat no longer holds it.
    core.agent_chat.sessions[index].fork_offer = true;
    let presentation = summary(&mut core).presentation.unwrap();
    assert!(presentation.fork_offer);
    assert_eq!(presentation.location, NoticeLocation::Unknown(0));
}

#[test]
fn tool_calls_in_flight_show_in_order_and_move_the_revision() {
    use crate::agent_history::activity::Doing;
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, _job) = fixtures::running(dir.path(), crate::runtime::Provider::Claude);
    let c = connect(&mut core);
    let session = owned(&core, index);
    let before = conversation(&mut core, c, &session);
    assert!(before.in_flight.is_empty());
    let inflight = &mut core.agent_chat.sessions[index].transcript.inflight;
    inflight.start("t1", Doing::Editing("src/main.rs".into()));
    inflight.start("t2", Doing::LaunchingAgent);
    let during = conversation(&mut core, c, &session);
    assert_eq!(
        during.in_flight,
        vec![
            InFlightCall {
                id: "t1".into(),
                kind: InFlightKind::Editing,
                target: "src/main.rs".into(),
            },
            InFlightCall {
                id: "t2".into(),
                kind: InFlightKind::LaunchingAgent,
                target: String::new(),
            },
        ]
    );
    assert_ne!(during.revision, before.revision, "a client re-reads it");
}

#[test]
fn reports_of_sessions_started_elsewhere_stay_a_list() {
    use crate::agent_history::{Body, Message, Notice, Role, SessionReport};
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, _job) = fixtures::running(dir.path(), crate::runtime::Provider::Claude);
    let c = connect(&mut core);
    let mut message = Message::new(Role::User, "Fix login · Docs".into());
    message.body = Body::Notice(Notice::Sessions(vec![
        SessionReport {
            title: "Fix login".into(),
            branch: Some("fix/login".into()),
            report: "Done".into(),
        },
        SessionReport {
            title: "Docs".into(),
            branch: None,
            report: String::new(),
        },
    ]));
    core.agent_chat.sessions[index]
        .transcript
        .messages
        .push(std::sync::Arc::new(message.clone()));
    let session = owned(&core, index);
    let detail = conversation(&mut core, c, &session);
    let last = detail.transcript.messages.last().unwrap();
    assert_eq!(
        last.body,
        MessageBody::Notice(MessageNotice::Sessions(vec![
            SessionReportView {
                title: "Fix login".into(),
                branch: Some("fix/login".into()),
                report: "Done".into(),
            },
            SessionReportView {
                title: "Docs".into(),
                branch: None,
                report: String::new(),
            },
        ]))
    );
    // Phones keep seeing them as a background task.
    let phone = crate::remote::catalog::body_pb(&message.body).unwrap();
    assert!(matches!(
        phone,
        meerkat_protocol::v1::message::Body::Notice(meerkat_protocol::v1::Notice {
            kind: Some(meerkat_protocol::v1::notice::Kind::Task(_))
        })
    ));
}

/// Conversation 0 of a Claude or Codex Host, sent, waiting on approval `request` of `tool`.
fn approval(
    dir: &Path,
    provider: crate::runtime::Provider,
    tool: &str,
    request: serde_json::Value,
) -> (HostCore, usize, crate::domain::ApprovalId) {
    let (mut core, index, _job) = fixtures::running(dir, provider);
    let id = crate::domain::ApprovalId::allocate();
    let chat = &mut core.agent_chat.sessions[index];
    chat.approvals
        .push((id.clone(), format!("{tool}\n{request}")));
    chat.pending_details.insert(
        id.clone(),
        json!({"tool": tool, "input": request, "request": request}),
    );
    (core, index, id)
}

fn choices(
    core: &mut HostCore,
    c: ConnectionId,
    index: usize,
) -> Vec<meerkat_protocol::view::ApprovalChoice> {
    let session = owned(core, index);
    let detail = conversation(core, c, &session);
    assert_eq!(detail.pending.len(), 1);
    detail.pending[0].choices.clone()
}

#[test]
fn a_claude_approval_offers_what_the_desktop_offers() {
    let dir = tempfile::tempdir().unwrap();
    let request = json!({
        "tool_name": "Bash",
        "input": {"command": "ls"},
        "permission_suggestions": [
            {"type": "addRules", "behavior": "allow", "destination": "session",
             "rules": [{"toolName": "Bash", "ruleContent": "ls"}]},
            {"type": "addRules", "behavior": "allow", "destination": "localSettings",
             "rules": [{"toolName": "Bash", "ruleContent": "ls"}]},
        ],
    });
    let (mut core, index, id) = approval(
        dir.path(),
        crate::runtime::Provider::Claude,
        "Bash",
        request,
    );
    let c = connect(&mut core);
    let choices = choices(&mut core, c, index);
    let kinds: Vec<_> = choices.iter().map(|c| (c.kind, c.primary)).collect();
    assert_eq!(
        kinds,
        vec![
            (ApprovalChoiceKind::AllowOnce, true),
            (ApprovalChoiceKind::AllowForSession, false),
            (
                ApprovalChoiceKind::AllowAlways(ApprovalScope::LocalProject),
                false
            ),
            (ApprovalChoiceKind::Deny, false),
        ]
    );
    assert!(choices[2].detail.contains("localSettings"), "the rule");
    assert!(
        choices[0].label.contains("Allow once"),
        "an English fallback"
    );
    // The rule chosen goes to the Agent as the desktop's choice of it does.
    let mut commands = core.agent_chat.sessions[index].connect_for_test();
    let respond = O::RespondChoice {
        session: owned(&core, index),
        pending_id: core.pending_key(index, &id),
        choice_id: choices[2].id.clone(),
        review_token: None,
        feedback: None,
    };
    let answered = ask(&mut core, c, "respond", respond);
    assert!(!matches!(answered, R::Failure(_)), "{answered:?}");
    match commands.try_recv() {
        Ok(crate::agent_chat::Command::ApprovalChoice(answered, choice)) => {
            assert_eq!(answered, id);
            assert!(matches!(
                choice,
                crate::agent_chat::approval::ApprovalChoice::Claude(_)
            ));
        }
        other => panic!("not the rule: {other:?}"),
    }
}

#[test]
fn a_codex_approval_offers_its_decisions_and_a_phone_keeps_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let request = json!({
        "command": "curl example.com",
        "availableDecisions": [
            "accept",
            "acceptForSession",
            {"applyNetworkPolicyAmendment": {"network_policy_amendment":
                {"host": "example.com", "action": "allow"}}},
            "decline",
            "cancel",
        ],
    });
    let (mut core, index, _id) = approval(
        dir.path(),
        crate::runtime::Provider::Codex,
        "item/commandExecution/requestApproval",
        request,
    );
    let c = connect(&mut core);
    let kinds: Vec<_> = choices(&mut core, c, index)
        .iter()
        .map(|c| (c.kind, c.primary))
        .collect();
    assert_eq!(
        kinds,
        vec![
            (ApprovalChoiceKind::AllowOnce, true),
            (ApprovalChoiceKind::AllowForSession, false),
            (
                ApprovalChoiceKind::AllowAlways(ApprovalScope::NetworkHost),
                false
            ),
            (ApprovalChoiceKind::Deny, false),
            (ApprovalChoiceKind::Cancel, false),
        ]
    );
    // A phone is offered what it always was.
    let phone = phone_device(&mut core, "phone-1");
    let ids: Vec<_> = choices(&mut core, phone, index)
        .into_iter()
        .map(|c| c.id)
        .collect();
    assert_eq!(ids, ["approve", "reject"]);
}

#[test]
fn a_plan_offers_its_start_modes_then_keep_planning() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, _id) = approval(
        dir.path(),
        crate::runtime::Provider::Claude,
        "ExitPlanMode",
        json!({"plan": "1. Do it"}),
    );
    let c = connect(&mut core);
    let choices = choices(&mut core, c, index);
    let kinds: Vec<_> = choices.iter().map(|c| (c.kind, c.primary)).collect();
    assert_eq!(
        kinds,
        vec![
            (
                ApprovalChoiceKind::StartPlan(PermissionValue::AcceptEdits),
                true
            ),
            (
                ApprovalChoiceKind::StartPlan(PermissionValue::Default),
                false
            ),
            (ApprovalChoiceKind::KeepPlanning, false),
        ]
    );
}

#[test]
fn external_agy_mode_reaches_desktop_without_permission_choices() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core_with_folders(dir.path());
    let id = "f5f5cd68-315a-4056-a1b8-8db6ea1a2670";
    core.agent_history
        .agy_modes
        .insert(id.into(), "auto (default)".into());
    let c = connect(&mut core);
    let session = SessionAddress::new(WireProvider::Antigravity, id).unwrap();
    let R::SessionConfiguration(configuration) =
        ask(&mut core, c, "config", O::ReadSessionConfiguration(session))
    else {
        panic!("missing external configuration");
    };
    assert_eq!(
        configuration.permission.native_mode.as_deref(),
        Some("auto (default)")
    );
    assert!(configuration.permission.options.is_empty());
}

#[test]
fn a_mode_no_preset_stands_for_keeps_its_native_name() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, _job) = fixtures::running(dir.path(), crate::runtime::Provider::Claude);
    core.agent_chat.sessions[index].permission =
        Some(crate::domain::Permission::Claude("dontAsk".into()));
    let c = connect(&mut core);
    let read = O::ReadSessionConfiguration(owned(&core, index));
    let R::SessionConfiguration(configuration) = ask(&mut core, c, "config", read) else {
        panic!("not a configuration")
    };
    assert_eq!(
        configuration.permission.current,
        PermissionValue::Unknown(0)
    );
    assert_eq!(
        configuration.permission.native_mode.as_deref(),
        Some("dontAsk")
    );
}

#[test]
fn a_queue_page_says_its_limit() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, _job) = fixtures::running(dir.path(), crate::runtime::Provider::Claude);
    let c = connect(&mut core);
    let read = O::ReadQueue {
        session: owned(&core, index),
        cursor: None,
        limit: 10,
    };
    let R::Queue(page) = ask(&mut core, c, "queue", read) else {
        panic!("not a queue")
    };
    assert_eq!(page.limit as usize, crate::agent_chat::QUEUE_LIMIT);
}

fn create(location: SessionLocation, source: Option<SessionAddress>) -> O {
    O::Sessions(SessionOperation::Create {
        provider: WireProvider::Claude,
        location,
        source,
        input: SubmittedPrompt {
            text: "Plan the trip".into(),
            attachments: Vec::new(),
        },
        permission: None,
        model: None,
        effort: None,
        worktree: false,
    })
}

#[test]
fn a_desktop_starts_a_session_in_a_folder_of_its_own_under_documents() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core_with_folders(dir.path());
    let c = connect(&mut core);
    let opened = ask(
        &mut core,
        c,
        "create",
        create(SessionLocation::Default, None),
    );
    assert!(matches!(opened, R::SessionOpened(_)), "{opened:?}");
    let chat = core.agent_chat.sessions.last().unwrap();
    let scratch = dir.path().join("Documents/Meerkat");
    assert!(
        Path::new(&chat.session.cwd).starts_with(&scratch),
        "{}",
        chat.session.cwd
    );
    assert!(
        chat.session.cwd.ends_with("plan-the-trip"),
        "named after it"
    );
    // A phone starts only in listed projects.
    let phone = phone_device(&mut core, "phone-1");
    assert_eq!(
        failure(&ask(
            &mut core,
            phone,
            "p",
            create(SessionLocation::Default, None)
        )),
        "project_unavailable"
    );
}

#[test]
fn a_desktop_starts_beside_the_session_it_came_from_and_nowhere_else() {
    use crate::runtime::Provider::Claude;
    let dir = tempfile::tempdir().unwrap();
    let mut core = core_with_folders(dir.path());
    let unlisted = path(dir.path(), "unlisted");
    let elsewhere = path(dir.path(), "elsewhere");
    list_with_gone(&mut core, &[saved(Claude, "src", &unlisted, 1)], &[]);
    let source = SessionAddress::new(WireProvider::Claude, "src").unwrap();
    let c = connect(&mut core);
    // Another folder is no folder of the source's; nor is any without a source.
    for (id, location, from) in [
        ("other", elsewhere.clone(), Some(source.clone())),
        ("bare", unlisted.clone(), None),
        (
            "unknown",
            unlisted.clone(),
            Some(SessionAddress::new(WireProvider::Claude, "nope").unwrap()),
        ),
    ] {
        let refused = ask(
            &mut core,
            c,
            id,
            create(SessionLocation::Directory(location), from),
        );
        assert_eq!(failure(&refused), "project_unavailable", "{id}");
    }
    assert!(core.agent_chat.sessions.iter().all(|s| s.dropped));
    let opened = ask(
        &mut core,
        c,
        "beside",
        create(
            SessionLocation::Directory(unlisted.clone()),
            Some(source.clone()),
        ),
    );
    assert!(matches!(opened, R::SessionOpened(_)), "{opened:?}");
    let chat = core
        .agent_chat
        .sessions
        .iter()
        .find(|s| !s.dropped)
        .unwrap();
    assert_eq!(chat.session.cwd, unlisted);
    let phone = phone_device(&mut core, "phone-1");
    let refused = ask(
        &mut core,
        phone,
        "phone",
        create(SessionLocation::Directory(unlisted), Some(source)),
    );
    assert_eq!(failure(&refused), "project_unavailable");
}

#[test]
fn a_session_not_opened_has_no_settings_until_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = super::control::two_turn_state(dir.path());
    let c = connect(&mut core);
    let listed = SessionAddress::new(WireProvider::Claude, "s").unwrap();
    let read = || O::ReadSessionConfiguration(listed.clone());
    assert_eq!(
        failure(&ask(&mut core, c, "before", read())),
        "conversation_not_loaded"
    );
    let resume = O::Sessions(SessionOperation::Resume {
        session: listed.clone(),
        input: None,
    });
    assert!(matches!(
        ask(&mut core, c, "resume", resume),
        R::SessionOpened(_)
    ));
    assert!(matches!(
        ask(&mut core, c, "after", read()),
        R::SessionConfiguration(_)
    ));
}
