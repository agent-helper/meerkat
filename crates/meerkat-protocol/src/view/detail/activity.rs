use super::super::{ProtocolError, validate_text};
use crate::v1 as pb;

display_enum!(
    FileChangeKind,
    pb::file_change::Change,
    [Create, Edit, Delete]
);
display_enum!(
    SubagentState,
    pb::SubagentStatus,
    [Running, Completed, Failed, Stopped]
);
display_enum!(
    ToolState,
    pb::DesktopToolState,
    [Running, Completed, Failed, Cancelled]
);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffHunk {
    pub old_start: u64,
    pub new_start: u64,
    pub lines: Vec<String>,
}
impl From<pb::Hunk> for DiffHunk {
    fn from(v: pb::Hunk) -> Self {
        Self {
            old_start: v.old_start,
            new_start: v.new_start,
            lines: v.lines,
        }
    }
}
impl From<DiffHunk> for pb::Hunk {
    fn from(v: DiffHunk) -> Self {
        Self {
            old_start: v.old_start,
            new_start: v.new_start,
            lines: v.lines,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    pub from: Option<String>,
    pub change: FileChangeKind,
    pub added: u64,
    pub removed: u64,
    pub hunks: Vec<DiffHunk>,
    pub truncated: bool,
}
impl From<pb::FileChange> for FileChange {
    fn from(v: pb::FileChange) -> Self {
        Self {
            path: v.path,
            from: v.from,
            change: v.change.into(),
            added: v.added,
            removed: v.removed,
            hunks: v.hunks.into_iter().map(Into::into).collect(),
            truncated: v.truncated,
        }
    }
}
impl From<FileChange> for pb::FileChange {
    fn from(v: FileChange) -> Self {
        Self {
            path: v.path,
            from: v.from,
            change: v.change.into(),
            added: v.added,
            removed: v.removed,
            hunks: v.hunks.into_iter().map(Into::into).collect(),
            truncated: v.truncated,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandActivity {
    pub command: String,
    pub description: Option<String>,
    pub failed: bool,
}
impl From<pb::Command> for CommandActivity {
    fn from(v: pb::Command) -> Self {
        Self {
            command: v.command,
            description: v.description,
            failed: v.failed,
        }
    }
}
impl From<CommandActivity> for pb::Command {
    fn from(v: CommandActivity) -> Self {
        Self {
            command: v.command,
            description: v.description,
            failed: v.failed,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubagentDetails {
    pub tool_use_id: String,
    pub agent_id: Option<String>,
    pub title: Option<String>,
    pub agent_type: Option<String>,
    pub background: Option<bool>,
    pub status: SubagentState,
    pub started_at_ms: Option<i64>,
    pub duration_ms: Option<u64>,
    pub total_tokens: Option<u64>,
    pub tool_count: Option<u64>,
    pub summary: Option<String>,
}
impl TryFrom<pb::Subagent> for SubagentDetails {
    type Error = ProtocolError;
    fn try_from(v: pb::Subagent) -> Result<Self, Self::Error> {
        validate_text(&v.tool_use_id, "tool_use_id", 256)?;
        if let Some(id) = &v.agent_id {
            validate_text(id, "agent_id", 256)?;
        }
        Ok(Self {
            tool_use_id: v.tool_use_id,
            agent_id: v.agent_id,
            title: v.title,
            agent_type: v.agent_type,
            background: v.background,
            status: v.status.into(),
            started_at_ms: v.started_at_ms,
            duration_ms: v.duration_ms,
            total_tokens: v.total_tokens,
            tool_count: v.tool_count,
            summary: v.summary,
        })
    }
}
impl From<SubagentDetails> for pb::Subagent {
    fn from(v: SubagentDetails) -> Self {
        Self {
            tool_use_id: v.tool_use_id,
            agent_id: v.agent_id,
            title: v.title,
            agent_type: v.agent_type,
            background: v.background,
            status: v.status.into(),
            started_at_ms: v.started_at_ms,
            duration_ms: v.duration_ms,
            total_tokens: v.total_tokens,
            tool_count: v.tool_count,
            summary: v.summary,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCall {
    pub id: String,
    pub native_id: Option<String>,
    pub native_turn_id: Option<String>,
    pub name: String,
    pub input: String,
    pub output: Option<String>,
    pub state: ToolState,
    pub output_truncated: bool,
    pub output_cursor: Option<String>,
}
impl TryFrom<pb::DesktopToolCall> for ToolCall {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopToolCall) -> Result<Self, Self::Error> {
        validate_text(&v.id, "tool_id", 256)?;
        if let Some(id) = &v.native_id {
            validate_text(id, "native_tool_id", 256)?;
        }
        if let Some(id) = &v.native_turn_id {
            validate_text(id, "native_turn_id", 256)?;
        }
        validate_text(&v.name, "tool_name", 256)?;
        if let Some(cursor) = &v.output_cursor {
            validate_text(cursor, "output_cursor", 4096)?;
            if !v.output_truncated {
                return Err(ProtocolError::InvalidField(
                    "output_cursor_without_truncation",
                ));
            }
        }
        Ok(Self {
            id: v.id,
            native_id: v.native_id,
            native_turn_id: v.native_turn_id,
            name: v.name,
            input: v.input,
            output: v.output,
            state: v.state.into(),
            output_truncated: v.output_truncated,
            output_cursor: v.output_cursor,
        })
    }
}
impl From<ToolCall> for pb::DesktopToolCall {
    fn from(v: ToolCall) -> Self {
        Self {
            id: v.id,
            native_id: v.native_id,
            native_turn_id: v.native_turn_id,
            name: v.name,
            input: v.input,
            output: v.output,
            state: v.state.into(),
            output_truncated: v.output_truncated,
            output_cursor: v.output_cursor,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActivityKind {
    File(FileChange),
    Command(CommandActivity),
    Subagent(SubagentDetails),
    Tool(ToolCall),
    Unknown,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivityStep {
    pub summary: String,
    pub kind: ActivityKind,
}
impl TryFrom<pb::DesktopActivityStep> for ActivityStep {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopActivityStep) -> Result<Self, Self::Error> {
        use pb::desktop_activity_step::Kind;
        if v.summary.trim().is_empty() {
            return Err(ProtocolError::InvalidField("activity_summary"));
        }
        let kind = match v.kind {
            Some(Kind::File(f)) => ActivityKind::File(f.into()),
            Some(Kind::Command(c)) => ActivityKind::Command(c.into()),
            Some(Kind::Subagent(a)) => ActivityKind::Subagent(a.try_into()?),
            Some(Kind::Tool(t)) => ActivityKind::Tool(t.try_into()?),
            None => ActivityKind::Unknown,
        };
        Ok(Self {
            summary: v.summary,
            kind,
        })
    }
}
impl From<ActivityStep> for pb::DesktopActivityStep {
    fn from(v: ActivityStep) -> Self {
        use pb::desktop_activity_step::Kind;
        let kind = match v.kind {
            ActivityKind::File(f) => Some(Kind::File(f.into())),
            ActivityKind::Command(c) => Some(Kind::Command(c.into())),
            ActivityKind::Subagent(a) => Some(Kind::Subagent(a.into())),
            ActivityKind::Tool(t) => Some(Kind::Tool(t.into())),
            ActivityKind::Unknown => None,
        };
        Self {
            summary: v.summary,
            kind,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivityView {
    pub after: u64,
    pub steps: Vec<ActivityStep>,
}
impl TryFrom<pb::DesktopActivity> for ActivityView {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopActivity) -> Result<Self, Self::Error> {
        Ok(Self {
            after: v.after,
            steps: v
                .steps
                .into_iter()
                .map(TryInto::try_into)
                .collect::<Result<_, _>>()?,
        })
    }
}
impl From<ActivityView> for pb::DesktopActivity {
    fn from(v: ActivityView) -> Self {
        Self {
            after: v.after,
            steps: v.steps.into_iter().map(Into::into).collect(),
        }
    }
}
