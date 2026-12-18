use crate::domain::{
    Answers, ApprovalId, AttemptContext, CodexPermission, ModelOption, Permission, ProviderEvent,
};
use codex_app_server::Events;
use codex_app_server::{
    ApprovalDecision, ApprovalToken, CliOptions, Client, Event, ExitSummary, SdkError,
};
use serde_json::Value;
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
};

/// Implemented protocol capabilities; real CLI/platform compatibility remains unverified.
pub const CAPABILITIES: &[&str] = &[
    "text",
    "command-approval",
    "file-approval",
    "interrupt",
    "explicit-resume",
    "permission-settings",
    "model",
];

/// The models `model/list` rows offer, in their order; hidden ones are left out. The
/// default is the one `configured` (config.toml's `model`) names, which a thread runs with
/// none chosen: `isDefault` is Codex's own, and only stands when config.toml names none. One
/// not listed leaves none default, as what it takes is not known.
pub fn models(rows: &[Value], configured: Option<&str>) -> Vec<ModelOption> {
    rows.iter()
        .filter(|row| row["hidden"] != true)
        .filter_map(|row| {
            let id = row["model"]
                .as_str()
                .or(row["id"].as_str())
                .filter(|id| !id.is_empty())?;
            Some(ModelOption {
                id: id.into(),
                name: row["displayName"].as_str().unwrap_or(id).into(),
                description: row["description"].as_str().unwrap_or_default().into(),
                resolved: None,
                efforts: row["supportedReasoningEfforts"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or(&[])
                    .iter()
                    .filter_map(|e| e["reasoningEffort"].as_str().map(String::from))
                    .collect(),
                default: configured.map_or(row["isDefault"] == true, |model| model == id),
            })
        })
        .collect()
}

/// The decision answering an `item/tool/requestUserInput` with `answers`, keyed by question
/// id: `{"<id>": {"answers": [..]}}`, as Codex reads them.
pub fn answer_decision(answers: Answers) -> ApprovalDecision {
    ApprovalDecision::Answers(
        answers
            .into_iter()
            .map(|(id, texts)| (id, serde_json::json!({ "answers": texts })))
            .collect(),
    )
}

/// Restore configuration when it is supported, otherwise the selected model's own default.
fn default_effort<'a>(config: &'a Value, rows: &'a [Value], model: &str) -> Option<&'a str> {
    let row = rows
        .iter()
        .find(|row| row["model"].as_str().or(row["id"].as_str()) == Some(model))?;
    let takes = |level: &str| {
        row["supportedReasoningEfforts"]
            .as_array()
            .is_some_and(|efforts| {
                efforts
                    .iter()
                    .any(|e| e["reasoningEffort"].as_str() == Some(level))
            })
    };
    config["config"]["model_reasoning_effort"]
        .as_str()
        .filter(|level| takes(level))
        .or_else(|| {
            row["defaultReasoningEffort"]
                .as_str()
                .filter(|level| takes(level))
        })
}

/// The reasoning effort in `ThreadSettings` field names, as an event of `context`; null
/// (none set) is reported as none.
fn effort(settings: &Value, context: &AttemptContext) -> Option<ProviderEvent> {
    let effort = settings.get("effort")?;
    Some(ProviderEvent::EffortChanged {
        context: context.clone(),
        effort: effort.as_str().map(String::from),
    })
}

/// The model in `ThreadSettings` field names, as an event of `context`.
fn model(settings: &Value, context: &AttemptContext) -> Option<ProviderEvent> {
    let model = settings["model"].as_str().filter(|m| !m.is_empty())?;
    Some(ProviderEvent::ModelChanged {
        context: context.clone(),
        model: model.into(),
    })
}

/// The permission in `ThreadSettings` field names; `None` when a setting is missing.
fn permission(settings: &Value) -> Option<Permission> {
    let approval_policy = settings["approvalPolicy"].clone();
    let sandbox = settings["sandboxPolicy"].clone();
    if approval_policy.is_null() || !sandbox.is_object() {
        return None;
    }
    Some(Permission::Codex(CodexPermission {
        approval_policy,
        reviewer: settings["approvalsReviewer"].as_str()?.into(),
        sandbox,
        profile: settings["activePermissionProfile"]["id"]
            .as_str()
            .map(String::from),
    }))
}

#[derive(Clone)]
pub struct CodexEventMapper {
    context: AttemptContext,
    approvals: Arc<Mutex<HashMap<ApprovalId, ApprovalToken>>>,
}
impl CodexEventMapper {
    pub fn new(context: AttemptContext) -> Self {
        Self {
            context,
            approvals: Arc::new(Mutex::new(HashMap::new())),
        }
    }
    pub fn approval_token(
        &self,
        context: &AttemptContext,
        id: &ApprovalId,
    ) -> Result<ApprovalToken, SdkError> {
        if context != &self.context {
            return Err(SdkError::StaleApproval);
        }
        self.approvals
            .lock()
            .unwrap()
            .get(id)
            .cloned()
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
    /// The permission a `thread/settings/updated` message reports.
    pub fn permission(&self, event: &Event) -> Option<ProviderEvent> {
        let Event::Message(payload) = event else {
            return None;
        };
        if payload["method"] != "thread/settings/updated" {
            return None;
        }
        Some(ProviderEvent::PermissionChanged {
            context: self.context.clone(),
            permission: permission(&payload["params"]["threadSettings"])?,
        })
    }
    /// The model a `thread/settings/updated` message reports.
    pub fn model(&self, event: &Event) -> Option<ProviderEvent> {
        let Event::Message(payload) = event else {
            return None;
        };
        if payload["method"] != "thread/settings/updated" {
            return None;
        }
        model(&payload["params"]["threadSettings"], &self.context)
    }
    /// The reasoning effort a `thread/settings/updated` message reports.
    pub fn effort(&self, event: &Event) -> Option<ProviderEvent> {
        let Event::Message(payload) = event else {
            return None;
        };
        if payload["method"] != "thread/settings/updated" {
            return None;
        }
        effort(&payload["params"]["threadSettings"], &self.context)
    }
    pub fn map(&mut self, event: Event) -> ProviderEvent {
        let context = self.context.clone();
        let expired = matches!(&event, Event::ApprovalExpired { .. });
        match event {
            Event::Message(payload) if payload["method"] == "turn/completed" => {
                ProviderEvent::TurnResult {
                    context,
                    provider: "codex",
                    payload,
                }
            }
            Event::Message(payload) => ProviderEvent::Message {
                context,
                provider: "codex",
                payload,
            },
            Event::Followed { started_at, .. } => ProviderEvent::TurnFollowed {
                context,
                started_at: started_at
                    .map(|secs| std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs)),
            },
            Event::Approval {
                token,
                method,
                request,
            } => {
                let id = ApprovalId::allocate();
                self.approvals.lock().unwrap().insert(id.clone(), token);
                ProviderEvent::ApprovalRequested {
                    context,
                    id,
                    tool_name: method,
                    input: request.clone(),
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
pub struct CodexCommands {
    client: Client,
    mapper: CodexEventMapper,
}
impl CodexCommands {
    pub async fn send_content(&self, content: Vec<serde_json::Value>) -> Result<(), SdkError> {
        self.client.send_content(content).await
    }
    pub async fn send_text(&self, text: String) -> Result<(), SdkError> {
        self.client.send_text(text).await
    }
    /// Sends `content` into the running turn: `NotRunning` when none runs, `TurnStarting`
    /// while the turn this client started has no id yet, `Refused` in Codex's words.
    pub async fn steer_content(&self, content: Vec<serde_json::Value>) -> Result<(), SdkError> {
        self.client.steer_content(content).await
    }
    /// [`steer_content`](Self::steer_content) with text.
    pub async fn steer_text(&self, text: String) -> Result<(), SdkError> {
        self.client.steer_text(text).await
    }
    pub async fn interrupt(&self) -> Result<(), SdkError> {
        self.client.interrupt().await
    }
    /// Applies from the next turn this client starts; the thread then reports the change.
    pub async fn set_permission(
        &self,
        permission: codex_app_server::Permission,
    ) -> Result<(), SdkError> {
        self.client.set_permission(permission).await
    }
    /// Drops settings left for the next turn.
    pub async fn clear_permission(&self) -> Result<(), SdkError> {
        self.client.clear_permission().await
    }
    /// Runs on model option `id` from the next turn this client starts.
    pub async fn set_model(&self, id: String) -> Result<(), SdkError> {
        self.client.set_model(id).await
    }
    /// Drops a model left for the next turn.
    pub async fn clear_model(&self) -> Result<(), SdkError> {
        self.client.clear_model().await
    }
    /// Runs at reasoning effort `level` from the next turn this client starts.
    pub async fn set_effort(&self, level: String) -> Result<(), SdkError> {
        self.client.set_effort(level).await
    }
    /// Clearing a queued override alone would retain the thread's previous explicit level.
    pub async fn reset_effort(
        &self,
        cwd: &std::path::Path,
        model: Option<&str>,
    ) -> Result<Option<String>, SdkError> {
        let config = self.client.config(cwd).await?;
        let rows = self.client.models().await?;
        let model = model
            .or(self.client.thread_settings()["model"].as_str())
            .ok_or(SdkError::Protocol)?;
        if rows.iter().any(|row| {
            row["model"].as_str().or(row["id"].as_str()) == Some(model)
                && row["supportedReasoningEfforts"]
                    .as_array()
                    .is_some_and(Vec::is_empty)
        }) {
            self.client.clear_effort().await?;
            return Ok(None);
        }
        let level = default_effort(&config, &rows, model)
            .ok_or(SdkError::UnsupportedControl)?
            .to_owned();
        self.client.set_effort(level.clone()).await?;
        Ok(Some(level))
    }
    /// Drops an effort left for the next turn.
    pub async fn clear_effort(&self) -> Result<(), SdkError> {
        self.client.clear_effort().await
    }
    /// The models `model/list` offers, Codex's `isDefault` the default.
    pub async fn models(&self) -> Result<Vec<ModelOption>, SdkError> {
        Ok(models(&self.client.models().await?, None))
    }
    pub async fn config_requirements(&self) -> Result<Value, SdkError> {
        self.client.config_requirements().await
    }
    pub async fn config(&self, cwd: &std::path::Path) -> Result<Value, SdkError> {
        self.client.config(cwd).await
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
    /// Answers the `item/tool/requestUserInput` of approval `id` (see
    /// [`answer_decision`]); `ControlRejected`, with nothing written, for any other request.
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
/// Baseline slash commands supported by Codex in Meerkat (RM-004).
pub fn default_slash_commands() -> Vec<meerkat_protocol::view::SlashCommandOption> {
    use meerkat_protocol::view::SlashCommandOption;
    vec![
        SlashCommandOption {
            name: "compact".into(),
            description: "Compact conversation history to free context".into(),
            argument_hint: String::new(),
            builtin: true,
        },
        SlashCommandOption {
            name: "review".into(),
            description: "Review uncommitted changes or custom instructions".into(),
            argument_hint: "[instructions]".into(),
            builtin: true,
        },
        SlashCommandOption {
            name: "rename".into(),
            description: "Rename the current session".into(),
            argument_hint: "<name>".into(),
            builtin: true,
        },
        SlashCommandOption {
            name: "init".into(),
            description: "Create or update AGENTS.md for this repository".into(),
            argument_hint: String::new(),
            builtin: true,
        },
    ]
}

/// Parses Codex `skills/list` JSON response into `(name, description, path)` entries.
pub fn parse_skills(value: &Value) -> Vec<(String, String, String)> {
    let rows = value["data"]
        .as_array()
        .or_else(|| value["skills"].as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    rows.iter()
        .filter_map(|row| {
            let name = row["name"].as_str()?.trim();
            let path = row["path"].as_str()?.trim();
            if name.is_empty() || path.is_empty() {
                return None;
            }
            let description = row["description"].as_str().unwrap_or_default().to_owned();
            Some((name.to_owned(), description, path.to_owned()))
        })
        .collect()
}

/// Splits a leading `/command [args]` line if present.
pub(crate) fn parse_slash_invocation(text: &str) -> Option<(&str, &str)> {
    let trimmed = text.trim();
    let rest = trimmed.strip_prefix('/')?;
    let mut parts = rest.splitn(2, char::is_whitespace);
    let name = parts.next()?.trim();
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))
    {
        return None;
    }
    let args = parts.next().map(str::trim).unwrap_or("");
    Some((name, args))
}

const CODEX_INIT_PROMPT: &str = "Generate a concise AGENTS.md file at the repository root summarizing project structure, build/test commands, and key coding conventions for AI agents.";

/// Explicitly constructed by a Host runtime. GUI startup never creates this adapter.
pub struct CodexAdapter {
    client: Client,
    events: Events,
    mapper: CodexEventMapper,
    /// `PermissionChanged`, `ModelChanged` and `EffortChanged` to deliver next: the
    /// thread's own at first, then those that follow the message reporting them.
    queued: VecDeque<ProviderEvent>,
    skills: Vec<(String, String, String)>,
}
impl CodexAdapter {
    /// Resolve and probe the current installation for each new owned process.
    pub async fn connect_installed(
        paths: &crate::runtime::RuntimePaths,
        cwd: std::path::PathBuf,
        config_dir: std::path::PathBuf,
        context: AttemptContext,
    ) -> Result<Self, String> {
        let runtime = crate::runtime::RuntimeResolver::default()
            .resolve(
                crate::runtime::Provider::Codex,
                paths.get(crate::runtime::Provider::Codex),
            )
            .await?;
        let options = runtime.codex_options(cwd, config_dir)?;
        Self::connect(options, context)
            .await
            .map_err(|error| format!("Codex initialization failed: {error}"))
    }
    pub async fn connect(options: CliOptions, context: AttemptContext) -> Result<Self, SdkError> {
        let (client, events) = Client::connect(options).await?;
        let settings = client.thread_settings();
        let queued = permission(settings)
            .map(|permission| ProviderEvent::PermissionChanged {
                context: context.clone(),
                permission,
            })
            .into_iter()
            .chain(model(settings, &context))
            .chain(effort(settings, &context))
            .collect();
        let skills = client
            .list_skills()
            .await
            .ok()
            .map(|value| parse_skills(&value))
            .unwrap_or_default();
        Ok(Self {
            client,
            events,
            mapper: CodexEventMapper::new(context),
            queued,
            skills,
        })
    }
    pub fn slash_commands(&self) -> Vec<meerkat_protocol::view::SlashCommandOption> {
        let mut commands = default_slash_commands();
        for (name, description, _) in &self.skills {
            if !commands.iter().any(|c| c.name == *name) {
                commands.push(meerkat_protocol::view::SlashCommandOption {
                    name: name.clone(),
                    description: description.clone(),
                    argument_hint: String::new(),
                    builtin: false,
                });
            }
        }
        commands
    }
    pub fn thread_id(&self) -> &str {
        self.client.thread_id()
    }
    pub fn commands(&self) -> CodexCommands {
        CodexCommands {
            client: self.client.clone(),
            mapper: self.mapper.clone(),
        }
    }
    pub(crate) fn take_initial_permission(&mut self) -> Option<ProviderEvent> {
        if matches!(
            self.queued.front(),
            Some(ProviderEvent::PermissionChanged { .. })
        ) {
            self.queued.pop_front()
        } else {
            None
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
        if let Some((name, args)) = parse_slash_invocation(&text) {
            match name {
                "compact" => {
                    self.client.compact(self.thread_id()).await?;
                    return Ok(());
                }
                "review" => {
                    let target = if args.is_empty() {
                        serde_json::json!({"type": "uncommittedChanges"})
                    } else {
                        serde_json::json!({"type": "custom", "instructions": args})
                    };
                    self.client.review(self.thread_id(), target).await?;
                    return Ok(());
                }
                "rename" if !args.is_empty() => {
                    self.client.rename(self.thread_id(), args).await?;
                    return Ok(());
                }
                "init" => {
                    let prompt = if args.is_empty() {
                        CODEX_INIT_PROMPT.to_owned()
                    } else {
                        format!("{CODEX_INIT_PROMPT}\n\nAdditional instructions: {args}")
                    };
                    return self.client.send_text(prompt).await;
                }
                other => {
                    if let Some((skill_name, _, path)) =
                        self.skills.iter().find(|(n, _, _)| n == other)
                    {
                        let mut content = vec![serde_json::json!({
                            "type": "skill",
                            "name": skill_name,
                            "path": path,
                        })];
                        if !args.is_empty() {
                            content.push(serde_json::json!({
                                "type": "text",
                                "text": args,
                            }));
                        }
                        return self.client.send_content(content).await;
                    }
                }
            }
        }
        self.client.send_text(text).await
    }
    /// See [`CodexCommands::steer_content`].
    pub async fn steer_content(&self, content: Vec<serde_json::Value>) -> Result<(), SdkError> {
        self.client.steer_content(content).await
    }
    pub async fn steer_text(&self, text: String) -> Result<(), SdkError> {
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
    /// See [`CodexCommands::answer`].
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
    use serde_json::json;
    #[test]
    fn default_effort_uses_supported_config_then_the_selected_models_default() {
        let rows = vec![
            json!({"model":"gpt-a", "defaultReasoningEffort":"medium",
            "supportedReasoningEfforts":[{"reasoningEffort":"medium"},{"reasoningEffort":"high"}]}),
            json!({"model":"gpt-b", "defaultReasoningEffort":"low",
            "supportedReasoningEfforts":[{"reasoningEffort":"low"}]}),
        ];
        let config = json!({"config":{"model_reasoning_effort":"high"}});
        assert_eq!(default_effort(&config, &rows, "gpt-a"), Some("high"));
        assert_eq!(default_effort(&config, &rows, "gpt-b"), Some("low"));
        assert_eq!(
            default_effort(&json!({"config":{}}), &rows, "gpt-a"),
            Some("medium")
        );
        assert_eq!(default_effort(&config, &rows, "unknown"), None);
    }
    #[test]
    fn settings_updates_report_the_three_values_and_skip_incomplete_ones() {
        let context = AttemptContext {
            session_id: "s".into(),
            attempt: 1,
        };
        let mapper = CodexEventMapper::new(context);
        let update = |settings| {
            Event::Message(
                json!({"method":"thread/settings/updated","params":{"threadId":"t","threadSettings":settings}}),
            )
        };
        let full = update(
            json!({"approvalPolicy":"on-request","approvalsReviewer":"auto_review",
            "sandboxPolicy":{"type":"workspaceWrite","writableRoots":[],"networkAccess":false},
            "activePermissionProfile":{"id":":workspace","extends":null}}),
        );
        let Some(ProviderEvent::PermissionChanged {
            permission: Permission::Codex(p),
            ..
        }) = mapper.permission(&full)
        else {
            panic!()
        };
        assert_eq!(p.approval_policy, "on-request");
        assert_eq!(p.reviewer, "auto_review");
        assert_eq!(p.sandbox["type"], "workspaceWrite");
        assert_eq!(p.profile.as_deref(), Some(":workspace"));
        assert!(
            mapper
                .permission(&update(json!({"approvalPolicy":"never"})))
                .is_none()
        );
        assert!(
            mapper
                .permission(&Event::Message(json!({"method":"turn/started"})))
                .is_none()
        );
    }
    #[test]
    fn default_model_is_the_one_config_toml_names() {
        let rows = [
            json!({"model":"gpt-a","isDefault":true,"supportedReasoningEfforts":[{"reasoningEffort":"max"}]}),
            json!({"model":"gpt-b","supportedReasoningEfforts":[{"reasoningEffort":"low"}]}),
        ];
        let defaults = |configured| -> Vec<bool> {
            models(&rows, configured)
                .iter()
                .map(|option| option.default)
                .collect()
        };
        assert_eq!(defaults(Some("gpt-b")), [false, true]);
        // One it does not list: what that takes is not known.
        assert_eq!(defaults(Some("custom")), [false, false]);
        assert_eq!(defaults(None), [true, false]);
    }
    #[test]
    fn model_rows_and_settings_updates() {
        let rows = [
            json!({"model":"gpt-a","displayName":"GPT A","description":"Fast","isDefault":true,
                "supportedReasoningEfforts":[{"reasoningEffort":"low","description":"Quick"},{"reasoningEffort":"high","description":"Deep"}]}),
            json!({"model":"gpt-hidden","displayName":"Hidden","hidden":true}),
            json!({"id":"gpt-b"}),
        ];
        let found = models(&rows, None);
        assert_eq!(found.len(), 2);
        assert_eq!(
            (found[0].id.as_str(), found[0].name.as_str()),
            ("gpt-a", "GPT A")
        );
        assert_eq!(
            (found[1].id.as_str(), found[1].name.as_str()),
            ("gpt-b", "gpt-b")
        );
        assert_eq!(found[0].efforts, ["low", "high"]);
        assert!(found[0].default && !found[1].default);
        assert!(found[1].efforts.is_empty());
        let mapper = CodexEventMapper::new(AttemptContext {
            session_id: "s".into(),
            attempt: 1,
        });
        let update = |settings| {
            Event::Message(
                json!({"method":"thread/settings/updated","params":{"threadId":"t","threadSettings":settings}}),
            )
        };
        assert!(matches!(
            mapper.model(&update(json!({"model":"gpt-b"}))),
            Some(ProviderEvent::ModelChanged { model, .. }) if model == "gpt-b"
        ));
        assert!(mapper.model(&update(json!({"model":null}))).is_none());
        assert!(matches!(
            mapper.effort(&update(json!({"model":"gpt-b","effort":"high"}))),
            Some(ProviderEvent::EffortChanged { effort: Some(e), .. }) if e == "high"
        ));
        assert!(matches!(
            mapper.effort(&update(json!({"effort":null}))),
            Some(ProviderEvent::EffortChanged { effort: None, .. })
        ));
        assert!(mapper.effort(&update(json!({"model":"gpt-b"}))).is_none());
    }

    #[test]
    fn parses_slash_invocations_and_skills_list() {
        assert_eq!(parse_slash_invocation("/compact"), Some(("compact", "")));
        assert_eq!(
            parse_slash_invocation("  /rename  Fix auth bug  "),
            Some(("rename", "Fix auth bug"))
        );
        assert_eq!(parse_slash_invocation("not a command"), None);
        assert_eq!(parse_slash_invocation("/"), None);

        let skills = parse_skills(&serde_json::json!({
            "data": [
                {"name": "deploy", "description": "Deploy staging", "path": "/repo/.codex/skills/deploy/SKILL.md"},
                {"name": "", "path": "/ignored"}
            ]
        }));
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].0, "deploy");
        assert_eq!(skills[0].1, "Deploy staging");
    }
}
