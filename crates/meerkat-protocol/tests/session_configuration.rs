use meerkat_protocol::{
    v1 as pb,
    view::{ClientRequest, ModelOptionsView, SessionConfiguration},
};
fn session() -> pb::SessionAddress {
    pb::SessionAddress {
        provider: pb::Provider::Codex as i32,
        session_id: "s".into(),
    }
}
fn identity() -> pb::HostIdentity {
    pb::HostIdentity {
        host_id: "h".into(),
        epoch: "e".into(),
        protocol_revision: meerkat_protocol::view::ProtocolRevision::CURRENT.0,
        service_version: "1".into(),
        process_id: None,
        os_name: None,
        os_version: None,
        config_dir: None,
    }
}
fn config() -> pb::DesktopSessionConfiguration {
    pb::DesktopSessionConfiguration {
        identity: Some(identity()),
        session: Some(session()),
        revision: 4,
        permission: Some(pb::Permission {
            current: pb::PermissionId::Ask as i32,
            pending: pb::PermissionId::FullAccess as i32,
            applies: pb::Applies::NextTurn as i32,
            options: vec![pb::permission::Option {
                id: pb::PermissionId::FullAccess as i32,
                available: true,
                reason: None,
                risk: true,
            }],
            error: None,
            native_mode: None,
        }),
        model: Some(pb::Model {
            current: Some("m1".into()),
            name: Some("模型原名".into()),
            pending: Some("m2".into()),
            applies: pb::Applies::NextTurn as i32,
            error: None,
        }),
        effort: Some(pb::Effort {
            current: None,
            pending: Some("ultra".into()),
            applies: pb::Applies::NextTurn as i32,
            options: vec!["low".into(), "ultra".into()],
            error: Some(pb::Failure {
                code: "effort_refused".into(),
                message: "原话".into(),
            }),
        }),
        slash_commands: vec![pb::SlashCommandOption {
            name: "compact".into(),
            description: "Compact history".into(),
            argument_hint: String::new(),
            builtin: true,
        }],
    }
}
#[test]
fn current_pending_and_apply_timing_remain_distinct() {
    let wire = config();
    let dto = SessionConfiguration::try_from(wire.clone()).unwrap();
    assert_eq!(pb::DesktopSessionConfiguration::from(dto), wire);
    let mut wire = config();
    wire.permission.as_mut().unwrap().current = 999;
    wire.model.as_mut().unwrap().applies = 888;
    assert_eq!(
        pb::DesktopSessionConfiguration::from(
            SessionConfiguration::try_from(wire.clone()).unwrap()
        ),
        wire
    );
}
#[test]
fn config_rejects_missing_fields_and_duplicate_options() {
    let mut wire = config();
    wire.effort = None;
    assert!(SessionConfiguration::try_from(wire).is_err());
    let mut wire = config();
    wire.effort.as_mut().unwrap().options.push("low".into());
    assert!(SessionConfiguration::try_from(wire).is_err());
    let mut wire = config();
    let p = wire.permission.as_mut().unwrap();
    p.options.push(p.options[0].clone());
    assert!(SessionConfiguration::try_from(wire).is_err());
}
#[test]
fn model_discovery_distinguishes_unknown_loading_failure_and_empty_success() {
    for state in [0, 1, 2, 3, 999] {
        let wire = pb::DesktopModelOptions {
            identity: Some(identity()),
            provider: pb::Provider::Claude as i32,
            revision: 3,
            state,
            items: vec![],
            error: None,
        };
        assert_eq!(
            pb::DesktopModelOptions::from(ModelOptionsView::try_from(wire.clone()).unwrap()),
            wire
        );
    }
    let mut wire = pb::DesktopModelOptions {
        identity: Some(identity()),
        provider: pb::Provider::Claude as i32,
        revision: 3,
        state: 2,
        items: vec![pb::ModelOption {
            id: "m".into(),
            name: "模型".into(),
            description: "描述".into(),
            efforts: vec!["max".into()],
            default: true,
        }],
        error: None,
    };
    assert_eq!(
        pb::DesktopModelOptions::from(ModelOptionsView::try_from(wire.clone()).unwrap()),
        wire
    );
    wire.items.push(wire.items[0].clone());
    assert!(ModelOptionsView::try_from(wire).is_err());
}
#[test]
fn config_writes_require_epoch_and_reject_unknown_permission() {
    use pb::desktop_request::Operation as Op;
    let ops = vec![
        Op::SetPermission(pb::DesktopSetPermission {
            session: Some(session()),
            expected_revision: 4,
            option: pb::PermissionId::FullAccess as i32,
        }),
        Op::SetModel(pb::DesktopSetModel {
            session: Some(session()),
            expected_revision: 4,
            option: "m2".into(),
        }),
        Op::SetEffort(pb::DesktopSetEffort {
            session: Some(session()),
            expected_revision: 4,
            option: "ultra".into(),
        }),
    ];
    for op in ops {
        let mut wire = pb::DesktopRequest {
            id: "r".into(),
            epoch: None,
            operation: Some(op),
        };
        assert!(ClientRequest::try_from(wire.clone()).is_err());
        wire.epoch = Some("e".into());
        assert_eq!(
            pb::DesktopRequest::from(ClientRequest::try_from(wire.clone()).unwrap()),
            wire
        );
    }
    for option in [0, 999] {
        assert!(
            ClientRequest::try_from(pb::DesktopRequest {
                id: "r".into(),
                epoch: Some("e".into()),
                operation: Some(Op::SetPermission(pb::DesktopSetPermission {
                    session: Some(session()),
                    expected_revision: 4,
                    option
                }))
            })
            .is_err()
        );
    }
}

#[test]
fn config_reads_are_connection_independent_and_invalid_selections_fail_closed() {
    use pb::desktop_request::Operation as Op;
    for op in [
        Op::ReadSessionConfiguration(pb::DesktopReadSessionConfiguration {
            session: Some(session()),
        }),
        Op::ReadModelOptions(pb::DesktopReadModelOptions {
            provider: pb::Provider::Codex as i32,
        }),
    ] {
        let wire = pb::DesktopRequest {
            id: "r".into(),
            epoch: None,
            operation: Some(op),
        };
        let dto = ClientRequest::try_from(wire.clone()).unwrap();
        assert!(!dto.operation.requires_epoch());
        assert_eq!(pb::DesktopRequest::from(dto), wire);
    }
    for option in ["", "\n", &"a".repeat(257)] {
        for op in [
            Op::SetModel(pb::DesktopSetModel {
                session: Some(session()),
                expected_revision: 4,
                option: option.into(),
            }),
            Op::SetEffort(pb::DesktopSetEffort {
                session: Some(session()),
                expected_revision: 4,
                option: option.into(),
            }),
        ] {
            assert!(
                ClientRequest::try_from(pb::DesktopRequest {
                    id: "r".into(),
                    epoch: Some("e".into()),
                    operation: Some(op)
                })
                .is_err()
            );
        }
    }
    assert!(
        ClientRequest::try_from(pb::DesktopRequest {
            id: "r".into(),
            epoch: None,
            operation: Some(Op::ReadModelOptions(pb::DesktopReadModelOptions {
                provider: 999
            }))
        })
        .is_err()
    );
}
#[test]
fn unknown_display_values_cannot_fabricate_ready_or_full_access() {
    use meerkat_protocol::view::{ModelDiscoveryState, PermissionValue};
    let mut dto = SessionConfiguration::try_from(config()).unwrap();
    dto.permission.current = PermissionValue::Unknown(pb::PermissionId::FullAccess as i32);
    assert_eq!(
        pb::DesktopSessionConfiguration::from(dto)
            .permission
            .unwrap()
            .current,
        0
    );
    assert_eq!(
        i32::from(ModelDiscoveryState::Unknown(
            pb::ModelDiscoveryState::Ready as i32
        )),
        0
    );
}
#[test]
fn model_options_limit_is_checked_without_truncation() {
    let mut wire = pb::DesktopModelOptions {
        identity: Some(identity()),
        provider: pb::Provider::Claude as i32,
        revision: 1,
        state: 2,
        items: (0..200)
            .map(|i| pb::ModelOption {
                id: format!("m-{i}"),
                ..Default::default()
            })
            .collect(),
        error: None,
    };
    assert!(ModelOptionsView::try_from(wire.clone()).is_ok());
    wire.items.push(pb::ModelOption {
        id: "extra".into(),
        ..Default::default()
    });
    assert!(ModelOptionsView::try_from(wire).is_err());
}
