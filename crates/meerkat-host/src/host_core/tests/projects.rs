use super::fixtures;
use super::*;
use crate::application::ConnectionId;
use crate::projects::{Imported, ProjectSource};
use crate::runtime::Provider;
use meerkat_protocol::view::{
    ClientOperation, ClientReplyPayload, ManagementJobState, OperationFailure, ProjectAvailability,
    ProjectImportCounts, ProjectImportJob, ProjectImportOutcome, ProjectOperation,
    Provider as WireProvider,
};
use std::collections::BTreeSet;

fn path(dir: &std::path::Path, name: &str) -> String {
    dir.join(name).to_string_lossy().into_owned()
}

fn saved(dir: &std::path::Path) -> Vec<String> {
    crate::projects::ProjectList::load(&dir.join(crate::projects::FILE))
        .unwrap()
        .paths()
        .to_vec()
}

/// The folders of the project list, as `c` reads it.
fn listed(core: &mut HostCore, c: ConnectionId) -> Vec<String> {
    let page = fixtures::projects(core, c);
    page.projects
        .into_iter()
        .map(|project| project.path)
        .collect()
}

/// The listed folders `c` reads as no longer there.
fn gone(core: &mut HostCore, c: ConnectionId) -> BTreeSet<String> {
    let page = fixtures::projects(core, c);
    page.projects
        .into_iter()
        .filter(|project| project.availability == ProjectAvailability::Missing)
        .map(|project| project.path)
        .collect()
}

/// `c` adds `path`, and the Host takes it.
fn add(core: &mut HostCore, c: ConnectionId, path: &str) {
    let reply = fixtures::add_project(core, c, path);
    assert!(
        matches!(reply, ClientReplyPayload::Projects(_)),
        "{reply:?}"
    );
}

/// `c` removes `path`, and the Host takes it.
fn remove(core: &mut HostCore, c: ConnectionId, path: &str) {
    let reply = fixtures::remove_project(core, c, path);
    assert!(
        matches!(reply, ClientReplyPayload::Projects(_)),
        "{reply:?}"
    );
}

#[test]
fn adding_and_removing_projects_saves_them() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let c = fixtures::connect(&mut core);
    let repo = path(dir.path(), "repo");
    add(&mut core, c, &repo);
    assert_eq!(saved(dir.path()), vec![repo.clone()]);
    assert_eq!(listed(&mut core, c), vec![repo.clone()]);
    remove(&mut core, c, &repo);
    assert!(saved(dir.path()).is_empty());
    assert!(listed(&mut core, c).is_empty());
}

/// Refused with why, by its code: the words are the client's.
#[test]
fn a_refused_folder_is_not_added_and_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let c = fixtures::connect(&mut core);
    let home = dirs::home_dir().unwrap().to_string_lossy().into_owned();
    let refused = fixtures::add_project(&mut core, c, &home);
    assert_eq!(fixtures::failure(&refused), "project_home");
    assert!(listed(&mut core, c).is_empty());
}

/// A folder chosen is added; none and a folder of temporary sessions are no project.
#[test]
fn a_chosen_folder_is_added_unless_it_is_none_or_temporary() {
    let dir = tempfile::tempdir().unwrap();
    let temp = dir.path().join("scratch");
    let mut core = HostCore::new(CoreOptions {
        temp_dirs: vec![temp.clone()],
        ..fixtures::options(dir.path())
    });
    let c = fixtures::connect(&mut core);
    let chosen = path(dir.path(), "new");
    add(&mut core, c, &chosen);
    assert_eq!(listed(&mut core, c), vec![chosen]);
    let none = fixtures::add_project(&mut core, c, "");
    assert_eq!(fixtures::failure(&none), "project_empty");
    let scratch = temp.join("x").to_string_lossy().into_owned();
    let refused = fixtures::add_project(&mut core, c, &scratch);
    assert_eq!(fixtures::failure(&refused), "project_projectless");
    assert_eq!(listed(&mut core, c).len(), 1);
}

#[test]
fn an_explicit_add_replaces_an_unreadable_project_row() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(crate::projects::FILE);
    crate::projects::ProjectList::load(&file).unwrap();
    let db = rusqlite::Connection::open(&file).unwrap();
    db.execute("INSERT INTO projects(path) VALUES (x'ff')", [])
        .unwrap();
    let mut core = fixtures::core(dir.path());
    let c = fixtures::connect(&mut core);
    assert!(fixtures::projects(&mut core, c).error.is_some());
    assert!(crate::projects::ProjectList::load(&file).is_err());
    let b = path(dir.path(), "b");
    add(&mut core, c, &b);
    assert_eq!(saved(dir.path()), vec![b]);
    assert!(fixtures::projects(&mut core, c).error.is_none());
}

#[test]
fn the_folder_check_reports_deleted_project_folders() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let c = fixtures::connect(&mut core);
    let (kept, gone_path) = (path(dir.path(), "kept"), path(dir.path(), "gone"));
    std::fs::create_dir(&kept).unwrap();
    std::fs::create_dir(&gone_path).unwrap();
    add(&mut core, c, &kept);
    add(&mut core, c, &gone_path);
    std::fs::remove_dir(&gone_path).unwrap();
    let (generation, paths) = core.take_project_check().unwrap();
    assert_eq!(paths, vec![kept, gone_path.clone()]);
    assert_eq!(core.take_project_check(), None);
    core.input(Input::ProjectsChecked(
        generation,
        BTreeSet::from([gone_path.clone()]),
    ));
    assert_eq!(gone(&mut core, c), BTreeSet::from([gone_path]));
}

#[test]
fn an_empty_list_needs_no_folder_check_and_has_no_folder_gone() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let c = fixtures::connect(&mut core);
    // A check is due at start, but there is nothing to check.
    assert_eq!(core.take_project_check(), None);
    let gone_path = path(dir.path(), "gone");
    add(&mut core, c, &gone_path);
    fixtures::check_projects(&mut core, std::slice::from_ref(&gone_path));
    assert_eq!(gone(&mut core, c), BTreeSet::from([gone_path.clone()]));
    remove(&mut core, c, &gone_path);
    assert_eq!(core.take_project_check(), None);
    assert!(core.project_gone.is_empty());
}

#[test]
fn the_answer_of_an_older_folder_check_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = fixtures::core(dir.path());
    let c = fixtures::connect(&mut core);
    let (a, b) = (path(dir.path(), "a"), path(dir.path(), "b"));
    add(&mut core, c, &a);
    let (older, _) = core.take_project_check().unwrap();
    add(&mut core, c, &b);
    let (latest, _) = core.take_project_check().unwrap();
    core.input(Input::ProjectsChecked(latest, BTreeSet::from([b.clone()])));
    // The older check, finishing last, found `a` gone as the list stood then.
    core.input(Input::ProjectsChecked(older, BTreeSet::from([a])));
    assert_eq!(gone(&mut core, c), BTreeSet::from([b]));
}

fn chinese_core(dir: &std::path::Path) -> HostCore {
    HostCore::new(CoreOptions {
        locale: Locale::Chinese,
        ..fixtures::options(dir)
    })
}

/// `c` imports the projects `sources` know as request `id`; the job as the Effects thread
/// would take it.
fn job_for(
    core: &mut HostCore,
    c: ConnectionId,
    id: &str,
    sources: Vec<ProjectSource>,
) -> crate::host_core::ImportJob {
    let started = import(core, c, id, sources);
    assert_eq!(started.state, ManagementJobState::Running);
    core.take_project_import().unwrap()
}

/// `c` asks to import the projects `sources` know as request `id`, against the list it
/// reads first: the job it started.
fn import(
    core: &mut HostCore,
    c: ConnectionId,
    id: &str,
    sources: Vec<ProjectSource>,
) -> ProjectImportJob {
    match ask_import(core, c, id, sources) {
        ClientReplyPayload::ProjectImport(job) => *job,
        other => panic!("not an import: {other:?}"),
    }
}

fn ask_import(
    core: &mut HostCore,
    c: ConnectionId,
    id: &str,
    sources: Vec<ProjectSource>,
) -> ClientReplyPayload {
    let sources = sources
        .into_iter()
        .map(|source| match source {
            ProjectSource::Claude => WireProvider::Claude,
            ProjectSource::Codex => WireProvider::Codex,
            ProjectSource::Antigravity => WireProvider::Antigravity,
        })
        .collect();
    let expected_revision = fixtures::projects(core, c).revision;
    let operation = ClientOperation::Projects(ProjectOperation::Import {
        sources,
        expected_revision,
    });
    fixtures::request(core, c, id, operation)
}

/// The import `c` started as request `id`, as it reads it now.
fn import_job(core: &mut HostCore, c: ConnectionId, id: &str) -> ProjectImportJob {
    let read = ClientOperation::Projects(ProjectOperation::ReadImport { job_id: id.into() });
    match fixtures::request(core, c, "read-import", read) {
        ClientReplyPayload::ProjectImport(job) => *job,
        other => panic!("not an import: {other:?}"),
    }
}

/// Added, already listed, unavailable.
fn counts(added: u64, already_listed: u64, unavailable: u64) -> ProjectImportCounts {
    ProjectImportCounts {
        added,
        already_listed,
        unavailable,
    }
}

/// What the import `c` started as request `id` came to for `source`, done: its counts, or
/// why it could not.
fn outcome(
    core: &mut HostCore,
    c: ConnectionId,
    id: &str,
    source: ProjectSource,
) -> Result<ProjectImportCounts, String> {
    let job = import_job(core, c, id);
    assert_ne!(job.state, ManagementJobState::Running, "the import is done");
    let provider = match source {
        ProjectSource::Claude => WireProvider::Claude,
        ProjectSource::Codex => WireProvider::Codex,
        ProjectSource::Antigravity => WireProvider::Antigravity,
    };
    let outcome = job.outcomes.into_iter().find(|o| o.provider == provider);
    outcome.unwrap().result.map_err(|failure| {
        assert_eq!(failure.code, "import_source_failed");
        failure.message
    })
}

#[test]
fn importing_both_sources_merges_and_dedupes_in_one_save() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = chinese_core(dir.path());
    let c = fixtures::connect(&mut core);
    let real = |name: &str| {
        let folder = dir.path().join(name);
        std::fs::create_dir_all(&folder).unwrap();
        crate::projects::plain_path(&std::fs::canonicalize(folder).unwrap().to_string_lossy())
    };
    let (a, b, cc) = (real("a"), real("b"), real("c"));
    let claude_json = dir.path().join("claude.json");
    std::fs::write(
        &claude_json,
        serde_json::json!({ "projects": { a.clone(): {}, b.clone(): {} } }).to_string(),
    )
    .unwrap();
    let mut job = job_for(
        &mut core,
        c,
        "import",
        vec![ProjectSource::Claude, ProjectSource::Codex],
    );
    assert_eq!(
        job.sources,
        vec![ProjectSource::Claude, ProjectSource::Codex]
    );
    // `b` is offered by both; `gone` is not a folder.
    job.codex_roots = crate::agent_history::CodexRoots::Roots(vec![
        b.clone(),
        cc.clone(),
        path(dir.path(), "gone"),
    ]);
    let Input::ProjectsImported(results) = job.run(Some(&claude_json)) else {
        panic!("expected import results")
    };
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].0, ProjectSource::Claude);
    assert_eq!(
        results[0].1.as_ref().unwrap().paths,
        vec![a.clone(), b.clone()]
    );
    assert_eq!(results[1].0, ProjectSource::Codex);
    assert_eq!(results[1].1.as_ref().unwrap().paths, vec![cc.clone()]);
    core.input(Input::ProjectsImported(results));
    assert_eq!(listed(&mut core, c), vec![a.clone(), b.clone(), cc.clone()]);
    assert_eq!(saved(dir.path()), vec![a, b, cc]);
    assert_eq!(
        outcome(&mut core, c, "import", ProjectSource::Claude),
        Ok(counts(2, 0, 0))
    );
    // `b` came with Claude, `gone` is not there.
    assert_eq!(
        outcome(&mut core, c, "import", ProjectSource::Codex),
        Ok(counts(1, 1, 1))
    );
    let done = import_job(&mut core, c, "import");
    assert_eq!(done.state, ManagementJobState::Succeeded);
    assert_eq!(done.persistence_error, None);
}

#[test]
fn a_path_listed_meanwhile_counts_as_already_listed() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = chinese_core(dir.path());
    let c = fixtures::connect(&mut core);
    let (a, b) = (path(dir.path(), "a"), path(dir.path(), "b"));
    job_for(&mut core, c, "import", vec![ProjectSource::Claude]);
    add(&mut core, c, &a);
    core.input(Input::ProjectsImported(vec![(
        ProjectSource::Claude,
        Ok(Imported {
            paths: vec![a.clone(), b.clone()],
            already_listed: 0,
            unavailable: 1,
        }),
    )]));
    assert_eq!(listed(&mut core, c), vec![a, b]);
    assert_eq!(
        outcome(&mut core, c, "import", ProjectSource::Claude),
        Ok(counts(1, 1, 1))
    );
}

#[test]
fn one_failing_source_does_not_stop_the_other() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = chinese_core(dir.path());
    let c = fixtures::connect(&mut core);
    let a = dir.path().join("a");
    std::fs::create_dir_all(&a).unwrap();
    let mut job = job_for(
        &mut core,
        c,
        "import",
        vec![ProjectSource::Claude, ProjectSource::Codex],
    );
    job.codex_roots =
        crate::agent_history::CodexRoots::Roots(vec![a.to_string_lossy().into_owned()]);
    // No Claude config.
    core.input(job.run(None));
    assert_eq!(
        outcome(&mut core, c, "import", ProjectSource::Claude),
        Err("无法找到 Claude 的配置文件".to_owned())
    );
    assert_eq!(
        outcome(&mut core, c, "import", ProjectSource::Codex),
        Ok(counts(1, 0, 0))
    );
    assert_eq!(listed(&mut core, c).len(), 1);
    assert_eq!(saved(dir.path()).len(), 1);
}

/// None, running, done, and running again: one at a time. Forgetting what the last one came
/// to, as closing the import dialog does, is the client's.
#[test]
fn the_import_status_runs_from_idle_to_done_and_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = chinese_core(dir.path());
    let c = fixtures::connect(&mut core);
    let read = ClientOperation::Projects(ProjectOperation::ReadImport {
        job_id: "first".into(),
    });
    let none = fixtures::request(&mut core, c, "read", read);
    assert_eq!(fixtures::failure(&none), "not_found");
    let job = job_for(&mut core, c, "first", vec![ProjectSource::Claude]);
    assert_eq!(job.sources, vec![ProjectSource::Claude]);
    assert_eq!(
        import_job(&mut core, c, "first").state,
        ManagementJobState::Running
    );
    // Asked again while running, which is refused.
    let again = ask_import(&mut core, c, "again", vec![ProjectSource::Codex]);
    assert_eq!(fixtures::failure(&again), "import_running");
    assert!(core.take_project_import().is_none());
    assert_eq!(
        import_job(&mut core, c, "first").state,
        ManagementJobState::Running
    );
    core.input(Input::ProjectsImported(vec![(
        ProjectSource::Claude,
        Err("missing".into()),
    )]));
    assert!(listed(&mut core, c).is_empty());
    let done = import_job(&mut core, c, "first");
    assert_eq!(done.state, ManagementJobState::Failed);
    assert_eq!(
        done.outcomes,
        vec![ProjectImportOutcome {
            provider: WireProvider::Claude,
            result: Err(OperationFailure {
                code: "import_source_failed".into(),
                message: "missing".into(),
            }),
        }]
    );
    job_for(&mut core, c, "second", vec![ProjectSource::Codex]);
    assert_eq!(
        import_job(&mut core, c, "second").state,
        ManagementJobState::Running
    );
}

/// Answers a refresh as the history workers would: Codex's listing with `codex`, Claude's
/// with nothing.
fn list_codex(core: &mut HostCore, codex: Result<crate::agent_history::Listing, String>) {
    use crate::agent_history::{Job, Loaded};
    core.agent_history.refresh();
    for job in core.agent_history.take_jobs() {
        let Job::List(provider, generation) = job else {
            panic!("refresh queues listings")
        };
        let result = match provider {
            Provider::Antigravity => unreachable!("fixture covers the native history providers"),
            Provider::Codex => codex.clone(),
            Provider::Claude => Ok(Default::default()),
        };
        core.input(Input::AgentHistoryLoaded(Loaded::List(
            provider, generation, result,
        )));
    }
}

#[test]
fn a_codex_import_that_cannot_read_codex_projects_says_so_and_keeps_the_list() {
    use crate::agent_history::Listing;
    let dir = tempfile::tempdir().unwrap();
    let mut core = chinese_core(dir.path());
    let c = fixtures::connect(&mut core);
    let kept = path(dir.path(), "kept");
    add(&mut core, c, &kept);
    let read = || Listing {
        codex_projects: Some(Vec::new()),
        ..Default::default()
    };
    let unavailable = Err("无法读取 Codex 项目：Codex app-server 不可用".to_owned());
    for (n, (listing, result)) in [
        (Ok(read()), Ok(counts(0, 0, 0))),
        // app-server was not reached: the listing read the session files.
        (Ok(Listing::default()), unavailable.clone()),
        (Ok(read()), Ok(counts(0, 0, 0))),
        (Err("down".to_owned()), unavailable),
    ]
    .into_iter()
    .enumerate()
    {
        list_codex(&mut core, listing);
        let id = format!("import-{n}");
        let job = job_for(&mut core, c, &id, vec![ProjectSource::Codex]);
        core.input(job.run(None));
        assert_eq!(outcome(&mut core, c, &id, ProjectSource::Codex), result);
        assert_eq!(listed(&mut core, c), vec![kept.clone()]);
    }
}

#[test]
fn agy_import_combines_trusted_workspaces_and_all_local_history_roots() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = chinese_core(dir.path());
    core.provider_root_override = Some(dir.path().to_owned());
    let c = fixtures::connect(&mut core);
    let trusted = dir.path().join("trusted");
    let historical = dir.path().join("past project");
    for project in [&trusted, &historical] {
        std::fs::create_dir(project).unwrap();
    }
    std::fs::write(
        dir.path().join("settings.json"),
        serde_json::json!({
            "trustedWorkspaces": [trusted, dir.path().join("gone")]
        })
        .to_string(),
    )
    .unwrap();
    let db = rusqlite::Connection::open(dir.path().join("conversation_summaries.db")).unwrap();
    db.execute(
        "CREATE TABLE conversation_summaries (workspace_uris TEXT)",
        [],
    )
    .unwrap();
    let roots = serde_json::json!([
        url::Url::from_directory_path(&trusted).unwrap().as_str(),
        "https://localhost/remote",
        url::Url::from_directory_path(&historical).unwrap().as_str()
    ]);
    db.execute(
        "INSERT INTO conversation_summaries VALUES (?1)",
        [roots.to_string()],
    )
    .unwrap();
    let operation = ClientOperation::Projects(ProjectOperation::Import {
        sources: vec![WireProvider::Antigravity],
        expected_revision: fixtures::projects(&mut core, c).revision,
    });
    let reply = fixtures::request(&mut core, c, "agy-import", operation);
    assert!(
        matches!(reply, ClientReplyPayload::ProjectImport(_)),
        "{reply:?}"
    );
    let job = core.take_project_import().unwrap();
    core.input(job.run(None));
    let done = import_job(&mut core, c, "agy-import");
    assert_eq!(done.state, ManagementJobState::Succeeded);
    assert_eq!(done.outcomes[0].provider, WireProvider::Antigravity);
    assert_eq!(done.outcomes[0].result, Ok(counts(2, 0, 1)));
    assert_eq!(saved(dir.path()).len(), 2);
}
