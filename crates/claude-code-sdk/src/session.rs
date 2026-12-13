use crate::{
    ApprovalToken, CliOptions, Event, ExitSummary, SdkError, approval::ApprovalBook,
    client::Command, control::ControlRouter, process::Process, wire,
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
struct Session {
    router: ControlRouter,
    approvals: ApprovalBook,
    generation: u64,
    busy: bool,
    /// The uuids of user messages written and not yet settled, and whether each started.
    unsettled: HashMap<String, bool>,
    /// Whether a turn runs: one of ours started, or the CLI started its own. A result ends it.
    executing: bool,
    native_session: Option<String>,
    events: mpsc::Sender<Event>,
    writes: mpsc::Sender<Value>,
    frame_bytes: usize,
}
impl Session {
    fn write(&self, v: Value) -> Result<(), SdkError> {
        if serde_json::to_vec(&v)
            .map_err(|_| SdkError::Protocol)?
            .len()
            > self.frame_bytes
        {
            return Err(SdkError::FrameTooLarge);
        }
        self.writes.try_send(v).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => SdkError::Backpressure,
            _ => SdkError::Closed,
        })
    }
    /// Writes a user message and returns its uuid; a turn runs from then on.
    fn user(&mut self, content: Value) -> Result<String, SdkError> {
        let uuid = wire::command_uuid();
        self.write(json!({"type":"user","message":{"role":"user","content":content},"parent_tool_use_id":null,"session_id":"default","uuid":uuid}))?;
        self.busy = true;
        self.unsettled.insert(uuid.clone(), false);
        Ok(uuid)
    }
    fn event(&self, event: Event) -> Result<(), SdkError> {
        if self.events.capacity() <= 2 {
            return Err(SdkError::Backpressure);
        }
        self.events.try_send(event).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => SdkError::Backpressure,
            _ => SdkError::Closed,
        })
    }
    fn frame(&mut self, v: Value, o: &CliOptions) -> Result<(), SdkError> {
        match wire::required_str(&v, "type")? {
            "control_response" => self.router.route(&v),
            "control_cancel_request" => {
                let token = ApprovalToken {
                    request_id: wire::required_str(&v, "request_id")?.into(),
                    generation: self.generation,
                };
                if self.approvals.cancel(&token).is_ok() {
                    self.event(Event::ApprovalCancelled { token })?;
                }
                Ok(())
            }
            "control_request" => {
                let id = wire::required_str(&v, "request_id")?;
                let request = v.get("request").ok_or(SdkError::Protocol)?;
                let subtype = wire::required_str(request, "subtype")?;
                if subtype != "can_use_tool" {
                    self.write(wire::error_response(id))?;
                    self.event(Event::Fault(SdkError::UnsupportedControl))?;
                    return Ok(());
                }
                wire::required_str(request, "tool_name")?;
                request
                    .get("input")
                    .filter(|v| v.is_object())
                    .ok_or(SdkError::Protocol)?;
                if self.approvals.len() >= o.limits.queued_events {
                    return Err(SdkError::Backpressure);
                }
                let token = self.approvals.register_request(
                    id.into(),
                    request,
                    Instant::now() + o.limits.approval_timeout,
                )?;
                self.event(Event::Approval {
                    token,
                    request: request.clone(),
                })
            }
            "command_lifecycle" => {
                let uuid = v["command_uuid"].as_str().unwrap_or_default();
                match v["state"].as_str() {
                    Some("started") => {
                        if let Some(started) = self.unsettled.get_mut(uuid) {
                            *started = true;
                            self.executing = true;
                        }
                    }
                    Some(state @ ("completed" | "cancelled")) => {
                        let started = self.unsettled.remove(uuid);
                        // Cancelled before it started: dropped unread.
                        if state == "cancelled" && started == Some(false) {
                            self.event(Event::Withdrawn { uuid: uuid.into() })?;
                        }
                        // Nothing left to run and no turn running: no result follows.
                        if started.is_some()
                            && self.unsettled.is_empty()
                            && self.busy
                            && !self.executing
                        {
                            self.busy = false;
                            self.event(Event::Idle)?;
                        }
                    }
                    _ => {}
                }
                self.event(Event::Message(v))
            }
            "result" => {
                for uuid in v["user_message_uuids"].as_array().into_iter().flatten() {
                    self.unsettled.remove(uuid.as_str().unwrap_or_default());
                }
                // One that started ran in this turn, listed or not: the next turn's
                // `started` comes only after this result.
                self.unsettled.retain(|_, started| !*started);
                self.executing = false;
                // `queued_turn_count` says 0 even when another turn follows.
                if !self.unsettled.is_empty() {
                    return self.event(Event::ResultContinued(v));
                }
                self.busy = false;
                self.event(Event::Message(v))
            }
            "system" => {
                if v["subtype"] == "init" {
                    self.native_session = Some(wire::required_str(&v, "session_id")?.into());
                }
                if !self.busy && v["subtype"] == "status" && v["status"] == "requesting" {
                    self.busy = true;
                    self.executing = true;
                    self.event(Event::TurnStarted)?;
                }
                self.event(Event::Message(v))
            }
            _ => self.event(Event::Message(v)),
        }
    }
}
async fn deadline(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending::<()>().await,
    }
}

pub(crate) async fn run(
    mut p: Process,
    o: CliOptions,
    mut commands: mpsc::Receiver<Command>,
    events: mpsc::Sender<Event>,
    done: watch::Sender<Option<Result<ExitSummary, SdkError>>>,
    init: oneshot::Sender<Result<Value, SdkError>>,
) {
    let generation = GENERATION.fetch_add(1, Ordering::Relaxed);
    let mut s = Session {
        router: ControlRouter::new(),
        approvals: ApprovalBook::new(generation),
        generation,
        busy: false,
        unsettled: HashMap::new(),
        executing: false,
        native_session: None,
        events,
        writes: p.writes.clone(),
        frame_bytes: o.limits.frame_bytes,
    };
    let mut stop = p.shutdown.subscribe();
    let (_, initialize, mut initialized) = s.router.register(
        json!({"subtype":"initialize","hooks":null}),
        o.limits.init_timeout,
    );
    let mut error = s.write(initialize).err();
    let mut init = Some(init);
    let mut ready = false;
    let mut frames_open = true;
    let mut frame_budget = 32;
    while error.is_none() && !*stop.borrow() {
        tokio::select! { biased;
            _=stop.changed()=>break,
            _=s.events.closed()=>{error=Some(SdkError::Closed);break;},
            result=&mut initialized, if !ready=>{
                let result=result.unwrap_or(Err(SdkError::Closed));
                if let Err(e)=&result{error=Some(e.clone());}
                ready=true;if let Some(tx)=init.take(){let _=tx.send(result);}
            }
            _=deadline(s.router.deadline())=>s.router.expire(),
            _=deadline(s.approvals.deadline())=>{
                for token in s.approvals.expired(){
                    let _=s.approvals.cancel(&token);
                    if let Err(e)=s.write(wire::response(&token.request_id,json!({"behavior":"deny","message":"Approval expired"}))){error=Some(e);break;}
                    if let Err(e)=s.event(Event::ApprovalExpired{token}){error=Some(e);break;}
                }
            }
            v=p.frames.recv(),if frames_open && frame_budget>0=>{frame_budget-=1;match v{Some(v)=>{error=s.frame(v,&o).err();},None=>frames_open=false}},
            _=p.outcome.changed()=>break,
            c=commands.recv(),if ready=>{
                frame_budget=32;
                match c {
                    None=>break,
                    Some(Command::Text(text,tx))=>{
                        let result=if s.busy{Err(SdkError::Busy)}else{s.user(text).map(|_|())};
                        if matches!(result,Err(SdkError::Backpressure)){error=Some(SdkError::Backpressure);}
                        let _=tx.send(result);
                    }
                    Some(Command::Steer(content,tx))=>{
                        // Into a running turn only: written while idle, it would start a turn
                        // the caller never sent and hears nothing of.
                        let result=if s.busy{s.user(content)}else{Err(SdkError::NotRunning)};
                        if matches!(result,Err(SdkError::Backpressure)){error=Some(SdkError::Backpressure);}
                        let _=tx.send(result);
                    }
                    Some(Command::Approval(token,decision,tx))=>{
                        // Honor cancellation frames already decoded before this answer.
                        // Snapshot the length so a continuous stream cannot extend this batch.
                        for _ in 0..p.frames.len(){
                            if let Ok(v)=p.frames.try_recv() && let Err(e)=s.frame(v,&o){error=Some(e);break;}
                        }
                        if let Some(e)=&error{let _=tx.send(Err(e.clone()));break;}
                        let result=match s.approvals.resolve(&token,decision){
                            Ok(v)=>{let result=s.write(wire::response(&token.request_id,v));if let Err(e)=&result{error=Some(e.clone());}result},
                            Err(SdkError::ApprovalExpired)=>{
                                error=s.write(wire::response(&token.request_id,json!({"behavior":"deny","message":"Approval expired"}))).err();
                                if error.is_none(){error=s.event(Event::ApprovalExpired{token}).err();}
                                Err(SdkError::ApprovalExpired)
                            }
                            Err(e)=>Err(e),
                        };
                        let _=tx.send(result);
                    }
                    Some(Command::Control(request,tx))=>{
                        if s.router.len()>=o.limits.queued_writes {let _=tx.send(Err(SdkError::Backpressure));error=Some(SdkError::Backpressure);}
                        else {let request=s.router.register_with_reply(request,o.limits.control_timeout,tx);error=s.write(request).err();}
                    }
                }
            }
            _=async {}, if frame_budget==0=>{frame_budget=32;},
        }
    }
    if let Some(e) = &error {
        p.failure.lock().unwrap().get_or_insert(e.clone());
    }
    p.shutdown.send_replace(true);
    s.router
        .fail_all(error.clone().unwrap_or(SdkError::ChildExited));
    loop {
        if p.outcome.borrow().is_some() {
            break;
        }
        if p.outcome.changed().await.is_err() {
            break;
        }
    }
    // Pumps finish before outcome publication. Preserve data already read at exit,
    // but do not issue new controls or approvals after the process is gone.
    while let Ok(v) = p.frames.try_recv() {
        if !matches!(
            v["type"].as_str(),
            Some("control_request" | "control_response" | "control_cancel_request")
        ) && let Err(e) = s.frame(v, &o)
        {
            error.get_or_insert(e);
        }
    }
    let outcome = p.outcome.borrow().clone();
    let result = match outcome {
        Some(out) => {
            let error = error.or(out.error);
            if let Some(e) = &error {
                let _ = s.events.try_send(Event::Fault(e.clone()));
            }
            let _ = s.events.try_send(Event::Closed(out.summary.clone()));
            match error {
                Some(e) => Err(e),
                None => Ok(out.summary),
            }
        }
        None => Err(SdkError::Closed),
    };
    if let Some(tx) = init {
        let _ = tx.send(Err(result
            .as_ref()
            .err()
            .cloned()
            .unwrap_or(SdkError::ChildExited)));
    }
    done.send_replace(Some(result));
}

#[cfg(test)]
mod fairness_tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    #[tokio::test]
    async fn queued_interrupt_is_serviced_before_full_frame_backlog() {
        let (write_tx, mut write_rx) = mpsc::channel(16);
        let (frame_tx, frame_rx) = mpsc::channel(2048);
        let (shutdown, _) = watch::channel(false);
        let (out_tx, out_rx) = watch::channel(None);
        let p = Process {
            pid: 0,
            writes: write_tx,
            frames: frame_rx,
            shutdown: shutdown.clone(),
            outcome: out_rx,
            failure: Arc::new(Mutex::new(None)),
        };
        let (commands_tx, commands) = mpsc::channel(16);
        let (events, events_rx) = mpsc::channel(2050);
        let (done, _) = watch::channel(None);
        let (init, initialized) = oneshot::channel();
        let mut o = CliOptions {
            executable: "/unused".into(),
            cwd: "/unused".into(),
            config_dir: None,
            model: None,
            effort: None,
            resume: None,
            fork_session: false,
            resume_session_at: None,
            permission_mode: None,
            no_session_persistence: false,
            append_system_prompt: None,
            config_scope: crate::ConfigScope::Isolated,
            env: Default::default(),
            limits: Default::default(),
        };
        o.limits.queued_events = 2048;
        frame_tx.try_send(json!({"type":"control_response","response":{"subtype":"success","request_id":"rust-1","response":{}}})).unwrap();
        for _ in 0..1000 {
            frame_tx.try_send(json!({"type":"stream_event"})).unwrap();
        }
        let (reply, _) = oneshot::channel();
        commands_tx
            .try_send(Command::Control(json!({"subtype":"interrupt"}), reply))
            .unwrap();
        let task = tokio::spawn(run(p, o, commands, events, done, init));
        initialized.await.unwrap().unwrap();
        write_rx.recv().await.unwrap(); // initialize
        let request = write_rx.recv().await.unwrap();
        let count = events_rx.len();
        shutdown.send_replace(true);
        out_tx.send_replace(Some(crate::process::Outcome {
            summary: ExitSummary {
                code: Some(0),
                forced: false,
            },
            error: None,
        }));
        task.await.unwrap();
        assert_eq!(request["request"]["subtype"], "interrupt");
        assert!(count < 1000, "interrupt was starved behind {count} frames");
    }
}
