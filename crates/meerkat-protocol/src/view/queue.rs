use super::{
    HostIdentity, ImageReference, MAX_DESKTOP_PAGE_ITEMS, OperationFailure, ProtocolError,
    SessionAddress, validate_text,
};
use crate::v1 as pb;

/// Pending inputs only. Removal from this page is not execution completion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueuedInput {
    pub id: String,
    pub text: String,
    pub attachments: Vec<ImageReference>,
    pub held_send: bool,
    pub error: Option<OperationFailure>,
}
impl TryFrom<pb::DesktopQueuedInput> for QueuedInput {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopQueuedInput) -> Result<Self, Self::Error> {
        validate_text(&v.id, "queue_id", 256)?;
        Ok(Self {
            id: v.id,
            text: v.text,
            attachments: v
                .attachments
                .into_iter()
                .map(TryInto::try_into)
                .collect::<Result<_, _>>()?,
            held_send: v.held_send,
            error: v.error.map(TryInto::try_into).transpose()?,
        })
    }
}
impl From<QueuedInput> for pb::DesktopQueuedInput {
    fn from(v: QueuedInput) -> Self {
        Self {
            id: v.id,
            text: v.text,
            attachments: v.attachments.into_iter().map(Into::into).collect(),
            held_send: v.held_send,
            error: v.error.map(Into::into),
        }
    }
}

/// Ordered page at one queue revision. Host binds cursors to this revision;
/// stale cursors must fail instead of mixing pages across queue mutations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueuePage {
    pub identity: HostIdentity,
    pub session: SessionAddress,
    pub revision: u64,
    pub paused: bool,
    pub pause_error: Option<OperationFailure>,
    pub items: Vec<QueuedInput>,
    pub next_cursor: Option<String>,
    /// The most inputs the queue holds; a full queue refuses more.
    pub limit: u32,
}
impl TryFrom<pb::DesktopQueuePage> for QueuePage {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopQueuePage) -> Result<Self, Self::Error> {
        if v.items.len() > MAX_DESKTOP_PAGE_ITEMS as usize {
            return Err(ProtocolError::InvalidField("page_limit"));
        }
        if let Some(cursor) = &v.next_cursor {
            validate_text(cursor, "cursor", 4096)?;
            if v.items.is_empty() {
                return Err(ProtocolError::InvalidField("empty_queue_continuation"));
            }
        }
        let mut ids = std::collections::HashSet::new();
        let items = v
            .items
            .into_iter()
            .map(|item| {
                if !ids.insert(item.id.clone()) {
                    return Err(ProtocolError::InvalidField("duplicate_queue_id"));
                }
                QueuedInput::try_from(item)
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            identity: v
                .identity
                .ok_or(ProtocolError::InvalidField("identity"))?
                .try_into()?,
            session: v
                .session
                .ok_or(ProtocolError::InvalidField("session"))?
                .try_into()?,
            revision: v.revision,
            paused: v.paused,
            pause_error: v.pause_error.map(TryInto::try_into).transpose()?,
            items,
            next_cursor: v.next_cursor,
            limit: v.limit,
        })
    }
}
impl From<QueuePage> for pb::DesktopQueuePage {
    fn from(v: QueuePage) -> Self {
        Self {
            identity: Some(v.identity.into()),
            session: Some(v.session.into()),
            revision: v.revision,
            paused: v.paused,
            pause_error: v.pause_error.map(Into::into),
            items: v.items.into_iter().map(Into::into).collect(),
            next_cursor: v.next_cursor,
            limit: v.limit,
        }
    }
}
