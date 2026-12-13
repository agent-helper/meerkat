use super::super::{OperationFailure, ProtocolError, validate_text};
use super::{ImageReference, ResourceContext, resource::context};
use crate::v1 as pb;

/// Existing Host preview reads 1 MiB raw bytes; lossy UTF-8 can expand each byte threefold.
pub const MAX_PREVIEW_TEXT_BYTES: usize = 3 * 1024 * 1024;
pub const MAX_PREVIEW_MARKDOWN_BYTES: usize = 128 * 1024;
display_enum!(
    PreviewTextFormat,
    pb::DesktopPreviewTextFormat,
    [Source, Markdown]
);
display_enum!(
    PreviewUnavailable,
    pb::DesktopPreviewUnavailable,
    [Directory, Binary, Missing]
);
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewLines {
    pub start: u64,
    pub end: u64,
}
impl TryFrom<pb::DesktopPreviewLines> for PreviewLines {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopPreviewLines) -> Result<Self, Self::Error> {
        if value.start == 0 || value.end < value.start {
            return Err(ProtocolError::InvalidField("preview_lines"));
        }
        Ok(Self {
            start: value.start,
            end: value.end,
        })
    }
}
impl From<PreviewLines> for pb::DesktopPreviewLines {
    fn from(value: PreviewLines) -> Self {
        Self {
            start: value.start,
            end: value.end,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewText {
    pub text: String,
    pub language: String,
    pub format: PreviewTextFormat,
    pub truncated: bool,
    pub large_markdown: bool,
}
impl TryFrom<pb::DesktopPreviewText> for PreviewText {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopPreviewText) -> Result<Self, Self::Error> {
        if value.text.len() > MAX_PREVIEW_TEXT_BYTES {
            return Err(ProtocolError::InvalidField("preview_text_bytes"));
        }
        if !value.language.is_empty() {
            validate_text(&value.language, "preview_language", 256)?;
        }
        let format = PreviewTextFormat::from(value.format);
        if format == PreviewTextFormat::Markdown
            && (value.truncated
                || value.large_markdown
                || value.text.len() > MAX_PREVIEW_MARKDOWN_BYTES)
        {
            return Err(ProtocolError::InvalidField("preview_markdown_format"));
        }
        Ok(Self {
            text: value.text,
            language: value.language,
            format,
            truncated: value.truncated,
            large_markdown: value.large_markdown,
        })
    }
}
impl From<PreviewText> for pb::DesktopPreviewText {
    fn from(value: PreviewText) -> Self {
        Self {
            text: value.text,
            language: value.language,
            format: value.format.into(),
            truncated: value.truncated,
            large_markdown: value.large_markdown,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilePreviewContent {
    Text(PreviewText),
    Image(ImageReference),
    Unavailable(PreviewUnavailable),
    Failed(OperationFailure),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilePreview {
    pub context: ResourceContext,
    pub path: String,
    pub lines: Option<PreviewLines>,
    pub content: FilePreviewContent,
}
impl TryFrom<pb::DesktopFilePreview> for FilePreview {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopFilePreview) -> Result<Self, Self::Error> {
        use pb::desktop_file_preview::Content;
        validate_text(&value.path, "preview_path", 32768)?;
        Ok(Self {
            context: context(value.identity, value.session)?,
            path: value.path,
            lines: value.lines.map(PreviewLines::try_from).transpose()?,
            content: match value
                .content
                .ok_or(ProtocolError::InvalidField("preview_content"))?
            {
                Content::Text(text) => FilePreviewContent::Text(text.try_into()?),
                Content::Image(image) => FilePreviewContent::Image(image.try_into()?),
                Content::Unavailable(reason) => FilePreviewContent::Unavailable(reason.into()),
                Content::Error(error) => FilePreviewContent::Failed(error.try_into()?),
            },
        })
    }
}
impl From<FilePreview> for pb::DesktopFilePreview {
    fn from(value: FilePreview) -> Self {
        use pb::desktop_file_preview::Content;
        Self {
            identity: Some(value.context.identity.into()),
            session: Some(value.context.session.into()),
            path: value.path,
            lines: value.lines.map(Into::into),
            content: Some(match value.content {
                FilePreviewContent::Text(text) => Content::Text(text.into()),
                FilePreviewContent::Image(image) => Content::Image(image.into()),
                FilePreviewContent::Unavailable(reason) => Content::Unavailable(reason.into()),
                FilePreviewContent::Failed(error) => Content::Error(error.into()),
            }),
        }
    }
}
