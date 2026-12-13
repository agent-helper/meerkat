use meerkat_protocol::{
    v1 as pb,
    view::{ClientOperation, ClientRequest, DeviceRole, QueuePage},
};
use prost::Message;

fn session() -> pb::SessionAddress {
    pb::SessionAddress {
        provider: pb::Provider::Codex as i32,
        session_id: "s-1".into(),
    }
}
fn page() -> pb::DesktopQueuePage {
    pb::DesktopQueuePage {
        identity: Some(pb::HostIdentity {
            host_id: "host".into(),
            epoch: "boot".into(),
            protocol_revision: meerkat_protocol::view::ProtocolRevision::CURRENT.0,
            service_version: "1".into(),
            process_id: None,
            os_name: None,
            os_version: None,
            config_dir: None,
        }),
        session: Some(session()),
        revision: 7,
        paused: true,
        pause_error: Some(pb::Failure {
            code: "worker_failed".into(),
            message: "原始错误".into(),
        }),
        items: vec![pb::DesktopQueuedInput {
            id: "input-1".into(),
            text: "完整\n文字".repeat(2000),
            attachments: vec![pb::ImageRef {
                id: "img-1".into(),
                unavailable: true,
                ..Default::default()
            }],
            held_send: true,
            error: Some(pb::Failure {
                code: "steer_refused".into(),
                message: "原因".into(),
            }),
        }],
        next_cursor: Some("page-2".into()),
        limit: 8,
    }
}
#[test]
fn queue_page_is_lossless_and_does_not_infer_completion() {
    let wire = page();
    let decoded = pb::DesktopQueuePage::decode(wire.encode_to_vec().as_slice()).unwrap();
    let dto = QueuePage::try_from(decoded).unwrap();
    assert_eq!(dto.revision, 7);
    assert!(dto.paused && dto.items[0].held_send);
    assert_eq!(pb::DesktopQueuePage::from(dto), wire);
}
#[test]
fn queue_page_rejects_ambiguous_ids_and_nonprogressing_pages() {
    let mut wire = page();
    wire.items.push(wire.items[0].clone());
    assert!(QueuePage::try_from(wire).is_err());
    let mut wire = page();
    wire.items.clear();
    assert!(QueuePage::try_from(wire.clone()).is_err());
    wire.next_cursor = None;
    assert!(QueuePage::try_from(wire).is_ok());
    let mut wire = page();
    wire.items[0].id.clear();
    assert!(QueuePage::try_from(wire).is_err());
    let mut wire = page();
    wire.items = (0..200)
        .map(|i| {
            let mut item = wire.items[0].clone();
            item.id = format!("q-{i}");
            item
        })
        .collect();
    assert!(QueuePage::try_from(wire.clone()).is_ok());
    let mut extra = wire.items[0].clone();
    extra.id = "q-extra".into();
    wire.items.push(extra);
    assert!(QueuePage::try_from(wire).is_err());
    let mut wire = page();
    wire.identity = None;
    assert!(QueuePage::try_from(wire).is_err());
}
fn request(operation: pb::desktop_request::Operation, epoch: bool) -> pb::DesktopRequest {
    pb::DesktopRequest {
        id: "r-1".into(),
        epoch: epoch.then(|| "boot".into()),
        operation: Some(operation),
    }
}
#[test]
fn queue_commands_bind_session_item_and_revision_and_require_epoch() {
    use pb::desktop_request::Operation as Op;
    let operations = vec![
        Op::EditQueued(pb::DesktopEditQueued {
            session: Some(session()),
            queue_id: "input-1".into(),
            expected_revision: 7,
            text: "修改\n保留图片".into(),
        }),
        Op::CancelQueued(pb::DesktopCancelQueued {
            session: Some(session()),
            queue_id: "input-1".into(),
            expected_revision: 7,
        }),
        Op::SteerQueued(pb::DesktopSteerQueued {
            session: Some(session()),
            queue_id: "input-1".into(),
            expected_revision: 7,
        }),
        Op::ResumeQueue(pb::DesktopResumeQueue {
            session: Some(session()),
            expected_revision: 7,
        }),
    ];
    for op in operations {
        assert!(ClientRequest::try_from(request(op.clone(), false)).is_err());
        let wire = request(op, true);
        let dto = ClientRequest::try_from(wire.clone()).unwrap();
        assert!(dto.operation.requires_epoch());
        assert_eq!(dto.operation.required_role(), DeviceRole::Controller);
        assert_eq!(pb::DesktopRequest::from(dto), wire);
    }
}
#[test]
fn queue_read_bounds_and_empty_edits_are_explicit() {
    use pb::desktop_request::Operation as Op;
    let read = |limit| {
        request(
            Op::ReadQueue(pb::DesktopReadQueue {
                session: Some(session()),
                cursor: None,
                limit,
            }),
            false,
        )
    };
    for limit in [0, 201] {
        assert!(ClientRequest::try_from(read(limit)).is_err());
    }
    assert!(matches!(
        ClientRequest::try_from(read(200)).unwrap().operation,
        ClientOperation::ReadQueue { .. }
    ));
    // Empty text is valid for an image-only queued item; Host must check retained attachments.
    let mut edit = pb::DesktopEditQueued {
        session: Some(session()),
        queue_id: "q".into(),
        expected_revision: 0,
        text: String::new(),
    };
    assert!(ClientRequest::try_from(request(Op::EditQueued(edit.clone()), true)).is_ok());
    edit.queue_id.clear();
    assert!(ClientRequest::try_from(request(Op::EditQueued(edit), true)).is_err());
}

#[test]
fn queue_read_roundtrips_cursor_and_rejects_missing_identity_fields() {
    use pb::desktop_request::Operation as Op;
    let read = pb::DesktopReadQueue {
        session: Some(session()),
        cursor: Some("opaque-next".into()),
        limit: 8,
    };
    let wire = request(Op::ReadQueue(read.clone()), false);
    assert_eq!(
        pb::DesktopRequest::from(ClientRequest::try_from(wire.clone()).unwrap()),
        wire
    );
    for bad in [
        pb::DesktopReadQueue {
            session: None,
            ..read.clone()
        },
        pb::DesktopReadQueue {
            cursor: Some(String::new()),
            ..read
        },
    ] {
        assert!(ClientRequest::try_from(request(Op::ReadQueue(bad), false)).is_err());
    }
    for op in [
        Op::CancelQueued(pb::DesktopCancelQueued {
            session: Some(session()),
            queue_id: String::new(),
            expected_revision: 1,
        }),
        Op::SteerQueued(pb::DesktopSteerQueued {
            session: Some(session()),
            queue_id: "\n".into(),
            expected_revision: 1,
        }),
        Op::ResumeQueue(pb::DesktopResumeQueue {
            session: None,
            expected_revision: 1,
        }),
    ] {
        assert!(ClientRequest::try_from(request(op, true)).is_err());
    }
    let mut wire = page();
    wire.pause_error.as_mut().unwrap().code.clear();
    assert!(QueuePage::try_from(wire).is_err());
    let mut wire = page();
    wire.items[0].error.as_mut().unwrap().code.clear();
    assert!(QueuePage::try_from(wire).is_err());
}
