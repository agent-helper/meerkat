use super::super::{
    HostIdentity, MAX_DESKTOP_PAGE_ITEMS, OperationFailure, ProtocolError, Provider,
    SessionAddress, validate_text,
};
use crate::v1 as pb;

display_enum!(
    WorktreeAvailability,
    pb::ProjectAvailability,
    [Checking, Available, Missing, Inaccessible]
);

display_enum!(
    WorktreeRecordState,
    pb::DesktopWorktreeRecordState,
    [Creating, Ready, Removed]
);
display_enum!(
    SessionWorktreeState,
    pb::DesktopSessionWorktreeState,
    [Creating, Ready, Failed, NotUsed]
);
display_enum!(WorktreeJobKind, pb::DesktopWorktreeJobKind, [Check, Remove]);
display_enum!(
    ManagementJobState,
    pb::DesktopManagementJobState,
    [Queued, Running, Succeeded, Rejected, Failed]
);

fn identity(v: Option<pb::HostIdentity>) -> Result<HostIdentity, ProtocolError> {
    v.ok_or(ProtocolError::InvalidField("identity"))?.try_into()
}
fn optional_text(
    v: &Option<String>,
    field: &'static str,
    limit: usize,
) -> Result<(), ProtocolError> {
    if let Some(text) = v {
        validate_text(text, field, limit)?;
    }
    Ok(())
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeOwner {
    pub provider: Provider,
    pub native_session_id: String,
}
impl TryFrom<pb::DesktopWorktreeOwner> for WorktreeOwner {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopWorktreeOwner) -> Result<Self, Self::Error> {
        validate_text(&v.native_session_id, "native_session_id", 256)?;
        Ok(Self {
            provider: v.provider.try_into()?,
            native_session_id: v.native_session_id,
        })
    }
}
impl From<WorktreeOwner> for pb::DesktopWorktreeOwner {
    fn from(v: WorktreeOwner) -> Self {
        Self {
            provider: pb::Provider::from(v.provider) as i32,
            native_session_id: v.native_session_id,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeRecord {
    pub id: String,
    pub path: String,
    pub main: String,
    pub sub: String,
    pub branch: String,
    pub created_ms: u64,
    pub state: WorktreeRecordState,
    pub availability: WorktreeAvailability,
    pub busy: bool,
    pub owner: Option<WorktreeOwner>,
    pub error: Option<OperationFailure>,
}
impl TryFrom<pb::DesktopWorktreeRecord> for WorktreeRecord {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopWorktreeRecord) -> Result<Self, Self::Error> {
        validate_text(&v.id, "worktree_id", 256)?;
        validate_text(&v.path, "worktree_path", 32768)?;
        validate_text(&v.main, "worktree_main", 32768)?;
        validate_text(&v.branch, "worktree_branch", 1024)?;
        Ok(Self {
            id: v.id,
            path: v.path,
            main: v.main,
            sub: v.sub,
            branch: v.branch,
            created_ms: v.created_ms,
            state: v.state.into(),
            availability: v.availability.into(),
            busy: v.busy,
            owner: v.owner.map(TryInto::try_into).transpose()?,
            error: v.error.map(TryInto::try_into).transpose()?,
        })
    }
}
impl From<WorktreeRecord> for pb::DesktopWorktreeRecord {
    fn from(v: WorktreeRecord) -> Self {
        Self {
            id: v.id,
            path: v.path,
            main: v.main,
            sub: v.sub,
            branch: v.branch,
            created_ms: v.created_ms,
            state: v.state.into(),
            availability: v.availability.into(),
            busy: v.busy,
            owner: v.owner.map(Into::into),
            error: v.error.map(Into::into),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreePage {
    pub identity: HostIdentity,
    pub revision: u64,
    pub records: Vec<WorktreeRecord>,
    pub next_cursor: Option<String>,
    pub error: Option<OperationFailure>,
}
impl TryFrom<pb::DesktopWorktreePage> for WorktreePage {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopWorktreePage) -> Result<Self, Self::Error> {
        if v.records.len() > MAX_DESKTOP_PAGE_ITEMS as usize {
            return Err(ProtocolError::InvalidField("page_limit"));
        }
        optional_text(&v.next_cursor, "cursor", 4096)?;
        if v.next_cursor.is_some() && v.records.is_empty() {
            return Err(ProtocolError::InvalidField("empty_worktree_continuation"));
        }
        let mut seen = std::collections::HashSet::new();
        let records = v
            .records
            .into_iter()
            .map(|record| {
                if !seen.insert(record.id.clone()) {
                    return Err(ProtocolError::InvalidField("duplicate_worktree_id"));
                }
                record.try_into()
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            identity: identity(v.identity)?,
            revision: v.revision,
            records,
            next_cursor: v.next_cursor,
            error: v.error.map(TryInto::try_into).transpose()?,
        })
    }
}
impl From<WorktreePage> for pb::DesktopWorktreePage {
    fn from(v: WorktreePage) -> Self {
        Self {
            identity: Some(v.identity.into()),
            revision: v.revision,
            records: v.records.into_iter().map(Into::into).collect(),
            next_cursor: v.next_cursor,
            error: v.error.map(Into::into),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionWorktree {
    pub identity: HostIdentity,
    pub session: SessionAddress,
    pub revision: u64,
    pub state: SessionWorktreeState,
    pub record_id: Option<String>,
    pub path: Option<String>,
    pub branch: Option<String>,
    pub error: Option<OperationFailure>,
}
impl TryFrom<pb::DesktopSessionWorktree> for SessionWorktree {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopSessionWorktree) -> Result<Self, Self::Error> {
        optional_text(&v.record_id, "worktree_id", 256)?;
        optional_text(&v.path, "worktree_path", 32768)?;
        optional_text(&v.branch, "worktree_branch", 1024)?;
        let state = SessionWorktreeState::from(v.state);
        let has_location = v.path.is_some() || v.branch.is_some();
        match state {
            SessionWorktreeState::Ready
                if v.path.is_none() || v.branch.is_none() || v.error.is_some() =>
            {
                return Err(ProtocolError::InvalidField("ready_worktree"));
            }
            SessionWorktreeState::Creating if has_location || v.error.is_some() => {
                return Err(ProtocolError::InvalidField("creating_worktree"));
            }
            SessionWorktreeState::Failed if has_location || v.error.is_none() => {
                return Err(ProtocolError::InvalidField("failed_worktree"));
            }
            SessionWorktreeState::NotUsed
                if has_location || v.record_id.is_some() || v.error.is_some() =>
            {
                return Err(ProtocolError::InvalidField("unused_worktree"));
            }
            _ => {}
        }
        Ok(Self {
            identity: identity(v.identity)?,
            session: v
                .session
                .ok_or(ProtocolError::InvalidField("session"))?
                .try_into()?,
            revision: v.revision,
            state,
            record_id: v.record_id,
            path: v.path,
            branch: v.branch,
            error: v.error.map(TryInto::try_into).transpose()?,
        })
    }
}
impl From<SessionWorktree> for pb::DesktopSessionWorktree {
    fn from(v: SessionWorktree) -> Self {
        Self {
            identity: Some(v.identity.into()),
            session: Some(v.session.into()),
            revision: v.revision,
            state: v.state.into(),
            record_id: v.record_id,
            path: v.path,
            branch: v.branch,
            error: v.error.map(Into::into),
        }
    }
}
/// Operation status is separate from record persistence. Unknown status is not completion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeJob {
    pub identity: HostIdentity,
    pub id: String,
    pub revision: u64,
    pub kind: WorktreeJobKind,
    pub state: ManagementJobState,
    pub worktree_id: Option<String>,
    pub branch_kept: Option<bool>,
    pub error: Option<OperationFailure>,
    pub persistence_error: Option<OperationFailure>,
}
impl TryFrom<pb::DesktopWorktreeJob> for WorktreeJob {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopWorktreeJob) -> Result<Self, Self::Error> {
        validate_text(&v.id, "job_id", 256)?;
        optional_text(&v.worktree_id, "worktree_id", 256)?;
        let kind = WorktreeJobKind::from(v.kind);
        let state = ManagementJobState::from(v.state);
        if (kind == WorktreeJobKind::Remove && v.worktree_id.is_none())
            || (kind == WorktreeJobKind::Check && v.worktree_id.is_some())
        {
            return Err(ProtocolError::InvalidField("job_worktree_id"));
        }
        let removed = kind == WorktreeJobKind::Remove && state == ManagementJobState::Succeeded;
        if removed != v.branch_kept.is_some() {
            return Err(ProtocolError::InvalidField("job_branch_kept"));
        }
        if matches!(
            state,
            ManagementJobState::Failed | ManagementJobState::Rejected
        ) && v.error.is_none()
        {
            return Err(ProtocolError::InvalidField("job_failure"));
        }
        if matches!(
            state,
            ManagementJobState::Queued
                | ManagementJobState::Running
                | ManagementJobState::Succeeded
        ) && v.error.is_some()
        {
            return Err(ProtocolError::InvalidField("job_error"));
        }
        Ok(Self {
            identity: identity(v.identity)?,
            id: v.id,
            revision: v.revision,
            kind,
            state,
            worktree_id: v.worktree_id,
            branch_kept: v.branch_kept,
            error: v.error.map(TryInto::try_into).transpose()?,
            persistence_error: v.persistence_error.map(TryInto::try_into).transpose()?,
        })
    }
}
impl From<WorktreeJob> for pb::DesktopWorktreeJob {
    fn from(v: WorktreeJob) -> Self {
        Self {
            identity: Some(v.identity.into()),
            id: v.id,
            revision: v.revision,
            kind: v.kind.into(),
            state: v.state.into(),
            worktree_id: v.worktree_id,
            branch_kept: v.branch_kept,
            error: v.error.map(Into::into),
            persistence_error: v.persistence_error.map(Into::into),
        }
    }
}
