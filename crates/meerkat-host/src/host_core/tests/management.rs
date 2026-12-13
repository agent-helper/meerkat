//! Owner management over the dispatcher: a pairing flow is its starter's, device changes
//! name the revision they were read at, and the code itself is never shared.

use super::fixtures::{acknowledged, connect, failure, request};
use super::*;
use crate::application::ConnectionId;
use crate::remote::{PairingView, RemoteCommand, RemoteError, RemoteErrorKind, RemoteEvent};
use meerkat_protocol::view::{
    ClientOperation, ClientReplyPayload, DeviceRole, OperationFailure, PairingState,
    RemoteOperation, RemoteStatusSnapshot,
};

fn listening(core: &mut HostCore) {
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
    fixtures::remote_commands(core);
}

fn start(role: DeviceRole) -> ClientOperation {
    ClientOperation::Remote(RemoteOperation::StartPairing { role: Some(role) })
}

fn read(id: &str) -> ClientOperation {
    ClientOperation::Remote(RemoteOperation::ReadPairing {
        pairing_id: id.into(),
    })
}

fn pairing_link(seed: u8) -> String {
    use meerkat_connectivity::pairing_link::{PairingCode, PeerPairingLink};

    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../proto/fixtures/connectivity/pairing.json"
    ))
    .unwrap();
    let canonical =
        PeerPairingLink::from_json(fixture["cases"][0]["json"].as_str().unwrap()).unwrap();
    PairingCode::new(
        canonical.binding(),
        vec![],
        canonical.relays().to_vec(),
        [seed; 16],
    )
    .unwrap()
    .to_link()
    .unwrap()
}

#[test]
fn pairing_belongs_to_its_flow() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    listening(&mut core);
    let (a, b) = (connect(&mut core), connect(&mut core));
    assert!(acknowledged(&request(
        &mut core,
        a,
        "pair",
        start(DeviceRole::Controller)
    )));
    assert_eq!(
        fixtures::remote_commands(&mut core),
        [RemoteCommand::StartPairingWith(Some(
            DeviceRole::Controller
        ))]
    );
    assert_eq!(
        failure(&request(&mut core, a, "early", read("pair"))),
        "pairing_pending"
    );
    let link = pairing_link(1);
    core.input(Input::Remote(fixtures::pairing_event(
        &core,
        PairingView::Showing {
            role: DeviceRole::Controller,
            url: link.clone(),
            expires_at: std::time::Instant::now() + Duration::from_secs(60),
        },
    )));
    match request(&mut core, a, "show", read("pair")) {
        ClientReplyPayload::Pairing(pairing) => {
            assert_eq!(pairing.state, PairingState::Showing);
            assert_eq!(
                pairing.payload.as_ref().map(|p| p.as_str()),
                Some(link.as_str())
            );
            assert!(!format!("{pairing:?}").contains(&link), "never in Debug");
        }
        other => panic!("not a pairing: {other:?}"),
    }
    // Another client neither sees the code nor cancels the flow.
    assert_eq!(
        failure(&request(&mut core, b, "peek", read("pair"))),
        "not_found"
    );
    let cancel = |revision| {
        ClientOperation::Remote(RemoteOperation::CancelPairing {
            pairing_id: "pair".into(),
            expected_revision: revision,
        })
    };
    assert_eq!(
        failure(&request(&mut core, b, "cancel", cancel(0))),
        "not_found"
    );
    core.disconnect(b);
    assert!(
        fixtures::remote_commands(&mut core).is_empty(),
        "B leaving cancels nothing"
    );
    // Its starter leaving ends it.
    core.disconnect(a);
    assert_eq!(
        fixtures::remote_commands(&mut core),
        [RemoteCommand::CancelPairing]
    );
}

#[test]
fn new_pairing_flow_never_exposes_previous_code_or_completion_while_pending() {
    for prior in [
        PairingView::Showing {
            role: DeviceRole::Owner,
            url: pairing_link(2),
            expires_at: std::time::Instant::now() + Duration::from_secs(60),
        },
        PairingView::Paired {
            name: "old device".into(),
            model: "fixture".into(),
        },
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut core = fixtures::core(dir.path());
        listening(&mut core);
        let owner = connect(&mut core);
        assert!(acknowledged(&request(
            &mut core,
            owner,
            "first",
            start(DeviceRole::Owner)
        )));
        core.input(Input::Remote(fixtures::pairing_event(&core, prior)));
        assert!(acknowledged(&request(
            &mut core,
            owner,
            "second",
            start(DeviceRole::Controller)
        )));
        // The new flow has only been acknowledged. Its actual invitation has not
        // arrived from the remote worker, so neither old URL nor old success is valid.
        assert_eq!(
            failure(&request(&mut core, owner, "early", read("second"))),
            "pairing_pending"
        );
        core.input(Input::Remote(fixtures::pairing_event(
            &core,
            PairingView::Showing {
                role: DeviceRole::Controller,
                url: pairing_link(3),
                expires_at: std::time::Instant::now() + Duration::from_secs(60),
            },
        )));
        let ClientReplyPayload::Pairing(shown) = request(&mut core, owner, "ready", read("second"))
        else {
            panic!("new invitation was not published")
        };
        assert_eq!(shown.state, PairingState::Showing);
        assert_eq!(shown.payload.as_ref().unwrap().as_str(), pairing_link(3));
    }
}

#[test]
fn late_previous_pairing_events_cannot_complete_or_disclose_the_replacement_flow() {
    for already_showing in [false, true] {
        for late in [
            PairingView::Showing {
                role: DeviceRole::Owner,
                url: pairing_link(2),
                expires_at: std::time::Instant::now() + Duration::from_secs(60),
            },
            PairingView::Paired {
                name: "old device".into(),
                model: "old model".into(),
            },
        ] {
            let dir = tempfile::tempdir().unwrap();
            let mut core = fixtures::core(dir.path());
            listening(&mut core);
            let owner = connect(&mut core);
            assert!(acknowledged(&request(
                &mut core,
                owner,
                "A",
                start(DeviceRole::Owner)
            )));
            let generation_a = core.remote.pairing_generation;
            if already_showing {
                core.input(Input::Remote(fixtures::pairing_event(
                    &core,
                    PairingView::Showing {
                        role: DeviceRole::Owner,
                        url: pairing_link(2),
                        expires_at: std::time::Instant::now() + Duration::from_secs(60),
                    },
                )));
            }
            assert!(acknowledged(&request(
                &mut core,
                owner,
                "B",
                start(DeviceRole::Controller)
            )));
            core.input(Input::Remote(RemoteEvent::Pairing(generation_a, late)));
            assert_eq!(
                failure(&request(&mut core, owner, "read-B", read("B"))),
                "pairing_pending"
            );
            core.input(Input::Remote(fixtures::pairing_event(
                &core,
                PairingView::Showing {
                    role: DeviceRole::Controller,
                    url: pairing_link(3),
                    expires_at: std::time::Instant::now() + Duration::from_secs(60),
                },
            )));
            let ClientReplyPayload::Pairing(value) =
                request(&mut core, owner, "ready-B", read("B"))
            else {
                panic!("B result missing")
            };
            assert_eq!(value.state, PairingState::Showing);
            assert_eq!(value.role, DeviceRole::Controller);
            assert_eq!(value.payload.as_ref().unwrap().as_str(), pairing_link(3));
        }
    }
}

#[test]
fn cancelled_disabled_or_dead_pairing_holders_cannot_publish_into_a_new_flow() {
    for end in ["cancel", "off", "disconnect"] {
        let dir = tempfile::tempdir().unwrap();
        let mut core = fixtures::core(dir.path());
        listening(&mut core);
        let mut owner = connect(&mut core);
        assert!(acknowledged(&request(
            &mut core,
            owner,
            "A",
            start(DeviceRole::Owner)
        )));
        let generation_a = core.remote.pairing_generation;
        match end {
            "cancel" => {
                let revision = core.remote_revisions.pairing;
                assert!(acknowledged(&request(
                    &mut core,
                    owner,
                    "cancel-A",
                    ClientOperation::Remote(RemoteOperation::CancelPairing {
                        pairing_id: "A".into(),
                        expected_revision: revision
                    })
                )));
            }
            "off" => {
                fixtures::remote_enabled(&mut core, owner, false);
                listening(&mut core);
            }
            "disconnect" => {
                core.disconnect(owner);
                owner = connect(&mut core);
            }
            _ => unreachable!(),
        }
        assert!(acknowledged(&request(
            &mut core,
            owner,
            "B",
            start(DeviceRole::Controller)
        )));
        let revision = core.remote_revisions.pairing;
        for old in [
            PairingView::Idle,
            PairingView::Showing {
                role: DeviceRole::Controller,
                url: "old code".into(),
                expires_at: std::time::Instant::now() + Duration::from_secs(60),
            },
            PairingView::Paired {
                name: "old device".into(),
                model: "old".into(),
            },
        ] {
            core.input(Input::Remote(RemoteEvent::Pairing(generation_a, old)));
            assert_eq!(
                failure(&request(&mut core, owner, "read-B", read("B"))),
                "pairing_pending"
            );
            assert_eq!(core.remote_revisions.pairing, revision);
        }
        core.input(Input::Remote(RemoteEvent::PairingError(
            generation_a,
            RemoteError::new(RemoteErrorKind::PairingNotSaved, "old error"),
        )));
        assert!(core.remote.error.is_none());
        assert_eq!(core.remote_revisions.pairing, revision);
    }
}

#[test]
fn explicit_peer_retry_cannot_publish_late_completion_from_retired_invitation() {
    for changed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut core = fixtures::core(dir.path());
        listening(&mut core);
        let owner = connect(&mut core);
        assert!(acknowledged(&request(
            &mut core,
            owner,
            "A",
            start(DeviceRole::Owner)
        )));
        let generation_a = core.remote.pairing_generation;
        core.input(Input::Remote(fixtures::pairing_event(
            &core,
            PairingView::Showing {
                role: DeviceRole::Controller,
                url: "old".into(),
                expires_at: std::time::Instant::now() + Duration::from_secs(60),
            },
        )));
        let ClientReplyPayload::Pairing(before) =
            request(&mut core, owner, "before-reconfigure", read("A"))
        else {
            panic!("A snapshot missing")
        };
        let mut peer = core.settings.remote.peer.as_ref().unwrap().project();
        if changed {
            peer.bind_address = "127.0.0.1:47616".into();
        }
        assert!(matches!(
            fixtures::update_settings(
                &mut core,
                owner,
                meerkat_protocol::view::HostSettingsPatch {
                    peer_connectivity: Some(peer),
                    ..Default::default()
                }
            ),
            ClientReplyPayload::SettingsUpdate(_)
        ));
        core.input(Input::Remote(RemoteEvent::Pairing(
            generation_a,
            PairingView::Paired {
                name: "old device".into(),
                model: "old".into(),
            },
        )));
        let ClientReplyPayload::Pairing(value) =
            request(&mut core, owner, "after-reconfigure", read("A"))
        else {
            panic!("pairing result missing")
        };
        assert_eq!(value.state, PairingState::Cancelled);
        assert!(
            value.revision > before.revision,
            "retirement must invalidate the watched pairing snapshot"
        );
        assert!(value.payload.is_none() && value.device_name.is_none());
    }
}

#[test]
fn owner_role_pairing_issues_an_owner_token() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    listening(&mut core);
    let a = connect(&mut core);
    assert!(acknowledged(&request(
        &mut core,
        a,
        "pair",
        start(DeviceRole::Owner)
    )));
    assert_eq!(
        fixtures::remote_commands(&mut core),
        [RemoteCommand::StartPairingWith(Some(DeviceRole::Owner))]
    );
}

#[test]
fn device_change_checks_the_devices_revision() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let device = crate::remote::devices::Device {
        id: "phone-1".into(),
        name: "Phone".into(),
        display_name: None,
        role: meerkat_protocol::view::DeviceRole::Controller,
        kind: meerkat_protocol::view::ManagedDeviceKind::Mobile,
        model: "iPhone".into(),
        public_key: "key".into(),
        paired_at: 1,
        last_connected_at: None,
    };
    core.input(Input::Remote(RemoteEvent::Devices(Ok(vec![
        device.clone(),
    ]))));
    let a = connect(&mut core);
    let page = match request(
        &mut core,
        a,
        "devices",
        ClientOperation::Remote(RemoteOperation::ReadDevices {
            cursor: None,
            limit: 10,
        }),
    ) {
        ClientReplyPayload::Devices(page) => *page,
        other => panic!("not devices: {other:?}"),
    };
    assert_eq!(page.devices.len(), 1);
    assert_eq!(page.devices[0].role, DeviceRole::Controller);
    let revoke = |revision| {
        ClientOperation::Remote(RemoteOperation::RevokeDevice {
            device_id: "phone-1".into(),
            expected_revision: revision,
        })
    };
    core.input(Input::Remote(RemoteEvent::Devices(Ok(vec![device]))));
    assert_eq!(
        failure(&request(&mut core, a, "stale", revoke(page.revision))),
        "revision_conflict"
    );
    assert!(fixtures::remote_commands(&mut core).is_empty());
    assert!(acknowledged(&request(
        &mut core,
        a,
        "revoke",
        revoke(page.revision + 1)
    )));
    assert!(
        matches!(fixtures::remote_commands(&mut core).as_slice(), [RemoteCommand::RevokeChecked { id, protect_owner: false, change_id: Some(_) }] if id == "phone-1")
    );
}

fn remote_status(core: &mut HostCore, a: ConnectionId) -> RemoteStatusSnapshot {
    match request(
        core,
        a,
        "status",
        ClientOperation::Remote(RemoteOperation::ReadStatus),
    ) {
        ClientReplyPayload::Remote(status) => *status,
        other => panic!("not a remote status: {other:?}"),
    }
}

fn not_saved(core: &mut HostCore, kind: RemoteErrorKind, message: &str) {
    core.input(Input::Remote(RemoteEvent::Error(RemoteError::new(
        kind, message,
    ))));
}

/// What the remote thread could not save shows in the status by its code, apart from the
/// listener's own failure, until the next remote change: as `RemoteState.error` is cleared.
#[test]
fn a_remote_save_failure_shows_in_the_status_until_the_next_change() {
    use RemoteErrorKind as K;
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let a = connect(&mut core);
    assert_eq!(remote_status(&mut core, a).last_error, None);
    for (kind, code) in [
        (K::RevokeNotSaved, "revoke_not_saved"),
        (K::RenameNotSaved, "rename_not_saved"),
        (K::DeviceNotPaired, "device_not_paired"),
        (K::PairingNotSaved, "pairing_not_saved"),
        (K::ReconnectNotSaved, "reconnect_not_saved"),
    ] {
        not_saved(&mut core, kind, "couldn't save devices.json");
        assert_eq!(
            remote_status(&mut core, a).last_error,
            Some(OperationFailure {
                code: code.into(),
                message: "couldn't save devices.json".into(),
            })
        );
    }
    // The listener failing is the listener's own: the save failure stays beside it.
    core.input(Input::Remote(crate::remote::peer_worker_failed(
        "address in use".into(),
    )));
    let status = remote_status(&mut core, a);
    assert_eq!(
        status.peer.and_then(|peer| peer.error).map(|e| e.code),
        Some("peer_listen_failed".into())
    );
    assert_eq!(
        status.last_error.map(|e| e.code),
        Some("reconnect_not_saved".into())
    );

    not_saved(&mut core, K::RevokeNotSaved, "disk full");
    listening(&mut core);
    assert!(acknowledged(&request(
        &mut core,
        a,
        "pair",
        start(DeviceRole::Controller)
    )));
    assert_eq!(remote_status(&mut core, a).last_error, None);
    fixtures::remote_enabled(&mut core, a, true);
    not_saved(&mut core, K::RenameNotSaved, "disk full");
    fixtures::remote_enabled(&mut core, a, false);
    assert_eq!(remote_status(&mut core, a).last_error, None);
    // Reading changes nothing: it stays until then.
    not_saved(&mut core, K::RevokeNotSaved, "disk full");
    remote_status(&mut core, a);
    assert!(remote_status(&mut core, a).last_error.is_some());
}

/// A pairing failed when the phone it paired could not be saved; another save failing
/// meanwhile does not fail it.
#[test]
fn only_a_phone_that_could_not_be_saved_fails_its_pairing() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    listening(&mut core);
    let a = connect(&mut core);
    let pairing = |core: &mut HostCore| match request(core, a, "read", read("pair")) {
        ClientReplyPayload::Pairing(pairing) => *pairing,
        other => panic!("not a pairing: {other:?}"),
    };
    for (kind, state) in [
        (RemoteErrorKind::ReconnectNotSaved, PairingState::Cancelled),
        (RemoteErrorKind::PairingNotSaved, PairingState::Failed),
    ] {
        assert!(acknowledged(&request(
            &mut core,
            a,
            "pair",
            start(DeviceRole::Controller)
        )));
        core.input(Input::Remote(fixtures::pairing_event(
            &core,
            PairingView::Showing {
                role: DeviceRole::Controller,
                url: pairing_link(1),
                expires_at: std::time::Instant::now() + Duration::from_secs(60),
            },
        )));
        not_saved(&mut core, kind, "couldn't save devices.json");
        core.input(Input::Remote(fixtures::pairing_event(
            &core,
            PairingView::Idle,
        )));
        let read = pairing(&mut core);
        assert_eq!(read.state, state, "{kind:?}");
        if state == PairingState::Failed {
            let error = read.error.unwrap();
            assert_eq!(
                (error.code.as_str(), error.message.as_str()),
                ("pairing_failed", "couldn't save devices.json")
            );
        }
    }
}

#[test]
fn a_pending_role_write_reserves_the_revision_until_its_result() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let phone = super::fixtures::phone_device(&mut core, "phone-1");
    let mut records = core.remote.devices.clone().unwrap();
    records[0].role = DeviceRole::Owner;
    core.input(Input::Remote(RemoteEvent::Devices(Ok(records))));
    let local = connect(&mut core);
    let revision = core.remote_revisions.devices;
    let change = || {
        ClientOperation::Remote(RemoteOperation::SetDeviceRole {
            device_id: "phone-1".into(),
            expected_revision: revision,
            role: DeviceRole::Controller,
        })
    };
    assert!(acknowledged(&request(&mut core, local, "first", change())));
    assert_eq!(
        failure(&request(&mut core, local, "stale", change())),
        "revision_conflict"
    );
    assert_eq!(
        failure(&request(
            &mut core,
            phone,
            "pending",
            ClientOperation::ReadSettings
        )),
        "device_change_busy"
    );
}
