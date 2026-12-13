use meerkat_protocol::{
    v1 as pb,
    view::{
        ClientOperation, ClientRequest, DeviceRole, Epoch, HostSettingsPatch, Provider,
        SessionAddress, SubmitMode,
    },
};
use std::collections::BTreeMap;

fn session() -> SessionAddress {
    SessionAddress::new(Provider::Codex, "host-session-1").unwrap()
}

#[test]
fn settings_write_keeps_revision_and_requires_owner_and_epoch() {
    let request = ClientRequest {
        id: "settings-1".into(),
        epoch: Some(Epoch::new("boot-1").unwrap()),
        operation: ClientOperation::UpdateSettings {
            expected_revision: 7,
            patch: HostSettingsPatch {
                runtime_paths: BTreeMap::from([(Provider::Codex, None)]),
                ..Default::default()
            },
        },
    };
    assert_eq!(request.operation.required_role(), DeviceRole::Owner);
    let mut wire = pb::DesktopRequest::from(request.clone());
    assert_eq!(ClientRequest::try_from(wire.clone()).unwrap(), request);
    wire.epoch = None;
    assert!(ClientRequest::try_from(wire).is_err());
}

#[test]
fn read_and_selection_are_not_execution_requests() {
    for operation in [
        ClientOperation::ReadSettings,
        ClientOperation::ReadSnapshot {
            source_filter: Default::default(),
            cursor: Some("page-2".into()),
            limit: 50,
        },
        ClientOperation::SetClientView(None),
        ClientOperation::ReadConversation {
            session: session(),
            before: Some(20),
            limit: 50,
        },
    ] {
        let request = ClientRequest {
            id: "read-1".into(),
            epoch: None,
            operation,
        };
        assert_eq!(
            ClientRequest::try_from(pb::DesktopRequest::from(request.clone())).unwrap(),
            request
        );
    }
}

#[test]
fn send_enqueue_and_steer_preserve_logical_request_identity_and_attachment_ids() {
    for mode in [SubmitMode::Send, SubmitMode::Enqueue, SubmitMode::Steer] {
        let request = ClientRequest {
            id: "input-1".into(),
            epoch: Some(Epoch::new("boot-1").unwrap()),
            operation: ClientOperation::SubmitInput {
                session: session(),
                text: "你好\nnext".into(),
                attachments: vec!["image-1".into()],
                mode,
            },
        };
        assert_eq!(request.operation.required_role(), DeviceRole::Controller);
        assert_eq!(
            ClientRequest::try_from(pb::DesktopRequest::from(request.clone())).unwrap(),
            request
        );
    }
}

#[test]
fn malformed_page_or_unknown_submission_does_not_become_another_operation() {
    let mut request = pb::DesktopRequest {
        id: "read-1".into(),
        epoch: None,
        operation: Some(pb::desktop_request::Operation::ReadConversation(
            pb::DesktopReadConversation {
                session: Some(pb::SessionAddress {
                    provider: pb::Provider::Codex as i32,
                    session_id: "s".into(),
                }),
                before: None,
                limit: 0,
            },
        )),
    };
    assert!(ClientRequest::try_from(request.clone()).is_err());
    request.epoch = Some("boot-1".into());
    request.operation = Some(pb::desktop_request::Operation::SubmitInput(
        pb::DesktopSubmitInput {
            session: Some(pb::SessionAddress {
                provider: pb::Provider::Codex as i32,
                session_id: "s".into(),
            }),
            text: "hello".into(),
            attachments: vec![],
            mode: 999,
        },
    ));
    assert!(ClientRequest::try_from(request).is_err());
}

#[test]
fn every_execution_write_requires_epoch_even_when_payload_is_valid() {
    for operation in [
        ClientOperation::Interrupt(session()),
        ClientOperation::SubmitInput {
            session: session(),
            text: "hello".into(),
            attachments: vec![],
            mode: SubmitMode::Send,
        },
    ] {
        let request = ClientRequest {
            id: "write-1".into(),
            epoch: None,
            operation,
        };
        assert!(ClientRequest::try_from(pb::DesktopRequest::from(request)).is_err());
    }
}

#[test]
fn page_boundary_and_empty_input_are_validated() {
    for (limit, valid) in [(200, true), (201, false)] {
        let request = ClientRequest {
            id: "page-1".into(),
            epoch: None,
            operation: ClientOperation::ReadSnapshot {
                source_filter: Default::default(),
                cursor: None,
                limit,
            },
        };
        assert_eq!(
            ClientRequest::try_from(pb::DesktopRequest::from(request)).is_ok(),
            valid
        );
    }
    for (text, attachments) in [(" ", vec![]), ("hello", vec!["".to_owned()])] {
        let request = ClientRequest {
            id: "input-1".into(),
            epoch: Some(Epoch::new("boot-1").unwrap()),
            operation: ClientOperation::SubmitInput {
                session: session(),
                text: text.into(),
                attachments,
                mode: SubmitMode::Send,
            },
        };
        assert!(ClientRequest::try_from(pb::DesktopRequest::from(request)).is_err());
    }
    assert!(
        ClientRequest::try_from(pb::DesktopRequest {
            id: "unknown-1".into(),
            epoch: None,
            operation: None
        })
        .is_err()
    );
}
