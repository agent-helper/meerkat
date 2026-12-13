use super::super::{
    HostIdentity, MAX_DESKTOP_PAGE_ITEMS, OperationFailure, ProtocolError, SessionAddress,
    validate_text,
};
use super::{ManagementJobState, ResourceContext, management::job_state, resource::context};
use crate::v1 as pb;
use std::collections::HashSet;

display_enum!(
    DeferredForkState,
    pb::DesktopDeferredForkState,
    [Waiting, Ready, Cancelled, Consumed, Failed]
);
display_enum!(
    NoticeKind,
    pb::DesktopAttentionKind,
    [Approval, Input, Completed, Failed]
);
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeferredForkIntent {
    pub context: ResourceContext,
    pub id: String,
    pub revision: u64,
    pub through: Option<String>,
    pub state: DeferredForkState,
    pub result_session: Option<SessionAddress>,
    pub error: Option<OperationFailure>,
}
impl TryFrom<pb::DesktopDeferredForkIntent> for DeferredForkIntent {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopDeferredForkIntent) -> Result<Self, Self::Error> {
        validate_text(&v.id, "intent_id", 256)?;
        if let Some(anchor) = &v.through {
            validate_text(anchor, "fork_anchor", 4096)?;
        }
        let context = context(v.identity, v.session)?;
        let state = DeferredForkState::from(v.state);
        let result_session = v.result_session.map(SessionAddress::try_from).transpose()?;
        match state {
            DeferredForkState::Consumed
                if result_session.as_ref().is_none_or(|s| {
                    s == &context.session || s.provider != context.session.provider
                }) =>
            {
                return Err(ProtocolError::InvalidField("deferred_fork_result"));
            }
            DeferredForkState::Waiting
            | DeferredForkState::Ready
            | DeferredForkState::Cancelled
            | DeferredForkState::Failed
                if result_session.is_some() =>
            {
                return Err(ProtocolError::InvalidField("deferred_fork_result"));
            }
            _ => {}
        }
        match state {
            DeferredForkState::Failed if v.error.is_none() => {
                return Err(ProtocolError::InvalidField("deferred_fork_failure"));
            }
            DeferredForkState::Waiting
            | DeferredForkState::Ready
            | DeferredForkState::Cancelled
            | DeferredForkState::Consumed
                if v.error.is_some() =>
            {
                return Err(ProtocolError::InvalidField("deferred_fork_error"));
            }
            _ => {}
        }
        Ok(Self {
            context,
            id: v.id,
            revision: v.revision,
            through: v.through,
            state,
            result_session,
            error: v.error.map(TryInto::try_into).transpose()?,
        })
    }
}
impl From<DeferredForkIntent> for pb::DesktopDeferredForkIntent {
    fn from(v: DeferredForkIntent) -> Self {
        Self {
            identity: Some(v.context.identity.into()),
            session: Some(v.context.session.into()),
            id: v.id,
            revision: v.revision,
            through: v.through,
            state: v.state.into(),
            result_session: v.result_session.map(Into::into),
            error: v.error.map(Into::into),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryStatus {
    pub marks_error: Option<OperationFailure>,
    pub identity: HostIdentity,
    pub revision: u64,
    pub first_loading: bool,
    pub refreshing: bool,
    pub truncated: bool,
    pub error: Option<OperationFailure>,
}
impl TryFrom<pb::DesktopHistoryStatus> for HistoryStatus {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopHistoryStatus) -> Result<Self, Self::Error> {
        Ok(Self {
            identity: v
                .identity
                .ok_or(ProtocolError::InvalidField("identity"))?
                .try_into()?,
            revision: v.revision,
            first_loading: v.first_loading,
            refreshing: v.refreshing,
            truncated: v.truncated,
            error: v.error.map(TryInto::try_into).transpose()?,
            marks_error: v.marks_error.map(TryInto::try_into).transpose()?,
        })
    }
}
impl From<HistoryStatus> for pb::DesktopHistoryStatus {
    fn from(v: HistoryStatus) -> Self {
        Self {
            identity: Some(v.identity.into()),
            revision: v.revision,
            first_loading: v.first_loading,
            refreshing: v.refreshing,
            truncated: v.truncated,
            error: v.error.map(Into::into),
            marks_error: v.marks_error.map(Into::into),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryRefreshJob {
    pub identity: HostIdentity,
    pub id: String,
    pub revision: u64,
    pub state: ManagementJobState,
    pub error: Option<OperationFailure>,
}
impl TryFrom<pb::DesktopHistoryRefreshJob> for HistoryRefreshJob {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopHistoryRefreshJob) -> Result<Self, Self::Error> {
        validate_text(&v.id, "job_id", 256)?;
        Ok(Self {
            identity: v
                .identity
                .ok_or(ProtocolError::InvalidField("identity"))?
                .try_into()?,
            id: v.id,
            revision: v.revision,
            state: job_state(v.state, v.error.is_some())?,
            error: v.error.map(TryInto::try_into).transpose()?,
        })
    }
}
impl From<HistoryRefreshJob> for pb::DesktopHistoryRefreshJob {
    fn from(v: HistoryRefreshJob) -> Self {
        Self {
            identity: Some(v.identity.into()),
            id: v.id,
            revision: v.revision,
            state: v.state.into(),
            error: v.error.map(Into::into),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoticeLocation {
    WezTerm {
        pane: u64,
        window: Option<u64>,
        tab: Option<u64>,
    },
    CodexApp,
    Meerkat,
    Terminal,
    /// Claude's desktop app, which runs Claude Code for a session selected there.
    ClaudeDesktop,
    Unknown(i32),
}
impl TryFrom<pb::DesktopNoticeLocation> for NoticeLocation {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopNoticeLocation) -> Result<Self, Self::Error> {
        use pb::desktop_notice_location::Location;
        Ok(match v.location {
            Some(Location::Wezterm(v)) => {
                if v.window == Some(0) || v.tab == Some(0) {
                    return Err(ProtocolError::InvalidField("terminal_position"));
                }
                Self::WezTerm {
                    pane: v.pane,
                    window: v.window,
                    tab: v.tab,
                }
            }
            Some(Location::Other(v)) => match pb::DesktopNoticeLocationKind::try_from(v) {
                Ok(pb::DesktopNoticeLocationKind::CodexApp) => Self::CodexApp,
                Ok(pb::DesktopNoticeLocationKind::Meerkat) => Self::Meerkat,
                Ok(pb::DesktopNoticeLocationKind::Terminal) => Self::Terminal,
                Ok(pb::DesktopNoticeLocationKind::ClaudeDesktop) => Self::ClaudeDesktop,
                _ => Self::Unknown(v),
            },
            None => Self::Unknown(0),
        })
    }
}
impl From<NoticeLocation> for pb::DesktopNoticeLocation {
    fn from(v: NoticeLocation) -> Self {
        use pb::desktop_notice_location::Location;
        Self {
            location: Some(match v {
                NoticeLocation::WezTerm { pane, window, tab } => {
                    Location::Wezterm(pb::DesktopWezTermLocation { pane, window, tab })
                }
                NoticeLocation::CodexApp => {
                    Location::Other(pb::DesktopNoticeLocationKind::CodexApp as i32)
                }
                NoticeLocation::Meerkat => {
                    Location::Other(pb::DesktopNoticeLocationKind::Meerkat as i32)
                }
                NoticeLocation::Terminal => {
                    Location::Other(pb::DesktopNoticeLocationKind::Terminal as i32)
                }
                NoticeLocation::ClaudeDesktop => {
                    Location::Other(pb::DesktopNoticeLocationKind::ClaudeDesktop as i32)
                }
                NoticeLocation::Unknown(v) => {
                    Location::Other(match pb::DesktopNoticeLocationKind::try_from(v) {
                        Ok(pb::DesktopNoticeLocationKind::Unspecified) | Err(_) => v,
                        _ => 0,
                    })
                }
            }),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttentionNotice {
    pub id: String,
    pub session: SessionAddress,
    pub kind: NoticeKind,
    pub agent: Option<String>,
    pub summary: String,
    pub cwd: String,
    pub location: NoticeLocation,
    pub at_ms: i64,
    pub handled: bool,
}
impl TryFrom<pb::DesktopAttentionNotice> for AttentionNotice {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopAttentionNotice) -> Result<Self, Self::Error> {
        validate_text(&v.id, "attention_id", 256)?;
        if let Some(agent) = &v.agent {
            validate_text(agent, "attention_agent", 4096)?;
        }
        if v.summary.len() > 16384 || v.cwd.len() > 32768 {
            return Err(ProtocolError::InvalidField("attention_text_bytes"));
        }
        Ok(Self {
            id: v.id,
            session: v
                .session
                .ok_or(ProtocolError::InvalidField("session"))?
                .try_into()?,
            kind: v.kind.into(),
            agent: v.agent,
            summary: v.summary,
            cwd: v.cwd,
            location: v
                .location
                .ok_or(ProtocolError::InvalidField("notice_location"))?
                .try_into()?,
            at_ms: v.at_ms,
            handled: v.handled,
        })
    }
}
impl From<AttentionNotice> for pb::DesktopAttentionNotice {
    fn from(v: AttentionNotice) -> Self {
        Self {
            id: v.id,
            session: Some(v.session.into()),
            kind: v.kind.into(),
            agent: v.agent,
            summary: v.summary,
            cwd: v.cwd,
            location: Some(v.location.into()),
            at_ms: v.at_ms,
            handled: v.handled,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttentionPage {
    pub identity: HostIdentity,
    pub revision: u64,
    pub notices: Vec<AttentionNotice>,
    pub next_cursor: Option<String>,
}
impl TryFrom<pb::DesktopAttentionPage> for AttentionPage {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopAttentionPage) -> Result<Self, Self::Error> {
        if v.notices.len() > MAX_DESKTOP_PAGE_ITEMS as usize {
            return Err(ProtocolError::InvalidField("page_limit"));
        }
        if let Some(cursor) = &v.next_cursor {
            validate_text(cursor, "cursor", 4096)?;
            if v.notices.is_empty() {
                return Err(ProtocolError::InvalidField("empty_attention_continuation"));
            }
        }
        let mut seen = HashSet::new();
        let notices = v
            .notices
            .into_iter()
            .map(|n| {
                if !seen.insert(n.id.clone()) {
                    return Err(ProtocolError::InvalidField("duplicate_attention_id"));
                }
                n.try_into()
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            identity: v
                .identity
                .ok_or(ProtocolError::InvalidField("identity"))?
                .try_into()?,
            revision: v.revision,
            notices,
            next_cursor: v.next_cursor,
        })
    }
}
impl From<AttentionPage> for pb::DesktopAttentionPage {
    fn from(v: AttentionPage) -> Self {
        Self {
            identity: Some(v.identity.into()),
            revision: v.revision,
            notices: v.notices.into_iter().map(Into::into).collect(),
            next_cursor: v.next_cursor,
        }
    }
}
