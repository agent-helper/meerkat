//! Remote control: the remote thread's start, the switch and pairing.

use super::fixtures;
use super::*;
use crate::application::ConnectionId;
use crate::remote::{PairingView, RemoteCommand, RemoteEvent, devices::Device};
use meerkat_protocol::view::{ClientOperation, ClientReplyPayload, DeviceRole, RemoteOperation};
use settings::RemoteConfig;

fn device(id: &str) -> Device {
    Device {
        id: id.into(),
        name: "Phone".into(),
        display_name: None,
        role: meerkat_protocol::view::DeviceRole::Controller,
        kind: meerkat_protocol::view::ManagedDeviceKind::Mobile,
        model: "iPhone".into(),
        public_key: "k".into(),
        paired_at: 1,
        last_connected_at: None,
    }
}

fn listening(dir: &std::path::Path) -> (HostCore, ConnectionId) {
    let mut core = fixtures::core(dir);
    core.settings.remote.enabled = true;
    core.settings.remote.peer = Some(crate::host_core::settings::PeerConfig {
        bind_address: "127.0.0.1:47615".parse().unwrap(),
        advertised_addresses: vec![crate::host_core::settings::PeerDirectAddress {
            host: "127.0.0.1".into(),
            port: 47615,
        }],
        relay_urls: vec![],
        automatic_port_mapping: false,
        relay_qad_ports: Default::default(),
    });
    core.input(Input::Remote(RemoteEvent::PeerStatus(
        meerkat_protocol::view::PeerStatus {
            state: meerkat_protocol::view::ListenerState::Listening,
            bound_address: Some("127.0.0.1:47615".into()),
            endpoint_id: vec![1; 32],
            direct_addresses: vec![],
            relay_urls: vec![],
            error: None,
        },
    )));
    fixtures::remote_commands(&mut core);
    let c = fixtures::connect(&mut core);
    (core, c)
}

/// What the Host asks the remote thread for when a client starts pairing a controller.
fn started() -> RemoteCommand {
    RemoteCommand::StartPairingWith(Some(DeviceRole::Controller))
}

/// `c` starts pairing a controller as request `id`, which names the pairing.
fn start(core: &mut HostCore, c: ConnectionId, id: &str) {
    let start = ClientOperation::Remote(RemoteOperation::StartPairing {
        role: Some(DeviceRole::Controller),
    });
    let reply = fixtures::request(core, c, id, start);
    assert!(fixtures::acknowledged(&reply), "{reply:?}");
}

/// `c` cancels its pairing `id`, against the pairing as it stands: the reply.
fn try_cancel(core: &mut HostCore, c: ConnectionId, id: &str) -> ClientReplyPayload {
    let cancel = ClientOperation::Remote(RemoteOperation::CancelPairing {
        pairing_id: id.into(),
        expected_revision: core.remote_revisions.pairing,
    });
    fixtures::request(core, c, &format!("cancel-{id}"), cancel)
}

/// `c` cancels its pairing `id`, as leaving the page does.
fn cancel(core: &mut HostCore, c: ConnectionId, id: &str) {
    let reply = try_cancel(core, c, id);
    assert!(fixtures::acknowledged(&reply), "{reply:?}");
}

/// `c` removes the paired phone `id`, against the devices as they stand.
fn revoke(core: &mut HostCore, c: ConnectionId, id: &str) {
    let revoke = ClientOperation::Remote(RemoteOperation::RevokeDevice {
        device_id: id.into(),
        expected_revision: core.remote_revisions.devices,
    });
    let reply = fixtures::request(core, c, &format!("revoke-{id}"), revoke);
    assert!(fixtures::acknowledged(&reply), "{reply:?}");
}

/// Whether `command` is what removing phone `id` asks of the remote thread.
fn revokes(command: &RemoteCommand, id: &str) -> bool {
    matches!(
        command,
        RemoteCommand::RevokeChecked { id: revoked, change_id: Some(_), protect_owner: false }
            if revoked == id
    )
}

/// The settings file as the Host saved it.
fn saved(dir: &std::path::Path) -> HostSettings {
    HostSettings::load(dir).unwrap()
}

#[test]
fn remote_starts_once_and_enables_from_config() {
    let dir = tempfile::tempdir().unwrap();
    let settings = HostSettings {
        remote: RemoteConfig {
            peer: None,
            enabled: true,
        },
        ..Default::default()
    };
    let mut core = HostCore::new(CoreOptions {
        settings,
        ..fixtures::options(dir.path())
    });
    let options = core.take_remote_start().expect("first call starts");
    assert_eq!(options.config_dir, dir.path());
    // Asking the system for the name may block: the remote thread does it.
    assert_eq!(options.host_name, "");
    assert!(core.take_remote_start().is_none());
    assert_eq!(
        fixtures::remote_commands(&mut core),
        [RemoteCommand::PeerSetupRequired]
    );
    assert!(fixtures::remote_commands(&mut core).is_empty());
    let off_dir = tempfile::tempdir().unwrap();
    let mut off = fixtures::core(off_dir.path());
    assert!(off.take_remote_commands().is_empty());
}

#[test]
fn toggling_remote_saves_and_queues_commands() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let c = fixtures::connect(&mut core);
    fixtures::remote_enabled(&mut core, c, true);
    assert_eq!(
        fixtures::remote_commands(&mut core),
        [RemoteCommand::ConfigurePeer(
            core.settings.remote.peer.clone(),
            true
        )]
    );
    assert!(saved(dir.path()).remote.enabled, "the switch is saved");
    core.remote.pairing = PairingView::Showing {
        role: DeviceRole::Controller,
        url: "u".into(),
        expires_at: std::time::Instant::now(),
    };
    fixtures::remote_enabled(&mut core, c, false);
    assert_eq!(
        fixtures::remote_commands(&mut core),
        [RemoteCommand::Disable]
    );
    assert_eq!(core.remote.pairing, PairingView::Idle);
    assert!(!saved(dir.path()).remote.enabled, "the switch is saved");
}

#[test]
fn leaving_before_the_code_shows_still_cancels() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, mut c) = listening(dir.path());
    // Left before the remote thread's `Showing` came back: the page asks to cancel, or the
    // connection that started it goes.
    for (n, disconnect) in [false, true, false].into_iter().enumerate() {
        let id = format!("pair-{n}");
        start(&mut core, c, &id);
        if disconnect {
            core.disconnect(c);
            c = fixtures::connect(&mut core);
        } else {
            cancel(&mut core, c, &id);
        }
        assert_eq!(
            fixtures::remote_commands(&mut core),
            [started(), RemoteCommand::CancelPairing]
        );
        // Cancelled once: the pairing is gone.
        assert_eq!(
            fixtures::failure(&try_cancel(&mut core, c, &id)),
            "not_found"
        );
        assert!(
            fixtures::remote_commands(&mut core).is_empty(),
            "cancelled once"
        );
        // The thread answers each cancel with `Idle`.
        core.input(Input::Remote(fixtures::pairing_event(
            &core,
            PairingView::Idle,
        )));
    }
    // Once the code asked for has come, what is shown is what gets cancelled.
    for (n, shown) in [
        PairingView::Showing {
            role: DeviceRole::Controller,
            url: "u".into(),
            expires_at: std::time::Instant::now(),
        },
        PairingView::Paired {
            name: "P".into(),
            model: "M".into(),
        },
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("shown-{n}");
        start(&mut core, c, &id);
        core.input(Input::Remote(fixtures::pairing_event(&core, shown)));
        core.remote.pairing = PairingView::Idle;
        cancel(&mut core, c, &id);
        assert_eq!(fixtures::remote_commands(&mut core), [started()]);
    }
    // An `Idle` of the thread's own (a pairing that could not be saved) may
    // precede the code: the request stays.
    start(&mut core, c, "own-idle");
    core.input(Input::Remote(fixtures::pairing_event(
        &core,
        PairingView::Idle,
    )));
    cancel(&mut core, c, "own-idle");
    assert_eq!(
        fixtures::remote_commands(&mut core),
        [started(), RemoteCommand::CancelPairing]
    );
    core.input(Input::Remote(fixtures::pairing_event(
        &core,
        PairingView::Idle,
    )));
    // Turning remote control off ends pairing on the thread too.
    fixtures::remote_enabled(&mut core, c, true);
    fixtures::remote_commands(&mut core);
    start(&mut core, c, "off");
    fixtures::remote_enabled(&mut core, c, false);
    cancel(&mut core, c, "off");
    assert_eq!(
        fixtures::remote_commands(&mut core),
        [started(), RemoteCommand::Disable]
    );
}

#[test]
fn only_the_new_code_ends_a_new_request() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, c) = listening(dir.path());
    // Start, cancel, start again: the first cancel's `Idle` comes back before the
    // second code, and the page is left before that code shows.
    start(&mut core, c, "a1");
    cancel(&mut core, c, "a1");
    start(&mut core, c, "a2");
    core.input(Input::Remote(fixtures::pairing_event(
        &core,
        PairingView::Idle,
    )));
    cancel(&mut core, c, "a2");
    let restarted = [
        started(),
        RemoteCommand::CancelPairing,
        started(),
        RemoteCommand::CancelPairing,
    ];
    assert_eq!(fixtures::remote_commands(&mut core), restarted);
    core.input(Input::Remote(fixtures::pairing_event(
        &core,
        PairingView::Idle,
    )));
    // A code shown before a cancel was answered is the old one.
    start(&mut core, c, "b1");
    let old_generation = core.remote.pairing_generation;
    cancel(&mut core, c, "b1");
    start(&mut core, c, "b2");
    core.input(Input::Remote(RemoteEvent::Pairing(
        old_generation,
        PairingView::Showing {
            role: DeviceRole::Controller,
            url: "old".into(),
            expires_at: std::time::Instant::now(),
        },
    )));
    core.input(Input::Remote(fixtures::pairing_event(
        &core,
        PairingView::Idle,
    )));
    cancel(&mut core, c, "b2");
    assert_eq!(fixtures::remote_commands(&mut core), restarted);
    core.input(Input::Remote(fixtures::pairing_event(
        &core,
        PairingView::Idle,
    )));
    // The new code, once every cancel is answered, ends the request.
    start(&mut core, c, "c1");
    cancel(&mut core, c, "c1");
    start(&mut core, c, "c2");
    core.input(Input::Remote(fixtures::pairing_event(
        &core,
        PairingView::Idle,
    )));
    core.input(Input::Remote(fixtures::pairing_event(
        &core,
        PairingView::Showing {
            role: DeviceRole::Controller,
            url: "new".into(),
            expires_at: std::time::Instant::now(),
        },
    )));
    core.remote.pairing = PairingView::Idle;
    cancel(&mut core, c, "c2");
    assert_eq!(fixtures::remote_commands(&mut core), restarted[..3]);
}

#[test]
fn remote_commands_wait_for_the_remote_thread() {
    // What the remote thread is to be told waits until the Host's thread forwards it, after
    // the batch that queued it (see `crate::effects`); a code shown queues nothing.
    let dir = tempfile::tempdir().unwrap();
    let (mut core, c) = listening(dir.path());
    core.input(Input::Remote(RemoteEvent::Devices(Ok(vec![device("d")]))));
    assert!(fixtures::remote_commands(&mut core).is_empty());
    let changes: [&dyn Fn(&mut HostCore); 4] = [
        &|core| start(core, c, "pair"),
        &|core| revoke(core, c, "d"),
        &|core| fixtures::remote_enabled(core, c, false),
        &|core| fixtures::remote_enabled(core, c, true),
    ];
    for change in changes {
        change(&mut core);
        assert!(!fixtures::remote_commands(&mut core).is_empty());
        assert!(fixtures::remote_commands(&mut core).is_empty());
    }
    core.input(Input::Remote(fixtures::pairing_event(
        &core,
        PairingView::Showing {
            role: DeviceRole::Controller,
            url: "u".into(),
            expires_at: std::time::Instant::now(),
        },
    )));
    assert!(fixtures::remote_commands(&mut core).is_empty());
    cancel(&mut core, c, "pair");
    assert_eq!(
        fixtures::remote_commands(&mut core),
        [RemoteCommand::CancelPairing]
    );
    assert!(fixtures::remote_commands(&mut core).is_empty());
}

#[test]
fn revoke_and_pairing_actions_queue_commands() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, c) = listening(dir.path());
    core.input(Input::Remote(RemoteEvent::Devices(Ok(vec![device("d1")]))));
    // Pairing starts without waiting for the thread to show a code, and is
    // cancelled the same way.
    start(&mut core, c, "pair");
    revoke(&mut core, c, "d1");
    cancel(&mut core, c, "pair");
    let queued = fixtures::remote_commands(&mut core);
    assert_eq!(queued.len(), 3, "{queued:?}");
    assert_eq!(queued[0], started());
    assert!(revokes(&queued[1], "d1"), "{queued:?}");
    assert_eq!(queued[2], RemoteCommand::CancelPairing);
    assert_eq!(
        fixtures::failure(&try_cancel(&mut core, c, "pair")),
        "not_found"
    );
    assert!(fixtures::remote_commands(&mut core).is_empty());
    start(&mut core, c, "again");
    assert_eq!(fixtures::remote_commands(&mut core), [started()]);
    core.remote.pairing = PairingView::Paired {
        name: "P".into(),
        model: "M".into(),
    };
    cancel(&mut core, c, "again");
    assert_eq!(
        fixtures::remote_commands(&mut core),
        [RemoteCommand::CancelPairing]
    );
    assert_eq!(core.remote.pairing, PairingView::Idle);
}

#[test]
fn remote_events_update_the_view() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let c = fixtures::connect(&mut core);
    assert_eq!(core.remote, crate::host_core::RemoteState::default());
    core.input(Input::Remote(RemoteEvent::Devices(Ok(vec![device("a")]))));
    assert_eq!(core.remote.devices, Ok(vec![device("a")]));
    core.input(Input::Remote(RemoteEvent::Devices(Err("bad".into()))));
    assert_eq!(core.remote.devices, Err("bad".into()));
    core.input(Input::Remote(crate::remote::peer_worker_failed(
        "nope".into(),
    )));
    let failure = core
        .remote
        .peer
        .as_ref()
        .and_then(|peer| peer.error.as_ref())
        .unwrap();
    assert_eq!(failure.message, "nope");
    let save =
        crate::remote::RemoteError::new(crate::remote::RemoteErrorKind::RevokeNotSaved, "save");
    core.input(Input::Remote(RemoteEvent::Error(save.clone())));
    assert_eq!(core.remote.error, Some(save.clone()));
    // A pairing started (listening again) or a phone's removal clears it.
    core.settings.remote.enabled = true;
    core.settings.remote.peer = Some(crate::host_core::settings::PeerConfig {
        bind_address: "127.0.0.1:47615".parse().unwrap(),
        advertised_addresses: vec![crate::host_core::settings::PeerDirectAddress {
            host: "127.0.0.1".into(),
            port: 47615,
        }],
        relay_urls: vec![],
        automatic_port_mapping: false,
        relay_qad_ports: Default::default(),
    });
    core.input(Input::Remote(RemoteEvent::PeerStatus(
        meerkat_protocol::view::PeerStatus {
            state: meerkat_protocol::view::ListenerState::Listening,
            bound_address: Some("127.0.0.1:47615".into()),
            endpoint_id: vec![1; 32],
            direct_addresses: vec![],
            relay_urls: vec![],
            error: None,
        },
    )));
    assert_eq!(core.remote.error, Some(save.clone()));
    start(&mut core, c, "pair");
    assert_eq!(core.remote.error, None);
    core.input(Input::Remote(RemoteEvent::Error(save)));
    core.input(Input::Remote(RemoteEvent::Devices(Ok(vec![device("d")]))));
    revoke(&mut core, c, "d");
    assert_eq!(core.remote.error, None);
    let showing = PairingView::Showing {
        role: DeviceRole::Controller,
        url: "u".into(),
        expires_at: std::time::Instant::now(),
    };
    core.input(Input::Remote(fixtures::pairing_event(
        &core,
        showing.clone(),
    )));
    assert_eq!(core.remote.pairing, showing);
    assert_eq!(fixtures::saved_settings(&mut core), None, "nothing to save");
}

#[test]
fn pairing_issue_failure_ends_pending_and_expiry_never_exports_the_secret() {
    use meerkat_protocol::view::PairingState;
    let dir = tempfile::tempdir().unwrap();
    let (mut core, c) = listening(dir.path());
    start(&mut core, c, "failed-start");
    core.input(Input::Remote(RemoteEvent::Error(
        crate::remote::RemoteError::new(
            crate::remote::RemoteErrorKind::PairingNotSaved,
            "Invitation unavailable",
        ),
    )));
    core.input(Input::Remote(fixtures::pairing_event(
        &core,
        PairingView::Idle,
    )));
    let reply = fixtures::request(
        &mut core,
        c,
        "read-failed",
        ClientOperation::Remote(RemoteOperation::ReadPairing {
            pairing_id: "failed-start".into(),
        }),
    );
    assert!(matches!(reply,ClientReplyPayload::Pairing(v) if v.state==PairingState::Failed));
    start(&mut core, c, "expired-start");
    core.input(Input::Remote(fixtures::pairing_event(
        &core,
        PairingView::Showing {
            role: DeviceRole::Controller,
            url: "expired".into(),
            expires_at: Instant::now() - Duration::from_secs(1),
        },
    )));
    let reply = fixtures::request(
        &mut core,
        c,
        "read-expired",
        ClientOperation::Remote(RemoteOperation::ReadPairing {
            pairing_id: "expired-start".into(),
        }),
    );
    match reply {
        ClientReplyPayload::Pairing(v) => {
            assert_eq!(v.state, PairingState::Expired);
            assert!(v.payload.is_none());
        }
        other => panic!("{other:?}"),
    }
}
