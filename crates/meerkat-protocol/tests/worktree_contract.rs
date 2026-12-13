use meerkat_protocol::{
    v1 as pb,
    view::{ClientRequest, DeviceRole, SessionWorktree, WorktreeJob, WorktreePage},
};
use prost::Message;
fn identity() -> pb::HostIdentity {
    pb::HostIdentity {
        host_id: "host".into(),
        epoch: "boot".into(),
        protocol_revision: meerkat_protocol::view::ProtocolRevision::CURRENT.0,
        service_version: "1".into(),
        process_id: None,
        os_name: None,
        os_version: None,
        config_dir: None,
    }
}
fn session() -> pb::SessionAddress {
    pb::SessionAddress {
        provider: pb::Provider::Codex as i32,
        session_id: "service-session".into(),
    }
}
fn page() -> pb::DesktopWorktreePage {
    pb::DesktopWorktreePage {
        identity: Some(identity()),
        revision: 8,
        records: vec![pb::DesktopWorktreeRecord {
            id: "wt-1".into(),
            path: "/host/目录/worktree".into(),
            main: "/host/repo".into(),
            sub: "packages/app".into(),
            branch: "meerkat/wt-1".into(),
            created_ms: 123,
            state: 2,
            availability: pb::ProjectAvailability::Inaccessible as i32,
            busy: true,
            owner: Some(pb::DesktopWorktreeOwner {
                provider: pb::Provider::Codex as i32,
                native_session_id: "native-session".into(),
            }),
            error: Some(pb::Failure {
                code: "permission_denied".into(),
                message: "原始说明".into(),
            }),
        }],
        next_cursor: Some("next".into()),
        error: Some(pb::Failure {
            code: "save_failed".into(),
            message: "记录未保存".into(),
        }),
    }
}
#[test]
fn worktree_page_preserves_native_owner_paths_and_errors() {
    let wire = page();
    let bytes = wire.encode_to_vec();
    let dto =
        WorktreePage::try_from(pb::DesktopWorktreePage::decode(bytes.as_slice()).unwrap()).unwrap();
    assert_eq!(pb::DesktopWorktreePage::from(dto), wire);
    let mut wire = page();
    wire.records[0].state = 999;
    wire.records[0].availability = 999;
    assert_eq!(
        pb::DesktopWorktreePage::from(WorktreePage::try_from(wire.clone()).unwrap()),
        wire
    );
}
#[test]
fn worktree_pages_reject_duplicate_ids_and_empty_continuations() {
    let mut wire = page();
    wire.records.push(wire.records[0].clone());
    assert!(WorktreePage::try_from(wire).is_err());
    let mut wire = page();
    wire.records.clear();
    assert!(WorktreePage::try_from(wire.clone()).is_err());
    wire.next_cursor = None;
    assert!(WorktreePage::try_from(wire).is_ok());
    let mut wire = page();
    wire.records[0]
        .owner
        .as_mut()
        .unwrap()
        .native_session_id
        .clear();
    assert!(WorktreePage::try_from(wire).is_err());
}
fn job() -> pb::DesktopWorktreeJob {
    pb::DesktopWorktreeJob {
        identity: Some(identity()),
        id: "job-1".into(),
        revision: 9,
        kind: 2,
        state: 3,
        worktree_id: Some("wt-1".into()),
        branch_kept: Some(true),
        error: None,
        persistence_error: Some(pb::Failure {
            code: "save_failed".into(),
            message: "目录已删除，记录未保存".into(),
        }),
    }
}
#[test]
fn physical_removal_and_persistence_failure_are_distinct() {
    let wire = job();
    assert_eq!(
        pb::DesktopWorktreeJob::from(WorktreeJob::try_from(wire.clone()).unwrap()),
        wire
    );
    let mut wire = job();
    wire.state = 2;
    assert!(WorktreeJob::try_from(wire).is_err());
    let mut wire = job();
    wire.state = 5;
    wire.branch_kept = None;
    wire.error = Some(pb::Failure {
        code: "worktree_dirty".into(),
        message: "git 原话".into(),
    });
    assert_eq!(
        pb::DesktopWorktreeJob::from(WorktreeJob::try_from(wire.clone()).unwrap()),
        wire
    );
    wire.error = None;
    assert!(WorktreeJob::try_from(wire).is_err());
}
#[test]
fn session_worktree_states_preserve_creating_ready_and_failure() {
    let mut wire = pb::DesktopSessionWorktree {
        identity: Some(identity()),
        session: Some(session()),
        revision: 5,
        state: 1,
        record_id: Some("wt-1".into()),
        path: None,
        branch: None,
        error: None,
    };
    assert_eq!(
        pb::DesktopSessionWorktree::from(SessionWorktree::try_from(wire.clone()).unwrap()),
        wire
    );
    wire.state = 2;
    assert!(SessionWorktree::try_from(wire.clone()).is_err());
    wire.path = Some("/host/wt".into());
    wire.branch = Some("meerkat/wt-1".into());
    assert!(SessionWorktree::try_from(wire.clone()).is_ok());
    wire.state = 3;
    wire.path = None;
    wire.branch = None;
    wire.error = Some(pb::Failure {
        code: "worktree_failed".into(),
        message: "git 原话".into(),
    });
    assert_eq!(
        pb::DesktopSessionWorktree::from(SessionWorktree::try_from(wire.clone()).unwrap()),
        wire
    );
}
fn request(op: pb::desktop_worktree_request::Operation, epoch: bool) -> pb::DesktopRequest {
    pb::DesktopRequest {
        id: "r".into(),
        epoch: epoch.then(|| "boot".into()),
        operation: Some(pb::desktop_request::Operation::Worktrees(
            pb::DesktopWorktreeRequest {
                operation: Some(op),
            },
        )),
    }
}
#[test]
fn worktree_permissions_epochs_and_force_are_explicit() {
    use pb::desktop_worktree_request::Operation as Op;
    for op in [
        Op::Read(pb::DesktopReadWorktrees {
            cursor: None,
            limit: 200,
        }),
        Op::ReadSession(pb::DesktopReadSessionWorktree {
            session: Some(session()),
        }),
    ] {
        let wire = request(op, false);
        let dto = ClientRequest::try_from(wire.clone()).unwrap();
        assert_eq!(dto.operation.required_role(), DeviceRole::Controller);
        assert!(!dto.operation.requires_epoch());
        assert_eq!(pb::DesktopRequest::from(dto), wire);
    }
    for op in [
        Op::Check(pb::DesktopCheckWorktrees {}),
        Op::Remove(pb::DesktopRemoveWorktree {
            worktree_id: "wt-1".into(),
            force: false,
            expected_revision: 8,
        }),
        Op::Remove(pb::DesktopRemoveWorktree {
            worktree_id: "wt-1".into(),
            force: true,
            expected_revision: 8,
        }),
    ] {
        assert!(ClientRequest::try_from(request(op.clone(), false)).is_err());
        let wire = request(op, true);
        let dto = ClientRequest::try_from(wire.clone()).unwrap();
        assert_eq!(dto.operation.required_role(), DeviceRole::Owner);
        assert!(dto.operation.requires_epoch());
        assert_eq!(pb::DesktopRequest::from(dto), wire);
    }
    let dto = ClientRequest::try_from(request(
        Op::ReadJob(pb::DesktopReadWorktreeJob {
            job_id: "job-1".into(),
        }),
        false,
    ))
    .unwrap();
    assert_eq!(dto.operation.required_role(), DeviceRole::Owner);
    assert!(!dto.operation.requires_epoch());
}
#[test]
fn worktree_requests_reject_missing_operations_and_invalid_bounds() {
    use pb::desktop_worktree_request::Operation as Op;
    for op in [
        Op::Read(pb::DesktopReadWorktrees {
            cursor: None,
            limit: 0,
        }),
        Op::Read(pb::DesktopReadWorktrees {
            cursor: None,
            limit: 201,
        }),
        Op::ReadJob(pb::DesktopReadWorktreeJob {
            job_id: String::new(),
        }),
        Op::Remove(pb::DesktopRemoveWorktree {
            worktree_id: String::new(),
            expected_revision: 1,
            force: false,
        }),
    ] {
        assert!(ClientRequest::try_from(request(op, true)).is_err());
    }
    let mut wire = request(Op::Check(pb::DesktopCheckWorktrees {}), true);
    wire.operation = Some(pb::desktop_request::Operation::Worktrees(
        pb::DesktopWorktreeRequest { operation: None },
    ));
    assert!(ClientRequest::try_from(wire).is_err());
}

#[test]
fn worktree_bounds_and_unknown_states_are_conservative() {
    use meerkat_protocol::view::{ManagementJobState, WorktreeRecordState};
    let mut wire = page();
    wire.records = (0..200)
        .map(|i| {
            let mut r = wire.records[0].clone();
            r.id = format!("wt-{i}");
            r
        })
        .collect();
    assert!(WorktreePage::try_from(wire.clone()).is_ok());
    let mut extra = wire.records[0].clone();
    extra.id = "extra".into();
    wire.records.push(extra);
    assert!(WorktreePage::try_from(wire).is_err());
    let mut wire = job();
    wire.branch_kept = Some(false);
    assert_eq!(
        pb::DesktopWorktreeJob::from(WorktreeJob::try_from(wire.clone()).unwrap()),
        wire
    );
    wire.branch_kept = None;
    assert!(WorktreeJob::try_from(wire).is_err());
    let mut wire = job();
    wire.state = 999;
    wire.branch_kept = None;
    assert_eq!(
        pb::DesktopWorktreeJob::from(WorktreeJob::try_from(wire.clone()).unwrap()),
        wire
    );
    assert_eq!(i32::from(ManagementJobState::Unknown(3)), 0);
    assert_eq!(i32::from(WorktreeRecordState::Unknown(2)), 0);
    let mut wire = job();
    wire.kind = 1;
    wire.worktree_id = None;
    wire.branch_kept = None;
    assert!(WorktreeJob::try_from(wire.clone()).is_ok());
    wire.worktree_id = Some("wt-1".into());
    assert!(WorktreeJob::try_from(wire).is_err());
}
#[test]
fn unused_and_failed_session_worktrees_cannot_look_ready() {
    let mut wire = pb::DesktopSessionWorktree {
        identity: Some(identity()),
        session: Some(session()),
        revision: 1,
        state: 4,
        record_id: None,
        path: None,
        branch: None,
        error: None,
    };
    assert!(SessionWorktree::try_from(wire.clone()).is_ok());
    wire.path = Some("/host/wt".into());
    assert!(SessionWorktree::try_from(wire.clone()).is_err());
    wire.state = 1;
    assert!(SessionWorktree::try_from(wire.clone()).is_err());
    wire.state = 3;
    wire.path = None;
    assert!(SessionWorktree::try_from(wire.clone()).is_err());
    wire.state = 999;
    assert_eq!(
        pb::DesktopSessionWorktree::from(SessionWorktree::try_from(wire.clone()).unwrap()),
        wire
    );
    wire.identity = None;
    assert!(SessionWorktree::try_from(wire).is_err());
}

#[test]
fn worktree_reads_preserve_cursor_and_reject_missing_session() {
    use pb::desktop_worktree_request::Operation as Op;
    let wire = request(
        Op::Read(pb::DesktopReadWorktrees {
            cursor: Some("page-2".into()),
            limit: 8,
        }),
        false,
    );
    assert_eq!(
        pb::DesktopRequest::from(ClientRequest::try_from(wire.clone()).unwrap()),
        wire
    );
    assert!(
        ClientRequest::try_from(request(
            Op::ReadSession(pb::DesktopReadSessionWorktree { session: None }),
            false
        ))
        .is_err()
    );
    assert!(
        ClientRequest::try_from(request(
            Op::Read(pb::DesktopReadWorktrees {
                cursor: Some(String::new()),
                limit: 8
            }),
            false
        ))
        .is_err()
    );
}
