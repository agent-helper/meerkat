use meerkat_protocol::{v1 as pb, view::*};
use prost::Message;

fn address() -> SessionAddress {
    SessionAddress::new(Provider::Codex, "history-opaque-1").unwrap()
}
fn prompt() -> SubmittedPrompt {
    SubmittedPrompt {
        text: "完整输入\nsecond line".into(),
        attachments: vec!["uploaded-1".into()],
    }
}
fn request(operation: SessionOperation) -> ClientRequest {
    ClientRequest {
        id: "input-1".into(),
        epoch: Some(Epoch::new("run-1").unwrap()),
        operation: ClientOperation::Sessions(operation),
    }
}
#[test]
fn lifecycle_requests_preserve_creation_options_and_input_identity() {
    let operations = [
        SessionOperation::Create {
            provider: Provider::Claude,
            location: SessionLocation::Project("project-1".into()),
            source: None,
            input: prompt(),
            permission: Some(PermissionSelection::Default),
            model: Some("model-1".into()),
            effort: Some("high".into()),
            worktree: true,
        },
        SessionOperation::Create {
            provider: Provider::Codex,
            location: SessionLocation::Directory("/Host 用户/工程".into()),
            source: None,
            input: prompt(),
            permission: None,
            model: None,
            effort: None,
            worktree: false,
        },
        SessionOperation::Resume {
            session: address(),
            input: None,
        },
        SessionOperation::Resume {
            session: address(),
            input: Some(prompt()),
        },
        SessionOperation::Join(address()),
        SessionOperation::Fork {
            session: address(),
            through: Some("native-reply-1".into()),
            input: prompt(),
        },
        SessionOperation::Fork {
            session: address(),
            through: None,
            input: prompt(),
        },
        SessionOperation::SetMarks {
            session: address(),
            expected_revision: 81,
            archived: Some(false),
            unread: Some(true),
        },
    ];
    for operation in operations {
        let request = request(operation);
        assert_eq!(request.operation.required_role(), DeviceRole::Controller);
        assert!(request.operation.requires_epoch());
        let bytes = pb::DesktopRequest::from(request.clone()).encode_to_vec();
        assert_eq!(
            ClientRequest::try_from(pb::DesktopRequest::decode(bytes.as_slice()).unwrap()).unwrap(),
            request
        );
        let mut wire = pb::DesktopRequest::from(request);
        wire.epoch = None;
        assert!(ClientRequest::try_from(wire).is_err());
    }
}
#[test]
fn lifecycle_rejects_empty_input_but_accepts_image_only_submission() {
    for input in [
        SubmittedPrompt {
            text: "  ".into(),
            attachments: vec![],
        },
        SubmittedPrompt {
            text: "hello".into(),
            attachments: vec!["".into()],
        },
    ] {
        let request = request(SessionOperation::Fork {
            session: address(),
            through: None,
            input,
        });
        assert!(ClientRequest::try_from(pb::DesktopRequest::from(request)).is_err());
    }
    let request = request(SessionOperation::Fork {
        session: address(),
        through: None,
        input: SubmittedPrompt {
            text: "".into(),
            attachments: vec!["image-1".into()],
        },
    });
    assert_eq!(
        ClientRequest::try_from(pb::DesktopRequest::from(request.clone())).unwrap(),
        request
    );
}
#[test]
fn marks_patch_preserves_false_and_requires_at_least_one_field() {
    for (archived, unread, valid) in [
        (None, None, false),
        (Some(false), None, true),
        (None, Some(false), true),
    ] {
        let request = request(SessionOperation::SetMarks {
            session: address(),
            expected_revision: 2,
            archived,
            unread,
        });
        assert_eq!(
            ClientRequest::try_from(pb::DesktopRequest::from(request)).is_ok(),
            valid
        );
    }
}
#[test]
fn create_rejects_missing_location_unknown_permission_or_provider() {
    let request = request(SessionOperation::Create {
        provider: Provider::Codex,
        location: SessionLocation::Project("project-1".into()),
        source: None,
        input: prompt(),
        permission: None,
        model: None,
        effort: None,
        worktree: false,
    });
    let pb::desktop_request::Operation::Sessions(mut sessions) =
        pb::DesktopRequest::from(request).operation.unwrap()
    else {
        panic!()
    };
    let pb::desktop_session_request::Operation::Create(create) =
        sessions.operation.as_mut().unwrap()
    else {
        panic!()
    };
    create.location = None;
    assert!(SessionOperation::try_from(sessions.clone()).is_err());
    let pb::desktop_session_request::Operation::Create(create) =
        sessions.operation.as_mut().unwrap()
    else {
        panic!()
    };
    create.location = Some(pb::desktop_create_session::Location::ProjectId(
        "project-1".into(),
    ));
    create.permission = Some(999);
    assert!(SessionOperation::try_from(sessions.clone()).is_err());
    let pb::desktop_session_request::Operation::Create(create) =
        sessions.operation.as_mut().unwrap()
    else {
        panic!()
    };
    create.permission = None;
    create.provider = 0;
    assert!(SessionOperation::try_from(sessions).is_err());
}
#[test]
fn fork_rejects_empty_native_anchor_and_missing_session() {
    let request = request(SessionOperation::Fork {
        session: address(),
        through: Some("".into()),
        input: prompt(),
    });
    assert!(ClientRequest::try_from(pb::DesktopRequest::from(request)).is_err());
    let request = pb::DesktopSessionRequest {
        operation: Some(pb::desktop_session_request::Operation::Join(
            pb::DesktopJoinSession { session: None },
        )),
    };
    assert!(SessionOperation::try_from(request).is_err());
}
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
fn opening_reply_keeps_stable_service_identity_separate_from_native_and_input() {
    let value = SessionOpened {
        identity: identity(),
        session: SessionAddress::new(Provider::Codex, "fork-service-2").unwrap(),
        revision: 10,
        input: Some(SubmissionReceipt {
            input_id: "input-1".into(),
            disposition: SubmissionDisposition::Queued,
            queue_id: Some("queue-8".into()),
        }),
    };
    let bytes = pb::DesktopSessionOpened::from(value.clone()).encode_to_vec();
    assert_eq!(
        SessionOpened::try_from(pb::DesktopSessionOpened::decode(bytes.as_slice()).unwrap())
            .unwrap(),
        value
    );
    let mut wire = pb::DesktopSessionOpened::from(value.clone());
    wire.input.as_mut().unwrap().queue_id = None;
    assert!(SessionOpened::try_from(wire).is_err());
    let mut wire = pb::DesktopSessionOpened::from(value);
    wire.session = None;
    assert!(SessionOpened::try_from(wire).is_err());
}
#[test]
fn resume_without_input_does_not_fabricate_an_input_receipt() {
    let value = SessionOpened {
        identity: identity(),
        session: address(),
        revision: 0,
        input: None,
    };
    assert_eq!(
        SessionOpened::try_from(pb::DesktopSessionOpened::from(value.clone())).unwrap(),
        value
    );
}

#[test]
fn input_and_marks_reads_require_no_execution_epoch() {
    for operation in [
        SessionOperation::ReadMarks(address()),
        SessionOperation::ReadInput {
            session: Some(address()),
            input_id: "input-1".into(),
        },
    ] {
        let request = ClientRequest {
            id: "read-1".into(),
            epoch: None,
            operation: ClientOperation::Sessions(operation),
        };
        assert!(!request.operation.requires_epoch());
        assert_eq!(request.operation.required_role(), DeviceRole::Controller);
        assert_eq!(
            ClientRequest::try_from(pb::DesktopRequest::from(request.clone())).unwrap(),
            request
        );
    }
}
#[test]
fn input_record_preserves_native_turn_id_and_does_not_promote_unknown_to_completed() {
    let value = InputRecord {
        context: ResourceContext {
            identity: identity(),
            session: address(),
        },
        id: "input-1".into(),
        revision: 8,
        status: InputState::Failed,
        queue_id: Some("queue-8".into()),
        native_turn_id: Some("native-turn-2".into()),
        error: Some(OperationFailure {
            code: "agent_failed".into(),
            message: "失败原因".into(),
        }),
    };
    let bytes = pb::DesktopInputRecord::from(value.clone()).encode_to_vec();
    assert_eq!(
        InputRecord::try_from(pb::DesktopInputRecord::decode(bytes.as_slice()).unwrap()).unwrap(),
        value
    );
    let mut wire = pb::DesktopInputRecord::from(value);
    wire.error = None;
    assert!(InputRecord::try_from(wire).is_err());
    assert_eq!(i32::from(InputState::Unknown(4)), 0);
    assert_eq!(i32::from(InputState::Unknown(999)), 999);
}
#[test]
fn marks_projection_retains_persistence_failure_without_fabricating_save_success() {
    let value = SessionMarks {
        context: ResourceContext {
            identity: identity(),
            session: address(),
        },
        revision: 7,
        archived: false,
        unread: true,
        error: Some(OperationFailure {
            code: "marks_save_failed".into(),
            message: "read-only filesystem".into(),
        }),
    };
    assert_eq!(
        SessionMarks::try_from(pb::DesktopSessionMarks::from(value.clone())).unwrap(),
        value
    );
}

#[test]
fn lost_create_receipt_can_be_queried_by_input_id_without_knowing_assigned_session() {
    let wire = pb::DesktopSessionRequest {
        operation: Some(pb::desktop_session_request::Operation::ReadInput(
            pb::DesktopReadInput {
                session: None,
                input_id: "create-input-1".into(),
            },
        )),
    };
    let operation = SessionOperation::ReadInput {
        session: None,
        input_id: "create-input-1".into(),
    };
    assert_eq!(SessionOperation::try_from(wire).unwrap(), operation);
    let request = ClientRequest {
        id: "lookup-1".into(),
        epoch: None,
        operation: ClientOperation::Sessions(operation),
    };
    assert_eq!(
        ClientRequest::try_from(pb::DesktopRequest::from(request.clone())).unwrap(),
        request
    );
}

#[test]
fn create_rejects_blank_options_location_and_missing_input() {
    let value = request(SessionOperation::Create {
        provider: Provider::Claude,
        location: SessionLocation::Directory("/Host/工程".into()),
        source: None,
        input: prompt(),
        permission: None,
        model: None,
        effort: None,
        worktree: false,
    });
    for invalid in 0..5 {
        let mut wire = pb::DesktopRequest::from(value.clone());
        let Some(pb::desktop_request::Operation::Sessions(sessions)) = &mut wire.operation else {
            panic!()
        };
        let Some(pb::desktop_session_request::Operation::Create(create)) = &mut sessions.operation
        else {
            panic!()
        };
        match invalid {
            0 => create.location = Some(pb::desktop_create_session::Location::Directory("".into())),
            1 => create.input = None,
            2 => create.model = Some("".into()),
            3 => create.effort = Some("".into()),
            4 => create.permission = Some(0),
            _ => unreachable!(),
        }
        assert!(ClientRequest::try_from(wire).is_err());
    }
}
#[test]
fn input_record_rejects_queued_without_queue_id_and_completed_with_failure() {
    let value = InputRecord {
        context: ResourceContext {
            identity: identity(),
            session: address(),
        },
        id: "input-1".into(),
        revision: 8,
        status: InputState::Queued,
        queue_id: None,
        native_turn_id: None,
        error: None,
    };
    assert!(InputRecord::try_from(pb::DesktopInputRecord::from(value.clone())).is_err());
    let mut value = value;
    value.status = InputState::Completed;
    value.error = Some(OperationFailure {
        code: "agent_failed".into(),
        message: "".into(),
    });
    assert!(InputRecord::try_from(pb::DesktopInputRecord::from(value)).is_err());
    let request = ClientRequest {
        id: "lookup-1".into(),
        epoch: None,
        operation: ClientOperation::Sessions(SessionOperation::ReadInput {
            session: None,
            input_id: "".into(),
        }),
    };
    assert!(ClientRequest::try_from(pb::DesktopRequest::from(request)).is_err());
}
