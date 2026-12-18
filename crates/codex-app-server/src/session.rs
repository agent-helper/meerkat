use crate::{
    ApprovalToken, CliOptions, Event, Permission, RequestId, SdkError, Transport,
    client::{Command, Final},
    process::Process,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::atomic::{AtomicU64, Ordering},
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    time::Instant,
};

static GENERATION: AtomicU64 = AtomicU64::new(1);
type Reply = oneshot::Sender<Result<Value, SdkError>>;
#[derive(Clone, Copy)]
enum Kind {
    Initialize,
    Thread,
    /// Resolve defaults in an ephemeral thread without binding the session actor to it.
    Probe,
    Start,
    Interrupt,
    Steer,
    Unsubscribe,
    /// Reads config or requirements; changes nothing.
    Read,
}
struct Pending {
    kind: Kind,
    reply: Reply,
    deadline: Instant,
}
struct Approval {
    token: ApprovalToken,
    allowed: Vec<crate::ApprovalDecision>,
    /// A `requestUserInput`: answered only with `Answers`.
    question: bool,
    /// `None` on the daemon: someone may be deciding in another client.
    deadline: Option<Instant>,
}
#[derive(Default)]
enum Turn {
    #[default]
    Idle,
    /// A turn this client started, until its id and outcome are known.
    Starting { id: Option<String>, completed: bool },
    /// `own` when this client started it; on the daemon another client may have.
    Active { id: String, own: bool },
}
struct Session {
    process: Process,
    options: CliOptions,
    events: mpsc::Sender<Event>,
    pending: HashMap<RequestId, Pending>,
    approvals: HashMap<RequestId, Approval>,
    turn: Turn,
    thread: Option<String>,
    /// The thread lives on the shared daemon, where other clients start turns and answer requests.
    shared: bool,
    initialized: bool,
    sequence: u64,
    generation: u64,
    /// Settings the next `turn/start` carries, until one carrying them is accepted.
    permission: Option<Permission>,
    /// The settings the `turn/start` in flight carries.
    starting_permission: Option<Permission>,
    /// The model the next `turn/start` asks for, until one asking for it is accepted.
    model: Option<String>,
    /// The model the `turn/start` in flight asks for.
    starting_model: Option<String>,
    /// The reasoning effort the next `turn/start` asks for, until one asking for it is
    /// accepted.
    effort: Option<String>,
    /// The effort the `turn/start` in flight asks for.
    starting_effort: Option<String>,
}
impl Session {
    fn emit(&self, event: Event) -> Result<(), SdkError> {
        self.events.try_send(event).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => SdkError::Backpressure,
            mpsc::error::TrySendError::Closed(_) => SdkError::Closed,
        })
    }
    fn write(&self, v: Value) -> Result<(), SdkError> {
        if serde_json::to_vec(&v)
            .map_err(|_| SdkError::Protocol)?
            .len()
            > self.options.limits.frame_bytes
        {
            return Err(SdkError::FrameTooLarge);
        }
        self.process.writes.try_send(v).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => SdkError::Backpressure,
            mpsc::error::TrySendError::Closed(_) => SdkError::Closed,
        })
    }
    fn request(
        &mut self,
        method: &str,
        params: Value,
        kind: Kind,
        reply: Reply,
    ) -> Result<(), SdkError> {
        let result = (|| {
            if self.pending.len() >= self.options.limits.pending_requests {
                return Err(SdkError::Backpressure);
            }
            self.sequence += 1;
            let id = RequestId::String(format!("meerkat-{}", self.sequence));
            self.write(json!({"id":id,"method":method,"params":params}))?;
            Ok(id)
        })();
        match result {
            Ok(id) => {
                let timeout = if matches!(kind, Kind::Initialize | Kind::Thread | Kind::Probe) {
                    self.options.limits.init_timeout
                } else {
                    self.options.limits.control_timeout
                };
                self.pending.insert(
                    id,
                    Pending {
                        kind,
                        reply,
                        deadline: Instant::now() + timeout,
                    },
                );
                Ok(())
            }
            Err(e) => {
                let _ = reply.send(Err(e.clone()));
                Err(e)
            }
        }
    }
    fn turn_id(&self) -> Option<&str> {
        match &self.turn {
            Turn::Active { id, .. } => Some(id),
            Turn::Starting { id, .. } => id.as_deref(),
            Turn::Idle => None,
        }
    }
    /// The running turn this client started, once its id is known.
    fn own_turn_id(&self) -> Option<&str> {
        match &self.turn {
            Turn::Starting {
                id,
                completed: false,
            } => id.as_deref(),
            Turn::Active { id, own: true } => Some(id),
            _ => None,
        }
    }
    fn observe_turn(&mut self, id: &str, started_at: Option<u64>) -> Result<(), SdkError> {
        if id.is_empty() {
            return Err(SdkError::Protocol);
        }
        match &mut self.turn {
            Turn::Starting {
                id: expected,
                completed: false,
            } => {
                if expected.as_ref().is_some_and(|old| old != id) {
                    return Err(SdkError::Protocol);
                }
                *expected = Some(id.into());
                Ok(())
            }
            Turn::Active { id: expected, .. } if expected == id => Ok(()),
            // Another client started this turn; follow it as the current one.
            Turn::Idle if self.shared => self.follow(id, started_at),
            _ => Err(SdkError::Protocol),
        }
    }
    /// Takes turn `id`, which another client started at `started_at` (unix seconds), as the
    /// current one and says so.
    fn follow(&mut self, id: &str, started_at: Option<u64>) -> Result<(), SdkError> {
        self.turn = Turn::Active {
            id: id.into(),
            own: false,
        };
        self.emit(Event::Followed {
            turn_id: id.into(),
            started_at,
        })
    }
    fn cancel_approvals(&mut self) -> Result<(), SdkError> {
        for (_, approval) in self.approvals.drain().collect::<Vec<_>>() {
            self.emit(Event::ApprovalCancelled {
                token: approval.token,
            })?;
        }
        Ok(())
    }
    fn expire(&mut self, id: &RequestId) -> Result<(), SdkError> {
        if let Some(approval) = self.approvals.remove(id) {
            if approval.question {
                // No answers: the question is left unanswered rather than granted.
                self.write(json!({"id":id,"result":{"answers":{}}}))?;
                self.emit(Event::ApprovalExpired {
                    token: approval.token,
                })?;
                return Ok(());
            }
            let decision = if approval.allowed.contains(&crate::ApprovalDecision::Decline) {
                "decline"
            } else {
                "cancel"
            };
            self.write(json!({"id":id,"result":{"decision":decision}}))?;
            self.emit(Event::ApprovalExpired {
                token: approval.token,
            })?;
        }
        Ok(())
    }
    fn command(&mut self, command: Command) -> Result<(), SdkError> {
        match command {
            Command::Rpc(method, params, reply) => {
                let kind = match method {
                    "initialize" if !self.initialized => Kind::Initialize,
                    "thread/start"
                        if self.initialized
                            && self.thread.is_none()
                            && self.options.resume_with_defaults
                            && params["ephemeral"] == true =>
                    {
                        Kind::Probe
                    }
                    "thread/start" | "thread/resume" | "thread/fork"
                        if self.initialized && self.thread.is_none() =>
                    {
                        Kind::Thread
                    }
                    "thread/unsubscribe"
                        if self.shared
                            && (self.thread.is_some() || self.options.resume_with_defaults) =>
                    {
                        Kind::Unsubscribe
                    }
                    "configRequirements/read" | "config/read" | "model/list" | "skills/list"
                        if self.initialized =>
                    {
                        Kind::Read
                    }
                    "thread/compact/start" | "review/start" | "thread/name/set"
                        if self.initialized && self.thread.is_some() =>
                    {
                        Kind::Read
                    }
                    _ => {
                        let _ = reply.send(Err(SdkError::Protocol));
                        return Ok(());
                    }
                };
                self.request(method, params, kind, reply)
            }
            Command::Text(text, reply) => {
                if !matches!(self.turn, Turn::Idle) {
                    let _ = reply.send(Err(SdkError::Busy));
                    return Ok(());
                }
                let Some(thread) = self.thread.clone() else {
                    let _ = reply.send(Err(SdkError::Protocol));
                    return Ok(());
                };
                let input = if text.is_array() {
                    text
                } else {
                    json!([{"type":"text","text":text}])
                };
                let mut params = json!({"threadId":thread,"input":input});
                if let Some(permission) = &self.permission {
                    params["approvalPolicy"] = permission.approval_policy.clone();
                    params["approvalsReviewer"] = json!(permission.reviewer);
                    params["sandboxPolicy"] = permission.sandbox.clone();
                }
                if let Some(model) = &self.model {
                    params["model"] = json!(model);
                }
                if let Some(effort) = &self.effort {
                    params["effort"] = json!(effort);
                }
                // Reject a frame that grows beyond the limit after JSON escaping without closing.
                if serde_json::to_vec(&json!({"id":"meerkat-18446744073709551615","method":"turn/start","params":params})).map_err(|_|SdkError::Protocol)?.len()>self.options.limits.frame_bytes {
                    let _=reply.send(Err(SdkError::FrameTooLarge));return Ok(());
                }
                self.request("turn/start", params, Kind::Start, reply)?;
                self.starting_permission = self.permission.clone();
                self.starting_model = self.model.clone();
                self.starting_effort = self.effort.clone();
                self.turn = Turn::Starting {
                    id: None,
                    completed: false,
                };
                Ok(())
            }
            // Only by the id of the turn this client started: one another client started
            // since is never stopped by mistake.
            Command::InterruptOwn(reply) => {
                let Some(turn) = self.own_turn_id().map(String::from) else {
                    let _ = reply.send(Ok(Value::Null));
                    return Ok(());
                };
                self.request(
                    "turn/interrupt",
                    json!({"threadId":self.thread,"turnId":turn}),
                    Kind::Interrupt,
                    reply,
                )
            }
            Command::Interrupt(reply) => {
                let Some(turn) = self.turn_id().map(String::from) else {
                    let _ = reply.send(Err(SdkError::Busy));
                    return Ok(());
                };
                self.request(
                    "turn/interrupt",
                    json!({"threadId":self.thread,"turnId":turn}),
                    Kind::Interrupt,
                    reply,
                )
            }
            Command::Steer(input, reply) => {
                if matches!(self.turn, Turn::Idle) {
                    let _ = reply.send(Err(SdkError::NotRunning));
                    return Ok(());
                }
                let Some(turn) = self.turn_id().map(String::from) else {
                    let _ = reply.send(Err(SdkError::TurnStarting));
                    return Ok(());
                };
                self.request(
                    "turn/steer",
                    json!({"threadId":self.thread,"input":input,"expectedTurnId":turn}),
                    Kind::Steer,
                    reply,
                )
            }
            Command::Permission(permission, reply) => {
                self.permission = permission;
                let _ = reply.send(Ok(Value::Null));
                Ok(())
            }
            Command::Model(model, reply) => {
                self.model = model;
                let _ = reply.send(Ok(Value::Null));
                Ok(())
            }
            Command::Effort(effort, reply) => {
                self.effort = effort;
                let _ = reply.send(Ok(Value::Null));
                Ok(())
            }
            Command::Approval(token, decision, reply) => {
                let result = (|| {
                    let a = self
                        .approvals
                        .get(&token.request_id)
                        .filter(|a| a.token == token)
                        .ok_or(SdkError::StaleApproval)?;
                    if a.deadline.is_some_and(|d| d <= Instant::now()) {
                        self.expire(&token.request_id)?;
                        return Err(SdkError::StaleApproval);
                    }
                    let result = match &decision {
                        crate::ApprovalDecision::Answers(answers) if a.question => {
                            json!({"answers":answers})
                        }
                        _ if a.question || !a.allowed.contains(&decision) => {
                            return Err(SdkError::ControlRejected);
                        }
                        _ => json!({"decision":decision.wire()}),
                    };
                    self.write(json!({"id":token.request_id,"result":result}))?;
                    self.approvals.remove(&token.request_id);
                    Ok(Value::Null)
                })();
                let fatal = result
                    .as_ref()
                    .err()
                    .filter(|e| matches!(e, SdkError::Backpressure | SdkError::Closed))
                    .cloned();
                let _ = reply.send(result);
                fatal.map_or(Ok(()), Err)
            }
        }
    }
    fn response(&mut self, id: RequestId, v: &Value) -> Result<(), SdkError> {
        // Timed-out requests close the transport; unrelated response IDs are invalid.
        let pending = self.pending.remove(&id).ok_or(SdkError::Protocol)?;
        let result = (|| {
            if v.get("error").is_some() {
                if v.get("result").is_some() || v["error"]["code"].as_i64().is_none() {
                    return Err(SdkError::Protocol);
                }
                if matches!(pending.kind, Kind::Start) {
                    self.turn = Turn::Idle;
                    self.starting_permission = None;
                    self.starting_model = None;
                    self.starting_effort = None;
                    self.cancel_approvals()?;
                }
                if matches!(pending.kind, Kind::Interrupt)
                    && v["error"]["code"] == -32600
                    && v["error"]["message"] == "no active turn to interrupt"
                {
                    return Err(SdkError::TurnStarting);
                }
                if matches!(pending.kind, Kind::Steer) {
                    let message = v["error"]["message"].as_str().unwrap_or_default();
                    if v["error"]["code"] == -32600
                        && (message.starts_with("no active turn")
                            || message.starts_with("expected active turn id"))
                    {
                        return Err(SdkError::NotRunning);
                    }
                    // Without Codex's words, its code still tells the steer did not go.
                    if message.trim().is_empty() {
                        let code = &v["error"]["code"];
                        return Err(SdkError::Refused(format!(
                            "Codex refused the steer (error {code})"
                        )));
                    }
                    return Err(SdkError::Refused(message.into()));
                }
                return Err(SdkError::ControlRejected);
            }
            let result = v.get("result").ok_or(SdkError::Protocol)?.clone();
            match pending.kind {
                Kind::Initialize => {
                    self.write(json!({"method":"initialized","params":{}}))?;
                    self.initialized = true;
                }
                Kind::Thread => {
                    let id = result["thread"]["id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or(SdkError::Protocol)?;
                    if self.options.resume.as_ref().is_some_and(|old| old != id) {
                        return Err(SdkError::Protocol);
                    }
                    self.thread = Some(id.into());
                    // Joined while another client runs a turn: follow it. No turn id, stay idle.
                    if self.shared
                        && result["thread"]["status"]["type"] == "active"
                        && let Some(turn) = result["thread"]["turns"]
                            .as_array()
                            .and_then(|turns| turns.last())
                            .filter(|turn| turn["status"] == "inProgress")
                        && let Some(id) = turn["id"].as_str().filter(|id| !id.is_empty())
                    {
                        self.follow(id, turn["startedAt"].as_u64())?;
                    }
                }
                Kind::Start => {
                    let id = result["turn"]["id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or(SdkError::Protocol)?;
                    let Turn::Starting {
                        id: expected,
                        completed,
                    } = &self.turn
                    else {
                        return Err(SdkError::Protocol);
                    };
                    if expected.as_ref().is_some_and(|old| old != id) {
                        return Err(SdkError::Protocol);
                    }
                    // A change made while this turn was starting waits for the next one.
                    if self.starting_permission.take() == self.permission {
                        self.permission = None;
                    }
                    if self.starting_model.take() == self.model {
                        self.model = None;
                    }
                    if self.starting_effort.take() == self.effort {
                        self.effort = None;
                    }
                    self.turn = if *completed {
                        Turn::Idle
                    } else {
                        Turn::Active {
                            id: id.into(),
                            own: true,
                        }
                    };
                }
                Kind::Interrupt | Kind::Steer | Kind::Unsubscribe | Kind::Read | Kind::Probe => {}
            }
            Ok(result)
        })();
        let fatal = result
            .as_ref()
            .err()
            .filter(|e| {
                !matches!(
                    e,
                    SdkError::ControlRejected
                        | SdkError::TurnStarting
                        | SdkError::NotRunning
                        | SdkError::Refused(_)
                )
            })
            .cloned();
        let _ = pending.reply.send(result);
        fatal.map_or(Ok(()), Err)
    }
    fn server_request(
        &mut self,
        id: RequestId,
        method: &str,
        params: &Value,
    ) -> Result<(), SdkError> {
        let question = method == crate::wire::USER_INPUT;
        if !question
            && !matches!(
                method,
                "item/commandExecution/requestApproval" | "item/fileChange/requestApproval"
            )
        {
            // Another client may be answering it; never reply on its behalf.
            if self.shared {
                return Ok(());
            }
            self.write(
                json!({"id":id,"error":{"code":-32601,"message":"Unsupported server request"}}),
            )?;
            return self.emit(Event::Fault(SdkError::UnsupportedControl));
        }
        if self.shared && params["threadId"].as_str() != self.thread.as_deref() {
            return Ok(());
        }
        if params["threadId"].as_str() != self.thread.as_deref()
            || params["turnId"].as_str().is_none()
        {
            return Err(SdkError::Protocol);
        }
        self.observe_turn(params["turnId"].as_str().ok_or(SdkError::Protocol)?, None)?;
        if self.approvals.contains_key(&id) {
            return Err(SdkError::Protocol);
        }
        if self.approvals.len() >= self.options.limits.pending_approvals {
            return Err(SdkError::Backpressure);
        }
        if params
            .get("availableDecisions")
            .is_some_and(|v| !v.is_null() && !v.is_array())
        {
            return Err(SdkError::Protocol);
        }
        let allowed = crate::approval_decisions(method, params);
        if !question
            && !allowed.iter().any(|d| {
                matches!(
                    d,
                    crate::ApprovalDecision::Decline | crate::ApprovalDecision::Cancel
                )
            })
        {
            // Left to the client that can answer it.
            if self.shared {
                return Ok(());
            }
            return Err(SdkError::UnsupportedControl);
        }
        self.sequence += 1;
        let token = ApprovalToken {
            request_id: id.clone(),
            generation: self.generation,
            sequence: self.sequence,
        };
        self.approvals.insert(
            id,
            Approval {
                token: token.clone(),
                allowed,
                question,
                deadline: (!self.shared)
                    .then(|| Instant::now() + self.options.limits.approval_timeout),
            },
        );
        self.emit(Event::Approval {
            token,
            method: method.into(),
            request: params.clone(),
        })
    }
    fn notification(&mut self, v: Value) -> Result<(), SdkError> {
        let method = v["method"].as_str().ok_or(SdkError::Protocol)?;
        let p = &v["params"];
        if let Some(thread) = p["threadId"]
            .as_str()
            .or_else(|| p["thread"]["id"].as_str())
        {
            if let Some(expected) = &self.thread {
                if expected != thread {
                    return Ok(());
                }
            } else {
                return Ok(());
            }
        }
        match method {
            "turn/started" => {
                self.observe_turn(
                    p["turn"]["id"].as_str().ok_or(SdkError::Protocol)?,
                    p["turn"]["startedAt"].as_u64(),
                )?;
            }
            "turn/completed" => {
                if p["threadId"].as_str() != self.thread.as_deref() {
                    return Err(SdkError::Protocol);
                }
                self.observe_turn(p["turn"]["id"].as_str().ok_or(SdkError::Protocol)?, None)?;
                if !matches!(
                    p["turn"]["status"].as_str(),
                    Some("completed" | "failed" | "interrupted")
                ) {
                    return Err(SdkError::Protocol);
                }
                match &mut self.turn {
                    Turn::Starting { completed, .. } => *completed = true,
                    _ => self.turn = Turn::Idle,
                }
                self.cancel_approvals()?;
            }
            "serverRequest/resolved" => {
                if p["threadId"].as_str() != self.thread.as_deref() {
                    return Err(SdkError::Protocol);
                }
                let id = serde_json::from_value::<RequestId>(p["requestId"].clone())
                    .map_err(|_| SdkError::Protocol)?;
                if let Some(a) = self.approvals.remove(&id) {
                    self.emit(Event::ApprovalCancelled { token: a.token })?;
                }
            }
            _ => {}
        }
        self.emit(Event::Message(v))
    }
    fn frame(&mut self, v: Value) -> Result<(), SdkError> {
        if !v.is_object() {
            return Err(SdkError::Protocol);
        }
        if let Some(method) = v.get("method") {
            let method = method.as_str().ok_or(SdkError::Protocol)?;
            if let Some(id) = v.get("id") {
                let id = serde_json::from_value(id.clone()).map_err(|_| SdkError::Protocol)?;
                self.server_request(id, method, &v["params"])
            } else {
                self.notification(v)
            }
        } else {
            let id = serde_json::from_value(v["id"].clone()).map_err(|_| SdkError::Protocol)?;
            self.response(id, &v)
        }
    }
    fn deadline(&self) -> Option<Instant> {
        self.pending
            .values()
            .map(|p| p.deadline)
            .chain(self.approvals.values().filter_map(|p| p.deadline))
            .min()
    }
    fn timeouts(&mut self) -> Result<(), SdkError> {
        let now = Instant::now();
        if self.pending.values().any(|p| p.deadline <= now) {
            return Err(SdkError::ControlTimeout);
        }
        let expired: Vec<_> = self
            .approvals
            .iter()
            .filter(|(_, a)| a.deadline.is_some_and(|d| d <= now))
            .map(|(id, _)| id.clone())
            .collect();
        for id in expired {
            self.expire(&id)?;
        }
        Ok(())
    }
}
pub(crate) async fn run(
    process: Process,
    options: CliOptions,
    mut commands: mpsc::Receiver<Command>,
    events: mpsc::Sender<Event>,
    done: watch::Sender<Option<Final>>,
) {
    let shared = matches!(options.transport, Transport::Daemon(_));
    let mut s = Session {
        process,
        options,
        events,
        pending: HashMap::new(),
        approvals: HashMap::new(),
        turn: Turn::Idle,
        thread: None,
        shared,
        initialized: false,
        sequence: 0,
        generation: GENERATION.fetch_add(1, Ordering::Relaxed),
        permission: None,
        starting_permission: None,
        model: None,
        starting_model: None,
        effort: None,
        starting_effort: None,
    };
    let mut stop = s.process.shutdown.subscribe();
    let error = loop {
        if *stop.borrow() {
            match s.process.frames.try_recv() {
                Ok(frame) => {
                    if let Err(e) = s.frame(frame) {
                        break Some(e);
                    }
                    continue;
                }
                Err(_) => break None,
            }
        }
        let deadline = s.deadline();
        let timer = async {
            match deadline {
                Some(d) => tokio::time::sleep_until(d).await,
                None => std::future::pending::<()>().await,
            }
        };
        let result = tokio::select! {
            biased;
            _=timer=>s.timeouts(),
            // Responses already read must precede EOF/close, including final turn notifications.
            frame=s.process.frames.recv()=>match frame {Some(v)=>s.frame(v),None=>break None},
            _=s.events.closed()=>break None,
            _=stop.changed()=>break None,
            command=commands.recv()=>match command {Some(c)=>s.command(c),None=>break None},
        };
        if let Err(e) = result {
            break Some(e);
        }
    };
    let error = error.or_else(|| s.process.failure.lock().unwrap().clone());
    if let Some(e) = &error {
        s.process.failure.lock().unwrap().get_or_insert(e.clone());
    }
    let _ = s.cancel_approvals();
    for (_, p) in s.pending.drain() {
        let _ = p.reply.send(Err(error.clone().unwrap_or(SdkError::Closed)));
    }
    commands.close();
    while let Some(c) = commands.recv().await {
        let (Command::Rpc(_, _, reply)
        | Command::Text(_, reply)
        | Command::Interrupt(reply)
        | Command::Steer(_, reply)
        | Command::InterruptOwn(reply)
        | Command::Approval(_, _, reply)
        | Command::Permission(_, reply)
        | Command::Model(_, reply)
        | Command::Effort(_, reply)) = c;
        let _ = reply.send(Err(error.clone().unwrap_or(SdkError::Closed)));
    }
    s.process.shutdown.send_replace(true);
    let outcome = loop {
        if let Some(outcome) = s.process.outcome.borrow().clone() {
            break outcome;
        }
        if s.process.outcome.changed().await.is_err() {
            return;
        }
    };
    done.send_replace(Some((outcome.summary, error.or(outcome.error))));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ExitSummary;
    use std::sync::{Arc, Mutex};
    fn test_process(frames: mpsc::Receiver<Value>, failure: Option<SdkError>) -> Process {
        let (writes, _) = mpsc::channel(8);
        let (shutdown, _) = watch::channel(true);
        let (_, outcome) = watch::channel(Some(crate::process::Outcome {
            summary: ExitSummary {
                code: Some(0),
                forced: false,
            },
            error: failure.clone(),
        }));
        Process {
            writes,
            frames,
            shutdown,
            outcome,
            failure: Arc::new(Mutex::new(failure)),
        }
    }
    #[tokio::test]
    async fn buffered_frames_are_drained_even_when_eof_already_signalled() {
        let (tx, rx) = mpsc::channel(8);
        for i in 0..3 {
            tx.try_send(json!({"method":"future/event","params":{"sequence":i}}))
                .unwrap();
        }
        drop(tx);
        let process = test_process(rx, None);
        let (_, commands) = mpsc::channel(8);
        let (events, mut output) = mpsc::channel(8);
        let (done, _) = watch::channel(None);
        run(
            process,
            CliOptions::new("/unused".into(), "/unused".into(), "/unused".into()),
            commands,
            events,
            done,
        )
        .await;
        let mut count = 0;
        while output.recv().await.is_some() {
            count += 1;
        }
        assert_eq!(count, 3);
    }
    #[tokio::test]
    async fn process_failure_is_returned_to_queued_callers() {
        let (tx, rx) = mpsc::channel(8);
        drop(tx);
        let process = test_process(rx, Some(SdkError::Protocol));
        let (commands, input) = mpsc::channel(8);
        let (reply, answer) = oneshot::channel();
        commands
            .try_send(Command::Rpc("initialize", json!({}), reply))
            .unwrap();
        drop(commands);
        let (events, _) = mpsc::channel(8);
        let (done, _) = watch::channel(None);
        run(
            process,
            CliOptions::new("/unused".into(), "/unused".into(), "/unused".into()),
            input,
            events,
            done,
        )
        .await;
        assert_eq!(answer.await.unwrap(), Err(SdkError::Protocol));
    }
}
