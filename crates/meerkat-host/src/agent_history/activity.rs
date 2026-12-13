//! Agent file edits and commands found in a session transcript, shown by the phone
//! as a tool activity summary between messages.
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Hunk lines kept per file; `added` / `removed` stay complete beyond it.
pub use meerkat_presentation::MAX_FILE_LINES;

/// Steps that happened after the first `after` messages of a transcript.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    #[serde(skip)]
    pub after: usize,
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Step {
    File(FileChange),
    Command(Command),
    Tool {
        index: i64,
        name: String,
        input: String,
        completed: bool,
        failed: bool,
    },
    Subagent(super::subagents::Subagent),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    /// Old path of a rename.
    pub from: Option<String>,
    pub change: Change,
    pub added: usize,
    pub removed: usize,
    pub hunks: Vec<Hunk>,
    /// Hunk lines were dropped to stay within `MAX_FILE_LINES`.
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Create,
    Edit,
    Delete,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hunk {
    pub old_start: usize,
    pub new_start: usize,
    /// Lines prefixed with ` `, `+` or `-`.
    pub lines: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Command {
    pub command: String,
    pub description: Option<String>,
    pub failed: bool,
}

impl FileChange {
    pub fn new(path: String, from: Option<String>, change: Change, mut hunks: Vec<Hunk>) -> Self {
        let count = |prefix: char| {
            hunks
                .iter()
                .flat_map(|hunk| &hunk.lines)
                .filter(|line| line.starts_with(prefix))
                .count()
        };
        let (added, removed) = (count('+'), count('-'));
        let mut room = MAX_FILE_LINES;
        let mut truncated = false;
        for hunk in &mut hunks {
            if hunk.lines.len() > room {
                hunk.lines.truncate(room);
                truncated = true;
            }
            room -= hunk.lines.len();
        }
        if truncated {
            hunks.retain(|hunk| !hunk.lines.is_empty());
        }
        Self {
            path,
            from,
            change,
            added,
            removed,
            hunks,
            truncated,
        }
    }

    /// A new file with `content` as every added line.
    pub fn created(path: String, content: &str) -> Self {
        let lines: Vec<String> = content.lines().map(|line| format!("+{line}")).collect();
        let hunks = if lines.is_empty() {
            Vec::new()
        } else {
            vec![Hunk {
                old_start: 0,
                new_start: 1,
                lines,
            }]
        };
        Self::new(path, None, Change::Create, hunks)
    }

    /// A removed file; only its line count is kept.
    pub fn deleted(path: String, content: &str) -> Self {
        let mut change = Self::new(path, None, Change::Delete, Vec::new());
        change.removed = content.lines().count();
        change
    }
}

/// Parses the hunks of a unified diff; file headers, `\ No newline` markers and
/// carriage returns are dropped.
pub fn unified_diff(text: &str) -> Vec<Hunk> {
    let mut hunks: Vec<Hunk> = Vec::new();
    for line in text.lines() {
        if let Some(header) = line.strip_prefix("@@") {
            if let Some((old_start, new_start)) = hunk_starts(header) {
                hunks.push(Hunk {
                    old_start,
                    new_start,
                    lines: Vec::new(),
                });
            }
            continue;
        }
        let Some(hunk) = hunks.last_mut() else {
            continue;
        };
        hunk.lines.extend(diff_line(line));
    }
    hunks
}

/// A hunk body line as the wire carries it: `" "`, `"+"` or `"-"` and the text, without
/// a trailing `\r`. Markers such as `\ No newline at end of file` are not lines.
pub(crate) fn diff_line(line: &str) -> Option<String> {
    let line = line.strip_suffix('\r').unwrap_or(line);
    match line.chars().next() {
        Some(' ' | '+' | '-') => Some(line.to_string()),
        // Editors strip the trailing space of an empty context line.
        None => Some(" ".to_string()),
        _ => None,
    }
}

/// `" -270,2 +270,6 @@ ..."` -> `(270, 270)`; the counts are optional.
fn hunk_starts(header: &str) -> Option<(usize, usize)> {
    let mut parts = header.split_whitespace();
    let start = |part: Option<&str>, sign: char| {
        part?
            .strip_prefix(sign)?
            .split(',')
            .next()?
            .parse::<usize>()
            .ok()
    };
    Some((start(parts.next(), '-')?, start(parts.next(), '+')?))
}

/// Steps of one Codex item: rollout (`FileChange`, `CommandExecution`) or app-server
/// (`fileChange`, `commandExecution`). Only edits that were written and commands that
/// ran (failed ones flagged) count.
pub fn codex_steps(item: &Value) -> Vec<Step> {
    let status = item.get("status").and_then(Value::as_str);
    match item.get("type").and_then(Value::as_str) {
        Some("FileChange" | "fileChange") if status == Some("completed") => {
            match item.get("changes") {
                Some(Value::Object(changes)) => changes
                    .iter()
                    .filter_map(|(path, change)| rollout_change(path, change))
                    .map(Step::File)
                    .collect(),
                Some(Value::Array(changes)) => changes
                    .iter()
                    .filter_map(app_server_change)
                    .map(Step::File)
                    .collect(),
                _ => Vec::new(),
            }
        }
        Some("CommandExecution" | "commandExecution") => {
            let failed = match status {
                Some("completed") => false,
                Some("failed") => true,
                _ => return Vec::new(),
            };
            command_text(item.get("command"))
                .map(|command| {
                    Step::Command(Command {
                        command,
                        description: None,
                        failed,
                    })
                })
                .into_iter()
                .collect()
        }
        _ => Vec::new(),
    }
}

fn rollout_change(path: &str, change: &Value) -> Option<FileChange> {
    let text = |key: &str| change.get(key).and_then(Value::as_str).unwrap_or("");
    match change.get("type")?.as_str()? {
        "add" => Some(FileChange::created(path.to_string(), text("content"))),
        "delete" => Some(FileChange::deleted(path.to_string(), text("content"))),
        "update" => Some(edited(
            path,
            change.get("move_path").and_then(Value::as_str),
            text("unified_diff"),
        )),
        _ => None,
    }
}

fn app_server_change(change: &Value) -> Option<FileChange> {
    let path = change.get("path")?.as_str()?;
    let kind = change.get("kind")?;
    let diff = change.get("diff").and_then(Value::as_str).unwrap_or("");
    match kind.get("type")?.as_str()? {
        "add" => Some(FileChange::created(path.to_string(), diff)),
        "delete" => Some(FileChange::deleted(path.to_string(), diff)),
        "update" => Some(edited(
            path,
            kind.get("move_path").and_then(Value::as_str),
            diff,
        )),
        _ => None,
    }
}

fn edited(path: &str, moved_to: Option<&str>, diff: &str) -> FileChange {
    let (path, from) = match moved_to {
        Some(target) if target != path => (target.to_string(), Some(path.to_string())),
        _ => (path.to_string(), None),
    };
    FileChange::new(path, from, Change::Edit, unified_diff(diff))
}

/// A shell invocation `[shell, "-lc", script]` shows the script; other arrays join with
/// spaces. App-server sends a shell-quoted string (`/bin/zsh -lc '…'`), which is split
/// the same way and otherwise, or when it does not parse, used as is.
fn command_text(command: Option<&Value>) -> Option<String> {
    match command? {
        Value::String(text) => match shlex::split(text).as_deref() {
            Some([_, flag, script]) if flag == "-lc" || flag == "-c" => Some(script.clone()),
            _ => Some(text.clone()),
        },
        Value::Array(parts) => {
            let parts: Vec<&str> = parts.iter().filter_map(Value::as_str).collect();
            match parts.as_slice() {
                [] => None,
                [_, "-lc" | "-c", script] => Some(script.to_string()),
                _ => Some(parts.join(" ")),
            }
        }
        _ => None,
    }
}

/// What a tool call in flight is doing, as the status line words it, with the whole of what
/// it acts on: every line of a command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Doing {
    Running(String),
    Editing(String),
    Creating(String),
    Reading(String),
    Searching(String),
    SearchingWeb(String),
    OpeningWeb(String),
    LaunchingAgent,
    Calling(String),
}

/// The tool calls started and not yet finished, oldest first, by call id.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InFlight(Vec<(String, Doing)>);

impl InFlight {
    /// No call running.
    pub const NONE: Self = Self(Vec::new());
    /// A call that starts again under the same id replaces the old one in place.
    pub fn start(&mut self, id: &str, doing: Doing) {
        match self.0.iter_mut().find(|(known, _)| known == id) {
            Some(entry) => entry.1 = doing,
            None => self.0.push((id.to_string(), doing)),
        }
    }

    pub fn finish(&mut self, id: &str) {
        self.0.retain(|(known, _)| known != id);
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// The calls still running, oldest first, by call id.
    pub fn calls(&self) -> impl Iterator<Item = (&str, &Doing)> {
        self.0.iter().map(|(id, doing)| (id.as_str(), doing))
    }

    /// The newest call still running, and how many others are.
    pub fn latest(&self) -> Option<(&Doing, usize)> {
        let (_, doing) = self.0.last()?;
        Some((doing, self.0.len() - 1))
    }
}

/// What a Claude Code `tool_use` block of this name and input does.
pub fn claude_doing(name: &str, input: &Value) -> Doing {
    let field = |key: &str| input[key].as_str().unwrap_or("").to_string();
    match name {
        "Bash" => Doing::Running(field("command")),
        "Edit" | "MultiEdit" => Doing::Editing(field("file_path")),
        "NotebookEdit" => Doing::Editing(field("notebook_path")),
        "Write" => {
            let path = field("file_path");
            if std::path::Path::new(&path).exists() {
                Doing::Editing(path)
            } else {
                Doing::Creating(path)
            }
        }
        "Read" => Doing::Reading(field("file_path")),
        "Grep" | "Glob" => Doing::Searching(field("pattern")),
        "WebSearch" => Doing::SearchingWeb(field("query")),
        "WebFetch" => Doing::OpeningWeb(field("url")),
        "Agent" | "Task" => Doing::LaunchingAgent,
        _ => Doing::Calling(name.to_string()),
    }
}

/// What a Codex app-server thread item does; `None` for items that are no tool call.
pub fn codex_doing(item: &Value) -> Option<Doing> {
    let field = |value: &Value| value.as_str().unwrap_or("").to_string();
    match item["type"].as_str()? {
        "commandExecution" => Some(Doing::Running(
            command_text(item.get("command")).unwrap_or_default(),
        )),
        "fileChange" => {
            let change = &item["changes"][0];
            let path = field(&change["path"]);
            Some(if change["kind"]["type"] == "add" {
                Doing::Creating(path)
            } else {
                Doing::Editing(path)
            })
        }
        "mcpToolCall" => Some(Doing::Calling(field(&item["tool"]))),
        "webSearch" => Some(Doing::SearchingWeb(field(&item["query"]))),
        _ => None,
    }
}

/// A transcript row as the readers produce it, before steps are grouped.
pub(crate) enum Record {
    Message(super::Message),
    Step(Step),
    Mark(super::usage::Mark),
    Plan(super::plan::Update),
}

/// Separates messages from the activity between them and the turns they make;
/// `Activity::after` and `Turn::after` count the messages before them. The task list is
/// what its changes leave, hidden by a prompt the user sent after them.
pub(crate) fn split(
    records: Vec<Record>,
) -> (
    Vec<super::Message>,
    Vec<std::sync::Arc<Activity>>,
    Vec<super::usage::Turn>,
    super::plan::Plan,
) {
    let mut messages = Vec::new();
    let mut activity = Vec::new();
    let mut tally = super::usage::Tally::default();
    let mut plan = super::plan::Plan::default();
    for record in records {
        match record {
            Record::Message(message) => {
                if message.role == super::Role::User && super::notice(&message.text).is_none() {
                    plan.prompt();
                }
                messages.push(message);
            }
            Record::Step(step) => super::subagents::push(&mut activity, messages.len(), step),
            Record::Mark(mark) => tally.add(messages.len(), mark),
            Record::Plan(update) => plan.apply(update),
        }
    }
    let turns = tally.finish(messages.len());
    (messages, activity, turns, plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_history::{Message, Role};
    use serde_json::json;

    fn hunk(old_start: usize, new_start: usize, lines: &[&str]) -> Hunk {
        Hunk {
            old_start,
            new_start,
            lines: lines.iter().map(|line| line.to_string()).collect(),
        }
    }

    fn file(step: &Step) -> &FileChange {
        match step {
            Step::File(file) => file,
            _ => panic!("expected a file step"),
        }
    }

    #[test]
    fn unified_diff_reads_hunks_with_their_starts() {
        let hunks =
            unified_diff("@@ -270,2 +270,6 @@\n a\n+b\n+c\n d\n@@ -274,8 +278,9 @@\n e\n-f\n+g\n");
        assert_eq!(
            hunks,
            vec![
                hunk(270, 270, &[" a", "+b", "+c", " d"]),
                hunk(274, 278, &[" e", "-f", "+g"]),
            ]
        );
    }

    #[test]
    fn unified_diff_skips_no_newline_marker_and_carriage_returns() {
        let hunks = unified_diff("@@ -1 +1 @@\r\n-a\r\n\\ No newline at end of file\r\n+b\r\n");
        assert_eq!(hunks, vec![hunk(1, 1, &["-a", "+b"])]);
    }

    #[test]
    fn file_change_counts_and_caps_lines() {
        let lines: Vec<String> = (0..2500).map(|n| format!("+{n}")).collect();
        let big = Hunk {
            old_start: 0,
            new_start: 1,
            lines,
        };
        let change = FileChange::new("/p/a".into(), None, Change::Create, vec![big]);
        assert_eq!(change.added, 2500);
        assert_eq!(change.removed, 0);
        assert_eq!(
            change.hunks.iter().map(|h| h.lines.len()).sum::<usize>(),
            MAX_FILE_LINES
        );
        assert!(change.truncated);

        let created = FileChange::created("/p/a".into(), "x\ny\n");
        assert_eq!(created.hunks, vec![hunk(0, 1, &["+x", "+y"])]);
        assert_eq!(created.added, 2);
        assert!(!created.truncated);

        let deleted = FileChange::deleted("/p/a".into(), "x\ny");
        assert!(deleted.hunks.is_empty());
        assert_eq!(deleted.removed, 2);
        assert_eq!(deleted.change, Change::Delete);
    }

    #[test]
    fn codex_rollout_items_become_steps() {
        let steps = codex_steps(&json!({
            "type": "FileChange",
            "status": "completed",
            "changes": {"/p/a.rs": {
                "type": "update",
                "unified_diff": "@@ -1 +1 @@\n-a\n+b\n",
                "move_path": "/p/b.rs"
            }}
        }));
        assert_eq!(steps.len(), 1);
        let edit = file(&steps[0]);
        assert_eq!(edit.path, "/p/b.rs");
        assert_eq!(edit.from.as_deref(), Some("/p/a.rs"));
        assert_eq!(edit.change, Change::Edit);
        assert_eq!((edit.added, edit.removed), (1, 1));

        let steps = codex_steps(&json!({
            "type": "FileChange", "status": "completed",
            "changes": {"/p/n": {"type": "add", "content": "x\n"}}
        }));
        assert_eq!(file(&steps[0]).change, Change::Create);
        assert_eq!(file(&steps[0]).added, 1);

        let steps = codex_steps(&json!({
            "type": "FileChange", "status": "completed",
            "changes": {"/p/d": {"type": "delete", "content": "x\ny\n"}}
        }));
        assert_eq!(file(&steps[0]).change, Change::Delete);
        assert_eq!(file(&steps[0]).removed, 2);

        let steps = codex_steps(&json!({
            "type": "FileChange", "status": "completed",
            "changes": {
                "/p/a": {"type": "add", "content": "x"},
                "/p/b": {"type": "add", "content": "y"}
            }
        }));
        assert_eq!(steps.len(), 2);

        let steps = codex_steps(&json!({
            "type": "CommandExecution", "status": "failed",
            "command": ["/bin/zsh", "-lc", "cargo test"]
        }));
        assert_eq!(
            steps,
            vec![Step::Command(Command {
                command: "cargo test".into(),
                description: None,
                failed: true
            })]
        );
        assert!(
            codex_steps(&json!({
                "type": "CommandExecution", "status": "declined",
                "command": ["ls"]
            }))
            .is_empty()
        );
        let steps = codex_steps(&json!({
            "type": "CommandExecution", "status": "completed",
            "command": ["git", "status"]
        }));
        assert!(matches!(&steps[0], Step::Command(c) if c.command == "git status" && !c.failed));
    }

    #[test]
    fn codex_app_server_items_become_steps() {
        let steps = codex_steps(&json!({
            "type": "fileChange", "status": "completed",
            "changes": [{
                "path": "/p/a.rs",
                "kind": {"type": "update", "move_path": null},
                "diff": "@@ -1 +1 @@\n-a\n+b\n"
            }]
        }));
        assert_eq!(file(&steps[0]).change, Change::Edit);
        assert_eq!(file(&steps[0]).from, None);
        assert_eq!(file(&steps[0]).added, 1);

        let steps = codex_steps(&json!({
            "type": "fileChange", "status": "completed",
            "changes": [{"path": "/p/n", "kind": {"type": "add"}, "diff": "x\ny\n"}]
        }));
        assert_eq!(file(&steps[0]).change, Change::Create);
        assert_eq!(file(&steps[0]).added, 2);

        assert!(
            codex_steps(&json!({
                "type": "fileChange", "status": "declined",
                "changes": [{"path": "/p/n", "kind": {"type": "add"}, "diff": "x"}]
            }))
            .is_empty()
        );

        let steps = codex_steps(&json!({
            "type": "commandExecution", "command": "ls", "status": "completed"
        }));
        assert!(matches!(&steps[0], Step::Command(c) if c.command == "ls"));
        assert!(
            codex_steps(&json!({
                "type": "commandExecution", "command": "ls", "status": "inProgress"
            }))
            .is_empty()
        );
    }

    #[test]
    fn app_server_shell_command_shows_the_script() {
        let shown = |command: &str| match &codex_steps(&json!({
            "type": "commandExecution", "command": command, "status": "completed"
        }))[..]
        {
            [Step::Command(c)] => c.command.clone(),
            other => panic!("expected one command, got {}", other.len()),
        };
        assert_eq!(shown("/bin/zsh -lc 'cargo test --lib'"), "cargo test --lib");
        assert_eq!(
            shown(r#"/bin/zsh -lc 'git status; echo '\''x'\'''"#),
            "git status; echo 'x'"
        );
        assert_eq!(
            shown(r#"/bin/bash -c "printf \"%s\" done""#),
            r#"printf "%s" done"#
        );
        assert_eq!(shown("ls -la"), "ls -la");
        assert_eq!(shown("echo 'unbalanced"), "echo 'unbalanced");
    }

    fn command(text: &str) -> Step {
        Step::Command(Command {
            command: text.into(),
            description: None,
            failed: false,
        })
    }

    #[test]
    fn split_groups_steps_between_messages() {
        let message = |role, text: &str| Message::new(role, text.into());
        let records = vec![
            Record::Message(message(Role::User, "u1")),
            Record::Step(command("a")),
            Record::Step(command("b")),
            Record::Message(message(Role::Assistant, "a1")),
            Record::Step(command("c")),
        ];
        let (messages, activity, ..) = split(records);
        assert_eq!(
            messages.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
            ["u1", "a1"]
        );
        assert_eq!(
            activity,
            [
                Activity {
                    after: 1,
                    steps: vec![command("a"), command("b")]
                },
                Activity {
                    after: 2,
                    steps: vec![command("c")]
                },
            ]
            .map(std::sync::Arc::new)
        );
    }

    #[test]
    fn step_serializes_to_the_wire_format() {
        let step = Step::File(FileChange::new(
            "/p/a".into(),
            None,
            Change::Edit,
            vec![hunk(1, 1, &["-a", "+b"])],
        ));
        assert_eq!(
            serde_json::to_value(&step).unwrap(),
            json!({
                "kind": "file", "path": "/p/a", "from": null, "change": "edit",
                "added": 1, "removed": 1,
                "hunks": [{"old_start": 1, "new_start": 1, "lines": ["-a", "+b"]}],
                "truncated": false
            })
        );
        assert_eq!(
            serde_json::to_value(command("ls")).unwrap(),
            json!({"kind": "command", "command": "ls", "description": null, "failed": false})
        );
    }

    #[test]
    fn claude_tools_say_what_they_do() {
        let dir = tempfile::tempdir().unwrap();
        let existing = dir.path().join("a.rs");
        std::fs::write(&existing, "").unwrap();
        let missing = dir.path().join("b.rs");
        let path = |p: &std::path::Path| p.to_string_lossy().into_owned();
        assert_eq!(
            claude_doing("Bash", &json!({"command":"cargo test\n--nocapture"})),
            Doing::Running("cargo test\n--nocapture".into())
        );
        assert_eq!(
            claude_doing("Edit", &json!({"file_path":path(&existing)})),
            Doing::Editing(path(&existing))
        );
        assert_eq!(
            claude_doing("Write", &json!({"file_path":path(&existing)})),
            Doing::Editing(path(&existing))
        );
        assert_eq!(
            claude_doing("Write", &json!({"file_path":path(&missing)})),
            Doing::Creating(path(&missing))
        );
        assert_eq!(
            claude_doing("NotebookEdit", &json!({"notebook_path":"/n.ipynb"})),
            Doing::Editing("/n.ipynb".into())
        );
        assert_eq!(
            claude_doing("Read", &json!({"file_path":"/r"})),
            Doing::Reading("/r".into())
        );
        assert_eq!(
            claude_doing("Grep", &json!({"pattern":"fn main"})),
            Doing::Searching("fn main".into())
        );
        assert_eq!(
            claude_doing("Glob", &json!({"pattern":"**/*.rs"})),
            Doing::Searching("**/*.rs".into())
        );
        assert_eq!(
            claude_doing("WebSearch", &json!({"query":"egui"})),
            Doing::SearchingWeb("egui".into())
        );
        assert_eq!(
            claude_doing("WebFetch", &json!({"url":"https://x"})),
            Doing::OpeningWeb("https://x".into())
        );
        assert_eq!(claude_doing("Agent", &json!({})), Doing::LaunchingAgent);
        assert_eq!(claude_doing("Task", &json!({})), Doing::LaunchingAgent);
        assert_eq!(
            claude_doing("mcp__x__y", &json!({})),
            Doing::Calling("mcp__x__y".into())
        );
    }

    #[test]
    fn codex_items_say_what_they_do() {
        assert_eq!(
            codex_doing(
                &json!({"type":"commandExecution","id":"c","command":"/bin/zsh -lc 'cargo test'"})
            ),
            Some(Doing::Running("cargo test".into()))
        );
        assert_eq!(
            codex_doing(
                &json!({"type":"commandExecution","id":"c","command":"/bin/zsh -lc 'cd /p\ncargo test'"})
            ),
            Some(Doing::Running("cd /p\ncargo test".into()))
        );
        assert_eq!(
            codex_doing(
                &json!({"type":"fileChange","id":"f","changes":[{"path":"/p/a.rs","kind":{"type":"update"}}]})
            ),
            Some(Doing::Editing("/p/a.rs".into()))
        );
        assert_eq!(
            codex_doing(
                &json!({"type":"fileChange","id":"f","changes":[{"path":"/p/n.rs","kind":{"type":"add"}}]})
            ),
            Some(Doing::Creating("/p/n.rs".into()))
        );
        assert_eq!(
            codex_doing(&json!({"type":"mcpToolCall","id":"m","tool":"lookup"})),
            Some(Doing::Calling("lookup".into()))
        );
        assert_eq!(
            codex_doing(&json!({"type":"webSearch","id":"w","query":"egui"})),
            Some(Doing::SearchingWeb("egui".into()))
        );
        for kind in [
            "reasoning",
            "agentMessage",
            "userMessage",
            "plan",
            "contextCompaction",
        ] {
            assert_eq!(codex_doing(&json!({"type":kind,"id":"x"})), None, "{kind}");
        }
    }

    #[test]
    fn the_latest_call_still_running_is_the_one_shown() {
        let mut calls = InFlight::default();
        assert_eq!(calls.latest(), None);
        calls.start("a", Doing::Running("one".into()));
        calls.start("b", Doing::Running("two".into()));
        calls.start("c", Doing::Reading("/r".into()));
        assert_eq!(calls.latest(), Some((&Doing::Reading("/r".into()), 2)));
        // Out of order: the newest ends first, then one in the middle.
        calls.finish("c");
        assert_eq!(calls.latest(), Some((&Doing::Running("two".into()), 1)));
        calls.finish("a");
        assert_eq!(calls.latest(), Some((&Doing::Running("two".into()), 0)));
        calls.start("b", Doing::Running("two again".into()));
        assert_eq!(
            calls.latest(),
            Some((&Doing::Running("two again".into()), 0))
        );
        calls.clear();
        assert_eq!(calls.latest(), None);
    }
}
