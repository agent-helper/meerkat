//! The Host's start-at-login setting over the protocol: owner-only; setting is a write bound
//! to the run, reading is not.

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
fn service_requests_are_owner_only_and_only_setting_needs_the_epoch() {
    for (operation, writes) in [
        (ServiceOperation::ReadAutoStart, false),
        (ServiceOperation::SetAutoStart(true), true),
        (ServiceOperation::SetAutoStart(false), true),
    ] {
        let request = ClientRequest {
            id: "service-1".into(),
            epoch: writes.then(|| Epoch::new("run-1").unwrap()),
            operation: ClientOperation::Service(operation),
        };
        assert_eq!(request.operation.required_role(), DeviceRole::Owner);
        assert_eq!(request.operation.requires_epoch(), writes);
        assert_eq!(
            ClientRequest::try_from(pb::DesktopRequest::from(request.clone())).unwrap(),
            request
        );
    }
    let mut wire = pb::DesktopRequest::from(ClientRequest {
        id: "service-2".into(),
        epoch: None,
        operation: ClientOperation::Service(ServiceOperation::SetAutoStart(true)),
    });
    wire.epoch = None;
    assert!(
        ClientRequest::try_from(wire).is_err(),
        "a write needs the epoch"
    );
}

#[test]
fn an_empty_service_request_is_refused() {
    let wire = pb::DesktopRequest {
        id: "service-3".into(),
        epoch: None,
        operation: Some(pb::desktop_request::Operation::Service(
            pb::DesktopServiceRequest { operation: None },
        )),
    };
    assert!(ClientRequest::try_from(wire).is_err());
}

#[test]
fn the_auto_start_reply_round_trips() {
    for enabled in [true, false] {
        let reply = ClientReply {
            id: "service-1".into(),
            identity: identity(),
            host_now_ms: None,
            payload: ClientReplyPayload::AutoStart(enabled),
        };
        assert_eq!(
            ClientReply::try_from(pb::DesktopReply::from(reply.clone())).unwrap(),
            reply
        );
    }
}
