use super::super::{HostIdentity, OperationFailure, ProtocolError, SessionAddress, validate_text};
use super::{ResourceContext, resource::context};
use crate::v1 as pb;

display_enum!(
    SubmissionDisposition,
    pb::DesktopSubmissionDisposition,
    [Accepted, Queued]
);
display_enum!(
    InputState,
    pb::InputStatus,
    [
        Queued,
        Accepted,
        Sent,
        Completed,
        Interrupted,
        Failed,
        Cancelled
    ]
);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubmissionReceipt {
    pub input_id: String,
    pub disposition: SubmissionDisposition,
    pub queue_id: Option<String>,
}
impl TryFrom<pb::DesktopSubmissionReceipt> for SubmissionReceipt {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopSubmissionReceipt) -> Result<Self, Self::Error> {
        validate_text(&value.input_id, "input_id", 256)?;
        if let Some(id) = &value.queue_id {
            validate_text(id, "queue_id", 256)?;
        }
        let disposition = SubmissionDisposition::from(value.disposition);
        if disposition == SubmissionDisposition::Queued && value.queue_id.is_none() {
            return Err(ProtocolError::InvalidField("queued_receipt"));
        }
        Ok(Self {
            input_id: value.input_id,
            disposition,
            queue_id: value.queue_id,
        })
    }
}
impl From<SubmissionReceipt> for pb::DesktopSubmissionReceipt {
    fn from(value: SubmissionReceipt) -> Self {
        Self {
            input_id: value.input_id,
            disposition: value.disposition.into(),
            queue_id: value.queue_id,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionOpened {
    pub identity: HostIdentity,
    pub session: SessionAddress,
    pub revision: u64,
    pub input: Option<SubmissionReceipt>,
}
impl TryFrom<pb::DesktopSessionOpened> for SessionOpened {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopSessionOpened) -> Result<Self, Self::Error> {
        let context = context(value.identity, value.session)?;
        Ok(Self {
            identity: context.identity,
            session: context.session,
            revision: value.revision,
            input: value.input.map(SubmissionReceipt::try_from).transpose()?,
        })
    }
}
impl From<SessionOpened> for pb::DesktopSessionOpened {
    fn from(value: SessionOpened) -> Self {
        Self {
            identity: Some(value.identity.into()),
            session: Some(value.session.into()),
            revision: value.revision,
            input: value.input.map(Into::into),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionMarks {
    pub context: ResourceContext,
    pub revision: u64,
    pub archived: bool,
    pub unread: bool,
    pub error: Option<OperationFailure>,
}
impl TryFrom<pb::DesktopSessionMarks> for SessionMarks {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopSessionMarks) -> Result<Self, Self::Error> {
        Ok(Self {
            context: context(value.identity, value.session)?,
            revision: value.revision,
            archived: value.archived,
            unread: value.unread,
            error: value.error.map(TryInto::try_into).transpose()?,
        })
    }
}
impl From<SessionMarks> for pb::DesktopSessionMarks {
    fn from(value: SessionMarks) -> Self {
        Self {
            identity: Some(value.context.identity.into()),
            session: Some(value.context.session.into()),
            revision: value.revision,
            archived: value.archived,
            unread: value.unread,
            error: value.error.map(Into::into),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputRecord {
    pub context: ResourceContext,
    pub id: String,
    pub revision: u64,
    pub status: InputState,
    pub queue_id: Option<String>,
    pub native_turn_id: Option<String>,
    pub error: Option<OperationFailure>,
}
impl TryFrom<pb::DesktopInputRecord> for InputRecord {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopInputRecord) -> Result<Self, Self::Error> {
        validate_text(&value.id, "input_id", 256)?;
        if let Some(id) = &value.queue_id {
            validate_text(id, "queue_id", 256)?;
        }
        if let Some(id) = &value.native_turn_id {
            validate_text(id, "native_turn_id", 4096)?;
        }
        let status = InputState::from(value.status);
        if status == InputState::Failed && value.error.is_none() {
            return Err(ProtocolError::InvalidField("input_failure"));
        }
        if status == InputState::Completed && value.error.is_some() {
            return Err(ProtocolError::InvalidField("completed_input_error"));
        }
        if status == InputState::Queued && value.queue_id.is_none() {
            return Err(ProtocolError::InvalidField("queued_input_id"));
        }
        Ok(Self {
            context: context(value.identity, value.session)?,
            id: value.id,
            revision: value.revision,
            status,
            queue_id: value.queue_id,
            native_turn_id: value.native_turn_id,
            error: value.error.map(TryInto::try_into).transpose()?,
        })
    }
}
impl From<InputRecord> for pb::DesktopInputRecord {
    fn from(value: InputRecord) -> Self {
        Self {
            identity: Some(value.context.identity.into()),
            session: Some(value.context.session.into()),
            id: value.id,
            revision: value.revision,
            status: value.status.into(),
            queue_id: value.queue_id,
            native_turn_id: value.native_turn_id,
            error: value.error.map(Into::into),
        }
    }
}
