//! Attention state machine: hook events from Claude Code / Codex sessions become an
//! in-memory list of notifications (needs approval / needs an answer / turn finished /
//! stopped on error). Pure: no I/O, no threads; the caller owns timers and delivers
//! `due` when an `Arm` elapses.
use super::runtime::Provider;
use serde_json::Value;
use std::collections::HashMap;
use std::time::{Duration, SystemTime};

/// Same shape as the bin's `session_marks::Key`.
pub type SessionKey = (Provider, String);

/// How long a Codex approval may stay unresolved before it is listed (Codex also asks
/// when its auto-reviewer approves within a few seconds).
pub const CODEX_APPROVAL_DELAY: Duration = Duration::from_secs(6);
/// Most notifications kept in memory; beyond it the oldest handled ones are dropped.
pub const LIMIT: usize = 200;
const SUMMARY_CHARS: usize = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Approval,
    Question,
    TurnDone,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Location {
    CodexApp,
    Meerkat,
    Terminal,
    Unknown,
}

#[derive(Clone, Debug)]
pub struct Notification {
    pub id: u64,
    pub key: SessionKey,
    pub kind: Kind,
    /// The subagent that waits (its `agent_id`); `None` for the main agent, as for
    /// meerkat's own.
    pub agent: Option<String>,
    pub summary: String,
    pub cwd: String,
    pub location: Location,
    pub at: SystemTime,
    pub done: bool,
}

/// One hook invocation: `hook` is the JSON the agent gave the hook (`hook_event_name`,
/// `session_id`, `cwd`, ...).
#[derive(Clone, Debug)]
pub struct HookEvent {
    pub key: SessionKey,
    pub hook: Value,
    pub location: Location,
}

/// Ask the caller to call `Attention::due(key, seq)` after `CODEX_APPROVAL_DELAY`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arm {
    pub key: SessionKey,
    pub seq: u64,
}

/// A Codex approval whose timer is running.
struct Armed {
    seq: u64,
    summary: String,
    cwd: String,
    location: Location,
}

/// A Claude `PermissionRequest`, kept until its prompt shows: which agent asked (`None`:
/// the main agent), for which tool, and what.
struct Request {
    agent: Option<String>,
    tool: String,
    summary: String,
}

#[derive(Default)]
pub struct Attention {
    /// Newest first.
    list: Vec<Notification>,
    next_id: u64,
    next_seq: u64,
    /// Claude: each agent's latest `PermissionRequest`, oldest first.
    remembered: HashMap<SessionKey, Vec<Request>>,
    armed: HashMap<SessionKey, HashMap<Option<String>, Armed>>,
}

impl Attention {
    /// Feeds one hook event. Returns an `Arm` when a Codex approval timer must start.
    ///
    /// An event inside a subagent names it (`agent_id`): its tool results, denials
    /// and end settle that agent's items alone. The main agent's turn moving on (`Stop`,
    /// `StopFailure`, `UserPromptSubmit`) leaves what a subagent still waits for.
    pub fn hook(&mut self, event: HookEvent, now: SystemTime) -> Option<Arm> {
        let HookEvent {
            key,
            hook,
            location,
        } = event;
        let name = text(&hook, "hook_event_name");
        let cwd = text(&hook, "cwd").to_string();
        let agent = hook["agent_id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_owned);
        match name {
            "PermissionRequest" => {
                let tool = text(&hook, "tool_name");
                let summary = approval_summary(tool, &hook["tool_input"]);
                match key.0 {
                    Provider::Antigravity => return None,
                    Provider::Claude => {
                        self.forget(&key, agent.as_deref());
                        let tool = tool.to_string();
                        let request = Request {
                            agent,
                            tool,
                            summary,
                        };
                        self.remembered.entry(key).or_default().push(request);
                    }
                    Provider::Codex => {
                        self.next_seq += 1;
                        let seq = self.next_seq;
                        self.armed.entry(key.clone()).or_default().insert(
                            agent,
                            Armed {
                                seq,
                                summary,
                                cwd,
                                location,
                            },
                        );
                        return Some(Arm { key, seq });
                    }
                }
            }
            "Notification" if key.0 == Provider::Claude => {
                let message = text(&hook, "message").to_string();
                match text(&hook, "notification_type") {
                    "permission_prompt" => {
                        // The prompt names no agent (2.1.302): it is taken to be the latest
                        // request's, of whichever agent made it.
                        let (kind, summary, agent) = match self.request(&key, agent.as_deref()) {
                            Some(request) if request.tool == "AskUserQuestion" => {
                                (Kind::Question, request.summary, request.agent)
                            }
                            Some(request) => (Kind::Approval, request.summary, request.agent),
                            None => (Kind::Approval, message, agent),
                        };
                        self.raise_as(key, agent, kind, summary, cwd, location, now);
                    }
                    "elicitation_dialog" => {
                        let kind = Kind::Question;
                        self.raise_as(key, agent, kind, message, cwd, location, now);
                    }
                    _ => {}
                }
            }
            "PreToolUse"
                if key.0 == Provider::Codex && text(&hook, "tool_name") == "request_user_input" =>
            {
                let question = hook["tool_input"]["questions"][0]["question"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                self.raise_as(key, agent, Kind::Question, question, cwd, location, now);
            }
            // A subagent finishing, or failing, is not the end of the user's turn, only of
            // what it waited for.
            "Stop" | "SubagentStop" | "StopFailure" if hook.get("agent_id").is_some() => {
                if agent.is_some() {
                    self.settle_agent(&key, agent.as_deref());
                }
            }
            "Stop" => {
                // A Codex reply's annotation labels name what the preview cannot show.
                let reply = text(&hook, "last_assistant_message");
                let summary =
                    meerkat_presentation::markdown::without_annotations(reply).into_owned();
                self.raise(key, Kind::TurnDone, summary, cwd, location, now);
            }
            "StopFailure" => {
                let details = text(&hook, "error_details");
                let error = if details.is_empty() {
                    text(&hook, "error")
                } else {
                    details
                };
                self.raise(key, Kind::Failed, error.to_string(), cwd, location, now);
            }
            "Elicitation" if key.0 == Provider::Claude => {
                self.raise_as(
                    key,
                    agent,
                    Kind::Question,
                    text(&hook, "message").to_owned(),
                    cwd,
                    location,
                    now,
                );
            }
            "ElicitationResult" if key.0 == Provider::Claude => {
                for item in
                    self.picked(|n| n.key == key && n.agent == agent && n.kind == Kind::Question)
                {
                    item.done = true;
                }
            }
            "PostToolUse" | "PostToolUseFailure" | "PermissionDenied" | "UserPromptSubmit" => {
                self.settle_agent(&key, agent.as_deref())
            }
            // The plugin's report of a Claude turn's end (`turn.complete`). Refusing a
            // permission prompt in the terminal (Esc or No) ends the main turn with this
            // alone: what the turn waited for is past, while how it ended stays.
            "TurnComplete" if key.0 == Provider::Claude => match agent.as_deref() {
                Some(agent) => self.settle_agent(&key, Some(agent)),
                None => self.turn_ended(&key),
            },
            // A subagent's turn stopped (the plugin names it): only what it waited for.
            "Interrupt" if agent.is_some() => self.settle_agent(&key, agent.as_deref()),
            "Interrupt" => self.settle(&key),
            // Codex also ends a session after 30 minutes idle: nothing says the user saw
            // how its last turn ended.
            "SessionEnd" if agent.is_some() => self.settle_agent(&key, agent.as_deref()),
            "SessionEnd" => self.ended(&key, |_| false),
            _ => {}
        }
        None
    }

    fn disarm(&mut self, key: &SessionKey, agent: &Option<String>) -> Option<Armed> {
        let timers = self.armed.get_mut(key)?;
        let removed = timers.remove(agent);
        if timers.is_empty() {
            self.armed.remove(key);
        }
        removed
    }

    /// A Codex approval timer elapsed: list it unless it was cancelled or superseded.
    pub fn due(&mut self, key: &SessionKey, seq: u64, now: SystemTime) {
        let Some((agent, _)) = self
            .armed
            .get(key)
            .and_then(|timers| timers.iter().find(|(_, armed)| armed.seq == seq))
        else {
            return;
        };
        let agent = agent.clone();
        if let Some(armed) = self.disarm(key, &agent) {
            self.raise_as(
                key.clone(),
                agent,
                Kind::Approval,
                armed.summary,
                armed.cwd,
                armed.location,
                now,
            );
        }
    }

    /// Lists a new notification of the session's main agent; see [`Self::raise_as`].
    pub fn raise(
        &mut self,
        key: SessionKey,
        kind: Kind,
        summary: String,
        cwd: String,
        location: Location,
        now: SystemTime,
    ) {
        self.raise_as(key, None, kind, summary, cwd, location, now);
    }

    /// Lists a new notification of `agent` (`None`: the main agent). The session moved on:
    /// what that agent waited for and how a turn last ended are handled first, while what
    /// another agent waits for stays. The summary is put on one line and cut to its first
    /// 120 characters.
    #[allow(clippy::too_many_arguments)]
    fn raise_as(
        &mut self,
        key: SessionKey,
        agent: Option<String>,
        kind: Kind,
        summary: String,
        cwd: String,
        location: Location,
        now: SystemTime,
    ) {
        self.settle_agent(&key, agent.as_deref());
        for item in self.picked(|n| n.key == key && matches!(n.kind, Kind::TurnDone | Kind::Failed))
        {
            item.done = true;
        }
        self.next_id += 1;
        let list = &mut self.list;
        list.insert(
            0,
            Notification {
                id: self.next_id,
                key,
                kind,
                agent,
                summary: truncate(&summary),
                cwd,
                location,
                at: now,
                done: false,
            },
        );
        if list.len() > LIMIT
            && let Some(oldest) = list.iter().rposition(|n| n.done)
        {
            list.remove(oldest);
        }
    }

    /// What the session's main agent waits for as `kind` is shown at `location` now, as
    /// `summary`: meerkat joined a thread whose wait was listed from elsewhere (Codex's
    /// shared daemon), and shows it. The newest pending such item not there already takes
    /// both in place, keeping its time, so the wait stays one entry. Returns whether one
    /// did.
    pub fn relocate(
        &mut self,
        key: &SessionKey,
        kind: Kind,
        summary: String,
        location: Location,
    ) -> bool {
        let Some(item) = self
            .picked(|n| {
                &n.key == key
                    && !n.done
                    && n.kind == kind
                    && n.agent.is_none()
                    && n.location != location
            })
            .next()
        else {
            return false;
        };
        item.summary = truncate(&summary);
        item.location = location;
        true
    }

    /// The session moved on: all its pending items are handled and its timer cancelled.
    pub fn settle(&mut self, key: &SessionKey) {
        self.armed.remove(key);
        self.remembered.remove(key);
        for item in self.picked(|n| &n.key == key) {
            item.done = true;
        }
    }

    /// `agent` (`None`: the main agent) moved on: its items are handled and its remembered
    /// request and Codex timer dropped. The main agent's items
    /// include how its turns ended.
    fn settle_agent(&mut self, key: &SessionKey, agent: Option<&str>) {
        self.disarm(key, &agent.map(str::to_owned));
        self.forget(key, agent);
        for item in self.picked(|n| &n.key == key && n.agent.as_deref() == agent) {
            item.done = true;
        }
    }

    /// The main agent's turn ended: the approval or answer it waited for is past, with
    /// its remembered request; how the turn ended stays.
    fn turn_ended(&mut self, key: &SessionKey) {
        self.forget(key, None);
        for item in self.picked(|n| {
            &n.key == key && n.agent.is_none() && matches!(n.kind, Kind::Approval | Kind::Question)
        }) {
            item.done = true;
        }
    }

    fn forget(&mut self, key: &SessionKey, agent: Option<&str>) {
        if let Some(requests) = self.remembered.get_mut(key) {
            requests.retain(|request| request.agent.as_deref() != agent);
            if requests.is_empty() {
                self.remembered.remove(key);
            }
        }
    }

    /// The remembered request `agent` made, or with no agent named the latest of any.
    fn request(&mut self, key: &SessionKey, agent: Option<&str>) -> Option<Request> {
        let requests = self.remembered.get_mut(key)?;
        let index = match agent {
            Some(agent) => requests
                .iter()
                .position(|request| request.agent.as_deref() == Some(agent))?,
            None => requests.len().checked_sub(1)?,
        };
        Some(requests.remove(index))
    }

    /// The session's process outside meerkat is gone, maybe killed without a word: what it
    /// waited for is handled and its timer cancelled, as when it ends. Items of meerkat's
    /// own process (at [`Location::Meerkat`]) stay; meerkat's own events settle those.
    pub fn vanished(&mut self, key: &SessionKey) {
        self.ended(key, |item| item.location == Location::Meerkat);
    }

    /// The session's host says it waits no more (Codex's shared daemon cleared its flag,
    /// let the thread go, or cannot be reached): what it waited for is handled and its
    /// timer cancelled. Items at [`Location::Meerkat`] stay: meerkat's own events settle
    /// those, and may already list what it asks next. How its last turn ended stays.
    pub fn stopped_waiting(&mut self, key: &SessionKey) {
        self.ended(key, |item| item.location == Location::Meerkat);
    }

    /// The session's process ended: an approval or answer it waited for is past and its
    /// timer cancelled, unless `keep` holds for the item. How its last turn ended (turn
    /// finished / stopped on error) stays for the user, who has not seen it yet.
    fn ended(&mut self, key: &SessionKey, keep: impl Fn(&Notification) -> bool) {
        self.armed.remove(key);
        self.remembered.remove(key);
        for item in self.picked(|n| {
            &n.key == key && matches!(n.kind, Kind::Approval | Kind::Question) && !keep(n)
        }) {
            item.done = true;
        }
    }

    /// The user opened the session: its finished / failed items are handled.
    pub fn opened(&mut self, key: &SessionKey) {
        for item in
            self.picked(|n| &n.key == key && matches!(n.kind, Kind::TurnDone | Kind::Failed))
        {
            item.done = true;
        }
    }

    /// Marks the items with these ids handled, and they stay listed; the rest stay as they
    /// are.
    pub fn dismiss(&mut self, ids: &[u64]) {
        for item in self.picked(|n| !n.done && ids.contains(&n.id)) {
            item.done = true;
        }
    }

    /// The items `which` picks, to change.
    fn picked(
        &mut self,
        which: impl Fn(&Notification) -> bool,
    ) -> impl Iterator<Item = &mut Notification> {
        self.list.iter_mut().filter(move |n| which(n))
    }

    /// Newest first.
    pub fn notifications(&self) -> &[Notification] {
        &self.list
    }

    /// How many still wait for the user: what the tests count, as clients read them
    /// unhandled in [`notifications`](Self::notifications).
    pub fn pending(&self) -> usize {
        self.list.iter().filter(|n| !n.done).count()
    }

    pub fn get(&self, id: u64) -> Option<&Notification> {
        self.list.iter().find(|n| n.id == id)
    }
}

/// Whether `provider`'s hook event may list a notification or start a timer in
/// [`Attention::hook`], and so needs the session's location; any other event only settles.
pub fn may_raise(provider: Provider, hook: &Value) -> bool {
    match text(hook, "hook_event_name") {
        "Elicitation" => provider == Provider::Claude,
        "PermissionRequest" => provider == Provider::Codex,
        "Notification" => {
            provider == Provider::Claude
                && matches!(
                    text(hook, "notification_type"),
                    "permission_prompt" | "elicitation_dialog"
                )
        }
        "PreToolUse" => {
            provider == Provider::Codex && text(hook, "tool_name") == "request_user_input"
        }
        "Stop" | "StopFailure" => hook.get("agent_id").is_none(),
        _ => false,
    }
}

fn text<'a>(value: &'a Value, field: &str) -> &'a str {
    value[field].as_str().unwrap_or_default()
}

/// One line, as the list draws it: each run of whitespace (line breaks too) becomes a
/// single space, then the first 120 characters are kept.
fn truncate(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    line.chars().take(SUMMARY_CHARS).collect()
}

/// What a request to use `tool` with `input` asks: its question, else
/// `"{tool}: {command | file_path | description}"`, or just the tool when none is given.
pub fn approval_summary(tool: &str, input: &Value) -> String {
    if let Some(question) = input["questions"][0]["question"].as_str() {
        return question.to_string();
    }
    let detail = ["command", "file_path", "description"]
        .iter()
        .map(|field| text(input, field))
        .find(|detail| !detail.is_empty());
    match detail {
        Some(detail) => format!("{tool}: {detail}"),
        None => tool.to_string(),
    }
}

/// What an approval of meerkat's own session asks. Claude names the tool; Codex names the
/// JSON-RPC method of its request, read here as the tool it stands for (Codex's hooks
/// call a command `Bash` too). Any other method is shown as it is.
pub fn own_approval_summary(tool: &str, input: &Value) -> String {
    let (label, details) = match tool {
        "item/commandExecution/requestApproval" => ("Bash", ["command", "reason"]),
        // The request names no file, at most the directory it asks to write in.
        "item/fileChange/requestApproval" => ("Edit", ["grantRoot", "reason"]),
        _ => return approval_summary(tool, input),
    };
    let detail = details
        .iter()
        .map(|field| text(input, field))
        .find(|detail| !detail.is_empty());
    match detail {
        Some(detail) => format!("{label}: {detail}"),
        None => label.to_string(),
    }
}
