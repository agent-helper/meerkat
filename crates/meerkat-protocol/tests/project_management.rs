use meerkat_protocol::{
    v1 as pb,
    view::{ClientRequest, DeviceRole, ProjectImportJob, ProjectPage},
};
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
fn job() -> pb::DesktopProjectImportJob {
    pb::DesktopProjectImportJob {
        identity: Some(identity()),
        id: "import-1".into(),
        revision: 7,
        state: 3,
        sources: vec![1, 2],
        outcomes: vec![
            pb::DesktopProjectImportOutcome {
                provider: 1,
                result: Some(pb::desktop_project_import_outcome::Result::Counts(
                    pb::DesktopProjectImportCounts {
                        added: 2,
                        already_listed: 0,
                        unavailable: 1,
                    },
                )),
            },
            pb::DesktopProjectImportOutcome {
                provider: 2,
                result: Some(pb::desktop_project_import_outcome::Result::Counts(
                    pb::DesktopProjectImportCounts {
                        added: 0,
                        already_listed: 3,
                        unavailable: 0,
                    },
                )),
            },
        ],
        error: None,
        persistence_error: Some(pb::Failure {
            code: "save_failed".into(),
            message: "内存已更新，写入失败".into(),
        }),
    }
}
#[test]
fn project_import_preserves_source_counts_and_persistence_error() {
    let wire = job();
    assert_eq!(
        pb::DesktopProjectImportJob::from(ProjectImportJob::try_from(wire.clone()).unwrap()),
        wire
    );
    let mut wire = job();
    wire.state = 5;
    wire.error = Some(pb::Failure {
        code: "project_import_partial".into(),
        message: "部分失败".into(),
    });
    wire.outcomes[1].result = Some(pb::desktop_project_import_outcome::Result::Error(
        pb::Failure {
            code: "source_unreadable".into(),
            message: "Agent 原始错误".into(),
        },
    ));
    assert_eq!(
        pb::DesktopProjectImportJob::from(ProjectImportJob::try_from(wire.clone()).unwrap()),
        wire
    );
}
#[test]
fn successful_import_requires_exact_nonfailed_source_outcomes() {
    let mut wire = job();
    wire.outcomes.pop();
    assert!(ProjectImportJob::try_from(wire).is_err());
    let mut wire = job();
    wire.outcomes[0].result = None;
    assert!(ProjectImportJob::try_from(wire).is_err());
    let mut wire = job();
    wire.outcomes.push(wire.outcomes[0].clone());
    assert!(ProjectImportJob::try_from(wire).is_err());
    let mut wire = job();
    wire.sources = vec![1];
    assert!(ProjectImportJob::try_from(wire).is_err());
    let mut wire = job();
    wire.outcomes[0].result = Some(pb::desktop_project_import_outcome::Result::Error(
        pb::Failure {
            code: "failed".into(),
            message: String::new(),
        },
    ));
    assert!(ProjectImportJob::try_from(wire).is_err());
}
#[test]
fn project_catalog_preserves_empty_errors_and_revision() {
    let wire = pb::DesktopProjectPage {
        identity: Some(identity()),
        revision: 3,
        projects: vec![],
        next_cursor: None,
        error: Some(pb::Failure {
            code: "projects_unreadable".into(),
            message: "原话".into(),
        }),
    };
    assert_eq!(
        pb::DesktopProjectPage::from(ProjectPage::try_from(wire.clone()).unwrap()),
        wire
    );
    let mut wire = wire;
    wire.next_cursor = Some("next".into());
    assert!(ProjectPage::try_from(wire).is_err());
}
fn request(op: pb::desktop_project_request::Operation, epoch: bool) -> pb::DesktopRequest {
    pb::DesktopRequest {
        id: "r".into(),
        epoch: epoch.then(|| "e".into()),
        operation: Some(pb::desktop_request::Operation::Projects(
            pb::DesktopProjectRequest {
                operation: Some(op),
            },
        )),
    }
}
#[test]
fn project_management_permissions_and_epochs_are_not_ui_dependent() {
    use pb::desktop_project_request::Operation as Op;
    let wire = request(
        Op::Read(pb::DesktopReadProjects {
            cursor: None,
            limit: 200,
        }),
        false,
    );
    let dto = ClientRequest::try_from(wire.clone()).unwrap();
    assert_eq!(dto.operation.required_role(), DeviceRole::Controller);
    assert_eq!(pb::DesktopRequest::from(dto), wire);
    for op in [
        Op::Add(pb::DesktopAddProject {
            path: "C:\\host\\项目".into(),
            name: None,
            expected_revision: 3,
        }),
        Op::Add(pb::DesktopAddProject {
            path: "/host/release".into(),
            name: Some("发布工具".into()),
            expected_revision: 3,
        }),
        Op::Remove(pb::DesktopRemoveProject {
            project_id: "project-1".into(),
            expected_revision: 3,
        }),
        Op::Import(pb::DesktopImportProjects {
            sources: vec![1, 2],
            expected_revision: 3,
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
        Op::ReadImport(pb::DesktopReadProjectImport {
            job_id: "import-1".into(),
        }),
        false,
    ))
    .unwrap();
    assert_eq!(dto.operation.required_role(), DeviceRole::Owner);
    assert!(!dto.operation.requires_epoch());
}
#[test]
fn project_import_does_not_infer_sources_or_accept_unknowns() {
    use pb::desktop_project_request::Operation as Op;
    for sources in [vec![], vec![0], vec![999], vec![1, 1]] {
        assert!(
            ClientRequest::try_from(request(
                Op::Import(pb::DesktopImportProjects {
                    sources,
                    expected_revision: 3
                }),
                true
            ))
            .is_err()
        );
    }
    for op in [
        Op::Add(pb::DesktopAddProject {
            path: String::new(),
            name: None,
            expected_revision: 3,
        }),
        Op::Add(pb::DesktopAddProject {
            path: "/host/release".into(),
            name: Some("项".repeat(121)),
            expected_revision: 3,
        }),
        Op::Remove(pb::DesktopRemoveProject {
            project_id: String::new(),
            expected_revision: 3,
        }),
        Op::ReadImport(pb::DesktopReadProjectImport {
            job_id: String::new(),
        }),
    ] {
        assert!(ClientRequest::try_from(request(op, true)).is_err());
    }
}

#[test]
fn project_pages_check_duplicates_bounds_and_identity() {
    let mut wire = pb::DesktopProjectPage {
        identity: Some(identity()),
        revision: 1,
        projects: (0..200)
            .map(|i| pb::DesktopProject {
                id: format!("p-{i}"),
                name: "项目".into(),
                path: format!("/host/p-{i}"),
                git: true,
                availability: pb::ProjectAvailability::Available as i32,
                error: None,
            })
            .collect(),
        next_cursor: Some("next".into()),
        error: None,
    };
    assert_eq!(
        pb::DesktopProjectPage::from(ProjectPage::try_from(wire.clone()).unwrap()),
        wire
    );
    let mut extra = wire.projects[0].clone();
    extra.id = "extra".into();
    wire.projects.push(extra);
    assert!(ProjectPage::try_from(wire.clone()).is_err());
    wire.projects.pop();
    wire.projects[1] = wire.projects[0].clone();
    assert!(ProjectPage::try_from(wire.clone()).is_err());
    wire.projects.truncate(1);
    wire.identity = None;
    assert!(ProjectPage::try_from(wire).is_err());
}
#[test]
fn import_running_and_unknown_status_preserve_partial_results_without_success() {
    let mut wire = job();
    wire.state = 2;
    wire.outcomes.truncate(1);
    wire.outcomes[0].result = Some(pb::desktop_project_import_outcome::Result::Counts(
        pb::DesktopProjectImportCounts {
            added: u64::MAX,
            already_listed: u64::MAX,
            unavailable: u64::MAX,
        },
    ));
    assert_eq!(
        pb::DesktopProjectImportJob::from(ProjectImportJob::try_from(wire.clone()).unwrap()),
        wire
    );
    wire.state = 999;
    assert_eq!(
        pb::DesktopProjectImportJob::from(ProjectImportJob::try_from(wire.clone()).unwrap()),
        wire
    );
    wire.sources = vec![1, 1];
    assert!(ProjectImportJob::try_from(wire).is_err());
    let mut wire = job();
    wire.state = 5;
    wire.error = None;
    assert!(ProjectImportJob::try_from(wire).is_err());
}

#[test]
fn project_reads_reject_invalid_bounds_and_missing_operations() {
    use pb::desktop_project_request::Operation as Op;
    for read in [
        pb::DesktopReadProjects {
            cursor: None,
            limit: 0,
        },
        pb::DesktopReadProjects {
            cursor: None,
            limit: 201,
        },
        pb::DesktopReadProjects {
            cursor: Some(String::new()),
            limit: 8,
        },
    ] {
        assert!(ClientRequest::try_from(request(Op::Read(read), false)).is_err());
    }
    let wire = request(
        Op::Read(pb::DesktopReadProjects {
            cursor: Some("page-2".into()),
            limit: 8,
        }),
        false,
    );
    assert_eq!(
        pb::DesktopRequest::from(ClientRequest::try_from(wire.clone()).unwrap()),
        wire
    );
    let mut wire = wire;
    wire.operation = Some(pb::desktop_request::Operation::Projects(
        pb::DesktopProjectRequest { operation: None },
    ));
    assert!(ClientRequest::try_from(wire).is_err());
}
