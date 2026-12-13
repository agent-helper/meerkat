//! State with remote Hosts: pairing, the saved connection list, the Host the window shows,
//! and what a remote Host's paths may not do here. The worker's Actions are fed in as
//! protocol DTOs; no Host runs.

use super::State;
use super::settings_fixtures::{self as fx, cached, host_settings, project};
use crate::host_setup::{LocalHostPolicy, LocalSetup, LocalSetupEvent};
use crate::hosts::{
    ClientUpdate, PairRequest, RemoteHostEvent, RemoteLink, RemotePairing, WorkerCommand,
};
use crate::operation_text::{LinkTone, remote_link_status};
use crate::system::FileOpen;
use crate::tray::Action;
use meerkat::config::{Config, RemoteHostConfig};
use meerkat_client::{ClientError, ConnectionState};
use meerkat_protocol::view::{
    ClientOperation, ClientReplyPayload, DesktopSnapshot, DeviceRole, GlobalResource, HostId,
    HostIdentity, HostSettingsPatch, HostSettingsSnapshot, ProjectOperation, ProjectPage,
    ResourceKey, ServiceWelcome,
};

use super::fixtures::pairing_link;

fn remote_id() -> HostId {
    HostId::new("studio-host").unwrap()
}

fn record(id: &HostId) -> RemoteHostConfig {
    super::fixtures::remote_record(id.as_str(), "192.168.1.5")
}

#[test]
fn managed_discovered_route_becomes_the_saved_fallback_without_changing_identity() {
    use meerkat_connectivity::managed::{ControlConfig, RouteRecord, endpoint_hex};

    let host_id = remote_id();
    let mut remote = record(&host_id);
    let binding = remote.peer.binding().clone();
    let control = ControlConfig {
        origin: "https://relay.example:9443".into(),
        deployment_id: "home".into(),
    };
    remote.managed = Some(control.clone());
    let (mut state, dir) = state_with(Config {
        remote_hosts: vec![remote],
        ..Default::default()
    });
    let record = RouteRecord {
        endpoint_id: endpoint_hex(binding.endpoint_id),
        revision: 7,
        expires_unix_ms: 60_000,
        direct: vec!["192.168.1.21:47615".into()],
        relays: vec!["https://new-relay.example/".into()],
    };
    let candidates = record.candidates(binding.endpoint_id).unwrap();
    state.apply(Action::RemoteHost(RemoteHostEvent::DiscoveredRoute {
        host_id,
        route: meerkat_client::DiscoveredRoute {
            control,
            record,
            candidates: candidates.clone(),
        },
    }));
    let saved = Config::load(&dir.path().join("settings.json")).unwrap();
    assert_eq!(saved.remote_hosts[0].managed_route_revision, 7);
    assert_eq!(saved.remote_hosts[0].peer.binding(), &binding);
    assert_eq!(
        saved.remote_hosts[0].peer.candidates().addresses,
        candidates.addresses
    );
    assert_eq!(
        saved.remote_hosts[0].peer.candidates().relay_urls,
        candidates.relay_urls
    );
}

fn remote_identity(id: &HostId) -> HostIdentity {
    HostIdentity {
        host_id: id.clone(),
        ..fx::identity()
    }
}

fn remote_welcome(id: &HostId, role: DeviceRole) -> ServiceWelcome {
    ServiceWelcome {
        managed_connection: None,
        host_name: None,
        identity: remote_identity(id),
        role,
        ..fx::welcome()
    }
}

fn state_with(config: Config) -> (State, tempfile::TempDir) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("settings.json");
    (
        State::new(
            crate::state::fixtures::with_history(config),
            path,
            false,
            None,
        ),
        directory,
    )
}

/// What State asked of the worker besides requests and watches.
fn commands(state: &mut State) -> Vec<WorkerCommand> {
    state
        .take_worker_commands()
        .into_iter()
        .filter(|command| {
            !matches!(
                command,
                WorkerCommand::Operation { .. }
                    | WorkerCommand::Watch { .. }
                    | WorkerCommand::Unwatch { .. }
            )
        })
        .collect()
}

/// The requests State queued, with the Host each goes to; the window's presence left out.
fn requests(state: &mut State) -> Vec<(HostId, ClientOperation)> {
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

fn connect_local(state: &mut State) {
    state.apply(Action::LocalSetup(LocalSetupEvent::Connected {
        welcome: fx::welcome(),
        installed: false,
        started: false,
    }));
}

/// Remote Host `id`'s client connected, and its root projection read.
fn connect_remote(state: &mut State, id: &HostId, role: DeviceRole, settings_revision: u64) {
    state.apply(Action::ClientEvent {
        host_id: id.clone(),
        event: ClientUpdate::Connected {
            welcome: remote_welcome(id, role),
            machine: None,
            restarted: false,
        },
    });
    let snapshot = DesktopSnapshot {
        identity: remote_identity(id),
        revision: 1,
        projects: Vec::new(),
        sessions: Vec::new(),
        attention: Vec::new(),
        settings: (role == DeviceRole::Owner).then(|| HostSettingsSnapshot {
            revision: settings_revision,
            effective: host_settings(),
            pending: None,
            error: None,
        }),
        next_cursor: None,
        history_groups: Vec::new(),
        history_has_more: false,
    };
    deliver(
        state,
        id,
        ResourceKey::Global(GlobalResource::Root),
        snapshot_payload(snapshot),
    );
}

fn snapshot_payload(snapshot: DesktopSnapshot) -> ClientReplyPayload {
    ClientReplyPayload::Snapshot(Box::new(snapshot))
}

fn deliver(state: &mut State, id: &HostId, key: ResourceKey, payload: ClientReplyPayload) {
    let mut resource = cached(payload);
    resource.identity = remote_identity(id);
    state.apply(Action::ClientEvent {
        host_id: id.clone(),
        event: ClientUpdate::changed(vec![(key, Some(resource))]),
    });
}

#[test]
fn pairing_asks_the_worker_then_saves_and_connects_the_host() {
    let (mut state, directory) = state_with(Config::default());
    state.apply(Action::PairRemoteHost {
        link: format!("  {}\n", pairing_link()),
        address: " ".into(),
        relay: String::new(),
    });
    assert_eq!(
        commands(&mut state),
        [WorkerCommand::Pair(PairRequest {
            link: pairing_link().into(),
            address: None,
            relay: None,
            known: Vec::new(),
        })]
    );
    assert_eq!(state.hosts.pairing(), &RemotePairing::Working);
    let paired = record(&remote_id());
    state.apply(Action::RemoteHost(RemoteHostEvent::Paired(paired.clone())));
    assert_eq!(state.config.remote_hosts, std::slice::from_ref(&paired));
    let saved = Config::load(&directory.path().join("settings.json")).unwrap();
    assert_eq!(saved.remote_hosts, std::slice::from_ref(&paired));
    assert_eq!(commands(&mut state), [WorkerCommand::ConnectRemote(paired)]);
    assert_eq!(state.hosts.pairing(), &RemotePairing::Paired(remote_id()));
    assert_eq!(
        state.hosts.remote_link(&remote_id()),
        Some(&RemoteLink::Connecting)
    );
}

#[test]
fn the_typed_address_and_relay_go_with_the_pairing() {
    let (mut state, _directory) = state_with(Config::default());
    state.apply(Action::PairRemoteHost {
        link: pairing_link().into(),
        address: "mac.example.ts.net:47615".into(),
        relay: " https://relay.example.com/ ".into(),
    });
    assert_eq!(
        commands(&mut state),
        [WorkerCommand::Pair(PairRequest {
            link: pairing_link().into(),
            address: Some("mac.example.ts.net:47615".into()),
            relay: Some("https://relay.example.com/".into()),
            known: Vec::new(),
        })]
    );
}

#[test]
fn pairing_needs_a_link() {
    let (mut state, _directory) = state_with(Config::default());
    state.apply(Action::PairRemoteHost {
        link: " ".into(),
        address: "mac.example.ts.net:47615".into(),
        relay: String::new(),
    });
    assert!(matches!(state.hosts.pairing(), RemotePairing::Failed(_)));
    assert!(commands(&mut state).is_empty());
}

#[test]
fn changing_the_connection_saves_and_reconnects() {
    let (mut state, directory) = state_with(Config {
        remote_hosts: vec![record(&remote_id())],
        ..Default::default()
    });
    state.start_hosts(state.local_policy());
    connect_remote(&mut state, &remote_id(), DeviceRole::Owner, 1);
    commands(&mut state);
    // A relay beside the address shown: the saved addresses stay.
    state.apply(Action::SetRemoteConnection {
        host_id: remote_id(),
        address: "192.168.1.5:47615".into(),
        relay: " https://relay.example.com/ ".into(),
    });
    let saved = Config::load(&directory.path().join("settings.json")).unwrap();
    let changed = saved.remote_hosts[0].clone();
    let candidates = changed.peer.candidates();
    assert_eq!(candidates.addresses[0].host(), "192.168.1.5");
    assert_eq!(
        candidates.relay_urls[0].as_str(),
        "https://relay.example.com/"
    );
    assert_eq!(
        commands(&mut state),
        [WorkerCommand::ReconnectRemote(changed)]
    );
    // Editing a direct hint leaves the saved identity intact.
    state.apply(Action::SetRemoteConnection {
        host_id: remote_id(),
        address: "mini.local:47615".into(),
        relay: String::new(),
    });
    let candidates = state.config.remote_hosts[0].peer.candidates();
    assert_eq!(candidates.addresses[0].host(), "mini.local");
    assert_eq!(candidates.addresses[0].port(), 47615);
    assert!(candidates.relay_urls.is_empty());
    commands(&mut state);
    // An address that cannot be one, or neither an address nor a relay, changes nothing
    // and says why.
    let before = state.config.remote_hosts.clone();
    for (address, relay) in [("not a url::", ""), ("", " ")] {
        state.apply(Action::SetRemoteConnection {
            host_id: remote_id(),
            address: address.into(),
            relay: relay.into(),
        });
        assert_eq!(state.config.remote_hosts, before);
        assert!(commands(&mut state).is_empty());
        assert!(
            state
                .connection_error
                .as_ref()
                .is_some_and(|(id, _)| *id == remote_id())
        );
    }
}

#[test]
fn a_failed_pairing_is_said_and_saves_nothing() {
    let (mut state, _directory) = state_with(Config::default());
    state.apply(Action::PairRemoteHost {
        link: pairing_link().into(),
        address: String::new(),
        relay: String::new(),
    });
    commands(&mut state);
    state.apply(Action::RemoteHost(RemoteHostEvent::PairFailed(
        "the code was used".into(),
    )));
    assert_eq!(
        state.hosts.pairing(),
        &RemotePairing::Failed("the code was used".into())
    );
    assert!(state.config.remote_hosts.is_empty());
    assert!(commands(&mut state).is_empty());
}

#[test]
fn saved_remote_hosts_connect_at_start_and_remote_only_leaves_this_machine_alone() {
    let config = Config {
        use_local_host: false,
        remote_hosts: vec![record(&remote_id())],
        ..Default::default()
    };
    let (mut state, _directory) = state_with(config);
    assert_eq!(state.local_policy(), LocalHostPolicy::RemoteOnly);
    state.start_hosts(state.local_policy());
    assert_eq!(
        commands(&mut state),
        [WorkerCommand::ConnectRemote(record(&remote_id()))]
    );
    assert_eq!(state.hosts.local_setup, LocalSetup::Skipped);
    // Until one connects, Settings have no Host to manage.
    assert_eq!(state.settings_host_id(), None);
    connect_remote(&mut state, &remote_id(), DeviceRole::Owner, 1);
    assert_eq!(state.settings_host_id(), Some(remote_id()));
}

#[test]
fn settings_manage_the_chosen_host_and_keep_the_choice() {
    let config = Config {
        remote_hosts: vec![record(&remote_id())],
        ..Default::default()
    };
    let (mut state, directory) = state_with(config);
    state.start_hosts(state.local_policy());
    connect_local(&mut state);
    connect_remote(&mut state, &remote_id(), DeviceRole::Owner, 1);
    // This machine's Host first.
    assert_eq!(state.settings_host_id(), Some(fx::host_id()));
    state.apply(Action::SetSettingsHost(Some(remote_id())));
    assert_eq!(state.settings_host_id(), Some(remote_id()));
    assert_eq!(
        state.config.settings_host.as_deref(),
        Some(remote_id().as_str())
    );
    let saved = Config::load(&directory.path().join("settings.json")).unwrap();
    assert_eq!(saved.settings_host.as_deref(), Some(remote_id().as_str()));
    state.apply(Action::SetSettingsHost(None));
    assert_eq!(state.settings_host_id(), Some(fx::host_id()));
}

#[test]
fn a_chosen_remote_host_is_not_replaced_while_it_connects() {
    let config = Config {
        remote_hosts: vec![record(&remote_id())],
        settings_host: Some(remote_id().as_str().into()),
        ..Default::default()
    };
    let (mut state, _directory) = state_with(config);
    state.start_hosts(state.local_policy());
    connect_local(&mut state);
    assert_eq!(
        state.settings_host_id(),
        None,
        "not this machine's in its place"
    );
    connect_remote(&mut state, &remote_id(), DeviceRole::Owner, 1);
    assert_eq!(state.settings_host_id(), Some(remote_id()));
}

#[test]
fn owner_settings_and_projects_go_to_the_shown_remote_host() {
    let config = Config {
        remote_hosts: vec![record(&remote_id())],
        settings_host: Some(remote_id().as_str().into()),
        ..Default::default()
    };
    let (mut state, _directory) = state_with(config);
    state.start_hosts(state.local_policy());
    connect_local(&mut state);
    connect_remote(&mut state, &remote_id(), DeviceRole::Owner, 4);
    state.take_worker_commands();
    state.apply(Action::SetHideClaudeImports(true));
    assert_eq!(
        requests(&mut state),
        [(
            remote_id(),
            ClientOperation::UpdateSettings {
                expected_revision: 4,
                patch: HostSettingsPatch {
                    hide_claude_imports: Some(true),
                    ..Default::default()
                },
            }
        )]
    );
    // Projects are the remote Host's: its list, its paths.
    let page = ProjectPage {
        identity: remote_identity(&remote_id()),
        revision: 2,
        projects: vec![project("/srv/app")],
        next_cursor: None,
        error: None,
    };
    state.apply(Action::AddProject {
        host: remote_id(),
        path: "/srv/api".into(),
        name: None,
    });
    deliver(
        &mut state,
        &remote_id(),
        ResourceKey::Global(GlobalResource::Projects),
        ClientReplyPayload::Projects(Box::new(page)),
    );
    assert_eq!(
        requests(&mut state),
        [(
            remote_id(),
            ClientOperation::Projects(ProjectOperation::Add {
                path: "/srv/api".into(),
                name: None,
                expected_revision: 2,
            })
        )]
    );
}

#[test]
fn a_remote_hosts_files_are_not_opened_here() {
    let config = Config {
        use_local_host: false,
        remote_hosts: vec![record(&remote_id())],
        ..Default::default()
    };
    let (mut state, _directory) = state_with(config);
    state.start_hosts(state.local_policy());
    connect_remote(&mut state, &remote_id(), DeviceRole::Owner, 1);
    state.apply(Action::OpenFile(FileOpen::Reveal(
        "/srv/app/main.rs".into(),
    )));
    state.apply(Action::OpenFileWith {
        opener: crate::system::Opener::Reveal,
        path: "/srv/app/main.rs".into(),
        line: None,
    });
    assert!(state.take_file_opens().is_empty());
    assert!(state.editor_error.is_some(), "the refusal is said");
    assert!(state.is_remote_host(&remote_id()));
}

#[test]
fn this_machines_host_paired_as_a_remote_one_stays_one_host() {
    let (mut state, _directory) = state_with(Config::default());
    state.start_hosts(state.local_policy());
    connect_local(&mut state);
    state.take_worker_commands();
    state.apply(Action::PairRemoteHost {
        link: pairing_link().into(),
        address: String::new(),
        relay: String::new(),
    });
    commands(&mut state);
    state.apply(Action::RemoteHost(RemoteHostEvent::Paired(record(
        &fx::host_id(),
    ))));
    assert!(state.config.remote_hosts.is_empty());
    assert_eq!(state.hosts.pairing(), &RemotePairing::SameAsLocal);
    assert!(commands(&mut state).is_empty());
}

#[test]
fn forgetting_a_remote_host_removes_its_record_slot_and_client() {
    let config = Config {
        remote_hosts: vec![record(&remote_id())],
        settings_host: Some(remote_id().as_str().into()),
        ..Default::default()
    };
    let (mut state, directory) = state_with(config);
    state.start_hosts(state.local_policy());
    connect_local(&mut state);
    connect_remote(&mut state, &remote_id(), DeviceRole::Owner, 1);
    state.take_worker_commands();
    state.apply(Action::ForgetRemoteHost(remote_id()));
    assert_eq!(
        commands(&mut state),
        [WorkerCommand::ForgetRemote(remote_id())]
    );
    assert!(state.config.remote_hosts.is_empty());
    assert_eq!(state.config.settings_host, None);
    assert!(state.hosts.slot(&remote_id()).is_none());
    assert_eq!(state.settings_host_id(), Some(fx::host_id()));
    let saved = Config::load(&directory.path().join("settings.json")).unwrap();
    assert!(saved.remote_hosts.is_empty());
}

/// How remote Host `id` stands in Settings: its tone and words.
fn link_status(state: &State, id: &HostId) -> (LinkTone, String) {
    remote_link_status(&state.hosts, id, state.locale())
}

#[test]
fn disconnecting_a_remote_closes_its_link_and_says_not_connected() {
    let (mut state, directory) = state_with(Config {
        remote_hosts: vec![record(&remote_id())],
        ..Default::default()
    });
    state.start_hosts(state.local_policy());
    connect_local(&mut state);
    connect_remote(&mut state, &remote_id(), DeviceRole::Owner, 1);
    state.take_worker_commands();
    state.apply(Action::DisconnectRemote(remote_id()));
    assert_eq!(
        commands(&mut state),
        [WorkerCommand::DisconnectRemote(remote_id())]
    );
    assert!(state.remote_disconnected(&remote_id()));
    let not_connected = state.locale().text("Not connected", "未连接").to_owned();
    assert_eq!(
        link_status(&state, &remote_id()),
        (LinkTone::Off, not_connected.clone())
    );
    // The pairing stays: only connecting stops.
    let saved = Config::load(&directory.path().join("settings.json")).unwrap();
    assert_eq!(
        saved.remote_hosts,
        [RemoteHostConfig {
            disconnected: true,
            ..record(&remote_id())
        }]
    );
    let slot = state.hosts.slot(&remote_id()).expect("still listed");
    assert_ne!(slot.connection_state, ConnectionState::Connected);
    // What the closed client still sends on its way is not heard: no retrying, no error.
    state.apply(Action::RemoteHost(RemoteHostEvent::ConnectFailed {
        host_id: remote_id(),
        error: ClientError::Connect("network down".into()),
        retrying: true,
    }));
    state.apply(Action::ClientEvent {
        host_id: remote_id(),
        event: ClientUpdate::Disconnected {
            reason: "closed".into(),
        },
    });
    connect_remote(&mut state, &remote_id(), DeviceRole::Owner, 1);
    assert_eq!(
        link_status(&state, &remote_id()),
        (LinkTone::Off, not_connected)
    );
    assert_ne!(
        state.hosts.slot(&remote_id()).unwrap().connection_state,
        ConnectionState::Connected
    );
    assert!(commands(&mut state).is_empty());
}

#[test]
fn a_connection_queued_before_disconnecting_changes_nothing() {
    let (mut state, directory) = state_with(Config {
        remote_hosts: vec![record(&remote_id())],
        ..Default::default()
    });
    state.start_hosts(state.local_policy());
    connect_local(&mut state);
    state.take_worker_commands();
    // Disconnected while it was still connecting; its client had come up on the way.
    state.apply(Action::DisconnectRemote(remote_id()));
    state.take_worker_commands();
    state.apply(Action::ClientEvent {
        host_id: remote_id(),
        event: ClientUpdate::Connected {
            welcome: remote_welcome(&remote_id(), DeviceRole::Owner),
            machine: Some(meerkat_client::HostMachine {
                name: "studio.local".into(),
                route: meerkat_client::HostRoute::Direct("192.168.1.5".into()),
            }),
            restarted: false,
        },
    });
    assert_eq!(
        link_status(&state, &remote_id()),
        (
            LinkTone::Off,
            state.locale().text("Not connected", "未连接").to_owned()
        )
    );
    assert!(state.hosts.slot(&remote_id()).is_none());
    assert_eq!(state.hosts.refused, None, "nothing was asked of it");
    assert!(
        state.take_worker_commands().is_empty(),
        "nothing watched or told"
    );
    // Its computer's name is not taken from a connection that is not kept.
    assert_eq!(state.config.remote_hosts[0].name, "Studio Mac");
    let saved = Config::load(&directory.path().join("settings.json")).unwrap();
    assert_eq!(saved.remote_hosts[0].name, "Studio Mac");
}

#[test]
fn a_disconnected_remote_stays_disconnected_after_restart() {
    let (mut state, directory) = state_with(Config {
        remote_hosts: vec![record(&remote_id())],
        ..Default::default()
    });
    state.start_hosts(state.local_policy());
    connect_remote(&mut state, &remote_id(), DeviceRole::Owner, 1);
    state.apply(Action::DisconnectRemote(remote_id()));
    let saved = Config::load(&directory.path().join("settings.json")).unwrap();
    let (mut restarted, _directory) = state_with(saved);
    restarted.start_hosts(restarted.local_policy());
    assert!(
        !commands(&mut restarted)
            .iter()
            .any(|command| matches!(command, WorkerCommand::ConnectRemote(_))),
        "not connected at start"
    );
    assert!(restarted.remote_disconnected(&remote_id()));
    let listed = restarted.used_hosts();
    let studio = listed
        .iter()
        .find(|host| host.key == super::HostKey::Remote(remote_id()))
        .expect("still listed");
    assert_eq!(studio.tone, LinkTone::Off);
    assert_eq!(
        studio.status.as_deref(),
        Some(restarted.locale().text("Not connected", "未连接"))
    );
    // Connect, after the restart: asked of the worker, and on its way.
    restarted.apply(Action::ConnectRemote(remote_id()));
    assert_eq!(
        commands(&mut restarted),
        [WorkerCommand::ConnectRemote(record(&remote_id()))]
    );
    assert!(!restarted.remote_disconnected(&remote_id()));
    assert_eq!(
        restarted.hosts.remote_link(&remote_id()),
        Some(&RemoteLink::Connecting)
    );
    let listed = restarted.used_hosts();
    let studio = listed
        .iter()
        .find(|host| host.key == super::HostKey::Remote(remote_id()))
        .expect("listed");
    assert_eq!(studio.tone, LinkTone::Pending);
    assert_eq!(
        studio.status.as_deref(),
        Some(restarted.locale().text("Connecting", "正在连接"))
    );
}

#[test]
fn connecting_again_reconnects() {
    let (mut state, directory) = state_with(Config {
        remote_hosts: vec![record(&remote_id())],
        ..Default::default()
    });
    state.start_hosts(state.local_policy());
    connect_remote(&mut state, &remote_id(), DeviceRole::Owner, 1);
    state.apply(Action::DisconnectRemote(remote_id()));
    state.take_worker_commands();
    state.apply(Action::ConnectRemote(remote_id()));
    assert_eq!(
        commands(&mut state),
        [WorkerCommand::ConnectRemote(record(&remote_id()))]
    );
    assert!(!state.remote_disconnected(&remote_id()));
    let saved = Config::load(&directory.path().join("settings.json")).unwrap();
    assert_eq!(saved.remote_hosts, [record(&remote_id())]);
    assert_eq!(link_status(&state, &remote_id()).0, LinkTone::Pending);
    connect_remote(&mut state, &remote_id(), DeviceRole::Owner, 1);
    assert_eq!(
        state.hosts.slot(&remote_id()).unwrap().connection_state,
        ConnectionState::Connected
    );
    // Asked again while connected, nothing is asked of the worker.
    state.apply(Action::ConnectRemote(remote_id()));
    assert!(commands(&mut state).is_empty());
}

#[test]
fn disconnecting_keeps_the_hosts_tabs() {
    use super::multi_host_tests::{self as multi, list_on};
    use super::sessions::Selection;
    let (mut state, _dir) = multi::started();
    multi::connect_local(&mut state);
    multi::connect_remote(&mut state);
    let address = crate::state::fixtures::address("r");
    list_on(
        &mut state,
        &multi::remote(),
        vec![crate::state::fixtures::summary(&address, "r")],
        Vec::new(),
    );
    let tab = Selection::session(&multi::remote(), &address);
    state.apply(Action::Select(tab.clone()));
    state.apply(Action::PinTab);
    state.apply(Action::DisconnectRemote(multi::remote()));
    assert!(state.tab_order().contains(&tab));
    assert_eq!(state.chat.selection, Some(tab));
    let slot = state
        .hosts
        .slot(&multi::remote())
        .expect("offline, not forgotten");
    assert_ne!(slot.connection_state, ConnectionState::Connected);
}

#[test]
fn a_refused_device_is_told_to_pair_again() {
    let config = Config {
        language: meerkat_presentation::language::Language::English,
        remote_hosts: vec![record(&remote_id())],
        ..Default::default()
    };
    let (mut state, _directory) = state_with(config);
    state.start_hosts(state.local_policy());
    state.apply(Action::RemoteHost(RemoteHostEvent::ConnectFailed {
        host_id: remote_id(),
        error: ClientError::Connect("unreachable".into()),
        retrying: true,
    }));
    assert_eq!(
        state.hosts.remote_link(&remote_id()),
        Some(&RemoteLink::Failed {
            reason: ClientError::Connect("unreachable".into()).to_string(),
            retrying: true,
        })
    );
    state.apply(Action::RemoteHost(RemoteHostEvent::ConnectFailed {
        host_id: remote_id(),
        error: ClientError::Unauthorized("device_revoked".into()),
        retrying: false,
    }));
    assert!(matches!(
        state.hosts.remote_link(&remote_id()),
        Some(RemoteLink::Unauthorized(_))
    ));
    // Once connected, a later refusal stops that client too.
    connect_remote(&mut state, &remote_id(), DeviceRole::Owner, 1);
    state.apply(Action::ClientEvent {
        host_id: remote_id(),
        event: ClientUpdate::Unauthorized {
            reason: "device_revoked".into(),
        },
    });
    assert_eq!(
        state.hosts.slot(&remote_id()).unwrap().connection_state,
        ConnectionState::Unauthorized
    );
    let text =
        crate::operation_text::remote_link_status(&state.hosts, &remote_id(), state.locale()).1;
    assert!(text.contains("pair"), "{text}");
}

/// State and the real Host worker, remote Hosts in memory (`fake::FakeRemote`) and this
/// machine's Host over the fake service backend.
struct Live {
    state: State,
    worker: crate::hosts::worker::HostWorker,
    actions: std::sync::mpsc::Receiver<Action>,
    _directory: tempfile::TempDir,
}

impl Live {
    fn new(config: Config, world: &crate::hosts::fake::FakeWorld, remote: &FakeRemote) -> Self {
        if !config.remote_hosts.is_empty() {
            let env = remote.env();
            meerkat_client::DeviceKey::load_or_create(env.store.as_ref(), &env.account).unwrap();
            env.store.add("endpoint-key", &[3; 32]).unwrap();
        }
        let (state, directory) = state_with(config);
        let (sender, actions) = std::sync::mpsc::channel();
        let notify: crate::hosts::worker::Notify = std::sync::Arc::new(move |action| {
            let _ = sender.send(action);
        });
        let options = crate::hosts::worker::WorkerOptions::new(world.env(), remote.env());
        let worker = crate::hosts::worker::HostWorker::spawn(options, notify).unwrap();
        let mut live = Self {
            state,
            worker,
            actions,
            _directory: directory,
        };
        live.state.start_hosts(live.state.local_policy());
        live
    }

    fn until(&mut self, what: &str, done: impl Fn(&State) -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            for command in self.state.take_worker_commands() {
                self.worker.send(command);
            }
            if done(&self.state) {
                return;
            }
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            assert!(
                !left.is_zero(),
                "timed out waiting for {what}: {:?}",
                self.state.hosts
            );
            if let Ok(action) = self
                .actions
                .recv_timeout(left.min(std::time::Duration::from_millis(10)))
            {
                self.state.apply(action);
            }
        }
    }

    /// Runs for `time` whatever happens.
    fn idle(&mut self, time: std::time::Duration) {
        let end = std::time::Instant::now() + time;
        while std::time::Instant::now() < end {
            self.until("nothing", |_| true);
            if let Ok(action) = self
                .actions
                .recv_timeout(std::time::Duration::from_millis(5))
            {
                self.state.apply(action);
            }
        }
    }
}

use crate::hosts::fake::{self as fakes, FakeRemote};

fn remote_only() -> Config {
    Config {
        use_local_host: false,
        ..Default::default()
    }
}

#[test]
fn an_unreachable_host_is_retried_until_forgotten_and_a_refused_one_is_not() {
    let world = fakes::FakeWorld::new();
    let offline = fakes::remote_host("studio-host");
    offline.lock().unwrap().answering = false;
    let remote = FakeRemote::new(vec![offline]);
    let config = Config {
        remote_hosts: vec![record(&remote_id())],
        ..remote_only()
    };
    let mut live = Live::new(config.clone(), &world, &remote);
    live.until("a few attempts", |_| {
        remote.calls.lock().unwrap().attempts >= 3
    });
    assert!(matches!(
        live.state.hosts.remote_link(&remote_id()),
        Some(RemoteLink::Failed { retrying: true, .. })
    ));
    live.state.apply(Action::ForgetRemoteHost(remote_id()));
    live.idle(std::time::Duration::from_millis(60));
    let after = remote.calls.lock().unwrap().attempts;
    live.idle(std::time::Duration::from_millis(100));
    assert_eq!(
        remote.calls.lock().unwrap().attempts,
        after,
        "forgotten: no attempt"
    );

    let mut refused = FakeRemote::new(Vec::new());
    refused.refusal = ClientError::Unauthorized("device_revoked".into());
    let mut live = Live::new(config, &world, &refused);
    live.until("the refusal", |state| {
        matches!(
            state.hosts.remote_link(&remote_id()),
            Some(RemoteLink::Unauthorized(_))
        )
    });
    live.idle(std::time::Duration::from_millis(100));
    assert_eq!(refused.calls.lock().unwrap().attempts, 1, "not retried");
}

#[test]
fn turning_this_machines_service_off_only_disconnects_and_on_connects_again() {
    let world = fakes::FakeWorld::new();
    world.install();
    world.start();
    let studio = fakes::remote_host("studio-host");
    let remote = FakeRemote::new(vec![studio.clone()]);
    let config = Config {
        remote_hosts: vec![record(&remote_id())],
        ..Default::default()
    };
    let mut live = Live::new(config, &world, &remote);
    live.until("both Hosts", |state| state.hosts.listed().count() == 2);
    let mark = world.mark();
    live.state.apply(Action::SetUseLocalHost(false));
    live.until("the local client gone", |_| {
        world.host.lock().unwrap().open_connections() == 0
    });
    live.idle(std::time::Duration::from_millis(50));
    assert_eq!(world.changes_since(mark), [], "the service is left running");
    let listed: Vec<_> = live
        .state
        .hosts
        .listed()
        .map(|slot| slot.host_id.clone())
        .collect();
    assert_eq!(listed, [remote_id()]);
    assert_eq!(studio.lock().unwrap().open_connections(), 1, "the studio's");
    // On again: connected again to the same service.
    live.state.apply(Action::SetUseLocalHost(true));
    live.until("the local Host again", |state| {
        state.hosts.listed().count() == 2
    });
    assert_eq!(world.host.lock().unwrap().open_connections(), 1);
    assert_eq!(
        world.changes_since(mark),
        [],
        "nothing installed or started"
    );
}

#[test]
fn this_machines_host_saved_as_a_remote_one_keeps_one_client() {
    let world = fakes::FakeWorld::new();
    world.install();
    world.start();
    let same = fakes::remote_host(fakes::HOST_ID);
    let remote = FakeRemote::new(vec![same.clone()]);
    let config = Config {
        remote_hosts: vec![record(&fx::host_id())],
        ..Default::default()
    };
    let mut live = Live::new(config, &world, &remote);
    live.until("the local Host", |state| {
        matches!(state.hosts.local_setup, LocalSetup::Ready { .. })
    });
    // Over local IPC only: a remote client that came up first is let go.
    live.until("one client", |_| {
        same.lock().unwrap().open_connections() == 0
    });
    live.idle(std::time::Duration::from_millis(50));
    assert_eq!(same.lock().unwrap().open_connections(), 0);
    assert_eq!(world.host.lock().unwrap().open_connections(), 1);
    assert_eq!(live.state.settings_host_id(), Some(fx::host_id()));
}

#[test]
fn a_forgotten_hosts_late_connection_makes_no_slot() {
    let config = Config {
        remote_hosts: vec![record(&remote_id())],
        ..remote_only()
    };
    let (mut state, _directory) = state_with(config);
    state.start_hosts(state.local_policy());
    state.apply(Action::ForgetRemoteHost(remote_id()));
    // The worker's client came up before it read the forget.
    state.apply(Action::ClientEvent {
        host_id: remote_id(),
        event: ClientUpdate::Connected {
            welcome: remote_welcome(&remote_id(), DeviceRole::Owner),
            machine: None,
            restarted: false,
        },
    });
    assert!(state.hosts.slot(&remote_id()).is_none());
    assert_eq!(state.settings_host_id(), None);
}

#[test]
fn a_pairing_request_does_not_print_its_one_time_code() {
    let request = PairRequest {
        link: pairing_link().into(),
        address: None,
        relay: None,
        known: Vec::new(),
    };
    let printed = format!("{request:?} {:?}", WorkerCommand::Pair(request.clone()));
    assert!(
        !printed.contains(pairing_link().trim_start_matches("meerkat://pair#")),
        "{printed}"
    );
}

// Route-edit/generation fencing is exercised by the actual peer connector in
// remote_hosts_peer_tests and hosts::worker::peer_lifecycle_tests.

// ---- What a remote Host is called here ----

/// Remote Host `id` connected again, its handshake naming its computer `name`, reached at
/// `address`.
fn reconnect_as(state: &mut State, id: &HostId, name: &str, address: &str) {
    state.apply(Action::ClientEvent {
        host_id: id.clone(),
        event: ClientUpdate::Connected {
            welcome: remote_welcome(id, DeviceRole::Owner),
            machine: Some(meerkat_client::HostMachine {
                name: name.into(),
                route: meerkat_client::HostRoute::Direct(address.into()),
            }),
            restarted: false,
        },
    });
}

fn saved_on_disk(directory: &tempfile::TempDir) -> Config {
    let text = std::fs::read_to_string(directory.path().join("settings.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn rename(state: &mut State, id: &HostId, alias: &str) {
    state.apply(Action::BeginHostRename(id.clone()));
    state.apply(Action::EditHostAlias(alias.into()));
    state.apply(Action::SaveHostAlias);
}

#[test]
fn a_connection_names_the_host_as_its_computer_calls_itself_now() {
    let config = Config {
        remote_hosts: vec![record(&remote_id())],
        ..remote_only()
    };
    let (mut state, directory) = state_with(config);
    state.start_hosts(state.local_policy());
    assert_eq!(state.host_name(&remote_id()), "Studio Mac");

    reconnect_as(&mut state, &remote_id(), "build-01", "10.0.0.5");

    assert_eq!(state.host_name(&remote_id()), "build-01");
    assert_eq!(state.hosts.remotes()[0].name, "build-01");
    assert_eq!(saved_on_disk(&directory).remote_hosts[0].name, "build-01");
    let machine = state.hosts.slot(&remote_id()).unwrap().machine.clone();
    assert_eq!(
        machine.unwrap().route,
        meerkat_client::HostRoute::Direct("10.0.0.5".into())
    );
    // A Host that sent no name keeps the one it had.
    reconnect_as(&mut state, &remote_id(), "", "10.0.0.5");
    assert_eq!(state.host_name(&remote_id()), "build-01");
}

#[test]
fn an_alias_given_here_is_shown_and_outlasts_renames_and_pairing_again() {
    let config = Config {
        remote_hosts: vec![record(&remote_id())],
        ..remote_only()
    };
    let (mut state, directory) = state_with(config);
    state.start_hosts(state.local_policy());
    connect_remote(&mut state, &remote_id(), DeviceRole::Owner, 1);
    requests(&mut state);

    state.apply(Action::BeginHostRename(remote_id()));
    assert_eq!(state.host_rename, Some((remote_id(), String::new())));
    state.apply(Action::EditHostAlias("  构建机  ".into()));
    state.apply(Action::SaveHostAlias);
    assert_eq!(state.host_rename, None);
    assert_eq!(state.host_name(&remote_id()), "构建机");
    assert_eq!(
        saved_on_disk(&directory).remote_hosts[0].alias.as_deref(),
        Some("构建机")
    );
    // Nothing goes to the Host: the alias is this desktop's.
    assert!(requests(&mut state).is_empty());

    // The computer renamed: its own name follows, the alias stays.
    reconnect_as(&mut state, &remote_id(), "build-02", "10.0.0.5");
    assert_eq!(state.hosts.remotes()[0].name, "build-02");
    assert_eq!(state.host_name(&remote_id()), "构建机");

    // Paired again (a new address): the record is replaced, the alias kept.
    state.apply(Action::RemoteHost(RemoteHostEvent::Paired(
        super::fixtures::remote_record(remote_id().as_str(), "10.0.0.9"),
    )));
    assert_eq!(
        state.config.remote_hosts[0].alias.as_deref(),
        Some("构建机")
    );
    assert_eq!(state.host_name(&remote_id()), "构建机");

    // Editing starts from the alias; a blank one goes back to the computer's name.
    state.apply(Action::BeginHostRename(remote_id()));
    assert_eq!(state.host_rename, Some((remote_id(), "构建机".into())));
    state.apply(Action::EditHostAlias("   ".into()));
    state.apply(Action::SaveHostAlias);
    assert_eq!(state.config.remote_hosts[0].alias, None);
    assert_eq!(state.host_name(&remote_id()), "Studio Mac");
    assert_eq!(saved_on_disk(&directory).remote_hosts[0].alias, None);
}

#[test]
fn only_a_saved_remote_host_takes_an_alias_and_a_cancelled_one_changes_nothing() {
    let config = Config {
        remote_hosts: vec![record(&remote_id())],
        ..Default::default()
    };
    let (mut state, _directory) = state_with(config);
    state.start_hosts(state.local_policy());
    connect_local(&mut state);
    // This computer is 本机 here, whatever it is called.
    state.apply(Action::BeginHostRename(fx::host_id()));
    assert_eq!(state.host_rename, None);

    state.apply(Action::BeginHostRename(remote_id()));
    state.apply(Action::EditHostAlias("构建机".into()));
    state.apply(Action::CancelHostRename);
    state.apply(Action::SaveHostAlias);
    assert_eq!(state.config.remote_hosts[0].alias, None);

    // Forgetting the Host being renamed ends the rename.
    rename(&mut state, &remote_id(), "构建机");
    state.apply(Action::BeginHostRename(remote_id()));
    state.apply(Action::ForgetRemoteHost(remote_id()));
    assert_eq!(state.host_rename, None);
}

// ---- Owner management of a remote Host ----

#[test]
fn changed_peer_routes_reconnect_without_replacing_identity() {
    let world = fakes::FakeWorld::new();
    let remote = FakeRemote::new(vec![fakes::remote_host("studio-host")]);
    let config = Config {
        remote_hosts: vec![record(&remote_id())],
        ..remote_only()
    };
    let mut live = Live::new(config, &world, &remote);
    live.until("the Host connected", |s| {
        s.hosts
            .slot(&remote_id())
            .is_some_and(|s| s.connection_state == ConnectionState::Connected)
    });
    let attempts = remote.calls.lock().unwrap().attempts;
    let original = live.state.config.remote_hosts[0].peer.binding().clone();
    live.state.apply(Action::SetRemoteConnection {
        host_id: remote_id(),
        address: "192.0.2.8:47615".into(),
        relay: "https://relay.example.com".into(),
    });
    live.until("changed hints reconnect", |_| {
        remote.calls.lock().unwrap().attempts > attempts
    });
    let saved = &live.state.config.remote_hosts[0].peer;
    assert_eq!(saved.binding(), &original);
    assert_eq!(saved.candidates().addresses[0].host(), "192.0.2.8");
    assert_eq!(
        saved.candidates().relay_urls[0].as_str(),
        "https://relay.example.com/"
    );
}

#[test]
fn a_connection_change_that_fails_says_why() {
    let (mut state, _directory) = state_with(Config {
        remote_hosts: vec![record(&remote_id())],
        ..Default::default()
    });
    state.start_hosts(state.local_policy());
    connect_remote(&mut state, &remote_id(), DeviceRole::Owner, 1);
    state.apply(Action::SetRemoteConnection {
        host_id: remote_id(),
        address: "192.168.1.5:47615".into(),
        relay: "https://relay.example.com/".into(),
    });
    state.take_worker_commands();
    let status = |state: &State| {
        crate::operation_text::remote_link_status(&state.hosts, &remote_id(), state.locale())
    };
    assert_eq!(status(&state).0, crate::operation_text::LinkTone::Pending);
    state.apply(Action::RemoteHost(RemoteHostEvent::ConnectFailed {
        host_id: remote_id(),
        error: ClientError::Connect("the relay refused".into()),
        retrying: false,
    }));
    let (tone, words) = status(&state);
    assert_eq!(tone, crate::operation_text::LinkTone::Failed);
    assert!(words.contains("the relay refused"), "{words}");
}

#[test]
fn pairing_save_failure_keeps_public_record_out_of_memory_and_never_connects() {
    let (mut state, dir) = state_with(Config {
        use_local_host: false,
        ..Config::default()
    });
    commands(&mut state);
    std::fs::create_dir(dir.path().join("settings.json")).unwrap();
    state.apply(Action::RemoteHost(RemoteHostEvent::Paired(record(
        &remote_id(),
    ))));
    assert!(state.config.remote_hosts.is_empty());
    assert!(commands(&mut state).is_empty());
    assert!(matches!(state.hosts.pairing(), RemotePairing::Failed(_)));
    assert!(state.error.is_some());
}

#[test]
fn peer_route_edits_keep_all_identity_pins_and_store_only_original_typed_hints() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../proto/fixtures/connectivity/pairing.json"
    ))
    .unwrap();
    let peer = meerkat_client::pairing_link::PeerHostRecord::from_json(
        &fixture["publicRecord"].to_string(),
    )
    .unwrap();
    let id = HostId::new(peer.binding().host_id.clone()).unwrap();
    let saved = RemoteHostConfig {
        host_id: id.as_str().into(),
        peer: peer.clone(),
        ..record(&id)
    };
    let (mut state, _dir) = state_with(Config {
        remote_hosts: vec![saved],
        use_local_host: false,
        ..Config::default()
    });
    state.start_hosts(state.local_policy());
    commands(&mut state);
    state.apply(Action::SetRemoteConnection {
        host_id: id.clone(),
        address: "HOST.Example.:443\n[2001:db8::1]:443".into(),
        relay: "https://relay.example/".into(),
    });
    let updated = &state.config.remote_hosts[0].peer;
    assert_eq!(updated.binding(), peer.binding());
    assert_eq!(updated.minimum_revision(), peer.minimum_revision());
    let hints = updated.candidates();
    assert_eq!(hints.addresses[0].host(), "host.example");
    assert_eq!(hints.addresses[0].port(), 443);
    assert!(matches!(
        commands(&mut state).as_slice(),
        [WorkerCommand::ReconnectRemote(_)]
    ));
    let before = state.config.clone();
    state.apply(Action::SetRemoteConnection {
        host_id: id,
        address: "wss://host/v1".into(),
        relay: String::new(),
    });
    assert_eq!(state.config, before);
    assert!(state.connection_error.is_some());
    assert!(commands(&mut state).is_empty());
}

#[test]
fn route_updates_are_per_host_and_closed_paths_become_unknown() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../proto/fixtures/connectivity/pairing.json"
    ))
    .unwrap();
    let peer = meerkat_client::pairing_link::PeerHostRecord::from_json(
        &fixture["publicRecord"].to_string(),
    )
    .unwrap();
    let id = HostId::new(peer.binding().host_id.clone()).unwrap();
    let saved = RemoteHostConfig {
        peer,
        ..record(&id)
    };
    let other = HostId::new("another-host").unwrap();
    let (mut state, _dir) = state_with(Config {
        remote_hosts: vec![saved, record(&other)],
        use_local_host: false,
        ..Config::default()
    });
    state.start_hosts(state.local_policy());
    for host_id in [&id, &other] {
        state.apply(Action::ClientEvent {
            host_id: host_id.clone(),
            event: ClientUpdate::Connected {
                welcome: remote_welcome(host_id, DeviceRole::Owner),
                machine: Some(meerkat_client::HostMachine {
                    name: String::new(),
                    route: meerkat_client::HostRoute::Unknown,
                }),
                restarted: false,
            },
        });
    }
    state.apply(Action::ClientEvent {
        host_id: id.clone(),
        event: ClientUpdate::Path(meerkat_client::HostRoute::Relay(
            "https://private.example/".into(),
        )),
    });
    assert_eq!(
        state
            .hosts
            .slot(&other)
            .unwrap()
            .machine
            .as_ref()
            .unwrap()
            .route,
        meerkat_client::HostRoute::Unknown
    );
    state.apply(Action::ClientEvent {
        host_id: id.clone(),
        event: ClientUpdate::Disconnected {
            reason: "closed".into(),
        },
    });
    state.apply(Action::ClientEvent {
        host_id: id.clone(),
        event: ClientUpdate::Path(meerkat_client::HostRoute::Direct("old".into())),
    });
    assert_eq!(
        state
            .hosts
            .slot(&id)
            .unwrap()
            .machine
            .as_ref()
            .unwrap()
            .route,
        meerkat_client::HostRoute::Unknown
    );
}
