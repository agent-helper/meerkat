use meerkat_protocol::{v1 as pb, view::*};
#[test]
fn host_classification_and_external_session_identity_survive_without_local_paths() {
    let value = SessionPresentation {
        kind: SessionOriginKind::Shared,
        location: NoticeLocation::WezTerm {
            pane: 7,
            window: Some(2),
            tab: Some(3),
        },
        live_since_ms: Some(123456),
        cwd_availability: WorktreeAvailability::Missing,
        directory_class: DirectoryClass::Temporary,
        host_terminal_available: true,
        started: true,
        closed: false,
        ended: false,
        elsewhere: true,
        forked: false,
        fork_offer: true,
        replying: false,
    };
    assert_eq!(
        SessionPresentation::try_from(pb::DesktopSessionPresentation::from(value.clone())).unwrap(),
        value
    );
}
#[test]
fn task_plan_is_independent_of_message_pages_and_preserves_unknown_status() {
    let value = TaskPlan {
        steps: vec![
            TaskPlanStep {
                text: "实现协议".into(),
                status: TaskPlanStatus::InProgress,
            },
            TaskPlanStep {
                text: "验证".into(),
                status: TaskPlanStatus::Unknown(999),
            },
        ],
    };
    assert_eq!(
        TaskPlan::try_from(pb::Plan::from(value.clone())).unwrap(),
        value
    );
    assert_eq!(i32::from(TaskPlanStatus::Unknown(3)), 0);
    let wire = pb::Plan {
        steps: vec![pb::PlanStep {
            text: "x".repeat(201),
            status: 1,
        }],
    };
    assert!(TaskPlan::try_from(wire).is_err());
}
