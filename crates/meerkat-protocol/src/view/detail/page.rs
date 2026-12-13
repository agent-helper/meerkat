use super::super::{
    HostIdentity, MAX_DESKTOP_PAGE_ITEMS, OperationFailure, ProtocolError, SessionAddress,
    validate_text,
};
use super::{ActivityView, MessageView, PendingRequest};
use crate::v1 as pb;
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TokenUsage {
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub output: u64,
    pub reasoning: u64,
}
impl From<pb::DesktopTokens> for TokenUsage {
    fn from(v: pb::DesktopTokens) -> Self {
        Self {
            input: v.input,
            cache_read: v.cache_read,
            cache_write: v.cache_write,
            output: v.output,
            reasoning: v.reasoning,
        }
    }
}
impl From<TokenUsage> for pb::DesktopTokens {
    fn from(v: TokenUsage) -> Self {
        Self {
            input: v.input,
            cache_read: v.cache_read,
            cache_write: v.cache_write,
            output: v.output,
            reasoning: v.reasoning,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnUsage {
    pub after: u64,
    pub native_turn_id: Option<String>,
    pub duration_ms: Option<u64>,
    pub tokens: Option<TokenUsage>,
}
impl TryFrom<pb::DesktopTurnUsage> for TurnUsage {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopTurnUsage) -> Result<Self, Self::Error> {
        if let Some(id) = &v.native_turn_id {
            validate_text(id, "native_turn_id", 256)?;
        }
        Ok(Self {
            after: v.after,
            native_turn_id: v.native_turn_id,
            duration_ms: v.duration_ms,
            tokens: v.tokens.map(Into::into),
        })
    }
}
impl From<TurnUsage> for pb::DesktopTurnUsage {
    fn from(v: TurnUsage) -> Self {
        Self {
            after: v.after,
            native_turn_id: v.native_turn_id,
            duration_ms: v.duration_ms,
            tokens: v.tokens.map(Into::into),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ContextWindow {
    pub used: u64,
    pub capacity: u64,
}

impl ContextWindow {
    pub fn new(used: u64, capacity: u64) -> Option<Self> {
        (capacity > 0).then_some(Self { used, capacity })
    }

    pub fn percent(self) -> f32 {
        (100.0 * self.used as f64 / self.capacity as f64).clamp(0., 100.) as f32
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranscriptPage {
    pub start: u64,
    pub messages: Vec<MessageView>,
    pub activities: Vec<ActivityView>,
    pub usage: Vec<TurnUsage>,
    pub context_window: Option<ContextWindow>,
    pub previous_before: Option<u64>,
    pub warning: Option<String>,
}
impl TryFrom<pb::DesktopTranscriptPage> for TranscriptPage {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopTranscriptPage) -> Result<Self, Self::Error> {
        if v.messages.len() > MAX_DESKTOP_PAGE_ITEMS as usize {
            return Err(ProtocolError::InvalidField("message_page_size"));
        }
        let end = v
            .start
            .checked_add(v.messages.len() as u64)
            .ok_or(ProtocolError::InvalidField("message_window_overflow"))?;
        if let Some(before) = v.previous_before
            && (before == 0 || before != v.start || v.messages.is_empty())
        {
            return Err(ProtocolError::InvalidField("previous_before"));
        }
        if v.activities
            .iter()
            .any(|a| !(v.start..=end).contains(&a.after))
            || v.usage.iter().any(|t| !(v.start..=end).contains(&t.after))
        {
            return Err(ProtocolError::InvalidField("transcript_anchor"));
        }
        Ok(Self {
            start: v.start,
            messages: v
                .messages
                .into_iter()
                .map(TryInto::try_into)
                .collect::<Result<_, _>>()?,
            activities: v
                .activities
                .into_iter()
                .map(TryInto::try_into)
                .collect::<Result<_, _>>()?,
            usage: v
                .usage
                .into_iter()
                .map(TryInto::try_into)
                .collect::<Result<_, _>>()?,
            context_window: v
                .context_window
                .and_then(|w| ContextWindow::new(w.used, w.capacity)),
            previous_before: v.previous_before,
            warning: v.warning,
        })
    }
}
impl From<TranscriptPage> for pb::DesktopTranscriptPage {
    fn from(v: TranscriptPage) -> Self {
        Self {
            start: v.start,
            messages: v.messages.into_iter().map(Into::into).collect(),
            activities: v.activities.into_iter().map(Into::into).collect(),
            usage: v.usage.into_iter().map(Into::into).collect(),
            context_window: v.context_window.map(|w| pb::DesktopContextWindow {
                used: w.used,
                capacity: w.capacity,
            }),
            previous_before: v.previous_before,
            warning: v.warning,
        }
    }
}

display_enum!(
    InFlightKind,
    pb::DesktopInFlightKind,
    [
        Running,
        Editing,
        Creating,
        Reading,
        Searching,
        SearchingWeb,
        OpeningWeb,
        LaunchingAgent,
        Calling
    ]
);

/// A tool call started and not yet finished: what it does to what (`target`: a command, a
/// path, a query, a URL or a tool's name; empty for launching an agent).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InFlightCall {
    pub id: String,
    pub kind: InFlightKind,
    pub target: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConversationDetail {
    /// Tool calls still running, oldest first.
    pub in_flight: Vec<InFlightCall>,
    pub reading: bool,
    pub stale: bool,
    pub pending_unavailable_reason: Option<String>,
    pub plan: Option<super::TaskPlan>,
    pub identity: HostIdentity,
    pub session: SessionAddress,
    pub revision: u64,
    pub transcript: TranscriptPage,
    pub pending: Vec<PendingRequest>,
    pub error: Option<OperationFailure>,
}
impl TryFrom<pb::DesktopConversation> for ConversationDetail {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopConversation) -> Result<Self, Self::Error> {
        if let Some(reason) = &v.pending_unavailable_reason {
            validate_text(reason, "pending_unavailable_reason", 256)?;
        }
        let pending: Vec<PendingRequest> = v
            .pending
            .into_iter()
            .map(TryInto::try_into)
            .collect::<Result<_, _>>()?;
        let mut ids = HashSet::new();
        if pending.iter().any(|p| !ids.insert(p.id.as_str())) {
            return Err(ProtocolError::InvalidField("duplicate_pending"));
        }
        let mut ids = HashSet::new();
        for call in &v.in_flight {
            validate_text(&call.id, "in_flight_id", 256)?;
            if call.target.len() > 32768 {
                return Err(ProtocolError::InvalidField("in_flight_target"));
            }
            if !ids.insert(call.id.as_str()) {
                return Err(ProtocolError::InvalidField("duplicate_in_flight"));
            }
        }
        let in_flight = v
            .in_flight
            .into_iter()
            .map(|call| InFlightCall {
                id: call.id,
                kind: call.kind.into(),
                target: call.target,
            })
            .collect();
        Ok(Self {
            in_flight,
            identity: v
                .identity
                .ok_or(ProtocolError::InvalidField("identity"))?
                .try_into()?,
            session: v
                .session
                .ok_or(ProtocolError::InvalidField("session"))?
                .try_into()?,
            revision: v.revision,
            transcript: v
                .transcript
                .ok_or(ProtocolError::InvalidField("transcript"))?
                .try_into()?,
            pending,
            plan: v.plan.map(super::TaskPlan::try_from).transpose()?,
            reading: v.reading,
            stale: v.stale,
            pending_unavailable_reason: v.pending_unavailable_reason,
            error: v.error.map(TryInto::try_into).transpose()?,
        })
    }
}
impl From<ConversationDetail> for pb::DesktopConversation {
    fn from(v: ConversationDetail) -> Self {
        Self {
            identity: Some(v.identity.into()),
            session: Some(v.session.into()),
            revision: v.revision,
            transcript: Some(v.transcript.into()),
            pending: v.pending.into_iter().map(Into::into).collect(),
            plan: v.plan.map(Into::into),
            reading: v.reading,
            stale: v.stale,
            pending_unavailable_reason: v.pending_unavailable_reason,
            error: v.error.map(Into::into),
            in_flight: v
                .in_flight
                .into_iter()
                .map(|call| pb::DesktopInFlightCall {
                    id: call.id,
                    kind: call.kind.into(),
                    target: call.target,
                })
                .collect(),
        }
    }
}
