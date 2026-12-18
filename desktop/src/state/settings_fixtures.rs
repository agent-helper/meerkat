//! Protocol DTO fixtures for the Settings window and the project dialogs: a [`State`]
//! connected to the local Host as the Host worker reports it, the resources it re-reads
//! and the replies to its requests, fed in as the worker's Actions. No Host runs.

use super::State;
use crate::host_setup::{LocalHostPolicy, LocalSetupEvent};
use crate::hosts::{ClientUpdate, HostReply, Ticket, WorkerCommand, fake};
use crate::tray::Action;
use meerkat::config::Config;
use meerkat_client::{CachedResource, ClientError, UnknownReason};
use meerkat_presentation::language::Language;
use meerkat_protocol::view::{
    ClientOperation, ClientProfile, ClientReply, ClientReplyPayload, DesktopProject,
    DesktopSnapshot, DeviceRole, Epoch, GlobalResource, HostId, HostIdentity, HostSettings,
    HostSettingsSnapshot, IntegrationSnapshot, IntegrationState, IntegrationStatus,
    LoginEnvironmentState, OperationAcknowledged, OperationFailure, ProjectAvailability, Provider,
    ResolvedRuntime, ResourceKey, RuntimeProbe, RuntimeSnapshot, ServiceCapabilities,
    ServiceWelcome,
};
use std::sync::Arc;

pub(crate) fn host_id() -> HostId {
    fake::host_id()
}

pub(crate) fn identity() -> HostIdentity {
    fake::identity()
}

pub(crate) fn epoch() -> Epoch {
    identity().epoch
}

pub(crate) fn welcome() -> ServiceWelcome {
    ServiceWelcome {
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
    }
}

/// A State in `language`, not connected to any Host; Settings open when `settings`.
pub(crate) fn offline(language: Language, settings: bool) -> (State, tempfile::TempDir) {
    let directory = tempfile::tempdir().unwrap();
    let config = Config {
        language,
        ..Default::default()
    };
    let state = State::new(
        crate::state::fixtures::with_history(config),
        directory.path().join("settings.json"),
        settings,
        None,
    );
    (state, directory)
}

/// A State connected to the local Host service as its owner (`Managed`), and its root
/// projection read with default settings; what it asked so far is taken.
pub(crate) fn connected(language: Language, settings: bool) -> (State, tempfile::TempDir) {
    let (mut state, directory) = offline(language, settings);
    state.start_hosts(LocalHostPolicy::Managed);
    state.apply(Action::LocalSetup(LocalSetupEvent::Connected {
        welcome: welcome(),
        installed: false,
        started: false,
    }));
    deliver(&mut state, root_key(), root(host_settings(), 7, None));
    state.take_worker_commands();
    (state, directory)
}

pub(crate) fn root_key() -> ResourceKey {
    ResourceKey::Global(GlobalResource::Root)
}

pub(crate) fn global(resource: GlobalResource) -> ResourceKey {
    ResourceKey::Global(resource)
}

pub(crate) fn host_settings() -> HostSettings {
    HostSettings {
        peer_connectivity: None,
        default_provider: Provider::Claude,
        runtime_paths: Default::default(),
        remote_enabled: false,
        hide_claude_imports: false,
    }
}

/// The root projection with `settings` at `revision`, or failing to read with `error`.
pub(crate) fn root(
    settings: HostSettings,
    revision: u64,
    error: Option<&str>,
) -> ClientReplyPayload {
    ClientReplyPayload::Snapshot(Box::new(DesktopSnapshot {
        identity: identity(),
        revision: 1,
        projects: Vec::new(),
        sessions: Vec::new(),
        attention: Vec::new(),
        settings: Some(HostSettingsSnapshot {
            revision,
            effective: settings,
            pending: None,
            error: error.map(|message| failure("settings_error", message)),
        }),
        next_cursor: None,
        history_groups: Vec::new(),
        history_has_more: false,
    }))
}

pub(crate) fn project(path: &str) -> DesktopProject {
    DesktopProject {
        id: path.into(),
        name: path.rsplit('/').next().unwrap_or(path).into(),
        path: path.into(),
        git: false,
        availability: ProjectAvailability::Available,
        error: None,
    }
}

pub(crate) fn failure(code: &str, message: &str) -> OperationFailure {
    OperationFailure {
        code: code.into(),
        message: message.into(),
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

/// The client re-read `key` as `payload`, as the worker reports it.
pub(crate) fn deliver(state: &mut State, key: ResourceKey, payload: ClientReplyPayload) {
    state.apply(Action::ClientEvent {
        host_id: host_id(),
        event: ClientUpdate::changed(vec![(key, Some(cached(payload)))]),
    });
}

/// The connection to the local Host dropped.
pub(crate) fn disconnect(state: &mut State) {
    state.apply(Action::ClientEvent {
        host_id: host_id(),
        event: ClientUpdate::Disconnected {
            reason: "connection lost".into(),
        },
    });
}

/// The Host answered request `ticket` with `payload` (a failure as the client gives it).
pub(crate) fn answer(state: &mut State, ticket: Ticket, payload: ClientReplyPayload) {
    let reply = match payload {
        ClientReplyPayload::Failure(failure) => Err(ClientError::Failed {
            request_id: format!("request-{}", ticket.0),
            failure: *failure,
        }),
        payload => Ok(ClientReply {
            id: format!("request-{}", ticket.0),
            identity: identity(),
            host_now_ms: None,
            payload,
        }),
    };
    state.apply(Action::HostReply {
        host_id: host_id(),
        ticket,
        reply: HostReply::Done(reply),
    });
}

/// The Host answered `ticket` with failure `code`.
pub(crate) fn fail(state: &mut State, ticket: Ticket, code: &str) {
    let failure = failure(code, code);
    answer(
        state,
        ticket,
        ClientReplyPayload::Failure(Box::new(failure)),
    );
}

/// The answer to `ticket` was lost: it reached the Host, and may have run.
pub(crate) fn lose(state: &mut State, ticket: Ticket) {
    state.apply(Action::HostReply {
        host_id: host_id(),
        ticket,
        reply: HostReply::Done(Err(ClientError::OutcomeUnknown {
            request_id: format!("request-{}", ticket.0),
            epoch: epoch(),
            reason: UnknownReason::Disconnected,
        })),
    });
}

pub(crate) fn acknowledged(revision: u64) -> ClientReplyPayload {
    ClientReplyPayload::Acknowledged(Box::new(OperationAcknowledged {
        revision: Some(revision),
    }))
}

/// A request State queued for the worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Sent {
    pub ticket: Ticket,
    pub operation: ClientOperation,
    pub basis: Option<Epoch>,
}

/// The requests State queued since the last call; watches are left out.
pub(crate) fn sent(state: &mut State) -> Vec<Sent> {
    state
        .take_worker_commands()
        .into_iter()
        .filter_map(|command| match command {
            // What the conversation window tells the Host of this connection (what it shows,
            // whether its windows are open) is not the settings' to answer.
            WorkerCommand::Operation {
                operation:
                    ClientOperation::SetClientView(_)
                    | ClientOperation::SetClientPresence { .. }
                    | ClientOperation::SetClientLocale(_),
                ..
            } => None,
            WorkerCommand::Operation {
                ticket,
                operation,
                basis,
                ..
            } => Some(Sent {
                ticket,
                operation,
                basis,
            }),
            _ => None,
        })
        .collect()
}

/// The one request State queued since the last call.
pub(crate) fn one(state: &mut State) -> Sent {
    match sent(state).as_slice() {
        [sent] => sent.clone(),
        other => panic!("expected one request, got {other:?}"),
    }
}

/// What State asked to watch and unwatch since the last call, as (watch, keys).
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

pub(crate) fn runtimes(probes: Vec<RuntimeProbe>) -> ClientReplyPayload {
    ClientReplyPayload::Runtimes(Box::new(RuntimeSnapshot {
        identity: identity(),
        revision: 1,
        login_env: LoginEnvironmentState::Ready,
        login_env_error: None,
        probes,
        host_tools: Vec::new(),
    }))
}

/// What the Host found of `provider`'s runtime, while it is `busy` detecting it.
pub(crate) fn probe(
    provider: Provider,
    busy: bool,
    result: Option<Result<ResolvedRuntime, OperationFailure>>,
) -> RuntimeProbe {
    RuntimeProbe {
        provider,
        busy,
        result,
    }
}

pub(crate) fn integrations(statuses: Vec<IntegrationStatus>) -> ClientReplyPayload {
    ClientReplyPayload::Integrations(Box::new(IntegrationSnapshot {
        identity: identity(),
        revision: 1,
        statuses,
    }))
}

/// `provider`'s plugin, supported, in `state` at `revision`.
pub(crate) fn plugin(
    provider: Provider,
    state: IntegrationState,
    trusted: Option<bool>,
    revision: u64,
) -> IntegrationStatus {
    IntegrationStatus {
        provider,
        supported: true,
        revision,
        state,
        trusted,
        busy: false,
        error: None,
        auto_update: None,
        disabled: false,
        last_hook_unix: None,
        recent_hooks: vec![],
        can_test_forwarder: false,
        hook_forwarder: String::new(),
    }
}

pub(crate) fn peer_status(
    state: meerkat_protocol::view::ListenerState,
    error: Option<meerkat_protocol::view::OperationFailure>,
) -> meerkat_protocol::view::PeerStatus {
    use meerkat_protocol::view::{ListenerState, PeerStatus};
    let listening = state == ListenerState::Listening;
    PeerStatus {
        state,
        bound_address: listening.then(|| "127.0.0.1:47615".into()),
        endpoint_id: if listening { vec![7; 32] } else { vec![] },
        direct_addresses: vec![],
        relay_urls: vec![],
        error,
    }
}

use meerkat_protocol::view::{
    IntegrationAction, IntegrationJob, ManagementJobState, RuntimeSource,
};

pub(crate) fn found(provider: Provider, executable: &str, source: RuntimeSource) -> RuntimeProbe {
    probe(
        provider,
        false,
        Some(Ok(ResolvedRuntime {
            executable: executable.into(),
            source,
            version: "2.0".into(),
        })),
    )
}

pub(crate) fn integration_job(
    id: &str,
    provider: Provider,
    action: IntegrationAction,
    state: ManagementJobState,
    result: Option<IntegrationStatus>,
    error: Option<&str>,
) -> ClientReplyPayload {
    ClientReplyPayload::IntegrationJob(Box::new(IntegrationJob {
        identity: identity(),
        id: id.into(),
        revision: 1,
        provider,
        action,
        state,
        result,
        error: error.map(|message| failure("integration_failed", message)),
    }))
}

pub(crate) fn remote_host_id() -> HostId {
    HostId::new("remote-host").unwrap()
}

pub(crate) fn remote_shown(language: Language) -> (State, tempfile::TempDir) {
    let (mut state, directory) = remote_saved(language);
    let id = remote_host_id();
    let identity = HostIdentity {
        host_id: id.clone(),
        ..identity()
    };
    state.apply(Action::ClientEvent {
        host_id: id.clone(),
        event: ClientUpdate::Connected {
            welcome: ServiceWelcome {
                managed_connection: None,
                host_name: None,
                identity: identity.clone(),
                ..welcome()
            },
            machine: None,
            restarted: false,
        },
    });
    let mut root = cached(root(host_settings(), 7, None));
    root.identity = identity;
    state.apply(Action::ClientEvent {
        host_id: id,
        event: ClientUpdate::changed(vec![(root_key(), Some(root))]),
    });
    state.take_worker_commands();
    (state, directory)
}

pub(crate) fn remote_saved(language: Language) -> (State, tempfile::TempDir) {
    let directory = tempfile::tempdir().unwrap();
    let id = remote_host_id();
    let config = Config {
        language,
        use_local_host: false,
        remote_hosts: vec![meerkat::config::RemoteHostConfig {
            name: "Remote".into(),
            ..super::fixtures::remote_record(id.as_str(), "10.0.0.2")
        }],
        ..Default::default()
    };
    let mut state = State::new(
        crate::state::fixtures::with_history(config),
        directory.path().join("settings.json"),
        true,
        None,
    );
    state.start_hosts(state.local_policy());
    state.take_worker_commands();
    (state, directory)
}
