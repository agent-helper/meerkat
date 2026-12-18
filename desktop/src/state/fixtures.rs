//! Protocol DTO fixtures for State and UI tests: a desktop connected to the local Host as
//! the Host worker reports it, and the resources and replies it would send, built from
//! plain values. Nothing here runs a Host.

use super::State;
use crate::host_setup::{LocalHostPolicy, LocalSetupEvent};
use crate::hosts::fake;
use crate::hosts::{ClientUpdate, HostReply, Ticket, WorkerCommand};
use crate::tray::Action;
use meerkat::config::Config;
use meerkat_client::CachedResource;
use meerkat_protocol::view::{
    ActivityKind, ActivityStep, ActivityView, AttentionNotice, AttentionPage, ClientOperation,
    ClientProfile, ClientReply, ClientReplyPayload, ConfigurationApplies, ConversationDetail,
    DesktopProject, DesktopSnapshot, DeviceRole, DirectoryClass, EffortSetting, GlobalResource,
    HistoryStatus, HostId, HostIdentity, HostSettings, HostSettingsSnapshot, MessageBody,
    MessageRole, MessageView, ModelSetting, NoticeKind, NoticeLocation, PermissionOption,
    PermissionSetting, PermissionValue, ProjectAvailability, Provider, QueuePage, QueuedInput,
    ResourceKey, ServiceCapabilities, ServiceWelcome, SessionAddress, SessionCapabilities,
    SessionConfiguration, SessionMarks, SessionOpened, SessionOriginKind, SessionPresentation,
    SessionResource, SessionState, SessionSummary, SessionWorktree, SessionWorktreeState,
    TranscriptPage, WorktreeAvailability,
};
use std::sync::Arc;

/// `config` with the sidebar shown: the window's tests mostly drive the history in it, which
/// a new window leaves out by default.
pub(crate) fn with_history(config: Config) -> Config {
    Config {
        show_history: true,
        ..config
    }
}

pub(crate) fn host() -> HostId {
    fake::host_id()
}

pub(crate) fn identity() -> HostIdentity {
    fake::identity()
}

pub(crate) fn address(id: &str) -> SessionAddress {
    SessionAddress::new(Provider::Claude, id).unwrap()
}

pub(crate) fn codex(id: &str) -> SessionAddress {
    SessionAddress::new(Provider::Codex, id).unwrap()
}

/// What a session the Host runs itself presents.
pub(crate) fn presentation(kind: SessionOriginKind) -> SessionPresentation {
    let history = matches!(
        kind,
        SessionOriginKind::History | SessionOriginKind::External
    );
    SessionPresentation {
        kind,
        location: match kind {
            SessionOriginKind::Owned | SessionOriginKind::Shared => NoticeLocation::Meerkat,
            SessionOriginKind::External => NoticeLocation::Terminal,
            _ => NoticeLocation::Unknown(0),
        },
        live_since_ms: None,
        cwd_availability: WorktreeAvailability::Available,
        directory_class: DirectoryClass::Project,
        host_terminal_available: false,
        started: true,
        closed: false,
        ended: history,
        elsewhere: false,
        forked: false,
        fork_offer: false,
        replying: false,
    }
}

pub(crate) fn idle() -> SessionState {
    SessionState {
        running: false,
        waiting_approval: false,
        waiting_input: false,
        read_only: false,
        closing: false,
        archived: false,
        unread: false,
        running_since_ms: None,
        waiting_since_ms: None,
        background: false,
    }
}

/// What a session the Host runs, idle, may do.
pub(crate) fn controls() -> SessionCapabilities {
    SessionCapabilities {
        send: true,
        steer: true,
        enqueue: true,
        interrupt: true,
        approve: true,
        answer: false,
        fork: true,
        join: false,
        resume: false,
    }
}

/// A session of the Host's own, idle, in project `/p/app`.
pub(crate) fn summary(address: &SessionAddress, title: &str) -> SessionSummary {
    SessionSummary {
        address: address.clone(),
        native_id: Some(address.session_id.clone()),
        presentation: Some(presentation(SessionOriginKind::Owned)),
        source: None,
        title: title.into(),
        cwd: "/p/app".into(),
        project_id: Some("/p/app".into()),
        updated_ms: 1_000,
        state: idle(),
        capabilities: controls(),
        error: None,
    }
}

/// A session of the history no process runs: a message resumes it.
pub(crate) fn history_summary(address: &SessionAddress, title: &str) -> SessionSummary {
    SessionSummary {
        presentation: Some(presentation(SessionOriginKind::History)),
        state: SessionState {
            read_only: true,
            ..idle()
        },
        capabilities: SessionCapabilities {
            send: false,
            steer: false,
            enqueue: false,
            interrupt: false,
            approve: false,
            answer: false,
            fork: true,
            join: false,
            resume: true,
        },
        ..summary(address, title)
    }
}

/// What the Host lets a session it holds read-only do: nothing but fork it.
pub(crate) fn read_only_controls() -> SessionCapabilities {
    SessionCapabilities {
        send: false,
        steer: false,
        enqueue: false,
        interrupt: false,
        approve: false,
        answer: false,
        fork: true,
        join: false,
        resume: false,
    }
}

/// A session of the Host's own that another process held when it was sent to: the Host
/// offers a Fork in its place and, as for any session it holds read-only, offers no
/// action on it.
pub(crate) fn held_summary(address: &SessionAddress, title: &str) -> SessionSummary {
    let mut held = summary(address, title);
    let presentation = held.presentation.as_mut().unwrap();
    presentation.location = NoticeLocation::Unknown(0);
    presentation.fork_offer = true;
    held.state.read_only = true;
    held.capabilities = read_only_controls();
    held
}

/// A session open in a terminal, only viewed here.
pub(crate) fn external_summary(
    address: &SessionAddress,
    title: &str,
    running: bool,
) -> SessionSummary {
    SessionSummary {
        presentation: Some(presentation(SessionOriginKind::External)),
        state: SessionState {
            read_only: true,
            running,
            ..idle()
        },
        capabilities: SessionCapabilities {
            resume: false,
            ..history_summary(address, title).capabilities
        },
        ..summary(address, title)
    }
}

pub(crate) fn project(path: &str, name: &str) -> DesktopProject {
    DesktopProject {
        id: path.into(),
        name: name.into(),
        path: path.into(),
        git: false,
        availability: ProjectAvailability::Available,
        error: None,
    }
}

pub(crate) fn settings(revision: u64) -> HostSettingsSnapshot {
    HostSettingsSnapshot {
        revision,
        effective: HostSettings {
            peer_connectivity: None,
            default_provider: Provider::Claude,
            runtime_paths: Default::default(),
            remote_enabled: false,
            hide_claude_imports: false,
        },
        pending: None,
        error: None,
    }
}

pub(crate) fn snapshot(
    sessions: Vec<SessionSummary>,
    projects: Vec<DesktopProject>,
) -> DesktopSnapshot {
    DesktopSnapshot {
        identity: identity(),
        revision: 1,
        projects,
        sessions,
        attention: Vec::new(),
        settings: Some(settings(1)),
        next_cursor: None,
        history_groups: Vec::new(),
        history_has_more: false,
    }
}

pub(crate) fn cached(payload: ClientReplyPayload) -> CachedResource {
    CachedResource {
        payload: Arc::new(payload),
        identity: identity(),
        stale: false,
        error: None,
    }
}

pub(crate) fn root(snapshot: DesktopSnapshot) -> (ResourceKey, Option<CachedResource>) {
    (
        ResourceKey::Global(GlobalResource::Root),
        Some(cached(ClientReplyPayload::Snapshot(Box::new(snapshot)))),
    )
}

pub(crate) fn key(address: &SessionAddress, resource: SessionResource) -> ResourceKey {
    ResourceKey::Session {
        session: address.clone(),
        resource,
    }
}

pub(crate) fn message(role: MessageRole, text: &str) -> MessageView {
    MessageView {
        role,
        text: text.into(),
        images: Vec::new(),
        annotations: Vec::new(),
        fork_id: None,
        turn_start: role == MessageRole::Assistant,
        turn_end: false,
        duration_ms: None,
        body: MessageBody::Plain,
    }
}

pub(crate) fn user(text: &str) -> MessageView {
    message(MessageRole::User, text)
}

pub(crate) fn reply(text: &str) -> MessageView {
    message(MessageRole::Assistant, text)
}

pub(crate) fn page(messages: Vec<MessageView>) -> TranscriptPage {
    TranscriptPage {
        context_window: None,
        start: 0,
        messages,
        activities: Vec::new(),
        usage: Vec::new(),
        previous_before: None,
        warning: None,
    }
}

pub(crate) fn conversation(
    address: &SessionAddress,
    messages: Vec<MessageView>,
) -> ConversationDetail {
    ConversationDetail {
        in_flight: Vec::new(),
        reading: false,
        stale: false,
        pending_unavailable_reason: None,
        plan: None,
        identity: identity(),
        session: address.clone(),
        revision: 1,
        transcript: page(messages),
        pending: Vec::new(),
        error: None,
    }
}

pub(crate) fn work(after: u64, kinds: Vec<ActivityKind>) -> ActivityView {
    ActivityView {
        after,
        steps: kinds
            .into_iter()
            .map(|kind| ActivityStep {
                summary: String::new(),
                kind,
            })
            .collect(),
    }
}

pub(crate) fn queue(address: &SessionAddress, revision: u64, items: &[(&str, &str)]) -> QueuePage {
    QueuePage {
        identity: identity(),
        session: address.clone(),
        revision,
        paused: false,
        pause_error: None,
        items: items
            .iter()
            .map(|(id, text)| QueuedInput {
                id: (*id).into(),
                text: (*text).into(),
                attachments: Vec::new(),
                held_send: false,
                error: None,
            })
            .collect(),
        next_cursor: None,
        limit: 8,
    }
}

pub(crate) fn configuration(address: &SessionAddress, revision: u64) -> SessionConfiguration {
    SessionConfiguration {
        identity: identity(),
        session: address.clone(),
        revision,
        permission: PermissionSetting {
            current: PermissionValue::Default,
            pending: PermissionValue::Unknown(0),
            applies: ConfigurationApplies::Now,
            options: [
                PermissionValue::Default,
                PermissionValue::AcceptEdits,
                PermissionValue::Plan,
                PermissionValue::Auto,
            ]
            .into_iter()
            .map(|id| PermissionOption {
                id,
                available: true,
                reason: None,
                risk: false,
            })
            .collect(),
            error: None,
            native_mode: None,
        },
        model: ModelSetting {
            current: None,
            name: None,
            pending: None,
            applies: ConfigurationApplies::Now,
            error: None,
        },
        effort: EffortSetting {
            current: None,
            pending: None,
            applies: ConfigurationApplies::Now,
            options: Vec::new(),
            error: None,
        },
        slash_commands: Vec::new(),
    }
}

pub(crate) fn marks(address: &SessionAddress, revision: u64, unread: bool) -> SessionMarks {
    SessionMarks {
        context: meerkat_protocol::view::ResourceContext {
            identity: identity(),
            session: address.clone(),
        },
        revision,
        archived: false,
        unread,
        error: None,
    }
}

pub(crate) fn worktree(address: &SessionAddress, branch: Option<&str>) -> SessionWorktree {
    SessionWorktree {
        identity: identity(),
        session: address.clone(),
        revision: 1,
        state: if branch.is_some() {
            SessionWorktreeState::Ready
        } else {
            SessionWorktreeState::NotUsed
        },
        record_id: None,
        path: None,
        branch: branch.map(Into::into),
        error: None,
    }
}

pub(crate) fn notice(
    id: &str,
    session: &SessionAddress,
    kind: NoticeKind,
    location: NoticeLocation,
) -> AttentionNotice {
    AttentionNotice {
        id: id.into(),
        session: session.clone(),
        kind,
        agent: None,
        summary: String::new(),
        cwd: "/p/app".into(),
        location,
        at_ms: 1_000,
        handled: false,
    }
}

pub(crate) fn attention(revision: u64, notices: Vec<AttentionNotice>) -> AttentionPage {
    AttentionPage {
        identity: identity(),
        revision,
        notices,
        next_cursor: None,
    }
}

pub(crate) fn history() -> HistoryStatus {
    HistoryStatus {
        marks_error: None,
        identity: identity(),
        revision: 1,
        first_loading: false,
        refreshing: false,
        truncated: false,
        error: None,
    }
}

pub(crate) fn opened(address: &SessionAddress) -> ClientReplyPayload {
    ClientReplyPayload::SessionOpened(Box::new(SessionOpened {
        identity: identity(),
        session: address.clone(),
        revision: 1,
        input: None,
    }))
}

/// State connected to the local Host as its owner, its list watched; nothing queued.
pub(crate) fn connected() -> (State, tempfile::TempDir) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("settings.json");
    let mut state = State::new(
        crate::state::fixtures::with_history(Config::default()),
        path,
        false,
        None,
    );
    state.start_hosts(LocalHostPolicy::Managed);
    state.apply(Action::LocalSetup(LocalSetupEvent::Connected {
        welcome: ServiceWelcome {
            managed_connection: None,
            host_name: None,
            request_id: "hello-1".into(),
            identity: identity(),
            profile: ClientProfile::Desktop,
            role: DeviceRole::Owner,
            capabilities: ServiceCapabilities {
                github: true,
                github_icon_refresh: true,
                host_metrics: true,
                desktop: true,
                management: true,
            },
        },
        installed: false,
        started: false,
    }));
    state.take_worker_commands();
    (state, directory)
}

/// State connected with `sessions` listed, the chat window open; nothing queued.
pub(crate) fn listing(
    sessions: Vec<SessionSummary>,
    projects: Vec<DesktopProject>,
) -> (State, tempfile::TempDir) {
    let (mut state, directory) = connected();
    state.apply(Action::OpenChat);
    deliver(&mut state, vec![root(snapshot(sessions, projects))]);
    state.take_worker_commands();
    (state, directory)
}

/// State showing in English the session `summary` lists, with `messages` read.
pub(crate) fn showing(
    summary: SessionSummary,
    messages: Vec<MessageView>,
) -> (State, tempfile::TempDir) {
    let address = summary.address.clone();
    let (mut state, directory) = listing(vec![summary], Vec::new());
    state.apply(Action::SetLanguage(
        meerkat_presentation::language::Language::English,
    ));
    state.apply(Action::Select(super::Selection::session(&host(), &address)));
    give(
        &mut state,
        key(&address, SessionResource::Conversation),
        ClientReplyPayload::Conversation(Box::new(conversation(&address, messages))),
    );
    state.take_worker_commands();
    (state, directory)
}

/// A message of `role` saying `text`.
pub(crate) fn said(role: MessageRole, text: impl Into<String>) -> MessageView {
    MessageView {
        text: text.into(),
        ..message(role, "")
    }
}

/// The Host worker re-read these resources.
pub(crate) fn deliver(state: &mut State, resources: Vec<(ResourceKey, Option<CachedResource>)>) {
    state.apply(Action::ClientEvent {
        host_id: host(),
        event: ClientUpdate::changed(resources),
    });
}

/// The Host worker re-read `payload` as `key`.
pub(crate) fn give(state: &mut State, key: ResourceKey, payload: ClientReplyPayload) {
    deliver(state, vec![(key, Some(cached(payload)))]);
}

/// The Host answered the request of `ticket` with `payload`.
pub(crate) fn answer(state: &mut State, ticket: Ticket, payload: ClientReplyPayload) {
    state.apply(Action::HostReply {
        host_id: host(),
        ticket,
        reply: HostReply::Done(Ok(ClientReply {
            id: format!("request-{}", ticket.0),
            identity: identity(),
            host_now_ms: None,
            payload,
        })),
    });
}

/// The Host refused the request of `ticket` with `code`.
pub(crate) fn refuse(state: &mut State, ticket: Ticket, code: &str) {
    state.apply(Action::HostReply {
        host_id: host(),
        ticket,
        reply: HostReply::Done(Err(meerkat_client::ClientError::Failed {
            request_id: format!("request-{}", ticket.0),
            failure: meerkat_protocol::view::OperationFailure {
                code: code.into(),
                message: format!("{code} (test)"),
            },
        })),
    });
}

/// The requests State queued since the last call, in order.
pub(crate) fn operations(state: &mut State) -> Vec<(Ticket, ClientOperation)> {
    state
        .take_worker_commands()
        .into_iter()
        .filter_map(|command| match command {
            WorkerCommand::Operation {
                ticket, operation, ..
            } => Some((ticket, operation)),
            _ => None,
        })
        .collect()
}

/// The watches State asked for since the last call (`true`) and the ones it dropped.
pub(crate) fn watches(commands: &[WorkerCommand]) -> Vec<(bool, Vec<ResourceKey>)> {
    commands
        .iter()
        .filter_map(|command| match command {
            WorkerCommand::Watch { keys, .. } => Some((true, keys.clone())),
            WorkerCommand::Unwatch { keys, .. } => Some((false, keys.clone())),
            _ => None,
        })
        .collect()
}

/// A reusable signed public record for a fixture Host ID. Tests never dial its routes.
pub(crate) fn remote_record(id: &str, address: &str) -> meerkat::config::RemoteHostConfig {
    use meerkat_client::pairing_link::{PeerPairingLink, TrustedPairingOrigin};
    use meerkat_connectivity::{SecretKey, candidates::DirectAddress};
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    static LINKS: OnceLock<Mutex<HashMap<String, PeerPairingLink>>> = OnceLock::new();
    let mut links = LINKS.get_or_init(Default::default).lock().unwrap();
    let link = links.entry(id.to_owned()).or_insert_with(|| {
        let dir = tempfile::tempdir().unwrap();
        let identity =
            meerkat_host::remote::HostIdentity::load_or_create(&dir.path().join("key.pem"))
                .unwrap();
        let binding = identity
            .peer_binding(id, SecretKey::generate().public(), 1)
            .unwrap();
        PeerPairingLink::new(
            binding,
            vec![DirectAddress::new("192.0.2.1", 47615).unwrap()],
            vec![],
            [7; 32],
            "Fixture Host".into(),
            DeviceRole::Owner,
            u64::MAX,
        )
        .unwrap()
    });
    let mut peer = link.clone().trust(TrustedPairingOrigin::Qr).public_record();
    peer.set_routes(vec![DirectAddress::new(address, 47615).unwrap()], vec![])
        .unwrap();
    meerkat::config::RemoteHostConfig {
        host_id: id.into(),
        name: "Studio Mac".into(),
        alias: None,
        device_id: "device-1".into(),
        disconnected: false,
        managed: None,
        managed_route_revision: 0,
        peer,
    }
}

pub(crate) fn pairing_link() -> &'static str {
    static LINK: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    LINK.get_or_init(|| {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../proto/fixtures/connectivity/compact-pairing.json"
        ))
        .unwrap();
        fixture["cases"][0]["link"].as_str().unwrap().into()
    })
}
