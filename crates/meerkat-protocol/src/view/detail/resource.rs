use super::super::{HostIdentity, ProtocolError, SessionAddress, validate_text};
use super::ImageReference;
use crate::v1 as pb;

pub const MAX_DETAIL_CHUNK_BYTES: u32 = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResourceContext {
    pub identity: HostIdentity,
    pub session: SessionAddress,
}
pub(super) fn context(
    identity: Option<pb::HostIdentity>,
    session: Option<pb::SessionAddress>,
) -> Result<ResourceContext, ProtocolError> {
    Ok(ResourceContext {
        identity: identity
            .ok_or(ProtocolError::InvalidField("identity"))?
            .try_into()?,
        session: session
            .ok_or(ProtocolError::InvalidField("session"))?
            .try_into()?,
    })
}
fn check_chunk(text: &str, cursor: &Option<String>) -> Result<(), ProtocolError> {
    if text.len() > MAX_DETAIL_CHUNK_BYTES as usize {
        return Err(ProtocolError::InvalidField("chunk_bytes"));
    }
    if let Some(cursor) = cursor {
        validate_text(cursor, "next_cursor", 4096)?;
        if text.is_empty() {
            return Err(ProtocolError::InvalidField("empty_continuation_chunk"));
        }
    }
    Ok(())
}
#[derive(Clone, Debug, PartialEq, Eq)]
/// One immutable output version; no next cursor means end of that content, not tool completion.
pub struct ToolOutputPage {
    pub context: ResourceContext,
    pub tool_id: String,
    pub version: String,
    pub text: String,
    pub next_cursor: Option<String>,
}
impl TryFrom<pb::DesktopToolOutputPage> for ToolOutputPage {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopToolOutputPage) -> Result<Self, Self::Error> {
        validate_text(&v.tool_id, "tool_id", 256)?;
        validate_text(&v.version, "resource_version", 256)?;
        check_chunk(&v.text, &v.next_cursor)?;
        Ok(Self {
            context: context(v.identity, v.session)?,
            tool_id: v.tool_id,
            version: v.version,
            text: v.text,
            next_cursor: v.next_cursor,
        })
    }
}
impl From<ToolOutputPage> for pb::DesktopToolOutputPage {
    fn from(v: ToolOutputPage) -> Self {
        Self {
            identity: Some(v.context.identity.into()),
            session: Some(v.context.session.into()),
            tool_id: v.tool_id,
            version: v.version,
            text: v.text,
            next_cursor: v.next_cursor,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingDetailPage {
    pub context: ResourceContext,
    pub pending_id: String,
    pub version: String,
    pub json_chunk: String,
    pub next_cursor: Option<String>,
    pub review_token: Option<String>,
}
impl TryFrom<pb::DesktopPendingDetailPage> for PendingDetailPage {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopPendingDetailPage) -> Result<Self, Self::Error> {
        validate_text(&v.pending_id, "pending_id", 256)?;
        validate_text(&v.version, "resource_version", 256)?;
        check_chunk(&v.json_chunk, &v.next_cursor)?;
        if let Some(token) = &v.review_token {
            validate_text(token, "review_token", 256)?;
            if v.next_cursor.is_some() {
                return Err(ProtocolError::InvalidField("incomplete_review_token"));
            }
        }
        Ok(Self {
            context: context(v.identity, v.session)?,
            pending_id: v.pending_id,
            version: v.version,
            json_chunk: v.json_chunk,
            next_cursor: v.next_cursor,
            review_token: v.review_token,
        })
    }
}
impl From<PendingDetailPage> for pb::DesktopPendingDetailPage {
    fn from(v: PendingDetailPage) -> Self {
        Self {
            identity: Some(v.context.identity.into()),
            session: Some(v.context.session.into()),
            pending_id: v.pending_id,
            version: v.version,
            json_chunk: v.json_chunk,
            next_cursor: v.next_cursor,
            review_token: v.review_token,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImagePayload {
    pub context: ResourceContext,
    pub image: ImageReference,
    pub data: Vec<u8>,
}
impl TryFrom<pb::DesktopImageData> for ImagePayload {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopImageData) -> Result<Self, Self::Error> {
        let image = ImageReference::try_from(v.image.ok_or(ProtocolError::InvalidField("image"))?)?;
        let metadata = image
            .metadata
            .as_ref()
            .ok_or(ProtocolError::InvalidField("image_unavailable"))?;
        if metadata.bytes != v.data.len() as u64 {
            return Err(ProtocolError::InvalidField("image_data_length"));
        }
        Ok(Self {
            context: context(v.identity, v.session)?,
            image,
            data: v.data,
        })
    }
}
impl From<ImagePayload> for pb::DesktopImageData {
    fn from(v: ImagePayload) -> Self {
        Self {
            identity: Some(v.context.identity.into()),
            session: Some(v.context.session.into()),
            image: Some(v.image.into()),
            data: v.data,
        }
    }
}
