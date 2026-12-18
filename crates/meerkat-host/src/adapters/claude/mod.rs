use crate::domain::{Answers, ApprovalId, AttemptContext, ModelOption, Permission, ProviderEvent};
use claude_code_sdk::{
    ApprovalDecision, ApprovalToken, CliOptions, Client, Event, ExitSummary, SdkError,
};
use serde_json::Value;
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
};
use tokio::sync::mpsc;

/// Implemented protocol capabilities; real CLI/platform compatibility remains unverified.
pub const CAPABILITIES: &[&str] = &[
    "text",
    "tool-approval",
    "interrupt",
    "explicit-resume",
    "permission-mode",
    "model",
];

/// Builtin slash commands hidden from the GUI menu because they either duplicate
/// GUI controls whose state Host tracks or only work in interactive terminal mode.
const HIDDEN_CLAUDE_COMMANDS: &[&str] = &[
    "model",
    "permissions",
    "clear",
    "resume",
    "exit",
    "quit",
    "help",
    "vim",
    "theme",
    "login",
    "logout",
];

/// Baseline slash commands offered for Claude Code before a live process reports its full
/// `initialize.commands` list (which adds workspace skills and plugin commands).
pub fn default_slash_commands() -> Vec<meerkat_protocol::view::SlashCommandOption> {
    use meerkat_protocol::view::SlashCommandOption;
    vec![
        SlashCommandOption {
            name: "compact".into(),
            description: "Compact conversation history to free context".into(),
            argument_hint: "[instructions]".into(),
            builtin: true,
        },
        SlashCommandOption {
            name: "review".into(),
            description: "Review code changes".into(),
            argument_hint: "[target]".into(),
            builtin: true,
        },
        SlashCommandOption {
            name: "init".into(),
            description: "Initialize project instructions (CLAUDE.md)".into(),
            argument_hint: String::new(),
            builtin: true,
        },
        SlashCommandOption {
            name: "context".into(),
            description: "Inspect current context usage".into(),
            argument_hint: String::new(),
            builtin: true,
        },
        SlashCommandOption {
            name: "cost".into(),
            description: "Show token and cost summary".into(),
            argument_hint: String::new(),
            builtin: true,
        },
    ]
}

/// Slash commands reported in Claude Code's `initialize` response (`commands` array).
pub fn slash_commands(info: &Value) -> Vec<meerkat_protocol::view::SlashCommandOption> {
    use meerkat_protocol::view::SlashCommandOption;
    let rows = info["commands"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let parsed: Vec<_> = rows
        .iter()
        .filter_map(|row| {
            let raw_name = row["name"].as_str()?;
            let name = raw_name.trim().trim_start_matches('/');
            if name.is_empty() || HIDDEN_CLAUDE_COMMANDS.contains(&name) {
                return None;
            }
            Some(SlashCommandOption {
                name: name.to_owned(),
                description: row["description"].as_str().unwrap_or_default().to_owned(),
                argument_hint: row["argumentHint"]
                    .as_str()
                    .or_else(|| row["argument_hint"].as_str())
                    .unwrap_or_default()
                    .to_owned(),
                builtin: row["builtin"].as_bool().unwrap_or(false),
            })
        })
        .collect();
    if parsed.is_empty() {
        default_slash_commands()
    } else {
        parsed
    }
}

/// The models an `initialize` answer offers, in its order; disabled ones are left out.
pub fn models(info: &Value) -> Vec<ModelOption> {
    let rows = info["models"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    rows.iter()
        .filter(|row| row["disabled"] != true)
        .filter_map(|row| {
            let id = row["value"].as_str().filter(|id| !id.is_empty())?;
            Some(ModelOption {
                id: id.into(),
                name: row["displayName"].as_str().unwrap_or(id).into(),
                description: row["description"].as_str().unwrap_or_default().into(),
                resolved: row["resolvedModel"]
                    .as_str()
                    .filter(|resolved| *resolved != id)
                    .map(String::from),
                efforts: if row["supportsEffort"] == true {
                    levels(&row["supportedEffortLevels"])
                } else {
                    Vec::new()
                },
                default: id == "default",
            })
        })
        .collect()
}

/// The decision answering an `AskUserQuestion` with `answers`, keyed by question text: each
/// question's answers joined with ", ", as Claude Code reads a multi-select's. A label that
/// holds a comma reads ambiguously there; it is sent as it is, as Claude Code's own picker
/// sends it.
pub fn answer_decision(answers: Answers) -> ApprovalDecision {
    ApprovalDecision::Answer(
        answers
            .into_iter()
            .map(|(question, texts)| (question, Value::String(texts.join(", "))))
            .collect(),
    )
}

/// The strings of a JSON array; none for anything else.
fn levels(value: &Value) -> Vec<String> {
    let levels = value.as_array().map(Vec::as_slice).unwrap_or(&[]);
    levels
        .iter()
        .filter_map(|l| l.as_str().map(String::from))
        .collect()
}

/// The effort a `get_settings` answer says the next request runs at.
fn applied_effort(settings: &Value) -> Option<String> {
    settings["applied"]["effort"].as_str().map(String::from)
}

/// The models a CLI started with `options` offers, read from its `initialize` answer
/// alone: no message is sent, and the process is closed at once.
pub async fn probe_models(options: CliOptions) -> Result<Vec<ModelOption>, SdkError> {
    let (client, _events) = Client::connect(options).await?;
    let found = models(client.server_info());
    let _ = client.close().await;
    Ok(found)
}

#[derive(Clone)]
pub struct ClaudeEventMapper {
    context: AttemptContext,
    approvals: Arc<Mutex<HashMap<ApprovalId, ApprovalToken>>>,
    /// The permission mode last reported, so an unchanged one is not reported again.
    mode: Option<String>,
    /// The model last reported, likewise.
    model: Option<String>,
    /// The effort last reported (`None` inside for none), likewise.
    effort: Option<Option<String>>,
}
impl ClaudeEventMapper {
    pub fn new(context: AttemptContext) -> Self {
        Self {
            context,
            approvals: Arc::new(Mutex::new(HashMap::new())),
            mode: None,
            model: None,
            effort: None,
        }
    }
    /// The effort a `system` message (`init`) reports, if new: null under a model that
    /// takes none.
    pub fn effort(&mut self, event: &Event) -> Option<ProviderEvent> {
        let Event::Message(payload) = event else {
            return None;
        };
        let effort = payload
            .get("effort")
            .filter(|e| payload["type"] == "system" && (e.is_string() || e.is_null()))?
            .as_str()
            .map(String::from);
        if self.effort.as_ref() == Some(&effort) {
            return None;
        }
        self.effort = Some(effort.clone());
        Some(ProviderEvent::EffortChanged {
            context: self.context.clone(),
            effort,
        })
    }
    /// The model a `system` message (`init`) reports, if new.
    pub fn model(&mut self, event: &Event) -> Option<ProviderEvent> {
        let Event::Message(payload) = event else {
            return None;
        };
        let model = payload["model"]
            .as_str()
            .filter(|model| payload["type"] == "system" && !model.is_empty())?;
        if self.model.as_deref() == Some(model) {
            return None;
        }
        self.model = Some(model.into());
        Some(ProviderEvent::ModelChanged {
            context: self.context.clone(),
            model: model.into(),
        })
    }
    /// The mode a `system` message (`init`, then `status` on every change) reports, if new.
    pub fn permission(&mut self, event: &Event) -> Option<ProviderEvent> {
        let Event::Message(payload) = event else {
            return None;
        };
        let mode = payload["permissionMode"]
            .as_str()
            .filter(|_| payload["type"] == "system")?;
        if self.mode.as_deref() == Some(mode) {
            return None;
        }
        self.mode = Some(mode.into());
        Some(ProviderEvent::PermissionChanged {
            context: self.context.clone(),
            permission: Permission::Claude(mode.into()),
        })
    }
    pub fn take_approval(
        &mut self,
        context: &AttemptContext,
        id: &ApprovalId,
    ) -> Result<ApprovalToken, SdkError> {
        if context != &self.context {
            return Err(SdkError::StaleApproval);
        }
        self.approvals
            .lock()
            .unwrap()
            .remove(id)
            .ok_or(SdkError::StaleApproval)
    }
    async fn resolve_with<F, Fut>(
        &mut self,
        context: &AttemptContext,
        id: &ApprovalId,
        resolve: F,
    ) -> Result<(), SdkError>
    where
        F: FnOnce(ApprovalToken) -> Fut,
        Fut: std::future::Future<Output = Result<(), SdkError>>,
    {
        if context != &self.context {
            return Err(SdkError::StaleApproval);
        }
        let token = self
            .approvals
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or(SdkError::StaleApproval)?;
        let result = resolve(token).await;
        if result.is_ok() {
            self.approvals.lock().unwrap().remove(id);
        }
        result
    }
    pub fn map(&mut self, event: Event) -> ProviderEvent {
        let context = self.context.clone();
        let expired = matches!(&event, Event::ApprovalExpired { .. });
        match event {
            Event::Message(payload) if payload["type"] == "result" => ProviderEvent::TurnResult {
                context,
                provider: "claude",
                payload,
            },
            Event::Message(payload) => ProviderEvent::Message {
                context,
                provider: "claude",
                payload,
            },
            // The CLI goes on at once with a message written meanwhile: the turn runs on.
            Event::ResultContinued(payload) => ProviderEvent::Message {
                context,
                provider: "claude",
                payload,
            },
            // Everything written was cancelled before a turn ran: the turn ends as stopped.
            Event::Idle => ProviderEvent::TurnResult {
                context,
                provider: "claude",
                payload: serde_json::json!({"type":"result","subtype":"error_during_execution","is_error":true,"terminal_reason":"aborted_streaming","user_message_uuids":[]}),
            },
            // A background task woke the CLI: a turn of its own runs, followed as another
            // client's would be. The CLI says no start time; it is now.
            Event::TurnStarted => ProviderEvent::TurnFollowed {
                context,
                started_at: Some(std::time::SystemTime::now()),
            },
            Event::Withdrawn { uuid } => ProviderEvent::InputWithdrawn { context, id: uuid },
            Event::Approval { token, request } => {
                let id = ApprovalId::allocate();
                self.approvals.lock().unwrap().insert(id.clone(), token);
                ProviderEvent::ApprovalRequested {
                    context,
                    id,
                    tool_name: request["tool_name"].as_str().unwrap_or_default().into(),
                    input: request["input"].clone(),
                    request,
                }
            }
            Event::ApprovalCancelled { token } | Event::ApprovalExpired { token } => {
                let mut approvals = self.approvals.lock().unwrap();
                let id = approvals
                    .iter()
                    .find(|(_, t)| **t == token)
                    .map(|(id, _)| id.clone());
                if let Some(id) = id {
                    approvals.remove(&id);
                    ProviderEvent::ApprovalCancelled {
                        context,
                        id,
                        expired,
                    }
                } else {
                    ProviderEvent::Failure {
                        context,
                        message: SdkError::StaleApproval.to_string(),
                    }
                }
            }
            Event::Fault(error) => ProviderEvent::Failure {
                context,
                message: error.to_string(),
            },
            Event::Closed(exit) => {
                self.approvals.lock().unwrap().clear();
                ProviderEvent::ProcessExited {
                    context,
                    code: exit.code,
                    forced: exit.forced,
                }
            }
        }
    }
}
/// Cloneable Host commands; independent of the mutable event stream borrow.
#[derive(Clone)]
pub struct ClaudeCommands {
    client: Client,
    mapper: ClaudeEventMapper,
}
impl ClaudeCommands {
    pub async fn send_content(&self, content: Vec<serde_json::Value>) -> Result<(), SdkError> {
        self.client.send_content(content).await
    }
    pub async fn send_text(&self, text: String) -> Result<(), SdkError> {
        self.client.send_text(text).await
    }
    /// Writes `content` into the running turn; returns the uuid an `InputWithdrawn` names
    /// should a stop drop it unread. `NotRunning`, with nothing written, when none runs.
    pub async fn steer_content(&self, content: Vec<serde_json::Value>) -> Result<String, SdkError> {
        self.client.steer_content(content).await
    }
    /// [`steer_content`](Self::steer_content) with text.
    pub async fn steer_text(&self, text: String) -> Result<String, SdkError> {
        self.client.steer_text(text).await
    }
    pub async fn interrupt(&self) -> Result<(), SdkError> {
        self.client.interrupt().await
    }
    /// The new mode arrives as `PermissionChanged` once the CLI reports it.
    pub async fn set_permission_mode(&self, mode: &str) -> Result<(), SdkError> {
        self.client.set_permission_mode(mode).await
    }
    /// Switches to the model option `id` at once; returns the model the CLI now runs.
    pub async fn set_model(&self, id: &str) -> Result<Option<String>, SdkError> {
        self.client.set_model(id).await
    }
    /// Sets the reasoning effort at once; returns the effort the CLI then runs at, which
    /// differs from `level` when it did not take it (it says success all the same).
    pub async fn set_effort(&self, level: &str) -> Result<Option<String>, SdkError> {
        self.client
            .set_effort((!level.is_empty()).then_some(level))
            .await?;
        self.effort().await
    }
    /// The account's plan usage, which the CLI reads with its own login (`get_usage`).
    pub async fn usage(&self) -> Result<serde_json::Value, SdkError> {
        self.client.usage().await
    }
    /// The effort the next request runs at; `None` under a model that takes none.
    pub async fn effort(&self) -> Result<Option<String>, SdkError> {
        Ok(applied_effort(&self.client.settings().await?))
    }
    pub async fn close(&self) -> Result<ExitSummary, SdkError> {
        self.client.close().await
    }
    pub async fn resolve_approval(
        &self,
        context: &AttemptContext,
        id: &ApprovalId,
        decision: ApprovalDecision,
    ) -> Result<(), SdkError> {
        let mut mapper = self.mapper.clone();
        mapper
            .resolve_with(context, id, |token| {
                self.client.resolve_approval(token, decision)
            })
            .await
    }
    /// Answers the `AskUserQuestion` of approval `id` (see [`answer_decision`]);
    /// `ControlRejected`, with nothing written, for any other tool.
    pub async fn answer(
        &self,
        context: &AttemptContext,
        id: &ApprovalId,
        answers: Answers,
    ) -> Result<(), SdkError> {
        self.resolve_approval(context, id, answer_decision(answers))
            .await
    }
}
/// Explicitly constructed by a Host runtime. GUI startup never creates this adapter.
pub struct ClaudeAdapter {
    client: Client,
    events: mpsc::Receiver<Event>,
    mapper: ClaudeEventMapper,
    /// `PermissionChanged`, `ModelChanged` and `EffortChanged` that follow the message
    /// reporting them.
    queued: VecDeque<ProviderEvent>,
}
impl ClaudeAdapter {
    /// Resolve and probe the current installation for each new owned process.
    pub async fn connect_installed(
        paths: &crate::runtime::RuntimePaths,
        cwd: std::path::PathBuf,
        config_dir: Option<std::path::PathBuf>,
        context: AttemptContext,
    ) -> Result<Self, String> {
        let runtime = crate::runtime::RuntimeResolver::default()
            .resolve(
                crate::runtime::Provider::Claude,
                paths.get(crate::runtime::Provider::Claude),
            )
            .await?;
        let options = runtime.claude_options(cwd, config_dir)?;
        Self::connect(options, context)
            .await
            .map_err(|error| format!("Claude initialization failed: {error}"))
    }
    pub async fn connect(options: CliOptions, context: AttemptContext) -> Result<Self, SdkError> {
        let (client, events) = Client::connect(options).await?;
        Ok(Self {
            client,
            events,
            mapper: ClaudeEventMapper::new(context),
            queued: VecDeque::new(),
        })
    }
    /// The models the CLI offers, as its `initialize` answer lists them.
    pub fn models(&self) -> Vec<ModelOption> {
        models(self.client.server_info())
    }
    pub fn slash_commands(&self) -> Vec<meerkat_protocol::view::SlashCommandOption> {
        slash_commands(self.client.server_info())
    }
    /// The CLI's process id, as Claude Code's session registry lists it.
    pub fn pid(&self) -> u32 {
        self.client.pid()
    }
    pub fn commands(&self) -> ClaudeCommands {
        ClaudeCommands {
            client: self.client.clone(),
            mapper: self.mapper.clone(),
        }
    }
    pub async fn next_event(&mut self) -> Option<ProviderEvent> {
        if let Some(event) = self.queued.pop_front() {
            return Some(event);
        }
        let event = self.events.recv().await?;
        self.queued.extend(self.mapper.permission(&event));
        self.queued.extend(self.mapper.model(&event));
        self.queued.extend(self.mapper.effort(&event));
        Some(self.mapper.map(event))
    }
    pub async fn send_content(&self, content: Vec<serde_json::Value>) -> Result<(), SdkError> {
        self.client.send_content(content).await
    }
    pub async fn send_text(&self, text: String) -> Result<(), SdkError> {
        self.client.send_text(text).await
    }
    /// See [`ClaudeCommands::steer_content`].
    pub async fn steer_content(&self, content: Vec<serde_json::Value>) -> Result<String, SdkError> {
        self.client.steer_content(content).await
    }
    pub async fn steer_text(&self, text: String) -> Result<String, SdkError> {
        self.client.steer_text(text).await
    }
    pub async fn resolve_approval(
        &mut self,
        context: &AttemptContext,
        id: &ApprovalId,
        decision: ApprovalDecision,
    ) -> Result<(), SdkError> {
        self.commands()
            .resolve_approval(context, id, decision)
            .await
    }
    /// See [`ClaudeCommands::answer`].
    pub async fn answer(
        &mut self,
        context: &AttemptContext,
        id: &ApprovalId,
        answers: Answers,
    ) -> Result<(), SdkError> {
        self.commands().answer(context, id, answers).await
    }
    pub async fn interrupt(&self) -> Result<(), SdkError> {
        self.client.interrupt().await
    }
    pub async fn close(&self) -> Result<ExitSummary, SdkError> {
        self.client.close().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_after_a_stop_ends_the_turn_as_stopped() {
        let mut mapper = ClaudeEventMapper::new(AttemptContext {
            session_id: "s".into(),
            attempt: 1,
        });
        assert!(matches!(
            mapper.map(Event::Idle),
            ProviderEvent::TurnResult { payload, .. } if payload["terminal_reason"] == "aborted_streaming"
        ));
    }
    #[tokio::test]
    async fn sdk_preflight_failure_preserves_host_approval_for_retry() {
        let context = AttemptContext {
            session_id: "s".into(),
            attempt: 1,
        };
        let mut mapper = ClaudeEventMapper::new(context.clone());
        let token = ApprovalToken {
            request_id: "r".into(),
            generation: 1,
        };
        let ProviderEvent::ApprovalRequested { id, .. } = mapper.map(Event::Approval {
            token,
            request: serde_json::json!({"tool_name":"Write","input":{}}),
        }) else {
            panic!()
        };
        assert_eq!(
            mapper
                .resolve_with(&context, &id, |_| async { Err(SdkError::FrameTooLarge) })
                .await,
            Err(SdkError::FrameTooLarge)
        );
        assert_eq!(
            mapper
                .resolve_with(&context, &id, |_| async { Ok(()) })
                .await,
            Ok(())
        );
        assert!(mapper.take_approval(&context, &id).is_err());
    }
    #[test]
    fn system_messages_report_each_new_permission_mode_once() {
        let context = AttemptContext {
            session_id: "s".into(),
            attempt: 1,
        };
        let mut mapper = ClaudeEventMapper::new(context.clone());
        let message = |v| Event::Message(serde_json::json!(v));
        let init = message(
            serde_json::json!({"type":"system","subtype":"init","permissionMode":"default"}),
        );
        assert!(matches!(
            mapper.permission(&init),
            Some(ProviderEvent::PermissionChanged { permission: Permission::Claude(mode), .. }) if mode == "default"
        ));
        assert!(mapper.permission(&init).is_none());
        let status = message(
            serde_json::json!({"type":"system","subtype":"status","status":null,"permissionMode":"plan"}),
        );
        assert!(mapper.permission(&status).is_some());
        let elsewhere = message(serde_json::json!({"type":"assistant","permissionMode":"auto"}));
        assert!(mapper.permission(&elsewhere).is_none());
    }
    #[test]
    fn system_messages_report_each_new_model_once() {
        let context = AttemptContext {
            session_id: "s".into(),
            attempt: 1,
        };
        let mut mapper = ClaudeEventMapper::new(context);
        let message = |v| Event::Message(serde_json::json!(v));
        let init =
            message(serde_json::json!({"type":"system","subtype":"init","model":"claude-opus-1"}));
        assert!(matches!(
            mapper.model(&init),
            Some(ProviderEvent::ModelChanged { model, .. }) if model == "claude-opus-1"
        ));
        assert!(mapper.model(&init).is_none());
        let assistant = message(serde_json::json!({"type":"assistant","model":"claude-haiku-1"}));
        assert!(mapper.model(&assistant).is_none());
    }
    #[test]
    fn system_messages_report_each_new_effort_once_none_included() {
        let context = AttemptContext {
            session_id: "s".into(),
            attempt: 1,
        };
        let mut mapper = ClaudeEventMapper::new(context);
        let message = |v| Event::Message(serde_json::json!(v));
        let init =
            |effort| message(serde_json::json!({"type":"system","subtype":"init","effort":effort}));
        assert!(matches!(
            mapper.effort(&init(serde_json::json!("high"))),
            Some(ProviderEvent::EffortChanged { effort: Some(e), .. }) if e == "high"
        ));
        assert!(mapper.effort(&init(serde_json::json!("high"))).is_none());
        // A model that takes none.
        assert!(matches!(
            mapper.effort(&init(serde_json::Value::Null)),
            Some(ProviderEvent::EffortChanged { effort: None, .. })
        ));
        let without = message(serde_json::json!({"type":"system","subtype":"status"}));
        assert!(mapper.effort(&without).is_none());
    }
    #[test]
    fn initialize_models_keep_their_order_and_leave_out_disabled_ones() {
        let info = serde_json::json!({"models":[
            {"value":"default","resolvedModel":"claude-opus-1","displayName":"Default (recommended)","description":"Opus",
                "supportsEffort":true,"supportedEffortLevels":["low","high"]},
            {"value":"claude-old","resolvedModel":"claude-old","displayName":"Old","description":"","disabled":true},
            {"value":"claude-sonnet-1","resolvedModel":"claude-sonnet-1","displayName":"Sonnet","description":"Fast",
                "supportedEffortLevels":["low"]},
            {"displayName":"No value"}
        ]});
        assert_eq!(
            models(&info),
            [
                ModelOption {
                    id: "default".into(),
                    name: "Default (recommended)".into(),
                    description: "Opus".into(),
                    resolved: Some("claude-opus-1".into()),
                    efforts: vec!["low".into(), "high".into()],
                    default: true,
                },
                ModelOption {
                    id: "claude-sonnet-1".into(),
                    name: "Sonnet".into(),
                    description: "Fast".into(),
                    resolved: None,
                    // Levels without `supportsEffort` are none.
                    efforts: Vec::new(),
                    default: false,
                },
            ]
        );
        assert!(models(&serde_json::Value::Null).is_empty());
    }
    #[tokio::test]
    async fn cancellation_keeps_host_id_after_rejected_late_answer() {
        let context = AttemptContext {
            session_id: "s".into(),
            attempt: 1,
        };
        let mut mapper = ClaudeEventMapper::new(context.clone());
        let token = ApprovalToken {
            request_id: "r".into(),
            generation: 1,
        };
        let ProviderEvent::ApprovalRequested { id, .. } = mapper.map(Event::Approval {
            token: token.clone(),
            request: serde_json::json!({"tool_name":"Write","input":{}}),
        }) else {
            panic!()
        };
        assert_eq!(
            mapper
                .resolve_with(&context, &id, |_| async { Err(SdkError::StaleApproval) })
                .await,
            Err(SdkError::StaleApproval)
        );
        assert!(
            matches!(mapper.map(Event::ApprovalCancelled{token}),ProviderEvent::ApprovalCancelled{id:cancelled,..} if cancelled==id)
        );
    }

    #[test]
    fn slash_commands_parses_initialize_payload_and_hides_gui_conflicts() {
        let info = serde_json::json!({
            "commands": [
                {"name": "model", "description": "Switch model", "builtin": true},
                {"name": "/compact", "description": "Compact history", "argumentHint": "[note]", "builtin": true},
                {"name": "my-skill", "description": "Custom skill", "builtin": false}
            ]
        });
        let cmds = slash_commands(&info);
        assert_eq!(cmds.len(), 2);
        assert_eq!(cmds[0].name, "compact");
        assert_eq!(cmds[0].argument_hint, "[note]");
        assert!(cmds[0].builtin);
        assert_eq!(cmds[1].name, "my-skill");
        assert!(!cmds[1].builtin);
    }
}
