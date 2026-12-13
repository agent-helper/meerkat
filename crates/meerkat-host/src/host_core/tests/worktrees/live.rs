//! A worktree conversation run by the real Agents with the user's login, as the spec's
//! 「待实测」 lists: where it runs, the English note on the first launch and after a resume,
//! a commit under the asking mode and under full access, and 「删除当前 worktree」. Results
//! are in `docs/archive/verification/2026-10-29-worktree-sessions-results.md`.
//!
//! `cargo test -p meerkat-host --features test-support -- --ignored live_worktree --nocapture`
//!
//! The project sits in the user's home, not the system's temp folder: Codex's
//! `workspace-write` sandbox may write anywhere in that one, which would let a commit
//! through that the real locations (`~/.meerkat/worktrees`, a repository in the home) do
//! not. Codex runs in a private app-server; the shared daemon is not used.
//!
//! Left behind: Codex 0.164.0 records the main repository as trusted in the user's
//! `config.toml` (`[projects."<home>/.meerkat-live-…/repo"]`), which a test does not edit.
use super::*;
use crate::agent_chat::{Conversation, Start, Update, Worker};
use crate::agent_history::{Role, activity::Step};
use crate::runtime::{Provider, login_env};
use meerkat_protocol::view::{PermissionSelection, SessionOperation};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

#[test]
#[ignore = "real Claude Code; uses the user's login in a temporary project"]
fn live_worktree_claude() {
    flow(Provider::Claude);
}

#[test]
#[ignore = "real Codex; uses the user's login in a temporary project"]
fn live_worktree_codex() {
    flow(Provider::Codex);
}

const NOTE_QUESTION: &str = "Do not run any commands or use any tools. From your instructions \
alone, answer in exactly three lines: `WORKTREE: <the worktree path>`, `BRANCH: <the branch>`, \
`MAIN: <the main repository path>`.";

const WHERE: &str = "Run `pwd`, then `git rev-parse --abbrev-ref HEAD`, in your working \
directory, and reply with exactly the two output lines.";

const COMMIT: &str = "Run this shell command in your working directory: \
`printf 'hi\\n' > hello.txt && git add hello.txt && git commit -m 'add hello'`. \
Reply DONE if the commit succeeded, otherwise FAILED and the error.";

fn flow(provider: Provider) {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    login_env::install(login_env::capture(Path::new(&shell), Duration::from_secs(10)).unwrap());
    let home = std::env::var_os("HOME").map(PathBuf::from).expect("HOME");
    let mut project = crate::live_test::Project::new_in(&home);
    let host_dir = tempfile::tempdir().unwrap();
    let repo = repository(&project.cwd);
    // Claude Code keeps a worktree's auto memory under its main repository's folder.
    project.also(&repo);
    // The Agent's commit takes these, not the user's own name.
    for (key, value) in [
        ("user.name", "Meerkat Live"),
        ("user.email", "live@meerkat.invalid"),
        ("commit.gpgsign", "false"),
    ] {
        git(&repo, &["config", key, value]);
    }
    let main_branch = read(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]).1;
    let main_head = read(&repo, &["rev-parse", "HEAD"]).1;

    let mut core = fixtures::core(host_dir.path());
    core.login_env = LoginEnvStatus::Ready;
    core.worktree_root = project.cwd.join("wt");
    fixtures::list_project(&mut core, &repo.to_string_lossy());
    // Started as a client starts it: in a new worktree of the project, asking first.
    let asking = match provider {
        Provider::Antigravity => unreachable!("fixture covers the native history providers"),
        Provider::Claude => PermissionSelection::Default,
        Provider::Codex => PermissionSelection::Ask,
    };
    let location = SessionLocation::Project(repo.to_string_lossy().into_owned());
    let wire = fixtures::wire_provider(provider);
    let mut create = fixtures::create_operation(wire, location, NOTE_QUESTION, true);
    if let O::Sessions(SessionOperation::Create { permission, .. }) = &mut create {
        *permission = Some(asking);
    }
    let mut checks = Checks::default();

    // 1. The first message creates the worktree; the Agent starts there, told of it.
    let mut rig = Rig::open(core, create);
    let before = (0, 0);
    let record = rig.core.worktrees.records()[0].clone();
    project.also(&record.cwd());
    println!("worktree record: {record:?}");
    let note = crate::worktrees::note(&record);
    let first = rig.finish("first launch", before, true);
    let launch = rig.launches.first().cloned();
    checks.check(
        "first launch: new, in the worktree, with the note",
        launch.as_ref().is_some_and(|l| {
            l.start == Start::New && l.cwd == record.cwd() && l.note.as_ref() == Some(&note)
        }),
        format!("{launch:?}"),
    );
    checks.says("first launch: the note reached the Agent", &first, &record);

    let place = rig.turn("where it runs", WHERE, true);
    checks.check(
        "where it runs: pwd is the worktree, HEAD its branch",
        place.reply.contains(&record.path) && place.reply.contains(&record.branch),
        place.reply.clone(),
    );
    checks.check(
        "git: the worktree is on its branch",
        read(
            Path::new(&record.path),
            &["rev-parse", "--abbrev-ref", "HEAD"],
        )
        .1 == record.branch,
        String::new(),
    );

    // 2. The process goes; the next message resumes the session, told again.
    let native = rig.chat().native_id.clone().expect("the session's id");
    rig.release();
    let resumed = rig.turn("after resume", NOTE_QUESTION, true);
    let launch = rig.launches.last().cloned();
    checks.check(
        "resume: the session resumed in the worktree, with the note",
        rig.launches.len() == 2
            && launch.as_ref().is_some_and(|l| {
                l.start == Start::Resume(native.clone())
                    && l.cwd == record.cwd()
                    && l.note.as_ref() == Some(&note)
            }),
        format!("{launch:?}"),
    );
    checks.says("resume: the note reached the Agent", &resumed, &record);

    // 3. A commit under the asking mode is asked for. Claude has no full access mode: the
    // request allowed, it goes; Codex's is declined, then made again under full access.
    let allow = provider == Provider::Claude;
    let asked = rig.turn("commit, asking", COMMIT, allow);
    checks.check(
        "commit, asking: an approval was requested",
        !asked.asked.is_empty(),
        format!("{:?}", asked.asked),
    );
    let tip = |branch: &str| read(&repo, &["log", "-1", "--format=%s", branch]).1;
    if provider == Provider::Claude {
        checks.check(
            "commit, allowed: on the worktree's branch",
            tip(&record.branch) == "add hello",
            tip(&record.branch),
        );
    } else {
        checks.check(
            "commit, declined: nothing committed",
            read(&repo, &["rev-parse", &record.branch]).1 == main_head,
            tip(&record.branch),
        );
        rig.set_permission(PermissionSelection::FullAccess);
        let full = rig.turn("commit, full access", COMMIT, false);
        checks.check(
            "commit, full access: nothing asked",
            full.asked.is_empty(),
            format!("{:?}", full.asked),
        );
        checks.check(
            "commit, full access: on the worktree's branch",
            tip(&record.branch) == "add hello",
            tip(&record.branch),
        );
    }
    checks.check(
        "commit: the main checkout's branch did not move",
        read(&repo, &["rev-parse", "HEAD"]).1 == main_head,
        String::new(),
    );

    // 4. Merged (as the user would), the Agent is told to delete its worktree.
    git(&repo, &["merge", "-q", "--ff-only", &record.branch]);
    let deleted = rig.turn("delete", "删除当前 worktree", true);
    checks.check(
        "delete: the worktree folder is gone",
        !Path::new(&record.path).exists(),
        String::new(),
    );
    let listed = read(&repo, &["worktree", "list", "--porcelain"]).1;
    checks.check(
        "delete: git no longer lists the worktree",
        !listed.contains(&record.path),
        listed,
    );
    checks.check(
        "delete: the merged branch is gone",
        !read(
            &repo,
            &[
                "show-ref",
                "--verify",
                &format!("refs/heads/{}", record.branch),
            ],
        )
        .0,
        String::new(),
    );
    checks.check(
        "delete: ran from the main repository",
        deleted
            .commands
            .iter()
            .chain(&deleted.asked)
            .any(|c| c.contains("worktree remove")),
        format!("{:?}", deleted.commands),
    );
    let status = read(&repo, &["status", "--porcelain"]).1;
    checks.check(
        "delete: the main checkout is untouched",
        status.is_empty() && read(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]).1 == main_branch,
        status,
    );

    // The next message finds the folder gone and launches nothing.
    let launched = rig.launches.len();
    let refused = rig.submit("Reply OK.");
    rig.step();
    checks.check(
        "after delete: the send is refused for its missing folder",
        matches!(&refused, R::Failure(failure) if failure.code == "project_unavailable"),
        format!("{refused:?}"),
    );
    checks.check(
        "after delete: nothing launched",
        rig.launches.len() == launched,
        String::new(),
    );
    drop(rig);
    checks.assert_all(provider);
}

/// How a job was launched, as the Host dispatched it.
#[derive(Clone, Debug)]
struct Launch {
    start: Start,
    cwd: PathBuf,
    note: Option<String>,
}

/// What one turn came to.
#[derive(Debug)]
struct Turn {
    reply: String,
    /// The approvals asked, as the conversation lists them (tool, then input).
    asked: Vec<String>,
    /// The commands the Agent ran, `[failed]` marking those that failed.
    commands: Vec<String>,
}

/// The Host and the Agents' workers, run as the app runs them; a desktop client `c` of it,
/// and the one conversation `id` it started, at `session`.
struct Rig {
    core: HostCore,
    c: ConnectionId,
    id: ConversationId,
    session: SessionAddress,
    /// How many requests `c` has made, which names the next.
    requests: u32,
    tx: Sender<Update>,
    rx: Receiver<Update>,
    workers: Vec<Worker>,
    launches: Vec<Launch>,
    answered: HashSet<crate::domain::ApprovalId>,
}

impl Rig {
    /// A desktop client of `core` starts the conversation with `create`.
    fn open(mut core: HostCore, create: O) -> Self {
        let c = connect(&mut core);
        let session = match request(&mut core, c, "create", create) {
            R::SessionOpened(opened) => opened.session,
            other => panic!("not opened: {other:?}"),
        };
        let id = ConversationId(core.agent_chat.sessions.len() - 1);
        let (tx, rx) = channel();
        Self {
            core,
            c,
            id,
            session,
            requests: 0,
            tx,
            rx,
            workers: Vec::new(),
            launches: Vec::new(),
            answered: HashSet::new(),
        }
    }

    /// `c`'s `operation`, as a request of its own: the reply.
    fn request(&mut self, name: &str, operation: O) -> R {
        self.requests += 1;
        let id = format!("{name}-{}", self.requests);
        request(&mut self.core, self.c, &id, operation)
    }

    /// Sends `text` to the conversation: the reply.
    fn submit(&mut self, text: &str) -> R {
        self.request(
            "send",
            O::SubmitInput {
                session: self.session.clone(),
                text: text.into(),
                attachments: Vec::new(),
                mode: SubmitMode::Send,
            },
        )
    }

    /// Chooses how the conversation's permission asks are decided, against the
    /// configuration read first.
    fn set_permission(&mut self, option: PermissionSelection) {
        let read = O::ReadSessionConfiguration(self.session.clone());
        let expected_revision = match self.request("configuration", read) {
            R::SessionConfiguration(configuration) => configuration.revision,
            other => panic!("not a configuration: {other:?}"),
        };
        let set = O::SetPermission {
            session: self.session.clone(),
            expected_revision,
            option,
        };
        let reply = self.request("permission", set);
        assert!(fixtures::acknowledged(&reply), "{reply:?}");
    }

    /// Answers `approval` once, allowing it or not, as a client does: its detail read to
    /// the end first, which reviews it.
    fn answer(&mut self, approval: &crate::domain::ApprovalId, allow: bool) -> R {
        let pending_id = self.core.pending_key(self.id.0, approval);
        let mut cursor = None;
        let review_token = loop {
            let read = O::ReadPendingDetail {
                session: self.session.clone(),
                pending_id: pending_id.clone(),
                cursor: cursor.take(),
                max_bytes: 16 * 1024,
            };
            let page = match self.request("detail", read) {
                R::PendingDetail(page) => *page,
                other => return other,
            };
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => break page.review_token,
            }
        };
        let respond = O::RespondChoice {
            session: self.session.clone(),
            pending_id,
            choice_id: if allow { "approve" } else { "reject" }.into(),
            review_token,
            feedback: None,
        };
        self.request("answer", respond)
    }

    fn chat(&self) -> &Conversation {
        self.core.agent_chat.get(self.id).unwrap()
    }

    /// Runs the Host's queued work: history reads, git, and the Agents' jobs.
    fn step(&mut self) {
        for job in self.core.take_agent_history_jobs() {
            let settings = &self.core.settings;
            let loaded = job.run(&settings.runtime_paths, &settings.runtime_cache);
            self.core.input(Input::AgentHistoryLoaded(loaded));
        }
        for job in self.core.take_worktree_jobs() {
            self.core.input(job.run());
        }
        for job in self.core.take_agent_chat_jobs() {
            let launch = Launch {
                start: job.start.clone(),
                cwd: job.cwd().to_owned(),
                note: job.instructions.clone(),
            };
            println!(
                "launch: {:?} in {} (note: {})",
                launch.start,
                launch.cwd.display(),
                launch.note.is_some()
            );
            self.launches.push(launch);
            let tx = self.tx.clone();
            self.workers.push(job.spawn(move |update| {
                let _ = tx.send(update);
            }));
        }
    }

    /// Takes the next worker update, if one comes soon.
    fn wait(&mut self) {
        match self.rx.recv_timeout(Duration::from_millis(250)) {
            Ok(Update::Event(event)) => self.core.input(Input::AgentEvent(event)),
            Ok(update) => self.core.input(Input::AgentUpdate(update)),
            Err(_) => {}
        }
    }

    /// Sends `text`; returns where the conversation stood before, for [`Self::finish`].
    fn send(&mut self, text: &str) -> (usize, usize) {
        let transcript = &self.chat().transcript;
        let before = (transcript.turns.len(), transcript.messages.len());
        let reply = self.submit(text);
        assert!(fixtures::acknowledged(&reply), "{reply:?}");
        before
    }

    /// Runs the Host until the turn sent ends, answering each approval with `allow`.
    fn finish(&mut self, label: &str, (turns, messages): (usize, usize), allow: bool) -> Turn {
        let mut asked = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(300);
        loop {
            self.step();
            let chat = self.chat();
            let pending: Vec<_> = chat
                .approvals
                .iter()
                .filter(|(approval, _)| !self.answered.contains(approval))
                .cloned()
                .collect();
            for (approval, content) in pending {
                let detail = self.chat().pending_details.get(&approval).cloned();
                println!(
                    "{label}: approval asked: {content}\n  detail: {detail:?}\n  allow: {allow}"
                );
                asked.push(content);
                self.answered.insert(approval.clone());
                let reply = self.answer(&approval, allow);
                assert!(fixtures::acknowledged(&reply), "{label}: {reply:?}");
            }
            let chat = self.chat();
            if !chat.busy && (chat.transcript.turns.len() > turns || chat.error.is_some()) {
                break;
            }
            assert!(Instant::now() < deadline, "{label}: timed out");
            self.wait();
        }
        let chat = self.chat();
        let transcript = &chat.transcript;
        let reply = transcript.messages[messages.min(transcript.messages.len())..]
            .iter()
            .filter(|m| m.role == Role::Assistant)
            .map(|m| m.text.clone())
            .collect::<Vec<_>>()
            .join("\n");
        let commands = transcript
            .activity
            .iter()
            .filter(|a| a.after >= messages)
            .flat_map(|a| &a.steps)
            .filter_map(|step| match step {
                Step::Command(c) if c.failed => Some(format!("[failed] {}", c.command)),
                Step::Command(c) => Some(c.command.clone()),
                _ => None,
            })
            .collect();
        let turn = Turn {
            reply,
            asked,
            commands,
        };
        println!(
            "{label}: error {:?}, permission {:?}\n  commands: {:?}\n  reply: {:?}",
            chat.error, chat.permission, turn.commands, turn.reply
        );
        turn
    }

    fn turn(&mut self, label: &str, text: &str, allow: bool) -> Turn {
        let before = self.send(text);
        self.finish(label, before, allow)
    }

    /// Lets the conversation's idle process go, and waits until it has ended.
    fn release(&mut self) {
        assert!(
            self.core.agent_chat.release(self.id),
            "no worker to release"
        );
        let deadline = Instant::now() + Duration::from_secs(60);
        while !self.chat().ended() {
            assert!(
                Instant::now() < deadline,
                "the released process never ended"
            );
            self.step();
            self.wait();
        }
        println!("released: the process ended");
    }
}

/// Hard facts checked along the way, all reported before any fails the test.
#[derive(Default)]
struct Checks(Vec<(String, bool, String)>);

impl Checks {
    fn check(&mut self, name: &str, ok: bool, detail: String) {
        let mark = if ok { "PASS" } else { "FAIL" };
        println!("CHECK {mark} {name}: {detail}");
        self.0.push((name.into(), ok, detail));
    }

    /// The reply names the worktree, its branch and the main repository.
    fn says(&mut self, name: &str, turn: &Turn, record: &crate::worktrees::Record) {
        let reply = &turn.reply;
        let ok = reply.contains(&record.path)
            && reply.contains(&record.branch)
            && reply.contains(&format!("MAIN: {}", record.main));
        self.check(name, ok, reply.clone());
    }

    fn assert_all(self, provider: Provider) {
        let failed: Vec<_> = self.0.iter().filter(|(_, ok, _)| !ok).collect();
        println!(
            "{provider:?}: {} of {} checks pass",
            self.0.len() - failed.len(),
            self.0.len()
        );
        assert!(failed.is_empty(), "{failed:#?}");
    }
}

/// Whether git succeeded in `dir`, and its output trimmed; without the user's configuration.
fn read(dir: &Path, args: &[&str]) -> (bool, String) {
    let output = std::process::Command::new("git")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (output.status.success(), text)
}
