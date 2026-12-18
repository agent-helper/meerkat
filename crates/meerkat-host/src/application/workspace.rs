//! The owner's management of what lives on the Host machine: Meerkat's git worktrees, the
//! Agents' plugins and project imports. Each change is checked
//! against the revision the client read, and is a job its requester reads by its request ID.

use super::failure;
use super::projection::{page_cursor, page_offset};
use super::sessions::{fingerprint, host_provider};
use crate::host_core::HostCore;
use crate::integrations::{Agent, AutoUpdate, Status};
use crate::worktrees::{RecordState, Removal, WorktreePending, git::RemoveError};
use meerkat_protocol::view::{
    ClientReplyPayload, IntegrationAction, IntegrationAutoUpdate, IntegrationJob,
    IntegrationOperation, IntegrationSnapshot, IntegrationState, IntegrationStatus,
    MAX_DESKTOP_PAGE_ITEMS, ManagementJobState, OperationFailure, ProjectImportCounts,
    ProjectImportJob, ProjectImportOutcome, Provider, SessionAddress, SessionWorktree,
    SessionWorktreeState, WorktreeAvailability, WorktreeJob, WorktreeJobKind, WorktreeOperation,
    WorktreeOwner, WorktreePage, WorktreeRecord, WorktreeRecordState,
};

fn operation_failure(code: &str, message: &str) -> OperationFailure {
    OperationFailure {
        code: code.into(),
        message: message.into(),
    }
}

/// The worktree check or removal a client asked for: its ID is that request's.
#[derive(Clone, Debug, PartialEq)]
pub struct WorktreeJobRecord {
    pub(crate) scope: String,
    pub(crate) id: String,
    /// The record removed; none for a check.
    pub(crate) worktree_id: Option<String>,
    /// A check's generation.
    pub(crate) generation: u64,
    /// What the removal came to, kept once it ended (a later check forgets the Host's).
    pub(crate) outcome: Option<Removal>,
}

/// The project import a client asked for, and what it came to once it ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportJobRecord {
    pub(crate) scope: String,
    pub(crate) id: String,
    pub(crate) sources: Vec<Provider>,
    pub(crate) outcomes: Option<Vec<crate::projects::ImportOutcome>>,
    pub(crate) persistence_error: Option<String>,
}

/// The plugin change a client asked for; `done` once it ended, with why it failed if so.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntegrationJobRecord {
    pub(crate) scope: String,
    pub(crate) id: String,
    pub(crate) agent: Agent,
    pub(crate) action: IntegrationAction,
    pub(crate) done: Option<Option<String>>,
}

fn removal_failure(error: &RemoveError) -> (ManagementJobState, OperationFailure) {
    match error {
        RemoveError::Busy => (
            ManagementJobState::Rejected,
            operation_failure("worktree_busy", "A session in this worktree is busy"),
        ),
        RemoveError::Dirty(message) => (
            ManagementJobState::Rejected,
            operation_failure("worktree_dirty", message),
        ),
        RemoveError::Unknown(message) => (
            ManagementJobState::Failed,
            operation_failure("worktree_unknown", message),
        ),
        RemoveError::Git(message) => (
            ManagementJobState::Failed,
            operation_failure("git_failed", message),
        ),
    }
}

impl HostCore {
    pub(super) fn worktrees_revision(&self) -> u64 {
        fingerprint((
            super::sessions::debug_hash(self.worktrees.records()),
            super::sessions::debug_hash(&self.worktree_present),
            super::sessions::debug_hash(&self.worktree_removals),
            self.worktree_checked == self.worktree_check_generation,
        ))
    }

    fn worktree_record(&self, record: &crate::worktrees::Record) -> WorktreeRecord {
        let availability = if self.worktree_checked != self.worktree_check_generation {
            WorktreeAvailability::Checking
        } else if self.worktree_present.contains(&record.id) {
            WorktreeAvailability::Available
        } else {
            WorktreeAvailability::Missing
        };
        WorktreeRecord {
            id: record.id.clone(),
            path: record.path.clone(),
            main: record.main.clone(),
            sub: record.sub.clone(),
            branch: record.branch.clone(),
            created_ms: record.created_ms,
            state: match record.state {
                RecordState::Creating => WorktreeRecordState::Creating,
                RecordState::Ready => WorktreeRecordState::Ready,
                RecordState::Removed => WorktreeRecordState::Removed,
            },
            availability,
            busy: self.worktree_busy(&record.id),
            owner: record.owner.as_ref().map(|owner| WorktreeOwner {
                provider: super::operations::protocol_provider(owner.provider),
                native_session_id: owner.session_id.clone(),
            }),
            error: match self.worktree_removals.get(&record.id) {
                Some(Removal::Failed(error)) => Some(removal_failure(error).1),
                _ => None,
            },
        }
    }

    pub(crate) fn worktree_operation(
        &mut self,
        scope: &str,
        id: String,
        operation: WorktreeOperation,
    ) -> ClientReplyPayload {
        match operation {
            WorktreeOperation::Read { cursor, limit } => {
                let revision = self.worktrees_revision();
                let offset = match page_offset(cursor.as_deref(), "w", revision) {
                    Ok(offset) => offset,
                    Err(reply) => return reply,
                };
                let all = self.worktrees.records();
                let end = all
                    .len()
                    .min(offset.saturating_add(limit.min(MAX_DESKTOP_PAGE_ITEMS) as usize));
                let records: Vec<_> = all
                    .get(offset..end)
                    .unwrap_or_default()
                    .iter()
                    .map(|record| self.worktree_record(record))
                    .collect();
                ClientReplyPayload::Worktrees(Box::new(WorktreePage {
                    identity: self.identity(),
                    revision,
                    next_cursor: (end < all.len() && !records.is_empty())
                        .then(|| page_cursor("w", revision, end)),
                    records,
                    error: self
                        .worktrees_error
                        .as_deref()
                        .map(|m| operation_failure("worktrees_unsaved", m)),
                }))
            }
            WorktreeOperation::ReadSession(session) => self.session_worktree(session),
            WorktreeOperation::Check => {
                self.check_worktrees();
                self.after_change(false);
                self.worktree_job = Some(WorktreeJobRecord {
                    scope: scope.to_owned(),
                    id,
                    worktree_id: None,
                    generation: self.worktree_check_generation,
                    outcome: None,
                });
                self.worktree_job_reply()
            }
            WorktreeOperation::Remove {
                worktree_id,
                expected_revision,
                force,
            } => {
                if expected_revision != self.worktrees_revision() {
                    return failure(
                        "revision_conflict",
                        "The worktrees changed since they were read",
                    );
                }
                if !self
                    .worktrees
                    .records()
                    .iter()
                    .any(|r| r.id == worktree_id && r.state != RecordState::Removed)
                {
                    return failure("not_found", "No such worktree");
                }
                // Recorded first: a busy refusal is decided within the command.
                self.worktree_job = Some(WorktreeJobRecord {
                    scope: scope.to_owned(),
                    id,
                    worktree_id: Some(worktree_id.clone()),
                    generation: 0,
                    outcome: None,
                });
                self.remove_worktree(worktree_id, force);
                self.after_change(true);
                self.worktree_job_reply()
            }
            WorktreeOperation::ReadJob { job_id } => match &self.worktree_job {
                Some(job) if job.scope == scope && job.id == job_id => self.worktree_job_reply(),
                _ => failure("not_found", "No such worktree job"),
            },
        }
    }

    fn worktree_job_reply(&self) -> ClientReplyPayload {
        let Some(job) = &self.worktree_job else {
            return failure("not_found", "No such worktree job");
        };
        let (kind, state, branch_kept, error, persistence_error) = match &job.worktree_id {
            None => (
                WorktreeJobKind::Check,
                if self.worktree_checked >= job.generation {
                    ManagementJobState::Succeeded
                } else {
                    ManagementJobState::Running
                },
                None,
                None,
                None,
            ),
            Some(record) => {
                let removal = job
                    .outcome
                    .as_ref()
                    .or_else(|| self.worktree_removals.get(record));
                match removal {
                    None | Some(Removal::Running) => (
                        WorktreeJobKind::Remove,
                        ManagementJobState::Running,
                        None,
                        None,
                        None,
                    ),
                    Some(Removal::Done { branch_kept }) => (
                        WorktreeJobKind::Remove,
                        ManagementJobState::Succeeded,
                        Some(*branch_kept),
                        None,
                        self.worktrees_error
                            .as_deref()
                            .map(|m| operation_failure("worktrees_unsaved", m)),
                    ),
                    Some(Removal::Failed(error)) => {
                        let (state, error) = removal_failure(error);
                        (WorktreeJobKind::Remove, state, None, Some(error), None)
                    }
                }
            }
        };
        ClientReplyPayload::WorktreeJob(Box::new(WorktreeJob {
            identity: self.identity(),
            id: job.id.clone(),
            revision: self.worktrees_revision(),
            kind,
            state,
            worktree_id: job.worktree_id.clone(),
            branch_kept,
            error,
            persistence_error,
        }))
    }

    pub(super) fn session_worktree(&self, session: SessionAddress) -> ClientReplyPayload {
        let (pending, cwd) = match self.conversation_index(&session) {
            Some(index) => {
                let chat = &self.agent_chat.sessions[index];
                (chat.worktree_pending.clone(), chat.session.cwd.clone())
            }
            None => match self.summary_of(&session) {
                Some(summary) => (None, summary.cwd),
                None => return failure("not_found", "No such session on this Host"),
            },
        };
        let mut worktree = SessionWorktree {
            identity: self.identity(),
            session,
            revision: 0,
            state: SessionWorktreeState::NotUsed,
            record_id: None,
            path: None,
            branch: None,
            error: None,
        };
        match pending {
            Some(WorktreePending::Creating) => worktree.state = SessionWorktreeState::Creating,
            Some(WorktreePending::Failed(message)) => {
                worktree.state = SessionWorktreeState::Failed;
                worktree.error = Some(operation_failure("worktree_failed", &message));
            }
            None => {
                if let Some(record) = self
                    .worktrees
                    .find(&cwd)
                    .filter(|r| r.state != RecordState::Removed)
                {
                    worktree.state = SessionWorktreeState::Ready;
                    worktree.record_id = Some(record.id.clone());
                    worktree.path = Some(record.path.clone());
                    worktree.branch = Some(record.branch.clone());
                }
            }
        }
        worktree.revision = fingerprint((
            format!("{:?}", worktree.state),
            worktree.record_id.clone(),
            worktree.error.as_ref().map(|e| e.message.clone()),
        ));
        ClientReplyPayload::SessionWorktree(Box::new(worktree))
    }

    pub(super) fn integration_status(&self, provider: Provider) -> IntegrationStatus {
        let agent = Agent::of(host_provider(provider));
        let index = agent.index();
        let supported = self.integrations_supported[index];
        let busy = self.integration_busy[index];
        let (state, trusted, error) = match &self.integrations[index] {
            _ if !supported => (
                IntegrationState::Unavailable,
                None,
                Some(operation_failure(
                    "integration_unsupported",
                    "This Host cannot install that Agent's plugin",
                )),
            ),
            None => (IntegrationState::Unknown(0), None, None),
            Some(Status::Missing | Status::Disabled) => (IntegrationState::Missing, None, None),
            Some(Status::Installed { trusted }) => (IntegrationState::Installed, *trusted, None),
            Some(Status::Outdated) => (IntegrationState::Outdated, None, None),
            Some(Status::Unavailable(message)) => (
                IntegrationState::Unavailable,
                None,
                Some(operation_failure("integration_unavailable", message)),
            ),
        };
        IntegrationStatus {
            provider,
            supported,
            revision: fingerprint((
                super::sessions::debug_hash(&self.integrations[index]),
                supported,
                busy,
                self.integration_errors[index].clone(),
                &self.integration_updates[index],
            )),
            state,
            trusted,
            busy,
            error,
            disabled: matches!(self.integrations[index], Some(Status::Disabled)),
            last_hook_unix: self.hook_health[index].received,
            recent_hooks: self.hook_health[index].recent.clone(),
            can_test_forwarder: cfg!(windows) && supported,
            hook_forwarder: self.hook_health[index].forwarder.to_owned(),
            auto_update: self.integration_updates[index].as_ref().map(auto_update),
        }
    }

    // Health updates refresh subscribers without invalidating an install/remove action.
    pub(super) fn integrations_revision(&self) -> u64 {
        fingerprint((
            Agent::ALL.map(|a| {
                self.integration_status(super::operations::protocol_provider(a.provider()))
                    .revision
            }),
            &self.hook_health,
        ))
    }

    pub(crate) fn integration_operation(
        &mut self,
        scope: &str,
        id: String,
        operation: IntegrationOperation,
    ) -> ClientReplyPayload {
        match operation {
            IntegrationOperation::Read => {
                let statuses: Vec<_> = Agent::ALL
                    .into_iter()
                    .map(|a| {
                        self.integration_status(super::operations::protocol_provider(a.provider()))
                    })
                    .collect();
                ClientReplyPayload::Integrations(Box::new(IntegrationSnapshot {
                    identity: self.identity(),
                    revision: self.integrations_revision(),
                    statuses,
                }))
            }
            IntegrationOperation::Change {
                provider,
                expected_revision,
                action,
            } => {
                let status = self.integration_status(provider);
                if status.revision != expected_revision {
                    return failure(
                        "revision_conflict",
                        "The plugin's state changed since it was read",
                    );
                }
                let agent = Agent::of(host_provider(provider));
                if !status.supported {
                    return failure(
                        "integration_unsupported",
                        "This Host cannot install that Agent's plugin",
                    );
                };
                if agent == Agent::Antigravity && action == IntegrationAction::Trust {
                    return failure(
                        "integration_unsupported",
                        "Antigravity does not use Codex trust",
                    );
                }
                let forwarder = matches!(
                    action,
                    IntegrationAction::TestForwarder | IntegrationAction::RepairForwarder
                );
                if forwarder && !status.can_test_forwarder {
                    return failure(
                        "integration_unsupported",
                        "This Host has no Windows forwarder",
                    );
                }
                if status.busy
                    || self
                        .integration_job
                        .as_ref()
                        .is_some_and(|job| job.done.is_none())
                {
                    return failure("integration_busy", "The plugin is being changed already");
                }
                if !forwarder
                    && self.integration_runtime(agent).is_none()
                    && !(agent == Agent::Antigravity && action == IntegrationAction::Remove)
                {
                    return failure(
                        "runtime_not_found",
                        "The Agent's executable has not been found yet",
                    );
                }
                self.integration_job = Some(IntegrationJobRecord {
                    scope: scope.to_owned(),
                    id,
                    agent,
                    action,
                    done: None,
                });
                self.queue_integration(
                    agent,
                    match action {
                        IntegrationAction::Install => crate::integrations::Task::Install,
                        IntegrationAction::Trust => crate::integrations::Task::Trust,
                        IntegrationAction::Remove => crate::integrations::Task::Remove,
                        IntegrationAction::TestForwarder => {
                            crate::integrations::Task::TestForwarder
                        }
                        IntegrationAction::RepairForwarder => {
                            crate::integrations::Task::RepairForwarder
                        }
                    },
                );
                self.after_change(false);
                self.integration_job_reply()
            }
            IntegrationOperation::ReadJob { job_id } => match &self.integration_job {
                Some(job) if job.scope == scope && job.id == job_id => self.integration_job_reply(),
                _ => failure("not_found", "No such plugin job"),
            },
        }
    }

    fn integration_job_reply(&self) -> ClientReplyPayload {
        let Some(job) = &self.integration_job else {
            return failure("not_found", "No such plugin job");
        };
        let provider = super::operations::protocol_provider(job.agent.provider());
        let status = self.integration_status(provider);
        let (state, error) = match &job.done {
            None => (ManagementJobState::Running, None),
            Some(None) => (ManagementJobState::Succeeded, None),
            Some(Some(message)) => (
                ManagementJobState::Failed,
                Some(operation_failure("integration_failed", message)),
            ),
        };
        ClientReplyPayload::IntegrationJob(Box::new(IntegrationJob {
            identity: self.identity(),
            id: job.id.clone(),
            revision: status.revision,
            provider,
            action: job.action,
            result: (state != ManagementJobState::Running).then_some(status),
            state,
            error,
        }))
    }

    /// Imports the projects the Agents already know, against
    /// the project list the client read; one import runs at a time.
    pub(crate) fn import_projects(
        &mut self,
        scope: &str,
        id: String,
        sources: Vec<Provider>,
        expected_revision: u64,
    ) -> ClientReplyPayload {
        if expected_revision != self.projects_revision() {
            return failure(
                "revision_conflict",
                "The projects changed since they were read",
            );
        }
        if self.project_import_running() {
            return failure("import_running", "An import runs already");
        }
        self.import_job = Some(ImportJobRecord {
            scope: scope.to_owned(),
            id,
            sources: sources.clone(),
            outcomes: None,
            persistence_error: None,
        });
        self.request_project_import(
            sources
                .into_iter()
                .map(|p| match p {
                    Provider::Claude => crate::projects::ProjectSource::Claude,
                    Provider::Codex => crate::projects::ProjectSource::Codex,
                    Provider::Antigravity => crate::projects::ProjectSource::Antigravity,
                })
                .collect(),
        );
        self.after_change(true);
        self.import_job_reply()
    }

    pub(crate) fn read_import(&self, scope: &str, job_id: &str) -> ClientReplyPayload {
        match &self.import_job {
            Some(job) if job.scope == scope && job.id == job_id => self.import_job_reply(),
            _ => failure("not_found", "No such import"),
        }
    }

    fn import_job_reply(&self) -> ClientReplyPayload {
        let Some(job) = &self.import_job else {
            return failure("not_found", "No such import");
        };
        let outcomes: Vec<ProjectImportOutcome> = job
            .outcomes
            .iter()
            .flatten()
            .map(|outcome| ProjectImportOutcome {
                provider: match outcome.source {
                    crate::projects::ProjectSource::Claude => Provider::Claude,
                    crate::projects::ProjectSource::Codex => Provider::Codex,
                    crate::projects::ProjectSource::Antigravity => Provider::Antigravity,
                },
                result: match &outcome.result {
                    Ok(counts) => Ok(ProjectImportCounts {
                        added: counts.added as u64,
                        already_listed: counts.already_listed as u64,
                        unavailable: counts.unavailable as u64,
                    }),
                    Err(message) => Err(operation_failure("import_source_failed", message)),
                },
            })
            .collect();
        let (state, error) = match &job.outcomes {
            None => (ManagementJobState::Running, None),
            Some(_) if outcomes.iter().all(|o| o.result.is_ok()) => {
                (ManagementJobState::Succeeded, None)
            }
            Some(_) => (
                ManagementJobState::Failed,
                Some(operation_failure(
                    "import_failed",
                    "A source could not be imported",
                )),
            ),
        };
        ClientReplyPayload::ProjectImport(Box::new(ProjectImportJob {
            identity: self.identity(),
            id: job.id.clone(),
            revision: self.projects_revision(),
            state,
            sources: job.sources.clone(),
            outcomes,
            error,
            persistence_error: job
                .persistence_error
                .as_deref()
                .map(|m| operation_failure("projects_unsaved", m)),
        }))
    }
}

/// What the Host's own change of a plugin came to, as a client reads it.
fn auto_update(own: &AutoUpdate) -> IntegrationAutoUpdate {
    match own {
        AutoUpdate::Updated => IntegrationAutoUpdate::Updated {
            version: crate::integrations::CLAUDE_VERSION.into(),
        },
        AutoUpdate::StillOutdated => IntegrationAutoUpdate::StillOutdated,
        AutoUpdate::Failed(message) => {
            IntegrationAutoUpdate::Failed(operation_failure("integration_update_failed", message))
        }
        AutoUpdate::ForwarderFailed(message) => {
            IntegrationAutoUpdate::Failed(operation_failure("forwarder_update_failed", message))
        }
    }
}
