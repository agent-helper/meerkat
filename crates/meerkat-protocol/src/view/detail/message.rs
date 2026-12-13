use super::super::{ProtocolError, validate_text};
use crate::v1 as pb;

display_enum!(MessageRole, pb::Role, [User, Assistant]);
display_enum!(
    ReviewStatus,
    pb::ReviewStatus,
    [Reviewing, Approved, Denied, TimedOut, Aborted]
);
display_enum!(ReviewRisk, pb::ReviewRisk, [Low, Medium, High, Critical]);
display_enum!(
    ReviewKind,
    pb::ReviewKind,
    [
        Command,
        WriteStdin,
        ApplyPatch,
        NetworkAccess,
        McpToolCall,
        RequestPermissions
    ]
);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageMetadata {
    pub media_type: String,
    pub bytes: u64,
    pub width: u32,
    pub height: u32,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageReference {
    pub id: String,
    pub metadata: Option<ImageMetadata>,
}
impl TryFrom<pb::ImageRef> for ImageReference {
    type Error = ProtocolError;
    fn try_from(v: pb::ImageRef) -> Result<Self, Self::Error> {
        validate_text(&v.id, "image_id", 256)?;
        let metadata = if v.unavailable {
            if !v.media_type.is_empty() || v.bytes != 0 || v.width != 0 || v.height != 0 {
                return Err(ProtocolError::InvalidField("unavailable_image_metadata"));
            }
            None
        } else {
            validate_text(&v.media_type, "image_media_type", 128)?;
            if v.bytes == 0 || v.width == 0 || v.height == 0 {
                return Err(ProtocolError::InvalidField("image_metadata"));
            }
            Some(ImageMetadata {
                media_type: v.media_type,
                bytes: v.bytes,
                width: v.width,
                height: v.height,
            })
        };
        Ok(Self { id: v.id, metadata })
    }
}
impl From<ImageReference> for pb::ImageRef {
    fn from(v: ImageReference) -> Self {
        match v.metadata {
            Some(m) => Self {
                id: v.id,
                unavailable: false,
                media_type: m.media_type,
                bytes: m.bytes,
                width: m.width,
                height: m.height,
            },
            None => Self {
                id: v.id,
                unavailable: true,
                ..Default::default()
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub title: String,
    pub options: Vec<String>,
}
impl From<pb::questions::Item> for Question {
    fn from(v: pb::questions::Item) -> Self {
        Self {
            title: v.title,
            options: v.options,
        }
    }
}
impl From<Question> for pb::questions::Item {
    fn from(v: Question) -> Self {
        Self {
            title: v.title,
            options: v.options,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestionTarget {
    pub id: String,
    pub index: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub target: Option<QuestionTarget>,
    pub question: String,
    pub answer: String,
}
impl TryFrom<pb::answers::Answer> for Answer {
    type Error = ProtocolError;
    fn try_from(v: pb::answers::Answer) -> Result<Self, Self::Error> {
        let target = match (v.question_id, v.index) {
            (Some(id), Some(index)) => {
                validate_text(&id, "question_id", 256)?;
                Some(QuestionTarget { id, index })
            }
            (None, None) => None,
            _ => return Err(ProtocolError::InvalidField("answer_target")),
        };
        Ok(Self {
            target,
            question: v.question,
            answer: v.answer,
        })
    }
}
impl From<Answer> for pb::answers::Answer {
    fn from(v: Answer) -> Self {
        let (question_id, index) = match v.target {
            Some(t) => (Some(t.id), Some(t.index)),
            None => (None, None),
        };
        Self {
            question_id,
            index,
            question: v.question,
            answer: v.answer,
        }
    }
}
/// Text the user selected in an earlier reply for a message to address, with what they
/// said about it; a later reply names the `N`th of a message's as `:codex-annotation{index="N"}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Annotation {
    pub text: String,
    pub comment: Option<String>,
}
impl From<pb::Annotation> for Annotation {
    fn from(v: pb::Annotation) -> Self {
        Self {
            text: v.text,
            comment: v.comment,
        }
    }
}
impl From<Annotation> for pb::Annotation {
    fn from(v: Annotation) -> Self {
        Self {
            text: v.text,
            comment: v.comment,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewDetails {
    pub status: ReviewStatus,
    pub risk: ReviewRisk,
    pub rationale: Option<String>,
    pub kind: ReviewKind,
    pub action: String,
}
impl From<pb::Review> for ReviewDetails {
    fn from(v: pb::Review) -> Self {
        Self {
            status: v.status.into(),
            risk: v.risk.into(),
            rationale: v.rationale,
            kind: v.kind.into(),
            action: v.action,
        }
    }
}
impl From<ReviewDetails> for pb::Review {
    fn from(v: ReviewDetails) -> Self {
        Self {
            status: v.status.into(),
            risk: v.risk.into(),
            rationale: v.rationale,
            kind: v.kind.into(),
            action: v.action,
        }
    }
}
/// A session this one started in Claude Desktop, as its last turn ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionReportView {
    pub title: String,
    pub branch: Option<String>,
    /// What it said its turn came to; empty when it said nothing.
    pub report: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MessageNotice {
    Command {
        name: String,
        args: String,
    },
    Interrupted,
    Task(String),
    Output(String),
    Warning,
    /// Reports of the sessions this one started in Claude Desktop.
    Sessions(Vec<SessionReportView>),
    Unknown,
}
impl From<pb::Notice> for MessageNotice {
    fn from(v: pb::Notice) -> Self {
        use pb::notice::Kind;
        match v.kind {
            Some(Kind::Command(c)) => Self::Command {
                name: c.name,
                args: c.args,
            },
            Some(Kind::Interrupted(_)) => Self::Interrupted,
            Some(Kind::Task(t)) => Self::Task(t.summary),
            Some(Kind::Output(o)) => Self::Output(o.output),
            Some(Kind::Warning(_)) => Self::Warning,
            Some(Kind::Sessions(sessions)) => Self::Sessions(
                sessions
                    .reports
                    .into_iter()
                    .map(|r| SessionReportView {
                        title: r.title,
                        branch: r.branch,
                        report: r.report,
                    })
                    .collect(),
            ),
            None => Self::Unknown,
        }
    }
}
impl From<MessageNotice> for pb::Notice {
    fn from(v: MessageNotice) -> Self {
        use pb::notice::Kind;
        let kind = match v {
            MessageNotice::Command { name, args } => {
                Some(Kind::Command(pb::notice::Command { name, args }))
            }
            MessageNotice::Interrupted => Some(Kind::Interrupted(pb::notice::Interrupted {})),
            MessageNotice::Task(summary) => Some(Kind::Task(pb::notice::Task { summary })),
            MessageNotice::Output(output) => Some(Kind::Output(pb::notice::Output { output })),
            MessageNotice::Warning => Some(Kind::Warning(pb::notice::Warning {})),
            MessageNotice::Sessions(reports) => Some(Kind::Sessions(pb::notice::Sessions {
                reports: reports
                    .into_iter()
                    .map(|r| pb::notice::sessions::Report {
                        title: r.title,
                        branch: r.branch,
                        report: r.report,
                    })
                    .collect(),
            })),
            MessageNotice::Unknown => None,
        };
        Self { kind }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MessageBody {
    Plain,
    Questions { id: String, items: Vec<Question> },
    Answers(Vec<Answer>),
    Review(ReviewDetails),
    Notice(MessageNotice),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageView {
    pub role: MessageRole,
    pub text: String,
    pub images: Vec<ImageReference>,
    /// What the user picked out of earlier replies for this message; the text is the rest.
    pub annotations: Vec<Annotation>,
    pub fork_id: Option<String>,
    pub turn_start: bool,
    pub turn_end: bool,
    pub duration_ms: Option<u64>,
    pub body: MessageBody,
}
impl TryFrom<pb::Message> for MessageView {
    type Error = ProtocolError;
    fn try_from(v: pb::Message) -> Result<Self, Self::Error> {
        use pb::message::Body;
        if let Some(id) = &v.fork_id {
            validate_text(id, "fork_id", 256)?;
        }
        let body = match v.body {
            None => MessageBody::Plain,
            Some(Body::Questions(q)) => {
                validate_text(&q.id, "question_id", 256)?;
                MessageBody::Questions {
                    id: q.id,
                    items: q.items.into_iter().map(Into::into).collect(),
                }
            }
            Some(Body::Answers(a)) => MessageBody::Answers(
                a.items
                    .into_iter()
                    .map(TryInto::try_into)
                    .collect::<Result<_, _>>()?,
            ),
            Some(Body::Review(r)) => MessageBody::Review(r.into()),
            Some(Body::Notice(n)) => MessageBody::Notice(n.into()),
        };
        Ok(Self {
            role: v.role.into(),
            text: v.text,
            images: v
                .images
                .into_iter()
                .map(TryInto::try_into)
                .collect::<Result<_, _>>()?,
            annotations: v.annotations.into_iter().map(Into::into).collect(),
            fork_id: v.fork_id,
            turn_start: v.turn_start,
            turn_end: v.turn_end,
            duration_ms: v.duration_ms,
            body,
        })
    }
}
impl From<MessageView> for pb::Message {
    fn from(v: MessageView) -> Self {
        use pb::message::Body;
        let body = match v.body {
            MessageBody::Plain => None,
            MessageBody::Questions { id, items } => Some(Body::Questions(pb::Questions {
                id,
                items: items.into_iter().map(Into::into).collect(),
            })),
            MessageBody::Answers(items) => Some(Body::Answers(pb::Answers {
                items: items.into_iter().map(Into::into).collect(),
            })),
            MessageBody::Review(r) => Some(Body::Review(r.into())),
            MessageBody::Notice(n) => Some(Body::Notice(n.into())),
        };
        Self {
            role: v.role.into(),
            text: v.text,
            images: v.images.into_iter().map(Into::into).collect(),
            annotations: v.annotations.into_iter().map(Into::into).collect(),
            fork_id: v.fork_id,
            turn_start: v.turn_start,
            turn_end: v.turn_end,
            duration_ms: v.duration_ms,
            body,
        }
    }
}
