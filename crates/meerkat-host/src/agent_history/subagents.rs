//! Claude subagent activity from native history and SDK messages. Missing metrics stay unknown.
use super::activity::{Activity, Step};
use meerkat_protocol::v1 as pb;
use serde::Serialize;
use serde_json::Value;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Subagent {
    pub tool_use_id: String,
    pub agent_id: Option<String>,
    pub title: Option<String>,
    pub agent_type: Option<String>,
    pub background: Option<bool>,
    pub status: Status,
    pub started_at: Option<String>,
    pub duration_ms: Option<u64>,
    pub total_tokens: Option<u64>,
    pub tool_count: Option<u64>,
    pub summary: Option<String>,
    /// Starts another run of a finished agent: a SendMessage revival or SDK task_started.
    #[serde(skip)]
    restart: bool,
    /// Calls that started each run, newest last; events name the run they belong to.
    #[serde(skip)]
    runs: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Unknown,
    Running,
    Completed,
    Failed,
    Stopped,
}
impl Subagent {
    fn new(id: &str) -> Self {
        Self {
            tool_use_id: id.into(),
            agent_id: None,
            title: None,
            agent_type: None,
            background: None,
            status: Status::Unknown,
            started_at: None,
            duration_ms: None,
            total_tokens: None,
            tool_count: None,
            summary: None,
            restart: false,
            runs: (!id.is_empty()).then(|| id.into()).into_iter().collect(),
        }
    }
    fn merge(&mut self, next: Self) {
        // Queued completions are read after the chain, so an earlier run's may come late.
        let earlier = &self.runs[..self.runs.len().saturating_sub(1)];
        if earlier.contains(&next.tool_use_id) {
            return;
        }
        let finished = !matches!(self.status, Status::Unknown | Status::Running);
        if next.restart && finished {
            // The finished run's status, metrics and summary do not describe the new run.
            let mut run = Self::new(&self.tool_use_id);
            run.agent_id = self.agent_id.take();
            run.title = self.title.take();
            run.agent_type = self.agent_type.take();
            run.background = self.background;
            run.runs = std::mem::take(&mut self.runs);
            if !next.tool_use_id.is_empty() && run.runs.last() != Some(&next.tool_use_id) {
                run.runs.push(next.tool_use_id.clone());
            }
            *self = run;
        } else if next.status == Status::Running && finished {
            return;
        }
        macro_rules! fields {
            ($($field:ident),*) => { $(if next.$field.is_some() { self.$field = next.$field; })* };
        }
        fields!(
            agent_id,
            title,
            agent_type,
            background,
            duration_ms,
            total_tokens,
            tool_count,
            summary
        );
        if self.started_at.is_none() {
            self.started_at = next.started_at;
        }
        // A delayed launch/progress event cannot resurrect a completed task.
        if next.status != Status::Unknown
            && (next.status != Status::Running
                || matches!(self.status, Status::Unknown | Status::Running))
        {
            self.status = next.status;
        }
    }
}

/// The newest step `next` updates: its own call, else the agent it names.
fn known(activity: &[Arc<Activity>], next: &Subagent) -> Option<(usize, usize)> {
    let find = |hit: &dyn Fn(&Subagent) -> bool| {
        activity.iter().enumerate().rev().find_map(|(i, a)| {
            let j = a
                .steps
                .iter()
                .rposition(|s| matches!(s, Step::Subagent(old) if hit(old)))?;
            Some((i, j))
        })
    };
    find(&|old| !next.tool_use_id.is_empty() && old.tool_use_id == next.tool_use_id)
        // A resumed run's events name the SendMessage call; task_id still names the agent.
        .or_else(|| find(&|old| next.agent_id.is_some() && old.agent_id == next.agent_id))
}

/// Update the original activity row so launches and completion notifications count once.
pub fn push(activity: &mut Vec<Arc<Activity>>, after: usize, step: Step) {
    if let Step::Subagent(next) = &step {
        if let Some((i, j)) = known(activity, next) {
            let row = Arc::make_mut(&mut activity[i]);
            if let (Step::Subagent(old), Step::Subagent(next)) = (&mut row.steps[j], step) {
                old.merge(next);
            }
            return;
        }
        // Unmatched tool results may belong to Bash or another tool, not an agent.
        if next.title.is_none() || next.tool_use_id.is_empty() {
            return;
        }
    }
    match activity.last_mut() {
        Some(last) if last.after == after => Arc::make_mut(last).steps.push(step),
        _ => activity.push(Arc::new(Activity {
            after,
            steps: vec![step],
        })),
    }
}

fn text(value: &Value) -> Option<String> {
    value.as_str().filter(|s| !s.is_empty()).map(str::to_owned)
}
fn status(value: &str) -> Status {
    match value {
        "running" | "async_launched" => Status::Running,
        "completed" => Status::Completed,
        "failed" => Status::Failed,
        "stopped" | "killed" => Status::Stopped,
        _ => Status::Unknown,
    }
}
fn tag<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.split_once(&format!("<{key}>"))?
        .1
        .split_once(&format!("</{key}>"))
        .map(|p| p.0)
}

pub fn claude(row: &Value) -> Vec<Step> {
    // Child output stays in its own transcript; do not create nested parent activity.
    if row["isSidechain"] == true || !row["parent_tool_use_id"].is_null() {
        return vec![];
    }
    let mut updates = Vec::new();
    let mut notifications = Vec::new();
    if row["type"] == "assistant" {
        for block in row["message"]["content"].as_array().into_iter().flatten() {
            if block["type"] != "tool_use"
                || !matches!(block["name"].as_str(), Some("Agent" | "Task"))
            {
                continue;
            }
            let Some(id) = block["id"].as_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            let input = &block["input"];
            let mut agent = Subagent::new(id);
            agent.title = Some(input["description"].as_str().unwrap_or("Subagent").into());
            agent.agent_type = text(&input["subagent_type"]);
            agent.background = input["run_in_background"].as_bool();
            agent.status = Status::Running;
            agent.started_at = text(&row["timestamp"]);
            updates.push(Step::Subagent(agent));
        }
    }
    if row["type"] == "user" {
        for block in row["message"]["content"].as_array().into_iter().flatten() {
            if block["type"] != "tool_result" {
                continue;
            }
            let Some(id) = block["tool_use_id"].as_str() else {
                continue;
            };
            let result = row
                .get("toolUseResult")
                .filter(|v| v.is_object())
                .unwrap_or(&row["tool_use_result"]);
            let mut agent = Subagent::new(id);
            agent.agent_id = text(&result["agentId"]);
            agent.status = if block["is_error"] == true {
                Status::Failed
            } else if result["isAsync"] == true || result["status"] == "async_launched" {
                Status::Running
            } else if result.is_object() {
                Status::Completed
            } else {
                Status::Unknown
            };
            agent.duration_ms = result["totalDurationMs"].as_u64();
            agent.total_tokens = result["totalTokens"].as_u64();
            agent.tool_count = result["totalToolUseCount"].as_u64();
            updates.push(Step::Subagent(agent));
            // SendMessage to a finished agent runs it again; a queued message names no agent.
            let revived =
                text(&result["revivedAgentId"]).or_else(|| text(&result["resumedAgentId"]));
            if let Some(revived) =
                revived.filter(|_| block["is_error"] != true && result["success"] != false)
            {
                let mut agent = Subagent::new(id);
                agent.agent_id = Some(revived);
                agent.status = Status::Running;
                agent.started_at = text(&row["timestamp"]);
                agent.restart = true;
                updates.push(Step::Subagent(agent));
            }
        }
        // Native history may use a string or text blocks, with the CLI system prefix.
        let content = &row["message"]["content"];
        notifications.extend(content.as_str());
        notifications.extend(
            content
                .as_array()
                .into_iter()
                .flatten()
                .filter(|block| block["type"] == "text")
                .filter_map(|block| block["text"].as_str()),
        );
    }
    // Claude Code 2.1 saves completions as queued task-notification attachments instead.
    let queued = &row["attachment"];
    if row["type"] == "attachment"
        && queued["type"] == "queued_command"
        && queued["commandMode"] == "task-notification"
    {
        notifications.extend(queued["prompt"].as_str());
    }
    // The queue gets it first; the attachment waits until the main session takes it.
    if row["type"] == "queue-operation" && row["operation"] == "enqueue" {
        notifications.extend(row["content"].as_str());
    }
    for text in notifications {
        let text = text.trim_start();
        if !(text.starts_with("<task-notification>")
            || text.starts_with("[SYSTEM NOTIFICATION - NOT USER INPUT]"))
        {
            continue;
        }
        let Some(body) = tag(text, "task-notification") else {
            continue;
        };
        let Some(id) = tag(body, "tool-use-id").filter(|s| !s.is_empty()) else {
            continue;
        };
        let mut agent = Subagent::new(id);
        agent.agent_id = tag(body, "task-id").map(str::to_owned);
        agent.status = status(tag(body, "status").unwrap_or_default());
        agent.summary = tag(body, "summary").map(str::to_owned);
        if let Some(usage) = tag(body, "usage") {
            let number = |key| tag(usage, key).and_then(|s| s.trim().parse::<u64>().ok());
            agent.duration_ms = number("duration_ms");
            agent.total_tokens = number("subagent_tokens").or_else(|| number("total_tokens"));
            agent.tool_count = number("tool_uses");
        }
        updates.push(Step::Subagent(agent));
    }
    if row["type"] == "system"
        && matches!(
            row["subtype"].as_str(),
            Some("task_started" | "task_progress" | "task_notification" | "task_updated")
        )
    {
        // Later SDK events can omit tool_use_id; task_id then links to a known agent.
        let mut agent = Subagent::new(row["tool_use_id"].as_str().unwrap_or_default());
        agent.agent_id = text(&row["task_id"]);
        if row["subtype"] == "task_started" && row["task_type"] == "local_agent" {
            agent.title = Some(row["description"].as_str().unwrap_or("Subagent").into());
        }
        // Launches precede notifications in the stream, so a start after one is a new run.
        agent.restart = row["subtype"] == "task_started";
        let data = if row["subtype"] == "task_updated" {
            &row["patch"]
        } else {
            row
        };
        agent.status = if matches!(
            row["subtype"].as_str(),
            Some("task_notification" | "task_updated")
        ) {
            status(data["status"].as_str().unwrap_or_default())
        } else {
            Status::Running
        };
        agent.duration_ms = data["usage"]["duration_ms"].as_u64();
        agent.total_tokens = data["usage"]["total_tokens"].as_u64();
        agent.tool_count = data["usage"]["tool_uses"].as_u64();
        agent.summary = text(&data["summary"]);
        updates.push(Step::Subagent(agent));
    }
    updates
}

/// What a client is told of `agent`: a run recorded as going on goes on only while a
/// process runs the session (`alive`). Without one, the record can only say it was running
/// when that stopped, as desktop's views say too.
fn agent_pb(agent: &Subagent, alive: bool) -> pb::Subagent {
    use pb::SubagentStatus as S;
    let status = match agent.status {
        Status::Running if alive => S::Running,
        Status::Unknown | Status::Running => S::Unknown,
        Status::Completed => S::Completed,
        Status::Failed => S::Failed,
        Status::Stopped => S::Stopped,
    };
    pb::Subagent {
        tool_use_id: agent.tool_use_id.clone(),
        agent_id: agent.agent_id.clone(),
        title: agent.title.clone(),
        agent_type: agent.agent_type.clone(),
        background: agent.background,
        status: status as i32,
        started_at_ms: agent
            .started_at
            .as_deref()
            .and_then(crate::live::utc)
            .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|since| i64::try_from(since.as_millis()).ok()),
        duration_ms: agent.duration_ms,
        total_tokens: agent.total_tokens,
        tool_count: agent.tool_count,
        summary: agent.summary.clone(),
    }
}

/// At most this many characters of a command's first line summarize it.
const SUMMARY_CHARS: usize = 200;

/// Activity `steps` as a client is told of them, their agents settled as [`agent_pb`]
/// does. Each says what it is in its `summary`, for a client that knows no such kind.
pub fn steps(steps: &[Step], alive: bool) -> Vec<pb::Step> {
    use super::activity::Change;
    use pb::step::Kind;
    steps
        .iter()
        .map(|step| match step {
            Step::File(file) => {
                let (verb, change) = match file.change {
                    Change::Create => ("已创建", pb::file_change::Change::Create),
                    Change::Edit => ("已编辑", pb::file_change::Change::Edit),
                    Change::Delete => ("已删除", pb::file_change::Change::Delete),
                };
                pb::Step {
                    summary: format!("{verb} {}", file.path),
                    kind: Some(Kind::File(pb::FileChange {
                        path: file.path.clone(),
                        from: file.from.clone(),
                        change: change as i32,
                        added: file.added as u64,
                        removed: file.removed as u64,
                        hunks: file
                            .hunks
                            .iter()
                            .map(|hunk| pb::Hunk {
                                old_start: hunk.old_start as u64,
                                new_start: hunk.new_start as u64,
                                lines: hunk.lines.clone(),
                            })
                            .collect(),
                        truncated: file.truncated,
                    })),
                }
            }
            Step::Tool { name, input, .. } => pb::Step {
                summary: name.clone(),
                kind: Some(Kind::Tool(pb::ToolCall {
                    name: name.clone(),
                    input: input.clone(),
                })),
            },
            Step::Command(command) => pb::Step {
                summary: command
                    .command
                    .lines()
                    .find(|line| !line.trim().is_empty())
                    .unwrap_or("命令")
                    .chars()
                    .take(SUMMARY_CHARS)
                    .collect(),
                kind: Some(Kind::Command(pb::Command {
                    command: command.command.clone(),
                    description: command.description.clone(),
                    failed: command.failed,
                })),
            },
            Step::Subagent(agent) => pb::Step {
                summary: agent
                    .title
                    .as_deref()
                    .map(str::trim)
                    .filter(|title| !title.is_empty())
                    .unwrap_or("智能体任务")
                    .to_owned(),
                kind: Some(Kind::Subagent(agent_pb(agent, alive))),
            },
        })
        .collect()
}

/// Whether a background agent of `activity` was last reported running.
pub fn running(activity: &[Arc<Activity>]) -> bool {
    activity
        .iter()
        .flat_map(|a| &a.steps)
        .any(|step| matches!(step, Step::Subagent(agent) if agent.status == Status::Running))
}

/// A bounded full replacement beside message pagination/deltas. Running tasks are kept
/// first, then the newest finished tasks, so old launches remain visible to the UI.
/// Without a process running the session (`alive`), none is running.
pub fn snapshot(activity: &[Arc<Activity>], alive: bool) -> pb::Subagents {
    use prost::Message as _;
    let agents: Vec<_> = activity
        .iter()
        .flat_map(|a| &a.steps)
        .filter_map(|step| match step {
            Step::Subagent(agent) => Some(agent),
            _ => None,
        })
        .collect();
    let mut ordered = agents.iter().rev().collect::<Vec<_>>();
    ordered.sort_by_key(|a| !(alive && a.status == Status::Running));
    let mut items = Vec::new();
    let mut bytes = 0;
    for agent in ordered.into_iter().take(100) {
        let item = agent_pb(agent, alive);
        let size = item.encoded_len();
        if bytes + size > 16 * 1024 {
            continue;
        }
        bytes += size;
        items.push(item);
    }
    pb::Subagents {
        total: agents.len() as u64,
        truncated: items.len() < agents.len(),
        items,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sdk_lifecycle_merges_metrics_without_resurrecting_completed_agents() {
        let mut activity = Vec::new();
        let mut feed = |row: Value| {
            for step in claude(&row) {
                push(&mut activity, 1, step);
            }
        };
        feed(
            json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"t","name":"Task","input":{"description":"Implement"}}]}}),
        );
        feed(
            json!({"type":"system","subtype":"task_started","tool_use_id":"t","task_id":"a","task_type":"local_agent","description":"Implement"}),
        );
        feed(
            json!({"type":"system","subtype":"task_notification","tool_use_id":"t","task_id":"a","status":"completed","summary":"Done","usage":{"duration_ms":55000,"total_tokens":7400,"tool_uses":10}}),
        );
        feed(
            json!({"type":"system","subtype":"task_progress","tool_use_id":"t","task_id":"a","summary":"stale","usage":{"duration_ms":1,"total_tokens":1,"tool_uses":1}}),
        );
        assert_eq!(activity.len(), 1);
        assert_eq!(activity[0].steps.len(), 1);
        let Step::Subagent(agent) = &activity[0].steps[0] else {
            panic!()
        };
        assert_eq!(agent.status, Status::Completed);
        assert_eq!(agent.agent_id.as_deref(), Some("a"));
        assert_eq!(agent.title.as_deref(), Some("Implement"));
        assert_eq!(
            (agent.duration_ms, agent.total_tokens, agent.tool_count),
            (Some(55000), Some(7400), Some(10))
        );
    }

    #[test]
    fn sdk_snake_case_results_and_task_updates_settle_agents() {
        let mut activity = Vec::new();
        for row in [
            serde_json::json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"t","name":"Agent","input":{"description":"Review"}}]}}),
            serde_json::json!({"type":"user","tool_use_result":{"agentId":"a","totalDurationMs":42},"message":{"content":[{"type":"tool_result","tool_use_id":"t"}]}}),
        ] {
            for step in claude(&row) {
                push(&mut activity, 0, step);
            }
        }
        let Step::Subagent(agent) = &activity[0].steps[0] else {
            panic!()
        };
        assert_eq!(agent.status, Status::Completed);
        assert_eq!(agent.duration_ms, Some(42));
        for step in claude(
            &serde_json::json!({"type":"system","subtype":"task_updated","task_id":"a","patch":{"status":"failed"}}),
        ) {
            push(&mut activity, 0, step);
        }
        let Step::Subagent(agent) = &activity[0].steps[0] else {
            panic!()
        };
        assert_eq!(agent.status, Status::Failed);
    }

    #[test]
    fn resumed_agent_results_update_the_new_invocation() {
        let mut activity = Vec::new();
        for (id, duration) in [("t1", 42), ("t2", 99)] {
            for row in [
                json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":id,"name":"Agent","input":{"description":"Review"}}]}}),
                json!({"type":"user","tool_use_result":{"agentId":"a","totalDurationMs":duration},"message":{"content":[{"type":"tool_result","tool_use_id":id}]}}),
            ] {
                for step in claude(&row) {
                    push(&mut activity, 0, step);
                }
            }
        }
        let Step::Subagent(first) = &activity[0].steps[0] else {
            panic!()
        };
        let Step::Subagent(second) = &activity[0].steps[1] else {
            panic!()
        };
        assert_eq!(first.duration_ms, Some(42));
        assert_eq!(second.duration_ms, Some(99));
        assert_eq!(second.status, Status::Completed);
        for step in claude(
            &json!({"type":"system","subtype":"task_updated","task_id":"a","patch":{"status":"failed"}}),
        ) {
            push(&mut activity, 0, step);
        }
        let Step::Subagent(first) = &activity[0].steps[0] else {
            panic!()
        };
        let Step::Subagent(second) = &activity[0].steps[1] else {
            panic!()
        };
        assert_eq!(first.status, Status::Completed);
        assert_eq!(second.status, Status::Failed);
    }

    #[test]
    fn native_system_prefixed_text_blocks_report_completion_and_usage() {
        let mut activity = Vec::new();
        for row in [
            json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"t","name":"Agent","input":{"description":"Review"}}]}}),
            json!({"type":"user","message":{"content":[{"type":"text","text":"[SYSTEM NOTIFICATION - NOT USER INPUT]\nThis is an automated background-task event.\n<task-notification><task-id>a</task-id><tool-use-id>t</tool-use-id><status>completed</status><summary>Review complete</summary><usage><subagent_tokens>7400</subagent_tokens><tool_uses>10</tool_uses><duration_ms>55000</duration_ms></usage></task-notification><total_tokens>14848909 tokens left</total_tokens>"}]}}),
        ] {
            for step in claude(&row) {
                push(&mut activity, 0, step);
            }
        }
        let Step::Subagent(agent) = &activity[0].steps[0] else {
            panic!()
        };
        assert_eq!(agent.status, Status::Completed);
        assert_eq!(
            (agent.duration_ms, agent.total_tokens, agent.tool_count),
            (Some(55000), Some(7400), Some(10))
        );
    }

    #[test]
    fn unrelated_tools_and_child_messages_do_not_create_subagent_activity() {
        let mut activity = Vec::new();
        for row in [
            json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"bash","content":"ok"}]}}),
            json!({"type":"assistant","parent_tool_use_id":"outer","message":{"content":[{"type":"tool_use","id":"nested","name":"Agent","input":{"description":"Nested"}}]}}),
            json!({"type":"system","subtype":"task_started","tool_use_id":"shell","task_id":"b","task_type":"local_bash","description":"sleep"}),
            json!({"type":"user","message":{"content":"<task-notification><tool-use-id>shell</tool-use-id><task-id>b</task-id><status>completed</status></task-notification>"}}),
        ] {
            for step in claude(&row) {
                push(&mut activity, 0, step);
            }
        }
        assert!(activity.is_empty());
    }

    #[test]
    fn sync_results_and_failed_launches_update_the_original_row() {
        for failed in [false, true] {
            let mut activity = Vec::new();
            for row in [
                json!({"type":"assistant","timestamp":"2026-10-26T00:00:00Z","message":{"content":[{"type":"tool_use","id":"t","name":"Agent","input":{"description":"Review"}}]}}),
                json!({"type":"user","toolUseResult":{"totalDurationMs":42,"totalTokens":123,"totalToolUseCount":2},"message":{"content":[{"type":"tool_result","tool_use_id":"t","is_error":failed}]}}),
            ] {
                for step in claude(&row) {
                    push(&mut activity, 0, step);
                }
            }
            let Step::Subagent(agent) = &activity[0].steps[0] else {
                panic!()
            };
            assert_eq!(
                agent.status,
                if failed {
                    Status::Failed
                } else {
                    Status::Completed
                }
            );
            assert_eq!(agent.started_at.as_deref(), Some("2026-10-26T00:00:00Z"));
            // A client is told it in unix milliseconds.
            assert_eq!(agent_pb(agent, true).started_at_ms, Some(1_792_972_800_000));
            assert_eq!(agent.duration_ms, Some(42));
        }
    }
    #[test]
    fn only_explicit_resumes_restart_a_finished_agent() {
        let mut activity = Vec::new();
        let feed = |activity: &mut Vec<Arc<Activity>>, row: Value| {
            for step in claude(&row) {
                push(activity, 0, step);
            }
        };
        let status = |activity: &Vec<Arc<Activity>>| match &activity[0].steps[..] {
            [Step::Subagent(agent)] => agent.status,
            steps => panic!("one subagent step: {steps:?}"),
        };
        feed(
            &mut activity,
            json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"t","name":"Agent","input":{"description":"Review"}}]}}),
        );
        feed(
            &mut activity,
            json!({"type":"system","subtype":"task_notification","tool_use_id":"t","task_id":"a","status":"completed"}),
        );
        // A failed SendMessage, or one queued for an agent that is still running, starts nothing.
        for result in [
            json!({"type":"user","toolUseResult":{"success":false,"revivedAgentId":"a"},"message":{"content":[{"type":"tool_result","tool_use_id":"s0","is_error":true}]}}),
            json!({"type":"user","toolUseResult":{"success":true,"message":"Message queued for delivery to a"},"message":{"content":[{"type":"tool_result","tool_use_id":"s0"}]}}),
            json!({"type":"system","subtype":"task_progress","tool_use_id":"t","task_id":"a","usage":{"duration_ms":1}}),
        ] {
            feed(&mut activity, result);
            assert_eq!(status(&activity), Status::Completed);
        }
        // SDK sessions announce the new run with task_started under the SendMessage call.
        feed(
            &mut activity,
            json!({"type":"system","subtype":"task_started","tool_use_id":"s1","task_id":"a","task_type":"local_agent","description":"Review"}),
        );
        assert_eq!(status(&activity), Status::Running);
        feed(
            &mut activity,
            json!({"type":"system","subtype":"task_notification","tool_use_id":"s1","task_id":"a","status":"failed","usage":{"duration_ms":5}}),
        );
        assert_eq!(status(&activity), Status::Failed);
    }

    #[test]
    fn snapshot_keeps_running_tasks_outside_the_message_window_and_reports_omissions() {
        let mut activity = Vec::new();
        for i in 0..110 {
            let mut agent = Subagent::new(&format!("t-{i}"));
            agent.title = Some("Review".into());
            agent.status = if i == 0 {
                Status::Running
            } else {
                Status::Completed
            };
            push(&mut activity, i, Step::Subagent(agent));
        }
        let value = snapshot(&activity, true);
        assert_eq!(value.total, 110);
        assert!(value.truncated);
        assert_eq!(value.items[0].tool_use_id, "t-0");
        assert!(value.items.len() <= 100);
        use prost::Message as _;
        assert!(value.items.iter().map(|a| a.encoded_len()).sum::<usize>() <= 16 * 1024);
    }

    #[test]
    fn without_a_process_no_task_is_running() {
        let mut activity = Vec::new();
        for (id, status) in [("old", Status::Completed), ("run", Status::Running)] {
            let mut agent = Subagent::new(id);
            agent.title = Some("Review".into());
            agent.status = status;
            agent.duration_ms = Some(1000);
            push(&mut activity, 0, Step::Subagent(agent));
        }
        use pb::SubagentStatus as S;
        let alive = snapshot(&activity, true);
        assert_eq!(alive.items[0].tool_use_id, "run");
        assert_eq!(alive.items[0].status(), S::Running);
        let ended = snapshot(&activity, false);
        // None runs first: the newest comes first, as finished ones do.
        assert_eq!(ended.items[0].tool_use_id, "run");
        assert_eq!(ended.items[0].status(), S::Unknown);
        assert_eq!(ended.items[0].duration_ms, Some(1000));
        assert_eq!(ended.items[1].status(), S::Completed);
        let mut steps = activity[0].steps.clone();
        steps.push(Step::Command(super::super::activity::Command {
            command: "running".into(),
            description: None,
            failed: false,
        }));
        let agent = |step: &pb::Step| match &step.kind {
            Some(pb::step::Kind::Subagent(agent)) => agent.status(),
            other => panic!("{other:?}"),
        };
        let told = super::steps(&steps, false);
        assert_eq!(agent(&told[1]), S::Unknown);
        assert_eq!(told[1].summary, "Review");
        assert!(
            matches!(&told[2].kind, Some(pb::step::Kind::Command(c)) if c.command == "running")
        );
        assert_eq!(told[2].summary, "running");
        assert_eq!(agent(&super::steps(&steps, true)[1]), S::Running);
    }

    #[test]
    fn every_step_says_what_it_is() {
        use super::super::activity::{Change, Command, FileChange};
        let steps = super::steps(
            &[
                Step::File(FileChange::new(
                    "src/a.rs".into(),
                    None,
                    Change::Edit,
                    vec![],
                )),
                Step::File(FileChange::new("b.rs".into(), None, Change::Create, vec![])),
                Step::Command(Command {
                    command: "\ncargo test\ncargo clippy".into(),
                    description: None,
                    failed: false,
                }),
                Step::Subagent(Subagent::new("t")),
            ],
            true,
        );
        let summaries: Vec<_> = steps.iter().map(|s| s.summary.as_str()).collect();
        assert_eq!(
            summaries,
            ["已编辑 src/a.rs", "已创建 b.rs", "cargo test", "智能体任务"]
        );
        // A long command line is clipped on a character boundary.
        let long = super::steps(
            &[Step::Command(Command {
                command: "测".repeat(300),
                description: None,
                failed: false,
            })],
            true,
        );
        assert_eq!(long[0].summary, "测".repeat(200));
        let Some(pb::step::Kind::Command(command)) = &long[0].kind else {
            panic!("{:?}", long[0].kind)
        };
        assert_eq!(command.command, "测".repeat(300));
    }
}
