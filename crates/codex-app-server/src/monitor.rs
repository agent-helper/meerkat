//! Read-only view of the threads loaded on the shared daemon and their status changes.
use crate::{Limits, RequestId, SdkError, daemon, process::Process};
use serde_json::{Value, json};
use std::{
    collections::{HashSet, VecDeque},
    path::{Path, PathBuf},
};
use tokio::time::{Instant, timeout_at};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadStatus {
    Idle,
    /// `approval`: `waitingOnApproval`; `input`: `waitingOnUserInput`.
    Active {
        approval: bool,
        input: bool,
    },
    SystemError,
    NotLoaded,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DaemonThread {
    pub originator: Option<String>,
    pub id: String,
    pub cwd: String,
    pub path: Option<PathBuf>,
    pub preview: String,
    pub status: ThreadStatus,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MonitorEvent {
    /// Every listed thread loaded on the daemon; sent once, before anything else.
    Snapshot(Vec<DaemonThread>),
    Started(DaemonThread),
    Status {
        id: String,
        status: ThreadStatus,
    },
    Closed(String),
}

/// Never resumes, subscribes to or changes a thread: only `initialize`, `thread/loaded/list`
/// and `thread/read` are sent. Dropping it disconnects.
pub struct MonitorEvents {
    process: Process,
    queued: VecDeque<MonitorEvent>,
    /// The loaded threads heard of, helpers included, until they close.
    known: HashSet<String>,
    /// The `thread/read` requests sent since the snapshot, awaiting their answers.
    reading: HashSet<RequestId>,
    /// The last request number used on the connection.
    sequence: u64,
}
impl Drop for MonitorEvents {
    fn drop(&mut self) {
        self.process.shutdown.send_replace(true);
    }
}
impl MonitorEvents {
    /// `None` once the connection is gone, however it ended. Safe to drop unfinished:
    /// it waits only for the next frame, and a read it sends is answered in a later frame.
    pub async fn recv(&mut self) -> Option<MonitorEvent> {
        loop {
            if let Some(event) = self.queued.pop_front() {
                return Some(event);
            }
            let frame = self.process.frames.recv().await?;
            self.take(&frame)?;
        }
    }
    /// Queues what `frame` reports. `None` if a read cannot be sent: the connection is
    /// unusable.
    fn take(&mut self, frame: &Value) -> Option<()> {
        let params = &frame["params"];
        match (frame.get("method").and_then(Value::as_str), frame.get("id")) {
            (None, Some(id)) => {
                let answered = serde_json::from_value::<RequestId>(id.clone())
                    .is_ok_and(|id| self.reading.remove(&id));
                // A read that fails, or finds the thread unloaded again, reports nothing.
                if let Some(thread) = parse_thread(&frame["result"]["thread"])
                    .filter(|thread| answered && thread.status != ThreadStatus::NotLoaded)
                {
                    self.queued.push_back(MonitorEvent::Started(thread));
                }
                return Some(());
            }
            (Some("thread/started"), None) => {
                if let Some(id) = params["thread"]["id"].as_str() {
                    self.known.insert(id.to_owned());
                }
            }
            (Some("thread/closed"), None) => {
                if let Some(id) = params["threadId"].as_str() {
                    self.known.remove(id);
                }
            }
            (Some("thread/status/changed"), None) => {
                // A thread resumed from its rollout is announced by its status alone.
                if let Some(id) = params["threadId"].as_str()
                    && !self.known.contains(id)
                    && parse_status(&params["status"])
                        .is_some_and(|status| status != ThreadStatus::NotLoaded)
                {
                    self.known.insert(id.to_owned());
                    self.read(id)?;
                }
            }
            _ => {}
        }
        self.queued.extend(translate(frame));
        Some(())
    }
    /// Asks for thread `id`, reported as started once the answer comes.
    fn read(&mut self, id: &str) -> Option<()> {
        self.sequence += 1;
        let request = RequestId::String(format!("meerkat-monitor-{}", self.sequence));
        self.process
            .writes
            .try_send(json!({"id": request, "method": "thread/read", "params": {"threadId": id}}))
            .ok()?;
        self.reading.insert(request);
        Some(())
    }
}

fn parse_status(v: &Value) -> Option<ThreadStatus> {
    Some(match v["type"].as_str()? {
        "idle" => ThreadStatus::Idle,
        "notLoaded" => ThreadStatus::NotLoaded,
        "systemError" => ThreadStatus::SystemError,
        "active" => {
            let flag = |name| {
                v["activeFlags"]
                    .as_array()
                    .is_some_and(|flags| flags.iter().any(|f| f == name))
            };
            ThreadStatus::Active {
                approval: flag("waitingOnApproval"),
                input: flag("waitingOnUserInput"),
            }
        }
        _ => return None,
    })
}
/// Sub-agent and ephemeral threads are helpers, not conversations.
fn parse_thread(v: &Value) -> Option<DaemonThread> {
    if v["ephemeral"].as_bool() != Some(false) || !v["parentThreadId"].is_null() {
        return None;
    }
    Some(DaemonThread {
        originator: v["originator"].as_str().map(str::to_owned),
        id: v["id"].as_str().filter(|s| !s.is_empty())?.to_owned(),
        cwd: v["cwd"].as_str()?.to_owned(),
        path: v["path"].as_str().map(PathBuf::from),
        preview: v["preview"].as_str().unwrap_or_default().to_owned(),
        status: parse_status(&v["status"])?,
    })
}
fn translate(frame: &Value) -> Option<MonitorEvent> {
    let params = &frame["params"];
    Some(match frame.get("method")?.as_str()? {
        "thread/started" => MonitorEvent::Started(parse_thread(&params["thread"])?),
        "thread/status/changed" => MonitorEvent::Status {
            id: params["threadId"].as_str()?.to_owned(),
            status: parse_status(&params["status"])?,
        },
        "thread/closed" => MonitorEvent::Closed(params["threadId"].as_str()?.to_owned()),
        _ => return None,
    })
}

struct Rpc<'a> {
    process: &'a mut Process,
    limits: &'a Limits,
    sequence: u64,
    /// Notifications that arrive between a request and its answer.
    early: Vec<Value>,
}
impl Rpc<'_> {
    /// Server requests get no reply: they are meant for the clients that own the thread.
    async fn call(
        &mut self,
        method: &str,
        params: Value,
        wait: std::time::Duration,
    ) -> Result<Value, SdkError> {
        self.request(method, params, wait)
            .await
            .inspect_err(|error| {
                log::debug!("Codex daemon stage=monitor.{method} error={error}");
            })
    }

    async fn request(
        &mut self,
        method: &str,
        params: Value,
        wait: std::time::Duration,
    ) -> Result<Value, SdkError> {
        self.sequence += 1;
        let id = RequestId::String(format!("meerkat-monitor-{}", self.sequence));
        let request = json!({"id": id, "method": method, "params": params});
        if serde_json::to_vec(&request)
            .map_err(|_| SdkError::Protocol)?
            .len()
            > self.limits.frame_bytes
        {
            return Err(SdkError::FrameTooLarge);
        }
        self.process.writes.try_send(request).map_err(|e| match e {
            tokio::sync::mpsc::error::TrySendError::Full(_) => SdkError::Backpressure,
            tokio::sync::mpsc::error::TrySendError::Closed(_) => SdkError::Closed,
        })?;
        let deadline = Instant::now() + wait;
        loop {
            let frame = match timeout_at(deadline, self.process.frames.recv()).await {
                Ok(Some(frame)) => frame,
                Ok(None) => {
                    let failure = self.process.failure.lock().unwrap().clone();
                    return Err(failure.unwrap_or(SdkError::ChildExited));
                }
                Err(_) => return Err(SdkError::ControlTimeout),
            };
            match (frame.get("method"), frame.get("id")) {
                (Some(_), Some(_)) => {}
                (Some(_), None) => self.early.push(frame),
                (None, Some(reply)) => {
                    if serde_json::from_value::<RequestId>(reply.clone())
                        .ok()
                        .as_ref()
                        != Some(&id)
                    {
                        return Err(SdkError::Protocol);
                    }
                    if let Some(error) = frame.get("error") {
                        return Err(
                            if frame.get("result").is_none() && error["code"].as_i64().is_some() {
                                SdkError::ControlRejected
                            } else {
                                SdkError::Protocol
                            },
                        );
                    }
                    return frame.get("result").cloned().ok_or(SdkError::Protocol);
                }
                (None, None) => return Err(SdkError::Protocol),
            }
        }
    }
}

/// Connects to the daemon at `socket`, lists its loaded threads and then streams changes.
/// Fails if the handshake or the list fails; a thread that cannot be read is left out.
pub async fn monitor(socket: &Path, limits: Limits) -> Result<MonitorEvents, SdkError> {
    // Dropped on failure, which disconnects.
    let mut events = MonitorEvents {
        process: daemon::connect(socket, &limits).await?,
        queued: VecDeque::new(),
        known: HashSet::new(),
        reading: HashSet::new(),
        sequence: 0,
    };
    snapshot(&mut events, &limits).await?;
    Ok(events)
}
/// Queues the snapshot, then what arrived while it was read.
async fn snapshot(events: &mut MonitorEvents, limits: &Limits) -> Result<(), SdkError> {
    let mut rpc = Rpc {
        process: &mut events.process,
        limits,
        sequence: 0,
        early: vec![],
    };
    rpc.call(
        "initialize",
        json!({
            "clientInfo": {"name": "meerkat", "title": "Meerkat", "version": env!("CARGO_PKG_VERSION")},
            "capabilities": {"experimentalApi": true},
        }),
        limits.init_timeout,
    )
    .await?;
    rpc.process
        .writes
        .try_send(json!({"method": "initialized", "params": {}}))
        .map_err(|_| SdkError::Closed)?;
    let mut ids = vec![];
    let mut cursor = Value::Null;
    loop {
        let page = rpc
            .call(
                "thread/loaded/list",
                json!({"cursor": cursor}),
                limits.control_timeout,
            )
            .await?;
        ids.extend(
            page["data"]
                .as_array()
                .ok_or(SdkError::Protocol)?
                .iter()
                .filter_map(|id| id.as_str().map(str::to_owned)),
        );
        cursor = page["nextCursor"].clone();
        if cursor.is_null() {
            break;
        }
    }
    let mut threads = vec![];
    for id in ids {
        match rpc
            .call(
                "thread/read",
                json!({"threadId": id}),
                limits.control_timeout,
            )
            .await
        {
            Ok(read) => {
                threads.extend(parse_thread(&read["thread"]));
                events.known.insert(id);
            }
            // Gone or unreadable since it was listed.
            Err(SdkError::ControlRejected) => {}
            Err(e) => return Err(e),
        }
    }
    events.sequence = rpc.sequence;
    let early = rpc.early;
    events.queued.push_back(MonitorEvent::Snapshot(threads));
    for frame in &early {
        events.take(frame).ok_or(SdkError::Closed)?;
    }
    Ok(())
}
