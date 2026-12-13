use super::{ProtocolError, validate_text};
use crate::v1 as pb;
use std::collections::HashSet;
/// Wire ceilings; Host's advertised/runtime limits may be substantially lower.
pub const MAX_ATTACHMENT_IMAGE_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_ATTACHMENT_CHUNK_BYTES: usize = 256 * 1024;
fn media_type(value: &str) -> Result<(), ProtocolError> {
    if matches!(value, "image/png" | "image/jpeg") {
        Ok(())
    } else {
        Err(ProtocolError::InvalidField("attachment_media_type"))
    }
}
fn digest(value: &str) -> Result<(), ProtocolError> {
    if value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        Ok(())
    } else {
        Err(ProtocolError::InvalidField("attachment_sha256"))
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttachmentOperation {
    ReadCapabilities,
    Begin {
        upload_id: String,
        media_type: String,
        bytes: u64,
        sha256: String,
    },
    Put {
        upload_id: String,
        media_type: String,
        bytes: u64,
        sha256: String,
        offset: u64,
        chunk: Vec<u8>,
    },
    Delete {
        attachment_id: String,
    },
}
impl AttachmentOperation {
    pub fn requires_epoch(&self) -> bool {
        !matches!(self, Self::ReadCapabilities)
    }
}
impl TryFrom<pb::DesktopAttachmentRequest> for AttachmentOperation {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopAttachmentRequest) -> Result<Self, Self::Error> {
        use pb::desktop_attachment_request::Operation;
        Ok(
            match v
                .operation
                .ok_or(ProtocolError::InvalidField("attachment_operation"))?
            {
                Operation::ReadCapabilities(_) => Self::ReadCapabilities,
                Operation::Begin(v) => {
                    validate_text(&v.upload_id, "upload_id", 128)?;
                    media_type(&v.media_type)?;
                    digest(&v.sha256)?;
                    if v.bytes == 0 || v.bytes > MAX_ATTACHMENT_IMAGE_BYTES {
                        return Err(ProtocolError::InvalidField("attachment_bytes"));
                    }
                    Self::Begin {
                        upload_id: v.upload_id,
                        media_type: v.media_type,
                        bytes: v.bytes,
                        sha256: v.sha256,
                    }
                }
                Operation::Put(v) => {
                    validate_text(&v.upload_id, "upload_id", 128)?;
                    media_type(&v.media_type)?;
                    digest(&v.sha256)?;
                    if v.bytes == 0
                        || v.bytes > MAX_ATTACHMENT_IMAGE_BYTES
                        || v.chunk.is_empty()
                        || v.chunk.len() > MAX_ATTACHMENT_CHUNK_BYTES
                        || v.offset
                            .checked_add(v.chunk.len() as u64)
                            .is_none_or(|end| end > v.bytes)
                    {
                        return Err(ProtocolError::InvalidField("attachment_chunk"));
                    }
                    Self::Put {
                        upload_id: v.upload_id,
                        media_type: v.media_type,
                        bytes: v.bytes,
                        sha256: v.sha256,
                        offset: v.offset,
                        chunk: v.chunk,
                    }
                }
                Operation::Delete(v) => {
                    validate_text(&v.attachment_id, "attachment_id", 256)?;
                    Self::Delete {
                        attachment_id: v.attachment_id,
                    }
                }
            },
        )
    }
}
impl From<AttachmentOperation> for pb::DesktopAttachmentRequest {
    fn from(v: AttachmentOperation) -> Self {
        use pb::desktop_attachment_request::Operation;
        Self {
            operation: Some(match v {
                AttachmentOperation::ReadCapabilities => {
                    Operation::ReadCapabilities(pb::DesktopReadAttachmentCapabilities {})
                }
                AttachmentOperation::Begin {
                    upload_id,
                    media_type,
                    bytes,
                    sha256,
                } => Operation::Begin(pb::DesktopAttachmentBegin {
                    upload_id,
                    media_type,
                    bytes,
                    sha256,
                }),
                AttachmentOperation::Put {
                    upload_id,
                    media_type,
                    bytes,
                    sha256,
                    offset,
                    chunk,
                } => Operation::Put(pb::attachment_request::Put {
                    upload_id,
                    media_type,
                    bytes,
                    sha256,
                    offset,
                    chunk,
                }),
                AttachmentOperation::Delete { attachment_id } => {
                    Operation::Delete(pb::attachment_request::Delete { attachment_id })
                }
            }),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadedPhoto {
    pub id: String,
    pub media_type: String,
    pub bytes: u64,
    pub sha256: String,
    pub width: u32,
    pub height: u32,
}
impl TryFrom<pb::Photo> for UploadedPhoto {
    type Error = ProtocolError;
    fn try_from(v: pb::Photo) -> Result<Self, Self::Error> {
        validate_text(&v.id, "attachment_id", 256)?;
        media_type(&v.media_type)?;
        digest(&v.sha256)?;
        if v.bytes == 0 || v.bytes > MAX_ATTACHMENT_IMAGE_BYTES || v.width == 0 || v.height == 0 {
            return Err(ProtocolError::InvalidField("attachment_photo"));
        }
        Ok(Self {
            id: v.id,
            media_type: v.media_type,
            bytes: v.bytes,
            sha256: v.sha256,
            width: v.width,
            height: v.height,
        })
    }
}
impl From<UploadedPhoto> for pb::Photo {
    fn from(v: UploadedPhoto) -> Self {
        Self {
            id: v.id,
            media_type: v.media_type,
            bytes: v.bytes,
            sha256: v.sha256,
            width: v.width,
            height: v.height,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachmentUploadResult {
    pub attachment_id: String,
    pub next_offset: u64,
    pub photo: Option<UploadedPhoto>,
}
impl TryFrom<pb::DesktopAttachmentUploadResult> for AttachmentUploadResult {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopAttachmentUploadResult) -> Result<Self, Self::Error> {
        validate_text(&v.attachment_id, "attachment_id", 256)?;
        if v.next_offset > MAX_ATTACHMENT_IMAGE_BYTES {
            return Err(ProtocolError::InvalidField("attachment_offset"));
        }
        let photo = v.photo.map(UploadedPhoto::try_from).transpose()?;
        if photo
            .as_ref()
            .is_some_and(|p| p.id != v.attachment_id || p.bytes != v.next_offset)
        {
            return Err(ProtocolError::InvalidField("attachment_complete"));
        }
        Ok(Self {
            attachment_id: v.attachment_id,
            next_offset: v.next_offset,
            photo,
        })
    }
}
impl From<AttachmentUploadResult> for pb::DesktopAttachmentUploadResult {
    fn from(v: AttachmentUploadResult) -> Self {
        Self {
            attachment_id: v.attachment_id,
            next_offset: v.next_offset,
            photo: v.photo.map(Into::into),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachmentLimits {
    pub version: u32,
    pub media_types: Vec<String>,
    pub max_image_bytes: u64,
    pub max_message_bytes: u64,
    pub max_count: u32,
    pub chunk_bytes: u64,
    pub expires_after_seconds: u64,
    pub max_dimension: u32,
    pub max_pixels: u64,
}
impl TryFrom<pb::AttachmentCapabilities> for AttachmentLimits {
    type Error = ProtocolError;
    fn try_from(v: pb::AttachmentCapabilities) -> Result<Self, Self::Error> {
        if v.version != 1
            || v.media_types.is_empty()
            || v.media_types.len() > 16
            || v.max_image_bytes == 0
            || v.max_image_bytes > MAX_ATTACHMENT_IMAGE_BYTES
            || v.max_message_bytes == 0
            || v.max_message_bytes > MAX_ATTACHMENT_IMAGE_BYTES
            || !(1..=64).contains(&v.max_count)
            || v.chunk_bytes == 0
            || v.chunk_bytes > MAX_ATTACHMENT_CHUNK_BYTES as u64
            || v.expires_after_seconds == 0
            || v.max_dimension == 0
            || v.max_pixels == 0
        {
            return Err(ProtocolError::InvalidField("attachment_capabilities"));
        }
        let mut seen = HashSet::new();
        for media in &v.media_types {
            validate_text(media, "attachment_media_type", 128)?;
            if !seen.insert(media) {
                return Err(ProtocolError::InvalidField("duplicate_media_type"));
            }
        }
        Ok(Self {
            version: v.version,
            media_types: v.media_types,
            max_image_bytes: v.max_image_bytes,
            max_message_bytes: v.max_message_bytes,
            max_count: v.max_count,
            chunk_bytes: v.chunk_bytes,
            expires_after_seconds: v.expires_after_seconds,
            max_dimension: v.max_dimension,
            max_pixels: v.max_pixels,
        })
    }
}
impl From<AttachmentLimits> for pb::AttachmentCapabilities {
    fn from(v: AttachmentLimits) -> Self {
        Self {
            version: v.version,
            media_types: v.media_types,
            max_image_bytes: v.max_image_bytes,
            max_message_bytes: v.max_message_bytes,
            max_count: v.max_count,
            chunk_bytes: v.chunk_bytes,
            expires_after_seconds: v.expires_after_seconds,
            max_dimension: v.max_dimension,
            max_pixels: v.max_pixels,
        }
    }
}
