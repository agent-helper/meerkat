#![cfg(unix)]
//! The shared daemon is faked in-process: a WebSocket server on a Unix socket in a temp dir.
use codex_app_server::{
    ApprovalDecision, ApprovalToken, CliOptions, Client, DaemonThread, Event, Events, ExitSummary,
    Limits, MonitorEvent, MonitorEvents, SdkError, ThreadStatus, Transport, monitor,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use tokio::{
    net::{UnixListener, UnixStream},
    time::timeout,
};
use tokio_tungstenite::{WebSocketStream, accept_async, tungstenite::Message};

const THREAD: &str = "thread-1";

#[tokio::test]
async fn resume_accepts_history_larger_than_one_mib_with_default_limits() {
    let d = daemon();
    let mut options = d.options();
    options.resume = Some(THREAD.into());
    let thread = json!({"id": THREAD, "turns": [{"id": "old-turn", "status": "completed",
        "items": [{"type": "agentMessage", "text": "x".repeat(2 * 1024 * 1024)}]}]});
    let (client, _events, _peer) = d.join(options, thread).await;
    assert_eq!(client.thread_id(), THREAD);
    client.close().await.unwrap();
}
const ENDED: ExitSummary = ExitSummary {
    code: None,
    forced: false,
};

struct Daemon {
    dir: tempfile::TempDir,
    socket: PathBuf,
    listener: UnixListener,
}
fn daemon() -> Daemon {
    // macOS caps sun_path at 104 bytes; the default temp root is too deep for the socket path.
    let dir = tempfile::Builder::new()
        .prefix("mk-")
        .tempdir_in("/tmp")
        .unwrap();
    let control = dir.path().join("app-server-control");
    std::fs::create_dir(&control).unwrap();
    let socket = control.join("app-server-control.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    Daemon {
        dir,
        socket,
        listener,
    }
}
impl Daemon {
    fn options(&self) -> CliOptions {
        // The executable and CODEX_HOME are not used on the daemon.
        let mut o = CliOptions::new(
            "/unused/codex".into(),
            self.dir.path().to_path_buf(),
            "/unused/codex-home".into(),
        );
        o.transport = Transport::Daemon(self.socket.clone());
        o.limits.init_timeout = Duration::from_secs(2);
        o.limits.control_timeout = Duration::from_secs(2);
        o.limits.close_grace = Duration::from_millis(50);
        o
    }
    async fn accept(&self) -> Peer {
        let (stream, _) = timeout(Duration::from_secs(3), self.listener.accept())
            .await
            .expect("no client connected")
            .unwrap();
        Peer(accept_async(stream).await.unwrap())
    }
    async fn connect(&self, o: CliOptions) -> (Client, Events, Peer) {
        self.join(o, json!({"id": THREAD})).await
    }
    /// Connects a client while answering its handshake as the daemon with `thread`.
    async fn join(&self, o: CliOptions, thread: Value) -> (Client, Events, Peer) {
        let cwd = o.cwd.clone();
        let method = if o.resume.is_some() {
            "thread/resume"
        } else {
            "thread/start"
        };
        let (client, peer) = tokio::join!(Client::connect(o), async {
            let mut peer = self.accept().await;
            let init = peer.recv().await;
            assert_eq!(init["method"], "initialize");
            assert_eq!(init["params"]["clientInfo"]["name"], "meerkat");
            assert_eq!(init["params"]["capabilities"]["experimentalApi"], true);
            peer.reply(&init, json!({"userAgent": "fake-daemon"})).await;
            assert_eq!(peer.recv().await["method"], "initialized");
            let start = peer.recv().await;
            assert_eq!(start["method"], method);
            assert_eq!(start["params"]["cwd"], json!(cwd));
            peer.reply(&start, json!({"thread": thread})).await;
            peer
        });
        let (client, events) = client.unwrap();
        (client, events, peer)
    }
}

struct Peer(WebSocketStream<UnixStream>);
impl Peer {
    async fn recv(&mut self) -> Value {
        loop {
            match timeout(Duration::from_secs(3), self.0.next())
                .await
                .expect("client sent nothing")
            {
                Some(Ok(Message::Text(text))) => return serde_json::from_str(&text).unwrap(),
                Some(Ok(Message::Close(_))) | None => panic!("client hung up"),
                Some(Ok(_)) => {}
                Some(Err(e)) => panic!("{e}"),
            }
        }
    }
    async fn send(&mut self, v: Value) {
        self.0.send(Message::text(v.to_string())).await.unwrap();
    }
    async fn reply(&mut self, request: &Value, result: Value) {
        self.send(json!({"id": request["id"], "result": result}))
            .await;
    }
    /// The client must not write anything for `wait`.
    async fn silent(&mut self, wait: Duration) {
        if let Ok(frame) = timeout(wait, self.0.next()).await {
            panic!("client wrote {frame:?}");
        }
    }
    async fn hung_up(&mut self) {
        loop {
            match timeout(Duration::from_secs(3), self.0.next())
                .await
                .expect("client kept the connection")
            {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                Some(Ok(Message::Text(text))) => panic!("client wrote {text}"),
                Some(Ok(_)) => {}
            }
        }
    }
}
fn notice(method: &str, params: Value) -> Value {
    json!({"method": method, "params": params})
}
fn turn(id: &str, status: &str) -> Value {
    json!({"threadId": THREAD, "turn": {"id": id, "status": status}})
}
/// A turn as the daemon reports it, with when it started in unix seconds.
fn turn_at(id: &str, status: &str, started_at: u64) -> Value {
    json!({"threadId": THREAD, "turn": {"id": id, "status": status, "startedAt": started_at}})
}
fn approval(id: Value, turn: &str, decisions: Value) -> Value {
    json!({"id": id, "method": "item/commandExecution/requestApproval", "params": {
        "threadId": THREAD, "turnId": turn, "itemId": "item-1", "command": "ls",
        "availableDecisions": decisions,
    }})
}
async fn next(events: &mut Events) -> Event {
    timeout(Duration::from_secs(3), events.recv())
        .await
        .expect("no event")
        .expect("events ended")
}
async fn message(events: &mut Events, method: &str) -> Value {
    loop {
        match next(events).await {
            Event::Message(v) if v["method"] == method => return v,
            Event::Message(_) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
}
/// The next event must say a turn another client started is followed; returns its id
/// and when it started.
async fn followed(events: &mut Events) -> (String, Option<u64>) {
    match next(events).await {
        Event::Followed {
            turn_id,
            started_at,
        } => (turn_id, started_at),
        other => panic!("unexpected {other:?}"),
    }
}
async fn approval_token(events: &mut Events) -> ApprovalToken {
    loop {
        match next(events).await {
            Event::Approval { token, .. } => return token,
            Event::Message(_) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
}
async fn quiet(events: &mut Events) {
    if let Ok(event) = timeout(Duration::from_millis(20), events.recv()).await {
        panic!("unexpected {event:?}");
    }
}
async fn closed(events: &mut Events) -> ExitSummary {
    loop {
        match next(events).await {
            Event::Closed(exit) => return exit,
            Event::Fault(e) => panic!("fault {e}"),
            _ => {}
        }
    }
}

/// The params of the thread request a client sends for `o`, answered as the daemon would.
async fn thread_params(d: &Daemon, o: CliOptions) -> Value {
    let (client, params) = tokio::join!(Client::connect(o), async {
        let mut peer = d.accept().await;
        let init = peer.recv().await;
        peer.reply(&init, json!({"userAgent": "fake-daemon"})).await;
        assert_eq!(peer.recv().await["method"], "initialized");
        let start = peer.recv().await;
        peer.reply(&start, json!({"thread": {"id": THREAD}})).await;
        (peer, start["params"].clone())
    });
    drop(client.unwrap());
    params.1
}
#[tokio::test]
async fn developer_instructions_go_with_the_thread_request() {
    let d = daemon();
    let mut o = d.options();
    o.developer_instructions = Some("note".into());
    assert_eq!(thread_params(&d, o).await["developerInstructions"], "note");
    let mut o = d.options();
    o.developer_instructions = Some("note".into());
    o.resume = Some(THREAD.into());
    assert_eq!(thread_params(&d, o).await["developerInstructions"], "note");
    let params = thread_params(&d, d.options()).await;
    assert!(params.get("developerInstructions").is_none());
}

#[tokio::test]
async fn config_overrides_go_with_the_thread_request() {
    let d = daemon();
    let mut o = d.options();
    o.config = Some(json!({"tools.update_plan.enabled": true}));
    assert_eq!(
        thread_params(&d, o).await["config"],
        json!({"tools.update_plan.enabled": true})
    );
    let params = thread_params(&d, d.options()).await;
    assert!(params.get("config").is_none());
}

#[tokio::test]
async fn daemon_transport_starts_a_thread_and_streams_notifications() {
    let d = daemon();
    let (client, mut events, mut peer) = d.connect(d.options()).await;
    assert_eq!(client.thread_id(), THREAD);
    let (sent, ()) = tokio::join!(client.send_text("hello 世界".into()), async {
        let start = peer.recv().await;
        assert_eq!(start["method"], "turn/start");
        assert_eq!(start["params"]["threadId"], THREAD);
        assert_eq!(start["params"]["input"][0]["text"], "hello 世界");
        peer.reply(
            &start,
            json!({"turn": {"id": "turn-1", "status": "inProgress"}}),
        )
        .await;
        // Every daemon connection hears about every thread; only this one reaches the client.
        let other = json!({"threadId": "other", "status": {"type": "active", "activeFlags": []}});
        peer.send(notice("thread/status/changed", other)).await;
        peer.send(notice("turn/started", turn("turn-1", "inProgress")))
            .await;
        let delta =
            json!({"threadId": THREAD, "turnId": "turn-1", "itemId": "item-1", "delta": "hi"});
        peer.send(notice("item/agentMessage/delta", delta)).await;
        peer.send(notice("turn/completed", turn("turn-1", "completed")))
            .await;
    });
    sent.unwrap();
    let mut methods = vec![];
    while methods.last().is_none_or(|m| m != "turn/completed") {
        match next(&mut events).await {
            Event::Message(v) => methods.push(v["method"].as_str().unwrap().to_owned()),
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(
        methods,
        ["turn/started", "item/agentMessage/delta", "turn/completed"]
    );
    // The daemon ending the connection closes the client without a fault.
    peer.0.close(None).await.unwrap();
    assert_eq!(closed(&mut events).await, ENDED);
    assert_eq!(client.wait_closed().await, Ok(ENDED));
}

#[tokio::test]
async fn scoped_approval_round_trip_rejects_unoffered_rules_without_consuming_request() {
    let d = daemon();
    let (client, mut events, mut peer) = d.connect(d.options()).await;
    for (index, decision, expected) in [
        (
            0,
            ApprovalDecision::AcceptForSession,
            json!("acceptForSession"),
        ),
        (
            1,
            ApprovalDecision::AcceptWithExecpolicyAmendment {
                execpolicy_amendment: vec!["cargo".into(), "test".into()],
            },
            json!({"acceptWithExecpolicyAmendment":{"execpolicy_amendment":["cargo","test"]}}),
        ),
        (
            2,
            ApprovalDecision::ApplyNetworkPolicyAmendment {
                network_policy_amendment: json!({"host":"example.com","action":"allow"}),
            },
            json!({"applyNetworkPolicyAmendment":{"network_policy_amendment":{"host":"example.com","action":"allow"}}}),
        ),
    ] {
        let mut prompt = approval(json!(index), "t-1", json!(["accept", expected, "cancel"]));
        if index == 2 {
            prompt["params"]
                .as_object_mut()
                .unwrap()
                .remove("availableDecisions");
            prompt["params"]["proposedNetworkPolicyAmendments"] =
                json!([{"host":"example.com","action":"allow"}]);
        }
        peer.send(prompt).await;
        if index == 0 {
            followed(&mut events).await;
        }
        let token = approval_token(&mut events).await;
        assert_eq!(
            client
                .resolve_approval(
                    token.clone(),
                    ApprovalDecision::AcceptWithExecpolicyAmendment {
                        execpolicy_amendment: vec!["sh".into()]
                    }
                )
                .await,
            Err(SdkError::ControlRejected)
        );
        client
            .resolve_approval(token.clone(), decision)
            .await
            .unwrap();
        assert_eq!(
            peer.recv().await,
            json!({"id":index,"result":{"decision":expected}})
        );
        assert_eq!(
            client
                .resolve_approval(token, ApprovalDecision::Accept)
                .await,
            Err(SdkError::StaleApproval)
        );
    }
}

#[tokio::test]
async fn turns_started_by_another_client_are_followed() {
    let d = daemon();
    let (client, mut events, mut peer) = d.connect(d.options()).await;
    // The terminal starts a turn and asks for an approval.
    peer.send(notice(
        "turn/started",
        turn_at("tui-1", "inProgress", 1_761_350_400),
    ))
    .await;
    let decisions = json!(["accept", {"acceptWithExecpolicyAmendment": {"execpolicy_amendment": ["ls"]}}, "cancel"]);
    peer.send(approval(json!("tui-approval"), "tui-1", decisions))
        .await;
    // Said before the turn's own notifications, so the caller knows whose turn it is.
    assert_eq!(
        followed(&mut events).await,
        ("tui-1".into(), Some(1_761_350_400))
    );
    assert_eq!(
        message(&mut events, "turn/started").await["params"]["turn"]["id"],
        "tui-1"
    );
    let token = approval_token(&mut events).await;
    assert_eq!(client.send_text("mine".into()).await, Err(SdkError::Busy));
    peer.send(notice("turn/completed", turn("tui-1", "completed")))
        .await;
    match next(&mut events).await {
        Event::ApprovalCancelled { token: cancelled } => assert_eq!(cancelled, token),
        other => panic!("unexpected {other:?}"),
    }
    message(&mut events, "turn/completed").await;
    // Still connected, and meerkat can start the next turn itself.
    let (sent, ()) = tokio::join!(client.send_text("mine".into()), async {
        let start = peer.recv().await;
        assert_eq!(start["method"], "turn/start");
        peer.reply(
            &start,
            json!({"turn": {"id": "turn-2", "status": "inProgress"}}),
        )
        .await;
        peer.send(notice("turn/started", turn("turn-2", "inProgress")))
            .await;
    });
    sent.unwrap();
    // Its own turn is not followed: its notifications come as they are.
    match next(&mut events).await {
        Event::Message(v) => assert_eq!(v["method"], "turn/started"),
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn approval_before_turn_started_follows_without_a_start_time() {
    let d = daemon();
    let (_client, mut events, mut peer) = d.connect(d.options()).await;
    // The approval is the first this client hears of the turn: nothing says when it started.
    peer.send(approval(json!(7), "tui-2", json!(["accept", "decline"])))
        .await;
    assert_eq!(followed(&mut events).await, ("tui-2".into(), None));
}

#[tokio::test]
async fn resuming_a_thread_mid_turn_follows_the_running_turn() {
    let d = daemon();
    let mut o = d.options();
    o.resume = Some(THREAD.into());
    let running = json!({
        "id": THREAD,
        "status": {"type": "active", "activeFlags": []},
        "turns": [
            {"id": "tui-0", "status": "completed", "startedAt": 1_761_349_000},
            {"id": "tui-1", "status": "inProgress", "startedAt": 1_761_350_000},
        ],
    });
    let (client, mut events, mut peer) = d.join(o.clone(), running).await;
    // No notification starts the turn it joins in: the session says it follows it.
    assert_eq!(
        followed(&mut events).await,
        ("tui-1".into(), Some(1_761_350_000))
    );
    assert_eq!(client.send_text("mine".into()).await, Err(SdkError::Busy));
    // Stopping from meerkat reaches the terminal's turn.
    let (interrupted, ()) = tokio::join!(client.interrupt(), async {
        let request = peer.recv().await;
        assert_eq!(request["method"], "turn/interrupt");
        assert_eq!(request["params"]["turnId"], "tui-1");
        peer.reply(&request, json!({})).await;
        peer.send(notice("turn/completed", turn("tui-1", "interrupted")))
            .await;
    });
    interrupted.unwrap();
    message(&mut events, "turn/completed").await;
    let (sent, ()) = tokio::join!(client.send_text("mine".into()), async {
        let start = peer.recv().await;
        assert_eq!(start["method"], "turn/start");
        peer.reply(
            &start,
            json!({"turn": {"id": "turn-2", "status": "inProgress"}}),
        )
        .await;
    });
    sent.unwrap();
    // Active without an in-progress turn to follow still joins, idle.
    let odd = json!({"id": THREAD, "status": {"type": "active", "activeFlags": []}});
    let (client, _events, mut peer) = d.join(o, odd).await;
    let (sent, ()) = tokio::join!(client.send_text("mine".into()), async {
        let start = peer.recv().await;
        assert_eq!(start["method"], "turn/start");
        peer.reply(
            &start,
            json!({"turn": {"id": "turn-3", "status": "inProgress"}}),
        )
        .await;
    });
    sent.unwrap();
}

#[tokio::test]
async fn unsupported_server_requests_get_no_reply_on_the_daemon() {
    let d = daemon();
    let (client, mut events, mut peer) = d.connect(d.options()).await;
    peer.send(notice("turn/started", turn("tui-1", "inProgress")))
        .await;
    let ask = json!({"threadId": THREAD, "turnId": "tui-1", "itemId": "item-1", "questions": []});
    peer.send(json!({"id": "ask-1", "method": "item/tool/call", "params": ask}))
        .await;
    // An approval meerkat could only grant is left to the terminal as well.
    peer.send(approval(json!("grant-1"), "tui-1", json!(["accept"])))
        .await;
    peer.send(notice("future/event", json!({"threadId": THREAD})))
        .await;
    assert_eq!(followed(&mut events).await, ("tui-1".into(), None));
    loop {
        match next(&mut events).await {
            Event::Message(v) if v["method"] == "future/event" => break,
            Event::Message(_) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
    peer.silent(Duration::from_secs(1)).await;
    quiet(&mut events).await;
    // The connection is intact: stopping the terminal's turn from meerkat still works.
    let (interrupted, ()) = tokio::join!(client.interrupt(), async {
        let request = peer.recv().await;
        assert_eq!(request["method"], "turn/interrupt");
        assert_eq!(request["params"]["turnId"], "tui-1");
        peer.reply(&request, json!({})).await;
    });
    interrupted.unwrap();
}

#[tokio::test]
async fn daemon_approvals_wait_without_a_deadline_and_resolve_elsewhere() {
    let d = daemon();
    let mut o = d.options();
    o.limits.approval_timeout = Duration::from_millis(100);
    let (client, mut events, mut peer) = d.connect(o).await;
    let (sent, ()) = tokio::join!(client.send_text("task".into()), async {
        let start = peer.recv().await;
        peer.reply(
            &start,
            json!({"turn": {"id": "turn-1", "status": "inProgress"}}),
        )
        .await;
        let decisions = json!(["accept", "decline", "cancel"]);
        peer.send(approval(json!(7), "turn-1", decisions)).await;
    });
    sent.unwrap();
    let first = approval_token(&mut events).await;
    // The deadline never answers on the user's behalf; someone may be deciding in the terminal.
    peer.silent(Duration::from_millis(300)).await;
    quiet(&mut events).await;
    // The terminal answered it.
    peer.send(notice(
        "serverRequest/resolved",
        json!({"threadId": THREAD, "requestId": 7}),
    ))
    .await;
    match next(&mut events).await {
        Event::ApprovalCancelled { token } => assert_eq!(token, first),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(
        client
            .resolve_approval(first, ApprovalDecision::Accept)
            .await,
        Err(SdkError::StaleApproval)
    );
    // A later approval stays answerable long after approval_timeout.
    peer.send(approval(json!(8), "turn-1", json!(["accept", "decline"])))
        .await;
    let second = approval_token(&mut events).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    client
        .resolve_approval(second, ApprovalDecision::Accept)
        .await
        .unwrap();
    assert_eq!(
        peer.recv().await,
        json!({"id": 8, "result": {"decision": "accept"}})
    );
}

#[tokio::test]
async fn close_unsubscribes_and_keeps_the_connection_peer_alive() {
    let d = daemon();
    let (client, mut events, mut peer) = d.connect(d.options()).await;
    let (exit, ()) = tokio::join!(client.close(), async {
        let request = peer.recv().await;
        assert_eq!(request["method"], "thread/unsubscribe");
        assert_eq!(request["params"]["threadId"], THREAD);
        peer.reply(&request, json!({"status": "unsubscribed"}))
            .await;
        peer.hung_up().await;
    });
    assert_eq!(exit, Ok(ENDED));
    assert_eq!(closed(&mut events).await, ENDED);
    // The daemon is untouched: its socket stays and it accepts the next client.
    assert!(d.socket.exists());
    let (client, _events, mut peer) = d.connect(d.options()).await;
    // A daemon that never answers the unsubscribe holds close up for at most about a second.
    let started = Instant::now();
    let (exit, ()) = tokio::join!(client.close(), async {
        assert_eq!(peer.recv().await["method"], "thread/unsubscribe");
    });
    assert_eq!(exit, Ok(ENDED));
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[tokio::test]
async fn close_interrupts_only_the_turn_this_client_started() {
    let d = daemon();
    let mine = async |client: &Client, peer: &mut Peer, id: &str| {
        let (sent, ()) = tokio::join!(client.send_text("mine".into()), async {
            let start = peer.recv().await;
            assert_eq!(start["method"], "turn/start");
            peer.reply(&start, json!({"turn": {"id": id, "status": "inProgress"}}))
                .await;
            peer.send(notice("turn/started", turn(id, "inProgress")))
                .await;
        });
        sent.unwrap();
    };
    // The client's own turn still runs: closing stops it, as ending a stdio child does.
    let (client, mut events, mut peer) = d.connect(d.options()).await;
    mine(&client, &mut peer, "turn-1").await;
    message(&mut events, "turn/started").await;
    let (exit, ()) = tokio::join!(client.close(), async {
        let interrupt = peer.recv().await;
        assert_eq!(interrupt["method"], "turn/interrupt");
        assert_eq!(
            interrupt["params"],
            json!({"threadId": THREAD, "turnId": "turn-1"})
        );
        peer.reply(&interrupt, json!({})).await;
        let unsubscribe = peer.recv().await;
        assert_eq!(unsubscribe["method"], "thread/unsubscribe");
        peer.reply(&unsubscribe, json!({"status": "unsubscribed"}))
            .await;
        peer.hung_up().await;
    });
    assert_eq!(exit, Ok(ENDED));

    // A turn the terminal started after the client's own ended runs on, and its approval
    // stays unanswered: closing only leaves the thread.
    let (client, mut events, mut peer) = d.connect(d.options()).await;
    mine(&client, &mut peer, "turn-2").await;
    peer.send(notice("turn/completed", turn("turn-2", "completed")))
        .await;
    message(&mut events, "turn/completed").await;
    peer.send(notice("turn/started", turn("tui-1", "inProgress")))
        .await;
    peer.send(approval(
        json!("tui-approval"),
        "tui-1",
        json!(["accept", "decline", "cancel"]),
    ))
    .await;
    assert_eq!(followed(&mut events).await, ("tui-1".into(), None));
    approval_token(&mut events).await;
    let (exit, ()) = tokio::join!(client.close(), async {
        let unsubscribe = peer.recv().await;
        assert_eq!(unsubscribe["method"], "thread/unsubscribe");
        peer.reply(&unsubscribe, json!({"status": "unsubscribed"}))
            .await;
        // Nothing more: no interrupt, no answer to the approval.
        peer.hung_up().await;
    });
    assert_eq!(exit, Ok(ENDED));
}

fn limits() -> Limits {
    Limits {
        init_timeout: Duration::from_secs(2),
        control_timeout: Duration::from_secs(2),
        close_grace: Duration::from_millis(50),
        ..Limits::default()
    }
}
fn wire_thread(id: &str, status: Value) -> Value {
    json!({"id": id, "cwd": format!("/work/{id}"), "path": format!("/rollouts/{id}.jsonl"),
        "preview": format!("hi {id}"), "ephemeral": false, "parentThreadId": null,
        "status": status, "turns": []})
}
fn idle() -> Value {
    json!({"type": "idle"})
}
fn active(flags: Value) -> Value {
    json!({"type": "active", "activeFlags": flags})
}
fn thread(id: &str, status: ThreadStatus) -> DaemonThread {
    DaemonThread {
        originator: None,
        id: id.into(),
        cwd: format!("/work/{id}"),
        path: Some(PathBuf::from(format!("/rollouts/{id}.jsonl"))),
        preview: format!("hi {id}"),
        status,
    }
}
async fn monitor_event(events: &mut MonitorEvents) -> MonitorEvent {
    timeout(Duration::from_secs(3), events.recv())
        .await
        .expect("no event")
        .expect("monitor ended")
}
/// Answers the monitor's handshake and `thread/loaded/list`, then serves `thread/read`
/// from `threads` (an id missing from it is rejected). `during` is sent before the first read
/// is answered. Returns the monitor and the peer once the snapshot requests are done.
async fn start_monitor(
    d: &Daemon,
    ids: &[&str],
    threads: &[Value],
    during: Vec<Value>,
) -> (MonitorEvents, Peer) {
    let (events, peer) = tokio::join!(monitor(&d.socket, limits()), async {
        let mut peer = d.accept().await;
        let init = peer.recv().await;
        assert_eq!(init["method"], "initialize");
        assert_eq!(init["params"]["capabilities"]["experimentalApi"], true);
        peer.reply(&init, json!({"userAgent": "fake-daemon"})).await;
        assert_eq!(peer.recv().await["method"], "initialized");
        // The list is paged: the cursor must be followed.
        let list = peer.recv().await;
        assert_eq!(list["method"], "thread/loaded/list");
        assert!(list["params"].get("cursor").is_none_or(Value::is_null));
        let (first, rest) = ids.split_at(ids.len().min(1));
        peer.reply(&list, json!({"data": first, "nextCursor": "page-2"}))
            .await;
        let list = peer.recv().await;
        assert_eq!(list["method"], "thread/loaded/list");
        assert_eq!(list["params"]["cursor"], "page-2");
        peer.reply(&list, json!({"data": rest, "nextCursor": null}))
            .await;
        let mut during = Some(during);
        for _ in ids {
            let read = peer.recv().await;
            assert_eq!(read["method"], "thread/read");
            assert!(
                read["params"]
                    .get("includeTurns")
                    .is_none_or(|v| v == false)
            );
            for frame in during.take().into_iter().flatten() {
                peer.send(frame).await;
            }
            let id = read["params"]["threadId"].as_str().unwrap();
            match threads.iter().find(|t| t["id"] == id) {
                Some(t) => peer.reply(&read, json!({"thread": t})).await,
                None => {
                    peer.send(
                        json!({"id": read["id"], "error": {"code": -32600, "message": "gone"}}),
                    )
                    .await
                }
            }
        }
        peer
    });
    (events.unwrap(), peer)
}

#[tokio::test]
async fn monitor_snapshots_loaded_threads_without_helpers() {
    let d = daemon();
    let mut ephemeral = wire_thread("ephemeral", idle());
    ephemeral["ephemeral"] = json!(true);
    let mut helper = wire_thread("helper", idle());
    helper["parentThreadId"] = json!("a");
    let both = active(json!(["waitingOnApproval", "waitingOnUserInput"]));
    let threads = [
        wire_thread("a", idle()),
        wire_thread("b", both),
        ephemeral,
        helper,
        wire_thread("c", active(json!([]))),
        wire_thread("d", json!({"type": "systemError"})),
    ];
    // "gone" fails to read and is dropped without failing the monitor.
    let ids = ["a", "b", "ephemeral", "helper", "gone", "c", "d"];
    let (mut events, mut peer) = start_monitor(&d, &ids, &threads, vec![]).await;
    let MonitorEvent::Snapshot(snapshot) = monitor_event(&mut events).await else {
        panic!("expected a snapshot");
    };
    assert_eq!(
        snapshot,
        [
            thread("a", ThreadStatus::Idle),
            thread(
                "b",
                ThreadStatus::Active {
                    approval: true,
                    input: true
                }
            ),
            thread(
                "c",
                ThreadStatus::Active {
                    approval: false,
                    input: false
                }
            ),
            thread("d", ThreadStatus::SystemError),
        ]
    );
    // Read-only: nothing else is ever written.
    peer.silent(Duration::from_millis(50)).await;
}

#[tokio::test]
async fn monitor_reports_status_start_and_close() {
    let d = daemon();
    let threads = [wire_thread("a", idle()), wire_thread("b", idle())];
    // A status change that arrives while the snapshot is still being read is kept, in order.
    let early = notice(
        "thread/status/changed",
        json!({"threadId": "a", "status": active(json!([]))}),
    );
    let (mut events, mut peer) = start_monitor(&d, &["a", "b"], &threads, vec![early]).await;
    let MonitorEvent::Snapshot(snapshot) = monitor_event(&mut events).await else {
        panic!("expected a snapshot");
    };
    assert_eq!(snapshot.len(), 2);
    assert_eq!(
        monitor_event(&mut events).await,
        MonitorEvent::Status {
            id: "a".into(),
            status: ThreadStatus::Active {
                approval: false,
                input: false
            }
        }
    );
    peer.send(notice(
        "thread/started",
        json!({"thread": wire_thread("e", idle())}),
    ))
    .await;
    // Not listed: a sub-agent, an ephemeral thread, and notifications we do not track.
    let mut helper = wire_thread("h", idle());
    helper["parentThreadId"] = json!("a");
    peer.send(notice("thread/started", json!({"thread": helper})))
        .await;
    let mut temp = wire_thread("t", idle());
    temp["ephemeral"] = json!(true);
    peer.send(notice("thread/started", json!({"thread": temp})))
        .await;
    peer.send(notice("turn/started", turn("turn-1", "inProgress")))
        .await;
    let waiting = active(json!(["waitingOnApproval"]));
    peer.send(notice(
        "thread/status/changed",
        json!({"threadId": "b", "status": waiting}),
    ))
    .await;
    peer.send(notice("thread/closed", json!({"threadId": "a"})))
        .await;
    assert_eq!(
        monitor_event(&mut events).await,
        MonitorEvent::Started(thread("e", ThreadStatus::Idle))
    );
    assert_eq!(
        monitor_event(&mut events).await,
        MonitorEvent::Status {
            id: "b".into(),
            status: ThreadStatus::Active {
                approval: true,
                input: false
            }
        }
    );
    assert_eq!(
        monitor_event(&mut events).await,
        MonitorEvent::Closed("a".into())
    );
    // Server requests are not ours to answer.
    peer.send(approval(json!("x"), "turn-1", json!(["accept", "cancel"])))
        .await;
    peer.silent(Duration::from_millis(50)).await;
}

#[tokio::test]
async fn monitor_reads_a_thread_first_heard_of_by_its_status() {
    let d = daemon();
    let mut ephemeral = wire_thread("ephemeral", idle());
    ephemeral["ephemeral"] = json!(true);
    let threads = [wire_thread("a", idle()), ephemeral];
    let (mut events, mut peer) = start_monitor(&d, &["a", "ephemeral"], &threads, vec![]).await;
    assert_eq!(
        monitor_event(&mut events).await,
        MonitorEvent::Snapshot(vec![thread("a", ThreadStatus::Idle)])
    );
    let changed = |id: &str, status: Value| {
        notice(
            "thread/status/changed",
            json!({"threadId": id, "status": status}),
        )
    };
    // Another client resumed "r" from its rollout: the daemon announces no start, only
    // that its status changed.
    peer.send(changed("r", idle())).await;
    assert_eq!(
        monitor_event(&mut events).await,
        MonitorEvent::Status {
            id: "r".into(),
            status: ThreadStatus::Idle
        }
    );
    let read = peer.recv().await;
    assert_eq!(read["method"], "thread/read");
    assert_eq!(read["params"]["threadId"], "r");
    assert!(
        read["params"]
            .get("includeTurns")
            .is_none_or(|v| v == false)
    );
    peer.reply(&read, json!({"thread": wire_thread("r", idle())}))
        .await;
    assert_eq!(
        monitor_event(&mut events).await,
        MonitorEvent::Started(thread("r", ThreadStatus::Idle))
    );
    // Known threads, helpers among them, are not read again; nor is one not loaded.
    peer.send(changed("r", active(json!([])))).await;
    peer.send(changed("a", active(json!([])))).await;
    peer.send(changed("ephemeral", active(json!([])))).await;
    let mut helper = wire_thread("h", idle());
    helper["parentThreadId"] = json!("a");
    peer.send(notice("thread/started", json!({"thread": helper})))
        .await;
    peer.send(changed("h", active(json!([])))).await;
    peer.send(changed("unloaded", json!({"type": "notLoaded"})))
        .await;
    let busy = ThreadStatus::Active {
        approval: false,
        input: false,
    };
    for id in ["r", "a", "ephemeral", "h"] {
        assert_eq!(
            monitor_event(&mut events).await,
            MonitorEvent::Status {
                id: id.into(),
                status: busy
            }
        );
    }
    assert_eq!(
        monitor_event(&mut events).await,
        MonitorEvent::Status {
            id: "unloaded".into(),
            status: ThreadStatus::NotLoaded
        }
    );
    peer.silent(Duration::from_millis(50)).await;
    // Closed, then resumed again: read again. A read that fails, or finds the thread
    // unloaded again by then, reports nothing.
    peer.send(notice("thread/closed", json!({"threadId": "r"})))
        .await;
    peer.send(changed("r", idle())).await;
    peer.send(changed("gone", idle())).await;
    assert_eq!(
        monitor_event(&mut events).await,
        MonitorEvent::Closed("r".into())
    );
    for id in ["r", "gone"] {
        assert_eq!(
            monitor_event(&mut events).await,
            MonitorEvent::Status {
                id: id.into(),
                status: ThreadStatus::Idle
            }
        );
    }
    let read_r = peer.recv().await;
    assert_eq!(read_r["params"]["threadId"], "r");
    let read_gone = peer.recv().await;
    assert_eq!(read_gone["params"]["threadId"], "gone");
    peer.send(json!({"id": read_gone["id"], "error": {"code": -32600, "message": "gone"}}))
        .await;
    peer.reply(
        &read_r,
        json!({"thread": wire_thread("r", json!({"type": "notLoaded"}))}),
    )
    .await;
    // Only what comes after shows up.
    peer.send(notice("thread/closed", json!({"threadId": "a"})))
        .await;
    assert_eq!(
        monitor_event(&mut events).await,
        MonitorEvent::Closed("a".into())
    );
    peer.silent(Duration::from_millis(50)).await;
}

#[tokio::test]
async fn monitor_ends_when_the_daemon_goes_away() {
    let d = daemon();
    let (mut events, mut peer) = start_monitor(&d, &[], &[], vec![]).await;
    assert_eq!(
        monitor_event(&mut events).await,
        MonitorEvent::Snapshot(vec![])
    );
    peer.0.close(None).await.unwrap();
    assert_eq!(
        timeout(Duration::from_secs(3), events.recv())
            .await
            .expect("monitor kept waiting"),
        None
    );
}

fn question(id: Value, thread: &str, turn: &str) -> Value {
    json!({"id": id, "method": "item/tool/requestUserInput", "params": {
        "threadId": thread, "turnId": turn, "itemId": "call_1",
        "questions": [{"id": "preferred_color", "header": "Color",
            "question": "Which color do you prefer?", "isOther": true, "isSecret": false,
            "options": [{"label": "Red", "description": "Choose Red."},
                        {"label": "Blue", "description": "Choose Blue."}]}],
        "isBlocking": true, "autoResolutionMs": null,
    }})
}

#[tokio::test]
async fn a_shared_thread_leaves_another_threads_question_alone() {
    let d = daemon();
    let (client, mut events, mut peer) = d.connect(d.options()).await;
    peer.send(notice("turn/started", turn("tui-1", "inProgress")))
        .await;
    peer.send(question(json!("other"), "some-other-thread", "tui-1"))
        .await;
    peer.send(question(json!("mine"), THREAD, "tui-1")).await;
    assert_eq!(followed(&mut events).await, ("tui-1".into(), None));
    // Only this thread's question is offered, and it waits without a deadline.
    let token = approval_token(&mut events).await;
    assert_eq!(
        token.request_id,
        codex_app_server::RequestId::String("mine".into())
    );
    quiet(&mut events).await;
    client
        .resolve_approval(
            token,
            ApprovalDecision::Answers(
                json!({"preferred_color": {"answers": ["Blue"]}})
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(
        peer.recv().await,
        json!({"id": "mine", "result": {"answers": {"preferred_color": {"answers": ["Blue"]}}}})
    );
    peer.silent(Duration::from_millis(300)).await;
}
