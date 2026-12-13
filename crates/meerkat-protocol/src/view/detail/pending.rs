use super::super::{ProtocolError, validate_text};
use super::PermissionValue;
use crate::v1 as pb;
use std::collections::HashSet;

display_enum!(
    PendingKind,
    pb::DesktopPendingKind,
    [Approval, Question, Plan]
);

display_enum!(
    ApprovalScope,
    pb::DesktopApprovalScope,
    [Rule, NetworkHost, LocalProject, SharedProject, User]
);

/// What a choice does, for the client to label in its own language; `label` is only an
/// English fallback. An unknown kind keeps its wire value and grants nothing by default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalChoiceKind {
    AllowOnce,
    /// `detail`: the folder Codex grants (may be empty) or Claude's rule.
    AllowForSession,
    /// A persistent rule; `detail` holds it.
    AllowAlways(ApprovalScope),
    Deny,
    Cancel,
    /// Codex remembers a network denial; `detail` holds the rule.
    RememberDenial,
    /// Carries out the plan in this permission mode.
    StartPlan(PermissionValue),
    /// Declines the plan; the answer may say what to change.
    KeepPlanning,
    Unknown(i32),
}

impl ApprovalChoiceKind {
    fn from_wire(kind: i32, scope: i32, start_mode: Option<i32>) -> Result<Self, ProtocolError> {
        use pb::DesktopApprovalChoiceKind as K;
        let known = K::try_from(kind).ok();
        // A plan start names the mode it starts in, and nothing else names one.
        if known.is_some() && (known == Some(K::StartPlan)) != start_mode.is_some() {
            return Err(ProtocolError::InvalidField("plan_start_mode"));
        }
        if known.is_some_and(|k| k != K::AllowAlways)
            && scope != pb::DesktopApprovalScope::Unspecified as i32
        {
            return Err(ProtocolError::InvalidField("approval_scope"));
        }
        Ok(match known {
            Some(K::AllowOnce) => Self::AllowOnce,
            Some(K::AllowForSession) => Self::AllowForSession,
            Some(K::AllowAlways) => Self::AllowAlways(scope.into()),
            Some(K::Deny) => Self::Deny,
            Some(K::Cancel) => Self::Cancel,
            Some(K::RememberDenial) => Self::RememberDenial,
            Some(K::StartPlan) => Self::StartPlan(start_mode.unwrap_or_default().into()),
            Some(K::KeepPlanning) => Self::KeepPlanning,
            Some(K::Unspecified) => Self::Unknown(0),
            None => Self::Unknown(kind),
        })
    }

    /// `(kind, scope, start_mode)` on the wire.
    fn to_wire(self) -> (i32, i32, Option<i32>) {
        use pb::DesktopApprovalChoiceKind as K;
        let plain = |kind: K| (kind as i32, 0, None);
        match self {
            Self::AllowOnce => plain(K::AllowOnce),
            Self::AllowForSession => plain(K::AllowForSession),
            Self::AllowAlways(scope) => (K::AllowAlways as i32, scope.into(), None),
            Self::Deny => plain(K::Deny),
            Self::Cancel => plain(K::Cancel),
            Self::RememberDenial => plain(K::RememberDenial),
            Self::StartPlan(mode) => (K::StartPlan as i32, 0, Some(mode.into())),
            Self::KeepPlanning => plain(K::KeepPlanning),
            // A known code named unknown on purpose stays unspecified, never that choice.
            Self::Unknown(value) => (if K::try_from(value).is_ok() { 0 } else { value }, 0, None),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovalChoice {
    pub id: String,
    pub label: String,
    pub detail: String,
    pub requires_review: bool,
    pub kind: ApprovalChoiceKind,
    /// The one choice drawn as the main button.
    pub primary: bool,
}
impl TryFrom<pb::DesktopApprovalChoice> for ApprovalChoice {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopApprovalChoice) -> Result<Self, Self::Error> {
        validate_text(&v.id, "choice_id", 256)?;
        Ok(Self {
            kind: ApprovalChoiceKind::from_wire(v.kind, v.scope, v.start_mode)?,
            id: v.id,
            label: v.label,
            detail: v.detail,
            requires_review: v.requires_review,
            primary: v.primary,
        })
    }
}
impl From<ApprovalChoice> for pb::DesktopApprovalChoice {
    fn from(v: ApprovalChoice) -> Self {
        let (kind, scope, start_mode) = v.kind.to_wire();
        Self {
            id: v.id,
            label: v.label,
            detail: v.detail,
            requires_review: v.requires_review,
            kind,
            scope,
            start_mode,
            primary: v.primary,
        }
    }
}

/// One choice an Agent offers for a question; `label` is what an answer that picks it says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestionOption {
    pub label: String,
    /// Empty when the Agent explains nothing.
    pub description: String,
}
impl From<pb::pending_question::Option> for QuestionOption {
    fn from(v: pb::pending_question::Option) -> Self {
        Self {
            label: v.label,
            description: v.description,
        }
    }
}
impl From<QuestionOption> for pb::pending_question::Option {
    fn from(v: QuestionOption) -> Self {
        Self {
            label: v.label,
            description: v.description,
        }
    }
}

/// A question an Agent waits on the user to answer, as it asked it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingQuestion {
    /// A short heading; empty when the Agent gives none.
    pub header: String,
    pub question: String,
    /// Empty when the answer is the user's own words.
    pub options: Vec<QuestionOption>,
    pub multi_select: bool,
    /// An answer may be text outside `options`.
    pub other: bool,
    /// The answer is masked as it is typed and never shown back.
    pub secret: bool,
}
impl From<pb::PendingQuestion> for PendingQuestion {
    fn from(v: pb::PendingQuestion) -> Self {
        Self {
            header: v.header,
            question: v.question,
            options: v.options.into_iter().map(Into::into).collect(),
            multi_select: v.multi_select,
            other: v.other,
            secret: v.secret,
        }
    }
}
impl From<PendingQuestion> for pb::PendingQuestion {
    fn from(v: PendingQuestion) -> Self {
        Self {
            header: v.header,
            question: v.question,
            options: v.options.into_iter().map(Into::into).collect(),
            multi_select: v.multi_select,
            other: v.other,
            secret: v.secret,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingRequest {
    pub id: String,
    pub kind: PendingKind,
    pub summary: String,
    pub detail_json: Option<String>,
    pub detail_truncated: bool,
    pub detail_cursor: Option<String>,
    pub review_token: Option<String>,
    pub choices: Vec<ApprovalChoice>,
    pub questions: Vec<PendingQuestion>,
    pub unavailable_reason: Option<String>,
}
impl TryFrom<pb::DesktopPending> for PendingRequest {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopPending) -> Result<Self, Self::Error> {
        validate_text(&v.id, "pending_id", 256)?;
        if let Some(cursor) = &v.detail_cursor {
            validate_text(cursor, "detail_cursor", 4096)?;
            if !v.detail_truncated {
                return Err(ProtocolError::InvalidField(
                    "detail_cursor_without_truncation",
                ));
            }
        }
        if let Some(token) = &v.review_token {
            validate_text(token, "review_token", 256)?;
            if v.detail_truncated {
                return Err(ProtocolError::InvalidField("truncated_review_token"));
            }
        }
        let choices: Vec<ApprovalChoice> = v
            .choices
            .into_iter()
            .map(TryInto::try_into)
            .collect::<Result<_, _>>()?;
        let mut ids = HashSet::new();
        if choices.iter().any(|c| !ids.insert(c.id.as_str())) {
            return Err(ProtocolError::InvalidField("duplicate_choice"));
        }
        if choices.iter().filter(|c| c.primary).count() > 1 {
            return Err(ProtocolError::InvalidField("duplicate_primary_choice"));
        }
        Ok(Self {
            id: v.id,
            kind: v.kind.into(),
            summary: v.summary,
            detail_json: v.detail_json,
            detail_truncated: v.detail_truncated,
            detail_cursor: v.detail_cursor,
            review_token: v.review_token,
            choices,
            questions: v.questions.into_iter().map(Into::into).collect(),
            unavailable_reason: v.unavailable_reason,
        })
    }
}
impl From<PendingRequest> for pb::DesktopPending {
    fn from(v: PendingRequest) -> Self {
        Self {
            id: v.id,
            kind: v.kind.into(),
            summary: v.summary,
            detail_json: v.detail_json,
            detail_truncated: v.detail_truncated,
            detail_cursor: v.detail_cursor,
            review_token: v.review_token,
            choices: v.choices.into_iter().map(Into::into).collect(),
            questions: v.questions.into_iter().map(Into::into).collect(),
            unavailable_reason: v.unavailable_reason,
        }
    }
}
