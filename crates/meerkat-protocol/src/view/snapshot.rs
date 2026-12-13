use super::{
    HostIdentity, HostSettingsSnapshot, OperationFailure, ProtocolError, SessionAddress,
    SessionPresentation, SessionSourceInfo, validate_text,
};
use crate::v1 as pb;
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectAvailability {
    Unknown,
    Checking,
    Available,
    Missing,
    Inaccessible,
}

impl From<i32> for ProjectAvailability {
    fn from(value: i32) -> Self {
        match pb::ProjectAvailability::try_from(value) {
            Ok(pb::ProjectAvailability::Checking) => Self::Checking,
            Ok(pb::ProjectAvailability::Available) => Self::Available,
            Ok(pb::ProjectAvailability::Missing) => Self::Missing,
            Ok(pb::ProjectAvailability::Inaccessible) => Self::Inaccessible,
            _ => Self::Unknown,
        }
    }
}

impl From<ProjectAvailability> for pb::ProjectAvailability {
    fn from(value: ProjectAvailability) -> Self {
        match value {
            ProjectAvailability::Unknown => Self::Unspecified,
            ProjectAvailability::Checking => Self::Checking,
            ProjectAvailability::Available => Self::Available,
            ProjectAvailability::Missing => Self::Missing,
            ProjectAvailability::Inaccessible => Self::Inaccessible,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopProject {
    pub id: String,
    pub name: String,
    pub path: String,
    pub git: bool,
    pub availability: ProjectAvailability,
    pub error: Option<OperationFailure>,
}

impl TryFrom<pb::DesktopProject> for DesktopProject {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopProject) -> Result<Self, Self::Error> {
        validate_text(&value.id, "project_id", 4096)?;
        validate_text(&value.path, "project_path", 4096)?;
        Ok(Self {
            id: value.id,
            name: value.name,
            path: value.path,
            git: value.git,
            availability: value.availability.into(),
            error: value.error.map(TryInto::try_into).transpose()?,
        })
    }
}

impl From<DesktopProject> for pb::DesktopProject {
    fn from(value: DesktopProject) -> Self {
        Self {
            id: value.id,
            name: value.name,
            path: value.path,
            git: value.git,
            availability: pb::ProjectAvailability::from(value.availability) as i32,
            error: value.error.map(Into::into),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionState {
    pub running: bool,
    pub waiting_approval: bool,
    pub waiting_input: bool,
    /// The session cannot be controlled; unrelated to a Harness filesystem sandbox.
    pub read_only: bool,
    pub closing: bool,
    pub archived: bool,
    pub unread: bool,
    pub running_since_ms: Option<i64>,
    pub waiting_since_ms: Option<i64>,
    /// The turn has ended while a background command (a Bash run in the background, a
    /// Monitor) still runs; `running` stays false.
    pub background: bool,
}

impl From<pb::DesktopSessionState> for SessionState {
    fn from(v: pb::DesktopSessionState) -> Self {
        Self {
            running: v.running,
            waiting_approval: v.waiting_approval,
            waiting_input: v.waiting_input,
            read_only: v.read_only,
            closing: v.closing,
            archived: v.archived,
            unread: v.unread,
            running_since_ms: v.running_since_ms,
            waiting_since_ms: v.waiting_since_ms,
            background: v.background,
        }
    }
}
impl From<SessionState> for pb::DesktopSessionState {
    fn from(v: SessionState) -> Self {
        Self {
            running: v.running,
            waiting_approval: v.waiting_approval,
            waiting_input: v.waiting_input,
            read_only: v.read_only,
            closing: v.closing,
            archived: v.archived,
            unread: v.unread,
            running_since_ms: v.running_since_ms,
            waiting_since_ms: v.waiting_since_ms,
            background: v.background,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionCapabilities {
    pub send: bool,
    pub steer: bool,
    pub enqueue: bool,
    pub interrupt: bool,
    pub approve: bool,
    pub answer: bool,
    pub fork: bool,
    pub join: bool,
    pub resume: bool,
}
impl From<pb::DesktopSessionCapabilities> for SessionCapabilities {
    fn from(v: pb::DesktopSessionCapabilities) -> Self {
        Self {
            send: v.send,
            steer: v.steer,
            enqueue: v.enqueue,
            interrupt: v.interrupt,
            approve: v.approve,
            answer: v.answer,
            fork: v.fork,
            join: v.join,
            resume: v.resume,
        }
    }
}
impl From<SessionCapabilities> for pb::DesktopSessionCapabilities {
    fn from(v: SessionCapabilities) -> Self {
        Self {
            send: v.send,
            steer: v.steer,
            enqueue: v.enqueue,
            interrupt: v.interrupt,
            approve: v.approve,
            answer: v.answer,
            fork: v.fork,
            join: v.join,
            resume: v.resume,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionSummary {
    pub address: SessionAddress,
    pub native_id: Option<String>,
    pub presentation: Option<SessionPresentation>,
    pub source: Option<SessionSourceInfo>,
    pub title: String,
    pub cwd: String,
    pub project_id: Option<String>,
    pub updated_ms: i64,
    pub state: SessionState,
    pub capabilities: SessionCapabilities,
    pub error: Option<OperationFailure>,
}
impl TryFrom<pb::DesktopSessionSummary> for SessionSummary {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopSessionSummary) -> Result<Self, Self::Error> {
        if let Some(id) = &v.native_id {
            validate_text(id, "native_id", 256)?;
        }
        if let Some(id) = &v.project_id {
            validate_text(id, "project_id", 4096)?;
        }
        let state: SessionState = v
            .state
            .ok_or(ProtocolError::InvalidField("session_state"))?
            .into();
        let capabilities: SessionCapabilities = v
            .capabilities
            .ok_or(ProtocolError::InvalidField("session_capabilities"))?
            .into();
        if state.read_only
            && (capabilities.send
                || capabilities.steer
                || capabilities.enqueue
                || capabilities.interrupt
                || capabilities.approve
                || capabilities.answer)
        {
            return Err(ProtocolError::InvalidField("read_only_capabilities"));
        }
        Ok(Self {
            address: v
                .address
                .ok_or(ProtocolError::InvalidField("session_address"))?
                .try_into()?,
            native_id: v.native_id,
            presentation: v
                .presentation
                .map(SessionPresentation::try_from)
                .transpose()?,
            source: v.source.map(SessionSourceInfo::try_from).transpose()?,
            title: v.title,
            cwd: v.cwd,
            project_id: v.project_id,
            updated_ms: v.updated_ms,
            state,
            capabilities,
            error: v.error.map(TryInto::try_into).transpose()?,
        })
    }
}
impl From<SessionSummary> for pb::DesktopSessionSummary {
    fn from(v: SessionSummary) -> Self {
        Self {
            address: Some(v.address.into()),
            native_id: v.native_id,
            presentation: v.presentation.map(Into::into),
            source: v.source.map(Into::into),
            title: v.title,
            cwd: v.cwd,
            project_id: v.project_id,
            updated_ms: v.updated_ms,
            state: Some(v.state.into()),
            capabilities: Some(v.capabilities.into()),
            error: v.error.map(Into::into),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttentionKind {
    Approval,
    Input,
    Completed,
    Failed,
    Other(i32),
}
impl From<i32> for AttentionKind {
    fn from(v: i32) -> Self {
        match pb::DesktopAttentionKind::try_from(v) {
            Ok(pb::DesktopAttentionKind::Approval) => Self::Approval,
            Ok(pb::DesktopAttentionKind::Input) => Self::Input,
            Ok(pb::DesktopAttentionKind::Completed) => Self::Completed,
            Ok(pb::DesktopAttentionKind::Failed) => Self::Failed,
            _ => Self::Other(v),
        }
    }
}
impl From<AttentionKind> for i32 {
    fn from(v: AttentionKind) -> Self {
        match v {
            AttentionKind::Approval => pb::DesktopAttentionKind::Approval as i32,
            AttentionKind::Input => pb::DesktopAttentionKind::Input as i32,
            AttentionKind::Completed => pb::DesktopAttentionKind::Completed as i32,
            AttentionKind::Failed => pb::DesktopAttentionKind::Failed as i32,
            AttentionKind::Other(value) => value,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttentionItem {
    pub id: String,
    pub session: SessionAddress,
    pub kind: AttentionKind,
    pub message: String,
}
impl TryFrom<pb::DesktopAttention> for AttentionItem {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopAttention) -> Result<Self, Self::Error> {
        validate_text(&v.id, "attention_id", 256)?;
        Ok(Self {
            id: v.id,
            session: v
                .session
                .ok_or(ProtocolError::InvalidField("attention_session"))?
                .try_into()?,
            kind: v.kind.into(),
            message: v.message,
        })
    }
}
impl From<AttentionItem> for pb::DesktopAttention {
    fn from(v: AttentionItem) -> Self {
        Self {
            id: v.id,
            session: Some(v.session.into()),
            kind: v.kind.into(),
            message: v.message,
        }
    }
}

/// Host metadata and one page of session summaries. Transcript/detail pages are separate;
/// client presence, locale and drafts are deliberately absent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopSnapshot {
    pub identity: HostIdentity,
    pub revision: u64,
    pub projects: Vec<DesktopProject>,
    pub sessions: Vec<SessionSummary>,
    pub attention: Vec<AttentionItem>,
    pub settings: Option<HostSettingsSnapshot>,
    pub next_cursor: Option<String>,
    pub history_groups: Vec<super::HistoryGroup>,
    pub history_has_more: bool,
}
impl TryFrom<pb::DesktopSnapshot> for DesktopSnapshot {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopSnapshot) -> Result<Self, Self::Error> {
        if v.sessions.len() > super::MAX_DESKTOP_PAGE_ITEMS as usize {
            return Err(ProtocolError::InvalidField("session_page_size"));
        }
        if let Some(cursor) = &v.next_cursor {
            validate_text(cursor, "next_cursor", 4096)?;
        }
        let projects: Vec<DesktopProject> = v
            .projects
            .into_iter()
            .map(TryInto::try_into)
            .collect::<Result<_, _>>()?;
        let sessions: Vec<SessionSummary> = v
            .sessions
            .into_iter()
            .map(TryInto::try_into)
            .collect::<Result<_, _>>()?;
        let attention: Vec<AttentionItem> = v
            .attention
            .into_iter()
            .map(TryInto::try_into)
            .collect::<Result<_, _>>()?;
        let mut ids = HashSet::new();
        if projects.iter().any(|p| !ids.insert(p.id.as_str())) {
            return Err(ProtocolError::InvalidField("duplicate_project"));
        }
        let mut ids = HashSet::new();
        if sessions.iter().any(|s| !ids.insert(&s.address)) {
            return Err(ProtocolError::InvalidField("duplicate_session"));
        }
        let mut ids = HashSet::new();
        if attention.iter().any(|a| !ids.insert(a.id.as_str())) {
            return Err(ProtocolError::InvalidField("duplicate_attention"));
        }
        let mut groups = HashSet::new();
        let history_groups = v
            .history_groups
            .into_iter()
            .map(|group| {
                if group.preview > group.total || !groups.insert(group.project.clone()) {
                    return Err(ProtocolError::InvalidField("history_group"));
                }
                if let Some(project) = &group.project {
                    validate_text(project, "history_project", 4096)?;
                }
                Ok(super::HistoryGroup {
                    project: group.project,
                    total: group.total,
                    preview: group.preview,
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            identity: v
                .identity
                .ok_or(ProtocolError::InvalidField("identity"))?
                .try_into()?,
            revision: v.revision,
            projects,
            sessions,
            attention,
            settings: v.settings.map(TryInto::try_into).transpose()?,
            next_cursor: v.next_cursor,
            history_groups,
            history_has_more: v.history_has_more,
        })
    }
}
impl From<DesktopSnapshot> for pb::DesktopSnapshot {
    fn from(v: DesktopSnapshot) -> Self {
        Self {
            identity: Some(v.identity.into()),
            revision: v.revision,
            projects: v.projects.into_iter().map(Into::into).collect(),
            sessions: v.sessions.into_iter().map(Into::into).collect(),
            attention: v.attention.into_iter().map(Into::into).collect(),
            settings: v.settings.map(Into::into),
            next_cursor: v.next_cursor,
            history_has_more: v.history_has_more,
            history_groups: v
                .history_groups
                .into_iter()
                .map(|group| pb::DesktopHistoryGroup {
                    project: group.project,
                    total: group.total,
                    preview: group.preview,
                })
                .collect(),
        }
    }
}
