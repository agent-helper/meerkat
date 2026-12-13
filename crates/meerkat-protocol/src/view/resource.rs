//! Attachment-only resource grants. IDs and ranges never authorize filesystem access.
use super::{MAX_ATTACHMENT_IMAGE_BYTES, ProtocolError, SessionAddress, validate_text};
use crate::v1 as pb;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResourceTransfer {
    Prepare(Box<pb::DesktopPrepareTransfer>),
    Cancel { transfer_id: String },
}
impl TryFrom<pb::DesktopResourceTransfer> for ResourceTransfer {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopResourceTransfer) -> Result<Self, Self::Error> {
        use pb::desktop_resource_transfer::Operation;
        match v
            .operation
            .ok_or(ProtocolError::InvalidField("resource_operation"))?
        {
            Operation::Cancel(v) => {
                validate_text(&v.transfer_id, "transfer_id", 128)?;
                Ok(Self::Cancel {
                    transfer_id: v.transfer_id,
                })
            }
            Operation::Prepare(v) => {
                validate_prepare(&v)?;
                Ok(Self::Prepare(Box::new(v)))
            }
        }
    }
}
pub fn validate_prepare(v: &pb::DesktopPrepareTransfer) -> Result<(), ProtocolError> {
    validate_text(&v.transfer_id, "transfer_id", 128)?;
    if v.length == 0
        || v.offset.checked_add(v.length).is_none()
        || v.length > MAX_ATTACHMENT_IMAGE_BYTES
    {
        return Err(ProtocolError::InvalidField("resource_range"));
    }
    match v
        .resource
        .as_ref()
        .ok_or(ProtocolError::InvalidField("resource"))?
    {
        pb::desktop_prepare_transfer::Resource::Upload(u) => {
            validate_text(&u.upload_id, "upload_id", 128)?;
            if !matches!(u.media_type.as_str(), "image/png" | "image/jpeg")
                || u.sha256.len() != 32
                || u.total_bytes == 0
                || u.total_bytes > MAX_ATTACHMENT_IMAGE_BYTES
                || v.offset + v.length != u.total_bytes
            {
                return Err(ProtocolError::InvalidField("resource_upload"));
            }
        }
        pb::desktop_prepare_transfer::Resource::Image(i) => {
            validate_text(&i.image_id, "image_id", 256)?;
            SessionAddress::try_from(
                i.session
                    .clone()
                    .ok_or(ProtocolError::InvalidField("session"))?,
            )?;
        }
    }
    Ok(())
}
impl From<ResourceTransfer> for pb::DesktopResourceTransfer {
    fn from(v: ResourceTransfer) -> Self {
        use pb::desktop_resource_transfer::Operation;
        Self {
            operation: Some(match v {
                ResourceTransfer::Prepare(v) => Operation::Prepare(*v),
                ResourceTransfer::Cancel { transfer_id } => {
                    Operation::Cancel(pb::DesktopCancelTransfer { transfer_id })
                }
            }),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResourcePrepared(pub pb::DesktopResourcePrepared);
impl TryFrom<pb::DesktopResourcePrepared> for ResourcePrepared {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopResourcePrepared) -> Result<Self, Self::Error> {
        let g = v
            .grant
            .as_ref()
            .ok_or(ProtocolError::InvalidField("grant"))?;
        validate_text(&g.transfer_id, "transfer_id", 128)?;
        validate_text(&g.request_id, "request_id", 256)?;
        validate_text(&g.epoch, "epoch", 256)?;
        validate_text(&g.resource_id, "resource_id", 256)?;
        if g.grant.len() != 32
            || g.sha256.len() != 32
            || g.length == 0
            || g.total_bytes > MAX_ATTACHMENT_IMAGE_BYTES
            || g.offset
                .checked_add(g.length)
                .is_none_or(|end| end > g.total_bytes)
            || !matches!(
                pb::PeerTransferDirection::try_from(g.direction),
                Ok(pb::PeerTransferDirection::Upload | pb::PeerTransferDirection::Download)
            )
        {
            return Err(ProtocolError::InvalidField("grant"));
        }
        if g.direction == pb::PeerTransferDirection::Download as i32 {
            SessionAddress::try_from(
                v.session
                    .clone()
                    .ok_or(ProtocolError::InvalidField("session"))?,
            )?;
            super::ImageReference::try_from(
                v.image
                    .clone()
                    .ok_or(ProtocolError::InvalidField("image"))?,
            )?;
        }
        Ok(Self(v))
    }
}
