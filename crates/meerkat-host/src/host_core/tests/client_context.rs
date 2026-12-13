//! Clients reaching the Host through the application dispatcher: what each connection sees
//! is its own, and what the Host runs is the Host's.

use super::fixtures::*;
use super::*;
use crate::application::{ApplicationRequest, Principal};
use meerkat_protocol::view::{
    ClientLocale, ClientOperation, ClientProfile, ClientRequest, Epoch, Provider as WireProvider,
    SessionAddress, SubmitMode,
};

fn address(core: &HostCore, index: usize) -> SessionAddress {
    SessionAddress::new(
        WireProvider::Claude,
        format!("remote:{}:live-{index}", core.remote_control_epoch),
    )
    .unwrap()
}

#[test]
fn two_clients_keep_independent_selection_and_locale() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    for _ in 0..2 {
        core.agent_chat.new_session(
            crate::runtime::Provider::Claude,
            dir.path().to_string_lossy().into(),
        );
    }
    let host_locale = core.locale;
    let (first, second) = (address(&core, 0), address(&core, 1));
    let a = connect(&mut core);
    let b = connect(&mut core);

    let set = |core: &mut HostCore, c, id, op| assert!(acknowledged(&request(core, c, id, op)));
    set(
        &mut core,
        a,
        "a-locale",
        ClientOperation::SetClientLocale(ClientLocale::Chinese),
    );
    set(
        &mut core,
        b,
        "b-locale",
        ClientOperation::SetClientLocale(ClientLocale::English),
    );
    set(
        &mut core,
        a,
        "a-view",
        ClientOperation::SetClientView(Some(first.clone())),
    );
    set(
        &mut core,
        b,
        "b-view",
        ClientOperation::SetClientView(Some(second.clone())),
    );
    set(
        &mut core,
        b,
        "b-presence",
        ClientOperation::SetClientPresence {
            list_open: true,
            notifications_open: false,
        },
    );

    // A browses elsewhere and changes language; B's own context is untouched.
    set(&mut core, a, "a-away", ClientOperation::SetClientView(None));
    set(
        &mut core,
        a,
        "a-english",
        ClientOperation::SetClientLocale(ClientLocale::English),
    );
    let b_state = core.client(b).unwrap();
    assert_eq!(b_state.context.locale, Some(ClientLocale::English));
    assert_eq!(b_state.view, Some(second));
    assert!(b_state.list_open && !b_state.notifications_open);
    let a_state = core.client(a).unwrap();
    assert_eq!(a_state.view, None);
    assert!(!a_state.list_open);

    // Protocol clients never move the Host's own language.
    assert_eq!(core.locale, host_locale);
}

#[test]
fn disconnect_preserves_running_turn_and_other_approval() {
    use crate::adapters::claude::ClaudeEventMapper;
    use crate::domain::AttemptContext;
    use claude_code_sdk::{ApprovalToken, Event};
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().into());
    core.agent_chat.new_session(
        crate::runtime::Provider::Claude,
        dir.path().to_string_lossy().into(),
    );
    let session = address(&core, 0);
    let a = connect(&mut core);
    let b = connect(&mut core);

    let sent = request(
        &mut core,
        a,
        "a-send",
        ClientOperation::SubmitInput {
            session: session.clone(),
            text: "hello".into(),
            attachments: Vec::new(),
            mode: SubmitMode::Send,
        },
    );
    assert!(acknowledged(&sent), "{sent:?}");
    let mut jobs = core.take_agent_chat_jobs();
    assert_eq!(jobs.len(), 1);
    let mut mapper = ClaudeEventMapper::new(AttemptContext {
        session_id: "0".into(),
        attempt: 1,
    });
    core.input(Input::AgentEvent(mapper.map(Event::Approval {
        token: ApprovalToken {
            request_id: "req".into(),
            generation: 1,
        },
        request: serde_json::json!({"tool_name":"Bash","input":{"command":"pwd"}}),
    })));
    let pending = fixtures::conversation(&mut core, "claude", &session.session_id).unwrap();
    let pending_id = pending.pending[0].id.clone();

    core.disconnect(a);
    assert!(core.client(a).is_none());
    assert!(core.agent_chat.sessions[0].busy, "the turn keeps running");
    assert_eq!(core.agent_chat.sessions[0].approvals.len(), 1);

    // A request on the closed connection is refused, not run.
    let closed = request(
        &mut core,
        a,
        "late",
        ClientOperation::Interrupt(session.clone()),
    );
    assert_eq!(failure(&closed), "connection_closed");
    assert!(core.agent_chat.sessions[0].busy);

    let answer = |core: &mut HostCore, connection, id: &str| {
        request(
            core,
            connection,
            id,
            ClientOperation::RespondChoice {
                session: session.clone(),
                pending_id: pending_id.clone(),
                choice_id: "approve".into(),
                review_token: None,
                feedback: None,
            },
        )
    };
    assert!(acknowledged(&answer(&mut core, b, "b-approve")));
    // A reconnected client cannot decide the same approval a second time.
    let again = connect(&mut core);
    assert_eq!(
        failure(&answer(&mut core, again, "a-approve")),
        "stale_pending"
    );
    let decisions: Vec<bool> = std::iter::from_fn(|| jobs[0].commands.try_recv().ok())
        .filter_map(|command| match command {
            crate::agent_chat::Command::Approval(_, allow) => Some(allow),
            _ => None,
        })
        .collect();
    assert_eq!(decisions, vec![true]);
}

#[test]
fn with_no_client_left_the_turn_runs_on_and_its_approval_waits() {
    use crate::adapters::claude::ClaudeEventMapper;
    use crate::domain::AttemptContext;
    use claude_code_sdk::{ApprovalToken, Event};
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().into());
    core.agent_chat.new_session(
        crate::runtime::Provider::Claude,
        dir.path().to_string_lossy().into(),
    );
    let session = address(&core, 0);
    let only = connect(&mut core);
    let sent = request(
        &mut core,
        only,
        "send",
        ClientOperation::SubmitInput {
            session: session.clone(),
            text: "hello".into(),
            attachments: Vec::new(),
            mode: SubmitMode::Send,
        },
    );
    assert!(acknowledged(&sent), "{sent:?}");
    let mut jobs = core.take_agent_chat_jobs();
    let mut mapper = ClaudeEventMapper::new(AttemptContext {
        session_id: "0".into(),
        attempt: 1,
    });
    core.disconnect(only);
    // Asked while no client is connected: it waits, neither allowed nor denied.
    core.input(Input::AgentEvent(mapper.map(Event::Approval {
        token: ApprovalToken {
            request_id: "req".into(),
            generation: 1,
        },
        request: serde_json::json!({"tool_name":"Bash","input":{"command":"pwd"}}),
    })));
    assert!(core.agent_chat.sessions[0].busy, "the turn keeps running");
    assert_eq!(core.agent_chat.sessions[0].approvals.len(), 1);
    assert!(
        std::iter::from_fn(|| jobs[0].commands.try_recv().ok())
            .all(|command| !matches!(command, crate::agent_chat::Command::Approval(..))),
        "nothing decided it"
    );
    // A client that connects later finds it and decides it.
    let later = connect(&mut core);
    let pending = fixtures::conversation(&mut core, "claude", &session.session_id).unwrap();
    let answered = request(
        &mut core,
        later,
        "approve",
        ClientOperation::RespondChoice {
            session: session.clone(),
            pending_id: pending.pending[0].id.clone(),
            choice_id: "approve".into(),
            review_token: None,
            feedback: None,
        },
    );
    assert!(acknowledged(&answered), "{answered:?}");
    let decisions: Vec<bool> = std::iter::from_fn(|| jobs[0].commands.try_recv().ok())
        .filter_map(|command| match command {
            crate::agent_chat::Command::Approval(_, allow) => Some(allow),
            _ => None,
        })
        .collect();
    assert_eq!(decisions, vec![true]);
}

#[test]
fn stale_epoch_is_refused_before_running() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.agent_chat.new_session(
        crate::runtime::Provider::Claude,
        dir.path().to_string_lossy().into(),
    );
    let session = address(&core, 0);
    let a = connect(&mut core);
    let reply = answer(
        &mut core,
        ApplicationRequest {
            connection: a,
            request: ClientRequest {
                id: "old".into(),
                epoch: Some(Epoch::new("previous-run").unwrap()),
                operation: ClientOperation::Interrupt(session),
            },
        },
    );
    assert_eq!(failure(&reply.payload), "host_restarted");
}

#[test]
fn local_user_is_owner_and_device_role_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let local = connect(&mut core);
    let phone = core.connect(
        Principal::Device {
            id: "phone-1".into(),
            role: meerkat_protocol::view::DeviceRole::Controller,
        },
        ClientProfile::Mobile,
    );
    assert_ne!(local, phone);
    assert!(core.client(local).unwrap().context.principal.is_owner());
    assert!(!core.client(phone).unwrap().context.principal.is_owner());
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

#[test]
fn the_conversation_a_desktop_client_shows_keeps_its_process() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.path().into());
    core.agent_chat.new_session(
        crate::runtime::Provider::Claude,
        dir.path().to_string_lossy().into(),
    );
    let session = address(&core, 0);
    let desktop = connect(&mut core);
    let set = |core: &mut HostCore, id, op| assert!(acknowledged(&request(core, desktop, id, op)));
    set_presence(&mut core, desktop, true, false);
    set(
        &mut core,
        "view",
        ClientOperation::SetClientView(Some(session.clone())),
    );
    set(
        &mut core,
        "send",
        ClientOperation::SubmitInput {
            session: session.clone(),
            text: "hello".into(),
            attachments: Vec::new(),
            mode: SubmitMode::Send,
        },
    );
    let mut job = core.take_agent_chat_jobs().remove(0);
    assert!(job.hold, "the conversation shown starts held");
    // The notification list shows none; the window closed or another session shown lets
    // go of it.
    set_presence(&mut core, desktop, true, true);
    set_presence(&mut core, desktop, true, false);
    set_presence(&mut core, desktop, false, false);
    set_presence(&mut core, desktop, true, false);
    set(&mut core, "away", ClientOperation::SetClientView(None));
    set(
        &mut core,
        "again",
        ClientOperation::SetClientView(Some(session.clone())),
    );
    assert_eq!(holds(&mut job), [false, true, false, true, false, true]);
    // Whatever else the Host does meanwhile keeps it.
    set(
        &mut core,
        "refresh",
        ClientOperation::Observe(meerkat_protocol::view::ObservationOperation::RefreshHistory),
    );
    assert_eq!(holds(&mut job), Vec::<bool>::new());

    // A phone looking at it holds nothing: once the desktop is gone, it is let go.
    let phone = core.connect(Principal::LocalUser, ClientProfile::Mobile);
    set_presence(&mut core, phone, true, false);
    look_at(&mut core, phone, Some(session));
    core.disconnect(desktop);
    assert_eq!(holds(&mut job), [false]);
}
