use super::{DeviceRole, MAX_DESKTOP_PAGE_ITEMS, ProtocolError, SessionAddress, validate_text};
use crate::v1 as pb;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorktreeOperation {
    Read {
        cursor: Option<String>,
        limit: u32,
    },
    ReadSession(SessionAddress),
    Check,
    Remove {
        worktree_id: String,
        expected_revision: u64,
        force: bool,
    },
    ReadJob {
        job_id: String,
    },
}
impl WorktreeOperation {
    pub fn required_role(&self) -> DeviceRole {
        match self {
            Self::Read { .. } | Self::ReadSession(_) => DeviceRole::Controller,
            _ => DeviceRole::Owner,
        }
    }
    pub fn requires_epoch(&self) -> bool {
        matches!(self, Self::Check | Self::Remove { .. })
    }
}
impl TryFrom<pb::DesktopWorktreeRequest> for WorktreeOperation {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopWorktreeRequest) -> Result<Self, Self::Error> {
        use pb::desktop_worktree_request::Operation;
        Ok(
            match v
                .operation
                .ok_or(ProtocolError::InvalidField("worktree_operation"))?
            {
                Operation::Read(read) => {
                    if !(1..=MAX_DESKTOP_PAGE_ITEMS).contains(&read.limit) {
                        return Err(ProtocolError::InvalidField("page_limit"));
                    }
                    if let Some(cursor) = &read.cursor {
                        validate_text(cursor, "cursor", 4096)?;
                    }
                    Self::Read {
                        cursor: read.cursor,
                        limit: read.limit,
                    }
                }
                Operation::ReadSession(read) => Self::ReadSession(
                    read.session
                        .ok_or(ProtocolError::InvalidField("session"))?
                        .try_into()?,
                ),
                Operation::Check(_) => Self::Check,
                Operation::Remove(remove) => {
                    validate_text(&remove.worktree_id, "worktree_id", 256)?;
                    Self::Remove {
                        worktree_id: remove.worktree_id,
                        expected_revision: remove.expected_revision,
                        force: remove.force,
                    }
                }
                Operation::ReadJob(read) => {
                    validate_text(&read.job_id, "job_id", 256)?;
                    Self::ReadJob {
                        job_id: read.job_id,
                    }
                }
            },
        )
    }
}
impl From<WorktreeOperation> for pb::DesktopWorktreeRequest {
    fn from(v: WorktreeOperation) -> Self {
        use pb::desktop_worktree_request::Operation;
        Self {
            operation: Some(match v {
                WorktreeOperation::Read { cursor, limit } => {
                    Operation::Read(pb::DesktopReadWorktrees { cursor, limit })
                }
                WorktreeOperation::ReadSession(session) => {
                    Operation::ReadSession(pb::DesktopReadSessionWorktree {
                        session: Some(session.into()),
                    })
                }
                WorktreeOperation::Check => Operation::Check(pb::DesktopCheckWorktrees {}),
                WorktreeOperation::Remove {
                    worktree_id,
                    expected_revision,
                    force,
                } => Operation::Remove(pb::DesktopRemoveWorktree {
                    worktree_id,
                    expected_revision,
                    force,
                }),
                WorktreeOperation::ReadJob { job_id } => {
                    Operation::ReadJob(pb::DesktopReadWorktreeJob { job_id })
                }
            }),
        }
    }
}
