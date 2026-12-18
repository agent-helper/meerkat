//! Antigravity's ACP v1 client. Each worker owns one session with one active turn and independently acknowledged steers.
mod transport;
pub(super) mod usage;
use crate::{
    agent_chat::{Prompt, Start},
    domain::{ApprovalId, AttemptContext, ProviderEvent},
};
use base64::Engine as _;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    path::Path,
    time::Duration,
};
use transport::Transport;

fn rpc(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
}

fn config_option<'a>(session: &'a Value, category: &str) -> Option<&'a Value> {
    session["configOptions"]
        .as_array()?
        .iter()
        .find(|o| o["category"] == category || o["id"] == category)
}

fn config_value<'a>(session: &'a Value, category: &str) -> Option<&'a str> {
    if let Some(option) = config_option(session, category)
        && let Some(id) = option["currentValue"].as_str().filter(|s| !s.is_empty())
    {
        let values = option["options"].as_array().into_iter().flatten();
        let name = values
            .flat_map(|o| std::iter::once(o).chain(o["options"].as_array().into_iter().flatten()))
            .find(|o| o["value"] == id)
            .and_then(|o| o["name"].as_str());
        return Some(name.unwrap_or(id));
    }
    None
}

fn display_model(session: &Value) -> Option<&str> {
    if let Some(model) = config_value(session, "model") {
        return Some(model);
    }
    let models = &session["models"];
    let id = models["currentModelId"]
        .as_str()
        .filter(|s| !s.is_empty())?;
    Some(
        models["availableModels"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|m| m["modelId"] == id)
            .and_then(|m| m["name"].as_str())
            .unwrap_or(id),
    )
}

fn settings(
    session: &Value,
    context: &AttemptContext,
    model_ids: &[String],
) -> VecDeque<ProviderEvent> {
    let mut events = VecDeque::new();
    if let Some(mode) = config_option(session, "mode")
        .and_then(|option| option["currentValue"].as_str())
        .or_else(|| session["modes"]["currentModeId"].as_str())
        .or_else(|| session["currentModeId"].as_str())
        .filter(|s| !s.is_empty())
    {
        events.push_back(ProviderEvent::PermissionChanged {
            context: context.clone(),
            permission: crate::domain::Permission::Antigravity(mode.into()),
        });
    }
    let base = config_option(session, "model").and_then(|o| o["currentValue"].as_str());
    let level = config_option(session, "thought_level").and_then(|o| o["currentValue"].as_str());
    let variant = base.zip(level).map(|(id, level)| format!("{id}-{level}"));
    let model = session["models"]["currentModelId"]
        .as_str()
        .or_else(|| {
            variant
                .as_deref()
                .filter(|id| model_ids.iter().any(|m| m == id))
        })
        .or_else(|| base.filter(|id| model_ids.iter().any(|m| m == id)))
        .or_else(|| display_model(session));
    if let Some(model) = model {
        events.push_back(ProviderEvent::ModelChanged {
            context: context.clone(),
            model: model.into(),
        });
    }
    if let Some(effort) =
        config_value(session, "thought_level").or_else(|| config_value(session, "effort"))
    {
        events.push_back(ProviderEvent::EffortChanged {
            context: context.clone(),
            effort: Some(effort.into()),
        });
    }
    events
}

fn rpc_error(frame: &Value) -> String {
    let message = frame["error"]["message"]
        .as_str()
        .unwrap_or("Unknown ACP error");
    if frame["error"]["code"] == -32000 {
        format!("Antigravity: {message}. Authenticate with agy in a terminal.")
    } else {
        format!("Antigravity: {message}")
    }
}

/// The shared approval cards understand these operation names. The complete ACP call
/// remains in the request for detail inspection and to answer the offered option.
fn approval_input(call: &Value) -> (&'static str, Value) {
    let name = match call["kind"].as_str() {
        Some("execute") => "Bash",
        Some("read") => "Read",
        Some("edit" | "delete" | "move") => "Edit",
        Some("search") => "Grep",
        Some("fetch") => "WebFetch",
        _ => "Antigravity",
    };
    let mut input = call["rawInput"].as_object().cloned().unwrap_or_default();
    for (key, candidates) in [
        ("description", vec![&call["title"]]),
        ("command", vec![&call["rawInput"]["CommandLine"]]),
        (
            "file_path",
            vec![
                &call["locations"][0]["path"],
                &call["rawInput"]["AbsolutePath"],
                &call["rawInput"]["TargetFile"],
            ],
        ),
    ] {
        if let Some(value) = candidates.into_iter().find(|v| v.is_string()) {
            input.entry(key).or_insert_with(|| value.clone());
        }
    }
    if !call["rawInput"].is_null() && !call["rawInput"].is_object() {
        input.insert("rawInput".into(), call["rawInput"].clone());
    }
    (name, Value::Object(input))
}

fn cancelled(id: &Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":{"outcome":{"outcome":"cancelled"}}})
}

fn unsupported(frame: &Value) -> Value {
    json!({"jsonrpc":"2.0","id":frame["id"],"error":{"code":-32601,"message":"Unsupported client method"}})
}

// Only an explicit one-time option can answer Meerkat's one-time allow/deny actions.
pub(crate) fn once_option(request: &Value, allow: bool) -> Option<&str> {
    let kind = if allow { "allow_once" } else { "reject_once" };
    request["options"].as_array()?.iter().find_map(|option| {
        option["optionId"]
            .as_str()
            .filter(|id| !id.is_empty() && option["kind"] == kind)
    })
}

async fn setup_call(
    io: &mut Transport,
    id: u64,
    method: &str,
    params: Value,
    mut on_notification: impl FnMut(&Value),
) -> Result<Value, String> {
    io.send(rpc(id, method, params)).await?;
    loop {
        let frame = io.read().await?;
        if frame["method"].is_string() {
            // session/load replays prior history. The Host already retains this transcript.
            if !frame["id"].is_null() {
                let reply = if frame["method"] == "session/request_permission" {
                    cancelled(&frame["id"])
                } else {
                    unsupported(&frame)
                };
                io.reply(reply)?;
            } else {
                on_notification(&frame);
            }
        } else if frame["id"] == id {
            return frame
                .get("result")
                .cloned()
                .ok_or_else(|| rpc_error(&frame));
        }
    }
}

pub(crate) fn default_slash_commands() -> Vec<meerkat_protocol::view::SlashCommandOption> {
    Vec::new()
}

fn parse_available_commands(update: &Value) -> Vec<meerkat_protocol::view::SlashCommandOption> {
    let rows = update["availableCommands"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    rows.iter()
        .filter_map(|row| {
            let name = row["name"].as_str()?.trim().trim_start_matches('/');
            if name.is_empty() {
                return None;
            }
            let description = row["description"].as_str().unwrap_or_default().to_owned();
            let argument_hint = row["input"]["hint"].as_str().unwrap_or_default().to_owned();
            Some(meerkat_protocol::view::SlashCommandOption {
                name: name.to_owned(),
                description,
                argument_hint,
                builtin: false,
            })
        })
        .collect()
}

pub(crate) struct AntigravityAdapter {
    io: Transport,
    pub session_id: String,
    pub resumable: bool,
    model_ids: Vec<String>,
    images: bool,
    supports_close: bool,
    context: AttemptContext,
    next_id: u64,
    prompt: Option<u64>,
    steers: HashMap<u64, String>,
    cancel_deadline: Option<tokio::time::Instant>,
    approvals: HashMap<ApprovalId, (Value, Value)>,
    pending: VecDeque<ProviderEvent>,
    slash_commands: Vec<meerkat_protocol::view::SlashCommandOption>,
}

impl AntigravityAdapter {
    pub async fn connect(
        executable: &Path,
        cwd: &Path,
        start: &Start,
        context: AttemptContext,
    ) -> Result<Self, String> {
        let mut io = Transport::spawn(executable, cwd)?;
        let setup = async {
            let init = setup_call(
                &mut io,
                1,
                "initialize",
                json!({
                    "protocolVersion":1,"clientCapabilities":{},
                    "clientInfo":{"name":"meerkat","version":env!("CARGO_PKG_VERSION")}
                }),
                |_| {},
            )
            .await?;
            if init["protocolVersion"] != 1 {
                return Err("Unsupported Antigravity ACP protocol version".into());
            }
            let caps = &init["agentCapabilities"];
            let resume = caps["sessionCapabilities"]["resume"].is_object();
            let load = caps["loadSession"] == true;
            let mut params = json!({"cwd":cwd,"mcpServers":[]});
            let method = match start {
                Start::New => "session/new",
                Start::Resume(id) => {
                    params["sessionId"] = json!(id);
                    if resume {
                        "session/resume"
                    } else if load {
                        "session/load"
                    } else {
                        return Err("Antigravity does not support resuming sessions".into());
                    }
                }
                Start::Fork(..) => {
                    return Err("Antigravity does not support forking sessions".into());
                }
            };
            let mut snapshots: HashMap<String, VecDeque<ProviderEvent>> = HashMap::new();
            let mut command_snapshots: HashMap<
                String,
                Vec<meerkat_protocol::view::SlashCommandOption>,
            > = HashMap::new();
            let session = setup_call(&mut io, 2, method, params, |frame| {
                if frame["method"] != "session/update" {
                    return;
                }
                let params = &frame["params"];
                let Some(id) = params["sessionId"].as_str() else {
                    return;
                };
                if params["update"]["sessionUpdate"].as_str() == Some("available_commands_update") {
                    command_snapshots
                        .insert(id.to_owned(), parse_available_commands(&params["update"]));
                    return;
                }
                let updates = match params["update"]["sessionUpdate"].as_str() {
                    Some("config_option_update" | "current_mode_update") => {
                        settings(&params["update"], &context, &[])
                    }
                    Some("usage_update") => VecDeque::from([ProviderEvent::Message {
                        context: context.clone(),
                        provider: "antigravity",
                        payload: params["update"].clone(),
                    }]),
                    _ => return,
                };
                let snapshot = snapshots.entry(id.to_owned()).or_default();
                for event in updates {
                    snapshot.retain(|old| {
                        std::mem::discriminant(old) != std::mem::discriminant(&event)
                    });
                    snapshot.push_back(event);
                }
            })
            .await?;
            let session_id = match start {
                Start::Resume(id) => id.clone(),
                _ => session["sessionId"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .ok_or("Antigravity returned no session ID")?
                    .into(),
            };
            let mut pending = snapshots.remove(&session_id).unwrap_or_default();
            let model_ids: Vec<_> = session["models"]["availableModels"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|row| row["modelId"].as_str().map(str::to_owned))
                .collect();
            for event in settings(&session, &context, &model_ids) {
                pending.retain(|old| std::mem::discriminant(old) != std::mem::discriminant(&event));
                pending.push_back(event);
            }
            let slash_commands = command_snapshots.remove(&session_id).unwrap_or_default();
            Ok::<_, String>((
                session_id,
                pending,
                model_ids,
                resume || load,
                caps["promptCapabilities"]["image"] == true,
                caps["sessionCapabilities"]["close"].is_object(),
                slash_commands,
            ))
        };
        let (session_id, pending, model_ids, resumable, images, supports_close, slash_commands) =
            tokio::time::timeout(Duration::from_secs(30), setup)
                .await
                .map_err(|_| "Antigravity ACP session setup timed out")??;
        Ok(Self {
            io,
            session_id,
            resumable,
            images,
            model_ids,
            supports_close,
            context,
            next_id: 3,
            prompt: None,
            steers: HashMap::new(),
            cancel_deadline: None,
            approvals: HashMap::new(),
            pending,
            slash_commands,
        })
    }

    pub fn slash_commands(&self) -> Vec<meerkat_protocol::view::SlashCommandOption> {
        self.slash_commands.clone()
    }

    /// Wait for the matching acknowledgement before the worker can send another prompt.
    /// The agent can stream a turn, finish a steer or ask for approval during this RPC.
    pub async fn set_mode(&mut self, mode: &str) -> Result<(), String> {
        self.change_setting("session/set_mode", json!({"modeId":mode}))
            .await?;
        self.pending
            .retain(|e| !matches!(e, ProviderEvent::PermissionChanged { .. }));
        Ok(())
    }

    pub async fn set_model(&mut self, model: &str) -> Result<(), String> {
        self.change_setting("session/set_model", json!({"modelId":model}))
            .await?;
        self.pending
            .retain(|e| !matches!(e, ProviderEvent::ModelChanged { .. }));
        Ok(())
    }

    async fn change_setting(&mut self, method: &str, mut params: Value) -> Result<(), String> {
        params["sessionId"] = json!(self.session_id);
        let id = self.next_id;
        self.next_id += 1;
        self.io.send(rpc(id, method, params)).await?;
        let reply = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let frame = self.io.read().await?;
                if frame["method"].is_null() && frame["id"] == id {
                    return Ok(frame);
                }
                self.handle(frame)?;
            }
        })
        .await;
        match reply {
            Ok(Ok(frame)) if frame["result"].is_object() => Ok(()),
            Ok(Ok(frame)) if frame["error"].is_object() => Err(rpc_error(&frame)),
            other => {
                // The setting is now unknown. Stop the process before accepting another turn.
                self.io.close().await;
                Err(match other {
                    Err(_) => "Antigravity setting change timed out".into(),
                    Ok(Err(message)) => message,
                    Ok(Ok(_)) => "Invalid Antigravity setting change result".into(),
                })
            }
        }
    }

    pub async fn send(&mut self, prompt: Prompt) -> Result<(), String> {
        if self.prompt.is_some() {
            return Err("Antigravity is already running a turn".into());
        }
        self.prompt = Some(self.write_prompt(prompt).await?);
        self.cancel_deadline = None;
        Ok(())
    }

    pub async fn steer(&mut self, id: String, prompt: Prompt) -> Result<(), String> {
        if self.prompt.is_none() || self.cancel_deadline.is_some() {
            return Err("No active Antigravity turn to steer".into());
        }
        let rpc = self.write_prompt(prompt).await?;
        self.steers.insert(rpc, id);
        Ok(())
    }

    async fn write_prompt(&mut self, prompt: Prompt) -> Result<u64, String> {
        if !prompt.images.is_empty() && !self.images {
            return Err("Antigravity does not accept image prompts".into());
        }
        let mut content = Vec::new();
        if !prompt.text.is_empty() {
            content.push(json!({"type":"text","text":prompt.text}));
        }
        for image in prompt.images {
            let data = image.data.ok_or("Missing Antigravity prompt image data")?;
            content.push(json!({"type":"image","mimeType":data.media_type,"data":base64::engine::general_purpose::STANDARD.encode(&data.bytes)}));
        }
        let id = self.next_id;
        self.next_id += 1;
        self.io
            .send(rpc(
                id,
                "session/prompt",
                json!({"sessionId":self.session_id,"prompt":content}),
            ))
            .await?;
        Ok(id)
    }

    pub async fn interrupt(&mut self) -> Result<(), String> {
        if self.prompt.is_none() {
            return Err("No Antigravity turn is running".into());
        }
        self.io.send(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":self.session_id}})).await?;
        self.cancel_deadline
            .get_or_insert_with(|| tokio::time::Instant::now() + Duration::from_secs(10));
        for (id, (rpc_id, _)) in self.approvals.drain() {
            self.io.send(cancelled(&rpc_id)).await?;
            self.pending.push_back(ProviderEvent::ApprovalCancelled {
                context: self.context.clone(),
                id,
                expired: false,
            });
        }
        Ok(())
    }

    pub async fn approve(&mut self, id: &ApprovalId, allow: bool) -> Result<(), String> {
        let (rpc_id, req) = self
            .approvals
            .get(id)
            .ok_or("Antigravity permission request expired")?;
        let response = match once_option(req, allow) {
            Some(option) => {
                json!({"jsonrpc":"2.0","id":rpc_id,"result":{"outcome":{"outcome":"selected","optionId":option}}})
            }
            None if !allow => cancelled(rpc_id),
            None => return Err("Antigravity did not offer one-time permission".into()),
        };
        self.io.send(response).await?;
        self.approvals.remove(id);
        Ok(())
    }

    pub fn drain_pending(&mut self) -> impl Iterator<Item = ProviderEvent> + '_ {
        self.pending.drain(..)
    }

    pub async fn next_event(&mut self) -> Option<ProviderEvent> {
        loop {
            if let Some(event) = self.pending.pop_front() {
                return Some(event);
            }
            let read = match self.cancel_deadline {
                Some(deadline) => tokio::time::timeout_at(deadline, self.io.read())
                    .await
                    .unwrap_or_else(|_| Err("Antigravity did not stop the cancelled turn".into())),
                None => self.io.read().await,
            };
            if let Err(message) = read.and_then(|frame| self.handle(frame)) {
                return Some(ProviderEvent::Failure {
                    context: self.context.clone(),
                    message,
                });
            }
        }
    }

    fn handle(&mut self, frame: Value) -> Result<(), String> {
        let params = &frame["params"];
        let same = params["sessionId"] == self.session_id.as_str();
        let context = self.context.clone();
        let event = match frame["method"].as_str() {
            Some("session/update")
                if same
                    && matches!(
                        params["update"]["sessionUpdate"].as_str(),
                        Some("config_option_update" | "current_mode_update")
                    ) =>
            {
                self.pending
                    .extend(settings(&params["update"], &context, &self.model_ids));
                return Ok(());
            }
            Some("session/update")
                if same
                    && (self.prompt.is_some()
                        || params["update"]["sessionUpdate"] == "usage_update") =>
            {
                ProviderEvent::Message {
                    context,
                    provider: "antigravity",
                    payload: params["update"].clone(),
                }
            }
            Some("session/request_permission") if !frame["id"].is_null() => {
                if !same || self.prompt.is_none() || self.cancel_deadline.is_some() {
                    self.io.reply(cancelled(&frame["id"]))?;
                    return Ok(());
                }
                let id = ApprovalId::allocate();
                self.approvals
                    .insert(id.clone(), (frame["id"].clone(), params.clone()));
                let (name, input) = approval_input(&params["toolCall"]);
                ProviderEvent::ApprovalRequested {
                    context,
                    id,
                    tool_name: name.into(),
                    input,
                    request: params.clone(),
                }
            }
            Some(_) => {
                if !frame["id"].is_null() {
                    self.io.reply(unsupported(&frame))?;
                }
                return Ok(());
            }
            None if let Some(id) = frame["id"]
                .as_u64()
                .and_then(|rpc| self.steers.remove(&rpc)) =>
            {
                let error = (!frame["result"].is_object()).then(|| rpc_error(&frame));
                ProviderEvent::SteerResult { context, id, error }
            }
            None if self.prompt.is_some() && self.prompt == frame["id"].as_u64() => {
                self.prompt = None;
                self.cancel_deadline = None;
                self.approvals.clear();
                let payload = if frame.get("error").is_some() {
                    json!({"is_error":true,"result":rpc_error(&frame)})
                } else if frame["result"]["stopReason"].is_string() {
                    frame["result"].clone()
                } else {
                    return Err("Invalid Antigravity prompt result".into());
                };
                ProviderEvent::TurnResult {
                    context,
                    provider: "antigravity",
                    payload,
                }
            }
            _ => return Ok(()),
        };
        self.pending.push_back(event);
        Ok(())
    }

    pub async fn close(&mut self) {
        if self.supports_close {
            let close = setup_call(
                &mut self.io,
                self.next_id,
                "session/close",
                json!({"sessionId":self.session_id}),
                |_| {},
            );
            let _ = tokio::time::timeout(Duration::from_secs(1), close).await;
        }
        self.io.close().await;
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn resolves_reported_model_from_grouped_options_and_old_sessions() {
        let config = json!({"configOptions":[{"category":"model","currentValue":"m","options":[{"group":"models","options":[{"value":"m","name":"Gemini"}]}]}]});
        assert_eq!(display_model(&config), Some("Gemini"));
        assert_eq!(
            display_model(&json!({"models":{"currentModelId":"m"}})),
            Some("m")
        );
        assert_eq!(display_model(&json!({})), None);
    }

    #[test]
    fn config_updates_select_the_exact_model_variant_from_the_catalog() {
        let update = json!({"configOptions":[
            {"id":"model","currentValue":"gemini","options":[{"value":"gemini","name":"Gemini"}]},
            {"id":"thought_level","currentValue":"medium"}
        ]});
        let context = AttemptContext {
            session_id: "local".into(),
            attempt: 1,
        };
        let events = settings(
            &update,
            &context,
            &["gemini-high".into(), "gemini-medium".into()],
        );
        assert!(events.iter().any(|event| matches!(event, ProviderEvent::ModelChanged { model, .. } if model == "gemini-medium")));
    }

    #[tokio::test]
    async fn resume_permissions_and_cancel_round_trip_over_stdio() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("agy");
        std::fs::write(&exe, include_str!("peer.py")).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let context = AttemptContext {
            session_id: "local".into(),
            attempt: 2,
        };
        let mut adapter = AntigravityAdapter::connect(
            &exe,
            dir.path(),
            &Start::Resume("acp-session".into()),
            context,
        )
        .await
        .unwrap();
        assert!(adapter.resumable);
        assert!(
            matches!(adapter.next_event().await, Some(ProviderEvent::PermissionChanged { permission: crate::domain::Permission::Antigravity(mode), .. }) if mode == "auto")
        );
        assert!(
            matches!(adapter.next_event().await, Some(ProviderEvent::Message { payload, .. }) if payload["sessionUpdate"] == "usage_update" && payload["used"] == 125)
        );
        for prompt in ["approve", "cancel", "persistent-only"] {
            adapter
                .send(Prompt {
                    text: prompt.into(),
                    images: vec![],
                })
                .await
                .unwrap();
            assert!(
                matches!(adapter.next_event().await,Some(ProviderEvent::Message{payload,..}) if payload["sessionUpdate"]=="tool_call")
            );
            let Some(ProviderEvent::ApprovalRequested { id, .. }) = adapter.next_event().await
            else {
                panic!("missing permission")
            };
            if prompt == "approve" {
                adapter.set_model("gemini-high").await.unwrap();
                adapter.set_mode("accept-edits").await.unwrap();
                assert!(
                    matches!(adapter.next_event().await, Some(ProviderEvent::Message { payload, .. }) if payload["used"] == 10)
                );
                assert!(
                    matches!(adapter.next_event().await, Some(ProviderEvent::PermissionChanged { permission: crate::domain::Permission::Antigravity(mode), .. }) if mode == "accept-edits")
                );
                assert!(
                    adapter
                        .set_mode("refused")
                        .await
                        .unwrap_err()
                        .contains("mode unavailable")
                );
                for (text, refused) in [("direction", false), ("refuse steer", true)] {
                    adapter
                        .steer(
                            "queued".into(),
                            Prompt {
                                text: text.into(),
                                images: vec![],
                            },
                        )
                        .await
                        .unwrap();
                    assert!(
                        matches!(adapter.next_event().await, Some(ProviderEvent::SteerResult { id, error, .. }) if id == "queued" && error.is_some() == refused)
                    );
                    assert!(adapter.prompt.is_some());
                }
            }
            match prompt {
                "cancel" => {
                    adapter.interrupt().await.unwrap();
                    assert!(matches!(
                        adapter.next_event().await,
                        Some(ProviderEvent::ApprovalCancelled { .. })
                    ));
                }
                "persistent-only" => {
                    assert!(adapter.approve(&id, true).await.is_err());
                    adapter.approve(&id, false).await.unwrap();
                }
                _ => adapter.approve(&id, true).await.unwrap(),
            }
            assert!(adapter.approve(&id, true).await.is_err());
            assert!(
                matches!(adapter.next_event().await,Some(ProviderEvent::Message{payload,..}) if payload["sessionUpdate"]=="tool_call_update")
            );
            let Some(ProviderEvent::TurnResult { payload, .. }) = adapter.next_event().await else {
                panic!("missing turn result")
            };
            assert_eq!(
                payload["stopReason"],
                if prompt == "cancel" {
                    "cancelled"
                } else {
                    "end_turn"
                }
            );
        }
        adapter.close().await;
    }
}
