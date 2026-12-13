//! The side panel beside the chat, and its preview of the file a link points to: the Host
//! reads the file (`ReadFilePreview`, and an image file's bytes with
//! `ReadFilePreviewImage`); the desktop parses its Markdown and colors its text. A reply to a
//! read asked before the last one is dropped.

use super::State;
use crate::hosts::{OperationStatus, Ticket};
use meerkat_presentation::markdown::Block;
use meerkat_protocol::view::{ClientOperation, ClientReplyPayload, HostId, SessionAddress};
use std::sync::Arc;

/// What the side panel beside the chat shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Panel {
    /// The diffs of a run's file changes, in activity order.
    Files {
        files: Vec<meerkat_protocol::view::FileChange>,
    },
    /// The background agents of the session shown; `focus` is the `tool_use_id` of the
    /// Agent call to bring into view.
    Agents { focus: Option<String> },
    /// The file a link points to.
    Preview(PreviewPanel),
}

/// What a link points to, as the Host read it and the desktop parsed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub path: String,
    pub lines: Option<meerkat_presentation::links::Lines>,
    pub content: PreviewContent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewContent {
    /// Markdown read whole and small enough to render.
    Markdown {
        text: String,
        blocks: Vec<Block>,
    },
    /// Any other text, colored as its language.
    Text {
        text: String,
        tokens: Vec<(
            std::ops::Range<usize>,
            meerkat_presentation::highlight::Token,
        )>,
        truncated: bool,
        large_markdown: bool,
    },
    /// An image file: its bytes once read, `None` meanwhile.
    Image(Option<meerkat_presentation::images::Image>),
    Directory,
    Binary,
    Missing,
    Failed(String),
}

/// The side panel's preview of the file a link points to, read by the Host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewPanel {
    /// Tells this preview's views apart from the last one's.
    pub request: u64,
    pub host_id: HostId,
    /// The session whose folder the link is found from.
    pub session: SessionAddress,
    /// The read asked last; an answer to another is stale.
    pub ticket: Option<Ticket>,
    /// The read of an image file's bytes, once the preview said it is one.
    pub image_ticket: Option<Ticket>,
    pub target: String,
    pub base: String,
    /// `None` while the Host reads.
    pub preview: Option<Arc<Preview>>,
    /// Where each line of the text starts, in bytes; as many as there are lines.
    pub line_starts: Vec<usize>,
    /// A Markdown preview shows its source.
    pub source: bool,
    /// The target and base of each file left by following a link inside the preview.
    pub back: Vec<(String, String)>,
}

/// Where each line of `text` starts: 0, then after each `\n` that is not the last byte.
fn line_starts(text: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(
            text.match_indices('\n')
                .map(|(at, _)| at + 1)
                .filter(|&start| start < text.len()),
        )
        .collect()
}

/// `target` found from `base`: a relative path joined to it, anything else as written (the
/// Host finds a relative one without a base from the session's folder).
pub(crate) fn from_folder(target: &str, base: &str) -> String {
    use meerkat_presentation::links::{Target, classify};
    let windows_path = |path: &str| {
        path.starts_with('\\')
            || matches!(path.as_bytes(), [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic())
    };
    let relative = matches!(classify(target), Target::File(_))
        && !target.starts_with(['/', '~'])
        && !target.starts_with("file:")
        && !windows_path(target);
    if relative && !base.is_empty() {
        // The base belongs to the Host, whose path syntax may differ from this desktop's.
        if windows_path(base) {
            format!(r"{}\{target}", base.trim_end_matches(['/', '\\']))
        } else {
            format!("{}/{target}", base.trim_end_matches('/'))
        }
    } else {
        target.to_owned()
    }
}

#[cfg(test)]
#[test]
fn preview_links_use_the_hosts_path_syntax() {
    assert_eq!(from_folder("b.md", "/p/docs"), "/p/docs/b.md");
    assert_eq!(from_folder("b:5", "/"), "/b:5");
    assert_eq!(from_folder("b.md", r"C:\docs"), r"C:\docs\b.md");
    assert_eq!(
        from_folder("b.md", r"\\server\share"),
        r"\\server\share\b.md"
    );
    assert_eq!(from_folder(r"C:\b.md", "/p/docs"), r"C:\b.md");
}

/// `preview` as the panel shows it: its text parsed or colored here.
pub(crate) fn parsed_preview(preview: &meerkat_protocol::view::FilePreview) -> Preview {
    use meerkat_protocol::view::{FilePreviewContent, PreviewTextFormat, PreviewUnavailable};
    let content = match &preview.content {
        FilePreviewContent::Text(text) if text.format == PreviewTextFormat::Markdown => {
            PreviewContent::Markdown {
                blocks: meerkat_presentation::markdown::parse(&text.text),
                text: text.text.clone(),
            }
        }
        FilePreviewContent::Text(text) => PreviewContent::Text {
            tokens: meerkat_presentation::highlight::highlight(&text.language, &text.text),
            text: text.text.clone(),
            truncated: text.truncated,
            large_markdown: text.large_markdown,
        },
        FilePreviewContent::Image(_) => PreviewContent::Image(None),
        FilePreviewContent::Unavailable(PreviewUnavailable::Directory) => PreviewContent::Directory,
        FilePreviewContent::Unavailable(PreviewUnavailable::Missing) => PreviewContent::Missing,
        FilePreviewContent::Unavailable(_) => PreviewContent::Binary,
        FilePreviewContent::Failed(failure) => PreviewContent::Failed(failure.message.clone()),
    };
    Preview {
        path: preview.path.clone(),
        lines: preview
            .lines
            .as_ref()
            .map(|lines| meerkat_presentation::links::Lines {
                start: lines.start as usize,
                end: lines.end as usize,
            }),
        content,
    }
}

impl State {
    /// Shows `target` in the side panel, found from `base` (a link inside a preview) or
    /// from the session's folder, asking the Host to read it.
    pub(super) fn preview(
        &mut self,
        target: String,
        base: Option<String>,
        back: Vec<(String, String)>,
    ) {
        let Some(shown) = self.shown() else {
            return;
        };
        let Some(session) = shown
            .address
            .or(shown.draft.and_then(|d| d.origin.source()))
        else {
            return;
        };
        let (host_id, session) = (shown.host_id.clone(), session.clone());
        // Only this machine's files open in its apps.
        if !self.apps_asked && self.is_local(&host_id) {
            self.apps_asked = true;
            self.apps_lookup = true;
        }
        let base = base.unwrap_or_default();
        let operation = ClientOperation::ReadFilePreview {
            session: session.clone(),
            target: from_folder(&target, &base),
        };
        let ticket = self.hosts.submit(&host_id, operation).ok();
        self.preview_requests += 1;
        self.panel = Some(Panel::Preview(PreviewPanel {
            request: self.preview_requests,
            host_id,
            session,
            ticket,
            image_ticket: None,
            target,
            base,
            preview: None,
            line_starts: Vec::new(),
            source: false,
            back,
        }));
    }

    /// What a file read came to, unless another read was asked since.
    pub(super) fn preview_replied(
        &mut self,
        host_id: &HostId,
        ticket: Ticket,
        payload: Option<Arc<ClientReplyPayload>>,
    ) {
        let failure = match self.hosts.operation(ticket).map(|r| &r.status) {
            Some(OperationStatus::Failed(failure)) => failure.message.clone(),
            _ => "not read".to_owned(),
        };
        let Some(Panel::Preview(open)) = &mut self.panel else {
            return;
        };
        if open.host_id != *host_id {
            return;
        }
        if open.image_ticket == Some(ticket) {
            open.image_ticket = None;
            if let Some(preview) = &mut open.preview {
                Arc::make_mut(preview).content = match payload.as_deref() {
                    Some(ClientReplyPayload::Image(image)) => PreviewContent::Image(Some(
                        meerkat_presentation::images::Image::from_bytes(image.data.clone().into()),
                    )),
                    _ => PreviewContent::Failed(failure),
                };
            }
            return;
        }
        if open.ticket != Some(ticket) {
            return;
        }
        open.ticket = None;
        let preview = match payload.as_deref() {
            Some(ClientReplyPayload::FilePreview(preview)) => parsed_preview(preview),
            _ => Preview {
                path: open.target.clone(),
                lines: None,
                content: PreviewContent::Failed(failure),
            },
        };
        open.line_starts = match &preview.content {
            PreviewContent::Markdown { text, .. } | PreviewContent::Text { text, .. } => {
                line_starts(text)
            }
            _ => Vec::new(),
        };
        // The line of a Markdown file shows in its source.
        open.source =
            matches!(preview.content, PreviewContent::Markdown { .. }) && preview.lines.is_some();
        let image = matches!(preview.content, PreviewContent::Image(_));
        open.preview = Some(Arc::new(preview));
        if image {
            let operation = ClientOperation::ReadFilePreviewImage {
                session: open.session.clone(),
                target: from_folder(&open.target, &open.base),
            };
            let host = open.host_id.clone();
            let asked = self.hosts.submit(&host, operation).ok();
            if let Some(Panel::Preview(open)) = &mut self.panel {
                open.image_ticket = asked;
            }
        }
    }
}
