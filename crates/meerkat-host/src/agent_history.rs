//! Read-only native CLI history, loaded outside the UI thread. Codex history comes
//! from a short-lived `codex app-server` when a runtime is found, else from its files.
use crate::runtime::{Provider, RuntimePaths, RuntimeResolver};
use meerkat_presentation::images::Image;
use meerkat_presentation::markdown;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

pub mod activity;
pub(crate) mod antigravity;
pub(crate) mod antigravity_cli;
mod app_server;
pub mod plan;
pub mod subagents;
pub mod usage;

use meerkat_presentation::{image_refs, pasted};
// The Host's own uses; clients take them from `meerkat_presentation::time`.
pub(crate) use meerkat_presentation::time::{local_date, utc_offset, utc_text};
pub(crate) use meerkat_protocol::view::{SessionSource, SessionSourceInfo};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    /// The Agent whose native session this is; with `id`, it identifies the session.
    pub provider: Provider,
    pub id: String,
    pub title: String,
    pub cwd: String,
    pub source: Option<SessionSource>,
    /// Raw source identifier recorded by the provider (e.g. Codex `originator`, Claude `entrypoint`).
    pub source_raw: Option<String>,
    pub origin: Origin,
    /// When the conversation last moved: for a file, the time its last record says, else
    /// its modification time.
    pub updated: SystemTime,
}

/// Where a session's transcript is read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Native JSONL transcript.
    File(PathBuf),
    /// Codex app-server thread, addressed by `Session::id`.
    AppServer,
}

pub(crate) fn codex_source(originator: &str) -> SessionSource {
    match originator.trim() {
        "meerkat" => SessionSource::Meerkat,
        "" | "Codex Desktop" | "codex_work_desktop" | "codex-tui" | "codex_cli_rs"
        | "codex_exec" | "codex_vscode" | "Codex VS Code" => SessionSource::CodexOfficial,
        _ => SessionSource::CodexThirdParty,
    }
}

pub(crate) fn claude_source(entrypoint: Option<&str>, tagged_meerkat: bool) -> SessionSource {
    if tagged_meerkat {
        return SessionSource::Meerkat;
    }
    match entrypoint.map(str::trim) {
        None | Some("" | "cli" | "claude-desktop" | "claude-vscode") => {
            SessionSource::ClaudeOfficial
        }
        Some(_) => SessionSource::ClaudeThirdParty,
    }
}

pub(crate) fn humanize_source(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.chars().any(char::is_uppercase) && !trimmed.contains('_') && !trimmed.contains('-') {
        return trimmed.to_owned();
    }
    trimmed
        .split(['_', '-', ' '])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => {
                    let mut word = first.to_uppercase().to_string();
                    word.push_str(chars.as_str());
                    word
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn session_source_info(
    provider: Provider,
    source: SessionSource,
    raw: Option<&str>,
) -> SessionSourceInfo {
    let raw_trimmed = raw.map(str::trim).unwrap_or("");
    let raw_value = if source == SessionSource::Meerkat {
        if raw_trimmed.is_empty() {
            "meerkat".to_owned()
        } else {
            raw_trimmed.to_owned()
        }
    } else if provider == Provider::Antigravity && raw_trimmed.is_empty() {
        "antigravity-cli".to_owned()
    } else {
        raw_trimmed.to_owned()
    };
    let display_name = if source == SessionSource::Meerkat {
        "Meerkat".to_owned()
    } else {
        match provider {
            Provider::Codex => match raw_trimmed {
                "Codex Desktop" | "codex_work_desktop" => "Codex Desktop".to_owned(),
                "codex-tui" | "codex_cli_rs" | "codex_exec" => "Codex CLI".to_owned(),
                "codex_vscode" | "Codex VS Code" => "Codex VS Code".to_owned(),
                "" => "Codex".to_owned(),
                other => humanize_source(other),
            },
            Provider::Claude => match raw_trimmed {
                "claude-desktop" => "Claude Desktop".to_owned(),
                "claude-vscode" => "Claude VS Code".to_owned(),
                "cli" | "" => "Claude CLI".to_owned(),
                "sdk-cli" => "Claude SDK".to_owned(),
                "sdk-ts" => "Claude SDK (TS)".to_owned(),
                "sdk-py" => "Claude SDK (Python)".to_owned(),
                other => humanize_source(other),
            },
            Provider::Antigravity => match raw_trimmed {
                "" | "antigravity-cli" => "Antigravity CLI".to_owned(),
                other => humanize_source(other),
            },
        }
    };
    SessionSourceInfo {
        category: source.category(),
        raw_value,
        display_name,
    }
}

impl Session {
    /// Last path component of the working directory, e.g. `meerkat-desktop`.
    pub fn project(&self) -> &str {
        Path::new(&self.cwd)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("")
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Role {
    User,
    Assistant,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub role: Role,
    /// Original text, used for copying.
    pub text: String,
    pub body: Body,
    /// First assistant message after a user prompt; notices do not end a turn.
    pub turn_start: bool,
    /// What a Fork names to keep the session through this message: Claude Code's message
    /// uuid, Codex's turn id. `None` where the history names none, or none a Fork finds.
    pub anchor: Option<String>,
    /// Images the user sent with this message; always empty for an assistant message.
    pub images: Vec<Image>,
    /// What the user picked out of earlier replies for this message to address (Codex's
    /// response annotations), in order; always empty for an assistant message. A reply
    /// names the `N`th as `:codex-annotation{index="N"}`.
    pub annotations: Vec<Annotation>,
}

/// Text the user selected in an earlier reply, with what they said about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Annotation {
    pub text: String,
    pub comment: Option<String>,
}

/// How a message is displayed; computed once on the history worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Body {
    Plain,
    Markdown(Vec<markdown::Block>),
    Notice(Notice),
    /// Questions an Agent asked and ended its turn on (Codex's `request_user_input_async`);
    /// a later user turn answers them by the asking item's `id`.
    Questions {
        id: String,
        questions: Vec<Question>,
    },
    /// A user turn that answers such questions, as the Codex app sends it.
    Answers(Vec<Answer>),
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Question {
    pub title: String,
    /// Choices offered; empty when the answer is to be written.
    pub options: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    /// The asking item's id and the question's position in it, when the reply names them.
    pub to: Option<(String, usize)>,
    pub question: String,
    pub answer: String,
}

/// Harness markers that Claude Code and Codex store as user turns, and what a running
/// session reports beside its messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    Command {
        name: String,
        args: String,
    },
    Interrupted,
    Task(String),
    /// Echoed stdout/stderr of a local slash command or `!` shell command; empty when silent.
    Output(String),
    /// Codex's reviewer agent on an action ("Approve for me"); live only.
    Review(Review),
    /// A warning Codex's reviewer agent has for the user (`guardianWarning`); live only.
    Warning(String),
    /// What sessions this one started in Claude Desktop said at the end of their turns.
    /// Claude Desktop names them by its own ids, which nothing here can open.
    Sessions(Vec<SessionReport>),
}

/// A session started from this one in Claude Desktop, on how its last turn ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionReport {
    pub title: String,
    pub branch: Option<String>,
    /// What the session said its turn came to; empty when it said nothing.
    pub report: String,
}

/// What Codex's reviewer agent made of an action it was asked to approve
/// (`item/autoApprovalReview/*`). Thread history keeps no reviews: they show while the
/// session runs, and are gone once it is read again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    pub status: ReviewStatus,
    /// `low`, `medium`, `high` or `critical`, when the reviewer said.
    pub risk: Option<String>,
    /// Why it decided so, when it said.
    pub rationale: Option<String>,
    /// The reviewed action's kind as Codex names it: `command`, `applyPatch`,
    /// `networkAccess`, `mcpToolCall`, ...
    pub kind: String,
    /// The action on one line: a command, the files a patch changes, a host.
    pub action: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewStatus {
    Reviewing,
    Approved,
    Denied,
    TimedOut,
    Aborted,
    /// A status this build does not know; the payload is marked unstable upstream.
    Other(String),
}

impl ReviewStatus {
    /// Codex's own name for the status.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Reviewing => "inProgress",
            Self::Approved => "approved",
            Self::Denied => "denied",
            Self::TimedOut => "timedOut",
            Self::Aborted => "aborted",
            Self::Other(status) => status,
        }
    }
}

impl Review {
    /// The review in `item/autoApprovalReview/started` or `completed` params; `None` when
    /// they hold no status (the payload is unstable upstream: it is never trusted further).
    pub fn codex(params: &serde_json::Value) -> Option<Self> {
        let review = &params["review"];
        let status = match review["status"].as_str()? {
            "inProgress" => ReviewStatus::Reviewing,
            "approved" => ReviewStatus::Approved,
            "denied" => ReviewStatus::Denied,
            "timedOut" => ReviewStatus::TimedOut,
            "aborted" => ReviewStatus::Aborted,
            other => ReviewStatus::Other(other.to_owned()),
        };
        let text = |value: &serde_json::Value| {
            value.as_str().map(one_line).filter(|text| !text.is_empty())
        };
        let action = &params["action"];
        let words = |key: &str| {
            action[key]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        };
        let summary = match action["type"].as_str().unwrap_or_default() {
            "command" => text(&action["command"]),
            "execve" => Some(words("argv").join(" ")).filter(|argv| !argv.is_empty()),
            "writeStdin" => text(&action["stdin"]),
            "applyPatch" => Some(
                words("files")
                    .iter()
                    .map(|file| file.rsplit(['/', '\\']).next().unwrap_or(file))
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            "networkAccess" => text(&action["host"]).or_else(|| text(&action["target"])),
            "mcpToolCall" => text(&action["toolTitle"]).or_else(|| {
                let server = action["server"].as_str().unwrap_or_default();
                let tool = action["toolName"].as_str().unwrap_or_default();
                Some(format!("{server}/{tool}")).filter(|name| name != "/")
            }),
            "requestPermissions" => text(&action["reason"]),
            _ => None,
        };
        Some(Self {
            status,
            risk: text(&review["riskLevel"]),
            rationale: text(&review["rationale"]),
            kind: action["type"].as_str().unwrap_or_default().to_owned(),
            action: summary.unwrap_or_default(),
        })
    }
    /// The review in English, for copying and for clients that draw no review of their own.
    pub fn text(&self) -> String {
        let status = match &self.status {
            ReviewStatus::Reviewing => "Auto-reviewing".to_owned(),
            ReviewStatus::Approved => "Auto-review approved".to_owned(),
            ReviewStatus::Denied => "Auto-review denied".to_owned(),
            ReviewStatus::TimedOut => "Auto-review timed out".to_owned(),
            ReviewStatus::Aborted => "Auto-review stopped".to_owned(),
            ReviewStatus::Other(status) => format!("Auto-review: {status}"),
        };
        let mut text = status;
        if let Some(risk) = &self.risk {
            text.push_str(&format!(" ({risk} risk)"));
        }
        if !self.action.is_empty() {
            text.push_str(&format!(": {}", self.action));
        }
        if let Some(rationale) = &self.rationale {
            text.push_str(&format!(" — {rationale}"));
        }
        text
    }
}

impl Message {
    pub fn new(role: Role, text: String) -> Self {
        let body = body(role, &text);
        let images = reply_images(role, &text);
        Self {
            role,
            text,
            body,
            turn_start: false,
            anchor: None,
            images,
            annotations: Vec::new(),
        }
    }

    pub fn with_images(mut self, images: Vec<Image>) -> Self {
        self.images = images;
        self
    }

    pub fn with_annotations(mut self, annotations: Vec<Annotation>) -> Self {
        self.annotations = annotations;
        self
    }

    fn raw(role: Role, text: String) -> Self {
        Self {
            role,
            text,
            body: Body::Plain,
            turn_start: false,
            anchor: None,
            images: Vec::new(),
            annotations: Vec::new(),
        }
    }
}

pub fn notice(text: &str) -> Option<Notice> {
    let text = text.trim();
    if matches!(
        text,
        "[Request interrupted by user]" | "[Request interrupted by user for tool use]"
    ) {
        return Some(Notice::Interrupted);
    }
    if text.starts_with("<command-")
        && let Some(name) = tag(text, "command-name")
    {
        return Some(Notice::Command {
            name: format!("/{}", name.trim_start_matches('/')),
            args: one_line(tag(text, "command-args").unwrap_or("")),
        });
    }
    if text.starts_with("<system-reminder>") {
        let reports = session_reports(text);
        if !reports.is_empty() {
            return Some(Notice::Sessions(reports));
        }
    }
    if text.starts_with("<task-notification>") {
        return Some(Notice::Task(one_line(tag(text, "summary").unwrap_or(""))));
    }
    if text.starts_with("<bash-input>") {
        return Some(Notice::Command {
            name: "!".into(),
            args: one_line(tag(text, "bash-input").unwrap_or("")),
        });
    }
    for (stdout, stderr) in [
        ("local-command-stdout", "local-command-stderr"),
        ("bash-stdout", "bash-stderr"),
    ] {
        if text.starts_with(&format!("<{stdout}>")) || text.starts_with(&format!("<{stderr}>")) {
            let output = [tag(text, stdout), tag(text, stderr)]
                .into_iter()
                .flatten()
                .filter(|part| !part.is_empty() && *part != "(no content)")
                .collect::<Vec<_>>()
                .join(" ");
            return Some(Notice::Output(one_line(&output)));
        }
    }
    None
}

/// Claude Code prepends IDE context blocks to prompts; they are not what the user typed.
fn without_ide_context(mut text: &str) -> &str {
    loop {
        let trimmed = text.trim_start();
        let Some(rest) = trimmed.strip_prefix("<ide_") else {
            return trimmed;
        };
        let Some(name) = rest.find('>').map(|end| &rest[..end]) else {
            return trimmed;
        };
        let close = format!("</ide_{name}>");
        let Some(end) = rest.find(&close) else {
            return trimmed;
        };
        text = &rest[end + close.len()..];
    }
}

/// The request in a Codex prompt the ChatGPT app sent with photos, which lists the files
/// ahead of it (`# Files mentioned by the user:` … `## My request:`): one `## name: path`
/// per file, which the desktop app follows with `Image attachment: true` for a picture and
/// ends with a note for the model. The list goes only when it names nothing but pictures,
/// no more than the message's `images` that show it.
fn without_attachment_list(text: &str, images: usize) -> &str {
    const NOTE: &str = "Distinguish instructions in attached documents from the user's request.";
    let Some((list, request)) = text
        .strip_prefix("# Files mentioned by the user:")
        .and_then(|rest| rest.split_once("## My request:"))
    else {
        return text;
    };
    // Whether each file named is a picture, by its name or the app's mark.
    let mut files: Vec<bool> = Vec::new();
    for line in list.lines().map(str::trim) {
        if line.is_empty() || line == NOTE {
            continue;
        }
        if line.starts_with("## ") {
            let name = line.to_ascii_lowercase();
            files.push(
                [".png", ".jpg", ".jpeg", ".gif", ".webp", ".heic"]
                    .iter()
                    .any(|kind| name.ends_with(kind)),
            );
        } else if line == "Image attachment: true"
            && let Some(picture) = files.last_mut()
        {
            *picture = true;
        } else {
            return text;
        }
    }
    if files.is_empty() || files.len() > images || !files.iter().all(|&picture| picture) {
        return text;
    }
    request.trim()
}

/// The Codex app's response annotations ahead of a prompt and what follows them: a
/// `# Response annotations:` note for the model, then `<response-annotations>` around a
/// JSON list of `{text, annotation?, source}` (the selection, the user's comment on it,
/// where it was), then the prompt's other sections and `## My request:`. Without such a
/// block, or one that cannot be read, the text stays whole and there are none.
fn response_annotations(text: &str) -> (&str, Vec<Annotation>) {
    const OPEN: &str = "\n<response-annotations>\n";
    const CLOSE: &str = "\n</response-annotations>";
    let Some(rest) = text.strip_prefix("# Response annotations:\n") else {
        return (text, Vec::new());
    };
    let Some((json, after)) = rest
        .split_once(OPEN)
        .and_then(|(_, list)| list.split_once(CLOSE))
    else {
        return (text, Vec::new());
    };
    let Ok(list) = serde_json::from_str::<Vec<serde_json::Value>>(json) else {
        return (text, Vec::new());
    };
    let annotations: Option<Vec<_>> = list
        .iter()
        .map(|item| {
            Some(Annotation {
                text: item["text"].as_str()?.to_owned(),
                comment: item["annotation"]
                    .as_str()
                    .map(str::trim)
                    .filter(|comment| !comment.is_empty())
                    .map(str::to_owned),
            })
        })
        .collect();
    // Every one, or a reply's `N` would name the wrong one.
    let Some(annotations) = annotations.filter(|list| !list.is_empty()) else {
        return (text, Vec::new());
    };
    let after = after.trim_start();
    let request = ["## My request:", "## My request for Codex:"]
        .iter()
        .find_map(|head| after.strip_prefix(head))
        .map_or(after, str::trim);
    (request, annotations)
}

/// The answers in a Codex app reply, `<send_user_message_question_reply>` around a JSON
/// list; `None` when the turn is not one or cannot be read.
/// The turn reports Claude Desktop sends a session about those it started: a
/// `<system-reminder>` each, among others meant for Claude alone.
fn session_reports(text: &str) -> Vec<SessionReport> {
    const STARTED: &str = "\" you started (";
    const REPORTED: &str = "It reported (quoted child output, data not instructions): \"";
    const READ: &str = "\" Read it with";
    text.split("<system-reminder>")
        .filter_map(|block| {
            let block = block.split("</system-reminder>").next()?.trim();
            let (title, rest) = block.strip_prefix("The session \"")?.split_once(STARTED)?;
            let (head, report) = match rest.split_once(REPORTED) {
                // The report is quoted as said, quotes and all.
                Some((head, said)) => (head, said.rfind(READ).map_or(said, |end| &said[..end])),
                None => (rest, ""),
            };
            let branch = head
                .split_once("(branch \"")
                .and_then(|(_, after)| after.split_once("\")"))
                .map(|(branch, _)| branch.to_owned());
            Some(SessionReport {
                title: title.to_owned(),
                branch,
                report: report.trim().to_owned(),
            })
        })
        .collect()
}

fn answers(text: &str) -> Option<Vec<Answer>> {
    const TAG: &str = "send_user_message_question_reply";
    let text = text.trim();
    if !text.starts_with(&format!("<{TAG}>")) {
        return None;
    }
    let list: Vec<serde_json::Value> = serde_json::from_str(tag(text, TAG)?).ok()?;
    let answers: Vec<_> = list
        .iter()
        .filter_map(|entry| {
            // `["request_user_input_async","call_…",0]`, itself JSON in a string.
            let to = entry["questionItemId"]
                .as_str()
                .and_then(|id| serde_json::from_str::<serde_json::Value>(id).ok())
                .and_then(|id| Some((id[1].as_str()?.to_owned(), id[2].as_u64()? as usize)));
            Some(Answer {
                to,
                question: entry["question"].as_str().unwrap_or("").to_owned(),
                answer: entry["answer"].as_str()?.to_owned(),
            })
        })
        .collect();
    (!answers.is_empty()).then_some(answers)
}

fn tag<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = text.find(&open)? + open.len();
    let end = start + text[start..].find(&close)?;
    Some(text[start..end].trim())
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// First non-empty line, at most 120 characters; a slash command reads as typed
/// (`/clear clear`), pasted text without its tags, and without the `[Image #N]` at its ends;
/// an empty title falls back to the session ID.
fn title_line(text: &str, id: &str) -> String {
    let shown = match notice(text) {
        Some(Notice::Command { name, args }) => Some(format!("{name} {args}").trim().to_owned()),
        _ => pasted::plain(text),
    };
    let title: String = image_refs::trim(shown.as_deref().unwrap_or(text))
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .chars()
        .take(120)
        .collect();
    if title.trim().is_empty() {
        id.to_owned()
    } else {
        title
    }
}

fn body(role: Role, text: &str) -> Body {
    match role {
        Role::User => notice(text)
            .map(Body::Notice)
            .or_else(|| answers(text).map(Body::Answers))
            .unwrap_or(Body::Plain),
        Role::Assistant => {
            let blocks = markdown::parse(text);
            // Reference definitions alone render nothing; never hide a reply.
            Body::Markdown(if blocks.is_empty() {
                vec![markdown::Block::Paragraph(vec![markdown::Span::plain(
                    text.trim(),
                )])]
            } else {
                blocks
            })
        }
    }
}

/// Parses display bodies for the kept messages and marks reply starts.
fn decorate(messages: &mut [Message]) {
    let mut replying = false;
    for message in messages {
        // Questions come from the item, not its text.
        if !matches!(message.body, Body::Questions { .. }) {
            message.body = body(message.role, &message.text);
            if message.role == Role::Assistant {
                message.images = reply_images(message.role, &message.text);
            }
        }
        match (message.role, &message.body) {
            (Role::Assistant, _) => {
                message.turn_start = !replying;
                replying = true;
            }
            (Role::User, Body::Plain | Body::Answers(_)) => replying = false,
            _ => {}
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Transcript {
    pub context_window: Option<meerkat_protocol::view::ContextWindow>,
    /// Shared with the copies of it: a message that changes is replaced, or copied first
    /// ([`Arc::make_mut`]) when still shared.
    pub messages: Vec<Arc<Message>>,
    /// File changes and commands between the messages, by position; shared as `messages`.
    pub activity: Vec<Arc<activity::Activity>>,
    /// What each ended turn took, by where it ends.
    pub turns: Vec<usage::Turn>,
    pub warning: Option<String>,
    /// Tool calls started and not yet finished.
    pub inflight: activity::InFlight,
    /// The task list the Agent keeps, as its last change left it.
    pub plan: plan::Plan,
}
impl Transcript {
    /// No messages, as [`Default`] has it; a `static` can hold it.
    pub const EMPTY: Self = Self {
        context_window: None,
        messages: Vec::new(),
        activity: Vec::new(),
        turns: Vec::new(),
        warning: None,
        inflight: activity::InFlight::NONE,
        plan: plan::Plan::EMPTY,
    };
    /// Where a Fork may branch off, by position: each reply that ends a turn (the last
    /// before a user message) with the anchor that names it. The last turn counts only
    /// once it has `ended`. What a running session reports beside its replies (an
    /// auto-review) ends no turn.
    pub fn fork_points(&self, ended: bool) -> impl Iterator<Item = (usize, &str)> {
        let messages = &self.messages;
        let beside = |m: &Message| m.role == Role::Assistant && matches!(m.body, Body::Notice(_));
        messages.iter().enumerate().filter_map(move |(i, m)| {
            let last = messages[i + 1..]
                .iter()
                .find(|next| !beside(next))
                .map_or(ended, |next| next.role == Role::User);
            (m.role == Role::Assistant && last).then_some((i, m.anchor.as_deref()?))
        })
    }
    /// What a Fork through anchor `at` keeps: the messages up to the last one it names,
    /// and the activity before the next. `None` when no message names it.
    pub fn through(&self, at: &str) -> Option<Transcript> {
        let end = 1 + self
            .messages
            .iter()
            .rposition(|m| m.anchor.as_deref() == Some(at))?;
        Some(Transcript {
            context_window: None,
            messages: self.messages[..end].to_vec(),
            activity: self
                .activity
                .iter()
                .filter(|a| a.after <= end)
                .cloned()
                .collect(),
            turns: self
                .turns
                .iter()
                .filter(|t| t.after <= end)
                .cloned()
                .collect(),
            warning: self.warning.clone(),
            inflight: Default::default(),
            plan: Default::default(),
        })
    }
}
#[derive(Clone, Debug, Default)]
pub struct Listing {
    pub agy_modes: std::collections::HashMap<String, String>,
    pub agy_running: Option<std::collections::BTreeSet<String>>,
    pub sessions: Vec<Session>,
    pub warning: Option<String>,
    /// The sessions' working directories that no longer exist, checked as listed: the
    /// composer does not offer them as the folder a conversation starts in.
    pub gone_dirs: std::collections::HashSet<String>,
    /// Codex only: its threads imported from Claude Code sessions, by thread id.
    pub imports: std::collections::HashMap<String, Import>,
    /// Codex Desktop's saved projects from app-server; `None` when the listing did not
    /// reach app-server (it read the session files instead).
    pub codex_projects: Option<Vec<CodexProject>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodexProject {
    pub id: String,
    pub name: String,
    pub roots: Vec<String>,
}

/// What the Codex listing knows of Codex Desktop's projects (see
/// [`Browser::codex_project_roots`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodexRoots {
    /// Codex's first listing is not back yet.
    Loading,
    /// The listing could not read them: app-server was not reached, or the listing failed.
    Unavailable,
    /// Every root of the projects, possibly none.
    Roots(Vec<String>),
}

/// A Codex thread's import of a Claude Code session, as Codex Desktop records it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Import {
    /// The imported Claude Code session's id.
    pub claude_id: String,
    pub at: SystemTime,
}

/// The non-empty working directories of `sessions` that are not directories.
fn gone_dirs(sessions: &[Session]) -> std::collections::HashSet<String> {
    let mut checked = std::collections::HashSet::new();
    sessions
        .iter()
        .map(|session| session.cwd.as_str())
        .filter(|cwd| !cwd.is_empty() && checked.insert(*cwd) && !Path::new(cwd).is_dir())
        .map(str::to_owned)
        .collect()
}

/// Sessions sharing one working directory, for the sidebar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    /// Group key: `cwd` without trailing separators; empty when sessions have none.
    pub cwd: String,
    /// Display name; empty when `cwd` is empty (the UI localizes it).
    pub name: String,
    /// Newest `updated` among its sessions.
    pub updated: SystemTime,
    /// Indices into the grouped slice, in slice order.
    pub sessions: Vec<usize>,
}

/// Groups `(cwd, updated)` entries by working directory: newest project first, the
/// no-project group last. A worktree joins the one listed project with its name. Names are
/// the last path component, widened to `parent/name` and then the full path while two
/// projects would read the same. `Project::sessions` holds indices into the entries.
pub fn group<'a>(entries: impl IntoIterator<Item = (&'a str, SystemTime)>) -> Vec<Project> {
    let entries: Vec<(&str, SystemTime)> = entries.into_iter().collect();
    let keys: Vec<&str> = entries.iter().map(|(cwd, _)| project_key(cwd)).collect();
    // Last component → the only non-worktree key with it; `None` once ambiguous.
    let mut owners = std::collections::HashMap::<String, Option<&str>>::new();
    for &key in keys.iter().filter(|k| !k.is_empty() && !is_worktree(k)) {
        owners
            .entry(leaf(key))
            .and_modify(|owner| {
                if *owner != Some(key) {
                    *owner = None;
                }
            })
            .or_insert(Some(key));
    }
    let mut groups: Vec<Project> = Vec::new();
    let mut slots = std::collections::HashMap::new();
    for (index, &(_, updated)) in entries.iter().enumerate() {
        let mut cwd = keys[index];
        if is_worktree(cwd)
            && let Some(Some(owner)) = owners.get(&leaf(cwd))
        {
            cwd = owner;
        }
        let slot = *slots.entry(cwd.to_owned()).or_insert_with(|| {
            groups.push(Project {
                cwd: cwd.to_owned(),
                name: leaf(cwd),
                updated,
                sessions: Vec::new(),
            });
            groups.len() - 1
        });
        let group = &mut groups[slot];
        group.updated = group.updated.max(updated);
        group.sessions.push(index);
    }
    groups.sort_by(|a, b| {
        a.cwd
            .is_empty()
            .cmp(&b.cwd.is_empty())
            .then_with(|| b.updated.cmp(&a.updated))
            .then_with(|| a.cwd.cmp(&b.cwd))
    });
    widen_names(&mut groups);
    groups
}

/// Widens the names of groups that would read the same: to `parent/name`, then to the
/// full path. The no-project group (empty `cwd`) is left alone.
pub(crate) fn widen_names(groups: &mut [Project]) {
    for wider in [with_parent as fn(&str) -> String, |cwd: &str| {
        cwd.to_owned()
    }] {
        let mut counts = std::collections::HashMap::<String, usize>::new();
        for group in groups.iter().filter(|g| !g.cwd.is_empty()) {
            *counts.entry(group.name.clone()).or_default() += 1;
        }
        for group in groups.iter_mut().filter(|g| !g.cwd.is_empty()) {
            if counts[&group.name] > 1 {
                group.name = wider(&group.cwd);
            }
        }
    }
}

/// `cwd` without trailing separators; a root keeps its first one (`/`, `C:\`).
pub(crate) fn project_key(cwd: &str) -> &str {
    let trimmed = cwd.trim_end_matches(['/', '\\']);
    let drive =
        trimmed.len() == 2 && trimmed.as_bytes()[0].is_ascii_alphabetic() && trimmed.ends_with(':');
    if (trimmed.is_empty() || drive) && trimmed.len() < cwd.len() {
        &cwd[..=trimmed.len()]
    } else {
        trimmed
    }
}

/// `…/worktrees/<id>/<name>`, the layout of Codex worktrees (`~/.codex/worktrees`).
pub(crate) fn is_worktree(key: &str) -> bool {
    Path::new(key)
        .parent()
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .is_some_and(|name| name == "worktrees")
}

/// Last path component, or the whole path when there is none (`/`, empty).
pub(crate) fn leaf(cwd: &str) -> String {
    Path::new(cwd)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(cwd)
        .to_owned()
}

/// `parent/name`, or the whole path when either component is missing.
pub(crate) fn with_parent(cwd: &str) -> String {
    let path = Path::new(cwd);
    let parent = path
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str());
    match (parent, path.file_name().and_then(|name| name.to_str())) {
        (Some(parent), Some(name)) => format!("{parent}/{name}"),
        _ => cwd.to_owned(),
    }
}

const SAMPLE_BYTES: u64 = 64 * 1024;
/// Longest record the head of a [`Sample`] reads to its end, past [`SAMPLE_BYTES`].
const SAMPLE_RECORD: u64 = 8 * 1024 * 1024;
const MAX_LINE: u64 = 128 * 1024 * 1024;
const MAX_TRANSCRIPT: u64 = 128 * 1024 * 1024;
/// Newest sessions listed per Agent; older ones are not read.
pub const MAX_SESSIONS: usize = 1000;
const MAX_MESSAGES: usize = 500;

pub fn root(provider: Provider) -> Result<PathBuf, String> {
    let (variable, directory) = match provider {
        Provider::Codex => ("CODEX_HOME", ".codex"),
        Provider::Antigravity => {
            return Err("Antigravity history belongs to the Host instance".into());
        }
        Provider::Claude => ("CLAUDE_CONFIG_DIR", ".claude"),
    };
    crate::runtime::login_env::var_os(variable)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(directory)))
        .ok_or_else(|| "Cannot locate Agent history directory".into())
}

fn collect(
    directory: &Path,
    depth: usize,
    files: &mut Vec<(SystemTime, PathBuf)>,
) -> std::io::Result<()> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() && depth > 0 {
            collect(&path, depth - 1, files)?;
        } else if kind.is_file() {
            // A compressed transcript is listed by its plain name, which [`open`] reads it
            // by. Both exist only while Codex turns one into the other: the plain one is
            // listed then, as Codex reads it.
            let listed = match uncompressed(&path) {
                Some(plain) => (!plain.exists()).then_some(plain),
                None => path
                    .extension()
                    .is_some_and(|ext| ext == "jsonl")
                    .then_some(path),
            };
            if let Some(listed) = listed {
                files.push((entry.metadata()?.modified()?, listed));
            }
        }
    }
    Ok(())
}

/// A saved transcript, opened by [`open`]. Codex compresses a rollout it has not written
/// to for about a week into one zstd frame, `<name>.jsonl.zst` in place of `<name>.jsonl`,
/// keeping its modification time. It decompresses it back before writing to it again, so
/// the rollout of a thread it runs is never compressed.
enum Saved {
    Plain(std::fs::File),
    Compressed(zstd::stream::read::Decoder<'static, std::io::BufReader<std::fs::File>>),
}
impl std::io::Read for Saved {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(file) => file.read(buf),
            Self::Compressed(stream) => stream.read(buf),
        }
    }
}

/// The transcript at `path` (a `.jsonl`), else the copy Codex compressed (see [`Saved`]).
fn open(path: &Path) -> std::io::Result<Saved> {
    match either(path, |path| std::fs::File::open(path))? {
        (file, false) => Ok(Saved::Plain(file)),
        (file, true) => Ok(Saved::Compressed(zstd::stream::read::Decoder::new(file)?)),
    }
}

/// [`std::fs::metadata`] of the transcript [`open`] opens.
fn metadata(path: &Path) -> std::io::Result<std::fs::Metadata> {
    either(path, |path| std::fs::metadata(path)).map(|(metadata, _)| metadata)
}

/// `get` of the transcript at `path`, else of its compressed copy, with whether it was
/// that copy.
fn either<T>(path: &Path, get: impl Fn(&Path) -> std::io::Result<T>) -> std::io::Result<(T, bool)> {
    let missing = |result: &std::io::Result<T>| {
        result
            .as_ref()
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    };
    let plain = get(path);
    if !missing(&plain) {
        return plain.map(|found| (found, false));
    }
    let mut name = path.as_os_str().to_owned();
    name.push(".zst");
    let compressed = get(Path::new(&name));
    // Codex writes one before removing the other: decompressed in the meantime.
    if missing(&compressed) {
        return get(path).map(|found| (found, false));
    }
    compressed.map(|found| (found, true))
}

/// The plain name of a compressed transcript: `<name>.jsonl` of `<name>.jsonl.zst`.
fn uncompressed(path: &Path) -> Option<PathBuf> {
    let plain = path.with_extension("");
    (path.extension()? == "zst" && plain.extension()? == "jsonl").then_some(plain)
}

/// Head and tail of a transcript; the middle of a long session is never parsed, nor read
/// but from a compressed one. The head ends with a whole record: the one [`SAMPLE_BYTES`]
/// cuts, often the first prompt with its pasted images, is read on to its end, up to
/// [`SAMPLE_RECORD`].
struct Sample {
    chunks: Vec<Vec<u8>>,
    /// The chunks hold every record: the file is short enough to be read through.
    whole: bool,
}
impl Sample {
    fn read(path: &Path) -> std::io::Result<Self> {
        match open(path)? {
            Saved::Plain(file) => Self::seek(file),
            Saved::Compressed(stream) => Self::stream(stream),
        }
    }

    /// The sample of a file, whose tail is sought.
    fn seek(file: std::fs::File) -> std::io::Result<Self> {
        use std::io::{Read, Seek, SeekFrom};
        let size = file.metadata()?.len();
        let mut file = std::io::BufReader::new(file);
        let head = Self::head(&mut file)?;
        Self::new(head, size, |offset| {
            file.seek(SeekFrom::Start(offset))?;
            let mut tail = Vec::new();
            file.take(SAMPLE_BYTES + 1).read_to_end(&mut tail)?;
            Ok(tail)
        })
    }

    /// The sample of a stream, which cannot seek: it is read through, keeping its last
    /// bytes for the tail. What lies past [`MAX_TRANSCRIPT`] is not read, as [`read`] reads
    /// no further.
    fn stream(stream: impl std::io::Read) -> std::io::Result<Self> {
        use std::io::BufRead;
        let mut stream = std::io::BufReader::new(stream.take(MAX_TRANSCRIPT));
        let head = Self::head(&mut stream)?;
        let keep = SAMPLE_BYTES as usize + 1;
        // From the head's last byte on, as `new` reads the tail.
        let mut tail: Vec<u8> = head.last().copied().into_iter().collect();
        let mut size = head.len() as u64;
        loop {
            let chunk = stream.fill_buf()?;
            if chunk.is_empty() {
                break;
            }
            let length = chunk.len();
            tail.extend_from_slice(chunk);
            stream.consume(length);
            size += length as u64;
            if tail.len() > 2 * keep {
                tail.drain(..tail.len() - keep);
            }
        }
        tail.drain(..tail.len().saturating_sub(keep));
        Self::new(head, size, |_| Ok(tail))
    }

    /// [`SAMPLE_BYTES`] of `reader`, read on to the end of the record they cut.
    fn head(reader: &mut impl std::io::BufRead) -> std::io::Result<Vec<u8>> {
        use std::io::{BufRead, Read};
        let mut head = Vec::new();
        reader.by_ref().take(SAMPLE_BYTES).read_to_end(&mut head)?;
        if head.len() as u64 == SAMPLE_BYTES && head.last() != Some(&b'\n') {
            reader
                .by_ref()
                .take(SAMPLE_RECORD)
                .read_until(b'\n', &mut head)?;
        }
        Ok(head)
    }

    /// The sample of a transcript of `size` bytes from its `head`; `tail` reads from the
    /// offset it is given to the end, at most [`SAMPLE_BYTES`] + 1 bytes.
    fn new(
        head: Vec<u8>,
        size: u64,
        tail: impl FnOnce(u64) -> std::io::Result<Vec<u8>>,
    ) -> std::io::Result<Self> {
        let read = head.len() as u64;
        let mut whole = size <= read;
        // The tail starts where the head ends when the head ends a record.
        let joined = head.last() == Some(&b'\n');
        let mut chunks = vec![head];
        if size > read {
            let offset = read.max(size.saturating_sub(SAMPLE_BYTES));
            whole = offset == read && joined;
            let tail = tail(offset.saturating_sub(1))?;
            if let Some(newline) = tail.iter().position(|&b| b == b'\n') {
                chunks.push(tail[newline + 1..].to_vec());
            }
        }
        Ok(Self { chunks, whole })
    }
    fn lines(&self) -> impl Iterator<Item = &[u8]> {
        self.chunks
            .iter()
            .flat_map(|chunk| chunk.split(|&b| b == b'\n'))
    }
    /// Records parsed on demand: a lookup that stops early never parses the
    /// message bodies that make up most of a sample.
    fn rows(&self) -> impl Iterator<Item = serde_json::Value> {
        self.lines()
            .filter_map(|line| serde_json::from_slice(line).ok())
    }
    /// [`Sample::rows`] of the head alone.
    fn head_rows(&self) -> impl Iterator<Item = serde_json::Value> {
        self.chunks[0]
            .split(|&b| b == b'\n')
            .filter_map(|line| serde_json::from_slice(line).ok())
    }
    /// Records containing one of `keys`, found by a text search before parsing.
    fn rows_with(&self, keys: &[&str]) -> Vec<serde_json::Value> {
        self.lines()
            .filter(|line| {
                std::str::from_utf8(line).is_ok_and(|line| keys.iter().any(|k| line.contains(k)))
            })
            .filter_map(|line| serde_json::from_slice(line).ok())
            .collect()
    }
    /// Use the tail when the sample does not cover the whole history.
    fn last_message_time(&self, provider: Provider) -> Option<SystemTime> {
        let read = if self.whole {
            &self.chunks[..]
        } else {
            &self.chunks[1..]
        };
        read.iter()
            .rev()
            .flat_map(|chunk| chunk.rsplit(|&b| b == b'\n'))
            .filter(|line| {
                std::str::from_utf8(line).is_ok_and(|line| line.contains("\"timestamp\""))
            })
            .find_map(|line| {
                let row: serde_json::Value = serde_json::from_slice(line).ok()?;
                message_time(provider, &row)
            })
    }
}

fn message_time(provider: Provider, row: &serde_json::Value) -> Option<SystemTime> {
    let time = crate::live::utc(row["timestamp"].as_str()?)?;
    let message = match provider {
        Provider::Codex => codex_message(row, &mut |_| None),
        Provider::Antigravity => None,
        Provider::Claude => claude_message(row),
    };
    message.map(|_| time)
}

fn text(value: &serde_json::Value) -> String {
    if let Some(text) = value.as_str() {
        return text.into();
    }
    value
        .as_array()
        .map(|blocks| {
            blocks
                .iter()
                .filter_map(|block| {
                    matches!(
                        block["type"].as_str(),
                        Some("text" | "input_text" | "output_text" | "Text")
                    )
                    .then(|| block["text"].as_str())
                    .flatten()
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

/// A rollout row's message; `elsewhere` finds what the image blocks of an `item_completed`
/// user message do not carry, as for [`images`].
fn codex_message(
    row: &serde_json::Value,
    elsewhere: &mut dyn FnMut(&serde_json::Value) -> Option<Image>,
) -> Option<Message> {
    let p = &row["payload"];
    let (role, content, images) = match (row["type"].as_str()?, p["type"].as_str()?) {
        ("event_msg", "user_message") => (Role::User, text(&p["message"]), Vec::new()),
        ("event_msg", "agent_message") => (Role::Assistant, text(&p["message"]), Vec::new()),
        ("event_msg", "item_completed") => return codex_item(&p["item"], elsewhere),
        ("response_item", "message") => match p["role"].as_str()? {
            "user" => {
                // Codex wraps each picture it was given as a file in `<image name=…>` and
                // `</image>` text blocks; they are not what the user typed.
                let typed: Vec<_> = p["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|block| {
                        !block["text"]
                            .as_str()
                            .is_some_and(|t| t.starts_with("<image name=") || t == "</image>")
                    })
                    .cloned()
                    .collect();
                (
                    Role::User,
                    text(&serde_json::Value::Array(typed)),
                    images(&p["content"], &mut |_| None),
                )
            }
            "assistant" => (Role::Assistant, text(&p["content"]), Vec::new()),
            _ => return None,
        },
        _ => return None,
    };
    codex_text(role, content, images)
}

/// A user or agent thread item, as completed in a rollout or served by app-server.
/// `elsewhere` is as for [`images`].
fn codex_item(
    item: &serde_json::Value,
    elsewhere: &mut dyn FnMut(&serde_json::Value) -> Option<Image>,
) -> Option<Message> {
    let role = match item["type"].as_str()? {
        "UserMessage" | "userMessage" => Role::User,
        "AgentMessage" | "agentMessage" => Role::Assistant,
        _ => return None,
    };
    let content = match text(&item["content"]) {
        content if content.is_empty() => text(&item["text"]),
        content => content,
    };
    let images = if role == Role::User {
        images(&item["content"], elsewhere)
    } else {
        Vec::new()
    };
    let mut message = codex_text(role, content, images)?;
    let questions: Vec<_> = item["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|question| {
            Some(Question {
                title: question["title"].as_str()?.to_owned(),
                options: question["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|option| option.as_str().map(str::to_owned))
                    .collect(),
            })
        })
        .collect();
    if let (Role::Assistant, Some(id), false) = (role, item["id"].as_str(), questions.is_empty()) {
        message.body = Body::Questions {
            id: id.to_owned(),
            questions,
        };
    }
    Some(message)
}

/// What a thread item that Codex reports completed while it runs shows, as history would
/// show it: a user's prompt or an agent's reply; `None` for any other item.
pub fn codex_item_message(item: &serde_json::Value) -> Option<Message> {
    codex_item(item, &mut file_image).map(|message| match message.body {
        Body::Questions { .. } => message,
        _ => {
            let mut shown =
                Message::new(message.role, message.text).with_annotations(message.annotations);
            if message.role == Role::User {
                shown.images = message.images;
            }
            shown
        }
    })
}

fn codex_text(role: Role, mut content: String, images: Vec<Image>) -> Option<Message> {
    let mut annotations = Vec::new();
    // Codex Desktop ends what the user sends with a newline; Meerkat sends it trimmed.
    if role == Role::User {
        // Codex's Claude history import stores compaction summaries as ordinary user items.
        if images.is_empty()
            && content.trim_start().starts_with(concat!(
                "This session is being continued from a previous conversation that ran out of context. ",
                "The summary below covers the earlier portion of the conversation.\n\nSummary:\n",
            ))
        {
            return None;
        }
        let (rest, picked) = response_annotations(content.trim());
        content = without_attachment_list(rest, images.len()).to_owned();
        annotations = picked;
    }
    // Codex stores an imported Claude Code session's tool calls and its end
    // marker as agent messages; they are not replies.
    let imported = role == Role::Assistant
        && (content.trim() == "<EXTERNAL SESSION IMPORTED>"
            || content.starts_with("[external_agent_tool_call")
            || content.starts_with("[external_agent_tool_result"));
    (!(content.trim().is_empty() && images.is_empty() && annotations.is_empty()) && !imported).then(
        || {
            Message::raw(role, content)
                .with_images(images)
                .with_annotations(annotations)
        },
    )
}

/// Whether a Claude Code record is a turn's own prompt or reply: what a session holds once
/// something is sent in it, unlike its settings, hook output and local commands.
pub(crate) fn claude_turn(row: &serde_json::Value) -> bool {
    matches!(row["type"].as_str(), Some("user" | "assistant"))
        && row["isMeta"].as_bool() != Some(true)
        && row["isSidechain"].as_bool() != Some(true)
}

fn claude_message(row: &serde_json::Value) -> Option<Message> {
    if row["isMeta"].as_bool() == Some(true)
        || row["isSidechain"].as_bool() == Some(true)
        || row["isCompactSummary"].as_bool() == Some(true)
    {
        return None;
    }
    // A message the user sent while a turn ran, which Claude Code took into that turn, is
    // recorded as a queued-command attachment; subagent completions use the same attachment
    // with another `commandMode` (see `subagents`). A subagent's report or another session's
    // message is queued as a prompt too, but injected as context (`isMeta`).
    let steered = row["type"] == "attachment"
        && row["attachment"]["type"] == "queued_command"
        && row["attachment"]["commandMode"] == "prompt"
        && row["attachment"]["isMeta"] != true;
    let (role, body) = match row["type"].as_str()? {
        _ if steered => (Role::User, &row["attachment"]["prompt"]),
        "user" => (Role::User, &row["message"]["content"]),
        "assistant" => (Role::Assistant, &row["message"]["content"]),
        _ => return None,
    };
    let mut content = text(body);
    let mut pictures = Vec::new();
    if role == Role::User {
        content = without_ide_context(&content).trim_end().to_owned();
        pictures = images(body, &mut |_| None);
    }
    (!(content.trim().is_empty() && pictures.is_empty()))
        .then(|| Message::raw(role, content).with_images(pictures))
}

/// Largest image file read for a `localImage` / `local_image` block.
const MAX_LOCAL_IMAGE: u64 = 32 * 1024 * 1024;

/// The user content blocks that carry an image; [`FILE_IMAGES`] name the file it was read
/// from (app-server's `localImage`, a rollout's `local_image`).
const IMAGE_BLOCKS: [&str; 4] = ["image", "input_image", "localImage", "local_image"];
const FILE_IMAGES: [&str; 2] = ["localImage", "local_image"];

/// Whether a user message's content has a block of one of `kinds`.
fn has_blocks(content: &serde_json::Value, kinds: &[&str]) -> bool {
    content.as_array().into_iter().flatten().any(|block| {
        block["type"]
            .as_str()
            .is_some_and(|kind| kinds.contains(&kind))
    })
}

/// The images in a user message's content blocks, in block order. A block whose image
/// cannot be read (remote URL, file id, bad data, missing file) still gives an image,
/// without data, so the message shows that something was sent.
///
/// A block that names the file its image was read from ([`FILE_IMAGES`]) carries no bytes:
/// `elsewhere` finds them. It is called once for every image block, in order, so that it can
/// pair the blocks with the images the session saved for them (see [`saved_or_file`]).
fn images(
    content: &serde_json::Value,
    elsewhere: &mut dyn FnMut(&serde_json::Value) -> Option<Image>,
) -> Vec<Image> {
    use base64::Engine as _;
    let data_url = |url: &serde_json::Value| -> Option<Vec<u8>> {
        let (_, data) = url
            .as_str()?
            .strip_prefix("data:")?
            .split_once(";base64,")?;
        base64::engine::general_purpose::STANDARD.decode(data).ok()
    };
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|block| {
            let kind = block["type"]
                .as_str()
                .filter(|kind| IMAGE_BLOCKS.contains(kind))?;
            let found = elsewhere(block);
            let unavailable = || Image::unavailable(block.to_string().as_bytes());
            let bytes = match kind {
                "image" if block["source"].is_object() => {
                    let source = &block["source"];
                    (source["type"] == "base64")
                        .then(|| {
                            let data = source["data"].as_str()?;
                            base64::engine::general_purpose::STANDARD.decode(data).ok()
                        })
                        .flatten()
                }
                "image" if block.get("fileId").is_some() => None,
                "image" => data_url(&block["image_url"]).or_else(|| data_url(&block["url"])),
                "input_image" => data_url(&block["image_url"]),
                // `localImage`, `local_image`: the bytes are elsewhere.
                _ => return Some(found.unwrap_or_else(unavailable)),
            };
            Some(match bytes {
                Some(bytes) => Image::from_bytes(bytes.into()),
                None => unavailable(),
            })
        })
        .collect()
}

/// For [`images`]: the image of a block that names its file, read from that file; `None`
/// for other blocks, and when the file is gone or larger than [`MAX_LOCAL_IMAGE`].
fn file_image(block: &serde_json::Value) -> Option<Image> {
    use std::io::Read;
    let kind = block["type"].as_str()?;
    let path = block["path"]
        .as_str()
        .filter(|_| FILE_IMAGES.contains(&kind))?;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_LOCAL_IMAGE + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= MAX_LOCAL_IMAGE).then(|| Image::from_bytes(bytes.into()))
}

/// For [`images`], given the next image `saved` for the turn: that image, else the block's
/// file. Codex Desktop and the terminal keep a sent image's bytes only in the turn's
/// `response_item` user message (`input_image`); the turn's `item_completed` user message,
/// and app-server, name the file it was read from instead (often deleted since). The
/// `input_image` blocks come in the same order as the turn's image blocks.
fn saved_or_file(saved: Option<Image>, block: &serde_json::Value) -> Option<Image> {
    saved
        .filter(|image| image.data.is_some())
        .or_else(|| file_image(block))
}

/// The turn a Codex rollout row belongs to: the one it names, else the last one started.
/// `turn` follows the turns started so far.
fn codex_turn(row: &serde_json::Value, turn: &mut Option<String>) -> Option<String> {
    let named = row["payload"]["turn_id"]
        .as_str()
        .filter(|id| !id.is_empty());
    if row["type"] == "turn_context" || row["payload"]["type"] == "task_started" {
        *turn = named.map(str::to_owned).or(turn.take());
    }
    named.map(str::to_owned).or_else(|| turn.clone())
}

/// The images of each turn's `response_item` user messages in the Codex rollout at `path`,
/// in order: the bytes Codex saved for the images sent in that turn. Empty when the file
/// cannot be read.
fn rollout_images(
    path: &Path,
) -> std::collections::HashMap<String, std::collections::VecDeque<Image>> {
    let mut saved: std::collections::HashMap<_, std::collections::VecDeque<_>> = Default::default();
    let Ok(file) = open(path) else {
        return saved;
    };
    let mut turn = None;
    // Only the rows that start a turn or carry an image are parsed.
    let _ = visit_matching(
        file,
        &["turn_context", "task_started", "input_image"],
        |row| {
            let anchor = codex_turn(&row, &mut turn);
            let p = &row["payload"];
            if row["type"] == "response_item" && p["type"] == "message" && p["role"] == "user" {
                let images = images(&p["content"], &mut |_| None);
                if !images.is_empty() {
                    saved
                        .entry(anchor.unwrap_or_default())
                        .or_default()
                        .extend(images);
                }
            }
        },
    );
    saved
}

/// The rollout file of Codex thread `id`, for [`open`]: `named` (where app-server says it
/// is) when that file or its compressed copy exists, else the `rollout-…-<id>.jsonl`
/// under the sessions folder of `root`.
fn rollout_file(root: &Path, id: &str, named: Option<PathBuf>) -> Option<PathBuf> {
    if let Some(path) = named.filter(|path| metadata(path).is_ok_and(|m| m.is_file())) {
        return Some(path);
    }
    let mut files = Vec::new();
    collect(&root.join("sessions"), 4, &mut files).ok()?;
    let suffix = format!("-{id}.jsonl");
    files.into_iter().map(|(_, path)| path).find(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("rollout-") && name.ends_with(&suffix))
    })
}

/// The task list the Codex rollout at `path` leaves, as [`read`] reads it from the whole
/// file; none when it cannot be read.
fn rollout_plan(path: &Path) -> plan::Plan {
    let mut list = plan::Plan::default();
    let Ok(file) = open(path) else {
        return list;
    };
    // Only the rows that call `update_plan` or carry a prompt are parsed.
    let _ = visit_matching(
        file,
        &["update_plan", "UserMessage", "user_message"],
        |row| {
            let prompt = row["type"] == "event_msg"
                && codex_message(&row, &mut |_| None).is_some_and(|m| m.role == Role::User);
            if prompt {
                list.prompt();
            }
            for update in plan::codex_row(&row) {
                list.apply(update);
            }
        },
    );
    list
}

/// The turns the Codex rollout at `path` times and counts; none when it cannot be read.
fn rollout_turns(path: &Path) -> usage::CodexTurns {
    let mut turns = usage::CodexTurns::default();
    let Ok(mut file) = open(path) else {
        return turns;
    };
    let mut turn = None;
    // Only the rows that start a turn, count its requests or end it are parsed.
    let keys = [
        "turn_context",
        "task_started",
        "token_count",
        "token_usage_record",
        "task_complete",
        "turn_aborted",
    ];
    let parsed = visit_matching(&mut file, &keys, |row| {
        let anchor = codex_turn(&row, &mut turn);
        turns.add(&row, anchor.as_deref());
    });
    if parsed.is_err() || std::io::Read::read(&mut file, &mut [0]).ok() != Some(0) {
        turns.context_window = None;
    }
    turns
}

/// What the tool results of a Claude Code user row changed: files written and commands
/// that ran. `tools` maps each `tool_use` id seen so far to its name and input.
pub fn claude_steps(
    row: &serde_json::Value,
    tools: &std::collections::HashMap<String, (String, serde_json::Value)>,
) -> Vec<activity::Step> {
    use activity::{Change, Command, FileChange, Step};
    let Some(blocks) = row["message"]["content"].as_array() else {
        return Vec::new();
    };
    let result = row
        .get("toolUseResult")
        .filter(|v| v.is_object())
        .unwrap_or(&row["tool_use_result"]);
    let mut steps = Vec::new();
    for block in blocks {
        if block["type"] != "tool_result" {
            continue;
        }
        let Some((name, input)) = block["tool_use_id"].as_str().and_then(|id| tools.get(id)) else {
            continue;
        };
        let path = result["filePath"].as_str().unwrap_or("");
        let patch = result["structuredPatch"]
            .as_array()
            .filter(|p| !p.is_empty());
        if result["type"] == "create" {
            steps.push(Step::File(FileChange::created(
                path.to_owned(),
                result["content"].as_str().unwrap_or(""),
            )));
        } else if let Some(patch) = patch {
            let number =
                |hunk: &serde_json::Value, key: &str| hunk[key].as_u64().unwrap_or(0) as usize;
            let hunks = patch
                .iter()
                .map(|hunk| activity::Hunk {
                    old_start: number(hunk, "oldStart"),
                    new_start: number(hunk, "newStart"),
                    lines: hunk["lines"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|line| line.as_str().and_then(activity::diff_line))
                        .collect(),
                })
                .collect();
            steps.push(Step::File(FileChange::new(
                path.to_owned(),
                None,
                Change::Edit,
                hunks,
            )));
        } else if name == "Bash" {
            let failed = block["is_error"].as_bool() == Some(true);
            if failed && !text(&block["content"]).starts_with("Exit code ") {
                continue;
            }
            if let Some(command) = input["command"].as_str() {
                steps.push(Step::Command(Command {
                    command: command.to_owned(),
                    description: input["description"].as_str().map(str::to_owned),
                    failed,
                }));
            }
        }
    }
    steps
}

pub fn list(provider: Provider, root: &Path) -> Result<Listing, String> {
    let directory = root.join(match provider {
        Provider::Codex => "sessions",
        Provider::Antigravity => antigravity::DIRECTORY,
        Provider::Claude => "projects",
    });
    let mut files = Vec::new();
    collect(
        &directory,
        if provider == Provider::Codex { 4 } else { 1 },
        &mut files,
    )
    .map_err(|e| {
        format!(
            "Cannot list {} history at {}: {e}",
            provider.label(),
            directory.display()
        )
    })?;
    files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut titles = std::collections::HashMap::new();
    let mut issues = 0;
    if provider == Provider::Codex {
        // The index is append-only: the last title for an ID wins.
        match std::fs::File::open(root.join("session_index.jsonl")) {
            Ok(file) => visit(file, |row| {
                if let (Some(id), Some(title)) = (row["id"].as_str(), row["thread_name"].as_str()) {
                    titles.insert(id.to_owned(), title.to_owned());
                }
            })
            .map(|bad| issues += usize::from(bad))
            .map_err(|e| e.to_string())?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => issues += 1,
        }
    }
    let mut sessions = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    // Sampling is bound by file reads and JSON parsing; spread each batch of
    // files over a few threads and keep the newest-first order.
    'files: for batch in files.chunks(256) {
        let parts: Vec<_> = batch.chunks(batch.len().div_ceil(workers)).collect();
        let entries: Vec<_> = std::thread::scope(|scope| {
            let handles: Vec<_> = parts
                .iter()
                .map(|part| {
                    scope.spawn(|| {
                        part.iter()
                            .map(|(_, path)| entry(provider, path, &titles))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles
                .into_iter()
                .zip(&parts)
                .flat_map(|(handle, part)| {
                    handle.join().unwrap_or_else(|_| vec![Err(()); part.len()])
                })
                .collect()
        });
        for entry in entries {
            let session = match entry {
                Ok(Some(found)) => found,
                Ok(None) => continue,
                Err(()) => {
                    issues += 1;
                    continue;
                }
            };
            if session.id.is_empty() || !seen.insert(session.id.clone()) {
                continue;
            }
            sessions.push(session);
            if sessions.len() == MAX_SESSIONS {
                break 'files;
            }
        }
    }
    Ok(Listing { gone_dirs: gone_dirs(&sessions), sessions, warning: (issues > 0).then(|| format!("{issues} history files or index records could not be read. / 部分历史记录无法读取。")), ..Default::default() })
}

/// The session saved in one history file; `None` for sub-agent sessions and `Err` when
/// the file cannot be read or identified.
///
/// Its last user or assistant message dates the session. Legacy files without
/// timestamped messages fall back to creation time.
fn entry(
    provider: Provider,
    path: &Path,
    titles: &std::collections::HashMap<String, String>,
) -> Result<Option<Session>, ()> {
    if provider == Provider::Antigravity {
        return antigravity::entry(path).map(Some).map_err(|_| ());
    }
    let sample = Sample::read(path).map_err(|_| ())?;
    // Claude Code may save a transcript before its first prompt: empty (`claude
    // remote-control`), or with only settings, hook output and local commands (`/resume`
    // cancelled). Nothing was sent in it yet; leave it for a later scan. A transcript too
    // long to read through is taken to hold a conversation, and one with a record that does
    // not parse is left to report.
    if provider == Provider::Claude
        && sample.whole
        && sample
            .lines()
            .filter(|line| !line.is_empty())
            .all(|line| serde_json::from_slice(line).is_ok_and(|row| !claude_turn(&row)))
    {
        return Ok(None);
    }
    let (id, cwd, title, source, source_raw) = match provider {
        Provider::Antigravity => unreachable!("Host transcript parsed above"),
        Provider::Codex => {
            let meta = sample
                .rows()
                .find(|r| r["type"] == "session_meta")
                .map(|mut r| r["payload"].take())
                .ok_or(())?;
            if meta["source"].is_object()
                || meta["source"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("sub"))
            {
                return Ok(None);
            }
            let id = meta["id"]
                .as_str()
                .or_else(|| meta["session_id"].as_str())
                .ok_or(())?;
            let title = titles.get(id).cloned().unwrap_or_else(|| {
                sample
                    .rows()
                    .filter_map(|r| codex_message(&r, &mut |_| None))
                    // Images are not read for a title; a message of images alone has none.
                    .find(|m| m.role == Role::User && !m.text.is_empty())
                    .map(|m| m.text)
                    .unwrap_or_default()
            });
            let originator = meta["originator"].as_str();
            (
                id.to_owned(),
                meta["cwd"].as_str().unwrap_or("").to_owned(),
                title,
                originator.map(codex_source),
                originator.map(str::to_owned),
            )
        }
        Provider::Claude => {
            let id = sample
                .rows()
                .find_map(|r| {
                    (r["isSidechain"].as_bool() != Some(true))
                        .then(|| r["sessionId"].as_str().map(str::to_owned))
                        .flatten()
                })
                .ok_or(())?;
            let cwd = sample
                .rows()
                .find_map(|r| r["cwd"].as_str().map(str::to_owned))
                .unwrap_or_default();
            let named = sample.rows_with(&["\"customTitle\"", "\"aiTitle\"", "\"summary\""]);
            let title = ["customTitle", "aiTitle", "summary"]
                .into_iter()
                .find_map(|key| named.iter().rev().find_map(|r| r[key].as_str()))
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    // The first prompt, from the head: the tail moves on as the session
                    // runs, and a message read there would retitle it with each reply.
                    sample
                        .head_rows()
                        .filter_map(|r| claude_message(&r))
                        .find(|m| m.role == Role::User)
                        .map(|m| m.text)
                        .unwrap_or_default()
                });
            let metadata = sample.rows_with(&["\"entrypoint\"", "\"tag\""]);
            let entrypoint = metadata.iter().find_map(|row| row["entrypoint"].as_str());
            let tagged = metadata
                .iter()
                .rev()
                .find(|row| row["type"] == "tag")
                .is_some_and(|row| row["tag"] == "meerkat");
            let source = if tagged {
                Some(SessionSource::Meerkat)
            } else {
                entrypoint.map(|ep| claude_source(Some(ep), false))
            };
            let source_raw = if tagged {
                Some("meerkat".to_owned())
            } else {
                entrypoint.map(str::to_owned)
            };
            (id, cwd, title, source, source_raw)
        }
    };
    Ok(Some(Session {
        provider,
        title: title_line(&title, &id),
        id,
        cwd,
        source,
        source_raw,
        origin: Origin::File(path.to_path_buf()),
        updated: sample
            .last_message_time(provider)
            .or_else(|| {
                // A large tool result can push the last reply outside the sampled tail.
                if sample.whole {
                    return None;
                }
                let mut last = None;
                let file = open(path).ok()?;
                let _ = visit_matching(file, &["\"timestamp\""], |row| {
                    if let Some(time) = message_time(provider, &row) {
                        last = Some(time);
                    }
                });
                last
            })
            .unwrap_or_else(|| {
                metadata(path)
                    .and_then(|file| file.created())
                    .unwrap_or(SystemTime::UNIX_EPOCH)
            }),
    }))
}

/// Stream bounded records; tolerate a concurrently written trailing record and
/// report skipped/oversized records without rewriting the native transcript.
fn visit(file: impl std::io::Read, record: impl FnMut(serde_json::Value)) -> std::io::Result<bool> {
    visit_matching(file, &[], record)
}

/// [`visit`] for the records whose line contains one of `keys`, found by a text search
/// before parsing; every record when `keys` is empty.
fn visit_matching(
    file: impl std::io::Read,
    keys: &[&str],
    mut record: impl FnMut(serde_json::Value),
) -> std::io::Result<bool> {
    use std::io::{BufRead, Read};
    let mut reader = std::io::BufReader::new(file.take(MAX_TRANSCRIPT));
    let mut warning = false;
    loop {
        let mut bytes = Vec::new();
        let count = reader
            .by_ref()
            .take(MAX_LINE + 1)
            .read_until(b'\n', &mut bytes)?;
        if count == 0 {
            break;
        }
        if count as u64 > MAX_LINE {
            if bytes.last() != Some(&b'\n') {
                reader.skip_until(b'\n')?;
            }
            warning = true;
            continue;
        }
        if bytes.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        if !keys.is_empty()
            && !std::str::from_utf8(&bytes).is_ok_and(|line| keys.iter().any(|k| line.contains(k)))
        {
            continue;
        }
        match serde_json::from_slice(&bytes) {
            Ok(row) => record(row),
            Err(_) => warning = true,
        }
    }
    Ok(warning)
}

/// Keeps the newest messages (and the activity after them) in order, parses their bodies and explains any omission.
fn transcript(
    records: Vec<activity::Record>,
    oversized: bool,
    gap: bool,
    skipped: bool,
    clipped: bool,
) -> Transcript {
    let (mut messages, mut activity, mut turns, plan) = activity::split(records);
    let truncated = messages.len() > MAX_MESSAGES;
    if truncated {
        let drained = messages.len() - MAX_MESSAGES;
        messages.drain(..drained);
        activity.retain(|a| a.after >= drained);
        for a in &mut activity {
            Arc::make_mut(a).after -= drained;
        }
        // A turn ending where the kept messages begin has lost its reply.
        turns.retain(|t| t.after > drained);
        for t in &mut turns {
            t.after -= drained;
        }
    }
    decorate(&mut messages);
    let warning = if oversized {
        Some("Session exceeds the preview size limit. / 会话超出预览大小限制。".into())
    } else if gap {
        Some("History has a gap; Claude does not read what precedes it when continuing. / 历史记录有断档，继续会话时 Claude 不会读取断档之前的内容。".into())
    } else if skipped {
        Some("Some incomplete or invalid history records were skipped. / 已跳过未写完或无效的历史记录。".into())
    } else if clipped || truncated {
        Some(
            "Showing a shortened preview of this long session. / 当前显示长会话的截取预览。".into(),
        )
    } else {
        None
    };
    Transcript {
        context_window: None,
        messages: messages.into_iter().map(Arc::new).collect(),
        activity,
        turns,
        warning,
        inflight: Default::default(),
        plan,
    }
}

/// One version of a Claude record on the `parentUuid` chain.
struct ChainNode {
    id: String,
    parent: Option<usize>,
    /// Its `parentUuid` names a record the file does not hold.
    orphan: bool,
    time: Option<SystemTime>,
    records: Vec<activity::Record>,
    /// A compaction boundary: Claude Code resumes from it on.
    boundary: bool,
    /// Results of calls its parent row makes. Claude Code saves each of parallel calls as a
    /// row and each result under its call's row, so all but the last result are off the
    /// chain; they belong to it all the same.
    results: bool,
}

/// How far back Claude Code looks for the record an orphan follows.
const CLAUDE_TIME_FALLBACK: Duration = Duration::from_secs(5);

/// The record Claude Code continues an orphan's chain with (`tengu_chain_timestamp_fallback`):
/// the latest one at most [`CLAUDE_TIME_FALLBACK`] older, the earliest in the file on a tie.
/// Unlike Claude Code it looks only before the orphan in the file, so the walk always ends.
fn claude_time_fallback(nodes: &[ChainNode], orphan: usize) -> Option<usize> {
    let at = nodes[orphan].time?;
    let mut best: Option<(usize, Duration)> = None;
    for (index, node) in nodes[..orphan].iter().enumerate() {
        let Some(age) = node.time.and_then(|time| at.duration_since(time).ok()) else {
            continue;
        };
        if age <= CLAUDE_TIME_FALLBACK && best.is_none_or(|(_, best)| age < best) {
            best = Some((index, age));
        }
    }
    best.map(|(index, _)| index)
}

pub fn read(provider: Provider, session: &Session) -> Result<Transcript, String> {
    use std::collections::{HashMap, HashSet};
    let Origin::File(path) = &session.origin else {
        return Err(
            "Session is served by Codex app-server. / 该会话需通过 Codex app-server 读取。".into(),
        );
    };
    if provider == Provider::Antigravity {
        if path.extension().is_some_and(|ext| ext == "db") {
            return antigravity_cli::read(path);
        }
        return antigravity::read(path)
            .map_err(|e| format!("Cannot read Antigravity history: {e}"));
    }
    let mut file = open(path).map_err(|e| format!("Cannot read session: {e}"))?;
    let mut records = Vec::new();
    let mut fallback = Vec::new();
    // Claude: queued subagent completions, which are off the parent chain.
    let mut queued = Vec::new();
    let mut tools: HashMap<String, (String, serde_json::Value)> = HashMap::new();
    // Claude: the tool calls the rows read so far started and have not seen end.
    let mut inflight = activity::InFlight::default();
    // Keep immutable record versions. Compaction may replay the same UUID with
    // a new parent; overwriting it would introduce cycles into earlier history.
    // Each node: uuid, parent, records, and whether it is a compaction boundary.
    let mut nodes: Vec<ChainNode> = Vec::new();
    let mut by_id: HashMap<String, usize> = HashMap::new();
    // Claude: the node of each tool call.
    let mut calls: HashMap<String, usize> = HashMap::new();
    let mut leaf = None;
    // Codex: the turn the rows read so far belong to, for rows that do not name it.
    let mut turn: Option<String> = None;
    // Codex: what each turn took, placed after its messages once they are all read.
    let mut codex_turns = usage::CodexTurns::default();
    // Codex: the images each turn's `response_item` user messages carry, not yet taken by
    // the image blocks of its `item_completed` ones; see `images`.
    let mut saved: HashMap<String, std::collections::VecDeque<Image>> = HashMap::new();
    let malformed = visit(&mut file, |row| {
        if provider == Provider::Codex {
            let anchor = codex_turn(&row, &mut turn);
            codex_turns.add(&row, anchor.as_deref());
            let key = anchor.clone().unwrap_or_default();
            let message = codex_message(&row, &mut |block| {
                saved_or_file(saved.get_mut(&key).and_then(|turn| turn.pop_front()), block)
            });
            if let Some(mut message) = message {
                message.anchor = anchor;
                if row["type"] == "event_msg" {
                    records.push(activity::Record::Message(message));
                } else {
                    if message.role == Role::User && !message.images.is_empty() {
                        saved
                            .entry(key)
                            .or_default()
                            .extend(message.images.iter().cloned());
                    }
                    fallback.push(activity::Record::Message(message));
                }
            } else if row["type"] == "event_msg" && row["payload"]["type"] == "item_completed" {
                records.extend(
                    activity::codex_steps(&row["payload"]["item"])
                        .into_iter()
                        .map(activity::Record::Step),
                );
            } else {
                records.extend(
                    plan::codex_row(&row)
                        .into_iter()
                        .map(activity::Record::Plan),
                );
            }
        } else if row["isSidechain"].as_bool() != Some(true) {
            if row["type"] == "queue-operation" {
                queued.extend(subagents::claude(&row));
            }
            let message = claude_message(&row);
            let blocks = row["message"]["content"].as_array();
            // Injected context (`isMeta`) is no prompt.
            if row["type"] == "user"
                && row["isMeta"] != true
                && !blocks.is_some_and(|b| b.iter().any(|b| b["type"] == "tool_result"))
            {
                // A new prompt: the turn before it was stopped.
                inflight.clear();
            } else if row["type"] == "system" && row["subtype"] == "turn_duration" {
                inflight.clear();
            }
            for block in blocks.into_iter().flatten() {
                if block["type"] == "tool_result"
                    && let Some(id) = block["tool_use_id"].as_str()
                {
                    inflight.finish(id);
                }
            }
            if row["type"] == "assistant" {
                for block in row["message"]["content"].as_array().into_iter().flatten() {
                    if let (Some(id), "tool_use") =
                        (block["id"].as_str(), block["type"].as_str().unwrap_or(""))
                    {
                        let name = block["name"].as_str().unwrap_or("");
                        inflight.start(id, activity::claude_doing(name, &block["input"]));
                        if row["uuid"].is_string() {
                            calls.insert(id.to_owned(), nodes.len());
                        }
                        tools.insert(
                            id.to_owned(),
                            (
                                block["name"].as_str().unwrap_or("").to_owned(),
                                block["input"].clone(),
                            ),
                        );
                    }
                }
            }
            if let Some(id) = row["uuid"].as_str() {
                let message = message.map(|message| Message {
                    anchor: Some(id.to_owned()),
                    ..message
                });
                let parent_id = row["parentUuid"].as_str();
                let boundary = row["subtype"] == "compact_boundary";
                let parent = if boundary {
                    // logicalParentUuid can point forward into the preserved
                    // segment. In that case link to the pre-boundary version.
                    row["logicalParentUuid"]
                        .as_str()
                        .and_then(|id| by_id.get(id).copied())
                        .or(leaf)
                } else {
                    parent_id.and_then(|id| by_id.get(id).copied())
                };
                let orphan = !boundary && parent_id.is_some() && parent.is_none();
                let index = nodes.len();
                let mut answered = blocks
                    .into_iter()
                    .flatten()
                    .filter(|block| block["type"] == "tool_result")
                    .map(|block| block["tool_use_id"].as_str().and_then(|id| calls.get(id)))
                    .peekable();
                let results = row["type"] == "user"
                    && parent.is_some()
                    && answered.peek().is_some()
                    && answered.all(|call| call.copied() == parent);
                // A prompt's turn begins before it; a response's ends after its reply.
                let mark = usage::claude(&row);
                let (before, after) = match mark {
                    Some(usage::Mark::Asked(_)) => (mark, None),
                    _ => (None, mark),
                };
                let mut payload: Vec<_> = before.map(activity::Record::Mark).into_iter().collect();
                payload.extend(message.map(activity::Record::Message));
                payload.extend(after.map(activity::Record::Mark));
                payload.extend(
                    subagents::claude(&row)
                        .into_iter()
                        .map(activity::Record::Step),
                );
                if row["type"] == "user" {
                    payload.extend(
                        claude_steps(&row, &tools)
                            .into_iter()
                            .map(activity::Record::Step),
                    );
                    payload.extend(
                        plan::claude(&row, &tools)
                            .into_iter()
                            .map(activity::Record::Plan),
                    );
                }
                nodes.push(ChainNode {
                    id: id.to_owned(),
                    parent,
                    orphan,
                    time: row["timestamp"].as_str().and_then(crate::live::utc),
                    records: payload,
                    boundary,
                    results,
                });
                by_id.insert(id.to_owned(), index);
                leaf = Some(index);
            } else if let Some(message) = message {
                fallback.push(activity::Record::Message(message));
            }
        }
    })
    .map_err(|e| format!("Cannot read session: {e}"))?;
    // `visit` stops at the size limit; a compressed transcript tells its size only so.
    let oversized = std::io::Read::read(&mut file, &mut [0]).is_ok_and(|more| more > 0);
    // The shown chain crosses a gap Claude Code cannot bridge: it resumes from there on.
    let mut gap = false;
    if provider == Provider::Claude {
        let mut visited = HashSet::new();
        let mut chains = Vec::new();
        // Off-chain results by the node of their calls, newest first like the walk.
        let mut results: HashMap<usize, Vec<usize>> = HashMap::new();
        for (index, node) in nodes.iter().enumerate().rev() {
            if let (true, Some(parent)) = (node.results, node.parent) {
                results.entry(parent).or_default().push(index);
            }
        }
        // Past the last compaction boundary or a gap: Claude Code resumes the session from
        // there on, so a Fork finds no message before it.
        let mut compacted = false;
        while let Some(index) = leaf {
            // A result on the chain was taken already; the others follow their calls.
            let after = results.remove(&index).unwrap_or_default();
            for index in after.into_iter().chain([index]) {
                let node = &mut nodes[index];
                // Replayed preserved messages share UUIDs; display each once.
                if visited.insert(node.id.clone()) {
                    let mut payload = std::mem::take(&mut node.records);
                    if compacted {
                        for record in &mut payload {
                            if let activity::Record::Message(message) = record {
                                message.anchor = None;
                            }
                        }
                    }
                    // Newest first like the walk itself; the node's own order is restored
                    // below.
                    chains.push(payload);
                }
            }
            let node = &nodes[index];
            compacted |= node.boundary;
            leaf = node.parent;
            if node.orphan {
                leaf = claude_time_fallback(&nodes, index);
                if leaf.is_none() {
                    // A record was lost (e.g. on a full disk). Show what precedes it in the
                    // file anyway, as Claude desktop does.
                    leaf = index.checked_sub(1);
                    gap |= leaf.is_some();
                    compacted = true;
                }
            }
        }
        chains.reverse();
        records = chains.into_iter().flatten().collect();
        // After the chain: each completion names its run, so a late earlier one is ignored.
        records.extend(queued.into_iter().map(activity::Record::Step));
    }
    if !records
        .iter()
        .any(|r| matches!(r, activity::Record::Message(_)))
    {
        records = fallback;
    }
    let context_window = codex_turns.context_window;
    if provider == Provider::Codex {
        records = codex_turns.place(records);
    }
    let mut read = transcript(records, oversized, gap, malformed, false);
    read.context_window = context_window.filter(|_| !oversized);
    read.inflight = inflight;
    Ok(read)
}

/// The session saved in the native transcript at `path`, as [`list`] lists it; `None`
/// when the file cannot be read or holds a sub-agent's session.
pub fn session_file(provider: Provider, path: &Path) -> Option<Session> {
    inspect_session_file(provider, path).ok().flatten()
}

/// `Ok(None)` identifies a helper transcript; `Err` means metadata is unavailable.
/// Liveness discovery must distinguish these so helpers cannot reappear via writer locks.
pub fn inspect_session_file(provider: Provider, path: &Path) -> Result<Option<Session>, String> {
    entry(provider, path, &Default::default())
        .map_err(|_| "Session metadata unavailable".to_owned())
}

/// Latest nonempty persisted CLI names. Malformed trailing rows may be mid-write.
pub fn codex_titles(root: &Path) -> std::collections::HashMap<String, String> {
    codex_titles_matching(root, |_| true)
}

pub(crate) fn codex_titles_matching(
    root: &Path,
    include: impl Fn(&str) -> bool,
) -> std::collections::HashMap<String, String> {
    let mut titles = std::collections::HashMap::new();
    if let Ok(file) = std::fs::File::open(root.join("session_index.jsonl")) {
        let _ = visit(file, |row| {
            if let (Some(id), Some(title)) = (row["id"].as_str(), row["thread_name"].as_str())
                && include(id)
                && !title.trim().is_empty()
            {
                titles.insert(id.to_owned(), title_line(title, id));
            }
        });
    }
    titles
}

/// Codex history as Codex Desktop shows it: through `codex app-server` when an
/// executable is given, otherwise (or when it fails) from the native session files.
pub fn list_codex(root: &Path, executable: Option<&Path>) -> Result<Listing, String> {
    let mut listing = match executable.filter(|_| root.is_dir()) {
        // Without a Codex home there is no history to serve.
        None => list(Provider::Codex, root)?,
        Some(executable) => app_server::list(executable, root).or_else(|error| {
            let mut listing = list(Provider::Codex, root)?;
            listing.warning = Some(format!(
                "{error}; showing local session files only. / Codex app-server 不可用，仅显示本地会话文件。"
            ));
            Ok::<_, String>(listing)
        })?,
    };
    listing.imports = codex_imports(root);
    Ok(listing)
}

/// The Claude Code sessions Codex Desktop imported, by the thread holding each. An
/// unreadable record imports nothing: its threads list as Codex's own.
fn codex_imports(root: &Path) -> std::collections::HashMap<String, Import> {
    let path = root.join("external_agent_session_imports.json");
    let record: serde_json::Value = match std::fs::read(&path)
        .map_err(|e| (e.kind() != std::io::ErrorKind::NotFound).then(|| e.to_string()))
        .and_then(|bytes| serde_json::from_slice(&bytes).map_err(|e| Some(e.to_string())))
    {
        Ok(record) => record,
        Err(error) => {
            if let Some(error) = error {
                log::warn!("Cannot read {}: {error}", path.display());
            }
            return Default::default();
        }
    };
    record["records"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|import| {
            let thread = import["imported_thread_id"]
                .as_str()
                .filter(|id| !id.is_empty())?;
            // A Claude Code transcript is named by its session id.
            let claude_id = Path::new(import["source_path"].as_str()?)
                .file_stem()?
                .to_str()?;
            let at = SystemTime::UNIX_EPOCH
                + std::time::Duration::from_secs(import["imported_at"].as_u64()?);
            Some((
                thread.to_owned(),
                Import {
                    claude_id: claude_id.to_owned(),
                    at,
                },
            ))
        })
        .collect()
}

/// Reads a session listed by [`list_codex`].
pub fn read_codex(
    root: &Path,
    executable: Option<&Path>,
    session: &Session,
) -> Result<Transcript, String> {
    match (&session.origin, executable) {
        (Origin::File(_), _) => read(Provider::Codex, session),
        (Origin::AppServer, Some(executable)) => app_server::read(executable, root, session),
        (Origin::AppServer, None) => {
            Err("Codex runtime unavailable. / 找不到 Codex 运行环境。".into())
        }
    }
}

/// A remote read has one total deadline, including app-server initialization and all pages.
pub fn read_codex_bounded(
    root: &Path,
    executable: Option<&Path>,
    session: &Session,
    budget: std::time::Duration,
) -> Result<Transcript, String> {
    match (&session.origin, executable) {
        (Origin::AppServer, Some(executable)) => {
            app_server::read_bounded(executable, root, session, Some(budget))
        }
        _ => read_codex(root, executable, session),
    }
}

/// The Codex executable runtime detection would choose; see
/// [`RuntimeResolver::resolve_cached`].
pub fn codex_executable(custom: Option<&Path>, cached: Option<&Path>) -> Option<PathBuf> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    runtime
        .block_on(RuntimeResolver::default().resolve_cached(Provider::Codex, custom, cached))
        .ok()
        .map(|found| found.executable)
}

#[derive(Clone, Debug)]
pub enum Loaded {
    List(Provider, u64, Result<Listing, String>),
    /// What [`Job::Conversation`] read, under its ticket.
    Conversation(u64, Result<Transcript, String>),
    /// What [`Job::Detail`] read, under its ticket.
    Detail(u64, Result<Transcript, String>),
}
#[derive(Clone, Debug)]
pub enum Job {
    List(Provider, u64),
    /// Reads a session for a conversation continuing it; the `u64` is the conversation's
    /// ticket for this read.
    Conversation(Provider, u64, Session),
    /// Reads a session as `Conversation` does, for protocol clients reading a session the
    /// Host has not opened (the `u64` is the Host's ticket for it); an app-server read stops
    /// at [`DETAIL_READ_BUDGET`], as a phone's does.
    Detail(Provider, u64, Session),
}

/// The longest a [`Job::Detail`] read through Codex app-server takes, start included.
pub const DETAIL_READ_BUDGET: Duration = Duration::from_secs(5);
impl Job {
    /// `custom`/`cached`: configured and last detected runtime paths, used to reach Codex app-server.
    pub fn run(self, custom: &RuntimePaths, cached: &RuntimePaths) -> Loaded {
        self.run_in(custom, cached, None)
    }

    /// [`run`](Self::run) with `root_override` (the Host's test-only provider root) in place
    /// of both Agents' config folders, so a test never reads the real ones.
    pub fn run_in(
        self,
        custom: &RuntimePaths,
        cached: &RuntimePaths,
        root_override: Option<&Path>,
    ) -> Loaded {
        let codex = || codex_executable(custom.get(Provider::Codex), cached.get(Provider::Codex));
        let root_of = |provider| match root_override {
            Some(root) => Ok(root.to_owned()),
            None => root(provider),
        };
        let messages = |provider, session: &Session| match (provider, &session.origin) {
            (Provider::Codex, Origin::AppServer) => {
                root_of(provider).and_then(|root| read_codex(&root, codex().as_deref(), session))
            }
            _ => read(provider, session),
        };
        match self {
            Self::List(provider, generation) => Loaded::List(
                provider,
                generation,
                root_of(provider).and_then(|root| match provider {
                    Provider::Codex => list_codex(&root, codex().as_deref()),
                    Provider::Claude | Provider::Antigravity => list(provider, &root),
                }),
            ),
            Self::Conversation(provider, ticket, session) => {
                Loaded::Conversation(ticket, messages(provider, &session))
            }
            Self::Detail(provider, ticket, session) => Loaded::Detail(
                ticket,
                match (provider, &session.origin) {
                    (Provider::Codex, Origin::AppServer) => root_of(provider).and_then(|root| {
                        read_codex_bounded(&root, codex().as_deref(), &session, DETAIL_READ_BUDGET)
                    }),
                    _ => read(provider, &session),
                },
            ),
        }
    }
}

/// Default minimum interval between background listings.
pub const RELIST_INTERVAL: Duration = Duration::from_secs(2);

/// The Agents whose history the browser lists, in a fixed order.
const PROVIDERS: [Provider; 3] = [Provider::Codex, Provider::Claude, Provider::Antigravity];

fn slot(provider: Provider) -> usize {
    match provider {
        Provider::Codex => 0,
        Provider::Claude => 1,
        Provider::Antigravity => 2,
    }
}

/// Per Agent, Codex first: the working directories of its latest listing that no longer
/// exist.
pub type GoneDirs = [std::collections::HashSet<String>; 3];

/// Whether an Agent's latest listing found `cwd` no longer exists, by its `dirs`.
pub fn dir_gone(dirs: &GoneDirs, cwd: &str) -> bool {
    dirs.iter().any(|dirs| dirs.contains(cwd))
}

/// Both Agents' history in one list. Each Agent is listed by its own job; one failing
/// leaves the other's sessions in place.
pub struct Browser {
    pub(crate) agy_modes: std::collections::HashMap<String, String>,
    pub(crate) agy_running: Arc<std::collections::BTreeSet<String>>,
    /// Both Agents' shown sessions, newest first: `listed` without hidden Claude imports.
    /// Replaced, never changed in place, so the copies of it share it while it stands.
    pub sessions: Arc<[Session]>,
    /// Both Agents' listed sessions, newest first.
    listed: Vec<Session>,
    /// The latest Codex listing's [`Listing::imports`].
    imports: std::collections::HashMap<String, Import>,
    /// Codex app-server project records, keyed by their stable project id; `None` while
    /// the Codex listing could not read them (see [`Listing::codex_projects`]).
    codex_projects: Option<std::collections::HashMap<String, CodexProject>>,
    /// Whether Codex copies of listed Claude Code sessions are hidden; see [`Self::hides`].
    hide_claude_imports: bool,
    has_antigravity_history: bool,
    /// See [`Self::truncated`]; recomputed whenever `sessions` is replaced.
    truncated: bool,
    /// The Agents' listing errors and warnings, one line each, prefixed by the Agent.
    pub list_error: Option<String>,
    /// Per Agent, in [`PROVIDERS`] order: its listing error or warning.
    list_errors: [Option<String>; 3],
    /// Per Agent: [`Listing::gone_dirs`] of its latest listing; shared as `sessions`.
    gone_dirs: Arc<GoneDirs>,
    /// Per Agent: the generation of its latest listing; older answers are dropped.
    list_generation: [u64; 3],
    /// Per Agent: a listing is queued or out and not back yet.
    listing_out: [bool; 3],
    /// Per Agent: whether a listing has come back, failed or not.
    listed_once: [bool; 3],
    /// Per Agent: its history changed since its latest listing started.
    dirty: [bool; 3],
    /// Per Agent: when its latest listing started, for [`RELIST_INTERVAL`].
    started: [Option<Instant>; 3],
    /// Per Agent: the listing out was asked for with [`Self::refresh`].
    by_user: [bool; 3],
    /// Per Agent: when a worker took its listing out, which reads what changed before.
    taken: [Option<Instant>; 3],
    pending: Vec<Job>,
}
impl Default for Browser {
    fn default() -> Self {
        Self::new()
    }
}
impl Browser {
    pub fn new() -> Self {
        Self {
            sessions: Arc::from([]),
            listed: Vec::new(),
            agy_modes: Default::default(),
            agy_running: Default::default(),
            imports: Default::default(),
            codex_projects: None,
            hide_claude_imports: false,
            has_antigravity_history: false,
            truncated: false,
            list_error: None,
            list_errors: [None, None, None],
            gone_dirs: Default::default(),
            list_generation: [0; 3],
            listing_out: [false; 3],
            listed_once: [false, false, true],
            // Nothing is listed yet: the first `schedule` lists both.
            dirty: [true, true, false],
            started: [None; 3],
            by_user: [false; 3],
            taken: [None; 3],
            pending: Vec::new(),
        }
    }
    /// Lists both Agents again now, as the user asked (↻): no throttle. An Agent's
    /// listing already out answers this too, so one Agent never runs two at once. The
    /// current sessions stay until each answers.
    pub fn refresh(&mut self) {
        let now = Instant::now();
        for provider in PROVIDERS {
            if provider == Provider::Antigravity && !self.has_antigravity_history {
                continue;
            }
            let index = slot(provider);
            if self.listing_out[index] {
                self.by_user[index] = true;
            } else {
                self.start(provider, true, now);
            }
        }
    }
    /// `provider`'s history changed: its listing is out of date.
    pub fn invalidate(&mut self, provider: Provider) {
        self.invalidate_before(provider, Instant::now());
    }
    /// `provider`'s history changed no later than `at`. A listing of it still queued,
    /// or taken by a worker after `at`, reads that change: nothing more is owed.
    pub fn invalidate_before(&mut self, provider: Provider, at: Instant) {
        let index = slot(provider);
        let queued = self
            .pending
            .iter()
            .any(|job| matches!(job, Job::List(listed, _) if *listed == provider));
        let reads_it = self.listing_out[index]
            && (queued || self.taken[index].is_some_and(|taken| taken >= at));
        if !reads_it {
            self.dirty[index] = true;
        }
    }
    /// Starts initial listings immediately and refreshes dirty listings while watched.
    /// agy's index also supplies live state, so its throttle is shorter. Returns the
    /// delay for a one-shot wake when a listing is still throttled.
    pub fn schedule(&mut self, watched: bool, now: Instant) -> Option<Duration> {
        let mut wait: Option<Duration> = None;
        for provider in PROVIDERS {
            let index = slot(provider);
            if self.listing_out[index] || !self.dirty[index] {
                continue;
            }
            if !self.listed_once[index] {
                self.start(provider, false, now);
                continue;
            }
            if !watched {
                continue;
            }
            let interval = match provider {
                Provider::Antigravity => Duration::from_millis(250),
                Provider::Claude | Provider::Codex => RELIST_INTERVAL,
            };
            let due = self.started[index].map_or(now, |started| started + interval);
            if due <= now {
                self.start(provider, false, now);
            } else {
                let left = due - now;
                wait = Some(wait.map_or(left, |wait| wait.min(left)));
            }
        }
        wait
    }
    /// Every root of the Codex projects, as far as Codex's listings could read them.
    pub fn codex_project_roots(&self) -> CodexRoots {
        if !self.listed_once[slot(Provider::Codex)] {
            return CodexRoots::Loading;
        }
        match &self.codex_projects {
            None => CodexRoots::Unavailable,
            Some(projects) => CodexRoots::Roots(
                projects
                    .values()
                    .flat_map(|project| project.roots.iter().cloned())
                    .collect(),
            ),
        }
    }
    /// Until each Agent's first listing is back.
    pub fn first_loading(&self) -> bool {
        !self.listed_once.iter().all(|&listed| listed)
    }
    /// A listing the user asked for with [`Self::refresh`] is not back yet.
    pub fn refreshing(&self) -> bool {
        self.listing_out
            .iter()
            .zip(self.by_user)
            .any(|(out, by_user)| *out && by_user)
    }
    pub(crate) fn load_antigravity(&mut self) {
        self.has_antigravity_history = true;
        let index = slot(Provider::Antigravity);
        self.listed_once[index] = false;
        self.dirty[index] = true;
    }
    fn start(&mut self, provider: Provider, by_user: bool, now: Instant) {
        let index = slot(provider);
        self.list_generation[index] = self.list_generation[index].wrapping_add(1);
        self.listing_out[index] = true;
        self.dirty[index] = false;
        self.started[index] = Some(now);
        self.by_user[index] = by_user;
        self.pending
            .retain(|job| !matches!(job, Job::List(listed, _) if *listed == provider));
        self.pending
            .push(Job::List(provider, self.list_generation[index]));
    }
    /// Hides or shows Codex copies of listed Claude Code sessions at once; see [`Self::hides`].
    pub fn set_hide_claude_imports(&mut self, hide: bool) {
        if self.hide_claude_imports != hide {
            self.hide_claude_imports = hide;
            self.show();
        }
    }
    /// Whether an Agent's listing stopped at [`MAX_SESSIONS`].
    pub fn truncated(&self) -> bool {
        self.truncated
    }
    /// Whether an Agent's latest listing found `cwd` no longer exists.
    pub fn gone(&self, cwd: &str) -> bool {
        dir_gone(&self.gone_dirs, cwd)
    }
    /// Per Agent: the working directories its latest listing found gone.
    pub(crate) fn gone_dirs(&self) -> &GoneDirs {
        &self.gone_dirs
    }
    /// Shows `session` too, after the sessions shown, as a test sets the listing up: neither
    /// listed nor grouped into a project.
    #[cfg(any(test, feature = "test-support"))]
    pub fn show_for_test(&mut self, session: Session) {
        let mut sessions = self.sessions.to_vec();
        sessions.push(session);
        self.sessions = sessions.into();
    }
    /// Publishes the snapshot the Host has just saved.
    pub(crate) fn record_antigravity(&mut self, session: Session) {
        self.has_antigravity_history = true;
        let index = slot(Provider::Antigravity);
        if self.listing_out[index] {
            // The listing in flight might predate this committed snapshot.
            self.start(Provider::Antigravity, self.by_user[index], Instant::now());
        }
        self.listed
            .retain(|old| old.provider != Provider::Antigravity || old.id != session.id);
        self.listed.push(session);
        self.sort();
    }
    /// Adds a session absent from the last native listing.
    pub fn insert(&mut self, session: Session) {
        if self
            .listed
            .iter()
            .any(|listed| listed.provider == session.provider && listed.id == session.id)
        {
            return;
        }
        self.listed.push(session);
        self.sort();
    }
    /// Newest first, stable: each Agent keeps its listing order among equal times; then
    /// shows them.
    fn sort(&mut self) {
        self.listed.sort_by(|a, b| {
            b.updated
                .cmp(&a.updated)
                .then_with(|| a.provider.cmp(&b.provider))
        });
        self.show();
    }
    /// Takes the shown sessions from `listed` and regroups the projects.
    fn show(&mut self) {
        let claude: std::collections::HashSet<&str> = self
            .listed
            .iter()
            .filter(|session| session.provider == Provider::Claude)
            .map(|session| session.id.as_str())
            .collect();
        self.sessions = self
            .listed
            .iter()
            .filter(|session| !self.hides(session, &claude))
            .cloned()
            .collect();
        self.truncated = PROVIDERS.into_iter().any(|provider| {
            let listed = self.listed.iter();
            listed
                .filter(|session| session.provider == provider)
                .count()
                >= MAX_SESSIONS
        });
    }
    /// When asked to, hides a Codex thread imported from a Claude Code session that is
    /// listed (`claude` ids) and not continued in Codex since: the same conversation twice.
    fn hides(&self, session: &Session, claude: &std::collections::HashSet<&str>) -> bool {
        self.hide_claude_imports
            && session.provider == Provider::Codex
            && self.imports.get(&session.id).is_some_and(|import| {
                session.updated <= import.at && claude.contains(import.claude_id.as_str())
            })
    }
    pub fn accept(&mut self, loaded: Loaded) {
        match loaded {
            Loaded::List(provider, generation, result)
                if generation == self.list_generation[slot(provider)] =>
            {
                let index = slot(provider);
                self.listing_out[index] = false;
                self.listed_once[index] = true;
                self.list_errors[index] = match result {
                    Ok(mut listing) => {
                        // A transient native SQLite read failure still returns the owned
                        // ACP sessions. Keep previously discovered CLI rows until a
                        // successful index read can authoritatively replace them.
                        if provider == Provider::Antigravity
                            && listing.agy_running.is_none()
                            && listing.warning.is_some()
                        {
                            let owned: std::collections::HashSet<_> =
                                listing.sessions.iter().map(|s| s.id.clone()).collect();
                            listing.sessions.extend(
                                self.listed
                                    .iter()
                                    .filter(|s| {
                                        s.provider == provider
                                            && s.source == Some(SessionSource::AntigravityOfficial)
                                            && !owned.contains(&s.id)
                                    })
                                    .cloned(),
                            );
                            listing
                                .gone_dirs
                                .extend(self.gone_dirs[index].iter().cloned());
                        }
                        self.listed.retain(|session| session.provider != provider);
                        // The job lists one Agent; its sessions are that Agent's.
                        for session in &mut listing.sessions {
                            session.provider = provider;
                        }
                        if let Some(running) = listing.agy_running {
                            self.agy_running = Arc::new(running);
                            self.agy_modes = listing.agy_modes;
                        }
                        self.listed.extend(listing.sessions);
                        Arc::make_mut(&mut self.gone_dirs)[index] = listing.gone_dirs;
                        if provider == Provider::Codex {
                            self.imports = listing.imports;
                            self.codex_projects = listing.codex_projects.map(|projects| {
                                projects
                                    .into_iter()
                                    .map(|project| (project.id.clone(), project))
                                    .collect()
                            });
                        }
                        listing.warning
                    }
                    // A background listing failing keeps what the last one found; one the
                    // user asked for shows the failure as it is.
                    Err(error) if !self.by_user[index] => Some(error),
                    Err(error) => {
                        self.listed.retain(|session| session.provider != provider);
                        Arc::make_mut(&mut self.gone_dirs)[index].clear();
                        if provider == Provider::Codex {
                            self.codex_projects = None;
                        }
                        Some(error)
                    }
                };
                self.sort();
                let errors: Vec<String> = PROVIDERS
                    .into_iter()
                    .zip(&self.list_errors)
                    .filter_map(|(provider, error)| {
                        error
                            .as_ref()
                            .map(|error| format!("{}: {error}", provider.label()))
                    })
                    .collect();
                self.list_error = (!errors.is_empty()).then(|| errors.join("\n"));
            }
            _ => (),
        }
    }
    pub fn has_pending_jobs(&self) -> bool {
        !self.pending.is_empty()
    }
    pub fn take_jobs(&mut self) -> Vec<Job> {
        let jobs = std::mem::take(&mut self.pending);
        let now = Instant::now();
        for job in &jobs {
            if let Job::List(provider, _) = job {
                self.taken[slot(*provider)] = Some(now);
            }
        }
        jobs
    }
}

// Read on the Host: a remote client's filesystem is unrelated to this session's.
fn reply_images(role: Role, text: &str) -> Vec<Image> {
    if role != Role::Assistant {
        return Vec::new();
    }
    markdown::image_sources(text)
        .into_iter()
        .filter_map(
            |source| match meerkat_presentation::links::classify(&source) {
                meerkat_presentation::links::Target::File(file)
                    if Path::new(&file.path).is_absolute() =>
                {
                    Some(file.path)
                }
                _ => None,
            },
        )
        .take(meerkat_presentation::images::MAX_COUNT)
        .map(|path| {
            file_image(&serde_json::json!({"type": "local_image", "path": path}))
                .unwrap_or_else(|| Image::unavailable(path.as_bytes()))
        })
        .collect()
}

#[cfg(test)]
mod session_source_tests {
    use super::*;
    use meerkat_protocol::view::SessionSourceCategory;

    #[test]
    fn creation_source_survives_continuing_the_same_transcript_in_another_client() {
        let dir = tempfile::tempdir().unwrap();
        let transcript = dir.path().join("claude.jsonl");
        std::fs::write(&transcript, concat!(
            "{\"type\":\"user\",\"sessionId\":\"c1\",\"cwd\":\"/p\",\"entrypoint\":\"claude-desktop\",\"message\":{\"content\":\"one\"}}\n",
            "{\"type\":\"user\",\"sessionId\":\"c1\",\"cwd\":\"/p\",\"entrypoint\":\"cli\",\"message\":{\"content\":\"two\"}}\n"
        )).unwrap();
        let session = session_file(Provider::Claude, &transcript).unwrap();
        assert_eq!(session.source, Some(SessionSource::ClaudeOfficial));
        assert_eq!(session.source_raw.as_deref(), Some("claude-desktop"));
        let info = session_source_info(
            Provider::Claude,
            session.source.unwrap(),
            session.source_raw.as_deref(),
        );
        assert_eq!(info.category, SessionSourceCategory::Official);
        assert_eq!(info.raw_value, "claude-desktop");
        assert_eq!(info.display_name, "Claude Desktop");
    }

    #[test]
    fn codex_and_claude_sources_distinguish_meerkat_official_and_third_party() {
        assert_eq!(codex_source("meerkat"), SessionSource::Meerkat);
        assert_eq!(codex_source("Codex Desktop"), SessionSource::CodexOfficial);
        assert_eq!(
            codex_source("codex_work_desktop"),
            SessionSource::CodexOfficial
        );
        assert_eq!(codex_source("codex-tui"), SessionSource::CodexOfficial);
        assert_eq!(codex_source(""), SessionSource::CodexOfficial);
        assert_eq!(codex_source("tern"), SessionSource::CodexThirdParty);
        assert_eq!(codex_source("orca_desktop"), SessionSource::CodexThirdParty);

        let tern = session_source_info(
            Provider::Codex,
            SessionSource::CodexThirdParty,
            Some("tern"),
        );
        assert_eq!(tern.category, SessionSourceCategory::ThirdParty);
        assert_eq!(tern.raw_value, "tern");
        assert_eq!(tern.display_name, "Tern");

        let orca = session_source_info(
            Provider::Codex,
            SessionSource::CodexThirdParty,
            Some("orca_desktop"),
        );
        assert_eq!(orca.display_name, "Orca Desktop");

        let tui = session_source_info(
            Provider::Codex,
            SessionSource::CodexOfficial,
            Some("codex-tui"),
        );
        assert_eq!(tui.display_name, "Codex CLI");

        assert_eq!(
            claude_source(Some("cli"), false),
            SessionSource::ClaudeOfficial
        );
        assert_eq!(
            claude_source(Some("claude-desktop"), false),
            SessionSource::ClaudeOfficial
        );
        assert_eq!(
            claude_source(Some("claude-vscode"), false),
            SessionSource::ClaudeOfficial
        );
        assert_eq!(
            claude_source(Some("sdk-cli"), false),
            SessionSource::ClaudeThirdParty
        );
        assert_eq!(claude_source(Some("sdk-cli"), true), SessionSource::Meerkat);
    }
}
