use super::super::{ProtocolError, validate_text};
use super::{NoticeLocation, WorktreeAvailability};
use crate::v1 as pb;
display_enum!(
    SessionOriginKind,
    pb::SessionKind,
    [Owned, Shared, External, History]
);
display_enum!(
    DirectoryClass,
    pb::DesktopDirectoryClass,
    [Project, Documents, Temporary, Other]
);
display_enum!(
    TaskPlanStatus,
    pb::PlanStatus,
    [Pending, InProgress, Completed]
);
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionPresentation {
    pub kind: SessionOriginKind,
    pub location: NoticeLocation,
    pub live_since_ms: Option<i64>,
    pub cwd_availability: WorktreeAvailability,
    pub directory_class: DirectoryClass,
    pub host_terminal_available: bool,
    pub started: bool,
    pub closed: bool,
    pub ended: bool,
    pub elsewhere: bool,
    pub forked: bool,
    pub fork_offer: bool,
    pub replying: bool,
}
impl TryFrom<pb::DesktopSessionPresentation> for SessionPresentation {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopSessionPresentation) -> Result<Self, Self::Error> {
        Ok(Self {
            kind: v.kind.into(),
            location: v
                .location
                .ok_or(ProtocolError::InvalidField("session_location"))?
                .try_into()?,
            live_since_ms: v.live_since_ms,
            cwd_availability: v.cwd_availability.into(),
            directory_class: v.directory_class.into(),
            host_terminal_available: v.host_terminal_available,
            started: v.started,
            closed: v.closed,
            ended: v.ended,
            elsewhere: v.elsewhere,
            forked: v.forked,
            fork_offer: v.fork_offer,
            replying: v.replying,
        })
    }
}
impl From<SessionPresentation> for pb::DesktopSessionPresentation {
    fn from(v: SessionPresentation) -> Self {
        Self {
            kind: v.kind.into(),
            location: Some(v.location.into()),
            live_since_ms: v.live_since_ms,
            cwd_availability: v.cwd_availability.into(),
            directory_class: v.directory_class.into(),
            host_terminal_available: v.host_terminal_available,
            started: v.started,
            closed: v.closed,
            ended: v.ended,
            elsewhere: v.elsewhere,
            forked: v.forked,
            fork_offer: v.fork_offer,
            replying: v.replying,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskPlanStep {
    pub text: String,
    pub status: TaskPlanStatus,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskPlan {
    pub steps: Vec<TaskPlanStep>,
}
impl TryFrom<pb::Plan> for TaskPlan {
    type Error = ProtocolError;
    fn try_from(v: pb::Plan) -> Result<Self, Self::Error> {
        if v.steps.len() > 50 {
            return Err(ProtocolError::InvalidField("plan_steps"));
        }
        let steps = v
            .steps
            .into_iter()
            .map(|s| {
                validate_text(&s.text, "plan_step", 800)?;
                if s.text.chars().count() > 200 {
                    return Err(ProtocolError::InvalidField("plan_step_text"));
                }
                Ok(TaskPlanStep {
                    text: s.text,
                    status: s.status.into(),
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self { steps })
    }
}
impl From<TaskPlan> for pb::Plan {
    fn from(v: TaskPlan) -> Self {
        Self {
            steps: v
                .steps
                .into_iter()
                .map(|s| pb::PlanStep {
                    text: s.text,
                    status: s.status.into(),
                })
                .collect(),
        }
    }
}
