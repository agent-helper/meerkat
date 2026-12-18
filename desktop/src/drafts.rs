//! What the user writes in each conversation before it goes: the desktop's composers, kept
//! by what the main window shows (`state::sessions::Selection`). The Host never reads them;
//! a draft goes as the input of a protocol request, and comes back to its composer if that
//! request does not go.

use meerkat_presentation::{images::Image, language::Locale};
use meerkat_protocol::view::OperationFailure;

/// Where a context reference attached to a composer draft came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReferenceSource {
    /// A message or excerpt from a conversation transcript.
    Message { role: String, message_id: u64 },
    /// A file or diff excerpt from a project or worktree.
    File {
        project_root: String,
        path: String,
        /// 1-based inclusive line range, when known.
        lines: Option<(usize, usize)>,
        is_diff: bool,
    },
    /// A saved review annotation (RM-008).
    Annotation {
        annotation_id: u64,
        project_root: String,
        path: String,
        lines: Option<(usize, usize)>,
        is_diff: bool,
    },
}

/// A quoted context item attached to a composer draft before sending.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextReference {
    pub id: u64,
    pub source: ReferenceSource,
    /// Quoted excerpt text (code, document lines, or message snippet).
    pub excerpt: String,
    /// Optional review note attached to the excerpt.
    pub comment: Option<String>,
}

impl ContextReference {
    /// Short human-readable label for a composer reference chip.
    pub fn label(&self, locale: Locale) -> String {
        match &self.source {
            ReferenceSource::Message { role, message_id } => match locale {
                Locale::English => format!("Quote · {role} #{message_id}"),
                Locale::Chinese => format!("引用 · {role} #{message_id}"),
            },
            ReferenceSource::File {
                path,
                lines,
                is_diff,
                ..
            } => {
                let loc = format_path_lines(path, *lines);
                if *is_diff {
                    match locale {
                        Locale::English => format!("Diff · {loc}"),
                        Locale::Chinese => format!("变更 · {loc}"),
                    }
                } else {
                    loc
                }
            }
            ReferenceSource::Annotation { path, lines, .. } => {
                let loc = format_path_lines(path, *lines);
                match locale {
                    Locale::English => format!("Note · {loc}"),
                    Locale::Chinese => format!("批注 · {loc}"),
                }
            }
        }
    }

    /// Formats this reference as Markdown text prepended to the user prompt when sent.
    pub fn format_for_prompt(&self) -> String {
        let excerpt = self.excerpt.trim_end();
        match &self.source {
            ReferenceSource::Message { role, message_id } => {
                let quoted = excerpt
                    .lines()
                    .map(|line| format!("> {line}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                let mut out = format!("[Quoted {role} message #{message_id}]\n{quoted}");
                if let Some(comment) = self
                    .comment
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    out.push_str(&format!("\nNote: {comment}"));
                }
                out
            }
            ReferenceSource::File {
                path,
                lines,
                is_diff,
                ..
            } => {
                let loc = format_path_lines(path, *lines);
                let kind = if *is_diff { "Diff" } else { "File" };
                let fence = if *is_diff { "diff" } else { "" };
                let mut out = format!("[{kind}: {loc}]\n```{fence}\n{excerpt}\n```");
                if let Some(comment) = self
                    .comment
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    out.push_str(&format!("\nNote: {comment}"));
                }
                out
            }
            ReferenceSource::Annotation {
                path,
                lines,
                is_diff,
                ..
            } => {
                let loc = format_path_lines(path, *lines);
                let kind = if *is_diff {
                    "Diff review comment"
                } else {
                    "Review comment"
                };
                let fence = if *is_diff { "diff" } else { "" };
                let mut out = format!("[{kind}: {loc}]\n```{fence}\n{excerpt}\n```");
                if let Some(comment) = self
                    .comment
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    out.push_str(&format!("\nComment: {comment}"));
                }
                out
            }
        }
    }
}

fn format_path_lines(path: &str, lines: Option<(usize, usize)>) -> String {
    let short = path
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(path);
    match lines {
        Some((start, end)) if start == end => format!("{short}:{start}"),
        Some((start, end)) => format!("{short}:{start}-{end}"),
        None => short.to_owned(),
    }
}

/// What a draft sends: its text as typed, its images, and any attached context references.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Prompt {
    pub text: String,
    pub images: Vec<Image>,
    pub references: Vec<ContextReference>,
}

impl Prompt {
    /// Returns the final text sent to the Host: formatted references (if any) followed by
    /// the typed body.
    pub fn assembled_text(&self) -> String {
        if self.references.is_empty() {
            return self.text.clone();
        }
        let mut parts: Vec<String> = self
            .references
            .iter()
            .map(ContextReference::format_for_prompt)
            .collect();
        let body = self.text.trim();
        if !body.is_empty() {
            parts.push(body.to_owned());
        }
        parts.join("\n\n")
    }

    /// This prompt followed by `later`: the texts a blank line apart, the images and
    /// references in turn.
    pub fn then(mut self, later: Prompt) -> Prompt {
        self.text = match (self.text.is_empty(), later.text.is_empty()) {
            (_, true) => self.text,
            (true, false) => later.text,
            (false, false) => format!("{}\n\n{}", self.text, later.text),
        };
        self.images.extend(later.images);
        self.references.extend(later.references);
        self
    }
}

/// An attachment on its way to a draft, read and made fit to send off the UI thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preparing {
    /// The `ImageJob` reading it.
    pub job: u64,
    /// Its width and height, when known before it is read: pasted pixels.
    pub size: Option<[u32; 2]>,
}

/// Why images were left out of a draft, or why a draft was not sent with them; localized
/// when drawn.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AttachError {
    /// More than [`MAX_COUNT`](meerkat_presentation::images::MAX_COUNT) images.
    pub too_many: bool,
    /// Files that are not PNG or JPEG, by name.
    pub unsupported: Vec<String>,
    /// Images that could not be read, by name (empty for pasted pixels), and why.
    pub unreadable: Vec<(String, String)>,
}

impl AttachError {
    pub fn too_many() -> Self {
        Self {
            too_many: true,
            ..Self::default()
        }
    }
    /// One line for each kind of problem; one for each image that could not be read.
    pub fn text(&self, locale: Locale) -> String {
        use meerkat_presentation::images::MAX_COUNT;
        let mut lines = Vec::new();
        if self.too_many {
            lines.push(match locale {
                Locale::English => format!("Up to {MAX_COUNT} images per message"),
                Locale::Chinese => format!("每条消息最多 {MAX_COUNT} 张图片"),
            });
        }
        if !self.unsupported.is_empty() {
            lines.push(match locale {
                Locale::English => format!(
                    "Only PNG and JPEG images can be sent: {}",
                    self.unsupported.join(", ")
                ),
                Locale::Chinese => format!("只支持 PNG 和 JPEG：{}", self.unsupported.join("、")),
            });
        }
        for (name, error) in &self.unreadable {
            let name = match name.as_str() {
                "" => locale.text("the pasted image", "粘贴的图片"),
                name => name,
            };
            lines.push(match locale {
                Locale::English => format!("Cannot read {name}: {error}"),
                Locale::Chinese => format!("无法读取 {name}：{error}"),
            });
        }
        lines.join("\n")
    }
}

/// What the composer says of the last draft it sent, until the draft changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    /// The Host turned the request down; the draft is back.
    Refused(OperationFailure),
    /// What the draft acted on changed meanwhile (`revision_conflict`); the draft is back.
    Changed,
    /// The request reached the Host and its reply was lost: it may have gone. The draft is
    /// back, to be sent again only if it did not.
    Unknown,
    /// The Host was not reachable; nothing went.
    Offline,
}

/// A conversation's composer: the draft, its images, its context references, and what the
/// composer says of them and of what it sent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Composer {
    pub draft: String,
    /// Images attached to the draft, sent with it.
    pub images: Vec<Image>,
    /// Context references (quoted messages, file snippets, review annotations) sent with the draft.
    pub references: Vec<ContextReference>,
    /// Images on their way to the draft, read and made fit to send off the UI thread; the
    /// draft is not sent until they are in.
    pub preparing: Vec<Preparing>,
    /// Why the last images attached were not all added, or why the draft was not sent.
    pub attach_error: Option<AttachError>,
    /// The queued message the draft edits: sending it changes that message in its place.
    pub editing: Option<String>,
    /// What the composer says of what it sent, until the draft changes.
    pub notice: Option<Notice>,
}

impl Composer {
    /// None at all, for a conversation whose composer was never written to.
    pub const EMPTY: Composer = Composer {
        draft: String::new(),
        images: Vec::new(),
        references: Vec::new(),
        preparing: Vec::new(),
        attach_error: None,
        editing: None,
        notice: None,
    };

    /// Whether the draft has nothing to send: no text but blanks, no image, and no reference.
    pub fn is_empty(&self) -> bool {
        self.draft.trim().is_empty() && self.images.is_empty() && self.references.is_empty()
    }
    /// Takes the draft away, its text as typed, its images, and its references. Images on
    /// their way, and what the last attach said, stay.
    pub fn take(&mut self) -> Prompt {
        Prompt {
            text: std::mem::take(&mut self.draft),
            images: std::mem::take(&mut self.images),
            references: std::mem::take(&mut self.references),
        }
    }
    /// Puts `prompt` back in the draft, ahead of what is there: its text before the text,
    /// its images before the images, its references before the references. An image that
    /// cannot be read cannot be sent again, and stays out.
    pub fn put_back(&mut self, mut prompt: Prompt) {
        prompt.images.retain(|image| image.data.is_some());
        let draft = self.take();
        let Prompt {
            text,
            images,
            references,
        } = prompt.then(draft);
        self.draft = text;
        self.images = images;
        self.references = references;
    }
    /// Adds what was written apart in `later` (for a conversation not open yet) after what
    /// is here: its text after the text, its images after the images, its references after
    /// the references. Its images on their way come here, and so does what its last attach said.
    pub fn append(&mut self, later: Composer) {
        let draft = self.take().then(Prompt {
            text: later.draft,
            images: later.images,
            references: later.references,
        });
        self.draft = draft.text;
        self.images = draft.images;
        self.references = draft.references;
        self.preparing.extend(later.preparing);
        if later.attach_error.is_some() {
            self.attach_error = later.attach_error;
        }
    }
    /// The user changed the draft: what the composer said is past. An emptied draft no
    /// longer edits a queued message.
    pub fn changed(&mut self) {
        self.notice = None;
        if self.is_empty() {
            self.editing = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(shade: u8) -> Image {
        let pixels = image::RgbaImage::from_pixel(1, 1, image::Rgba([shade, 0, 0, 255]));
        Image::from_bytes(meerkat_presentation::images::encode_png(&pixels).into())
    }

    #[test]
    fn a_prompt_put_back_goes_ahead_of_the_draft_without_images_that_cannot_be_read() {
        let mut composer = Composer {
            draft: "typed since".into(),
            images: vec![picture(2)],
            ..Composer::default()
        };
        composer.put_back(Prompt {
            text: "lost prompt".into(),
            images: vec![picture(1), Image::unavailable(b"gone")],
            references: Vec::new(),
        });
        assert_eq!(composer.draft, "lost prompt\n\ntyped since");
        assert_eq!(composer.images, [picture(1), picture(2)]);
    }

    #[test]
    fn taking_the_draft_leaves_images_on_their_way_and_what_the_attach_said() {
        let mut composer = Composer {
            draft: "  look ".into(),
            images: vec![picture(1)],
            preparing: vec![Preparing { job: 1, size: None }],
            attach_error: Some(AttachError::too_many()),
            notice: Some(Notice::Changed),
            ..Composer::default()
        };
        let prompt = composer.take();
        assert_eq!(prompt.text, "  look ", "as typed");
        assert_eq!(prompt.images, [picture(1)]);
        assert!(composer.draft.is_empty() && composer.images.is_empty());
        assert_eq!(composer.preparing.len(), 1);
        assert!(composer.attach_error.is_some() && composer.notice.is_some());
    }

    #[test]
    fn what_was_written_apart_goes_after_the_draft_with_its_images_on_their_way() {
        let mut composer = Composer {
            draft: "first".into(),
            images: vec![picture(1)],
            ..Composer::default()
        };
        composer.append(Composer {
            draft: "later".into(),
            images: vec![picture(2)],
            preparing: vec![Preparing { job: 3, size: None }],
            attach_error: Some(AttachError::too_many()),
            ..Composer::default()
        });
        assert_eq!(composer.draft, "first\n\nlater");
        assert_eq!(composer.images, [picture(1), picture(2)]);
        assert_eq!(composer.preparing, [Preparing { job: 3, size: None }]);
        assert_eq!(composer.attach_error, Some(AttachError::too_many()));
        let mut empty = Composer::default();
        empty.append(Composer {
            draft: "typed".into(),
            ..Composer::default()
        });
        assert_eq!(empty.draft, "typed");
    }

    #[test]
    fn a_change_clears_the_notice_and_an_emptied_draft_edits_no_queued_message() {
        let mut composer = Composer {
            draft: "x".into(),
            editing: Some("q-1".into()),
            notice: Some(Notice::Changed),
            ..Composer::default()
        };
        composer.changed();
        assert_eq!(composer.notice, None);
        assert_eq!(composer.editing.as_deref(), Some("q-1"));
        composer.draft = "  ".into();
        composer.changed();
        assert_eq!(composer.editing, None, "blanks alone edit nothing");
    }

    #[test]
    fn attach_errors_say_each_problem_in_both_languages() {
        let error = AttachError {
            too_many: true,
            unsupported: vec!["a.gif".into(), "b.webp".into()],
            unreadable: vec![(String::new(), "empty".into())],
        };
        assert_eq!(
            error.text(Locale::English),
            "Up to 4 images per message\nOnly PNG and JPEG images can be sent: a.gif, b.webp\nCannot read the pasted image: empty"
        );
        assert_eq!(
            error.text(Locale::Chinese),
            "每条消息最多 4 张图片\n只支持 PNG 和 JPEG：a.gif、b.webp\n无法读取 粘贴的图片：empty"
        );
    }

    #[test]
    fn context_references_assemble_into_prompt_and_survive_put_back() {
        let mut composer = Composer::default();
        assert!(composer.is_empty());

        let file_ref = ContextReference {
            id: 1,
            source: ReferenceSource::File {
                project_root: "/repo".into(),
                path: "src/main.rs".into(),
                lines: Some((10, 12)),
                is_diff: false,
            },
            excerpt: "fn main() {}".into(),
            comment: None,
        };
        let note_ref = ContextReference {
            id: 2,
            source: ReferenceSource::Annotation {
                annotation_id: 7,
                project_root: "/repo".into(),
                path: "src/lib.rs".into(),
                lines: Some((4, 4)),
                is_diff: true,
            },
            excerpt: "+let x = 1;".into(),
            comment: Some("Rename x to count".into()),
        };

        composer.references.push(file_ref.clone());
        composer.references.push(note_ref.clone());
        assert!(!composer.is_empty());

        composer.draft = "Please apply this".into();
        let prompt = composer.take();
        assert!(composer.is_empty());

        let assembled = prompt.assembled_text();
        assert!(assembled.contains("[File: main.rs:10-12]"));
        assert!(assembled.contains("fn main() {}"));
        assert!(assembled.contains("[Diff review comment: lib.rs:4]"));
        assert!(assembled.contains("Comment: Rename x to count"));
        assert!(assembled.ends_with("Please apply this"));

        composer.put_back(prompt);
        assert_eq!(composer.draft, "Please apply this");
        assert_eq!(composer.references, vec![file_ref, note_ref]);
    }
}
