use meerkat_protocol::{v1 as pb, view::*};
fn identity() -> HostIdentity {
    HostIdentity {
        host_id: HostId::new("host-1").unwrap(),
        epoch: Epoch::new("run-1").unwrap(),
        protocol_revision: ProtocolRevision::CURRENT,
        service_version: "0.1.0".into(),
        process_id: None,
        os_name: None,
        os_version: None,
        config_dir: None,
    }
}
#[test]
fn remote_owner_requests_keep_revision_role_and_explicit_pairing_identity() {
    for operation in [
        RemoteOperation::RevokeDevice {
            device_id: "device-1".into(),
            expected_revision: 8,
        },
        RemoteOperation::RenameDevice {
            device_id: "device-1".into(),
            expected_revision: 8,
            display_name: None,
        },
        RemoteOperation::SetDeviceRole {
            device_id: "device-1".into(),
            expected_revision: 8,
            role: DeviceRole::Controller,
        },
        RemoteOperation::StartPairing {
            role: Some(DeviceRole::Owner),
        },
        RemoteOperation::CancelPairing {
            pairing_id: "pair-1".into(),
            expected_revision: 9,
        },
    ] {
        let request = ClientRequest {
            id: "owner-op".into(),
            epoch: Some(Epoch::new("run-1").unwrap()),
            operation: ClientOperation::Remote(operation),
        };
        assert_eq!(request.operation.required_role(), DeviceRole::Owner);
        assert!(request.operation.requires_epoch());
        assert_eq!(
            ClientRequest::try_from(pb::DesktopRequest::from(request.clone())).unwrap(),
            request
        );
        let mut wire = pb::DesktopRequest::from(request);
        wire.epoch = None;
        assert!(ClientRequest::try_from(wire).is_err());
    }
}
#[test]
fn remote_reads_do_not_require_epoch() {
    for operation in [
        RemoteOperation::ReadStatus,
        RemoteOperation::ReadDevices {
            cursor: None,
            limit: 25,
        },
        RemoteOperation::ReadPairing {
            pairing_id: "pair-1".into(),
        },
    ] {
        let request = ClientRequest {
            id: "read-1".into(),
            epoch: None,
            operation: ClientOperation::Remote(operation),
        };
        assert!(!request.operation.requires_epoch());
        assert_eq!(request.operation.required_role(), DeviceRole::Owner);
        assert_eq!(
            ClientRequest::try_from(pb::DesktopRequest::from(request.clone())).unwrap(),
            request
        );
    }
}

#[test]
fn pairing_secret_validates_length_and_is_redacted() {
    let secret = SecretString::new("secret-do-not-log").unwrap();
    assert!(!format!("{secret:?}").contains("secret-do-not-log"));
    assert!(SecretString::new(" ").is_err());
    assert!(SecretString::new("x".repeat(4097)).is_err());
}
#[test]
fn remote_write_roles_and_device_lists_fail_closed_and_paginate() {
    let request = pb::DesktopRemoteRequest {
        operation: Some(pb::desktop_remote_request::Operation::StartPairing(
            pb::DesktopStartPairing { role: Some(0) },
        )),
    };
    assert!(RemoteOperation::try_from(request).is_err());
    let device = ManagedDevice {
        id: "device-1".into(),
        name: "手机".into(),
        display_name: Some("我的 iPhone".into()),
        model: "iPhone".into(),
        public_key: "SPKI-base64url".into(),
        role: DeviceRole::Controller,
        kind: ManagedDeviceKind::Mobile,
        paired_at: 123,
        last_connected_at: Some(456),
    };
    let value = DevicePage {
        identity: identity(),
        revision: 8,
        devices: vec![device.clone()],
        next_cursor: Some("page-2".into()),
        error: None,
    };
    assert_eq!(
        DevicePage::try_from(pb::DesktopDevicePage::from(value.clone())).unwrap(),
        value
    );
    let mut wire = pb::DesktopDevicePage::from(value.clone());
    wire.devices[0].role = 999;
    assert!(DevicePage::try_from(wire).is_err());
    let mut wire = pb::DesktopDevicePage::from(value);
    wire.devices.push(device.into());
    assert!(DevicePage::try_from(wire).is_err());
}
#[test]
fn pairing_credentials_are_only_present_while_showing_and_keep_expiry() {
    let value = PairingSnapshot {
        identity: identity(),
        id: "pair-1".into(),
        revision: 9,
        role: DeviceRole::Owner,
        state: PairingState::Showing,
        payload: Some(SecretString::new("meerkat://pair?c=secret-code").unwrap()),
        expires_at_ms: Some(1730000123000),
        device_id: None,
        device_name: None,
        device_model: None,
        error: None,
    };
    assert!(!format!("{value:?}").contains("secret-code"));
    assert_eq!(
        PairingSnapshot::try_from(pb::DesktopPairingSnapshot::from(value.clone())).unwrap(),
        value
    );
    let mut wire = pb::DesktopPairingSnapshot::from(value.clone());
    wire.payload = None;
    assert!(PairingSnapshot::try_from(wire).is_err());
    let mut wire = pb::DesktopPairingSnapshot::from(value);
    wire.state = pb::DesktopPairingState::Cancelled as i32;
    assert!(PairingSnapshot::try_from(wire).is_err());
}
fn peer_status(state: ListenerState, error: Option<OperationFailure>) -> PeerStatus {
    let listening = state == ListenerState::Listening;
    PeerStatus {
        state,
        bound_address: listening.then(|| "127.0.0.1:9765".into()),
        endpoint_id: if listening { vec![1; 32] } else { vec![] },
        direct_addresses: vec![],
        relay_urls: vec![],
        error,
    }
}

#[test]
fn remote_listener_status_requires_a_valid_bound_udp_address() {
    let value = RemoteStatusSnapshot {
        peer: Some(peer_status(ListenerState::Listening, None)),
        identity: identity(),
        revision: 8,
        enabled: true,
        last_error: None,
    };
    assert_eq!(
        RemoteStatusSnapshot::try_from(pb::DesktopRemoteStatus::from(value.clone())).unwrap(),
        value
    );
    let mut wire = pb::DesktopRemoteStatus::from(value);
    wire.peer.as_mut().unwrap().bound_address = Some("127.0.0.1:0".into());
    assert!(RemoteStatusSnapshot::try_from(wire).is_err());
}

#[test]
fn pairing_terminal_states_cannot_keep_secrets_and_failures_require_reasons() {
    let value = PairingSnapshot {
        identity: identity(),
        id: "pair-1".into(),
        revision: 9,
        role: DeviceRole::Controller,
        state: PairingState::Failed,
        payload: None,
        expires_at_ms: None,
        device_id: None,
        device_name: None,
        device_model: None,
        error: None,
    };
    assert!(PairingSnapshot::try_from(pb::DesktopPairingSnapshot::from(value.clone())).is_err());
    let mut wire = pb::DesktopPairingSnapshot::from(value.clone());
    wire.role = 0;
    assert!(PairingSnapshot::try_from(wire).is_err());
    let mut wire = pb::DesktopPairingSnapshot::from(value);
    wire.state = pb::DesktopPairingState::Showing as i32;
    wire.payload = Some("code".into());
    assert!(PairingSnapshot::try_from(wire).is_err());
}

#[test]
fn device_pagination_and_listener_failures_cannot_fabricate_available_state() {
    let page = DevicePage {
        identity: identity(),
        revision: 1,
        devices: vec![],
        next_cursor: Some("next".into()),
        error: None,
    };
    assert!(DevicePage::try_from(pb::DesktopDevicePage::from(page)).is_err());
    for limit in [0, 201] {
        let op = RemoteOperation::ReadDevices {
            cursor: None,
            limit,
        };
        assert!(RemoteOperation::try_from(pb::DesktopRemoteRequest::from(op)).is_err());
    }
    let status = RemoteStatusSnapshot {
        peer: Some(peer_status(ListenerState::Failed, None)),
        identity: identity(),
        revision: 1,
        enabled: true,
        last_error: None,
    };
    assert!(RemoteStatusSnapshot::try_from(pb::DesktopRemoteStatus::from(status)).is_err());
}

/// What the remote side could not save stays apart from how the listener stands: in any
/// state it keeps its stable code and English reason, and a code is required.
#[test]
fn remote_status_keeps_the_last_save_failure_apart_from_the_listener() {
    use prost::Message as _;
    let not_saved = OperationFailure {
        code: "revoke_not_saved".into(),
        message: "couldn't save devices.json: Permission denied".into(),
    };
    let listen_failed = OperationFailure {
        code: "listen_failed".into(),
        message: "address in use".into(),
    };
    for (state, error) in [
        (ListenerState::Off, None),
        (ListenerState::Listening, None),
        (ListenerState::Failed, Some(listen_failed)),
    ] {
        let value = RemoteStatusSnapshot {
            peer: Some(peer_status(state, error)),
            identity: identity(),
            revision: 3,
            enabled: state != ListenerState::Off,
            last_error: Some(not_saved.clone()),
        };
        let bytes = pb::DesktopRemoteStatus::from(value.clone()).encode_to_vec();
        let decoded = pb::DesktopRemoteStatus::decode(bytes.as_slice()).unwrap();
        assert_eq!(RemoteStatusSnapshot::try_from(decoded).unwrap(), value);
    }
    let mut wire = pb::DesktopRemoteStatus::from(RemoteStatusSnapshot {
        peer: None,
        identity: identity(),
        revision: 3,
        enabled: false,
        last_error: None,
    });
    wire.last_error = Some(pb::Failure {
        code: " ".into(),
        message: "no code".into(),
    });
    assert!(RemoteStatusSnapshot::try_from(wire).is_err());
}

#[test]
fn retired_relay_and_wss_tags_do_not_decode_as_current_operations() {
    use prost::Message as _;

    // These were the old length-delimited oneof arms, with empty message bodies.
    for tag in [0x4a, 0x52, 0x5a] {
        let request = pb::DesktopRemoteRequest::decode(&[tag, 0][..]).unwrap();
        assert!(RemoteOperation::try_from(request).is_err(), "tag {tag:#x}");
    }
    assert!(GlobalResource::try_from(10).is_err());
    let reply = pb::DesktopReply::decode(&[0xd2, 0x02, 0][..]).unwrap();
    assert!(reply.result.is_none());
    for tag in [0x0a, 0x12, 0x1a] {
        let request = pb::ClientMessage::decode(&[tag, 0][..]).unwrap();
        assert!(request.kind.is_none(), "tag {tag:#x}");
        let reply = pb::HostMessage::decode(&[tag, 0][..]).unwrap();
        assert!(reply.kind.is_none(), "tag {tag:#x}");
    }
    let request = pb::Request::decode(&[0x5a, 0][..]).unwrap();
    assert!(request.kind.is_none());
    let reply = pb::Reply::decode(&[0x62, 0][..]).unwrap();
    assert!(reply.result.is_none());
}

#[test]
fn retired_listener_fields_are_ignored_on_the_wire() {
    use prost::Message as _;
    let old_fields = [0x20, 2, 0x28, 99, 0x30, 1, 0x3a, 0, 0x42, 0];
    let decoded = pb::DesktopRemoteStatus::decode(old_fields.as_slice()).unwrap();
    assert!(decoded.encode_to_vec().is_empty());
}
