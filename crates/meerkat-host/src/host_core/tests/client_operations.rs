//! Session, project, history and attachment operations through the dispatcher: the same
//! Host rules as the desktop's commands and the phone's changes, with typed replies and
//! revisions checked against what the client read.

use super::fixtures::{acknowledged, connect, failure, request};
use super::*;
use crate::application::ConnectionId;
use meerkat_protocol::view::{
    AttachmentOperation, ClientOperation, ClientReplyPayload, ManagementJobState,
    ObservationOperation, ProjectOperation, ProjectPage, Provider as WireProvider, SessionAddress,
    SessionLocation, SessionMarks, SessionOperation, SubmittedPrompt,
};

fn marks(core: &mut HostCore, c: ConnectionId, session: &SessionAddress) -> SessionMarks {
    match request(
        core,
        c,
        "read-marks",
        ClientOperation::Sessions(SessionOperation::ReadMarks(session.clone())),
    ) {
        ClientReplyPayload::Marks(marks) => *marks,
        other => panic!("not marks: {other:?}"),
    }
}

#[test]
fn marks_change_against_the_revision_read() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let (a, b) = (connect(&mut core), connect(&mut core));
    let session = SessionAddress::new(WireProvider::Claude, "native-1").unwrap();
    let read = marks(&mut core, a, &session);
    assert!(!read.archived && !read.unread);
    let set = |revision, archived| {
        ClientOperation::Sessions(SessionOperation::SetMarks {
            session: session.clone(),
            expected_revision: revision,
            archived: Some(archived),
            unread: None,
        })
    };
    match request(&mut core, a, "archive", set(read.revision, true)) {
        ClientReplyPayload::Marks(marks) => assert!(marks.archived),
        other => panic!("not marks: {other:?}"),
    }
    let key = (crate::runtime::Provider::Claude, "native-1".to_owned());
    assert!(core.marks.archived.contains(&key), "the Host's own marks");
    assert_eq!(
        failure(&request(&mut core, b, "stale", set(read.revision, false))),
        "revision_conflict"
    );
    assert!(core.marks.archived.contains(&key));
}

/// Sent before the Agent named its session, a conversation is keyed by a placeholder the
/// Host keeps no marks for: reading or changing them is refused, and nothing is saved.
#[test]
fn a_session_the_agent_has_not_named_yet_has_no_marks() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, _job) = fixtures::running(dir.path(), crate::runtime::Provider::Codex);
    assert_eq!(core.agent_chat.sessions[index].native_id, None);
    let c = connect(&mut core);
    let session = SessionAddress::new(WireProvider::Codex, core.service_session_id(index)).unwrap();
    let read = ClientOperation::Sessions(SessionOperation::ReadMarks(session.clone()));
    assert_eq!(failure(&request(&mut core, c, "read", read)), "not_found");
    for (archived, unread) in [(Some(true), None), (None, Some(true))] {
        let set = ClientOperation::Sessions(SessionOperation::SetMarks {
            session: session.clone(),
            expected_revision: 1,
            archived,
            unread,
        });
        assert_eq!(failure(&request(&mut core, c, "set", set)), "not_found");
    }
    // The Host's own changes for its placeholder key (a turn ending unseen, the session
    // seen) change nothing either.
    let placeholder = (
        crate::runtime::Provider::Codex,
        core.agent_chat.sessions[index].session.id.clone(),
    );
    assert!(crate::session_marks::placeholder(&placeholder));
    core.change_marks(
        placeholder.clone(),
        crate::session_marks::Mark::Archived,
        true,
    );
    core.mark_unread(placeholder.clone());
    core.change_marks(
        placeholder.clone(),
        crate::session_marks::Mark::Archived,
        false,
    );
    core.mark_read(placeholder);
    assert_eq!(*core.marks, crate::session_marks::Marks::default());
    assert_eq!(
        crate::session_marks::Marks::load(&core.marks_path()).unwrap(),
        *core.marks
    );
}

fn projects(core: &mut HostCore, c: ConnectionId) -> ProjectPage {
    match request(
        core,
        c,
        "projects",
        ClientOperation::Projects(ProjectOperation::Read {
            cursor: None,
            limit: 10,
        }),
    ) {
        ClientReplyPayload::Projects(page) => *page,
        other => panic!("not projects: {other:?}"),
    }
}

#[test]
fn projects_add_and_remove_against_the_revision_read() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.home = Some(dir.path().join("home"));
    let folder = dir.path().join("app");
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.to_string_lossy().into_owned();
    let a = connect(&mut core);
    let read = projects(&mut core, a);
    assert!(read.projects.is_empty());
    let add = |revision| {
        ClientOperation::Projects(ProjectOperation::Add {
            path: path.clone(),
            name: Some("Release tools".into()),
            expected_revision: revision,
        })
    };
    match request(&mut core, a, "add", add(read.revision)) {
        ClientReplyPayload::Projects(page) => {
            assert_eq!(page.projects.len(), 1);
            assert_eq!(page.projects[0].path, path);
            assert_eq!(page.projects[0].name, "Release tools");
        }
        other => panic!("not projects: {other:?}"),
    }
    assert!(core.projects.contains(&path));
    assert_eq!(
        crate::projects::ProjectList::load(&core.projects_path()).unwrap(),
        *core.projects,
    );
    assert_eq!(
        failure(&request(&mut core, a, "again", add(read.revision))),
        "revision_conflict"
    );
    // The home folder is no project: refused to this client.
    let home = ClientOperation::Projects(ProjectOperation::Add {
        path: dir.path().join("home").to_string_lossy().into(),
        name: None,
        expected_revision: projects(&mut core, a).revision,
    });
    assert_eq!(
        failure(&request(&mut core, a, "home", home)),
        "project_home"
    );
    let remove = ClientOperation::Projects(ProjectOperation::Remove {
        project_id: path.clone(),
        expected_revision: projects(&mut core, a).revision,
    });
    assert!(matches!(
        request(&mut core, a, "remove", remove),
        ClientReplyPayload::Projects(page) if page.projects.is_empty()
    ));
}

#[test]
fn create_takes_only_listed_projects() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    let a = connect(&mut core);
    let create = ClientOperation::Sessions(SessionOperation::Create {
        provider: WireProvider::Claude,
        location: SessionLocation::Directory(dir.path().to_string_lossy().into()),
        source: None,
        input: SubmittedPrompt {
            text: "hello".into(),
            attachments: Vec::new(),
        },
        permission: None,
        model: None,
        effort: None,
        worktree: false,
    });
    assert_eq!(
        failure(&request(&mut core, a, "create", create)),
        "project_unavailable"
    );
    assert!(core.agent_chat.sessions.iter().all(|chat| chat.dropped));
}

#[test]
fn history_refresh_is_a_job_its_requester_reads() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let a = connect(&mut core);
    let job = match request(
        &mut core,
        a,
        "refresh",
        ClientOperation::Observe(ObservationOperation::RefreshHistory),
    ) {
        ClientReplyPayload::HistoryJob(job) => *job,
        other => panic!("not a history job: {other:?}"),
    };
    assert_eq!(job.id, "refresh");
    assert_eq!(job.state, ManagementJobState::Running);
    fixtures::load(&mut core, &[]);
    match request(
        &mut core,
        a,
        "read-job",
        ClientOperation::Observe(ObservationOperation::ReadHistoryJob {
            job_id: "refresh".into(),
        }),
    ) {
        ClientReplyPayload::HistoryJob(job) => {
            assert_eq!(job.state, ManagementJobState::Succeeded)
        }
        other => panic!("not a history job: {other:?}"),
    }
    // Another principal (the same local user is one) does not see it.
    let b = super::fixtures::phone_device(&mut core, "phone-1");
    let other = ClientOperation::Observe(ObservationOperation::ReadHistoryJob {
        job_id: "refresh".into(),
    });
    assert_eq!(failure(&request(&mut core, b, "peek", other)), "not_found");
    assert!(matches!(
        request(
            &mut core,
            a,
            "status",
            ClientOperation::Observe(ObservationOperation::ReadHistoryStatus)
        ),
        ClientReplyPayload::History(_)
    ));
}

#[test]
fn attachments_use_the_phone_staging_rules() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let a = connect(&mut core);
    match request(
        &mut core,
        a,
        "caps",
        ClientOperation::Attachments(AttachmentOperation::ReadCapabilities),
    ) {
        ClientReplyPayload::AttachmentCapabilities(limits) => {
            assert_eq!(limits.version, 1);
            assert!(limits.max_count > 0);
        }
        other => panic!("not capabilities: {other:?}"),
    }
    let delete = ClientOperation::Attachments(AttachmentOperation::Delete {
        attachment_id: "missing".into(),
    });
    let reply = request(&mut core, a, "delete", delete);
    assert!(
        acknowledged(&reply) || failure(&reply) == "attachment_not_found",
        "{reply:?}"
    );
}

#[test]
fn queued_input_answers_with_its_record() {
    use meerkat_protocol::view::{InputState, SubmitMode};
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, _job) = fixtures::running(dir.path(), crate::runtime::Provider::Claude);
    let a = connect(&mut core);
    let id = &core.agent_chat.sessions[index].session.id;
    let session = SessionAddress::new(
        WireProvider::Claude,
        format!("remote:{}:{id}", core.remote_control_epoch),
    )
    .unwrap();
    let enqueue = ClientOperation::SubmitInput {
        session,
        text: "later".into(),
        attachments: Vec::new(),
        mode: SubmitMode::Enqueue,
    };
    match request(&mut core, a, "q1", enqueue) {
        ClientReplyPayload::Input(record) => {
            assert_eq!(record.status, InputState::Queued);
            assert_eq!(record.queue_id.as_deref(), Some("local:q1"));
        }
        other => panic!("not an input record: {other:?}"),
    }
}

#[test]
fn subscriptions_are_the_connections_own_and_bounded() {
    use meerkat_protocol::view::{
        GlobalResource, MAX_SUBSCRIPTIONS_PER_CONNECTION, ResourceKey, SubscriptionOperation,
    };
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let (a, b) = (connect(&mut core), connect(&mut core));
    let subscribe = |id: String| {
        ClientOperation::Subscriptions(SubscriptionOperation::Subscribe {
            source_filter: Default::default(),
            subscription_id: id,
            resources: vec![ResourceKey::Global(GlobalResource::Root)],
            after: None,
        })
    };
    for n in 0..MAX_SUBSCRIPTIONS_PER_CONNECTION {
        match request(&mut core, a, "sub", subscribe(format!("s{n}"))) {
            ClientReplyPayload::Subscription(ready) => {
                assert_eq!(ready.subscription_id, format!("s{n}"))
            }
            other => panic!("not a subscription: {other:?}"),
        }
    }
    assert_eq!(
        failure(&request(&mut core, a, "over", subscribe("extra".into()))),
        "subscription_limit"
    );
    // B's subscriptions are its own, and it cannot drop A's.
    assert!(acknowledged(&request(
        &mut core,
        b,
        "b",
        subscribe("s0".into())
    )));
    let unsubscribe = |id: &str| {
        ClientOperation::Subscriptions(SubscriptionOperation::Unsubscribe {
            subscription_id: id.into(),
        })
    };
    assert!(acknowledged(&request(
        &mut core,
        b,
        "drop",
        unsubscribe("s0")
    )));
    assert_eq!(
        failure(&request(&mut core, b, "again", unsubscribe("s1"))),
        "not_found"
    );
    assert_eq!(
        core.client(a).unwrap().subscriptions.len(),
        MAX_SUBSCRIPTIONS_PER_CONNECTION
    );
}

#[test]
fn runtime_detection_is_a_job_with_each_provider_probe() {
    use meerkat_protocol::view::RuntimeOperation;
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let a = connect(&mut core);
    match request(
        &mut core,
        a,
        "read",
        ClientOperation::Runtimes(RuntimeOperation::Read),
    ) {
        ClientReplyPayload::Runtimes(snapshot) => assert_eq!(
            snapshot
                .probes
                .iter()
                .map(|p| p.provider)
                .collect::<Vec<_>>(),
            [
                WireProvider::Claude,
                WireProvider::Codex,
                WireProvider::Antigravity
            ]
        ),
        other => panic!("not runtimes: {other:?}"),
    }
    match request(
        &mut core,
        a,
        "detect",
        ClientOperation::Runtimes(RuntimeOperation::Detect),
    ) {
        ClientReplyPayload::RuntimeJob(job) => {
            assert_eq!(job.id, "detect");
            assert_eq!(job.state, ManagementJobState::Running);
        }
        other => panic!("not a runtime job: {other:?}"),
    }
    let read_job = ClientOperation::Runtimes(RuntimeOperation::ReadJob {
        job_id: "detect".into(),
    });
    assert!(matches!(
        request(&mut core, a, "job", read_job),
        ClientReplyPayload::RuntimeJob(_)
    ));
}

#[test]
fn local_workspace_sources_require_an_owner_and_a_registered_project() {
    use fixtures::{checked, phone_device, request_of, submit};
    use meerkat_protocol::view::{WorkspaceOperation as Git, WorkspaceReply};
    use meerkat_service_manager::trusted_directories as trust;

    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let owner = connect(&mut core);
    let controller = phone_device(&mut core, "phone");
    let workspace = |op| ClientOperation::Projects(ProjectOperation::Workspace(op));
    assert_eq!(
        failure(&request(
            &mut core,
            controller,
            "role",
            workspace(Git::Roots)
        )),
        "forbidden"
    );

    assert_eq!(
        failure(&request(
            &mut core,
            controller,
            "github-account",
            workspace(Git::GithubStatus)
        )),
        "forbidden"
    );
    assert_eq!(
        failure(&request(
            &mut core,
            controller,
            "github-not-listed",
            workspace(Git::GithubRepo {
                mode: meerkat_protocol::view::GithubRepoMode::Default,
                project_id: dir.path().join("not-listed").display().to_string(),
            })
        )),
        "not_found"
    );

    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let path = repo.to_str().unwrap().to_owned();
    let status = || {
        workspace(Git::Status {
            project_id: path.clone(),
        })
    };
    assert_eq!(
        failure(&request(&mut core, owner, "absent", status())),
        "not_found"
    );
    core.change_projects(true, |list| list.add(&path));
    let run = |core: &mut HostCore, id: &str, op| {
        let req = request_of(core, owner, id, op);
        let mut receiver = submit(core, req);
        assert!(matches!(
            receiver.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));
        let job = core.workspace_request.as_mut().unwrap().job.take().unwrap();
        core.input(Input::WorkspaceGit(Box::new(job.run())));
        checked(receiver.try_recv().unwrap(), id)
    };
    assert!(
        std::process::Command::new("git")
            .args(["init", "-q"])
            .arg(&repo)
            .status()
            .unwrap()
            .success()
    );
    let ClientReplyPayload::Workspace(reply) = run(&mut core, "status", status()) else {
        panic!("expected Git status")
    };
    assert!(matches!(*reply, WorkspaceReply::Status(_)));
    let root = trust::add(&core.config_dir, &repo).unwrap();
    assert_eq!(
        run(&mut core, "roots", workspace(Git::Roots)),
        ClientReplyPayload::Workspace(Box::new(WorkspaceReply::Roots(vec![
            root.to_str().unwrap().into()
        ])))
    );
    trust::remove(&core.config_dir, &root).unwrap();
    let ClientReplyPayload::Workspace(reply) = run(&mut core, "after-revocation", status()) else {
        panic!("local project no longer readable");
    };
    assert!(matches!(*reply, WorkspaceReply::Status(_)));
}

#[test]
fn project_browse_requires_paired_owner_registered_project_and_current_grant() {
    use crate::application::Principal;
    use fixtures::{checked, phone_device, request_of, submit};
    use meerkat_protocol::view::{
        ClientProfile, DeviceRole, WorkspaceOperation as Op, WorkspaceReply,
    };
    use meerkat_service_manager::trusted_directories as trust;

    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let project = dir.path().join("plain-project");
    std::fs::create_dir(&project).unwrap();
    std::fs::write(project.join("notes"), "hello").unwrap();
    let project_id = project.to_str().unwrap();
    let preview = || {
        ClientOperation::Projects(ProjectOperation::Workspace(Op::PreviewFile {
            project_id: project_id.into(),
            path: "notes".into(),
        }))
    };
    let controller = phone_device(&mut core, "paired");
    assert_eq!(
        failure(&request(&mut core, controller, "denied", preview())),
        "forbidden"
    );
    core.remote.devices.as_mut().unwrap()[0].role = DeviceRole::Owner;
    let owner = core.connect(
        Principal::Device {
            id: "paired".into(),
            role: DeviceRole::Owner,
        },
        ClientProfile::Desktop,
    );
    assert_eq!(
        failure(&request(&mut core, owner, "absent", preview())),
        "not_found"
    );
    core.change_projects(true, |list| list.add(project_id));
    let read = |core: &mut HostCore, id| {
        let req = request_of(core, owner, id, preview());
        let receiver = submit(core, req);
        let job = core.workspace_request.as_mut().unwrap().job.take().unwrap();
        core.input(Input::WorkspaceGit(Box::new(job.run())));
        checked(receiver.blocking_recv().unwrap(), id)
    };
    assert_eq!(
        failure(&read(&mut core, "untrusted")),
        "workspace_git_failed"
    );
    let grant = trust::add(&core.config_dir, &project).unwrap();
    assert_eq!(
        read(&mut core, "allowed"),
        ClientReplyPayload::Workspace(Box::new(WorkspaceReply::Text("hello".into())))
    );
    trust::remove(&core.config_dir, &grant).unwrap();
    assert_eq!(failure(&read(&mut core, "revoked")), "workspace_git_failed");
}
