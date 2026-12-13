use super::{ProtocolError, SessionAddress, SessionSummary, validate_text};
use crate::v1 as pb;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum HistorySessionFilter {
    #[default]
    All,
    NeedsInput,
    ToReview,
    Running,
    Done,
    Archived,
}

impl HistorySessionFilter {
    pub fn of(summary: &SessionSummary) -> Self {
        let state = &summary.state;
        if state.archived {
            Self::Archived
        } else if state.waiting_approval
            || state.waiting_input
            || summary.presentation.as_ref().is_some_and(|p| p.fork_offer)
        {
            Self::NeedsInput
        } else if state.running || state.background {
            Self::Running
        } else if state.unread {
            Self::ToReview
        } else {
            Self::Done
        }
    }

    pub fn matches(self, status: Self) -> bool {
        match self {
            Self::All => status != Self::Archived,
            _ => self == status,
        }
    }

    fn from_wire(v: i32) -> Result<Self, ProtocolError> {
        use pb::DesktopHistorySessionFilter as W;
        match W::try_from(v) {
            Ok(W::All) => Ok(Self::All),
            Ok(W::NeedsInput) => Ok(Self::NeedsInput),
            Ok(W::ToReview) => Ok(Self::ToReview),
            Ok(W::Running) => Ok(Self::Running),
            Ok(W::Done) => Ok(Self::Done),
            Ok(W::Archived) => Ok(Self::Archived),
            _ => Err(ProtocolError::InvalidField("history_status")),
        }
    }

    fn to_wire(self) -> i32 {
        use pb::DesktopHistorySessionFilter as W;
        (match self {
            Self::All => W::All,
            Self::NeedsInput => W::NeedsInput,
            Self::ToReview => W::ToReview,
            Self::Running => W::Running,
            Self::Done => W::Done,
            Self::Archived => W::Archived,
        }) as i32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HistoryPreview {
    Recent(u32),
    ActiveDays(u32),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum HistoryScope {
    Any,
    Project(String),
    Unassigned,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct HistorySlice {
    pub scope: HistoryScope,
    pub query: String,
    pub max_sessions: Option<u32>,
    pub status: HistorySessionFilter,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct HistoryQuery {
    pub preview: HistoryPreview,
    pub status: HistorySessionFilter,
    pub slices: Vec<HistorySlice>,
    pub include_sessions: Vec<SessionAddress>,
}

impl HistoryQuery {
    /// The list shown by the client, independent of summaries retained for its tabs.
    pub fn same_listing(&self, other: &Self) -> bool {
        self.preview == other.preview && self.status == other.status && self.slices == other.slices
    }
}

impl Default for HistoryQuery {
    fn default() -> Self {
        Self {
            preview: HistoryPreview::Recent(5),
            status: HistorySessionFilter::All,
            slices: Vec::new(),
            include_sessions: Vec::new(),
        }
    }
}

impl TryFrom<pb::DesktopHistoryQuery> for HistoryQuery {
    type Error = ProtocolError;

    fn try_from(value: pb::DesktopHistoryQuery) -> Result<Self, Self::Error> {
        use pb::desktop_history_query::Preview;
        use pb::desktop_history_slice::Scope;
        let preview = match value.preview {
            Some(Preview::RecentPerProject(n @ (5 | 10 | 20))) => HistoryPreview::Recent(n),
            Some(Preview::ActiveDays(n @ (1 | 3 | 7))) => HistoryPreview::ActiveDays(n),
            _ => return Err(ProtocolError::InvalidField("history_preview")),
        };
        let mut scopes = HashMap::new();
        let slices = value
            .slices
            .into_iter()
            .map(|slice| {
                let scope = match slice.scope {
                    None => HistoryScope::Any,
                    Some(Scope::Unassigned(true)) => HistoryScope::Unassigned,
                    Some(Scope::Unassigned(false)) => {
                        return Err(ProtocolError::InvalidField("history_scope"));
                    }
                    Some(Scope::Project(project)) => {
                        validate_text(&project, "history_project", 4096)?;
                        HistoryScope::Project(project)
                    }
                };
                if slice.query.len() > 16384 || slice.query.chars().any(char::is_control) {
                    return Err(ProtocolError::InvalidField("history_query"));
                }
                if slice.max_sessions == Some(0) {
                    return Err(ProtocolError::InvalidField("history_limit"));
                }
                // At most one slice for the sidebar and one for the search center per scope.
                let repeats = scopes.entry(scope.clone()).or_insert(0);
                *repeats += 1;
                if *repeats > 2 {
                    return Err(ProtocolError::InvalidField("history_scope"));
                }
                Ok(HistorySlice {
                    scope,
                    query: slice.query,
                    max_sessions: slice.max_sessions,
                    status: HistorySessionFilter::from_wire(slice.status)?,
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            preview,
            status: HistorySessionFilter::from_wire(value.status)?,
            slices,
            include_sessions: value
                .include_sessions
                .into_iter()
                .map(TryInto::try_into)
                .collect::<Result<_, _>>()?,
        })
    }
}

impl From<HistoryQuery> for pb::DesktopHistoryQuery {
    fn from(query: HistoryQuery) -> Self {
        use pb::desktop_history_query::Preview;
        use pb::desktop_history_slice::Scope;
        Self {
            preview: Some(match query.preview {
                HistoryPreview::Recent(count) => Preview::RecentPerProject(count),
                HistoryPreview::ActiveDays(days) => Preview::ActiveDays(days),
            }),
            status: query.status.to_wire(),
            slices: query
                .slices
                .into_iter()
                .map(|slice| pb::DesktopHistorySlice {
                    scope: match slice.scope {
                        HistoryScope::Any => None,
                        HistoryScope::Project(project) => Some(Scope::Project(project)),
                        HistoryScope::Unassigned => Some(Scope::Unassigned(true)),
                    },
                    query: slice.query,
                    max_sessions: slice.max_sessions,
                    status: slice.status.to_wire(),
                })
                .collect(),
            include_sessions: query.include_sessions.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct HistoryGroup {
    pub project: Option<String>,
    pub total: u64,
    pub preview: u64,
}
