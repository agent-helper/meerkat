//! Running a new conversation in a git worktree of its project: the user's choice before the
//! first message, that message parked while git creates the worktree off the Host's thread,
//! then sent there as it would have gone.

use super::{HostCore, Input, LoginEnvStatus};
use crate::agent_chat::{ChatError, ConversationId, Prompt};
use crate::language::Locale;
use crate::worktrees::{
    Record, RecordState, Removal, WorktreePending,
    git::{CreateError, Git, RemoveError, Removed},
    project_repo,
};
use std::path::Path;

/// How many worktrees a first message tries, each under a new id, while git says the branch
/// name is taken.
const TRIES: u8 = 5;

/// A first message that waits for its conversation's worktree, as it came: a client's,
/// under the id its receipt is reported under. The conversation shows why it did not go.
#[derive(Clone, Debug)]
pub(crate) struct Parked {
    pub id: Option<String>,
    pub prompt: Prompt,
}

/// A first message parked, and the record of the worktree it waits for.
pub(super) struct Waiting {
    record: String,
    parked: Parked,
    tries: u8,
}

/// Git's work on Meerkat's worktrees, run off the Host's thread (see
/// [`HostCore::take_worktree_jobs`]); it reports back as an [`Input`].
#[derive(Clone, Debug)]
pub(crate) enum WorktreeJob {
    /// Creates `record`'s worktree, which `conversation`'s first message waits for.
    Create {
        conversation: ConversationId,
        record: Record,
    },
    /// Removes `record`'s worktree, `--force` when `force`.
    Remove { record: Record, force: bool },
    /// Looks which of `records`' folders exist, for the check of this generation.
    Check {
        generation: u64,
        records: Vec<Record>,
    },
}

impl WorktreeJob {
    /// Runs it with the git of the login environment.
    pub(crate) fn run(self) -> Input {
        self.run_with(crate::worktrees::git::locate())
    }
    /// Runs it with `git`, else fails with why there is none.
    pub(crate) fn run_with(self, git: Result<Git, String>) -> Input {
        match self {
            Self::Create {
                conversation,
                record,
            } => {
                let created = git
                    .map_err(CreateError::Git)
                    .and_then(|git| git.create(&record));
                Input::WorktreeCreated(conversation, record.id, created)
            }
            Self::Remove { record, force } => {
                let removed = git
                    .map_err(RemoveError::Git)
                    .and_then(|git| git.remove(&record, force));
                Input::WorktreeRemoved(record.id, removed)
            }
            Self::Check {
                generation,
                records,
            } => Input::WorktreesChecked(generation, crate::worktrees::present(&records)),
        }
    }
}

impl HostCore {
    /// What an Agent launched in `cwd` is told: the note of the Meerkat worktree it is in,
    /// when that worktree is not removed and its folder is there.
    pub(super) fn worktree_note(&self, cwd: &Path) -> Option<String> {
        let record = self
            .worktrees
            .find(&cwd.to_string_lossy())
            .filter(|record| record.state != RecordState::Removed)?;
        cwd.is_dir().then(|| crate::worktrees::note(record))
    }

    /// Records the session of a worktree's first conversation once the Agent names it: the
    /// record then knows who owns it. A record that has an owner keeps it.
    pub(super) fn note_worktree_owners(&mut self) {
        let named: Vec<(String, crate::worktrees::Owner)> = self
            .agent_chat
            .sessions
            .iter()
            .filter_map(|chat| {
                let session_id = chat.native_id.clone()?;
                let record = self.worktrees.find(&chat.session.cwd)?;
                record.owner.is_none().then(|| {
                    (
                        record.id.clone(),
                        crate::worktrees::Owner {
                            provider: chat.provider,
                            session_id,
                        },
                    )
                })
            })
            .collect();
        if named.is_empty() {
            return;
        }
        self.change_worktrees(|worktrees| {
            let mut changed = false;
            for (id, owner) in named {
                if let Some(record) = worktrees.get_mut(&id).filter(|r| r.owner.is_none()) {
                    record.owner = Some(owner);
                    changed = true;
                }
            }
            changed
        });
    }

    /// Parks `parked`, `conversation`'s first message, when the user chose to run it in a new
    /// worktree that is not there yet, and queues its creation: `None`, and the message goes
    /// once the worktree exists ([`Input::WorktreeCreated`]). Otherwise `Some(parked)`, for
    /// the caller to send as it would have: no worktree was chosen, the conversation has
    /// started, or its folder is in its worktree already (created for a first message that
    /// then did not go). A message that cannot be parked does not go either (`None`): the
    /// conversation shows why. It never runs in the project folder instead. While one waits,
    /// its caller (`send_turn`) refuses another message as busy.
    pub(crate) fn begin_worktree(
        &mut self,
        conversation: ConversationId,
        parked: Parked,
    ) -> Option<Parked> {
        let Some(chat) = self.agent_chat.get(conversation) else {
            return Some(parked);
        };
        if !chat.worktree_choice || chat.started {
            return Some(parked);
        }
        let cwd = chat.session.cwd.clone();
        if self.worktrees.find(&cwd).is_some() {
            return Some(parked);
        }
        if project_repo(&cwd).is_none() {
            // Its folder left the repository since: there is nothing to choose any more.
            let error = ChatError::Agent(self.not_a_repository());
            if let Some(chat) = self.agent_chat.get_mut(conversation) {
                chat.worktree_choice = false;
                chat.error = Some(error);
            }
            return None;
        }
        match self.queue_worktree(conversation, &cwd, None) {
            Ok(record) => {
                if let Some(chat) = self.agent_chat.get_mut(conversation) {
                    chat.worktree_pending = Some(WorktreePending::Creating);
                    chat.error = None;
                }
                let waiting = Waiting {
                    record,
                    parked,
                    tries: 1,
                };
                self.worktree_waiting.insert(conversation, waiting);
            }
            Err(error) => {
                if let Some(chat) = self.agent_chat.get_mut(conversation) {
                    chat.error = Some(ChatError::Agent(error));
                }
            }
        }
        None
    }

    /// A client's `Worktrees(Check)`: starts a new check of which folders exist, and forgets
    /// the results of earlier removals.
    pub(crate) fn check_worktrees(&mut self) {
        self.worktree_check_generation = self.worktree_check_generation.wrapping_add(1);
        let kept = self
            .worktree_removals
            .iter()
            .filter(|(_, removal)| **removal == Removal::Running)
            .map(|(id, removal)| (id.clone(), removal.clone()))
            .collect();
        self.worktree_removals = std::sync::Arc::new(kept);
        self.worktree_jobs.push(WorktreeJob::Check {
            generation: self.worktree_check_generation,
            records: self.worktrees.records().to_vec(),
        });
    }

    /// A client's `Worktrees(Remove)`, with `git worktree remove` (`--force` when `force`).
    /// A conversation in the worktree that is busy, waits for an approval or has a turn
    /// running (also in another process) keeps it: the removal fails as `Busy` and nothing
    /// is queued. Otherwise the conversations' workers let their processes go, and git
    /// removes it off this thread.
    pub(crate) fn remove_worktree(&mut self, id: String, force: bool) {
        let Some(record) = self
            .worktrees
            .records()
            .iter()
            .find(|r| r.id == id && r.state != RecordState::Removed)
            .cloned()
        else {
            return;
        };
        if self.worktree_removals.get(&id) == Some(&Removal::Running) {
            return;
        }
        if self.worktree_busy(&id) {
            return self.set_removal(id, Removal::Failed(RemoveError::Busy));
        }
        for index in self.worktree_conversations(&id) {
            self.agent_chat.release(ConversationId(index));
        }
        self.worktree_jobs
            .push(WorktreeJob::Remove { record, force });
        self.set_removal(id, Removal::Running);
    }

    /// The conversations that run in the worktree of record `id`.
    fn worktree_conversations(&self, id: &str) -> Vec<usize> {
        self.agent_chat
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, chat)| {
                self.worktrees
                    .find(&chat.session.cwd)
                    .is_some_and(|found| found.id == id)
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// Whether the worktree of record `id` must stay: a conversation in it is busy, waits
    /// for an approval or has a turn running, or the worktree is still being created (its
    /// first message waits for it, and creating and removing would race).
    pub(crate) fn worktree_busy(&self, id: &str) -> bool {
        let facts = self.facts();
        let busy = self.worktree_conversations(id).into_iter().any(|index| {
            let chat = &self.agent_chat.sessions[index];
            chat.busy || !chat.approvals.is_empty() || facts.turn_running(index)
        });
        busy || self.worktree_waiting.values().any(|w| w.record == id)
    }

    pub(super) fn set_removal(&mut self, id: String, removal: Removal) {
        // A client's removal keeps what it came to, even once a later check forgets it.
        if removal != Removal::Running
            && let Some(job) = self.worktree_job.as_mut()
            && job.worktree_id.as_deref() == Some(id.as_str())
            && job.outcome.is_none()
        {
            job.outcome = Some(removal.clone());
        }
        std::sync::Arc::make_mut(&mut self.worktree_removals).insert(id, removal);
    }

    /// [`Input::WorktreeRemoved`]: git removed record `record`'s worktree, or not. Removed,
    /// a record nobody owns is forgotten; one a session owns stays as `Removed`, so the
    /// session keeps its project. Not removed, the record stays and the page says why.
    pub(super) fn worktree_removed(
        &mut self,
        record: String,
        removed: Result<Removed, RemoveError>,
    ) {
        match removed {
            Ok(Removed { branch_kept }) => {
                self.change_worktrees(|worktrees| match worktrees.get_mut(&record) {
                    Some(r) if r.owner.is_none() => worktrees.forget(&record),
                    Some(r) => {
                        r.state = RecordState::Removed;
                        true
                    }
                    None => false,
                });
                if self.worktree_present.contains(&record) {
                    let mut present = (*self.worktree_present).clone();
                    present.remove(&record);
                    self.worktree_present = std::sync::Arc::new(present);
                }
                self.set_removal(record, Removal::Done { branch_kept });
            }
            Err(error) => self.set_removal(record, Removal::Failed(error)),
        }
    }

    /// The worktree jobs to run: checks at once, since they run no git; creations and
    /// removals once the login environment (which finds git) is known.
    pub(crate) fn take_worktree_jobs(&mut self) -> Vec<WorktreeJob> {
        let jobs = std::mem::take(&mut self.worktree_jobs);
        if self.login_env != LoginEnvStatus::Pending {
            return jobs;
        }
        let (checks, git) = jobs
            .into_iter()
            .partition(|job| matches!(job, WorktreeJob::Check { .. }));
        self.worktree_jobs = git;
        checks
    }

    /// [`Input::WorktreeCreated`]: the worktree of record `record` was created, or not, for
    /// `conversation`'s first message. Created, it is ready and listed as there (no check
    /// needed), the conversation moves into it and the message goes. A branch name taken
    /// tries another id; any other failure forgets the record, and the message does not go.
    /// A conversation left meanwhile sends nothing: the worktree it got stays, unused.
    pub(super) fn worktree_created(
        &mut self,
        conversation: ConversationId,
        record: String,
        created: Result<(), CreateError>,
    ) {
        let waits = self
            .worktree_waiting
            .get(&conversation)
            .is_some_and(|waiting| waiting.record == record);
        let dropped = self
            .agent_chat
            .get(conversation)
            .is_none_or(|chat| chat.dropped);
        let waiting = waits
            .then(|| self.worktree_waiting.remove(&conversation))
            .flatten();
        if dropped && let Some(chat) = self.agent_chat.get_mut(conversation) {
            chat.worktree_pending = None;
        }
        let waiting = waiting.filter(|_| !dropped);
        match (created, waiting) {
            (Ok(()), waiting) => {
                self.change_worktrees(|worktrees| match worktrees.get_mut(&record) {
                    Some(r) if r.state == RecordState::Creating => {
                        r.state = RecordState::Ready;
                        true
                    }
                    _ => false,
                });
                let records = self.worktrees.records();
                let ready = records
                    .iter()
                    .any(|r| r.id == record && r.state == RecordState::Ready);
                if ready && !self.worktree_present.contains(&record) {
                    let mut present = (*self.worktree_present).clone();
                    present.insert(record.clone());
                    self.worktree_present = std::sync::Arc::new(present);
                }
                if let Some(waiting) = waiting {
                    self.send_in_worktree(conversation, &record, waiting);
                }
            }
            (Err(CreateError::Taken), Some(waiting)) if waiting.tries < TRIES => {
                self.retry_worktree(conversation, &record, waiting);
            }
            (Err(error), waiting) => {
                let text = match error {
                    CreateError::Git(text) => text,
                    CreateError::Taken => {
                        let branch = self.worktrees.records().iter().find(|r| r.id == record);
                        let branch = branch.map_or("", |r| r.branch.as_str());
                        format!("a branch named '{branch}' already exists")
                    }
                };
                self.worktree_failed(conversation, &record, waiting, text);
            }
        }
    }

    /// Moves `conversation` into its worktree, just created, and sends its first message
    /// there, as it would have gone.
    fn send_in_worktree(&mut self, conversation: ConversationId, record: &str, waiting: Waiting) {
        let cwd = self.worktrees.records().iter().find(|r| r.id == record);
        let Some(cwd) = cwd.map(Record::cwd) else {
            let gone = "its record is gone".to_owned();
            return self.worktree_failed(conversation, record, Some(waiting), gone);
        };
        let Some(chat) = self.agent_chat.get_mut(conversation) else {
            return;
        };
        chat.worktree_pending = None;
        chat.session.cwd = cwd.to_string_lossy().into_owned();
        let Parked { id, prompt } = waiting.parked;
        if let Err(reason) = self.send_turn(conversation.0, id, prompt) {
            let chat = &mut self.agent_chat.sessions[conversation.0];
            // Why the send itself said it did not go, else why it was not tried.
            if chat.error.is_none() {
                chat.error = Some(super::control::refusal_error(chat, reason));
            }
        }
    }

    /// Git said the branch of record `old` is taken: another worktree, under a new id, takes
    /// its place.
    fn retry_worktree(&mut self, conversation: ConversationId, old: &str, mut waiting: Waiting) {
        let cwd = self.agent_chat.get(conversation);
        let cwd = cwd.map_or(String::new(), |chat| chat.session.cwd.clone());
        match self.queue_worktree(conversation, &cwd, Some(old)) {
            Ok(record) => {
                waiting.record = record;
                waiting.tries += 1;
                self.worktree_waiting.insert(conversation, waiting);
            }
            Err(error) => self.worktree_failed(conversation, old, Some(waiting), error),
        }
    }

    /// Creating record `record`'s worktree failed for `text` (git's own words): the record
    /// is forgotten, and the first message that waited for it does not go. The conversation
    /// says why and keeps the choice, for the user to send again or run it locally; the
    /// phone's message fails as `worktree_failed`.
    fn worktree_failed(
        &mut self,
        conversation: ConversationId,
        record: &str,
        waiting: Option<Waiting>,
        text: String,
    ) {
        self.change_worktrees(|worktrees| worktrees.forget(record));
        let Some(waiting) = waiting else {
            return;
        };
        let message = match self.locale {
            Locale::English => format!("Could not create the worktree: {text}"),
            Locale::Chinese => format!("无法创建 worktree：{text}"),
        };
        if let Some(id) = &waiting.parked.id {
            self.fail_receipt(conversation.0, id, "worktree_failed", text.clone());
        }
        if let Some(chat) = self.agent_chat.get_mut(conversation) {
            chat.worktree_pending = Some(WorktreePending::Failed(text));
            chat.error = Some(ChatError::Agent(message));
        }
    }

    /// Plans a worktree of the repository `cwd` is in, records it as being created (in
    /// place of record `replacing`, whose id it does not take) and queues its creation for
    /// `conversation`: the new record's id. Err: why not, to show. A worktree the records
    /// cannot keep is not created: its session would be lost to its project.
    fn queue_worktree(
        &mut self,
        conversation: ConversationId,
        cwd: &str,
        replacing: Option<&str>,
    ) -> Result<String, String> {
        let root = &self.worktree_root;
        let plan = project_repo(cwd).and_then(|_| {
            self.worktrees.plan(
                root,
                Path::new(cwd),
                super::control::unix_ms(std::time::SystemTime::now()),
            )
        });
        let Some(record) = plan else {
            return Err(self.not_a_repository());
        };
        self.change_worktrees(|worktrees| {
            if let Some(old) = replacing {
                worktrees.forget(old);
            }
            worktrees.insert(record.clone());
            true
        });
        if let Some(error) = self.worktrees_error.clone() {
            self.change_worktrees(|worktrees| worktrees.forget(&record.id));
            return Err(error);
        }
        let id = record.id.clone();
        let job = WorktreeJob::Create {
            conversation,
            record,
        };
        self.worktree_jobs.push(job);
        Ok(id)
    }

    fn not_a_repository(&self) -> String {
        let text = self.locale.text(
            "This project is not in a git repository.",
            "这个项目不在 git 仓库里。",
        );
        text.to_owned()
    }
}
