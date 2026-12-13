use super::SessionSourceFilter;
use super::{
    MAX_DESKTOP_PAGE_ITEMS, ProtocolError, SessionAddress, SubmittedPrompt, validate_text,
};
use crate::v1 as pb;
use std::collections::HashSet;
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ObservationOperation {
    DeferFork {
        session: SessionAddress,
        through: Option<String>,
    },
    ReadDeferredFork {
        intent_id: String,
    },
    CancelDeferredFork {
        intent_id: String,
        expected_revision: u64,
    },
    CommitDeferredFork {
        intent_id: String,
        expected_revision: u64,
        input: SubmittedPrompt,
    },
    ReadHistoryStatus,
    RefreshHistory,
    ReadHistoryJob {
        job_id: String,
    },
    ReadAttention {
        cursor: Option<String>,
        limit: u32,
        include_handled: bool,
        source_filter: SessionSourceFilter,
    },
    AcknowledgeAttention {
        expected_revision: u64,
        ids: Vec<String>,
        source_filter: SessionSourceFilter,
    },
}
impl ObservationOperation {
    pub fn requires_epoch(&self) -> bool {
        matches!(
            self,
            Self::DeferFork { .. }
                | Self::CancelDeferredFork { .. }
                | Self::CommitDeferredFork { .. }
                | Self::AcknowledgeAttention { .. }
        )
    }
}
impl TryFrom<pb::DesktopObservationRequest> for ObservationOperation {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopObservationRequest) -> Result<Self, Self::Error> {
        use pb::desktop_observation_request::Operation;
        Ok(
            match v
                .operation
                .ok_or(ProtocolError::InvalidField("observation_operation"))?
            {
                Operation::DeferFork(v) => {
                    if let Some(anchor) = &v.through {
                        validate_text(anchor, "fork_anchor", 4096)?;
                    }
                    Self::DeferFork {
                        session: v
                            .session
                            .ok_or(ProtocolError::InvalidField("session"))?
                            .try_into()?,
                        through: v.through,
                    }
                }
                Operation::ReadDeferredFork(v) => {
                    validate_text(&v.intent_id, "intent_id", 256)?;
                    Self::ReadDeferredFork {
                        intent_id: v.intent_id,
                    }
                }
                Operation::CancelDeferredFork(v) => {
                    validate_text(&v.intent_id, "intent_id", 256)?;
                    Self::CancelDeferredFork {
                        intent_id: v.intent_id,
                        expected_revision: v.expected_revision,
                    }
                }
                Operation::CommitDeferredFork(v) => {
                    validate_text(&v.intent_id, "intent_id", 256)?;
                    Self::CommitDeferredFork {
                        intent_id: v.intent_id,
                        expected_revision: v.expected_revision,
                        input: v
                            .input
                            .ok_or(ProtocolError::InvalidField("input"))?
                            .try_into()?,
                    }
                }
                Operation::ReadHistoryStatus(_) => Self::ReadHistoryStatus,
                Operation::RefreshHistory(_) => Self::RefreshHistory,
                Operation::ReadHistoryJob(v) => {
                    validate_text(&v.job_id, "job_id", 256)?;
                    Self::ReadHistoryJob { job_id: v.job_id }
                }
                Operation::ReadAttention(v) => {
                    if !(1..=MAX_DESKTOP_PAGE_ITEMS).contains(&v.limit) {
                        return Err(ProtocolError::InvalidField("page_limit"));
                    }
                    if let Some(cursor) = &v.cursor {
                        validate_text(cursor, "cursor", 4096)?;
                    }
                    Self::ReadAttention {
                        cursor: v.cursor,
                        limit: v.limit,
                        include_handled: v.include_handled,
                        source_filter: SessionSourceFilter::from_wire(v.source_filter),
                    }
                }
                Operation::AcknowledgeAttention(v) => {
                    if v.ids.is_empty() || v.ids.len() > MAX_DESKTOP_PAGE_ITEMS as usize {
                        return Err(ProtocolError::InvalidField("attention_ids"));
                    }
                    let mut seen = HashSet::new();
                    for id in &v.ids {
                        validate_text(id, "attention_id", 256)?;
                        if !seen.insert(id) {
                            return Err(ProtocolError::InvalidField("duplicate_attention_id"));
                        }
                    }
                    Self::AcknowledgeAttention {
                        expected_revision: v.expected_revision,
                        ids: v.ids,
                        source_filter: SessionSourceFilter::from_wire(v.source_filter),
                    }
                }
            },
        )
    }
}
impl From<ObservationOperation> for pb::DesktopObservationRequest {
    fn from(v: ObservationOperation) -> Self {
        use pb::desktop_observation_request::Operation;
        Self {
            operation: Some(match v {
                ObservationOperation::DeferFork { session, through } => {
                    Operation::DeferFork(pb::DesktopDeferFork {
                        session: Some(session.into()),
                        through,
                    })
                }
                ObservationOperation::ReadDeferredFork { intent_id } => {
                    Operation::ReadDeferredFork(pb::DesktopReadDeferredFork { intent_id })
                }
                ObservationOperation::CancelDeferredFork {
                    intent_id,
                    expected_revision,
                } => Operation::CancelDeferredFork(pb::DesktopCancelDeferredFork {
                    intent_id,
                    expected_revision,
                }),
                ObservationOperation::CommitDeferredFork {
                    intent_id,
                    expected_revision,
                    input,
                } => Operation::CommitDeferredFork(pb::DesktopCommitDeferredFork {
                    intent_id,
                    expected_revision,
                    input: Some(input.into()),
                }),
                ObservationOperation::ReadHistoryStatus => {
                    Operation::ReadHistoryStatus(pb::DesktopReadHistoryStatus {})
                }
                ObservationOperation::RefreshHistory => {
                    Operation::RefreshHistory(pb::DesktopRefreshHistory {})
                }
                ObservationOperation::ReadHistoryJob { job_id } => {
                    Operation::ReadHistoryJob(pb::DesktopReadHistoryJob { job_id })
                }
                ObservationOperation::ReadAttention {
                    cursor,
                    limit,
                    include_handled,
                    source_filter,
                } => Operation::ReadAttention(pb::DesktopReadAttention {
                    cursor,
                    limit,
                    include_handled,
                    source_filter: source_filter.to_wire(),
                }),
                ObservationOperation::AcknowledgeAttention {
                    expected_revision,
                    ids,
                    source_filter,
                } => Operation::AcknowledgeAttention(pb::DesktopAcknowledgeAttention {
                    expected_revision,
                    ids,
                    source_filter: source_filter.to_wire(),
                }),
            }),
        }
    }
}
