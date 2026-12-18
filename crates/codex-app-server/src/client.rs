use crate::{
    ApprovalDecision, ApprovalToken, CliOptions, Event, ExitSummary, Permission, SdkError,
    Transport, daemon, process, session,
};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot, watch};

/// How long `close` waits for the daemon to confirm each of `turn/interrupt` and
/// `thread/unsubscribe`.
const LEAVE_WAIT: Duration = Duration::from_secs(1);

type Reply = oneshot::Sender<Result<Value, SdkError>>;
pub(crate) enum Command {
    Rpc(&'static str, Value, Reply),
    Text(Value, Reply),
    Interrupt(Reply),
    /// Adds input to the running turn (`turn/steer`).
    Steer(Value, Reply),
    /// Interrupts the running turn only if this client started it; otherwise answers at once.
    InterruptOwn(Reply),
    Approval(ApprovalToken, ApprovalDecision, Reply),
    /// Settings the next `turn/start` this client sends carries, and keeps until one is
    /// accepted; `None` drops them.
    Permission(Option<Permission>, Reply),
    /// The model the next `turn/start` this client sends asks for, kept the same way.
    Model(Option<String>, Reply),
    /// The reasoning effort the next `turn/start` this client sends asks for, kept the same way.
    Effort(Option<String>, Reply),
}
pub(crate) type Final = (ExitSummary, Option<SdkError>);
struct Handle {
    commands: mpsc::Sender<Command>,
    shutdown: watch::Sender<bool>,
    done: watch::Receiver<Option<Final>>,
    failure: Arc<Mutex<Option<SdkError>>>,
    frame_bytes: usize,
    daemon: bool,
}
impl Drop for Handle {
    fn drop(&mut self) {
        self.shutdown.send_replace(true);
    }
}
#[derive(Clone)]
pub struct Client {
    handle: Arc<Handle>,
    thread_id: Arc<str>,
    settings: Arc<Value>,
}
/// Bounded events, with an out-of-band terminal outcome so saturation cannot lose exit/fault.
pub struct Events {
    receiver: mpsc::Receiver<Event>,
    done: watch::Receiver<Option<Final>>,
    shutdown: watch::Sender<bool>,
    fault_sent: bool,
    exit_sent: bool,
}
impl Drop for Events {
    fn drop(&mut self) {
        self.shutdown.send_replace(true);
    }
}
impl Events {
    pub async fn recv(&mut self) -> Option<Event> {
        if let Some(e) = self.receiver.recv().await {
            return Some(e);
        }
        loop {
            if let Some((exit, error)) = self.done.borrow().clone() {
                if !self.fault_sent {
                    self.fault_sent = true;
                    if let Some(e) = error {
                        return Some(Event::Fault(e));
                    }
                }
                if !self.exit_sent {
                    self.exit_sent = true;
                    return Some(Event::Closed(exit));
                }
                return None;
            }
            if self.done.changed().await.is_err() {
                return None;
            }
        }
    }
}
impl Client {
    pub async fn connect(options: CliOptions) -> Result<(Self, Events), SdkError> {
        let daemon = matches!(options.transport, Transport::Daemon(_));
        let resume_with_defaults = options.resume_with_defaults;
        let process = match &options.transport {
            Transport::Stdio => process::spawn(&options)?,
            Transport::Daemon(socket) => {
                if !options.valid() {
                    return Err(SdkError::InvalidOptions);
                }
                daemon::connect(socket, &options.limits).await?
            }
        };
        let (commands, rx) = mpsc::channel(options.limits.queued_writes);
        let (events, receiver) = mpsc::channel(options.limits.queued_events);
        let (done_tx, done) = watch::channel(None);
        let mut client = Self {
            handle: Arc::new(Handle {
                commands,
                shutdown: process.shutdown.clone(),
                done: done.clone(),
                failure: process.failure.clone(),
                frame_bytes: options.limits.frame_bytes,
                daemon,
            }),
            thread_id: Arc::from(""),
            settings: Arc::new(Value::Null),
        };
        let stream = Events {
            receiver,
            done,
            shutdown: process.shutdown.clone(),
            fault_sent: false,
            exit_sent: false,
        };
        let thread_method = if options.fork.is_some() {
            "thread/fork"
        } else if options.resume.is_some() {
            "thread/resume"
        } else {
            "thread/start"
        };
        let mut params = json!({"cwd":options.cwd});
        if let Some(permission) = &options.permission {
            params["sandbox"] = json!(permission.sandbox_mode());
            params["approvalPolicy"] = permission.approval_policy.clone();
            params["approvalsReviewer"] = json!(permission.reviewer);
        }
        if let Some(model) = &options.model {
            params["model"] = json!(model);
        }
        if let Some(text) = &options.developer_instructions {
            params["developerInstructions"] = json!(text);
        }
        if let Some(config) = &options.config {
            params["config"] = config.clone();
        }
        if let Some(id) = options.fork.as_ref().or(options.resume.as_ref()) {
            params["threadId"] = json!(id);
        }
        if let Some(turn) = &options.last_turn {
            params["lastTurnId"] = json!(turn);
        }
        let mut initialize = json!({"clientInfo":{"name":"meerkat","title":"Meerkat","version":env!("CARGO_PKG_VERSION")}});
        if daemon || resume_with_defaults {
            // Named permission profiles on resume require the experimental capability.
            initialize["capabilities"] = json!({"experimentalApi": true});
        }
        tokio::spawn(session::run(process, options, rx, events, done_tx));
        let initialized = async {
            client.rpc("initialize", initialize).await?;
            // The actor queues initialized immediately before the thread request.
            let defaults = if resume_with_defaults {
                let mut probe = json!({"cwd":params["cwd"],"ephemeral":true});
                if let Some(config) = params.get("config") {
                    probe["config"] = config.clone();
                }
                Some(client.resume_defaults(probe, &mut params).await?)
            } else {
                None
            };
            let result = client.rpc(thread_method, params).await?;
            if let Some(defaults) = defaults
                && [
                    "sandbox",
                    "approvalPolicy",
                    "approvalsReviewer",
                    "activePermissionProfile",
                ]
                .into_iter()
                .any(|key| defaults[key] != result[key])
            {
                return Err(SdkError::ResumePermissions);
            }
            let id = result["thread"]["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(String::from)
                .ok_or(SdkError::Protocol)?;
            // In `ThreadSettings` names, as `thread/settings/updated` reports them later.
            let settings = json!({
                "approvalPolicy": result["approvalPolicy"],
                "approvalsReviewer": result["approvalsReviewer"],
                "sandboxPolicy": result["sandbox"],
                "activePermissionProfile": result["activePermissionProfile"],
                "model": result["model"],
                "effort": result["reasoningEffort"],
            });
            Ok((id, settings))
        }
        .await;
        match initialized {
            Ok((id, settings)) => {
                client.thread_id = Arc::from(id);
                client.settings = Arc::new(settings);
                Ok((client, stream))
            }
            Err(e) => {
                let _ = client.close().await;
                Err(e)
            }
        }
    }
    /// Let Codex resolve defaults in this cwd, including managed policy and permission
    /// profiles. The probe has no turns, and never produces a saved conversation.
    async fn resume_defaults(&self, probe: Value, resume: &mut Value) -> Result<Value, SdkError> {
        let defaults = self
            .rpc("thread/start", probe)
            .await
            .map_err(|_| SdkError::ResumePermissions)?;
        let probe_id = defaults["thread"]["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or(SdkError::ResumePermissions)?;
        if defaults["thread"]["ephemeral"] != true {
            return Err(SdkError::ResumePermissions);
        }
        if self.handle.daemon {
            self.rpc("thread/unsubscribe", json!({"threadId": probe_id}))
                .await
                .map_err(|_| SdkError::ResumePermissions)?;
        }
        let permission = Permission {
            approval_policy: defaults["approvalPolicy"].clone(),
            reviewer: defaults["approvalsReviewer"]
                .as_str()
                .unwrap_or_default()
                .into(),
            sandbox: defaults["sandbox"].clone(),
        };
        if !(permission.approval_policy.is_string()
            || permission.approval_policy["granular"].is_object())
            || permission.reviewer.is_empty()
            || !permission.sandbox["type"].is_string()
        {
            return Err(SdkError::ResumePermissions);
        }
        if let Some(profile) = defaults["activePermissionProfile"]["id"]
            .as_str()
            .filter(|id| !id.is_empty())
        {
            resume["permissions"] = json!(profile);
        } else {
            // Older or legacy sandbox configs report no active profile.
            resume["sandbox"] = json!(
                permission
                    .sandbox_mode()
                    .ok_or(SdkError::ResumePermissions)?
            );
        }
        resume["approvalPolicy"] = permission.approval_policy;
        resume["approvalsReviewer"] = json!(permission.reviewer);
        Ok(defaults)
    }
    pub fn thread_id(&self) -> &str {
        &self.thread_id
    }
    /// The thread's settings as its start, resume or fork answered, in `ThreadSettings` field
    /// names (`approvalPolicy`, `approvalsReviewer`, `sandboxPolicy`,
    /// `activePermissionProfile`, `model`, `effort`); null where the server left one out. Later changes
    /// arrive as `thread/settings/updated` messages.
    pub fn thread_settings(&self) -> &Value {
        &self.settings
    }
    fn enqueue(&self, command: Command) -> Result<(), SdkError> {
        if *self.handle.shutdown.borrow() {
            return Err(SdkError::Closed);
        }
        self.handle.commands.try_send(command).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => SdkError::Backpressure,
            mpsc::error::TrySendError::Closed(_) => SdkError::Closed,
        })
    }
    async fn rpc(&self, method: &'static str, params: Value) -> Result<Value, SdkError> {
        let (tx, rx) = oneshot::channel();
        self.enqueue(Command::Rpc(method, params, tx))?;
        rx.await.unwrap_or(Err(SdkError::Closed))
    }
    pub async fn send_content(&self, content: Vec<Value>) -> Result<(), SdkError> {
        let content = serde_json::json!(content);
        if content.to_string().len() + 1024 > self.handle.frame_bytes {
            return Err(SdkError::FrameTooLarge);
        }
        let (tx, rx) = oneshot::channel();
        self.enqueue(Command::Text(content, tx))?;
        rx.await.unwrap_or(Err(SdkError::Closed)).map(|_| ())
    }
    pub async fn send_text(&self, text: String) -> Result<(), SdkError> {
        if text.len() > self.handle.frame_bytes {
            return Err(SdkError::FrameTooLarge);
        }
        let (tx, rx) = oneshot::channel();
        self.enqueue(Command::Text(serde_json::json!(text), tx))?;
        rx.await.unwrap_or(Err(SdkError::Closed)).map(|_| ())
    }
    /// Sends input into the running turn. Fails with `NotRunning` when there is none.
    pub async fn steer_content(&self, content: Vec<Value>) -> Result<(), SdkError> {
        let content = serde_json::json!(content);
        if content.to_string().len() + 1024 > self.handle.frame_bytes {
            return Err(SdkError::FrameTooLarge);
        }
        let (tx, rx) = oneshot::channel();
        self.enqueue(Command::Steer(content, tx))?;
        rx.await.unwrap_or(Err(SdkError::Closed)).map(|_| ())
    }
    pub async fn steer_text(&self, text: String) -> Result<(), SdkError> {
        if text.len() > self.handle.frame_bytes {
            return Err(SdkError::FrameTooLarge);
        }
        let (tx, rx) = oneshot::channel();
        self.enqueue(Command::Steer(
            serde_json::json!([{"type":"text","text":text}]),
            tx,
        ))?;
        rx.await.unwrap_or(Err(SdkError::Closed)).map(|_| ())
    }
    /// The next turn this client starts, and those after, run under `permission`. Kept until
    /// a `turn/start` carrying it is accepted, so a refused one is tried again with the next.
    pub async fn set_permission(&self, permission: Permission) -> Result<(), SdkError> {
        if !permission.valid() {
            return Err(SdkError::InvalidOptions);
        }
        let (tx, rx) = oneshot::channel();
        self.enqueue(Command::Permission(Some(permission), tx))?;
        rx.await.unwrap_or(Err(SdkError::Closed)).map(|_| ())
    }
    /// Drops settings `set_permission` left for the next turn: turns run under what the
    /// thread has.
    pub async fn clear_permission(&self) -> Result<(), SdkError> {
        let (tx, rx) = oneshot::channel();
        self.enqueue(Command::Permission(None, tx))?;
        rx.await.unwrap_or(Err(SdkError::Closed)).map(|_| ())
    }
    /// The next turn this client starts, and those after, run on `model` (a `model/list`
    /// row's `model`). Kept until a `turn/start` asking for it is accepted, like
    /// `set_permission`.
    pub async fn set_model(&self, model: String) -> Result<(), SdkError> {
        if model.is_empty() || model.len() > 256 {
            return Err(SdkError::InvalidOptions);
        }
        let (tx, rx) = oneshot::channel();
        self.enqueue(Command::Model(Some(model), tx))?;
        rx.await.unwrap_or(Err(SdkError::Closed)).map(|_| ())
    }
    /// Drops a model `set_model` left for the next turn: turns run on the thread's.
    pub async fn clear_model(&self) -> Result<(), SdkError> {
        let (tx, rx) = oneshot::channel();
        self.enqueue(Command::Model(None, tx))?;
        rx.await.unwrap_or(Err(SdkError::Closed)).map(|_| ())
    }
    /// The next turn this client starts, and those after, run at reasoning `effort` (one of a
    /// `model/list` row's `supportedReasoningEfforts`). Kept until a `turn/start` asking for
    /// it is accepted, like `set_model`.
    pub async fn set_effort(&self, effort: String) -> Result<(), SdkError> {
        if effort.is_empty() || effort.len() > 64 {
            return Err(SdkError::InvalidOptions);
        }
        let (tx, rx) = oneshot::channel();
        self.enqueue(Command::Effort(Some(effort), tx))?;
        rx.await.unwrap_or(Err(SdkError::Closed)).map(|_| ())
    }
    /// Drops an effort `set_effort` left for the next turn: turns run at the thread's.
    pub async fn clear_effort(&self) -> Result<(), SdkError> {
        let (tx, rx) = oneshot::channel();
        self.enqueue(Command::Effort(None, tx))?;
        rx.await.unwrap_or(Err(SdkError::Closed)).map(|_| ())
    }
    /// The models `model/list` offers, every page of them: rows with `model`,
    /// `displayName`, `description`, `isDefault`, `supportedReasoningEfforts`, ...
    pub async fn models(&self) -> Result<Vec<Value>, SdkError> {
        let mut rows = Vec::new();
        let mut cursor = Value::Null;
        for _ in 0..crate::query::MODEL_PAGES {
            let page = self.rpc("model/list", json!({"cursor":cursor})).await?;
            rows.extend(page["data"].as_array().cloned().unwrap_or_default());
            cursor = page["nextCursor"].clone();
            if !cursor.is_string() {
                break;
            }
        }
        Ok(rows)
    }
    /// `configRequirements/read`: what managed policy allows (`allowedApprovalPolicies`,
    /// `allowedApprovalsReviewers`, `allowedSandboxModes`, ...); `requirements` is null
    /// when none are configured.
    pub async fn config_requirements(&self) -> Result<Value, SdkError> {
        self.rpc("configRequirements/read", json!({})).await
    }
    /// `config/read`: the effective config.toml as seen from `cwd`.
    pub async fn config(&self, cwd: &std::path::Path) -> Result<Value, SdkError> {
        self.rpc("config/read", json!({"cwd": cwd})).await
    }
    /// `skills/list`: available Codex skills for the current session.
    pub async fn list_skills(&self) -> Result<Value, SdkError> {
        self.rpc("skills/list", json!({})).await
    }
    /// `thread/compact/start`: compacts the current thread's context window.
    pub async fn compact(&self, thread_id: &str) -> Result<Value, SdkError> {
        self.rpc("thread/compact/start", json!({"threadId": thread_id}))
            .await
    }
    /// `review/start`: starts a code review turn on the current thread.
    pub async fn review(&self, thread_id: &str, target: Value) -> Result<Value, SdkError> {
        self.rpc(
            "review/start",
            json!({"threadId": thread_id, "target": target}),
        )
        .await
    }
    /// `thread/name/set`: renames the current thread.
    pub async fn rename(&self, thread_id: &str, name: &str) -> Result<Value, SdkError> {
        self.rpc(
            "thread/name/set",
            json!({"threadId": thread_id, "name": name}),
        )
        .await
    }
    /// ACK is distinct from the turn/completed notification.
    pub async fn interrupt(&self) -> Result<(), SdkError> {
        let (tx, rx) = oneshot::channel();
        self.enqueue(Command::Interrupt(tx))?;
        rx.await.unwrap_or(Err(SdkError::Closed)).map(|_| ())
    }
    pub async fn resolve_approval(
        &self,
        token: ApprovalToken,
        decision: ApprovalDecision,
    ) -> Result<(), SdkError> {
        let (tx, rx) = oneshot::channel();
        self.enqueue(Command::Approval(token, decision, tx))?;
        rx.await.unwrap_or(Err(SdkError::Closed)).map(|_| ())
    }
    pub async fn wait_closed(&self) -> Result<ExitSummary, SdkError> {
        let mut done = self.handle.done.clone();
        loop {
            if let Some((exit, error)) = done.borrow().clone() {
                return error.map_or(Ok(exit), Err);
            }
            if done.changed().await.is_err() {
                return Err(self
                    .handle
                    .failure
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or(SdkError::Closed));
            }
        }
    }
    /// Reaps a stdio child. On the daemon, first interrupts the turn this client started
    /// if it still runs (as ending a stdio child stops it; a turn another client started
    /// runs on, and pending approvals stay unanswered), then leaves the thread (each step
    /// best effort, at most a second) and disconnects; the daemon keeps the thread.
    pub async fn close(&self) -> Result<ExitSummary, SdkError> {
        if self.handle.daemon && !self.thread_id.is_empty() {
            let (tx, rx) = oneshot::channel();
            if self.enqueue(Command::InterruptOwn(tx)).is_ok() {
                let _ = tokio::time::timeout(LEAVE_WAIT, rx).await;
            }
            let unsubscribe = self.rpc("thread/unsubscribe", json!({"threadId": &*self.thread_id}));
            let _ = tokio::time::timeout(LEAVE_WAIT, unsubscribe).await;
        }
        self.handle.shutdown.send_replace(true);
        self.wait_closed().await
    }
}
