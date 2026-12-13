//! A new session in a git worktree of its project, started by a client's `Create`, and the
//! owner's management of Meerkat's worktrees (`Worktrees` requests), as the dispatcher
//! serves them.

use super::fixtures::{self, connect, failure, request};
use super::*;
use crate::application::ConnectionId;
use crate::worktrees::git::{Git, locate};
use crate::worktrees::{Record, RecordState};
use meerkat_protocol::view::{
    ClientOperation as O, ClientReplyPayload as R, InputState, ManagementJobState,
    Provider as WireProvider, SessionAddress, SessionLocation, SessionWorktree,
    SessionWorktreeState, SubmitMode, WorktreeAvailability, WorktreeJob, WorktreeOperation,
    WorktreePage, WorktreeRecordState,
};

/// Runs git for the test itself, without the user's or the system's git configuration.
pub(super) fn git(dir: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(["-c", "commit.gpgsign=false", "-C"])
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

/// A git repository at `dir/repo` with one commit, which holds `ios/` too.
pub(super) fn repository(dir: &Path) -> std::path::PathBuf {
    let repo = dir.join("repo");
    std::fs::create_dir_all(repo.join("ios")).unwrap();
    git(&repo, &["init", "-q"]);
    std::fs::write(repo.join("a.txt"), "one").unwrap();
    std::fs::write(repo.join("ios/b.txt"), "two").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    repo
}

/// A Host that launches Agents, with `project` listed, and a desktop client of it.
fn listing(dir: &Path, project: &Path) -> (HostCore, ConnectionId) {
    let mut core = fixtures::core(dir);
    core.login_env = LoginEnvStatus::Ready;
    core.provider_root_override = Some(dir.join("agent-home"));
    fixtures::list_project(&mut core, &project.to_string_lossy());
    let c = connect(&mut core);
    (core, c)
}

/// The request with which a client starts a Codex session in `project` with "go", in a new
/// worktree of it when `worktree`.
fn start_in(project: &Path, worktree: bool) -> O {
    let location = SessionLocation::Project(project.to_string_lossy().into_owned());
    fixtures::create_operation(WireProvider::Codex, location, "go", worktree)
}

/// `c` starts a Codex session in `project` with "go" (its input `create`), in a new worktree
/// of it when `worktree`: the conversation that runs it, and its address.
fn start(
    core: &mut HostCore,
    c: ConnectionId,
    project: &Path,
    worktree: bool,
) -> (ConversationId, SessionAddress) {
    match request(core, c, "create", start_in(project, worktree)) {
        R::SessionOpened(opened) => {
            let id = ConversationId(core.agent_chat.sessions.len() - 1);
            (id, opened.session)
        }
        other => panic!("not opened: {other:?}"),
    }
}

/// Where `session`'s worktree stands, as `c` reads it.
fn worktree_of(core: &mut HostCore, c: ConnectionId, session: &SessionAddress) -> SessionWorktree {
    let read = O::Worktrees(WorktreeOperation::ReadSession(session.clone()));
    match request(core, c, "session-worktree", read) {
        R::SessionWorktree(worktree) => *worktree,
        other => panic!("not a session worktree: {other:?}"),
    }
}

/// What became of the first message `c` started `session` with.
fn first_message(
    core: &mut HostCore,
    c: ConnectionId,
    session: &SessionAddress,
) -> meerkat_protocol::view::InputRecord {
    fixtures::input_record(core, c, session, "create")
}

/// The one worktree creation queued: its record.
pub(super) fn queued_record(
    core: &mut HostCore,
) -> (crate::host_core::worktrees::WorktreeJob, Record) {
    let mut jobs = core.take_worktree_jobs();
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    let job = jobs.remove(0);
    let crate::host_core::worktrees::WorktreeJob::Create { record, .. } = &job else {
        panic!("{job:?}")
    };
    let record = record.clone();
    (job, record)
}

/// Runs the one worktree creation queued as its thread would, git without the user's
/// configuration; returns its record.
pub(super) fn create(core: &mut HostCore) -> Record {
    let (job, record) = queued_record(core);
    core.input(job.run_with(locate().map(Git::without_user_config)));
    record
}

/// Runs every queued worktree job as its thread would.
fn run_jobs(core: &mut HostCore) {
    for job in core.take_worktree_jobs() {
        core.input(job.run_with(locate().map(Git::without_user_config)));
    }
}

/// A worktree of `repo` created by git, ready, with no conversation in it.
fn standalone(core: &mut HostCore, dir: &Path, repo: &Path) -> Record {
    core.worktree_root = dir.join("worktrees");
    let record = core
        .worktrees
        .plan(&core.worktree_root, repo, 0)
        .expect("a plan");
    locate()
        .map(Git::without_user_config)
        .unwrap()
        .create(&record)
        .unwrap();
    let mut ready = record.clone();
    ready.state = RecordState::Ready;
    core.change_worktrees(|worktrees| {
        worktrees.insert(ready.clone());
        true
    });
    ready
}

/// Meerkat's worktrees as `c` reads them.
fn page(core: &mut HostCore, c: ConnectionId) -> WorktreePage {
    let read = O::Worktrees(WorktreeOperation::Read {
        cursor: None,
        limit: 50,
    });
    match request(core, c, "worktrees", read) {
        R::Worktrees(page) => *page,
        other => panic!("not worktrees: {other:?}"),
    }
}

fn job(payload: R) -> WorktreeJob {
    match payload {
        R::WorktreeJob(job) => *job,
        other => panic!("not a worktree job: {other:?}"),
    }
}

/// `c` asks to remove the worktree of record `id` (`--force` when `force`) as request
/// `remove`, against the worktrees it reads first: the reply.
fn ask_removal(core: &mut HostCore, c: ConnectionId, id: &str, force: bool) -> R {
    let expected_revision = page(core, c).revision;
    let remove = O::Worktrees(WorktreeOperation::Remove {
        worktree_id: id.into(),
        expected_revision,
        force,
    });
    request(core, c, "remove", remove)
}

#[test]
fn choosing_a_worktree_parks_the_first_message_until_it_exists() {
    use crate::worktrees::Worktrees;
    let dir = tempfile::tempdir().unwrap();
    let repo = repository(dir.path());
    let (mut core, c) = listing(dir.path(), &repo);
    let (id, session) = start(&mut core, c, &repo, true);
    assert!(core.agent_chat.get(id).unwrap().worktree_choice);
    assert!(core.take_agent_chat_jobs().is_empty());
    // Taken, and waiting: not refused, not gone yet.
    assert_eq!(
        first_message(&mut core, c, &session).status,
        InputState::Accepted
    );
    assert_eq!(
        worktree_of(&mut core, c, &session).state,
        SessionWorktreeState::Creating
    );
    let record = create(&mut core);
    let jobs = core.take_agent_chat_jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].cwd(), Path::new(&record.path));
    assert!(Path::new(&record.path).join("a.txt").is_file());
    let saved = Worktrees::load(&core.worktrees_path()).unwrap();
    let saved = saved.records().iter().find(|r| r.id == record.id).unwrap();
    assert_eq!(saved.state, RecordState::Ready);
    let worktree = worktree_of(&mut core, c, &session);
    assert_eq!(worktree.state, SessionWorktreeState::Ready);
    assert_eq!(worktree.record_id, Some(record.id.clone()));
    assert_eq!(worktree.path, Some(record.path.clone()));
    assert_eq!(worktree.branch, Some(record.branch.clone()));
}

#[test]
fn a_subdirectory_project_runs_in_the_same_subdirectory_of_its_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository(dir.path());
    let project = repo.join("ios");
    let (mut core, c) = listing(dir.path(), &project);
    start(&mut core, c, &project, true);
    let record = create(&mut core);
    assert_eq!(record.sub, "ios");
    let jobs = core.take_agent_chat_jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].cwd(), Path::new(&record.path).join("ios"));
}

#[test]
fn a_failed_worktree_fails_the_message_and_keeps_the_choice() {
    use crate::worktrees::Worktrees;
    let dir = tempfile::tempdir().unwrap();
    // `.git` is there, so the project looks like a repository, but git cannot read it.
    let broken = dir.path().join("broken");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join(".git"), "gitdir: /nowhere/at/all\n").unwrap();
    let (mut core, c) = listing(dir.path(), &broken);
    let (id, session) = start(&mut core, c, &broken, true);
    assert_eq!(
        first_message(&mut core, c, &session).status,
        InputState::Accepted
    );
    let record = create(&mut core);
    let worktree = worktree_of(&mut core, c, &session);
    assert_eq!(worktree.state, SessionWorktreeState::Failed);
    let text = worktree.error.expect("why it failed").message;
    assert!(!text.is_empty());
    // The message did not go, for git's own words.
    let input = first_message(&mut core, c, &session);
    assert_eq!(input.status, InputState::Failed);
    let error = input.error.expect("why it did not go");
    assert_eq!(
        (error.code.as_str(), &error.message),
        ("worktree_failed", &text)
    );
    // The conversation says so, in git's own words, and keeps the choice.
    let chat = core.agent_chat.get(id).unwrap();
    let shown = chat.shown_error().and_then(|e| e.message()).unwrap();
    assert!(shown.ends_with(text.as_str()), "{shown}");
    assert!(chat.worktree_choice);
    assert!(core.take_agent_chat_jobs().is_empty());
    assert!(core.worktrees.records().iter().all(|r| r.id != record.id));
    let saved = Worktrees::load(&core.worktrees_path()).unwrap();
    assert!(saved.records().iter().all(|r| r.id != record.id));
}

#[test]
fn a_taken_branch_retries_with_a_new_id() {
    use crate::worktrees::git::CreateError;
    let dir = tempfile::tempdir().unwrap();
    let repo = repository(dir.path());
    let (mut core, c) = listing(dir.path(), &repo);
    let (id, session) = start(&mut core, c, &repo, true);
    let (_, first) = queued_record(&mut core);
    core.input(Input::WorktreeCreated(
        id,
        first.id.clone(),
        Err(CreateError::Taken),
    ));
    let (_, second) = queued_record(&mut core);
    assert_ne!(second.id, first.id);
    assert!(core.worktrees.records().iter().all(|r| r.id != first.id));
    assert!(core.take_agent_chat_jobs().is_empty());
    // Still waiting for its worktree.
    assert_eq!(
        first_message(&mut core, c, &session).status,
        InputState::Accepted
    );
    assert_eq!(
        worktree_of(&mut core, c, &session).state,
        SessionWorktreeState::Creating
    );
}

#[test]
fn worktree_jobs_wait_for_the_login_env() {
    use crate::host_core::worktrees::WorktreeJob as Job;
    let dir = tempfile::tempdir().unwrap();
    let repo = repository(dir.path());
    let (mut core, c) = listing(dir.path(), &repo);
    let record = standalone(&mut core, dir.path(), &repo);
    core.login_env = LoginEnvStatus::Pending;
    // Git waits for the login environment: the worktree of a first message sent meanwhile,
    // and a removal asked meanwhile.
    let created = request(&mut core, c, "create", start_in(&repo, true));
    assert!(fixtures::acknowledged(&created), "{created:?}");
    let removal = job(ask_removal(&mut core, c, &record.id, false));
    assert_eq!(removal.state, ManagementJobState::Running);
    assert!(core.take_worktree_jobs().is_empty());
    core.login_env = LoginEnvStatus::Ready;
    let jobs = core.take_worktree_jobs();
    assert!(
        matches!(jobs[..], [Job::Create { .. }, Job::Remove { .. }]),
        "{jobs:?}"
    );
}

/// Whether a project can take a worktree, as a client reads it with the projects: a
/// subdirectory of a repository can, as a `Create` in a worktree of it is taken (see
/// `a_subdirectory_project_runs_in_the_same_subdirectory_of_its_worktree`).
#[test]
fn a_project_says_whether_it_is_in_a_git_repository() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository(dir.path());
    let plain = dir.path().join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let (mut core, c) = listing(dir.path(), &repo);
    for project in [repo.join("ios"), plain.clone()] {
        fixtures::list_project(&mut core, &project.to_string_lossy());
    }
    let snapshot = fixtures::snapshot(&mut core, c);
    let git = |path: &Path| {
        let path = path.to_string_lossy();
        let project = snapshot.projects.iter().find(|p| p.path == path);
        project.unwrap_or_else(|| panic!("{path} not listed")).git
    };
    assert!(git(&repo));
    assert!(!git(&plain));
    assert!(git(&repo.join("ios")));
}

#[test]
fn a_conversation_waiting_for_its_worktree_counts_as_sent() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository(dir.path());
    let (mut core, c) = listing(dir.path(), &repo);
    let (id, session) = start(&mut core, c, &repo, true);
    // Nothing else goes before the first message.
    let again = fixtures::submit_input(&mut core, c, "again", &session, "again", SubmitMode::Send);
    assert_eq!(failure(&again), "session_busy");
    let record = create(&mut core);
    let jobs = core.take_agent_chat_jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].cwd(), Path::new(&record.path));
    assert!(core.agent_chat.get(id).unwrap().started);
    assert!(core.take_worktree_jobs().is_empty());
}

#[test]
fn a_worktree_reported_made_without_its_folder_sends_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository(dir.path());
    let project = repo.join("ios");
    let (mut core, c) = listing(dir.path(), &project);
    let (id, session) = start(&mut core, c, &project, true);
    let (_, record) = queued_record(&mut core);
    // Reported made, but its folder is not there: the first message does not go from it.
    core.input(Input::WorktreeCreated(id, record.id.clone(), Ok(())));
    assert!(core.take_agent_chat_jobs().is_empty());
    let input = first_message(&mut core, c, &session);
    assert_eq!(input.status, InputState::Failed);
    let code = input.error.map(|error| error.code);
    assert_eq!(code.as_deref(), Some("directory_missing"));
    let chat = core.agent_chat.get(id).unwrap();
    assert_eq!(Path::new(&chat.session.cwd), record.cwd());
    assert!(!chat.started);
}

#[test]
fn a_worktree_conversation_launches_with_the_english_note() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository(dir.path());
    let (mut core, c) = listing(dir.path(), &repo);
    start(&mut core, c, &repo, true);
    let record = create(&mut core);
    let jobs = core.take_agent_chat_jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].instructions, Some(crate::worktrees::note(&record)));
}

#[test]
fn a_local_conversation_launches_without_a_note() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository(dir.path());
    let (mut core, c) = listing(dir.path(), &repo);
    start(&mut core, c, &repo, false);
    let jobs = core.take_agent_chat_jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].instructions, None);
}

#[test]
fn the_record_learns_its_session_once_the_agent_names_it() {
    use crate::worktrees::{Owner, Worktrees};
    let dir = tempfile::tempdir().unwrap();
    let repo = repository(dir.path());
    let (mut core, c) = listing(dir.path(), &repo);
    start(&mut core, c, &repo, true);
    let record = create(&mut core);
    let jobs = core.take_agent_chat_jobs();
    assert_eq!(jobs[0].config, dir.path().join("agent-home"));
    let provider = jobs[0].provider;
    assert_eq!(core.worktrees.find(&record.path).unwrap().owner, None);
    core.input(Input::AgentUpdate(crate::agent_chat::Update::Bound {
        context: jobs[0].context.clone(),
        native_id: "native-1".into(),
        daemon: false,
    }));
    let owner = Some(Owner {
        provider,
        session_id: "native-1".into(),
    });
    assert_eq!(core.worktrees.find(&record.path).unwrap().owner, owner);
    let saved = Worktrees::load(&core.worktrees_path()).unwrap();
    assert_eq!(saved.find(&record.path).unwrap().owner, owner);
    let listed = page(&mut core, c).records;
    let owner = listed[0].owner.as_ref().expect("its owner");
    assert_eq!(
        (owner.provider, owner.native_session_id.as_str()),
        (WireProvider::Codex, "native-1")
    );
}

#[test]
fn a_removed_worktree_conversation_does_not_launch() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository(dir.path());
    let (mut core, c) = listing(dir.path(), &repo);
    let (id, session) = start(&mut core, c, &repo, true);
    let record = create(&mut core);
    let mut jobs = core.take_agent_chat_jobs();
    assert_eq!(jobs.len(), 1);
    let mut job = jobs.remove(0);
    while job.commands.try_recv().is_ok() {}
    std::fs::remove_dir_all(&record.path).unwrap();
    let queued = fixtures::submit_input(
        &mut core,
        c,
        "again",
        &session,
        "again",
        SubmitMode::Enqueue,
    );
    assert!(fixtures::acknowledged(&queued), "{queued:?}");
    // The first turn ends; the queued message is refused for its missing folder.
    let context = job.context.clone();
    core.input(Input::AgentEvent(match job.provider {
        crate::runtime::Provider::Antigravity => {
            unreachable!("fixture covers the native history providers")
        }
        crate::runtime::Provider::Claude => crate::domain::ProviderEvent::TurnResult {
            context,
            provider: "claude",
            payload: serde_json::json!({"type": "result", "is_error": false, "result": "done"}),
        },
        crate::runtime::Provider::Codex => crate::domain::ProviderEvent::TurnResult {
            context,
            provider: "codex",
            payload: serde_json::json!({"method": "turn/completed", "params": {"turn":
                {"status": "completed", "error": null}}}),
        },
    }));
    assert!(job.commands.try_recv().is_err());
    assert!(core.take_agent_chat_jobs().is_empty());
    assert!(matches!(
        &core.agent_chat.sessions[id.0].paused,
        Some(crate::agent_chat::Pause::Failed(
            crate::agent_chat::ChatError::Directory { .. }
        ))
    ));
}

mod management {
    use super::*;
    use crate::worktrees::Owner;
    use std::collections::BTreeSet;

    /// A Host whose Agents' login environment is known, and a desktop client of it.
    fn state(dir: &Path) -> (HostCore, ConnectionId) {
        let mut core = fixtures::core(dir);
        core.login_env = LoginEnvStatus::Ready;
        let c = connect(&mut core);
        (core, c)
    }

    /// `c` removes the worktree of record `id` (`--force` when `force`); git runs as its
    /// thread would: the removal as `c` reads it then.
    fn remove(core: &mut HostCore, c: ConnectionId, id: &str, force: bool) -> WorktreeJob {
        job(ask_removal(core, c, id, force));
        run_jobs(core);
        let read = O::Worktrees(WorktreeOperation::ReadJob {
            job_id: "remove".into(),
        });
        job(request(core, c, "read-job", read))
    }

    /// How `id` stands in the list `c` reads.
    fn listed(
        core: &mut HostCore,
        c: ConnectionId,
        id: &str,
    ) -> Option<(WorktreeRecordState, WorktreeAvailability)> {
        let records = page(core, c).records;
        let record = records.into_iter().find(|r| r.id == id)?;
        Some((record.state, record.availability))
    }

    fn failure_code(job: &WorktreeJob) -> &str {
        &job.error.as_ref().expect("a failure").code
    }

    #[test]
    fn a_check_tells_each_worktree_whether_its_folder_exists() {
        use {WorktreeAvailability as A, WorktreeRecordState as S};
        let dir = tempfile::tempdir().unwrap();
        let repo = repository(dir.path());
        let (mut core, c) = state(dir.path());
        let kept = standalone(&mut core, dir.path(), &repo);
        let gone = standalone(&mut core, dir.path(), &repo);
        std::fs::remove_dir_all(&gone.path).unwrap();
        let mut leftover = core.worktrees.plan(&core.worktree_root, &repo, 0).unwrap();
        leftover.state = RecordState::Creating;
        core.change_worktrees(|w| {
            w.insert(leftover.clone());
            true
        });
        let check = job(request(
            &mut core,
            c,
            "check",
            O::Worktrees(WorktreeOperation::Check),
        ));
        assert_eq!(check.state, ManagementJobState::Running);
        assert_eq!(
            listed(&mut core, c, &kept.id),
            Some((S::Ready, A::Checking))
        );
        run_jobs(&mut core);
        assert_eq!(
            listed(&mut core, c, &kept.id),
            Some((S::Ready, A::Available))
        );
        assert_eq!(listed(&mut core, c, &gone.id), Some((S::Ready, A::Missing)));
        assert_eq!(
            listed(&mut core, c, &leftover.id),
            Some((S::Creating, A::Missing))
        );
    }

    #[test]
    fn a_created_worktree_is_listed_without_a_check() {
        let dir = tempfile::tempdir().unwrap();
        let repo = repository(dir.path());
        let (mut core, c) = listing(dir.path(), &repo);
        start(&mut core, c, &repo, true);
        let record = create(&mut core);
        let records = page(&mut core, c).records;
        let listed: Vec<_> = records
            .iter()
            .map(|r| (r.id.as_str(), r.state, r.availability))
            .collect();
        assert_eq!(
            listed,
            [(
                record.id.as_str(),
                WorktreeRecordState::Ready,
                WorktreeAvailability::Available
            )]
        );
    }

    #[test]
    fn a_check_does_not_wait_for_the_login_env() {
        use crate::host_core::worktrees::WorktreeJob as Job;
        let dir = tempfile::tempdir().unwrap();
        let repo = repository(dir.path());
        let (mut core, c) = state(dir.path());
        let record = standalone(&mut core, dir.path(), &repo);
        core.login_env = LoginEnvStatus::Pending;
        job(ask_removal(&mut core, c, &record.id, false));
        job(request(
            &mut core,
            c,
            "check",
            O::Worktrees(WorktreeOperation::Check),
        ));
        // Git waits for the login environment; a check, which runs no git, does not.
        let jobs = core.take_worktree_jobs();
        assert!(matches!(jobs[..], [Job::Check { .. }]), "{jobs:?}");
        core.login_env = LoginEnvStatus::Ready;
        let jobs = core.take_worktree_jobs();
        assert!(matches!(jobs[..], [Job::Remove { .. }]), "{jobs:?}");
    }

    #[test]
    fn a_stale_check_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let (mut core, c) = state(dir.path());
        for id in ["c1", "c2"] {
            job(request(
                &mut core,
                c,
                id,
                O::Worktrees(WorktreeOperation::Check),
            ));
        }
        let read = O::Worktrees(WorktreeOperation::ReadJob {
            job_id: "c2".into(),
        });
        core.input(Input::WorktreesChecked(1, BTreeSet::from(["x".into()])));
        assert!(core.worktree_present.is_empty());
        let check = job(request(&mut core, c, "read-job", read.clone()));
        assert_eq!(check.state, ManagementJobState::Running);
        core.input(Input::WorktreesChecked(2, BTreeSet::from(["x".into()])));
        assert_eq!(core.worktree_present.len(), 1);
        let check = job(request(&mut core, c, "read-job", read));
        assert_eq!(check.state, ManagementJobState::Succeeded);
    }

    #[test]
    fn removing_a_used_worktree_keeps_its_record_for_grouping() {
        let dir = tempfile::tempdir().unwrap();
        let repo = repository(dir.path());
        let (mut core, c) = state(dir.path());
        let record = standalone(&mut core, dir.path(), &repo);
        core.change_worktrees(|w| {
            w.get_mut(&record.id).unwrap().owner = Some(Owner {
                provider: crate::runtime::Provider::Claude,
                session_id: "s1".into(),
            });
            true
        });
        let removed = remove(&mut core, c, &record.id, false);
        assert_eq!(removed.state, ManagementJobState::Succeeded);
        assert_eq!(removed.branch_kept, Some(false));
        assert_eq!(removed.persistence_error, None);
        let kept = core.worktrees.records().iter().find(|r| r.id == record.id);
        assert_eq!(kept.map(|r| r.state), Some(RecordState::Removed));
        assert_eq!(
            listed(&mut core, c, &record.id).map(|(state, _)| state),
            Some(WorktreeRecordState::Removed)
        );
        assert!(!Path::new(&record.path).exists());
        assert_eq!(
            core.worktrees.mapped(&record.path),
            Some(record.main.clone())
        );
        let saved = crate::worktrees::Worktrees::load(&core.worktrees_path()).unwrap();
        assert_eq!(saved.records().len(), 1);
    }

    #[test]
    fn removing_an_unused_worktree_forgets_it() {
        let dir = tempfile::tempdir().unwrap();
        let repo = repository(dir.path());
        let (mut core, c) = state(dir.path());
        let record = standalone(&mut core, dir.path(), &repo);
        let removed = remove(&mut core, c, &record.id, false);
        assert_eq!(removed.state, ManagementJobState::Succeeded);
        assert_eq!(removed.branch_kept, Some(false));
        assert!(core.worktrees.records().is_empty());
        assert!(page(&mut core, c).records.is_empty());
        let saved = crate::worktrees::Worktrees::load(&core.worktrees_path()).unwrap();
        assert!(saved.records().is_empty());
    }

    #[test]
    fn a_busy_conversation_keeps_its_worktree() {
        let dir = tempfile::tempdir().unwrap();
        let repo = repository(dir.path());
        let (mut core, c) = state(dir.path());
        let record = standalone(&mut core, dir.path(), &repo);
        let id = core
            .agent_chat
            .new_session(crate::runtime::Provider::Codex, record.path.clone());
        core.agent_chat.get_mut(id).unwrap().busy = true;
        let refused = job(ask_removal(&mut core, c, &record.id, false));
        assert!(core.take_worktree_jobs().is_empty());
        assert_eq!(refused.state, ManagementJobState::Rejected);
        assert_eq!(failure_code(&refused), "worktree_busy");
        assert!(Path::new(&record.path).is_dir());
        // Idle again, the removal goes.
        core.agent_chat.get_mut(id).unwrap().busy = false;
        let removed = remove(&mut core, c, &record.id, false);
        assert_eq!(removed.state, ManagementJobState::Succeeded);
    }

    #[test]
    fn a_worktree_being_created_cannot_be_removed() {
        use crate::host_core::worktrees::WorktreeJob as Job;
        let dir = tempfile::tempdir().unwrap();
        let repo = repository(dir.path());
        let (mut core, c) = listing(dir.path(), &repo);
        start(&mut core, c, &repo, true);
        let record = core.worktrees.records()[0].clone();
        assert_eq!(record.state, RecordState::Creating);
        let refused = job(ask_removal(&mut core, c, &record.id, false));
        assert_eq!(refused.state, ManagementJobState::Rejected);
        assert_eq!(failure_code(&refused), "worktree_busy");
        let jobs = core.take_worktree_jobs();
        assert!(
            jobs.iter().all(|job| !matches!(job, Job::Remove { .. })),
            "{jobs:?}"
        );
        assert_eq!(core.worktrees.records().len(), 1);
    }

    #[test]
    fn a_dirty_worktree_needs_force() {
        let dir = tempfile::tempdir().unwrap();
        let repo = repository(dir.path());
        let (mut core, c) = state(dir.path());
        let record = standalone(&mut core, dir.path(), &repo);
        std::fs::write(Path::new(&record.path).join("a.txt"), "changed").unwrap();
        let refused = remove(&mut core, c, &record.id, false);
        assert_eq!(refused.state, ManagementJobState::Rejected);
        assert_eq!(failure_code(&refused), "worktree_dirty");
        assert!(Path::new(&record.path).is_dir());
        let removed = remove(&mut core, c, &record.id, true);
        assert_eq!(removed.state, ManagementJobState::Succeeded);
        assert!(!Path::new(&record.path).exists());
    }

    #[test]
    fn a_creating_leftover_can_be_removed() {
        let dir = tempfile::tempdir().unwrap();
        let repo = repository(dir.path());
        let (mut core, c) = state(dir.path());
        core.worktree_root = dir.path().join("worktrees");
        let mut record = core.worktrees.plan(&core.worktree_root, &repo, 0).unwrap();
        record.state = RecordState::Creating;
        core.change_worktrees(|w| {
            w.insert(record.clone());
            true
        });
        // Git never registered the folder: it is not Meerkat's to delete.
        std::fs::create_dir_all(&record.path).unwrap();
        let failed = remove(&mut core, c, &record.id, false);
        assert_eq!(failed.state, ManagementJobState::Failed);
        assert_eq!(failure_code(&failed), "worktree_unknown");
        assert!(Path::new(&record.path).is_dir());
        // With the folder gone, the record goes.
        std::fs::remove_dir_all(&record.path).unwrap();
        let removed = remove(&mut core, c, &record.id, false);
        assert_eq!(removed.state, ManagementJobState::Succeeded);
        assert!(core.worktrees.records().is_empty());
    }

    #[test]
    fn a_new_check_clears_finished_removals() {
        use crate::worktrees::Removal;
        let dir = tempfile::tempdir().unwrap();
        let (mut core, c) = state(dir.path());
        core.set_removal("a".into(), Removal::Done { branch_kept: true });
        core.set_removal("b".into(), Removal::Running);
        job(request(
            &mut core,
            c,
            "check",
            O::Worktrees(WorktreeOperation::Check),
        ));
        assert_eq!(core.worktree_removals.get("a"), None);
        assert_eq!(core.worktree_removals.get("b"), Some(&Removal::Running));
    }
}

/// Runs against the real Claude Code and Codex with the user's login.
#[cfg(unix)]
mod live;
