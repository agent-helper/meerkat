use crate::{
    ApprovalDecision, ApprovalToken, CliOptions, Event, ExitSummary, SdkError, process, session,
};
use serde_json::Value;
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot, watch};

pub(crate) enum Command {
    /// A user message, refused while a turn runs.
    Text(Value, oneshot::Sender<Result<(), SdkError>>),
    /// A user message written into the running turn, answered with its uuid; `NotRunning`
    /// when no turn runs, and nothing is written.
    Steer(Value, oneshot::Sender<Result<String, SdkError>>),
    Approval(
        ApprovalToken,
        ApprovalDecision,
        oneshot::Sender<Result<(), SdkError>>,
    ),
    /// A control request to the CLI, answered by its control_response.
    Control(Value, oneshot::Sender<Result<Value, SdkError>>),
}
struct Handle {
    pid: u32,
    failure: Arc<Mutex<Option<SdkError>>>,
    commands: mpsc::Sender<Command>,
    shutdown: watch::Sender<bool>,
    done: watch::Receiver<Option<Result<ExitSummary, SdkError>>>,
    frame_bytes: usize,
}
impl Drop for Handle {
    fn drop(&mut self) {
        self.shutdown.send_replace(true);
    }
}
/// Cloneable command handle. A detached owner reaps the process even if callers cancel.
#[derive(Clone)]
pub struct Client {
    handle: Arc<Handle>,
    server_info: Arc<Value>,
}
impl Client {
    pub async fn connect(options: CliOptions) -> Result<(Self, mpsc::Receiver<Event>), SdkError> {
        let process = process::spawn(&options)?;
        let (commands, rx) = mpsc::channel(options.limits.queued_writes);
        let (events, receiver) = mpsc::channel(
            options
                .limits
                .queued_events
                .checked_add(2)
                .ok_or(SdkError::InvalidOptions)?,
        );
        let (done_tx, done) = watch::channel(None);
        let (init_tx, init_rx) = oneshot::channel();
        let mut client = Self {
            server_info: Arc::new(Value::Null),
            handle: Arc::new(Handle {
                pid: process.pid,
                commands,
                failure: process.failure.clone(),
                shutdown: process.shutdown.clone(),
                done,
                frame_bytes: options.limits.frame_bytes,
            }),
        };
        tokio::spawn(session::run(process, options, rx, events, done_tx, init_tx));
        match init_rx.await.unwrap_or(Err(SdkError::Closed)) {
            Ok(info) => {
                client.server_info = Arc::new(info);
                Ok((client, receiver))
            }
            Err(e) => {
                let _ = client.close().await;
                Err(e)
            }
        }
    }
    /// The CLI's process id: Claude Code's session registry lists it under this pid.
    pub fn pid(&self) -> u32 {
        self.handle.pid
    }
    /// The CLI's answer to `initialize`: the `models` it offers (`value`, `resolvedModel`,
    /// `displayName`, `description`, ...), its `commands`, `account` and so on; null when
    /// it answered with no payload.
    pub fn server_info(&self) -> &Value {
        &self.server_info
    }
    fn enqueue(&self, c: Command) -> Result<(), SdkError> {
        if *self.handle.shutdown.borrow() {
            return Err(self
                .handle
                .done
                .borrow()
                .as_ref()
                .and_then(|r| r.as_ref().err())
                .cloned()
                .unwrap_or(SdkError::Closed));
        }
        self.handle.commands.try_send(c).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => {
                self.handle
                    .failure
                    .lock()
                    .unwrap()
                    .get_or_insert(SdkError::Backpressure);
                self.handle.shutdown.send_replace(true);
                SdkError::Backpressure
            }
            mpsc::error::TrySendError::Closed(_) => SdkError::Closed,
        })
    }
    /// `content` blocks as a user message's content, if they fit a frame.
    fn content(&self, content: Vec<Value>) -> Result<Value, SdkError> {
        let content = serde_json::json!(content);
        if content.to_string().len() + 1024 > self.handle.frame_bytes {
            return Err(SdkError::FrameTooLarge);
        }
        Ok(content)
    }
    /// `text` as a user message's content, if it fits a frame.
    fn text(&self, text: String) -> Result<Value, SdkError> {
        // Encoding is checked again by the writer; this bound avoids queueing huge inputs.
        if text.len() > self.handle.frame_bytes {
            return Err(SdkError::FrameTooLarge);
        }
        Ok(serde_json::json!(text))
    }
    pub async fn send_content(&self, content: Vec<Value>) -> Result<(), SdkError> {
        self.send(self.content(content)?).await
    }
    pub async fn send_text(&self, text: String) -> Result<(), SdkError> {
        self.send(self.text(text)?).await
    }
    async fn send(&self, content: Value) -> Result<(), SdkError> {
        let (tx, rx) = oneshot::channel();
        self.enqueue(Command::Text(content, tx))?;
        rx.await.unwrap_or(Err(SdkError::Closed))
    }
    /// Writes `text` as a user message into the running turn, and returns its uuid. The
    /// CLI takes it in after the next tool result, or else runs it as the next turn (the
    /// current one then ends in `ResultContinued`); an interrupt that drops it unread
    /// reports it `Withdrawn`. `NotRunning` when no turn runs, the last one's result read
    /// already: nothing is written then, and it is the caller's to send.
    pub async fn steer_text(&self, text: String) -> Result<String, SdkError> {
        self.steer(self.text(text)?).await
    }
    /// [`steer_text`](Self::steer_text) with content blocks.
    pub async fn steer_content(&self, content: Vec<Value>) -> Result<String, SdkError> {
        self.steer(self.content(content)?).await
    }
    async fn steer(&self, content: Value) -> Result<String, SdkError> {
        let (tx, rx) = oneshot::channel();
        self.enqueue(Command::Steer(content, tx))?;
        rx.await.unwrap_or(Err(SdkError::Closed))
    }
    pub async fn resolve_approval(
        &self,
        token: ApprovalToken,
        decision: ApprovalDecision,
    ) -> Result<(), SdkError> {
        if token.request_id.len() > self.handle.frame_bytes
            || matches!(&decision,ApprovalDecision::Deny{message} if message.len()>self.handle.frame_bytes)
            || matches!(&decision,ApprovalDecision::Answer(a) if serde_json::to_vec(a).map_or(true, |v| v.len() > self.handle.frame_bytes))
            || matches!(&decision,ApprovalDecision::AllowWithPermissions{updates} if serde_json::to_vec(updates).map_or(true, |v| v.len() > self.handle.frame_bytes))
        {
            return Err(SdkError::FrameTooLarge);
        }
        let (tx, rx) = oneshot::channel();
        self.enqueue(Command::Approval(token, decision, tx))?;
        rx.await.unwrap_or(Err(SdkError::Closed))
    }
    /// Acknowledges the interrupt control request, not completion of the current turn.
    /// Messages steered in and not yet taken are dropped too, so none runs after the stop.
    pub async fn interrupt(&self) -> Result<(), SdkError> {
        let (tx, rx) = oneshot::channel();
        self.enqueue(Command::Control(
            serde_json::json!({"subtype":"interrupt","cancel_queued":true}),
            tx,
        ))?;
        rx.await.unwrap_or(Err(SdkError::Closed)).map(|_| ())
    }
    /// Switches how permission asks are decided from now on, the current turn included.
    /// `ControlRejected` when the CLI refuses the mode (e.g. `auto` unavailable, or
    /// `bypassPermissions` without `--allow-dangerously-skip-permissions`). The CLI reports
    /// the mode it runs under in `system` messages' `permissionMode`.
    pub async fn set_permission_mode(&self, mode: &str) -> Result<(), SdkError> {
        if mode.is_empty() || mode.len() > 64 {
            return Err(SdkError::InvalidOptions);
        }
        let (tx, rx) = oneshot::channel();
        self.enqueue(Command::Control(
            serde_json::json!({"subtype":"set_permission_mode","mode":mode}),
            tx,
        ))?;
        rx.await.unwrap_or(Err(SdkError::Closed)).map(|_| ())
    }
    /// Switches the model from the next request on; `default` goes back to the session's
    /// default. Returns the model the CLI now runs, as its id (`claude-sonnet-5-5` for
    /// `sonnet`), when it says. `ControlRejected` when it refuses the model (`not_found`).
    pub async fn set_model(&self, model: &str) -> Result<Option<String>, SdkError> {
        if model.is_empty() || model.len() > 256 {
            return Err(SdkError::InvalidOptions);
        }
        let (tx, rx) = oneshot::channel();
        self.enqueue(Command::Control(
            serde_json::json!({"subtype":"set_model","model":model}),
            tx,
        ))?;
        let answer = rx.await.unwrap_or(Err(SdkError::Closed))?;
        Ok(answer["model"].as_str().map(String::from))
    }
    /// Sets the effort level from the next request on (`apply_flag_settings`); `None` goes
    /// back to the settings'. The CLI answers success even to a level it does not take (one
    /// it does not know, or any under a model without effort levels): [`settings`]'
    /// `applied.effort` says what it runs.
    ///
    /// [`settings`]: Self::settings
    pub async fn set_effort(&self, effort: Option<&str>) -> Result<(), SdkError> {
        if effort.is_some_and(|e| e.is_empty() || e.len() > 64) {
            return Err(SdkError::InvalidOptions);
        }
        let (tx, rx) = oneshot::channel();
        self.enqueue(Command::Control(
            serde_json::json!({"subtype":"apply_flag_settings","settings":{"effortLevel":effort}}),
            tx,
        ))?;
        rx.await.unwrap_or(Err(SdkError::Closed)).map(|_| ())
    }
    /// The settings in effect (`get_settings`): `effective`, `sources`, and `applied` with
    /// the `model` and `effort` the next request runs.
    pub async fn settings(&self) -> Result<Value, SdkError> {
        let (tx, rx) = oneshot::channel();
        self.enqueue(Command::Control(
            serde_json::json!({"subtype":"get_settings"}),
            tx,
        ))?;
        rx.await.unwrap_or(Err(SdkError::Closed))
    }
    /// The data behind `/usage` (`get_usage`): `session` totals, `subscription_type`,
    /// `rate_limits_available` and the plan's `rate_limits` windows, which the CLI reads
    /// from claude.ai with its own login. Skips the scan of local transcripts behind
    /// `behaviors` (null in the answer). The official SDK marks it experimental: the shape
    /// may change.
    pub async fn usage(&self) -> Result<Value, SdkError> {
        let (tx, rx) = oneshot::channel();
        self.enqueue(Command::Control(
            serde_json::json!({"subtype":"get_usage","skip_behaviors":true}),
            tx,
        ))?;
        rx.await.unwrap_or(Err(SdkError::Closed))
    }
    pub async fn close(&self) -> Result<ExitSummary, SdkError> {
        self.handle.shutdown.send_replace(true);
        let mut done = self.handle.done.clone();
        loop {
            if let Some(result) = done.borrow().clone() {
                return result;
            }
            if done.changed().await.is_err() {
                return Err(SdkError::Closed);
            }
        }
    }
}
