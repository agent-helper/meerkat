//! State with the Host worker: local Host setup and protocol requests. The first group
//! feeds State the Actions the worker sends, as protocol DTO fixtures; the second runs the
//! real worker against the shared service manager over its fake OS backend and a scripted
//! Host in memory (`hosts::fake`), so nothing touches launchd or real directories.

use super::State;
use crate::host_setup::{LocalHostPolicy, LocalSetup, LocalSetupAction, LocalSetupEvent};
use crate::hosts::fake::{self, FakeWorld};
use crate::hosts::worker::{HostWorker, Notify, WorkerOptions};
use crate::hosts::{ClientUpdate, HostReply, OperationStatus, Refusal, Ticket, WorkerCommand};
use crate::tray::Action;
use meerkat::config::Config;
use meerkat_client::{CachedResource, ClientError, ConnectionState, UnknownReason};
use meerkat_protocol::view::{
    ClientOperation, ClientProfile, ClientReplyPayload, DesktopSnapshot, DeviceRole, Epoch,
    GlobalResource, HostIdentity, HostSettings, HostSettingsPatch, HostSettingsSnapshot,
    InputRecord, InputState, OperationAcknowledged, Provider, ResourceContext, ResourceKey,
    ServiceCapabilities, ServiceWelcome, SessionResource, SubmitMode, SubscriptionOperation,
};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

fn state() -> (State, tempfile::TempDir) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("settings.json");
    (
        State::new(
            crate::state::fixtures::with_history(Config::default()),
            path,
            false,
            None,
        ),
        directory,
    )
}

fn identity(epoch: &str) -> HostIdentity {
    HostIdentity {
        epoch: Epoch::new(epoch).unwrap(),
        ..fake::identity()
    }
}

fn welcome(epoch: &str) -> ServiceWelcome {
    ServiceWelcome {
        managed_connection: None,
        host_name: None,
        request_id: "hello-1".into(),
        identity: identity(epoch),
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

/// The Host's root projection as the client cached it, read in run `epoch`.
fn root(epoch: &str, settings_revision: u64) -> (ResourceKey, Option<CachedResource>) {
    let snapshot = DesktopSnapshot {
        identity: identity(epoch),
        revision: 1,
        projects: Vec::new(),
        sessions: Vec::new(),
        attention: Vec::new(),
        settings: Some(HostSettingsSnapshot {
            revision: settings_revision,
            effective: HostSettings {
                peer_connectivity: None,
                default_provider: Provider::Claude,
                runtime_paths: Default::default(),
                remote_enabled: false,
                hide_claude_imports: false,
            },
            pending: None,
            error: None,
        }),
        next_cursor: None,
        history_groups: Vec::new(),
        history_has_more: false,
    };
    (
        ResourceKey::Global(GlobalResource::Root),
        Some(CachedResource {
            payload: Arc::new(ClientReplyPayload::Snapshot(Box::new(snapshot))),
            identity: identity(epoch),
            stale: false,
            error: None,
        }),
    )
}

/// State connected to the local Host in run `epoch`, as the worker reports it.
fn connected(epoch: &str) -> (State, tempfile::TempDir) {
    connected_as(epoch, DeviceRole::Owner)
}

fn connected_as(epoch: &str, role: DeviceRole) -> (State, tempfile::TempDir) {
    let (mut state, directory) = state();
    state.start_hosts(LocalHostPolicy::Managed);
    assert_eq!(
        state.take_worker_commands(),
        [WorkerCommand::Setup(LocalSetupAction::Connect)]
    );
    state.apply(Action::LocalSetup(LocalSetupEvent::Connected {
        welcome: ServiceWelcome {
            role,
            ..welcome(epoch)
        },
        installed: false,
        started: false,
    }));
    // These tests watch on their own: what the conversation window watches of every Host
    // is let go, and what it tells every new connection dropped.
    let owner = role == DeviceRole::Owner;
    state
        .hosts
        .unwatch(&fake::host_id(), super::sessions::listing_keys(owner));
    state.take_worker_commands();
    (state, directory)
}

/// The conversation page of the fake Host's session.
fn conversation() -> ResourceKey {
    ResourceKey::Session {
        session: fake::session(),
        resource: SessionResource::Conversation,
    }
}

/// What the client re-read of `key` in run `epoch`: an acknowledgement standing in for it.
fn reread(key: ResourceKey, epoch: &str) -> (ResourceKey, Option<CachedResource>) {
    let payload =
        ClientReplyPayload::Acknowledged(Box::new(OperationAcknowledged { revision: Some(1) }));
    (
        key,
        Some(CachedResource {
            payload: Arc::new(payload),
            identity: identity(epoch),
            stale: false,
            error: None,
        }),
    )
}

fn submit_input() -> ClientOperation {
    ClientOperation::SubmitInput {
        session: fake::session(),
        text: "hello".into(),
        attachments: Vec::new(),
        mode: SubmitMode::Send,
    }
}

fn queued_ticket(state: &mut State) -> Ticket {
    match state.take_worker_commands().as_slice() {
        [WorkerCommand::Operation { ticket, .. }] => *ticket,
        other => panic!("expected one operation, got {other:?}"),
    }
}

#[test]
fn startup_asks_the_worker_to_connect_the_local_host() {
    let (mut state, _directory) = state();
    assert_eq!(state.take_worker_commands(), []);
    state.start_hosts(LocalHostPolicy::Managed);
    assert_eq!(
        state.take_worker_commands(),
        [WorkerCommand::Setup(LocalSetupAction::Connect)]
    );
    assert!(matches!(state.hosts.local_setup, LocalSetup::Working(_)));
    // Asking again while it is on its way does not start a second bring-up.
    state.apply(Action::SetupLocalHost(LocalSetupAction::Connect));
    assert_eq!(state.take_worker_commands(), []);
}

#[test]
fn queued_worker_commands_wake_the_root_that_sends_them() {
    let (mut state, _directory) = connected(fake::EPOCH);
    assert!(!state.has_dispatchable_jobs());
    state
        .hosts
        .watch(&fake::host_id(), vec![conversation()])
        .unwrap();
    assert!(state.has_dispatchable_jobs());
    state.take_worker_commands();
    assert!(!state.has_dispatchable_jobs());
}

#[test]
fn a_local_host_that_could_not_be_brought_up_is_said_until_it_is_asked_again() {
    let (mut state, _directory) = state();
    state.apply(Action::SetLanguage(
        meerkat_presentation::language::Language::English,
    ));
    state.start_hosts(LocalHostPolicy::Managed);
    state.take_worker_commands();
    // Bringing it up is under way: nothing is wrong yet.
    assert_eq!(state.local_host_problem(), None);
    state.apply(Action::LocalSetup(LocalSetupEvent::Failed(
        crate::host_setup::SetupFailure::Start("launchd said no".into()),
    )));
    assert_eq!(
        state.local_host_problem().as_deref(),
        Some("Cannot start the Host service: launchd said no")
    );
    state.apply(Action::SetupLocalHost(LocalSetupAction::Connect));
    assert_eq!(
        state.take_worker_commands(),
        [WorkerCommand::Setup(LocalSetupAction::Connect)]
    );
    assert_eq!(state.local_host_problem(), None);
}

#[test]
fn remote_only_never_sets_up_the_local_host() {
    let (mut state, _directory) = state();
    state.start_hosts(LocalHostPolicy::RemoteOnly);
    assert_eq!(state.hosts.local_setup, LocalSetup::Skipped);
    state.apply(Action::SetupLocalHost(LocalSetupAction::Connect));
    state.apply(Action::SetupLocalHost(LocalSetupAction::SetAutoStart(true)));
    assert_eq!(state.take_worker_commands(), []);
    assert!(state.hosts.local().is_none());
}

#[test]
fn connecting_makes_the_local_slot_and_its_read_model() {
    let (mut state, _directory) = connected(fake::EPOCH);
    let local = state.hosts.local().expect("local slot");
    assert_eq!(local.host_id, fake::host_id());
    assert_eq!(local.connection_state, ConnectionState::Connected);
    assert_eq!(local.client.epoch().as_str(), fake::EPOCH);
    assert_eq!(local.client.role(), DeviceRole::Owner);
    assert!(matches!(
        &state.hosts.local_setup,
        LocalSetup::Ready { host_id, .. } if *host_id == fake::host_id()
    ));
    state.apply(Action::ClientEvent {
        host_id: fake::host_id(),
        event: ClientUpdate::changed(vec![root(fake::EPOCH, 7)]),
    });
    let (settings, epoch) = state.hosts.local().unwrap().read_model.settings().unwrap();
    assert_eq!((settings.revision, epoch.as_str()), (7, fake::EPOCH));
}

#[test]
fn an_incompatible_local_host_is_shown_and_not_set_up_again() {
    let (mut state, _directory) = state();
    state.start_hosts(LocalHostPolicy::Managed);
    state.take_worker_commands();
    state.apply(Action::LocalSetup(LocalSetupEvent::Incompatible(
        "revision_mismatch".into(),
    )));
    assert_eq!(
        state.hosts.local_setup,
        LocalSetup::Incompatible("revision_mismatch".into())
    );
    assert_eq!(state.take_worker_commands(), []);
    // Found incompatible on a later reconnect: shown the same way, nothing set up.
    let (mut state, _directory) = connected(fake::EPOCH);
    state.apply(Action::ClientEvent {
        host_id: fake::host_id(),
        event: ClientUpdate::Incompatible {
            reason: "endpoint now serves another Host".into(),
        },
    });
    assert!(matches!(
        state.hosts.local_setup,
        LocalSetup::Incompatible(_)
    ));
    assert_eq!(
        state.hosts.local().unwrap().connection_state,
        ConnectionState::Incompatible
    );
    state.apply(Action::HostOperation {
        host_id: fake::host_id(),
        operation: submit_input(),
    });
    assert_eq!(state.take_worker_commands(), []);
}

#[test]
fn writes_wait_for_the_host_to_be_back_and_cached_data_stays_shown() {
    let (mut state, _directory) = connected(fake::EPOCH);
    state.apply(Action::ClientEvent {
        host_id: fake::host_id(),
        event: ClientUpdate::changed(vec![root(fake::EPOCH, 7)]),
    });
    state.apply(Action::ClientEvent {
        host_id: fake::host_id(),
        event: ClientUpdate::Disconnected {
            reason: "connection lost".into(),
        },
    });
    let local = state.hosts.local().unwrap();
    assert_eq!(local.connection_state, ConnectionState::Reconnecting);
    assert!(
        local.read_model.settings().is_some(),
        "cache stays readable"
    );
    assert!(local.read_model.is_stale());
    state.apply(Action::HostOperation {
        host_id: fake::host_id(),
        operation: submit_input(),
    });
    state.apply(Action::UpdateHostSettings {
        host_id: fake::host_id(),
        patch: HostSettingsPatch::default(),
    });
    assert_eq!(state.take_worker_commands(), []);
    assert_eq!(
        state.hosts.refused,
        Some(Refusal::Offline(ConnectionState::Reconnecting))
    );
}

#[test]
fn writes_are_bound_to_the_host_run_their_data_came_from() {
    let (mut state, _directory) = connected(fake::EPOCH);
    state.apply(Action::ClientEvent {
        host_id: fake::host_id(),
        event: ClientUpdate::changed(vec![root(fake::EPOCH, 7)]),
    });
    let patch = HostSettingsPatch {
        hide_claude_imports: Some(true),
        ..Default::default()
    };
    state.apply(Action::UpdateHostSettings {
        host_id: fake::host_id(),
        patch: patch.clone(),
    });
    assert!(matches!(
        state.take_worker_commands().as_slice(),
        [WorkerCommand::Operation {
            operation: ClientOperation::UpdateSettings { expected_revision: 7, patch: sent },
            basis: Some(epoch),
            ..
        }] if *sent == patch && epoch.as_str() == fake::EPOCH
    ));
    // The Host restarted: what was read before is stale, new writes go to the new run.
    state.apply(Action::ClientEvent {
        host_id: fake::host_id(),
        event: ClientUpdate::Connected {
            welcome: welcome("epoch-2"),
            machine: None,
            restarted: true,
        },
    });
    // What the conversation window tells the new connection.
    state.take_worker_commands();
    let local = state.hosts.local().unwrap();
    assert!(local.read_model.is_stale());
    assert_eq!(local.client.epoch().as_str(), "epoch-2");
    state.apply(Action::HostOperation {
        host_id: fake::host_id(),
        operation: submit_input(),
    });
    assert!(matches!(
        state.take_worker_commands().as_slice(),
        [WorkerCommand::Operation { basis: Some(epoch), .. }] if epoch.as_str() == "epoch-2"
    ));
    // Reads need no run.
    state.apply(Action::HostOperation {
        host_id: fake::host_id(),
        operation: ClientOperation::ReadSettings,
    });
    assert!(matches!(
        state.take_worker_commands().as_slice(),
        [WorkerCommand::Operation { basis: None, .. }]
    ));
}

#[test]
fn settings_cannot_change_before_they_were_read() {
    let (mut state, _directory) = connected(fake::EPOCH);
    state.apply(Action::UpdateHostSettings {
        host_id: fake::host_id(),
        patch: HostSettingsPatch::default(),
    });
    assert_eq!(state.take_worker_commands(), []);
    assert_eq!(state.hosts.refused, Some(Refusal::SettingsUnknown));
}

#[test]
fn a_lost_reply_is_shown_as_unknown_and_never_sent_again() {
    let (mut state, _directory) = connected(fake::EPOCH);
    state.apply(Action::HostOperation {
        host_id: fake::host_id(),
        operation: submit_input(),
    });
    let ticket = queued_ticket(&mut state);
    let record = state.hosts.operation(ticket).unwrap();
    assert_eq!(record.status, OperationStatus::Queued);
    assert_eq!(
        (&record.host_id, &record.operation),
        (&fake::host_id(), &submit_input())
    );
    // A reply for another Host's request of the same number is not this one's.
    let other = meerkat_protocol::view::HostId::new("another-host").unwrap();
    state.apply(Action::HostReply {
        host_id: other,
        ticket,
        reply: HostReply::Done(Err(ClientError::Incompatible("no".into()))),
    });
    assert_eq!(
        state.hosts.operation(ticket).unwrap().status,
        OperationStatus::Queued
    );
    state.apply(Action::HostReply {
        host_id: fake::host_id(),
        ticket,
        reply: HostReply::Done(Err(ClientError::OutcomeUnknown {
            request_id: "req-1".into(),
            epoch: Epoch::new(fake::EPOCH).unwrap(),
            reason: UnknownReason::Disconnected,
        })),
    });
    assert!(matches!(
        &state.hosts.operation(ticket).unwrap().status,
        OperationStatus::Unknown { request_id, .. } if request_id == "req-1"
    ));
    assert_eq!(state.take_worker_commands(), []);
    let record = InputRecord {
        context: ResourceContext {
            identity: identity(fake::EPOCH),
            session: fake::session(),
        },
        id: "req-1".into(),
        revision: 1,
        status: InputState::Accepted,
        queue_id: None,
        native_turn_id: None,
        error: None,
    };
    state.apply(Action::HostReply {
        host_id: fake::host_id(),
        ticket,
        reply: HostReply::LookedUp(Ok(record.clone())),
    });
    assert_eq!(
        state.hosts.operation(ticket).unwrap().status,
        OperationStatus::Resolved(Box::new(record))
    );
    assert_eq!(state.take_worker_commands(), []);
}

#[test]
fn every_resource_but_inputs_has_a_read_that_watches_it() {
    use meerkat_protocol::view::{ClientRequest, GlobalResource as G, SessionResource as S};
    let session = |resource| ResourceKey::Session {
        session: fake::session(),
        resource,
    };
    let globals = [
        G::Root,
        G::History,
        G::Attention,
        G::Projects,
        G::Worktrees,
        G::Runtimes,
        G::Integrations,
        G::Remote,
        G::Devices,
    ];
    let keys = globals
        .into_iter()
        .map(ResourceKey::Global)
        .chain(
            [
                S::Conversation,
                S::Queue,
                S::Configuration,
                S::Marks,
                S::Worktree,
            ]
            .map(session),
        )
        .chain([
            ResourceKey::Models(Provider::Codex),
            ResourceKey::DeferredFork("intent-1".into()),
            ResourceKey::Pairing("pairing-1".into()),
        ]);
    for key in keys {
        let read = crate::hosts::watch_read(&key).unwrap_or_else(|| panic!("{key:?}"));
        assert!(!read.requires_epoch(), "{key:?}: {read:?}");
        // Within the protocol's limits: it goes out as it is.
        let request = ClientRequest {
            id: "read-1".into(),
            epoch: None,
            operation: read,
        };
        let wire = meerkat_protocol::v1::DesktopRequest::from(request.clone());
        assert_eq!(ClientRequest::try_from(wire).unwrap(), request, "{key:?}");
    }
    // A session's inputs are looked up one by one; nothing reads them all.
    assert_eq!(crate::hosts::watch_read(&session(S::Inputs)), None);
}

#[test]
fn a_watch_is_queued_once_and_kept_while_offline() {
    let (mut state, _directory) = connected(fake::EPOCH);
    let host = fake::host_id();
    assert_eq!(state.hosts.watch(&host, vec![conversation()]), Ok(()));
    assert_eq!(
        state.take_worker_commands(),
        [WorkerCommand::Watch {
            host_id: host.clone(),
            keys: vec![conversation()]
        }]
    );
    // Watched already, or one of the defaults every client watches: nothing to ask.
    let root = ResourceKey::Global(GlobalResource::Root);
    assert_eq!(state.hosts.watch(&host, vec![conversation(), root]), Ok(()));
    assert_eq!(state.take_worker_commands(), []);
    // Offline the watch is still taken: the worker applies it once the Host is back.
    state.apply(Action::ClientEvent {
        host_id: host.clone(),
        event: ClientUpdate::Disconnected {
            reason: "connection lost".into(),
        },
    });
    let queue = ResourceKey::Session {
        session: fake::session(),
        resource: SessionResource::Queue,
    };
    assert_eq!(state.hosts.watch(&host, vec![queue.clone()]), Ok(()));
    assert_eq!(
        state.take_worker_commands(),
        [WorkerCommand::Watch {
            host_id: host.clone(),
            keys: vec![queue.clone()]
        }]
    );
    assert_eq!(
        state.hosts.local().unwrap().watched(),
        [conversation(), queue]
    );
    // An unknown Host has nothing to watch.
    let other = meerkat_protocol::view::HostId::new("another-host").unwrap();
    assert_eq!(
        state.hosts.watch(&other, vec![conversation()]),
        Err(Refusal::UnknownHost(other))
    );
}

#[test]
fn owner_only_resources_are_not_watched_for_a_controller() {
    let (mut state, _directory) = connected_as(fake::EPOCH, DeviceRole::Controller);
    let host = fake::host_id();
    let runtimes = ResourceKey::Global(GlobalResource::Runtimes);
    assert_eq!(
        state
            .hosts
            .watch(&host, vec![conversation(), runtimes.clone()]),
        Err(Refusal::OwnerOnly(runtimes.clone()))
    );
    assert_eq!(state.hosts.refused, Some(Refusal::OwnerOnly(runtimes)));
    assert_eq!(state.take_worker_commands(), []);
    assert!(state.hosts.local().unwrap().watched().is_empty());
    // What a controller may read is watched.
    assert_eq!(state.hosts.watch(&host, vec![conversation()]), Ok(()));
    assert_eq!(state.hosts.refused, None);
    // A resource without a whole read is refused for anyone.
    let inputs = ResourceKey::Session {
        session: fake::session(),
        resource: SessionResource::Inputs,
    };
    assert_eq!(
        state.hosts.watch(&host, vec![inputs.clone()]),
        Err(Refusal::Unwatchable(inputs))
    );
}

#[test]
fn reopening_usage_keeps_the_last_summary_while_subscribing_again() {
    use meerkat_protocol::view::{AccountUsageState, AccountUsageView};
    let (mut state, _dir) = connected(fake::EPOCH);
    let host = fake::host_id();
    let key = ResourceKey::AccountUsage(Provider::Claude);
    assert!(state.watch_agent_usage(&host, Provider::Claude));
    let summary = AccountUsageView {
        provider: Provider::Claude,
        identity: identity(fake::EPOCH),
        revision: 1,
        state: AccountUsageState::Failed,
        usage: None,
        error: Some(meerkat_protocol::view::OperationFailure {
            code: "account_usage_unavailable".into(),
            message: "not logged in".into(),
        }),
    };
    let cached = CachedResource {
        payload: Arc::new(ClientReplyPayload::AccountUsage(Box::new(summary.clone()))),
        identity: identity(fake::EPOCH),
        stale: false,
        error: None,
    };
    state.apply(Action::ClientEvent {
        host_id: host.clone(),
        event: ClientUpdate::changed(vec![(key.clone(), Some(cached))]),
    });
    state.unwatch_agent_usage(&host, Provider::Claude);
    assert!(!state.hosts.local().unwrap().watched().contains(&key));
    assert!(state.watch_agent_usage(&host, Provider::Claude));
    assert_eq!(state.account_usage(&host, Provider::Claude), Some(&summary));
}

#[test]
fn an_unwatched_resource_leaves_the_read_model_and_late_rereads_stay_out() {
    let (mut state, _directory) = connected(fake::EPOCH);
    let host = fake::host_id();
    state.hosts.watch(&host, vec![conversation()]).unwrap();
    state.take_worker_commands();
    state.apply(Action::ClientEvent {
        host_id: host.clone(),
        event: ClientUpdate::changed(vec![
            reread(conversation(), fake::EPOCH),
            root(fake::EPOCH, 7),
        ]),
    });
    let local = state.hosts.local().unwrap();
    assert!(local.read_model.get(&conversation()).is_some());
    state.hosts.unwatch(&host, vec![conversation()]);
    assert_eq!(
        state.take_worker_commands(),
        [WorkerCommand::Unwatch {
            host_id: host.clone(),
            keys: vec![conversation()]
        }]
    );
    // A re-read already on its way when the watch went does not bring it back.
    state.apply(Action::ClientEvent {
        host_id: host.clone(),
        event: ClientUpdate::changed(vec![reread(conversation(), fake::EPOCH)]),
    });
    let local = state.hosts.local().unwrap();
    assert!(local.read_model.get(&conversation()).is_none());
    assert!(local.watched().is_empty());
    assert!(local.read_model.settings().is_some(), "the defaults stay");
    // Unwatching what is not watched asks nothing.
    state.hosts.unwatch(&host, vec![conversation()]);
    assert_eq!(state.take_worker_commands(), []);
}

#[test]
fn a_watch_the_host_refused_is_forgotten_and_shown() {
    let (mut state, _directory) = connected(fake::EPOCH);
    let host = fake::host_id();
    state.hosts.watch(&host, vec![conversation()]).unwrap();
    state.take_worker_commands();
    state.apply(Action::ClientEvent {
        host_id: host.clone(),
        event: ClientUpdate::WatchFailed {
            keys: vec![conversation()],
            reason: "at most 8 watches per connection".into(),
        },
    });
    let local = state.hosts.local().unwrap();
    assert!(local.watched().is_empty());
    assert_eq!(
        local.watch_error.as_deref(),
        Some("at most 8 watches per connection")
    );
    // Asked again later, it is watched again.
    state.hosts.watch(&host, vec![conversation()]).unwrap();
    assert_eq!(state.take_worker_commands().len(), 1);
}

#[test]
fn a_resource_two_areas_watch_stays_watched_until_both_let_go() {
    let (mut state, _directory) = connected(fake::EPOCH);
    let host = fake::host_id();
    let integrations = ResourceKey::Global(GlobalResource::Integrations);
    state
        .hosts
        .watch(&host, vec![conversation(), integrations.clone()])
        .unwrap();
    state.take_worker_commands();
    // Another area asks for one of them too: nothing new to ask.
    state
        .hosts
        .watch(&host, vec![integrations.clone()])
        .unwrap();
    assert_eq!(state.take_worker_commands(), []);
    // One lets go: the other still reads it.
    state.hosts.unwatch(&host, vec![integrations.clone()]);
    assert_eq!(state.take_worker_commands(), []);
    assert!(
        state
            .hosts
            .local()
            .unwrap()
            .watched()
            .contains(&integrations)
    );
    state.hosts.unwatch(&host, vec![integrations.clone()]);
    assert_eq!(
        state.take_worker_commands(),
        [WorkerCommand::Unwatch {
            host_id: host.clone(),
            keys: vec![integrations]
        }]
    );
    assert_eq!(state.hosts.local().unwrap().watched(), [conversation()]);
}

/// State and the real Host worker over a fake world, run as the app would: State's
/// commands go to the worker, the worker's Actions back to State.
struct Running {
    state: State,
    worker: HostWorker,
    actions: mpsc::Receiver<Action>,
    world: FakeWorld,
    _directory: tempfile::TempDir,
}

impl Running {
    fn new(world: FakeWorld) -> Self {
        let options = WorkerOptions::new(world.env(), fake::remote_env(Vec::new()));
        Self::with(world, options)
    }

    fn with(world: FakeWorld, options: WorkerOptions) -> Self {
        let (state, directory) = state();
        let (sender, actions) = mpsc::channel();
        let notify: Notify = Arc::new(move |action| {
            let _ = sender.send(action);
        });
        let worker = HostWorker::spawn(options, notify).unwrap();
        Self {
            state,
            worker,
            actions,
            world,
            _directory: directory,
        }
    }

    /// Runs State and the worker until `done` holds. It is checked again at least every
    /// few milliseconds, for what only the fake Host sees (no Action tells State).
    fn until(&mut self, what: &str, done: impl Fn(&State) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            for command in self.state.take_worker_commands() {
                self.worker.send(command);
            }
            if done(&self.state) {
                return;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                panic!("timed out waiting for {what}: {:?}", self.state.hosts);
            }
            if let Ok(action) = self
                .actions
                .recv_timeout(left.min(Duration::from_millis(10)))
            {
                self.state.apply(action);
            }
        }
    }

    fn start(&mut self) {
        self.state.start_hosts(LocalHostPolicy::Managed);
        self.until("the local Host", |state| {
            !matches!(
                state.hosts.local_setup,
                LocalSetup::Working(_) | LocalSetup::NotStarted
            )
        });
    }

    fn ready(&self) -> (bool, bool) {
        match &self.state.hosts.local_setup {
            LocalSetup::Ready {
                host_id,
                installed,
                started,
            } => {
                assert_eq!(*host_id, fake::host_id());
                (*installed, *started)
            }
            other => panic!("local Host not ready: {other:?}"),
        }
    }

    fn read(&mut self) {
        self.until("the root projection", |state| {
            state
                .hosts
                .local()
                .is_some_and(|local| local.read_model.settings().is_some())
        });
    }
}

#[test]
fn startup_connects_to_the_running_service() {
    let world = FakeWorld::new();
    world.install();
    world.start();
    let mark = world.mark();
    let mut running = Running::new(world);
    running.start();
    assert_eq!(running.ready(), (false, false));
    running.read();
    assert_eq!(running.world.changes_since(mark), Vec::new());
}

#[test]
fn startup_prefetches_usage_and_keeps_the_results_after_releasing_the_watch() {
    use meerkat_protocol::view::AccountUsageState;
    let world = FakeWorld::new();
    world.install();
    world.start();
    world.host.lock().unwrap().loading_usage = Some(Provider::Codex);
    let mut running = Running::new(world);
    running.start();
    let host = fake::host_id();
    let key = ResourceKey::AccountUsage(Provider::Codex);
    running.until("the pending background usage read", |state| {
        state
            .account_usage(&host, Provider::Codex)
            .is_some_and(|v| v.state == AccountUsageState::Loading)
    });
    assert!(running.state.watch_agent_usage(&host, Provider::Codex));
    {
        let mut fake = running.world.host.lock().unwrap();
        fake.loading_usage = None;
        fake.publish(&key);
    }
    running.until(
        "all Agent summaries cached with only the tooltip still watching",
        |state| {
            state
                .hosts
                .local()
                .unwrap()
                .watched()
                .iter()
                .filter(|k| matches!(k, ResourceKey::AccountUsage(_)))
                .eq([&key])
                && super::USAGE_AGENTS.iter().all(|p| {
                    state
                        .account_usage(&host, *p)
                        .is_some_and(|v| v.state == AccountUsageState::Ready)
                })
        },
    );
    running.state.unwatch_agent_usage(&host, Provider::Codex);
    running
        .state
        .apply(Action::PrefetchAccountUsage(host.clone()));
    assert!(
        !running
            .state
            .hosts
            .local()
            .unwrap()
            .watched()
            .contains(&key)
    );
    assert!(super::USAGE_AGENTS.iter().all(|p| {
        running
            .state
            .account_usage(&host, *p)
            .unwrap()
            .usage
            .is_some()
    }));
}

#[test]
fn startup_reads_the_services_start_at_login_once() {
    let world = FakeWorld::new();
    world.install();
    world.manager().set_auto_start(&world.spec, true).unwrap();
    world.start();
    let mark = world.mark();
    let mut running = Running::new(world);
    running.start();
    assert_eq!(running.ready(), (false, false));
    // Read with the installation as the service was brought up: nothing changed for it,
    // and the manager is not asked again later (never polled).
    running.until("start at login", |state| state.hosts.auto_start.is_some());
    assert_eq!(running.state.hosts.auto_start, Some(Ok(true)));
    assert_eq!(running.world.changes_since(mark), Vec::new());
    let asked = running.world.calls_since(mark).len();
    running.read();
    assert_eq!(running.world.calls_since(mark).len(), asked);
}

#[test]
fn a_service_that_answers_late_is_waited_for_on_the_retry_timer() {
    let world = FakeWorld::new();
    world.install();
    world.start();
    world.host.lock().unwrap().answering = false;
    let host = world.host.clone();
    let late = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(80));
        host.lock().unwrap().answering = true;
    });
    let mark = world.mark();
    let mut running = Running::new(world);
    running.start();
    late.join().unwrap();
    // It runs already: waited for, neither installed nor started again.
    assert_eq!(running.ready(), (false, false));
    running.read();
    assert_eq!(running.world.changes_since(mark), Vec::new());
}

#[test]
fn quitting_only_disconnects_and_the_service_runs_on() {
    let running = Running::connected();
    let Running {
        state,
        worker,
        world,
        ..
    } = running;
    assert_eq!(world.host.lock().unwrap().open_connections(), 1);
    let mark = world.mark();
    // What the app does on quit: State is flushed, then dropped with the worker.
    drop(worker);
    drop(state);
    assert_eq!(
        world.changes_since(mark),
        Vec::new(),
        "no stop, uninstall or restart"
    );
    assert!(
        world
            .backend
            .status_process(&world.paths().key)
            .is_running()
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while world.host.lock().unwrap().open_connections() > 0 {
        assert!(Instant::now() < deadline, "the connection stays open");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn writes_are_refused_while_the_service_is_down_and_go_once_it_is_back() {
    let mut running = Running::connected();
    let key = running.world.paths().key;
    // The service exits: its connections drop and nothing answers until it is back.
    running.world.backend.simulate_exit(&key, 1);
    running.world.host.lock().unwrap().drop_connections();
    running.until("the disconnect", |state| {
        state
            .hosts
            .local()
            .is_some_and(|local| local.connection_state == ConnectionState::Reconnecting)
    });
    running.state.apply(Action::HostOperation {
        host_id: fake::host_id(),
        operation: submit_input(),
    });
    assert_eq!(running.state.take_worker_commands(), []);
    assert_eq!(
        running.state.hosts.refused,
        Some(Refusal::Offline(ConnectionState::Reconnecting))
    );
    // Relaunched by its supervisor: the client reconnects by itself and writes go again.
    running.world.backend.simulate_relaunch(&key);
    running.until("the reconnect", |state| {
        state
            .hosts
            .local()
            .is_some_and(|local| local.connection_state == ConnectionState::Connected)
    });
    running.state.apply(Action::HostOperation {
        host_id: fake::host_id(),
        operation: submit_input(),
    });
    queued_ticket(&mut running.state);
}

#[test]
fn startup_reports_a_missing_host_and_installs_nothing() {
    let mut running = Running::new(FakeWorld::new());
    running.state.apply(Action::SetLanguage(
        meerkat_presentation::language::Language::English,
    ));
    running.state.start_hosts(LocalHostPolicy::Managed);
    running.until("not installed", |state| {
        state.hosts.local_setup == LocalSetup::NotInstalled
    });
    assert!(running.state.hosts.local().is_none());
    assert_eq!(running.world.changes_since(0), Vec::new());
}

#[test]
fn startup_starts_the_stopped_service() {
    let world = FakeWorld::new();
    world.install();
    let mut running = Running::new(world);
    running.start();
    assert_eq!(running.ready(), (false, true));
}

#[test]
fn startup_leaves_an_incompatible_service_alone() {
    let world = FakeWorld::new();
    world.install();
    world.start();
    world.host.lock().unwrap().incompatible = true;
    let mark = world.mark();
    let mut running = Running::new(world);
    running.start();
    assert!(matches!(
        running.state.hosts.local_setup,
        LocalSetup::Incompatible(_)
    ));
    assert!(running.state.hosts.local().is_none());
    assert_eq!(running.world.changes_since(mark), Vec::new());
}

#[test]
fn host_settings_change_through_the_protocol_only() {
    let world = FakeWorld::new();
    world.install();
    world.start();
    let mut running = Running::new(world);
    running.start();
    running.read();
    let mark = running.world.mark();
    running.state.apply(Action::UpdateHostSettings {
        host_id: fake::host_id(),
        patch: HostSettingsPatch {
            hide_claude_imports: Some(true),
            ..Default::default()
        },
    });
    let ticket = match running.state.hosts.take_commands().as_slice() {
        [command @ WorkerCommand::Operation { ticket, .. }] => {
            running.worker.send(command.clone());
            *ticket
        }
        other => panic!("expected one request, got {other:?}"),
    };
    running.until("the settings reply", |state| {
        state.hosts.operation(ticket).unwrap().status != OperationStatus::Queued
    });
    assert!(matches!(
        &running.state.hosts.operation(ticket).unwrap().status,
        OperationStatus::Replied(payload) if matches!(**payload, ClientReplyPayload::SettingsUpdate(_))
    ));
    let received = running.world.host.lock().unwrap().received.clone();
    assert!(received.iter().any(|operation| matches!(
        operation,
        ClientOperation::UpdateSettings {
            expected_revision: 7,
            ..
        }
    )));
    // No OS service call and no Host file written by the desktop.
    assert_eq!(running.world.changes_since(mark), Vec::new());
    assert!(!running.world.config_dir().join("host.sqlite3").exists());
}

#[test]
fn an_input_whose_reply_was_lost_is_looked_up_not_sent_again() {
    let world = FakeWorld::new();
    world.install();
    world.start();
    world.host.lock().unwrap().drop_next_submit = true;
    let mut running = Running::new(world);
    running.start();
    running.read();
    running.state.apply(Action::HostOperation {
        host_id: fake::host_id(),
        operation: submit_input(),
    });
    let ticket = match running.state.hosts.take_commands().as_slice() {
        [command @ WorkerCommand::Operation { ticket, .. }] => {
            running.worker.send(command.clone());
            *ticket
        }
        other => panic!("expected one request, got {other:?}"),
    };
    running.until("the input lookup", |state| {
        matches!(
            state.hosts.operation(ticket).unwrap().status,
            OperationStatus::Resolved(_) | OperationStatus::Unresolved(_)
        )
    });
    assert!(matches!(
        &running.state.hosts.operation(ticket).unwrap().status,
        OperationStatus::Resolved(record) if record.status == InputState::Accepted
    ));
    assert_eq!(running.world.host.lock().unwrap().submits(), 1);
}

#[test]
fn an_input_lost_across_a_host_restart_stays_unknown() {
    let world = FakeWorld::new();
    world.install();
    world.start();
    {
        let mut host = world.host.lock().unwrap();
        host.drop_next_submit = true;
        host.restart_after_drop = true;
    }
    let mut running = Running::new(world);
    running.start();
    running.read();
    running.state.apply(Action::HostOperation {
        host_id: fake::host_id(),
        operation: submit_input(),
    });
    let ticket = match running.state.hosts.take_commands().as_slice() {
        [command @ WorkerCommand::Operation { ticket, .. }] => {
            running.worker.send(command.clone());
            *ticket
        }
        other => panic!("expected one request, got {other:?}"),
    };
    running.until("the input lookup", |state| {
        matches!(
            state.hosts.operation(ticket).unwrap().status,
            OperationStatus::Resolved(_) | OperationStatus::Unresolved(_)
        )
    });
    assert!(matches!(
        &running.state.hosts.operation(ticket).unwrap().status,
        OperationStatus::Unresolved(reason) if reason.contains("EpochChanged")
    ));
    let local = running.state.hosts.local().unwrap();
    assert_eq!(local.client.epoch().as_str(), "epoch-2");
    let host = running.world.host.lock().unwrap();
    assert_eq!(host.submits(), 1);
    // The new run was not even asked: the client refused the old run's lookup.
    assert!(!host.received.iter().any(|operation| matches!(
        operation,
        ClientOperation::Sessions(meerkat_protocol::view::SessionOperation::ReadInput { .. })
    )));
}

#[test]
fn start_at_login_goes_through_the_service_manager() {
    let world = FakeWorld::new();
    world.install();
    world.start();
    let mut running = Running::new(world);
    running.start();
    running.until("start at login read", |state| {
        state.hosts.auto_start == Some(Ok(false))
    });
    let mark = running.world.mark();
    running
        .state
        .apply(Action::SetupLocalHost(LocalSetupAction::SetAutoStart(true)));
    running.until("start at login", |state| {
        state.hosts.auto_start == Some(Ok(true))
    });
    assert!(matches!(
        running.world.changes_since(mark).as_slice(),
        [meerkat_service_manager::testing::BackendCall::SetAutoStart { enabled: true, .. }]
    ));
    // The Host was not asked to change anything for it.
    let received = running.world.host.lock().unwrap().received.clone();
    assert!(
        !received.iter().any(|operation| operation.requires_epoch()),
        "{received:?}"
    );
}

impl Running {
    /// A running world with the local Host connected and its root projection read.
    fn connected() -> Self {
        let world = FakeWorld::new();
        world.install();
        world.start();
        let mut running = Running::new(world);
        running.start();
        running.read();
        running
    }

    /// The local slot's cached `key`, as last re-read.
    fn cached(state: &State, key: &ResourceKey) -> Option<CachedResource> {
        state.hosts.local()?.read_model.get(key).cloned()
    }

    /// The conversation page as State holds it: the fake Host numbers its reads.
    fn page(state: &State) -> Option<(u64, bool)> {
        let cached = Self::cached(state, &conversation())?;
        match cached.payload.as_ref() {
            ClientReplyPayload::Acknowledged(read) => Some((read.revision?, cached.stale)),
            other => panic!("unexpected page {other:?}"),
        }
    }
}

#[test]
fn a_watched_session_is_read_and_read_again_when_it_changes() {
    let mut running = Running::connected();
    let host = fake::host_id();
    running
        .state
        .hosts
        .watch(&host, vec![conversation()])
        .unwrap();
    running.until("the conversation page", |state| {
        Running::page(state).is_some_and(|(_, stale)| !stale)
    });
    let (first, _) = Running::page(&running.state).unwrap();
    running.world.host.lock().unwrap().publish(&conversation());
    running.until("the page read again", |state| {
        Running::page(state).is_some_and(|(read, stale)| read > first && !stale)
    });
    assert_eq!(
        running
            .world
            .host
            .lock()
            .unwrap()
            .subscribes(&conversation()),
        1
    );
}

#[test]
fn an_unwatched_session_is_dropped_and_not_read_or_subscribed_again() {
    let mut running = Running::connected();
    let host = fake::host_id();
    running
        .state
        .hosts
        .watch(&host, vec![conversation()])
        .unwrap();
    running.until("the conversation page", |state| {
        Running::page(state).is_some()
    });
    running.state.hosts.unwatch(&host, vec![conversation()]);
    assert!(Running::page(&running.state).is_none());
    let unsubscribed = |host: &fake::FakeHost| {
        host.received.iter().any(|operation| {
            matches!(
                operation,
                ClientOperation::Subscriptions(SubscriptionOperation::Unsubscribe { .. })
            )
        })
    };
    let world = running.world.host.clone();
    running.until("the unsubscribe", move |_| {
        unsubscribed(&world.lock().unwrap())
    });
    let reads = running
        .world
        .host
        .lock()
        .unwrap()
        .conversation_reads(&fake::session());
    // A change is not read, and a reconnect subscribes the defaults alone.
    running.world.host.lock().unwrap().publish(&conversation());
    running.world.host.lock().unwrap().drop_connections();
    let world = running.world.host.clone();
    let root = ResourceKey::Global(GlobalResource::Root);
    running.until("the defaults watched again", move |state| {
        world.lock().unwrap().subscribes(&root) >= 2
            && state
                .hosts
                .local()
                .is_some_and(|local| !local.read_model.is_stale())
    });
    let host = running.world.host.lock().unwrap();
    assert_eq!(host.subscribes(&conversation()), 1);
    assert_eq!(host.conversation_reads(&fake::session()), reads);
    assert!(Running::page(&running.state).is_none());
}

#[test]
fn watches_come_back_after_a_reconnect_to_a_new_host_run() {
    let mut running = Running::connected();
    let host = fake::host_id();
    running
        .state
        .hosts
        .watch(&host, vec![conversation()])
        .unwrap();
    running.until("the conversation page", |state| {
        Running::page(state).is_some()
    });
    {
        let mut fake = running.world.host.lock().unwrap();
        fake.identity.epoch = Epoch::new("epoch-2").unwrap();
        fake.drop_connections();
    }
    running.until("the page of the new run", |state| {
        Running::cached(state, &conversation())
            .is_some_and(|cached| cached.identity.epoch.as_str() == "epoch-2" && !cached.stale)
    });
    assert_eq!(
        running
            .world
            .host
            .lock()
            .unwrap()
            .subscribes(&conversation()),
        2
    );
}

#[test]
fn a_watch_asked_while_offline_is_applied_once_the_host_answers() {
    let mut running = Running::connected();
    let host = fake::host_id();
    {
        let mut fake = running.world.host.lock().unwrap();
        fake.answering = false;
        fake.drop_connections();
    }
    running.until("the connection lost", |state| {
        state
            .hosts
            .local()
            .is_some_and(|local| local.connection_state == ConnectionState::Reconnecting)
    });
    running
        .state
        .hosts
        .watch(&host, vec![conversation()])
        .unwrap();
    for command in running.state.take_worker_commands() {
        running.worker.send(command);
    }
    running.world.host.lock().unwrap().answering = true;
    running.until("the conversation page", |state| {
        Running::page(state).is_some_and(|(_, stale)| !stale)
    });
    assert_eq!(
        running
            .world
            .host
            .lock()
            .unwrap()
            .subscribes(&conversation()),
        1
    );
}

#[test]
fn watches_are_applied_to_the_client_of_a_new_setup() {
    let mut running = Running::connected();
    let host = fake::host_id();
    running
        .state
        .hosts
        .watch(&host, vec![conversation()])
        .unwrap();
    running.until("the conversation page", |state| {
        Running::page(state).is_some()
    });
    // The endpoint turns incompatible: that client stops; a later setup makes a new one.
    {
        let mut fake = running.world.host.lock().unwrap();
        fake.incompatible = true;
        fake.drop_connections();
    }
    running.until("the incompatible Host", |state| {
        matches!(state.hosts.local_setup, LocalSetup::Incompatible(_))
    });
    running.world.host.lock().unwrap().incompatible = false;
    running
        .state
        .apply(Action::SetupLocalHost(LocalSetupAction::Connect));
    let world = running.world.host.clone();
    running.until("the watch on the new client", move |state| {
        world.lock().unwrap().subscribes(&conversation()) == 2
            && Running::page(state).is_some_and(|(_, stale)| !stale)
    });
}

#[test]
fn unwatching_part_of_a_watch_keeps_the_rest_watched() {
    let mut running = Running::connected();
    let host = fake::host_id();
    let queue = ResourceKey::Session {
        session: fake::session(),
        resource: SessionResource::Queue,
    };
    running
        .state
        .hosts
        .watch(&host, vec![conversation(), queue.clone()])
        .unwrap();
    running.until("both resources", |state| {
        Running::page(state).is_some() && Running::cached(state, &queue).is_some()
    });
    running.state.hosts.unwatch(&host, vec![conversation()]);
    // The queue alone is watched again, then the watch of both is released.
    let world = running.world.host.clone();
    let watched_again = queue.clone();
    running.until("the queue watched alone", move |_| {
        let host = world.lock().unwrap();
        host.subscribes(&watched_again) == 2
            && host.received.iter().any(|operation| {
                matches!(
                    operation,
                    ClientOperation::Subscriptions(SubscriptionOperation::Unsubscribe { .. })
                )
            })
    });
    assert_eq!(
        running
            .world
            .host
            .lock()
            .unwrap()
            .subscribes(&conversation()),
        1
    );
    assert!(Running::page(&running.state).is_none());
    assert!(Running::cached(&running.state, &queue).is_some());
    // Beside what the conversation window watches of every Host.
    let listing = super::sessions::listing_keys(true);
    let watched: Vec<_> = (running.state.hosts.local().unwrap().watched().iter())
        .filter(|key| !listing.contains(key))
        .cloned()
        .collect();
    assert_eq!(watched, [queue]);
}

#[test]
fn local_setup_states_are_reported_and_an_explicit_start_is_queued() {
    use crate::host_setup::LocalSetupEvent;
    let (mut state, _directory) = state();
    state.apply(Action::SetLanguage(
        meerkat_presentation::language::Language::English,
    ));
    state.start_hosts(LocalHostPolicy::Managed);
    state.take_worker_commands();
    state.apply(Action::LocalSetup(LocalSetupEvent::NotInstalled));
    assert_eq!(state.hosts.local_setup, LocalSetup::NotInstalled);
    assert_eq!(
        state.local_host_problem().as_deref(),
        Some("Local Host is unavailable; its service or program may have been removed.")
    );
    state.apply(Action::LocalSetup(LocalSetupEvent::Mismatch {
        host_revision: 9,
        host_version: "9.9.9".into(),
    }));
    assert_eq!(
        state.hosts.local_setup,
        LocalSetup::Mismatch {
            host_revision: 9,
            host_version: "9.9.9".into()
        }
    );
    state.apply(Action::LocalSetup(LocalSetupEvent::Stopped));
    assert_eq!(state.hosts.local_setup, LocalSetup::Stopped);
    // Start is asked for explicitly, not by Connect's rules.
    state.apply(Action::SetupLocalHost(LocalSetupAction::Start));
    assert_eq!(
        state.take_worker_commands(),
        [WorkerCommand::Setup(LocalSetupAction::Start)]
    );
    assert!(matches!(state.hosts.local_setup, LocalSetup::Working(_)));
}

#[test]
fn launch_and_stop_on_quit_settings_are_kept_in_the_config() {
    let (mut state, _directory) = state();
    assert!(state.config.launch_local_host && !state.config.stop_local_host_on_quit);
    state.apply(Action::SetLaunchLocalHost(false));
    state.apply(Action::SetStopLocalHostOnQuit(true));
    assert!(!state.config.launch_local_host && state.config.stop_local_host_on_quit);
}

#[test]
fn the_release_is_checked_once_per_run_after_the_local_host_connects() {
    let (mut state, _directory) = state();
    state.start_hosts(LocalHostPolicy::Managed);
    state.take_worker_commands();
    assert_eq!(state.hosts.release, crate::hosts::LocalRelease::Unknown);
    state.apply(Action::LocalSetup(LocalSetupEvent::Connected {
        welcome: welcome(fake::EPOCH),
        installed: false,
        started: false,
    }));
    assert!(
        state
            .take_worker_commands()
            .contains(&WorkerCommand::CheckHostRelease)
    );
    assert_eq!(state.hosts.release, crate::hosts::LocalRelease::Checking);
    // A reconnect in the same run does not check again.
    state.apply(Action::HostRelease(
        crate::hosts::ReleaseEvent::BundleChecked(Ok(None)),
    ));
    state.apply(Action::LocalSetup(LocalSetupEvent::Connected {
        welcome: welcome("run-2"),
        installed: false,
        started: false,
    }));
    assert!(
        !state
            .take_worker_commands()
            .contains(&WorkerCommand::CheckHostRelease)
    );
    assert_eq!(state.hosts.release, crate::hosts::LocalRelease::UpToDate);
}

#[test]
fn without_the_startup_check_only_the_button_checks_the_bundle() {
    // Development builds run with it off (`ReleaseEnv::check_at_startup`).
    let (mut state, _directory) = state();
    state.hosts.set_startup_release_check(false);
    state.start_hosts(LocalHostPolicy::Managed);
    state.take_worker_commands();
    state.apply(Action::LocalSetup(LocalSetupEvent::Connected {
        welcome: welcome(fake::EPOCH),
        installed: false,
        started: false,
    }));
    assert!(
        !state
            .take_worker_commands()
            .contains(&WorkerCommand::CheckHostRelease)
    );
    assert_eq!(state.hosts.release, crate::hosts::LocalRelease::Unknown);
    // "检查随包版本" still checks.
    state.apply(Action::CheckHostRelease);
    assert_eq!(
        state.take_worker_commands(),
        [WorkerCommand::CheckHostRelease]
    );
}

#[test]
fn a_remote_host_connecting_does_not_check_the_release() {
    let (mut state, _directory) = state();
    state.start_hosts(LocalHostPolicy::Managed);
    state.take_worker_commands();
    super::multi_host_tests::connect_remote(&mut state);
    assert!(
        !state
            .take_worker_commands()
            .contains(&WorkerCommand::CheckHostRelease)
    );
}

#[test]
fn a_bundle_check_failure_is_shown_as_failed_not_up_to_date() {
    use crate::host_package::{CheckFailure, ReleaseEvent};
    use crate::hosts::LocalRelease;
    use meerkat_presentation::language::Locale;
    let (mut state, _directory) = connected(fake::EPOCH);
    assert_eq!(state.hosts.release, LocalRelease::Checking);
    let failure = CheckFailure::Other("missing bundle".into());
    state.apply(Action::HostRelease(ReleaseEvent::BundleChecked(Err(
        failure.clone(),
    ))));
    assert_eq!(state.hosts.release, LocalRelease::CheckFailed(failure));
    for installed in [true, false] {
        assert_eq!(
            crate::operation_text::local_release(&state.hosts.release, installed, Locale::English),
            Some(("Cannot check for updates: missing bundle".to_owned(), true))
        );
        assert_eq!(
            crate::operation_text::local_release(&state.hosts.release, installed, Locale::Chinese),
            Some(("无法检查更新：missing bundle".to_owned(), true))
        );
    }
}

#[test]
fn an_unverified_file_waits_for_confirmation_and_queues_nothing_to_run() {
    use crate::host_package::{Acquire, ReleaseEvent, StagedFile, Verification};
    let (mut state, _directory) = connected(fake::EPOCH);
    // The check at startup ends first.
    state.apply(Action::HostRelease(ReleaseEvent::BundleChecked(Ok(None))));
    state
        .hosts
        .acquire(Acquire::File("/somewhere/meerkat-host".into()));
    assert_eq!(state.hosts.release, crate::hosts::LocalRelease::Fetching);
    assert_eq!(
        state.take_worker_commands(),
        [WorkerCommand::AcquireHost(Acquire::File(
            "/somewhere/meerkat-host".into()
        ))]
    );
    let staged = StagedFile {
        dir: "/staging/host-1".into(),
        executable: "/staging/host-1/meerkat-host".into(),
        hook: None,
        sha256: "0".repeat(64),
        verification: Verification::Unverified,
    };
    state.apply(Action::HostRelease(ReleaseEvent::NeedsConfirmation(
        staged.clone(),
    )));
    assert_eq!(
        state.hosts.release,
        crate::hosts::LocalRelease::NeedsConfirmation(staged)
    );
    // Showing the file for confirmation runs nothing and asks the worker for nothing.
    assert_eq!(state.take_worker_commands(), []);
}

#[test]
fn release_state_is_not_lost_to_checks_or_late_answers() {
    use crate::host_package::{Acquire, ReleaseEvent, StagedFile, Verification};
    use crate::hosts::LocalRelease;
    let (mut state, _directory) = connected(fake::EPOCH);
    assert_eq!(state.hosts.release, LocalRelease::Checking);
    // An acquisition is not started over a check on its way.
    state.take_worker_commands();
    state.hosts.acquire(Acquire::File("/a".into()));
    assert_eq!(state.hosts.release, LocalRelease::Checking);
    assert_eq!(state.take_worker_commands(), []);
    state.apply(Action::HostRelease(ReleaseEvent::BundleChecked(Ok(None))));

    state.hosts.acquire(Acquire::File("/a".into()));
    state.take_worker_commands();
    // A late check answer, and a second acquisition, change nothing while fetching.
    state.apply(Action::HostRelease(ReleaseEvent::BundleChecked(Ok(None))));
    assert_eq!(state.hosts.release, LocalRelease::Fetching);
    state.hosts.acquire(Acquire::File("/b".into()));
    state.hosts.check_release();
    assert_eq!(state.take_worker_commands(), []);

    let staged = StagedFile {
        dir: "/s/host-1".into(),
        executable: "/s/host-1/meerkat-host".into(),
        hook: None,
        sha256: "0".repeat(64),
        verification: Verification::Unverified,
    };
    state.apply(Action::HostRelease(ReleaseEvent::NeedsConfirmation(
        staged.clone(),
    )));
    // The check button does not throw away the pending confirmation, nor a late answer.
    state.hosts.check_release();
    state.apply(Action::HostRelease(ReleaseEvent::BundleChecked(Ok(None))));
    assert_eq!(state.take_worker_commands(), []);
    assert_eq!(state.hosts.release, LocalRelease::NeedsConfirmation(staged));
}

#[cfg(unix)]
#[test]
fn install_through_the_worker_connects_and_consumes_the_staged_package() {
    use crate::host_package::ReleaseEvent;
    use crate::host_setup::SetupStep;
    use crate::hosts::LocalRelease;
    let world = FakeWorld::new();
    let package = world.package("0.2.0");
    let staged_dir = package.staged.dir.clone();
    let mut options = WorkerOptions::new(world.env(), fake::remote_env(Vec::new()));
    options.release.staging_root = Some(world.staging_root());
    let mut running = Running::with(world, options);
    // Nothing is installed: setup stops there and waits for the user.
    running.state.start_hosts(LocalHostPolicy::Managed);
    running.until("nothing installed", |state| {
        state.hosts.local_setup == LocalSetup::NotInstalled
    });
    running.state.hosts.release = LocalRelease::Fetching;
    running
        .state
        .apply(Action::HostRelease(ReleaseEvent::Ready(package.clone())));
    running
        .state
        .apply(Action::SetupLocalHost(LocalSetupAction::Install(package)));
    assert_eq!(
        running.state.hosts.local_setup,
        LocalSetup::Working(SetupStep::Installing)
    );
    running.until("the installed Host", |state| {
        matches!(state.hosts.local_setup, LocalSetup::Ready { .. })
    });
    assert_eq!(running.ready(), (true, true));
    running.until("the package consumed", |state| {
        state.hosts.release == LocalRelease::UpToDate
    });
    assert!(!staged_dir.exists());
}

#[cfg(unix)]
#[test]
fn a_package_outside_staging_is_refused_and_left_alone() {
    let world = FakeWorld::new();
    let package = world.package("0.2.0");
    let mut options = WorkerOptions::new(world.env(), fake::remote_env(Vec::new()));
    // Another staging root than the one the package lives in.
    options.release.staging_root = Some(world.staging_root().join("elsewhere"));
    let mut running = Running::with(world, options);
    running.state.start_hosts(LocalHostPolicy::Managed);
    running.until("nothing installed", |state| {
        state.hosts.local_setup == LocalSetup::NotInstalled
    });
    running
        .state
        .apply(Action::SetupLocalHost(LocalSetupAction::Install(
            package.clone(),
        )));
    running.until("a refusal", |state| {
        matches!(state.hosts.local_setup, LocalSetup::Failed(_))
    });
    assert!(package.staged.executable.exists());
    assert_eq!(running.world.changes_since(0), Vec::new());
}

#[test]
fn changes_to_the_host_are_one_at_a_time_and_busy_waits_for_the_user() {
    use crate::host_setup::{Pending, SetupStep};
    let (mut state, _directory) = connected(fake::EPOCH);
    state.take_worker_commands();
    state.apply(Action::SetupLocalHost(LocalSetupAction::Stop {
        cancel_running: false,
    }));
    assert_eq!(
        state.hosts.local_setup,
        LocalSetup::Working(SetupStep::Stopping)
    );
    // A second ask while the first runs queues nothing.
    state.apply(Action::SetupLocalHost(LocalSetupAction::Restart {
        cancel_running: false,
    }));
    assert_eq!(
        state.take_worker_commands(),
        [WorkerCommand::Setup(LocalSetupAction::Stop {
            cancel_running: false
        })]
    );
    state.apply(Action::LocalSetup(LocalSetupEvent::Busy {
        pending: Pending::Stop,
        reasons: vec!["turn_running".into()],
    }));
    assert_eq!(
        state.hosts.local_setup,
        LocalSetup::Busy {
            pending: Pending::Stop,
            reasons: vec!["turn_running".into()]
        }
    );
    // The user's word: now it is asked again, cancelling.
    state.apply(Action::SetupLocalHost(LocalSetupAction::Stop {
        cancel_running: true,
    }));
    assert!(matches!(state.hosts.local_setup, LocalSetup::Working(_)));
    assert_eq!(state.take_worker_commands().len(), 1);
}

#[cfg(unix)]
#[test]
fn a_declined_package_is_discarded_and_the_release_forgets_it() {
    use crate::host_package::{Acquire, ReleaseEvent};
    use crate::hosts::LocalRelease;
    let world = FakeWorld::new();
    let package = world.package("0.2.0");
    let (mut state, _directory) = connected(fake::EPOCH);
    state.apply(Action::HostRelease(ReleaseEvent::BundleChecked(Ok(None))));
    state.hosts.release = LocalRelease::Ready(package.clone());
    state.take_worker_commands();
    state
        .hosts
        .acquire(Acquire::Discard(package.staged.clone()));
    assert_eq!(state.hosts.release, LocalRelease::Unknown);
    assert_eq!(
        state.take_worker_commands(),
        [WorkerCommand::AcquireHost(Acquire::Discard(
            package.staged.clone()
        ))]
    );
    // Nothing staged: nothing to discard.
    state
        .hosts
        .acquire(Acquire::Discard(package.staged.clone()));
    assert_eq!(state.take_worker_commands(), []);
    // The worker's answer changes nothing.
    state.apply(Action::HostRelease(ReleaseEvent::Discarded));
    assert_eq!(state.hosts.release, LocalRelease::Unknown);
}

#[cfg(unix)]
#[test]
fn replace_is_only_accepted_for_a_host_of_an_older_revision() {
    let (mut state, _directory) = connected(fake::EPOCH);
    state.take_worker_commands();
    let world = FakeWorld::new();
    let package = world.package("0.2.0");
    // A connected current Host: refused.
    state.apply(Action::SetupLocalHost(LocalSetupAction::Replace(
        package.clone(),
    )));
    assert_eq!(state.take_worker_commands(), []);
    assert!(matches!(state.hosts.local_setup, LocalSetup::Ready { .. }));
    // Another revision that is not older: refused.
    state.apply(Action::LocalSetup(LocalSetupEvent::Mismatch {
        host_revision: 99,
        host_version: "9.9.9".into(),
    }));
    state.apply(Action::SetupLocalHost(LocalSetupAction::Replace(
        package.clone(),
    )));
    assert_eq!(state.take_worker_commands(), []);
    // An older one: accepted.
    state.apply(Action::LocalSetup(LocalSetupEvent::Mismatch {
        host_revision: 0,
        host_version: "0.0.1".into(),
    }));
    state.apply(Action::SetupLocalHost(LocalSetupAction::Replace(
        package.clone(),
    )));
    assert_eq!(
        state.take_worker_commands(),
        [WorkerCommand::Setup(LocalSetupAction::Replace(package))]
    );
}

#[test]
fn a_stopped_host_shows_offline_not_reconnecting_and_ready_again_when_started_elsewhere() {
    use meerkat_client::ConnectionState;
    let mut running = Running::connected();
    running
        .state
        .apply(Action::SetupLocalHost(LocalSetupAction::Stop {
            cancel_running: false,
        }));
    running.until("the Host stopped", |state| {
        state.hosts.local_setup == LocalSetup::Stopped
    });
    // The closed client shows no reconnecting while nothing runs.
    let settle = Instant::now() + Duration::from_millis(100);
    running.until("a quiet moment", |_| Instant::now() > settle);
    assert_eq!(
        running.state.hosts.local().unwrap().connection_state,
        ConnectionState::Closed
    );
    assert_eq!(running.state.hosts.local_setup, LocalSetup::Stopped);
    // Started some other way (a terminal's `meerkat-host start`): the desktop notices and
    // connects, without starting anything itself.
    running.world.start();
    running.until("the Host back", |state| {
        matches!(state.hosts.local_setup, LocalSetup::Ready { .. })
    });
    assert_eq!(
        running.state.hosts.local().unwrap().connection_state,
        ConnectionState::Connected
    );
}

// Settings → Hosts → This computer: what the page asks, as Actions on State.

fn staged(name: &str) -> crate::host_package::StagedFile {
    crate::host_package::StagedFile {
        dir: format!("/staging/{name}").into(),
        executable: format!("/staging/{name}/meerkat-host").into(),
        hook: None,
        sha256: "0".repeat(64),
        verification: crate::host_package::Verification::Unverified,
    }
}

fn package(name: &str, version: &str) -> crate::host_package::HostPackage {
    crate::host_package::HostPackage {
        staged: staged(name),
        version: version.into(),
        protocol_revision: meerkat_protocol::view::ProtocolRevision::CURRENT.0,
    }
}

#[test]
fn not_installed_offers_bundled_and_file_install() {
    use crate::host_package::{Acquire, ReleaseEvent};
    use crate::hosts::LocalRelease;
    let (mut state, _directory) = state();
    state.start_hosts(LocalHostPolicy::Managed);
    state.take_worker_commands();
    state.apply(Action::LocalSetup(LocalSetupEvent::NotInstalled));
    // Bundled: stages the bundled executable and installs it when ready.
    state.apply(Action::InstallBundledHost);
    assert_eq!(
        state.take_worker_commands(),
        [WorkerCommand::AcquireHost(Acquire::Bundled)]
    );
    let ready = package("host-1", "0.2.0");
    state.apply(Action::HostRelease(ReleaseEvent::Ready(ready.clone())));
    assert_eq!(
        state.take_worker_commands(),
        [WorkerCommand::Setup(LocalSetupAction::Install(
            ready.clone()
        ))]
    );
    assert_eq!(
        state.hosts.local_setup,
        LocalSetup::Working(crate::host_setup::SetupStep::Installing)
    );
    // From a file: the same, from the file's staging.
    state.apply(Action::LocalSetup(LocalSetupEvent::NotInstalled));
    state.hosts.release = LocalRelease::Unknown;
    state.apply(Action::AcquireHost(Acquire::File(
        "/tmp/meerkat-host".into(),
    )));
    assert_eq!(
        state.take_worker_commands(),
        [WorkerCommand::AcquireHost(Acquire::File(
            "/tmp/meerkat-host".into()
        ))]
    );
    state.apply(Action::HostRelease(ReleaseEvent::Ready(ready.clone())));
    assert_eq!(
        state.take_worker_commands(),
        [WorkerCommand::Setup(LocalSetupAction::Install(ready))]
    );
}

#[test]
fn busy_confirmation_force_sends_cancel_running() {
    use crate::host_setup::Pending;
    let (mut state, _directory) = connected(fake::EPOCH);
    let package = package("host-1", "0.2.0");
    for (pending, forced) in [
        (
            Pending::Stop,
            LocalSetupAction::Stop {
                cancel_running: true,
            },
        ),
        (
            Pending::Restart,
            LocalSetupAction::Restart {
                cancel_running: true,
            },
        ),
        (
            Pending::Upgrade(package.clone()),
            LocalSetupAction::Upgrade {
                package: package.clone(),
                cancel_running: true,
            },
        ),
    ] {
        state.apply(Action::LocalSetup(LocalSetupEvent::Busy {
            pending,
            reasons: vec!["turn_running".into()],
        }));
        state.apply(Action::ForceHostBusy);
        assert_eq!(state.take_worker_commands(), [WorkerCommand::Setup(forced)]);
        assert!(matches!(state.hosts.local_setup, LocalSetup::Working(_)));
        // The forced change ended; back to the Host as connected.
        state.apply(Action::LocalSetup(LocalSetupEvent::Connected {
            welcome: welcome(fake::EPOCH),
            installed: false,
            started: false,
        }));
        state.take_worker_commands();
    }
    // Forcing nothing busy asks nothing.
    state.apply(Action::ForceHostBusy);
    assert_eq!(state.take_worker_commands(), []);
}

#[test]
fn cancelling_a_busy_host_restores_the_state_before_without_reconnecting() {
    use crate::host_setup::Pending;
    let (mut state, _directory) = connected(fake::EPOCH);
    let before = state.hosts.local_setup.clone();
    assert!(matches!(before, LocalSetup::Ready { .. }));
    state.apply(Action::SetupLocalHost(LocalSetupAction::Stop {
        cancel_running: false,
    }));
    state.take_worker_commands();
    state.apply(Action::LocalSetup(LocalSetupEvent::Busy {
        pending: Pending::Stop,
        reasons: vec!["turn_running".into()],
    }));
    state.apply(Action::CancelHostBusy);
    assert_eq!(state.hosts.local_setup, before);
    assert_eq!(state.take_worker_commands(), []);
    // Forcing and then being busy again still goes back to the first state.
    state.apply(Action::SetupLocalHost(LocalSetupAction::Stop {
        cancel_running: false,
    }));
    state.apply(Action::LocalSetup(LocalSetupEvent::Busy {
        pending: Pending::Stop,
        reasons: vec!["turn_running".into()],
    }));
    state.apply(Action::ForceHostBusy);
    state.apply(Action::LocalSetup(LocalSetupEvent::Busy {
        pending: Pending::Stop,
        reasons: vec!["approval_pending".into()],
    }));
    state.apply(Action::CancelHostBusy);
    assert_eq!(state.hosts.local_setup, before);
}

#[test]
fn unverified_file_needs_confirmation_before_probe() {
    use crate::host_package::{Acquire, ReleaseEvent};
    use crate::hosts::LocalRelease;
    let (mut state, _directory) = state();
    state.start_hosts(LocalHostPolicy::Managed);
    state.apply(Action::LocalSetup(LocalSetupEvent::NotInstalled));
    state.take_worker_commands();
    state.apply(Action::AcquireHost(Acquire::File(
        "/tmp/meerkat-host".into(),
    )));
    state.take_worker_commands();
    let file = staged("host-1");
    state.apply(Action::HostRelease(ReleaseEvent::NeedsConfirmation(
        file.clone(),
    )));
    // Nothing is probed or installed until the user says so.
    assert_eq!(state.take_worker_commands(), []);
    assert_eq!(state.hosts.local_setup, LocalSetup::NotInstalled);
    // "仍然安装": the worker probes it, and the ready package is installed.
    state.apply(Action::AcquireHost(Acquire::ConfirmUnverified(
        file.clone(),
    )));
    assert_eq!(
        state.take_worker_commands(),
        [WorkerCommand::AcquireHost(Acquire::ConfirmUnverified(
            file.clone()
        ))]
    );
    let ready = crate::host_package::HostPackage {
        staged: file.clone(),
        version: "0.2.0".into(),
        protocol_revision: meerkat_protocol::view::ProtocolRevision::CURRENT.0,
    };
    state.apply(Action::HostRelease(ReleaseEvent::Ready(ready.clone())));
    assert_eq!(
        state.take_worker_commands(),
        [WorkerCommand::Setup(LocalSetupAction::Install(ready))]
    );
    // "取消": the file is dropped and nothing is installed after it.
    let (mut state, _second) = self::state();
    state.start_hosts(LocalHostPolicy::Managed);
    state.apply(Action::LocalSetup(LocalSetupEvent::NotInstalled));
    state.apply(Action::AcquireHost(Acquire::File(
        "/tmp/meerkat-host".into(),
    )));
    state.apply(Action::HostRelease(ReleaseEvent::NeedsConfirmation(
        file.clone(),
    )));
    state.take_worker_commands();
    state.apply(Action::AcquireHost(Acquire::Discard(file.clone())));
    assert_eq!(
        state.take_worker_commands(),
        [WorkerCommand::AcquireHost(Acquire::Discard(file))]
    );
    assert_eq!(state.hosts.release, LocalRelease::Unknown);
}

#[test]
fn mismatch_older_offers_stop_and_update_newer_asks_for_desktop_update() {
    let (mut state, _directory) = state();
    state.start_hosts(LocalHostPolicy::Managed);
    state.take_worker_commands();
    let package = package("host-1", "0.2.0");
    let current = meerkat_protocol::view::ProtocolRevision::CURRENT.0;
    state.apply(Action::LocalSetup(LocalSetupEvent::Mismatch {
        host_revision: current - 1,
        host_version: "0.0.1".into(),
    }));
    assert!(state.hosts.host_is_older());
    assert_eq!(
        state.hosts.package_action(&package),
        Some(LocalSetupAction::Replace(package.clone()))
    );
    state.apply(Action::LocalSetup(LocalSetupEvent::Mismatch {
        host_revision: current + 1,
        host_version: "9.9.9".into(),
    }));
    assert!(!state.hosts.host_is_older());
    // A newer Host is never replaced: the page asks to update Meerkat.
    assert_eq!(state.hosts.package_action(&package), None);
    state.apply(Action::SetupLocalHost(LocalSetupAction::Replace(
        package.clone(),
    )));
    assert_eq!(state.take_worker_commands(), []);
}

#[test]
fn version_shown_is_the_handshake_version() {
    let (mut state, _directory) = state();
    assert_eq!(state.hosts.local_version(), None);
    state.start_hosts(LocalHostPolicy::Managed);
    state.take_worker_commands();
    let mut hello = welcome(fake::EPOCH);
    hello.identity.service_version = "7.8.9-handshake".into();
    state.apply(Action::LocalSetup(LocalSetupEvent::Connected {
        welcome: hello,
        installed: false,
        started: false,
    }));
    assert_eq!(state.hosts.local_version(), Some("7.8.9-handshake"));
}

#[test]
fn acquiring_and_discarding_wait_while_a_change_to_the_host_runs() {
    use crate::host_package::{Acquire, ReleaseEvent};
    use crate::hosts::LocalRelease;
    let (mut state, _directory) = connected(fake::EPOCH);
    state.apply(Action::HostRelease(ReleaseEvent::BundleChecked(Ok(None))));
    let ready = package("host-1", "0.2.0");
    state.hosts.release = LocalRelease::Ready(ready.clone());
    state.apply(Action::SetupLocalHost(LocalSetupAction::Stop {
        cancel_running: false,
    }));
    state.take_worker_commands();
    state.apply(Action::AcquireHost(Acquire::File(
        "/tmp/meerkat-host".into(),
    )));
    state.apply(Action::AcquireHost(Acquire::Discard(ready.staged.clone())));
    assert_eq!(state.take_worker_commands(), []);
    assert_eq!(state.hosts.release, LocalRelease::Ready(ready));
}

#[test]
fn the_consumed_package_retires_only_its_own_offer() {
    use crate::hosts::LocalRelease;
    let (mut state, _directory) = connected(fake::EPOCH);
    let installed = package("host-1", "0.2.0");
    let newer = package("host-2", "0.3.0");
    state.hosts.release = LocalRelease::Ready(newer.clone());
    state.apply(Action::LocalSetup(LocalSetupEvent::PackageConsumed(Some(
        installed.staged.clone(),
    ))));
    assert_eq!(state.hosts.release, LocalRelease::Ready(newer.clone()));
    state.apply(Action::LocalSetup(LocalSetupEvent::PackageConsumed(Some(
        newer.staged.clone(),
    ))));
    assert_eq!(state.hosts.release, LocalRelease::UpToDate);
}

#[test]
fn a_ready_package_waits_for_a_button_when_nothing_could_take_it() {
    use crate::host_package::{Acquire, ReleaseEvent};
    let (mut state, _directory) = state();
    state.start_hosts(LocalHostPolicy::Managed);
    state.apply(Action::LocalSetup(LocalSetupEvent::Incompatible(
        "revision_mismatch".into(),
    )));
    state.take_worker_commands();
    state.apply(Action::AcquireHost(Acquire::File(
        "/tmp/meerkat-host".into(),
    )));
    state.take_worker_commands();
    let ready = package("host-1", "0.2.0");
    state.apply(Action::HostRelease(ReleaseEvent::Ready(ready.clone())));
    assert_eq!(state.take_worker_commands(), []);
    assert_eq!(state.hosts.package_action(&ready), None);
}

/// Connected to a local Host that reported `version` in its handshake.
fn connected_at(version: &str) -> (State, tempfile::TempDir) {
    let (mut state, directory) = connected(fake::EPOCH);
    let mut hello = welcome(fake::EPOCH);
    hello.identity.service_version = version.into();
    state.apply(Action::LocalSetup(LocalSetupEvent::Connected {
        welcome: hello,
        installed: false,
        started: false,
    }));
    // The startup check ends with nothing found.
    state.apply(Action::HostRelease(
        crate::host_package::ReleaseEvent::BundleChecked(Ok(None)),
    ));
    state.take_worker_commands();
    assert_eq!(state.hosts.local_version(), Some(version));
    (state, directory)
}

#[test]
fn the_bundled_update_applies_or_is_discarded_after_busy() {
    use crate::host_package::{Acquire, ReleaseEvent};
    use crate::hosts::LocalRelease;
    let (mut state, _directory) = connected_at("0.2.0");
    state.apply(Action::CheckHostRelease);
    state.take_worker_commands();
    let ready = package("host-1", "0.3.0");
    state.apply(Action::HostRelease(ReleaseEvent::BundleChecked(Ok(Some(
        ready.clone(),
    )))));
    assert_eq!(state.hosts.release, LocalRelease::Ready(ready.clone()));
    state.apply(Action::SetupLocalHost(LocalSetupAction::Upgrade {
        package: ready.clone(),
        cancel_running: false,
    }));
    assert_eq!(
        state.take_worker_commands(),
        [WorkerCommand::Setup(LocalSetupAction::Upgrade {
            package: ready.clone(),
            cancel_running: false,
        })]
    );
    assert_eq!(
        state.hosts.local_setup,
        LocalSetup::Working(crate::host_setup::SetupStep::Updating)
    );
    // Busy and left as it is: the package stays offered, and "放弃" drops its staging.
    state.apply(Action::LocalSetup(LocalSetupEvent::Busy {
        pending: crate::host_setup::Pending::Upgrade(ready.clone()),
        reasons: vec!["turn_running".into()],
    }));
    state.apply(Action::CancelHostBusy);
    assert!(matches!(state.hosts.local_setup, LocalSetup::Ready { .. }));
    assert_eq!(state.hosts.release, LocalRelease::Ready(ready.clone()));
    state.apply(Action::AcquireHost(Acquire::Discard(ready.staged.clone())));
    assert_eq!(
        state.take_worker_commands(),
        [WorkerCommand::AcquireHost(Acquire::Discard(ready.staged))]
    );
    assert_eq!(state.hosts.release, LocalRelease::Unknown);
}

#[test]
fn a_newer_file_updates_a_running_or_stopped_host() {
    use crate::host_package::{Acquire, ReleaseEvent};
    let (mut state, _directory) = connected_at("0.2.0");
    for stopped in [false, true] {
        if stopped {
            state.apply(Action::LocalSetup(LocalSetupEvent::Stopped));
        }
        state.apply(Action::AcquireHost(Acquire::File(
            "/tmp/meerkat-host".into(),
        )));
        assert_eq!(
            state.take_worker_commands(),
            [WorkerCommand::AcquireHost(Acquire::File(
                "/tmp/meerkat-host".into()
            ))]
        );
        let ready = package("host-1", "0.3.0");
        state.apply(Action::HostRelease(ReleaseEvent::Ready(ready.clone())));
        assert_eq!(
            state.take_worker_commands(),
            [WorkerCommand::Setup(LocalSetupAction::Upgrade {
                package: ready,
                cancel_running: false,
            })],
            "stopped: {stopped}"
        );
        state.apply(Action::LocalSetup(LocalSetupEvent::Failed(
            crate::host_setup::SetupFailure::Upgrade("not this time".into()),
        )));
        state.hosts.release = crate::hosts::LocalRelease::Unknown;
    }
}

#[test]
fn a_file_not_newer_than_the_running_host_asks_before_replacing_it() {
    use crate::host_package::{Acquire, ReleaseEvent};
    use crate::hosts::LocalRelease;
    for version in ["0.2.0", "0.1.9"] {
        let (mut state, _directory) = connected_at("0.2.0");
        state.apply(Action::AcquireHost(Acquire::File(
            "/tmp/meerkat-host".into(),
        )));
        state.take_worker_commands();
        let ready = package("host-1", version);
        state.apply(Action::HostRelease(ReleaseEvent::Ready(ready.clone())));
        // Nothing replaces the Host before the user says so.
        assert_eq!(state.take_worker_commands(), [], "{version}");
        assert_eq!(state.hosts.release, LocalRelease::NotNewer(ready.clone()));
        assert!(matches!(state.hosts.local_setup, LocalSetup::Ready { .. }));
        // "仍然替换": the update goes as any other, through the busy check.
        state.apply(Action::ReplaceHostAnyway);
        assert_eq!(
            state.take_worker_commands(),
            [WorkerCommand::Setup(LocalSetupAction::Upgrade {
                package: ready.clone(),
                cancel_running: false,
            })]
        );
        assert_eq!(state.hosts.release, LocalRelease::Ready(ready));
    }
    // "取消": the file goes, the Host stays.
    let (mut state, _directory) = connected_at("0.2.0");
    state.apply(Action::AcquireHost(Acquire::File(
        "/tmp/meerkat-host".into(),
    )));
    state.take_worker_commands();
    let ready = package("host-1", "0.2.0");
    state.apply(Action::HostRelease(ReleaseEvent::Ready(ready.clone())));
    state.apply(Action::AcquireHost(Acquire::Discard(ready.staged.clone())));
    assert_eq!(
        state.take_worker_commands(),
        [WorkerCommand::AcquireHost(Acquire::Discard(ready.staged))]
    );
    assert_eq!(state.hosts.release, LocalRelease::Unknown);
    assert!(matches!(state.hosts.local_setup, LocalSetup::Ready { .. }));
    // Nothing waits for that answer: replacing anyway asks nothing.
    state.apply(Action::ReplaceHostAnyway);
    assert_eq!(state.take_worker_commands(), []);
}

#[test]
fn a_host_started_outside_the_service_is_connected_after_not_installed() {
    let mut running = Running::new(FakeWorld::new());
    running.start();
    assert_eq!(running.state.hosts.local_setup, LocalSetup::NotInstalled);
    // A foreground `serve` comes up while the desktop waits.
    running.world.host.lock().unwrap().outside = true;
    running.until("the Host that appeared", |state| {
        matches!(state.hosts.local_setup, LocalSetup::Ready { .. })
    });
    assert_eq!(running.ready(), (false, false));
}

#[test]
fn a_stopped_service_started_elsewhere_is_connected() {
    let world = FakeWorld::new();
    world.install();
    let mut env = world.env();
    env.launch = false;
    let mut running = Running::with(world, WorkerOptions::new(env, fake::remote_env(Vec::new())));
    running.start();
    assert_eq!(running.state.hosts.local_setup, LocalSetup::Stopped);
    let mark = running.world.mark();
    // Started from a terminal (`meerkat-host start`), not by the desktop.
    running.world.start();
    running.until("the started Host", |state| {
        matches!(state.hosts.local_setup, LocalSetup::Ready { .. })
    });
    assert_eq!(running.ready(), (false, false));
    assert_eq!(
        running.world.changes_since(mark).len(),
        1,
        "only the test's own start: {:?}",
        running.world.changes_since(mark)
    );
}

#[test]
fn a_host_of_another_revision_that_appears_is_reported() {
    let mut running = Running::new(FakeWorld::new());
    running.start();
    assert_eq!(running.state.hosts.local_setup, LocalSetup::NotInstalled);
    {
        let mut host = running.world.host.lock().unwrap();
        host.mismatch = Some((9, "9.9.9".into()));
        host.outside = true;
    }
    running.until("the mismatch", |state| {
        matches!(
            state.hosts.local_setup,
            LocalSetup::Mismatch {
                host_revision: 9,
                ..
            }
        )
    });
}

#[test]
fn appeared_brings_up_only_a_host_that_was_waited_for() {
    let (mut state, _dir) = state();
    state.start_hosts(LocalHostPolicy::Managed);
    state.take_worker_commands();
    state.apply(Action::LocalSetup(LocalSetupEvent::NotInstalled));
    state.apply(Action::LocalSetup(LocalSetupEvent::Appeared));
    assert_eq!(
        state.take_worker_commands(),
        [WorkerCommand::Setup(LocalSetupAction::Connect)]
    );
    // A change the user asked for is under way: it is not interrupted.
    state.apply(Action::LocalSetup(LocalSetupEvent::Stopped));
    state.apply(Action::SetupLocalHost(LocalSetupAction::Start));
    state.take_worker_commands();
    state.apply(Action::LocalSetup(LocalSetupEvent::Appeared));
    assert_eq!(state.take_worker_commands(), []);
    // Only remote Hosts are used: nothing local is brought up.
    let (mut state, _dir) = self::state();
    state.start_hosts(LocalHostPolicy::RemoteOnly);
    state.take_worker_commands();
    state.apply(Action::LocalSetup(LocalSetupEvent::Appeared));
    assert_eq!(state.take_worker_commands(), []);
}

#[test]
fn a_stopped_host_is_started_again_on_request() {
    use meerkat_client::ConnectionState;
    let mut running = Running::connected();
    running
        .state
        .apply(Action::SetupLocalHost(LocalSetupAction::Stop {
            cancel_running: false,
        }));
    running.until("the Host stopped", |state| {
        state.hosts.local_setup == LocalSetup::Stopped
    });
    running
        .state
        .apply(Action::SetupLocalHost(LocalSetupAction::Start));
    running.until("the Host started again", |state| {
        matches!(
            state.hosts.local_setup,
            LocalSetup::Ready { started: true, .. }
        )
    });
    assert_eq!(
        running.state.hosts.local().unwrap().connection_state,
        ConnectionState::Connected
    );
}

#[test]
fn waiting_for_a_host_tells_state_nothing_until_one_answers() {
    let mut running = Running::new(FakeWorld::new());
    running.start();
    assert_eq!(running.state.hosts.local_setup, LocalSetup::NotInstalled);
    // The fake retries every 10 ms: some twenty failed attempts in this time, and none of
    // them may wake the UI.
    let heard = running.actions.recv_timeout(Duration::from_millis(200));
    assert!(
        heard.is_err(),
        "a failed attempt told State something: {heard:?}"
    );
}

#[cfg(unix)]
fn bundle_world(installed: Option<&str>, bundled: &str) -> (FakeWorld, WorkerOptions) {
    let world = FakeWorld::new();
    let source = world.program();
    let write = |version: &str| {
        std::fs::write(
            &source,
            format!(
                "#!/bin/sh\necho '{{\"version\":\"{version}\",\"protocol_revision\":{}}}'\n",
                meerkat_protocol::view::ProtocolRevision::CURRENT.0
            ),
        )
        .unwrap();
    };
    if let Some(version) = installed {
        write(version);
        world
            .manager()
            .install(
                &world.spec,
                &meerkat_service_manager::InstallRequest {
                    source: source.clone(),
                    version: version.into(),
                    origin: meerkat_service_manager::InstallSource::Desktop,
                    auto_start: None,
                },
            )
            .unwrap();
    }
    write(bundled);
    let mut options = WorkerOptions::new(world.env(), fake::remote_env(Vec::new()));
    options.release.bundled = Some(source);
    options.release.staging_root = Some(world.staging_root());
    (world, options)
}

#[cfg(unix)]
#[test]
fn bundled_check_stages_offline_and_waits_for_explicit_update_then_busy_confirmation() {
    use crate::hosts::LocalRelease;
    let (world, options) = bundle_world(Some("0.1.0"), "0.2.0");
    world.start();
    world.maintenance.lock().unwrap().busy = true;
    let mark = world.mark();
    let mut running = Running::with(world, options);
    running.start();
    running.until("the bundled update offer", |state| {
        matches!(state.hosts.release, LocalRelease::Ready(_))
    });
    assert!(
        running.world.changes_since(mark).is_empty(),
        "checking must not stop or update the service"
    );
    let LocalRelease::Ready(package) = running.state.hosts.release.clone() else {
        unreachable!()
    };
    let action = running.state.hosts.package_action(&package).unwrap();
    running.state.apply(Action::SetupLocalHost(action));
    running.until("busy update", |state| {
        matches!(state.hosts.local_setup, LocalSetup::Busy { .. })
    });
    assert!(running.world.changes_since(mark).is_empty());
    running.state.apply(Action::ForceHostBusy);
    running.until("explicit forced update completed", |state| {
        matches!(state.hosts.local_setup, LocalSetup::Ready { .. })
            && state.hosts.release == LocalRelease::UpToDate
    });
    assert_eq!(
        running
            .world
            .manager()
            .inspect(&running.world.spec)
            .unwrap()
            .program
            .unwrap()
            .version,
        "0.2.0"
    );
    assert_eq!(
        running.world.maintenance.lock().unwrap().asked,
        vec![false, true]
    );
}

#[cfg(unix)]
#[test]
fn bundled_install_uses_the_local_source_without_a_release_server() {
    let (world, options) = bundle_world(None, "0.2.0");
    let mut running = Running::with(world, options);
    running.start();
    assert_eq!(running.state.hosts.local_setup, LocalSetup::NotInstalled);
    running.state.apply(Action::InstallBundledHost);
    running.until("bundled service installed", |state| {
        matches!(state.hosts.local_setup, LocalSetup::Ready { .. })
    });
    assert_eq!(
        running
            .world
            .manager()
            .inspect(&running.world.spec)
            .unwrap()
            .program
            .unwrap()
            .version,
        "0.2.0"
    );
}

#[cfg(unix)]
#[test]
fn bundled_apply_refuses_a_newer_stopped_service_before_any_maintenance() {
    let (world, mut options) = bundle_world(Some("2.0.0"), "1.0.0");
    options.local.launch = false;
    let mut package = world.package("1.0.0");
    package.staged.verification = crate::host_package::Verification::Bundled;
    let mark = world.mark();
    let mut running = Running::with(world, options);
    running.start();
    assert_eq!(running.state.hosts.local_setup, LocalSetup::Stopped);
    running
        .state
        .apply(Action::SetupLocalHost(LocalSetupAction::Upgrade {
            package,
            cancel_running: false,
        }));
    running.until("older bundled update refused", |state| {
        matches!(state.hosts.local_setup, LocalSetup::Failed(_))
    });
    assert!(running.world.changes_since(mark).is_empty());
    assert!(running.world.maintenance.lock().unwrap().asked.is_empty());
    assert_eq!(
        running
            .world
            .manager()
            .inspect(&running.world.spec)
            .unwrap()
            .program
            .unwrap()
            .version,
        "2.0.0"
    );
}

#[cfg(unix)]
#[test]
fn first_use_prepares_the_bundled_host_without_an_install_click() {
    let (world, options) = bundle_world(None, "0.2.0");
    let mut running = Running::with(world, options);
    running.state.local_host_auto_prepare = true;
    running.start();
    running.until("automatic local environment preparation", |state| {
        matches!(state.hosts.local_setup, LocalSetup::Ready { .. })
    });
    assert!(running.state.config.local_host_prepared);
    assert!(
        Config::load(&running.state.config_path)
            .unwrap()
            .local_host_prepared
    );
    assert_eq!(
        running
            .world
            .manager()
            .inspect(&running.world.spec)
            .unwrap()
            .program
            .unwrap()
            .version,
        "0.2.0"
    );
}

#[cfg(unix)]
#[test]
fn a_deleted_host_executable_requires_explicit_repair_and_keeps_login_start() {
    let (world, options) = bundle_world(Some("0.1.0"), "0.2.0");
    world.manager().set_auto_start(&world.spec, true).unwrap();
    let executable = world
        .manager()
        .inspect(&world.spec)
        .unwrap()
        .program
        .unwrap()
        .executable;
    std::fs::remove_file(&executable).unwrap();
    let mark = world.mark();
    let mut running = Running::with(world, options);
    running.state.local_host_auto_prepare = true;
    running.state.config.local_host_prepared = true;
    running.start();
    assert!(matches!(
        running.state.hosts.local_setup,
        LocalSetup::Failed(crate::host_setup::SetupFailure::ExecutableUnavailable(_))
    ));
    assert!(running.world.changes_since(mark).is_empty());
    running.state.apply(Action::InstallBundledHost);
    running.until("explicit restoration of missing executable", |state| {
        matches!(state.hosts.local_setup, LocalSetup::Ready { .. })
    });
    let status = running
        .world
        .manager()
        .inspect(&running.world.spec)
        .unwrap();
    assert!(status.program.unwrap().executable.is_file());
    assert!(status.manifest.unwrap().auto_start);
}

#[cfg(unix)]
#[test]
fn initial_desktop_preferences_reuse_an_existing_host_without_reinstalling() {
    let (world, options) = bundle_world(Some("0.2.0"), "0.2.0");
    world.start();
    let mark = world.mark();
    let mut running = Running::with(world, options);
    running.state.local_host_auto_prepare = true;
    running.start();
    assert!(matches!(
        running.state.hosts.local_setup,
        LocalSetup::Ready { .. }
    ));
    assert!(running.state.config.local_host_prepared);
    assert!(running.world.changes_since(mark).is_empty());
}

#[cfg(unix)]
#[test]
fn missing_executable_repair_does_not_downgrade_a_newer_installed_host() {
    let (world, options) = bundle_world(Some("2.0.0"), "1.0.0");
    let executable = world
        .manager()
        .inspect(&world.spec)
        .unwrap()
        .program
        .unwrap()
        .executable;
    std::fs::remove_file(&executable).unwrap();
    let mark = world.mark();
    let mut running = Running::with(world, options);
    running.state.config.local_host_prepared = true;
    running.start();
    running.state.apply(Action::InstallBundledHost);
    running.until("older repair refused", |state| {
        matches!(
            state.hosts.local_setup,
            LocalSetup::Failed(crate::host_setup::SetupFailure::Upgrade(_))
        )
    });
    assert_eq!(
        running
            .world
            .manager()
            .inspect(&running.world.spec)
            .unwrap()
            .program
            .unwrap()
            .version,
        "2.0.0"
    );
    assert!(running.world.changes_since(mark).is_empty());
}
