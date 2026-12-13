use meerkat_protocol::{decode_frame, encode_frame, v1 as pb, view::*};
use prost::Message;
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
fn failure_and_acknowledgement_replies_preserve_request_identity() {
    for payload in [
        ClientReplyPayload::Failure(Box::new(OperationFailure {
            code: "revision_conflict".into(),
            message: "stale settings".into(),
        })),
        ClientReplyPayload::Acknowledged(Box::new(OperationAcknowledged { revision: None })),
    ] {
        let value = ClientReply {
            id: "request-1".into(),
            identity: identity(),
            host_now_ms: Some(1730000000000),
            payload,
        };
        let frame = encode_frame(&pb::HostMessage {
            kind: Some(pb::host_message::Kind::DesktopReply(
                pb::DesktopReply::from(value.clone()),
            )),
        });
        let message = pb::HostMessage::decode(decode_frame(&frame).unwrap().as_slice()).unwrap();
        let Some(pb::host_message::Kind::DesktopReply(reply)) = message.kind else {
            panic!()
        };
        assert_eq!(ClientReply::try_from(reply).unwrap(), value);
    }
}
#[test]
fn service_handshake_and_desktop_requests_have_unambiguous_shared_envelopes() {
    let value = ClientRequest {
        id: "read-1".into(),
        epoch: None,
        operation: ClientOperation::ReadSettings,
    };
    let frame = encode_frame(&pb::ClientMessage {
        kind: Some(pb::client_message::Kind::DesktopRequest(
            value.clone().into(),
        )),
    });
    let message = pb::ClientMessage::decode(decode_frame(&frame).unwrap().as_slice()).unwrap();
    let Some(pb::client_message::Kind::DesktopRequest(request)) = message.kind else {
        panic!()
    };
    assert_eq!(ClientRequest::try_from(request).unwrap(), value);
    let hello = pb::ServiceHello {
        request_id: "hello-1".into(),
        protocol_revision: meerkat_protocol::view::ProtocolRevision::CURRENT.0,
        profile: pb::ClientProfile::Desktop as i32,
    };
    let frame = encode_frame(&pb::ClientMessage {
        kind: Some(pb::client_message::Kind::ServiceHello(hello.clone())),
    });
    let message = pb::ClientMessage::decode(decode_frame(&frame).unwrap().as_slice()).unwrap();
    assert_eq!(
        message.kind,
        Some(pb::client_message::Kind::ServiceHello(hello))
    );
}
#[test]
fn reply_cannot_embed_a_resource_from_another_host_or_epoch() {
    let opened = SessionOpened {
        identity: identity(),
        session: SessionAddress::new(Provider::Codex, "service-1").unwrap(),
        revision: 3,
        input: None,
    };
    let mut reply = ClientReply {
        id: "request-1".into(),
        identity: identity(),
        host_now_ms: None,
        payload: ClientReplyPayload::SessionOpened(Box::new(opened)),
    };
    let wire = pb::DesktopReply::from(reply.clone());
    assert_eq!(ClientReply::try_from(wire).unwrap(), reply);
    reply.identity.epoch = Epoch::new("different-run").unwrap();
    assert!(ClientReply::try_from(pb::DesktopReply::from(reply)).is_err());
}
#[test]
fn reply_rejects_missing_result_identity_and_blank_request_id() {
    let value = ClientReply {
        id: "request-1".into(),
        identity: identity(),
        host_now_ms: None,
        payload: ClientReplyPayload::Acknowledged(Box::new(OperationAcknowledged {
            revision: Some(3),
        })),
    };
    let mut wire = pb::DesktopReply::from(value.clone());
    wire.result = None;
    assert!(ClientReply::try_from(wire).is_err());
    let mut wire = pb::DesktopReply::from(value.clone());
    wire.identity = None;
    assert!(ClientReply::try_from(wire).is_err());
    let mut wire = pb::DesktopReply::from(value);
    wire.id.clear();
    assert!(ClientReply::try_from(wire).is_err());
}
