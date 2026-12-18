//! Two Hosts in one window at once: this machine's and a remote one, both listing a session
//! of the same native ID. What the user does reaches the Host of the row, notice or draft
//! it was done on, and one Host being away holds nothing up on the other. The worker's
//! Actions are fed in as protocol DTOs; no Host runs.

use super::State;
use super::fixtures::{self as f, address, attention, notice, summary};
use super::sessions::Selection;
use crate::host_setup::{LocalHostPolicy, LocalSetup, LocalSetupEvent, SetupFailure};
use crate::hosts::{ClientUpdate, HostReply, Ticket, WorkerCommand};
use crate::tray::Action;
use meerkat::config::{Config, RemoteHostConfig};
use meerkat_client::{CachedResource, ConnectionState};
use meerkat_protocol::view::{
    ApprovalChoice, ApprovalChoiceKind, ClientOperation, ClientProfile, ClientReply,
    ClientReplyPayload, DesktopProject, DeviceRole, GlobalResource, HostId, HostIdentity,
    NoticeKind, NoticeLocation, ObservationOperation, PendingKind, PendingRequest,
    ProjectOperation, ProjectPage, ResourceKey, ServiceCapabilities, ServiceWelcome,
    SessionAddress, SessionLocation, SessionOperation, SessionResource, SessionSummary, SubmitMode,
};
use std::sync::Arc;

pub(crate) fn local() -> HostId {
    f::host()
}

pub(crate) fn remote() -> HostId {
    HostId::new("studio-host").unwrap()
}

pub(crate) fn identity(host: &HostId) -> HostIdentity {
    HostIdentity {
        host_id: host.clone(),
        ..f::identity()
    }
}

pub(crate) fn welcome(host: &HostId) -> ServiceWelcome {
    ServiceWelcome {
        managed_connection: None,
        host_name: None,
        request_id: "hello-1".into(),
        identity: identity(host),
        profile: ClientProfile::Desktop,
        role: DeviceRole::Owner,
        capabilities: ServiceCapabilities {
            github: true,
            github_icon_refresh: true,
            host_metrics: true,
            desktop: true,
            management: true,
        },
    }
}

pub(crate) fn record() -> RemoteHostConfig {
    super::fixtures::remote_record(remote().as_str(), "192.168.1.5")
}

/// A State with the remote Host saved, its Hosts started; nothing connected yet.
pub(crate) fn started() -> (State, tempfile::TempDir) {
    let directory = tempfile::tempdir().unwrap();
    let config = Config {
        remote_hosts: vec![record()],
        ..Default::default()
    };
    let mut state = State::new(
        crate::state::fixtures::with_history(config),
        directory.path().join("settings.json"),
        false,
        None,
    );
    state.start_hosts(LocalHostPolicy::Managed);
    state.apply(Action::OpenChat);
    (state, directory)
}

pub(crate) fn connect_local(state: &mut State) {
    state.apply(Action::LocalSetup(LocalSetupEvent::Connected {
        welcome: welcome(&local()),
        installed: false,
        started: false,
    }));
}

pub(crate) fn connect_remote(state: &mut State) {
    state.apply(Action::ClientEvent {
        host_id: remote(),
        event: ClientUpdate::Connected {
            welcome: welcome(&remote()),
            machine: None,
            restarted: false,
        },
    });
}

pub(crate) fn cached_on(host: &HostId, payload: ClientReplyPayload) -> CachedResource {
    CachedResource {
        payload: Arc::new(payload),
        identity: identity(host),
        stale: false,
        error: None,
    }
}

pub(crate) fn give_to(
    state: &mut State,
    host: &HostId,
    key: ResourceKey,
    payload: ClientReplyPayload,
) {
    state.apply(Action::ClientEvent {
        host_id: host.clone(),
        event: ClientUpdate::changed(vec![(key, Some(cached_on(host, payload)))]),
    });
}

pub(crate) fn list_on(
    state: &mut State,
    host: &HostId,
    sessions: Vec<SessionSummary>,
    projects: Vec<DesktopProject>,
) {
    let mut snapshot = f::snapshot(sessions, projects);
    snapshot.identity = identity(host);
    give_to(
        state,
        host,
        ResourceKey::Global(GlobalResource::Root),
        ClientReplyPayload::Snapshot(Box::new(snapshot)),
    );
}

/// Both Hosts connected as owner, each listing `sessions` (the same addresses on both).
pub(crate) fn two_hosts(sessions: Vec<SessionSummary>) -> (State, tempfile::TempDir) {
    let (mut state, directory) = started();
    connect_local(&mut state);
    connect_remote(&mut state);
    list_on(&mut state, &local(), sessions.clone(), Vec::new());
    list_on(&mut state, &remote(), sessions, Vec::new());
    state.take_worker_commands();
    (state, directory)
}

/// `address` on `host` shown, its conversation, queue and settings read.
fn view(state: &mut State, host: &HostId, address: &SessionAddress) {
    state.apply(Action::Select(Selection::session(host, address)));
    let detail = |pending: Vec<PendingRequest>| {
        let mut detail = f::conversation(address, vec![f::user("hi")]);
        detail.pending = pending;
        ClientReplyPayload::Conversation(Box::new(detail))
    };
    give_to(
        state,
        host,
        f::key(address, SessionResource::Conversation),
        detail(vec![approval("p-1")]),
    );
    give_to(
        state,
        host,
        f::key(address, SessionResource::Queue),
        ClientReplyPayload::Queue(Box::new(f::queue(address, 3, &[]))),
    );
    give_to(
        state,
        host,
        f::key(address, SessionResource::Configuration),
        ClientReplyPayload::SessionConfiguration(Box::new(f::configuration(address, 5))),
    );
}

fn approval(id: &str) -> PendingRequest {
    PendingRequest {
        id: id.into(),
        kind: PendingKind::Approval,
        summary: "Bash".into(),
        detail_json: None,
        detail_truncated: false,
        detail_cursor: None,
        review_token: None,
        choices: vec![ApprovalChoice {
            id: "approve".into(),
            label: "Allow once".into(),
            detail: String::new(),
            requires_review: false,
            kind: ApprovalChoiceKind::AllowOnce,
            primary: true,
        }],
        questions: Vec::new(),
        unavailable_reason: None,
    }
}

/// The requests State queued, each with its Host; what the window tells of itself left out.
pub(crate) fn requests(state: &mut State) -> Vec<(HostId, ClientOperation)> {
    state
        .take_worker_commands()
        .into_iter()
        .filter_map(|command| match command {
            WorkerCommand::Operation {
                operation:
                    ClientOperation::SetClientView(_)
                    | ClientOperation::SetClientPresence { .. }
                    | ClientOperation::SetClientLocale(_),
                ..
            } => None,
            WorkerCommand::Operation {
                host_id, operation, ..
            } => Some((host_id, operation)),
            _ => None,
        })
        .collect()
}

/// What each Host was told of this window, in order.
fn told(state: &mut State) -> Vec<(HostId, ClientOperation)> {
    state
        .take_worker_commands()
        .into_iter()
        .filter_map(|command| match command {
            WorkerCommand::Operation {
                host_id,
                operation:
                    operation @ (ClientOperation::SetClientView(_)
                    | ClientOperation::SetClientPresence { .. }),
                ..
            } => Some((host_id, operation)),
            _ => None,
        })
        .collect()
}

fn ticket_of(state: &mut State, wanted: impl Fn(&ClientOperation) -> bool) -> (HostId, Ticket) {
    state
        .take_worker_commands()
        .into_iter()
        .find_map(|command| match command {
            WorkerCommand::Operation {
                host_id,
                ticket,
                operation,
                ..
            } if wanted(&operation) => Some((host_id, ticket)),
            _ => None,
        })
        .expect("asked")
}

fn answer_on(state: &mut State, host: &HostId, ticket: Ticket, payload: ClientReplyPayload) {
    state.apply(Action::HostReply {
        host_id: host.clone(),
        ticket,
        reply: HostReply::Done(Ok(ClientReply {
            id: format!("request-{}", ticket.0),
            identity: identity(host),
            host_now_ms: None,
            payload,
        })),
    });
}

fn attention_key() -> ResourceKey {
    ResourceKey::Global(GlobalResource::Attention)
}

// ---- Routing by Host ----

#[test]
fn the_hosts_listed_are_this_machines_then_the_saved_ones() {
    let s = address("same-native-id");
    let (state, _directory) = two_hosts(vec![summary(&s, "Fix")]);
    let listed: Vec<HostId> = state
        .hosts
        .listed()
        .map(|slot| slot.host_id.clone())
        .collect();
    assert_eq!(listed, [local(), remote()]);
}

#[test]
fn the_same_session_on_two_hosts_keeps_its_own_draft_and_sends_to_its_own_host() {
    let s = address("same-native-id");
    let (mut state, _directory) = two_hosts(vec![summary(&s, "Fix")]);
    view(&mut state, &local(), &s);
    state.apply(Action::SetAgentDraft("for this computer".into()));
    view(&mut state, &remote(), &s);
    assert_eq!(state.shown_composer().draft, "", "the other Host's draft");
    state.apply(Action::SetAgentDraft("for the studio".into()));
    state.take_worker_commands();
    state.apply(Action::SendAgentMessage);
    assert_eq!(
        requests(&mut state),
        [(
            remote(),
            ClientOperation::SubmitInput {
                session: s.clone(),
                text: "for the studio".into(),
                attachments: Vec::new(),
                mode: SubmitMode::Send,
            }
        )]
    );
    state.apply(Action::Select(Selection::session(&local(), &s)));
    assert_eq!(state.shown_composer().draft, "for this computer");
}

#[test]
fn cancelling_and_approving_go_to_the_host_of_the_session_shown() {
    let s = address("same-native-id");
    let (mut state, _directory) = two_hosts(vec![summary(&s, "Fix")]);
    view(&mut state, &local(), &s);
    view(&mut state, &remote(), &s);
    state.take_worker_commands();
    state.apply(Action::InterruptAgent);
    state.apply(Action::Respond {
        pending_id: "p-1".into(),
        choice_id: "approve".into(),
        feedback: None,
    });
    assert_eq!(
        requests(&mut state),
        [
            (remote(), ClientOperation::Interrupt(s.clone())),
            (
                remote(),
                ClientOperation::RespondChoice {
                    session: s.clone(),
                    pending_id: "p-1".into(),
                    choice_id: "approve".into(),
                    review_token: None,
                    feedback: None,
                }
            ),
        ]
    );
}

#[test]
fn viewing_marks_the_session_read_on_its_own_host_only() {
    let s = address("same-native-id");
    let (mut state, _directory) = two_hosts(vec![summary(&s, "Fix")]);
    let read = |host: HostId| {
        (
            host,
            ClientOperation::Sessions(SessionOperation::SetMarks {
                session: s.clone(),
                expected_revision: 7,
                archived: None,
                unread: Some(false),
            }),
        )
    };
    state.apply(Action::Select(Selection::session(&local(), &s)));
    give_to(
        &mut state,
        &local(),
        f::key(&s, SessionResource::Marks),
        ClientReplyPayload::Marks(Box::new(f::marks(&s, 7, true))),
    );
    assert!(requests(&mut state).contains(&read(local())));
    // The same session at the same revision on the other Host is its own to mark.
    state.apply(Action::Select(Selection::session(&remote(), &s)));
    give_to(
        &mut state,
        &remote(),
        f::key(&s, SessionResource::Marks),
        ClientReplyPayload::Marks(Box::new(f::marks(&s, 7, true))),
    );
    assert!(requests(&mut state).contains(&read(remote())));
}

#[test]
fn notices_of_every_host_count_and_open_on_their_own_host() {
    let s = address("same-native-id");
    let (mut state, _directory) = two_hosts(vec![summary(&s, "Fix")]);
    let local_page = attention(
        3,
        vec![notice(
            "n-1",
            &s,
            NoticeKind::Approval,
            NoticeLocation::Meerkat,
        )],
    );
    let mut remote_page = attention(
        9,
        vec![
            notice("n-1", &s, NoticeKind::Approval, NoticeLocation::Meerkat),
            notice("n-2", &s, NoticeKind::Completed, NoticeLocation::CodexApp),
        ],
    );
    remote_page.identity = identity(&remote());
    give_to(
        &mut state,
        &local(),
        attention_key(),
        ClientReplyPayload::Attention(Box::new(local_page)),
    );
    give_to(
        &mut state,
        &remote(),
        attention_key(),
        ClientReplyPayload::Attention(Box::new(remote_page)),
    );
    state.take_worker_commands();
    // The remote Host's notice of the same ID opens its own session there.
    state.jump_to(remote(), "n-1".into());
    assert_eq!(
        state.chat.selection,
        Some(Selection::session(&remote(), &s))
    );
    assert!(requests(&mut state).contains(&(
        remote(),
        ClientOperation::Observe(ObservationOperation::AcknowledgeAttention {
            source_filter: Default::default(),
            expected_revision: 9,
            ids: vec!["n-1".into()],
        })
    )));
    state.jump_to(remote(), "n-2".into());
    assert!(requests(&mut state).is_empty());
}

#[test]
fn a_remote_external_session_is_not_clickable() {
    let (term, app) = (address("in-a-terminal"), address("in-meerkat"));
    let (mut state, _directory) = two_hosts(vec![summary(&term, "Term"), summary(&app, "App")]);
    let mut page = attention(
        9,
        vec![
            notice("n-1", &term, NoticeKind::Approval, NoticeLocation::Terminal),
            notice("n-2", &app, NoticeKind::Approval, NoticeLocation::Meerkat),
        ],
    );
    page.identity = identity(&remote());
    give_to(
        &mut state,
        &remote(),
        attention_key(),
        ClientReplyPayload::Attention(Box::new(page)),
    );
    state.take_worker_commands();
    state.apply(Action::ToggleMission);
    let here: Vec<_> = state
        .mission_outside()
        .iter()
        .map(|item| (item.notice.id.clone(), item.reachable))
        .collect();
    assert_eq!(here, [("n-1".to_owned(), false), ("n-2".to_owned(), true)]);
    // Shown, but nothing to go to from this machine: Mission Control stays, nothing is
    // handled.
    state.apply(Action::MissionOpen(crate::state::MissionTarget::Outside(
        remote(),
        "n-1".into(),
    )));
    assert!(state.mission.is_some());
    assert_eq!(requests(&mut state), []);
    // Meerkat on the other computer runs it: it opens here.
    state.apply(Action::MissionOpen(crate::state::MissionTarget::Outside(
        remote(),
        "n-2".into(),
    )));
    assert!(state.mission.is_none());
    assert_eq!(
        state.chat.selection,
        Some(Selection::session(&remote(), &app))
    );
}

#[test]
fn dismissing_all_handles_each_hosts_notices_at_its_own_revision() {
    let s = address("same-native-id");
    let (mut state, _directory) = two_hosts(vec![summary(&s, "Fix")]);
    for (host, revision) in [(local(), 3), (remote(), 9)] {
        let mut page = attention(
            revision,
            vec![notice(
                "n-1",
                &s,
                NoticeKind::Approval,
                NoticeLocation::Meerkat,
            )],
        );
        page.identity = identity(&host);
        give_to(
            &mut state,
            &host,
            attention_key(),
            ClientReplyPayload::Attention(Box::new(page)),
        );
    }
    state.take_worker_commands();
    state.apply(Action::DismissOutside);
    let handled = |host: HostId, revision| {
        (
            host,
            ClientOperation::Observe(ObservationOperation::AcknowledgeAttention {
                source_filter: Default::default(),
                expected_revision: revision,
                ids: vec!["n-1".into()],
            }),
        )
    };
    assert_eq!(
        requests(&mut state),
        [handled(local(), 3), handled(remote(), 9)]
    );
}

#[test]
fn each_host_is_told_the_list_is_open_and_only_its_own_session_viewed() {
    let s = address("same-native-id");
    let (mut state, _directory) = two_hosts(vec![summary(&s, "Fix")]);
    state.apply(Action::Select(Selection::session(&remote(), &s)));
    let views: Vec<_> = told(&mut state)
        .into_iter()
        .filter(|(_, operation)| matches!(operation, ClientOperation::SetClientView(_)))
        .collect();
    assert_eq!(
        views,
        [(remote(), ClientOperation::SetClientView(Some(s.clone())))]
    );
    // Both lists are open, so both Hosts keep their history listed.
    let (mut state, _directory) = started();
    connect_local(&mut state);
    connect_remote(&mut state);
    let presence = told(&mut state);
    for host in [local(), remote()] {
        assert!(
            presence.contains(&(
                host.clone(),
                ClientOperation::SetClientPresence {
                    list_open: true,
                    notifications_open: false,
                }
            )),
            "{host:?}: {presence:?}"
        );
    }
}

#[test]
fn refreshing_lists_every_hosts_history_again() {
    let (mut state, _directory) = two_hosts(Vec::new());
    state.apply(Action::RefreshHistory);
    let refresh = ClientOperation::Observe(ObservationOperation::RefreshHistory);
    assert_eq!(
        requests(&mut state),
        [(local(), refresh.clone()), (remote(), refresh)]
    );
}

// ---- New sessions and projects ----

#[test]
fn a_new_session_starts_on_the_host_of_what_is_shown() {
    let s = address("same-native-id");
    let (mut state, _directory) = two_hosts(vec![summary(&s, "Fix")]);
    view(&mut state, &remote(), &s);
    state.apply(Action::NewAgentSession);
    let shown = state.shown().expect("a draft");
    assert_eq!(shown.host_id, &remote());
    assert!(shown.draft.is_some());
}

#[test]
fn project_actions_go_to_the_host_they_were_asked_on() {
    let (mut state, _directory) = two_hosts(Vec::new());
    let app = f::project("/srv/app", "app");
    list_on(&mut state, &remote(), Vec::new(), vec![app.clone()]);
    state.apply(Action::NewProjectSession(remote(), app.id.clone()));
    let shown = state.shown().expect("a draft");
    assert_eq!(shown.host_id, &remote());
    assert!(matches!(
        &shown.draft.unwrap().origin,
        super::Origin::New { location: SessionLocation::Project(id), .. } if *id == app.id
    ));
    state.take_worker_commands();
    // An addition waits for that Host's list and goes there.
    state.apply(Action::AddProject {
        host: remote(),
        path: "/srv/api".into(),
        name: None,
    });
    let page = ProjectPage {
        identity: identity(&remote()),
        revision: 2,
        projects: vec![app],
        next_cursor: None,
        error: None,
    };
    give_to(
        &mut state,
        &remote(),
        ResourceKey::Global(GlobalResource::Projects),
        ClientReplyPayload::Projects(Box::new(page)),
    );
    assert_eq!(
        requests(&mut state),
        [(
            remote(),
            ClientOperation::Projects(ProjectOperation::Add {
                path: "/srv/api".into(),
                name: None,
                expected_revision: 2,
            })
        )]
    );
}

#[test]
fn the_project_dialogs_watch_and_change_the_list_of_their_own_host() {
    let (mut state, _directory) = two_hosts(Vec::new());
    state.apply(Action::AskRemoveProject(
        remote(),
        "/srv/app".into(),
        "app".into(),
    ));
    let watched: Vec<_> = state
        .take_worker_commands()
        .into_iter()
        .filter_map(|command| match command {
            WorkerCommand::Watch { host_id, keys } => Some((host_id, keys)),
            _ => None,
        })
        .collect();
    assert_eq!(
        watched,
        [(
            remote(),
            vec![ResourceKey::Global(GlobalResource::Projects)]
        )]
    );
    let page = ProjectPage {
        identity: identity(&remote()),
        revision: 4,
        projects: vec![f::project("/srv/app", "app")],
        next_cursor: None,
        error: None,
    };
    give_to(
        &mut state,
        &remote(),
        ResourceKey::Global(GlobalResource::Projects),
        ClientReplyPayload::Projects(Box::new(page)),
    );
    state.apply(Action::RemoveProject("/srv/app".into()));
    let (host, ticket) = ticket_of(&mut state, |operation| {
        matches!(
            operation,
            ClientOperation::Projects(ProjectOperation::Remove { .. })
        )
    });
    assert_eq!(host, remote());
    answer_on(
        &mut state,
        &remote(),
        ticket,
        crate::state::settings_fixtures::acknowledged(5),
    );
    assert!(state.project_removal.is_none(), "closed once it went");
}

// ---- One Host away ----

#[test]
fn one_host_away_holds_nothing_up_on_the_other() {
    let s = address("same-native-id");
    let (mut state, _directory) = two_hosts(vec![summary(&s, "Fix")]);
    view(&mut state, &remote(), &s);
    state.apply(Action::ClientEvent {
        host_id: local(),
        event: ClientUpdate::Disconnected {
            reason: "gone".into(),
        },
    });
    state.take_worker_commands();
    state.apply(Action::SetAgentDraft("still here".into()));
    state.apply(Action::SendAgentMessage);
    state.apply(Action::RefreshHistory);
    let sent = requests(&mut state);
    assert!(
        matches!(
            &sent[0],
            (host, ClientOperation::SubmitInput { text, .. }) if *host == remote() && text == "still here"
        ),
        "{sent:?}"
    );
    // The Host that is away is not asked; the other is.
    assert_eq!(
        sent[1..],
        [(
            remote(),
            ClientOperation::Observe(ObservationOperation::RefreshHistory)
        )]
    );
    assert_eq!(
        state.hosts.slot(&local()).unwrap().connection_state,
        ConnectionState::Reconnecting
    );
}

#[test]
fn a_remote_host_is_used_while_this_machines_service_does_not_come_up() {
    let s = address("same-native-id");
    let (mut state, _directory) = started();
    state.apply(Action::LocalSetup(LocalSetupEvent::Failed(
        SetupFailure::NotReady("no answer".into()),
    )));
    connect_remote(&mut state);
    list_on(&mut state, &remote(), vec![summary(&s, "Fix")], Vec::new());
    assert!(matches!(state.hosts.local_setup, LocalSetup::Failed(_)));
    let listed: Vec<HostId> = state
        .hosts
        .listed()
        .map(|slot| slot.host_id.clone())
        .collect();
    assert_eq!(listed, [remote()]);
    view(&mut state, &remote(), &s);
    state.take_worker_commands();
    state.apply(Action::InterruptAgent);
    assert_eq!(
        requests(&mut state),
        [(remote(), ClientOperation::Interrupt(s))]
    );
}

// ---- This machine's service, used or not ----

#[test]
fn turning_this_machines_service_off_lets_its_client_go_and_keeps_the_drafts() {
    let s = address("same-native-id");
    let (mut state, _directory) = two_hosts(vec![summary(&s, "Fix")]);
    view(&mut state, &local(), &s);
    state.apply(Action::SetAgentDraft("kept".into()));
    state.take_worker_commands();
    state.apply(Action::SetUseLocalHost(false));
    let commands = state.take_worker_commands();
    assert!(
        commands.contains(&WorkerCommand::DisconnectLocal),
        "{commands:?}"
    );
    assert!(
        !commands
            .iter()
            .any(|command| matches!(command, WorkerCommand::Setup(_))),
        "the service itself is not asked anything"
    );
    let listed: Vec<HostId> = state
        .hosts
        .listed()
        .map(|slot| slot.host_id.clone())
        .collect();
    assert_eq!(listed, [remote()]);
    assert_eq!(state.chat.selection, None, "its session is no longer shown");
    assert!(!state.config.use_local_host);
    // A connection the worker made before it read the change makes no slot.
    connect_local(&mut state);
    assert!(state.hosts.slot(&local()).is_none());
    // On again: brought up through setup, and what was written is still there.
    state.apply(Action::SetUseLocalHost(true));
    assert!(state.take_worker_commands().contains(&WorkerCommand::Setup(
        crate::host_setup::LocalSetupAction::Connect
    )));
    connect_local(&mut state);
    list_on(&mut state, &local(), vec![summary(&s, "Fix")], Vec::new());
    state.apply(Action::Select(Selection::session(&local(), &s)));
    assert_eq!(state.shown_composer().draft, "kept");
}

// ---- Settings ----

#[test]
fn settings_watch_the_host_they_manage_and_move_with_it() {
    let (mut state, directory) = two_hosts(Vec::new());
    // Those the list of each Host does not hold already.
    let listing = super::sessions::listing_keys(true);
    let keys: Vec<ResourceKey> = super::settings::SETTINGS_RESOURCES
        .map(ResourceKey::Global)
        .into_iter()
        .filter(|key| !listing.contains(key))
        .collect();
    let watched = |state: &mut State| -> Vec<(bool, HostId, Vec<ResourceKey>)> {
        state
            .take_worker_commands()
            .into_iter()
            .filter_map(|command| match command {
                WorkerCommand::Watch { host_id, keys } => Some((true, host_id, keys)),
                WorkerCommand::Unwatch { host_id, keys } => Some((false, host_id, keys)),
                _ => None,
            })
            .collect()
    };
    state.apply(Action::Settings);
    assert_eq!(watched(&mut state), [(true, local(), keys.clone())]);
    state.apply(Action::SetSettingsHost(Some(remote())));
    // The local Host's remote control status stays, not read again, for its line on the
    // Hosts page.
    let remote_status = ResourceKey::Global(GlobalResource::Remote);
    let moved: Vec<ResourceKey> = keys
        .iter()
        .filter(|key| **key != remote_status)
        .cloned()
        .collect();
    assert_eq!(
        watched(&mut state),
        [
            (true, remote(), keys.clone()),
            (false, local(), moved.clone())
        ]
    );
    assert!(
        state
            .hosts
            .local()
            .unwrap()
            .watched()
            .contains(&remote_status)
    );
    let saved = Config::load(&directory.path().join("settings.json")).unwrap();
    assert_eq!(saved.settings_host.as_deref(), Some(remote().as_str()));
    // A change asked there goes there.
    state.apply(Action::SetHideClaudeImports(true));
    assert!(
        requests(&mut state)
            .iter()
            .all(|(host, _)| *host == remote())
    );
    // Back on this computer: what moved comes back; the status it kept is not read again.
    state.apply(Action::SetSettingsHost(None));
    assert_eq!(
        watched(&mut state),
        [(true, local(), moved), (false, remote(), keys)]
    );
}

fn only_workspace_git_request(
    state: &mut State,
    expected_host: HostId,
    expected_operation: meerkat_protocol::view::WorkspaceOperation,
) -> Ticket {
    let mut operations =
        state
            .take_worker_commands()
            .into_iter()
            .filter_map(|command| match command {
                WorkerCommand::Operation {
                    host_id,
                    ticket,
                    operation: ClientOperation::Projects(ProjectOperation::Workspace(operation)),
                    ..
                } => Some((host_id, ticket, operation)),
                _ => None,
            });
    let (host, ticket, operation) = operations.next().expect("one Git request was sent");
    assert_eq!((host, operation), (expected_host, expected_operation));
    assert!(
        operations.next().is_none(),
        "another Git request was sent before this one finished"
    );
    ticket
}

#[test]
fn workspace_git_copy_exports_selected_files_and_continues_after_one_target_fails() {
    use super::workspace_git::Action as GitAction;
    use meerkat::config::project_workspaces::Binding;
    use meerkat_protocol::view::{OperationFailure, WorkspaceOperation as Git, WorkspaceReply};

    let (mut state, _directory) = two_hosts(vec![]);
    let source = Binding::new(local(), "local-project", "/desktop/repo");
    let first = Binding::new(remote(), "first", "/studio/first");
    let second = Binding::new(remote(), "second", "/studio/second");
    let selected = vec!["selected.txt".to_owned()];
    state.apply(Action::WorkspaceGit(GitAction::Copy {
        workspace: 17,
        source,
        files: selected.clone(),
        targets: vec![first.clone(), second.clone()],
    }));
    let export = only_workspace_git_request(
        &mut state,
        local(),
        Git::Diff {
            project_id: "local-project".into(),
            paths: selected,
        },
    );

    let base = "a".repeat(40);
    let patch = vec![0, 255, 10];
    let apply = |id: &str| Git::Apply {
        project_id: id.into(),
        base: base.clone(),
        patch: patch.clone(),
    };
    answer_on(
        &mut state,
        &local(),
        export,
        ClientReplyPayload::Workspace(Box::new(WorkspaceReply::Patch {
            base: base.clone(),
            patch: patch.clone(),
        })),
    );
    let first_apply = only_workspace_git_request(&mut state, remote(), apply("first"));
    state.apply(Action::HostReply {
        host_id: remote(),
        ticket: first_apply,
        reply: HostReply::Done(Err(meerkat_client::ClientError::Failed {
            request_id: format!("request-{}", first_apply.0),
            failure: OperationFailure {
                code: "workspace_git_failed".into(),
                message: "Target HEAD differs".into(),
            },
        })),
    });
    let second_apply = only_workspace_git_request(&mut state, remote(), apply("second"));
    answer_on(
        &mut state,
        &remote(),
        second_apply,
        ClientReplyPayload::Workspace(Box::new(WorkspaceReply::Message("Applied".into()))),
    );
    only_workspace_git_request(
        &mut state,
        remote(),
        Git::Status {
            project_id: "second".into(),
        },
    );
    assert!(state.workspace_git.log[&17].iter().any(|entry| {
        entry.is_error
            && entry.text.contains(first.path())
            && entry.text.contains("Target HEAD differs")
    }));
    assert!(state.workspace_git.log[&17].iter().any(|entry| {
        !entry.is_error && entry.text.contains(second.path()) && entry.text.contains("Applied")
    }));
}

#[test]
fn workspace_git_copy_supports_remote_to_local_direction() {
    use crate::state::workspace_git::Action as GitAction;
    use meerkat::config::project_workspaces::Binding;
    use meerkat_protocol::view::{WorkspaceOperation as Git, WorkspaceReply};

    let (mut state, _directory) = two_hosts(vec![]);
    let remote_source = Binding::new(remote(), "remote-project", "/studio/repo");
    let local_target = Binding::new(local(), "local-project", "/desktop/repo");
    let files = vec!["remote.txt".to_owned()];
    state.apply(Action::WorkspaceGit(GitAction::Copy {
        workspace: 18,
        source: remote_source,
        files: files.clone(),
        targets: vec![local_target.clone()],
    }));
    let remote_export = only_workspace_git_request(
        &mut state,
        remote(),
        Git::Diff {
            project_id: "remote-project".into(),
            paths: files,
        },
    );
    let base = "b".repeat(40);
    let patch = vec![1, 2, 3];
    answer_on(
        &mut state,
        &remote(),
        remote_export,
        ClientReplyPayload::Workspace(Box::new(WorkspaceReply::Patch {
            base: base.clone(),
            patch: patch.clone(),
        })),
    );
    let local_apply = only_workspace_git_request(
        &mut state,
        local(),
        Git::Apply {
            project_id: "local-project".into(),
            base,
            patch,
        },
    );
    answer_on(
        &mut state,
        &local(),
        local_apply,
        ClientReplyPayload::Workspace(Box::new(WorkspaceReply::Message("Applied".into()))),
    );
    only_workspace_git_request(
        &mut state,
        local(),
        Git::Status {
            project_id: "local-project".into(),
        },
    );
    assert!(state.workspace_git.log[&18].iter().any(|entry| {
        !entry.is_error
            && entry.text.contains(local_target.path())
            && entry.text.contains("Applied")
    }));
}

#[test]
fn workspace_git_incompatible_host_reports_the_folder_error_in_the_picker() {
    use super::workspace_git::Action as GitAction;
    use meerkat_protocol::view::{OperationFailure, WorkspaceOperation, WorkspaceReply};
    let (mut state, _dir) = two_hosts(vec![]);
    state.apply(Action::WorkspaceGit(GitAction::Roots(remote())));
    let ticket = only_workspace_git_request(&mut state, remote(), WorkspaceOperation::Roots);
    state.apply(Action::HostReply {
        host_id: remote(),
        ticket,
        reply: HostReply::Done(Err(meerkat_client::ClientError::Failed {
            request_id: "roots".into(),
            failure: OperationFailure {
                code: "invalid_request".into(),
                message: "invalid or missing field: project_operation".into(),
            },
        })),
    });
    assert!(!state.workspace_git.root_errors[&remote()].contains("project_operation"));
    assert!(state.workspace_git.log.is_empty());
    state.apply(Action::WorkspaceGit(GitAction::Roots(remote())));
    let retry = only_workspace_git_request(&mut state, remote(), WorkspaceOperation::Roots);
    answer_on(
        &mut state,
        &remote(),
        retry,
        ClientReplyPayload::Workspace(Box::new(WorkspaceReply::Roots(vec!["/trusted".into()]))),
    );
    assert!(state.workspace_git.root_errors.is_empty());
    assert_eq!(state.workspace_git.roots[&remote()], ["/trusted"]);
}

#[test]
fn workspace_git_clone_attaches_the_project_id_and_path_returned_by_the_host() {
    use super::workspace_git::Action as GitAction;
    use meerkat::config::project_workspaces::{Binding, Edit};
    use meerkat_protocol::view::{WorkspaceOperation as Git, WorkspaceReply};

    let (mut state, _directory) = two_hosts(vec![]);
    let (catalog, workspace) = state
        .config
        .project_workspaces
        .edited(Edit::Create("Engineering".into()))
        .unwrap();
    let workspace = workspace.unwrap();
    let (catalog, _) = catalog
        .edited(Edit::LinkProjects {
            workspace,
            projects: vec![(
                "App".into(),
                Binding::new(local(), "local-app", "/desktop/app"),
            )],
        })
        .unwrap();
    let project = catalog.get(workspace).unwrap().projects()[0].id();
    state.config.project_workspaces = catalog;
    state.apply(Action::WorkspaceGit(GitAction::Roots(remote())));
    let roots = only_workspace_git_request(&mut state, remote(), Git::Roots);
    answer_on(
        &mut state,
        &remote(),
        roots,
        ClientReplyPayload::Workspace(Box::new(WorkspaceReply::Roots(vec!["/grant".into()]))),
    );
    let url = "https://example.invalid/app.git";
    state.apply(Action::WorkspaceGit(GitAction::Clone {
        workspace,
        project,
        host: remote(),
        root: "/grant".into(),
        name: "app".into(),
        url: url.into(),
        branch: "main".into(),
    }));
    let clone = only_workspace_git_request(
        &mut state,
        remote(),
        Git::Clone {
            root: "/grant".into(),
            name: "app".into(),
            url: url.into(),
            branch: "main".into(),
        },
    );
    answer_on(
        &mut state,
        &remote(),
        clone,
        ClientReplyPayload::Workspace(Box::new(WorkspaceReply::Cloned {
            project_id: "opaque-host-id".into(),
            path: "/canonical/grant/app".into(),
        })),
    );
    let bindings = state
        .config
        .project_workspaces
        .get(workspace)
        .unwrap()
        .project(project)
        .unwrap()
        .bindings();
    assert_eq!(bindings.len(), 2);
    assert!(bindings.contains(&Binding::new(
        remote(),
        "opaque-host-id",
        "/canonical/grant/app"
    )));
}

#[test]
fn remote_workspace_browser_routes_expansion_and_ignores_replaced_previews() {
    use super::workspace_git::{Action as GitAction, browser::Browse};
    use meerkat::config::project_workspaces::Binding;
    use meerkat_protocol::view::{
        WorkspaceEntry, WorkspaceOperation as Op, WorkspaceReply as Reply,
    };
    let (mut state, _dir) = two_hosts(vec![]);
    let id = "remote-project".to_owned();
    let binding = Binding::new(remote(), &id, "/only/on/remote");
    let browse =
        |state: &mut State, action| state.apply(Action::WorkspaceGit(GitAction::Browse(action)));
    let answer = |state: &mut State, ticket, reply| {
        answer_on(
            state,
            &remote(),
            ticket,
            ClientReplyPayload::Workspace(Box::new(reply)),
        )
    };
    browse(&mut state, Browse::Open(1, binding));
    let root = only_workspace_git_request(
        &mut state,
        remote(),
        Op::ListDirectory {
            project_id: id.clone(),
            path: String::new(),
        },
    );
    answer(
        &mut state,
        root,
        Reply::Directory(vec![WorkspaceEntry {
            name: "src".into(),
            directory: true,
        }]),
    );
    browse(&mut state, Browse::Toggle("src".into()));
    let folder = only_workspace_git_request(
        &mut state,
        remote(),
        Op::ListDirectory {
            project_id: id.clone(),
            path: "src".into(),
        },
    );
    answer(
        &mut state,
        folder,
        Reply::Directory(vec![WorkspaceEntry {
            name: "main.rs".into(),
            directory: false,
        }]),
    );
    let rows = &state.workspace_git.browser.as_ref().unwrap().rows;
    assert_eq!(rows[1].path, "src/main.rs");
    assert_eq!(rows[1].depth, 1);
    browse(&mut state, Browse::Preview("src/main.rs".into()));
    let preview = only_workspace_git_request(
        &mut state,
        remote(),
        Op::PreviewFile {
            project_id: id.clone(),
            path: "src/main.rs".into(),
        },
    );
    browse(&mut state, Browse::Changes);
    answer(&mut state, preview, Reply::Text("stale".into()));
    assert!(
        state
            .workspace_git
            .browser
            .as_ref()
            .unwrap()
            .document
            .is_none()
    );
    let status = only_workspace_git_request(
        &mut state,
        remote(),
        Op::Status {
            project_id: id.clone(),
        },
    );
    answer(
        &mut state,
        status,
        Reply::Status(meerkat_protocol::view::WorkspaceStatus {
            branch: "dev".into(),
            head: String::new(),
            upstream: String::new(),
            ahead: 0,
            behind: 0,
            remote_url: String::new(),
            worktrees: vec![],
            files: vec![meerkat_protocol::view::WorkspaceFile {
                path: "src/main.rs".into(),
                status: " M".into(),
            }],
        }),
    );
    browse(&mut state, Browse::Preview("src/main.rs".into()));
    let diff = only_workspace_git_request(
        &mut state,
        remote(),
        Op::FileDiff {
            project_id: id,
            path: "src/main.rs".into(),
        },
    );
    answer(&mut state, diff, Reply::Text("+hello".into()));
    assert_eq!(
        state
            .workspace_git
            .browser
            .as_ref()
            .unwrap()
            .document
            .as_ref()
            .unwrap()
            .text,
        "+hello"
    );
}

#[test]
fn sidebar_workspace_view_and_selection_persist_across_restart() {
    use meerkat::config::Config;
    use meerkat::config::project_workspaces::Edit;
    let (mut state, _dir) = two_hosts(vec![]);
    state.apply(Action::EditProjectWorkspace(Edit::Create("Alpha".into())));
    state.apply(Action::EditProjectWorkspace(Edit::Create("Beta".into())));
    let workspaces = state.config.project_workspaces.items();
    let alpha = workspaces[0].id();
    let beta = workspaces[1].id();

    state.apply(Action::SetSidebarWorkspaces(true));
    state.apply(Action::SelectWorkspace(beta));
    state.config.save(&state.config_path).unwrap();

    let reloaded = Config::load(&state.config_path).unwrap();
    assert!(reloaded.sidebar_workspaces);
    assert_eq!(reloaded.sidebar_workspace, Some(beta));

    let restored = State::new(reloaded, state.config_path.clone(), false, None);
    assert!(restored.sidebar_workspaces);
    assert_eq!(
        restored.active_project_workspace().map(|w| w.id()),
        Some(beta)
    );

    // Removing the selected workspace falls back to the first remaining workspace.
    state.apply(Action::EditProjectWorkspace(Edit::Remove(beta)));
    let after_remove = Config::load(&state.config_path).unwrap();
    assert_eq!(after_remove.sidebar_workspace, Some(alpha));
    assert_eq!(
        state.active_project_workspace().map(|w| w.id()),
        Some(alpha)
    );
}

#[test]
fn remote_browser_refresh_preserves_expanded_dirs_and_highlights_code() {
    use super::workspace_git::{Action as GitAction, browser::Browse};
    use meerkat::config::project_workspaces::Binding;
    use meerkat_protocol::view::{
        ClientReplyPayload, WorkspaceEntry, WorkspaceOperation as Op, WorkspaceReply as Reply,
    };
    let (mut state, _dir) = two_hosts(vec![]);
    let id = "/srv/repo".to_owned();
    let binding = Binding::new(remote(), id.clone(), id.clone());
    let answer = |state: &mut State, ticket, reply| {
        answer_on(
            state,
            &remote(),
            ticket,
            ClientReplyPayload::Workspace(Box::new(reply)),
        )
    };
    let browse = |state: &mut State, action| {
        state.apply(Action::WorkspaceGit(GitAction::Browse(action)));
    };

    browse(&mut state, Browse::Open(1, binding));
    let root = only_workspace_git_request(
        &mut state,
        remote(),
        Op::ListDirectory {
            project_id: id.clone(),
            path: String::new(),
        },
    );
    answer(
        &mut state,
        root,
        Reply::Directory(vec![WorkspaceEntry {
            name: "src".into(),
            directory: true,
        }]),
    );
    browse(&mut state, Browse::Toggle("src".into()));
    let src = only_workspace_git_request(
        &mut state,
        remote(),
        Op::ListDirectory {
            project_id: id.clone(),
            path: "src".into(),
        },
    );
    answer(
        &mut state,
        src,
        Reply::Directory(vec![WorkspaceEntry {
            name: "lib.rs".into(),
            directory: false,
        }]),
    );
    browse(&mut state, Browse::Preview("src/lib.rs".into()));
    let preview = only_workspace_git_request(
        &mut state,
        remote(),
        Op::PreviewFile {
            project_id: id.clone(),
            path: "src/lib.rs".into(),
        },
    );
    answer(&mut state, preview, Reply::Text("pub fn hi() {}\n".into()));
    let doc = state
        .workspace_git
        .browser
        .as_ref()
        .unwrap()
        .document
        .as_ref()
        .unwrap();
    assert!(!doc.tokens.is_empty());

    // Refresh should re-fetch root, expanded `src`, and selected `src/lib.rs` without clearing selection.
    browse(&mut state, Browse::Refresh);
    assert_eq!(
        state
            .workspace_git
            .browser
            .as_ref()
            .unwrap()
            .selected
            .as_deref(),
        Some("src/lib.rs")
    );
    let root_refresh = only_workspace_git_request(
        &mut state,
        remote(),
        Op::ListDirectory {
            project_id: id.clone(),
            path: String::new(),
        },
    );
    answer(
        &mut state,
        root_refresh,
        Reply::Directory(vec![WorkspaceEntry {
            name: "src".into(),
            directory: true,
        }]),
    );
    let src_refresh = only_workspace_git_request(
        &mut state,
        remote(),
        Op::ListDirectory {
            project_id: id.clone(),
            path: "src".into(),
        },
    );
    answer(
        &mut state,
        src_refresh,
        Reply::Directory(vec![WorkspaceEntry {
            name: "lib.rs".into(),
            directory: false,
        }]),
    );
    let file_refresh = only_workspace_git_request(
        &mut state,
        remote(),
        Op::PreviewFile {
            project_id: id,
            path: "src/lib.rs".into(),
        },
    );
    answer(
        &mut state,
        file_refresh,
        Reply::Text("pub fn updated() {}\n".into()),
    );
    let browser = state.workspace_git.browser.as_ref().unwrap();
    assert_eq!(browser.rows.len(), 2);
    assert!(browser.rows[0].expanded);
    assert_eq!(
        browser.document.as_ref().unwrap().text,
        "pub fn updated() {}\n"
    );
}
