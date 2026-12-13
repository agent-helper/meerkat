//! What the user writes in each conversation before it goes: the desktop's composers, kept
//! by what the main window shows (`state::sessions::Selection`). The Host never reads them;
//! a draft goes as the input of a protocol request, and comes back to its composer if that
//! request does not go.

use meerkat_presentation::{images::Image, language::Locale};
use meerkat_protocol::view::OperationFailure;

/// What a draft sends: its text as typed and its images.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Prompt {
    pub text: String,
    pub images: Vec<Image>,
}

impl Prompt {
    /// This prompt followed by `later`: the texts a blank line apart, the images in turn.
    pub fn then(mut self, later: Prompt) -> Prompt {
        self.text = match (self.text.is_empty(), later.text.is_empty()) {
            (_, true) => self.text,
            (true, false) => later.text,
            (false, false) => format!("{}\n\n{}", self.text, later.text),
        };
        self.images.extend(later.images);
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

/// A conversation's composer: the draft, its images, and what the composer says of them and
/// of what it sent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Composer {
    pub draft: String,
    /// Images attached to the draft, sent with it.
    pub images: Vec<Image>,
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
        preparing: Vec::new(),
        attach_error: None,
        editing: None,
        notice: None,
    };

    /// Whether the draft has nothing to send: no text but blanks, and no image.
    pub fn is_empty(&self) -> bool {
        self.draft.trim().is_empty() && self.images.is_empty()
    }
    /// Takes the draft away, its text as typed and its images. Images on their way, and
    /// what the last attach said, stay.
    pub fn take(&mut self) -> Prompt {
        Prompt {
            text: std::mem::take(&mut self.draft),
            images: std::mem::take(&mut self.images),
        }
    }
    /// Puts `prompt` back in the draft, ahead of what is there: its text before the text,
    /// its images before the images. An image that cannot be read cannot be sent again,
    /// and stays out.
    pub fn put_back(&mut self, mut prompt: Prompt) {
        prompt.images.retain(|image| image.data.is_some());
        let draft = self.take();
        let Prompt { text, images } = prompt.then(draft);
        self.draft = text;
        self.images = images;
    }
    /// Adds what was written apart in `later` (for a conversation not open yet) after what
    /// is here: its text after the text, its images after the images. Its images on their
    /// way come here, and so does what its last attach said.
    pub fn append(&mut self, later: Composer) {
        let draft = self.take().then(Prompt {
            text: later.draft,
            images: later.images,
        });
        self.draft = draft.text;
        self.images = draft.images;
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
}
