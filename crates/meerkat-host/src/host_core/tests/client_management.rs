//! Session configuration, model options, worktrees, integrations and project imports through
//! the dispatcher: revisions checked against what the client read, and Host jobs read by the
//! principal that started them.

use super::fixtures::{ask, owned, phone_device};
use super::fixtures::{connect, failure};
use super::*;
use meerkat_protocol::view::{
    ClientOperation as O, ClientReplyPayload as R, IntegrationAction, IntegrationOperation,
    ManagementJobState, ModelDiscoveryState, PermissionSelection, PermissionValue,
    ProjectOperation, Provider as WireProvider, SessionConfiguration, WorktreeOperation,
};

fn configuration(payload: R) -> SessionConfiguration {
    match payload {
        R::SessionConfiguration(configuration) => *configuration,
        other => panic!("not a configuration: {other:?}"),
    }
}

#[test]
fn session_configuration_changes_against_the_revision_read() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, _job) = fixtures::running(dir.path(), crate::runtime::Provider::Claude);
    let (a, b) = (connect(&mut core), connect(&mut core));
    let session = owned(&core, index);
    let read = configuration(ask(
        &mut core,
        a,
        "read",
        O::ReadSessionConfiguration(session.clone()),
    ));
    assert_eq!(read.session, session);
    let set = |revision| O::SetPermission {
        session: session.clone(),
        expected_revision: revision,
        option: PermissionSelection::Plan,
    };
    let changed = configuration(ask(&mut core, a, "plan", set(read.revision)));
    assert_ne!(changed.revision, read.revision);
    assert!(
        changed.permission.pending == PermissionValue::Plan
            || changed.permission.current == PermissionValue::Plan,
        "{changed:?}"
    );
    // B read before A's change: its change is against a stale configuration.
    let effort = O::SetEffort {
        session: session.clone(),
        expected_revision: read.revision,
        option: "high".into(),
    };
    assert_eq!(
        failure(&ask(&mut core, b, "effort", effort)),
        "revision_conflict"
    );
}

#[test]
fn model_options_tell_loading_failed_and_ready_apart() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.login_env = LoginEnvStatus::Ready;
    let a = connect(&mut core);
    let read =
        |core: &mut HostCore| match ask(core, a, "m", O::ReadModelOptions(WireProvider::Codex)) {
            R::Models(view) => *view,
            other => panic!("not models: {other:?}"),
        };
    let loading = read(&mut core);
    assert_eq!(loading.state, ModelDiscoveryState::Loading);
    assert!(loading.items.is_empty());
    assert_eq!(core.take_model_reads(), [crate::runtime::Provider::Codex]);
    core.agent_chat
        .models_read(crate::runtime::Provider::Codex, Err("no codex".into()));
    let failed = read(&mut core);
    assert_eq!(failed.state, ModelDiscoveryState::Failed);
    assert!(failed.error.is_some());
    // Read again, it is looked for again.
    assert_eq!(read(&mut core).state, ModelDiscoveryState::Loading);
    core.agent_chat.models_read(
        crate::runtime::Provider::Codex,
        Ok(vec![crate::domain::ModelOption {
            id: "gpt".into(),
            name: "GPT".into(),
            description: String::new(),
            resolved: None,
            efforts: vec!["low".into()],
            default: true,
        }]),
    );
    let ready = read(&mut core);
    assert_eq!(ready.state, ModelDiscoveryState::Ready);
    assert_eq!(ready.items[0].id, "gpt");
}

#[test]
fn worktree_check_is_a_job_and_removal_names_a_record() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let a = connect(&mut core);
    let page = match ask(
        &mut core,
        a,
        "w",
        O::Worktrees(WorktreeOperation::Read {
            cursor: None,
            limit: 10,
        }),
    ) {
        R::Worktrees(page) => *page,
        other => panic!("not worktrees: {other:?}"),
    };
    assert!(page.records.is_empty());
    let job = |payload| match payload {
        R::WorktreeJob(job) => *job,
        other => panic!("not a worktree job: {other:?}"),
    };
    let check = job(ask(
        &mut core,
        a,
        "check",
        O::Worktrees(WorktreeOperation::Check),
    ));
    assert_eq!(check.id, "check");
    assert_eq!(check.state, ManagementJobState::Running);
    let generation = core.worktree_check_generation;
    core.input(Input::WorktreesChecked(generation, Default::default()));
    let read = O::Worktrees(WorktreeOperation::ReadJob {
        job_id: "check".into(),
    });
    assert_eq!(
        job(ask(&mut core, a, "r", read.clone())).state,
        ManagementJobState::Succeeded
    );
    let phone = phone_device(&mut core, "phone-1");
    assert_eq!(failure(&ask(&mut core, phone, "r", read)), "forbidden");
    let remove = O::Worktrees(WorktreeOperation::Remove {
        worktree_id: "missing".into(),
        expected_revision: page.revision,
        force: false,
    });
    assert_eq!(failure(&ask(&mut core, a, "rm", remove)), "not_found");
    let session = SessionWorktreeProbe::read(&mut core, a);
    assert_eq!(
        session.state,
        meerkat_protocol::view::SessionWorktreeState::NotUsed
    );
}

struct SessionWorktreeProbe;
impl SessionWorktreeProbe {
    fn read(
        core: &mut HostCore,
        a: crate::application::ConnectionId,
    ) -> meerkat_protocol::view::SessionWorktree {
        core.agent_chat.new_session(
            crate::runtime::Provider::Claude,
            core.user_dir.to_string_lossy().into(),
        );
        let session = owned(core, 0);
        match ask(
            core,
            a,
            "ws",
            O::Worktrees(WorktreeOperation::ReadSession(session)),
        ) {
            R::SessionWorktree(worktree) => *worktree,
            other => panic!("not a session worktree: {other:?}"),
        }
    }
}

#[test]
fn integration_changes_check_the_providers_revision() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    core.integrations_supported = [true; crate::integrations::Agent::ALL.len()];
    let a = connect(&mut core);
    let snapshot = match ask(
        &mut core,
        a,
        "i",
        O::Integrations(IntegrationOperation::Read),
    ) {
        R::Integrations(snapshot) => *snapshot,
        other => panic!("not integrations: {other:?}"),
    };
    assert_eq!(
        snapshot.statuses.len(),
        crate::integrations::Agent::ALL.len()
    );
    let claude = snapshot
        .statuses
        .iter()
        .find(|s| s.provider == WireProvider::Claude)
        .unwrap();
    let change = |revision| {
        O::Integrations(IntegrationOperation::Change {
            provider: WireProvider::Claude,
            expected_revision: revision,
            action: IntegrationAction::Install,
        })
    };
    assert_eq!(
        failure(&ask(&mut core, a, "stale", change(claude.revision + 1))),
        "revision_conflict"
    );
    // No runtime found yet: refused, not queued.
    assert_eq!(
        failure(&ask(&mut core, a, "install", change(claude.revision))),
        "runtime_not_found"
    );
    assert!(core.integration_jobs.is_empty());
    assert_eq!(
        failure(&ask(
            &mut core,
            a,
            "j",
            O::Integrations(IntegrationOperation::ReadJob {
                job_id: "install".into()
            })
        )),
        "not_found"
    );
}

#[test]
fn project_import_is_a_job_with_per_source_outcomes() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let a = connect(&mut core);
    let revision = match ask(
        &mut core,
        a,
        "p",
        O::Projects(ProjectOperation::Read {
            cursor: None,
            limit: 10,
        }),
    ) {
        R::Projects(page) => page.revision,
        other => panic!("not projects: {other:?}"),
    };
    let job = |payload| match payload {
        R::ProjectImport(job) => *job,
        other => panic!("not an import: {other:?}"),
    };
    let import = |revision| {
        O::Projects(ProjectOperation::Import {
            sources: vec![WireProvider::Claude, WireProvider::Codex],
            expected_revision: revision,
        })
    };
    assert_eq!(
        failure(&ask(&mut core, a, "stale", import(revision + 1))),
        "revision_conflict"
    );
    let started = job(ask(&mut core, a, "imp", import(revision)));
    assert_eq!(started.state, ManagementJobState::Running);
    assert!(
        core.take_project_import().is_some(),
        "the Host's own import runs"
    );
    let folder = dir.path().join("found");
    std::fs::create_dir_all(&folder).unwrap();
    core.input(Input::ProjectsImported(vec![
        (
            crate::projects::ProjectSource::Claude,
            Ok(crate::projects::Imported {
                paths: vec![folder.to_string_lossy().into()],
                already_listed: 1,
                unavailable: 2,
            }),
        ),
        (
            crate::projects::ProjectSource::Codex,
            Err("unreadable".into()),
        ),
    ]));
    let done = job(ask(
        &mut core,
        a,
        "r",
        O::Projects(ProjectOperation::ReadImport {
            job_id: "imp".into(),
        }),
    ));
    assert_eq!(done.state, ManagementJobState::Failed, "one source failed");
    assert_eq!(done.outcomes.len(), 2);
    let claude = done
        .outcomes
        .iter()
        .find(|o| o.provider == WireProvider::Claude)
        .unwrap();
    let counts = claude.result.as_ref().unwrap();
    assert_eq!(
        (counts.added, counts.already_listed, counts.unavailable),
        (1, 1, 2)
    );
}

/// Each protocol change the phone's catalog lists moves the catalog revision; checking
/// worktrees and detecting runtimes change nothing it lists.
#[test]
fn marks_imports_refreshes_and_worktree_removals_over_the_protocol_republish_the_catalog() {
    use meerkat_protocol::view::{
        ObservationOperation, RuntimeOperation, SessionAddress, SessionOperation,
    };
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let a = connect(&mut core);
    let repo = dir.path().join("repo").to_string_lossy().into_owned();
    let path = dir
        .path()
        .join("worktrees/ab12")
        .to_string_lossy()
        .into_owned();
    core.change_worktrees(|worktrees| {
        worktrees.insert(crate::worktrees::Record {
            id: "ab12".into(),
            path,
            main: repo,
            sub: String::new(),
            branch: "meerkat/ab12".into(),
            created_ms: 0,
            state: crate::worktrees::RecordState::Ready,
            owner: None,
        });
        true
    });
    let session = SessionAddress::new(WireProvider::Claude, "native-1").unwrap();
    let marks = match ask(
        &mut core,
        a,
        "m",
        O::Sessions(SessionOperation::ReadMarks(session.clone())),
    ) {
        R::Marks(marks) => *marks,
        other => panic!("not marks: {other:?}"),
    };
    let projects = match ask(
        &mut core,
        a,
        "p",
        O::Projects(ProjectOperation::Read {
            cursor: None,
            limit: 10,
        }),
    ) {
        R::Projects(page) => page.revision,
        other => panic!("not projects: {other:?}"),
    };
    let worktrees = match ask(
        &mut core,
        a,
        "w",
        O::Worktrees(WorktreeOperation::Read {
            cursor: None,
            limit: 10,
        }),
    ) {
        R::Worktrees(page) => page.revision,
        other => panic!("not worktrees: {other:?}"),
    };
    let changes = [
        (
            "marks",
            O::Sessions(SessionOperation::SetMarks {
                session,
                expected_revision: marks.revision,
                archived: Some(true),
                unread: None,
            }),
        ),
        (
            "import",
            O::Projects(ProjectOperation::Import {
                sources: vec![WireProvider::Claude],
                expected_revision: projects,
            }),
        ),
        ("refresh", O::Observe(ObservationOperation::RefreshHistory)),
        (
            "remove",
            O::Worktrees(WorktreeOperation::Remove {
                worktree_id: "ab12".into(),
                expected_revision: worktrees,
                force: false,
            }),
        ),
    ];
    for (id, operation) in changes {
        let before = core.remote_catalog_revision;
        let reply = ask(&mut core, a, id, operation);
        assert!(
            !matches!(reply, R::Failure(_)),
            "{id} was refused: {reply:?}"
        );
        assert!(core.remote_catalog_revision > before, "{id} republishes");
    }
    for (id, operation) in [
        ("check", O::Worktrees(WorktreeOperation::Check)),
        ("detect", O::Runtimes(RuntimeOperation::Detect)),
    ] {
        let before = core.remote_catalog_revision;
        ask(&mut core, a, id, operation);
        assert_eq!(
            core.remote_catalog_revision, before,
            "{id} republishes nothing"
        );
    }
}
