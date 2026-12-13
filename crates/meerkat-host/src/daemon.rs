//! Codex's shared app-server daemon: whether meerkat reaches it and which conversations
//! it has loaded, followed over a read-only monitor connection. The daemon is never
//! started, stopped or restarted here.
use super::live::{self, LiveWatcher};
use codex_app_server::{DaemonThread, Limits, MonitorEvent, MonitorEvents, monitor};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::pin::{Pin, pin};
use std::task::Poll;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;

const CONTROL_DIR: &str = "app-server-control";
/// How often a socket that cannot be connected to is tried again.
const RETRY: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DaemonSnapshot {
    pub connected: bool,
    /// Sorted by id. Only threads whose rollout file exists: one without a turn has none
    /// yet, and no other client can join it.
    pub threads: Vec<DaemonThread>,
}

/// The daemon's control socket under `codex_root` (`CODEX_HOME`).
pub fn control_socket(codex_root: &Path) -> PathBuf {
    codex_root.join(CONTROL_DIR).join("app-server-control.sock")
}

#[derive(Clone, Copy, Debug)]
struct Timing {
    /// How often a socket that cannot be connected to is tried again.
    retry: Duration,
    /// How often a missing `CODEX_HOME` is looked for: nothing above it is watched.
    root_check: Duration,
    /// How long the control directory must stay quiet after a change before the socket
    /// is looked for.
    debounce: Duration,
}

const TIMING: Timing = Timing {
    retry: RETRY,
    root_check: live::ROOT_CHECK,
    debounce: live::DEBOUNCE,
};

/// Follows the daemon of `codex_root` (`CODEX_HOME`) from a background thread and calls
/// `on_change` with each snapshot that differs from the last: the first connection is
/// reported, threads or not, and a lost one as [`DaemonSnapshot::default`]. While
/// disconnected, the control directory is watched (nothing above `codex_root`), and a
/// socket that is there is tried again every 30 s; without one nothing is tried. On
/// Windows the daemon's socket is AF_UNIX too (not verified there yet); elsewhere it cannot
/// be reached, and nothing starts.
pub fn watch_daemon(
    codex_root: PathBuf,
    on_change: impl Fn(DaemonSnapshot) + Send + 'static,
) -> Result<LiveWatcher, String> {
    watch_daemon_timed(codex_root, TIMING, on_change)
}

/// [`watch_daemon`] with its intervals.
fn watch_daemon_timed(
    codex_root: PathBuf,
    timing: Timing,
    on_change: impl Fn(DaemonSnapshot) + Send + 'static,
) -> Result<LiveWatcher, String> {
    if cfg!(not(any(unix, windows))) {
        return Err("The Codex daemon is reached over a Unix socket.".into());
    }
    let (tx, changes) = mpsc::unbounded_channel();
    let watcher = notify::recommended_watcher(move |_: notify::Result<notify::Event>| {
        let _ = tx.send(());
    })
    .map_err(|err| err.to_string())?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| err.to_string())?;
    let follower = Follower {
        socket: control_socket(&codex_root),
        root: codex_root,
        timing,
        watcher,
        watched: BTreeSet::new(),
        changes,
        last: DaemonSnapshot::default(),
        on_change,
    };
    let (stop, stopped) = oneshot::channel();
    std::thread::Builder::new()
        .name("meerkat-daemon-watch".into())
        .spawn(move || runtime.block_on(follower.run(stopped)))
        .map_err(|err| err.to_string())?;
    Ok(LiveWatcher::new(move || {
        let _ = stop.send(());
    }))
}

/// The background thread's state.
struct Follower<F> {
    root: PathBuf,
    socket: PathBuf,
    timing: Timing,
    watcher: notify::RecommendedWatcher,
    watched: BTreeSet<PathBuf>,
    /// One message per event of `watcher`.
    changes: mpsc::UnboundedReceiver<()>,
    last: DaemonSnapshot,
    on_change: F,
}

impl<F: Fn(DaemonSnapshot)> Follower<F> {
    /// Runs until `stop` fires: the watcher was dropped.
    async fn run(mut self, mut stop: oneshot::Receiver<()>) {
        let control = self.root.join(CONTROL_DIR);
        // Whether to look for the socket before waiting for a change: not right after a
        // connection ended, while the daemon may still be going away.
        let mut look = true;
        loop {
            // Disconnected. The watch goes in before the socket is looked for, so nothing
            // slips in between; what it saw before then is stale.
            live::arm(&control, &self.root, &mut self.watcher, &mut self.watched);
            while self.changes.try_recv().is_ok() {}
            // A connection that ended is reported once the directory is watched again.
            self.report(DaemonSnapshot::default());
            if look && self.socket.exists() {
                let Some(connected) = unless(&mut stop, connect(&self.socket)).await else {
                    return;
                };
                if let Some(mut events) = connected {
                    log::info!("Connected to the Codex daemon");
                    // Nothing in the directory matters until the connection ends.
                    live::sync_watches(&mut self.watcher, &mut self.watched, &BTreeSet::new());
                    if !self.follow(&mut events, &mut stop).await {
                        return;
                    }
                    log::info!("The Codex daemon connection ended");
                    look = false;
                    continue;
                }
            }
            // A socket whose daemon is gone, or a link to one, may come back without the
            // directory changing. (A new daemon shows through its link: macOS reports no
            // event for a socket bound in place, and Codex binds its socket elsewhere.)
            let poll = [
                self.watched.is_empty().then_some(self.timing.root_check),
                self.socket
                    .symlink_metadata()
                    .is_ok()
                    .then_some(self.timing.retry),
            ]
            .into_iter()
            .flatten()
            .min();
            let changed = settle(&mut self.changes, poll, self.timing.debounce);
            if unless(&mut stop, changed).await.is_none() {
                return;
            }
            look = true;
        }
    }

    /// Applies the monitor's events until the connection ends (`true`) or `stop` fires
    /// (`false`), reporting what they change.
    async fn follow(
        &mut self,
        events: &mut MonitorEvents,
        stop: &mut oneshot::Receiver<()>,
    ) -> bool {
        let mut threads = BTreeMap::new();
        loop {
            let Some(event) = unless(stop, events.recv()).await else {
                return false;
            };
            let Some(event) = event else {
                return true;
            };
            apply(&mut threads, event);
            // What has already arrived goes into the same report: the snapshot comes with
            // the changes that arrived while it was read.
            while let Some(next) = ready(events.recv()).await {
                let Some(next) = next else {
                    return true;
                };
                apply(&mut threads, next);
            }
            self.report(DaemonSnapshot {
                connected: true,
                threads: listed(&threads),
            });
        }
    }

    fn report(&mut self, snapshot: DaemonSnapshot) {
        if snapshot != self.last {
            self.last = snapshot.clone();
            (self.on_change)(snapshot);
        }
    }
}

/// A monitor on `socket`, or `None` when the daemon cannot be reached there.
async fn connect(socket: &Path) -> Option<MonitorEvents> {
    #[cfg(test)]
    tests::attempted(socket);
    monitor(socket, Limits::default())
        .await
        .inspect_err(|err| log::debug!("Cannot reach the Codex daemon: {err}"))
        .ok()
}

/// Status changes come for helper threads the monitor leaves out too, and those that
/// arrived while the snapshot was read come again after it: a status only updates a
/// thread already held, and applying one twice changes nothing.
fn apply(threads: &mut BTreeMap<String, DaemonThread>, event: MonitorEvent) {
    match event {
        MonitorEvent::Snapshot(loaded) => {
            *threads = loaded
                .into_iter()
                .map(|thread| (thread.id.clone(), thread))
                .collect();
        }
        MonitorEvent::Started(thread) => {
            threads.insert(thread.id.clone(), thread);
        }
        MonitorEvent::Status { id, status } => {
            if let Some(thread) = threads.get_mut(&id) {
                thread.status = status;
            }
        }
        MonitorEvent::Closed(id) => {
            threads.remove(&id);
        }
    }
}

/// The threads whose rollout file exists now, by id.
fn listed(threads: &BTreeMap<String, DaemonThread>) -> Vec<DaemonThread> {
    threads
        .values()
        .filter(|thread| thread.path.as_deref().is_some_and(Path::is_file))
        .cloned()
        .collect()
}

/// Waits for a change in the watched directory, then until it has been quiet for
/// `debounce` or changing for [`live::MAX_BURST`]; with a `poll`, at most that long for
/// the change.
async fn settle(
    changes: &mut mpsc::UnboundedReceiver<()>,
    poll: Option<Duration>,
    debounce: Duration,
) {
    let changed = match poll {
        Some(every) => timeout(every, changes.recv()).await.ok().flatten(),
        // The sender lives in the watcher, as long as the receiver.
        None => changes.recv().await,
    };
    if changed.is_none() {
        return;
    }
    let burst_end = Instant::now() + live::MAX_BURST;
    loop {
        let left = burst_end.saturating_duration_since(Instant::now());
        if !matches!(
            timeout(debounce.min(left), changes.recv()).await,
            Ok(Some(()))
        ) {
            return;
        }
    }
}

/// `work`'s output, or `None` once `stop` fires.
async fn unless<T>(stop: &mut oneshot::Receiver<()>, work: impl Future<Output = T>) -> Option<T> {
    let mut work = pin!(work);
    std::future::poll_fn(|cx| {
        if Pin::new(&mut *stop).poll(cx).is_ready() {
            return Poll::Ready(None);
        }
        work.as_mut().poll(cx).map(Some)
    })
    .await
}

/// `work`'s output if it is ready without waiting.
async fn ready<T>(work: impl Future<Output = T>) -> Option<T> {
    let mut work = pin!(work);
    std::future::poll_fn(|cx| match work.as_mut().poll(cx) {
        Poll::Ready(value) => Poll::Ready(Some(value)),
        Poll::Pending => Poll::Ready(None),
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// The sockets the watchers of these tests tried to connect to, once per attempt.
    static ATTEMPTS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

    pub(super) fn attempted(socket: &Path) {
        ATTEMPTS.lock().unwrap().push(socket.to_path_buf());
    }

    #[cfg(not(any(unix, windows)))]
    #[test]
    fn watch_daemon_does_not_start_off_unix() {
        assert!(watch_daemon(PathBuf::from("codex"), |_| {}).is_err());
    }

    /// The daemon is faked in-process: a WebSocket server on a Unix socket in a temporary
    /// `CODEX_HOME`, answering the monitor's requests as a script says.
    #[cfg(unix)]
    mod fake {
        use super::*;
        use codex_app_server::ThreadStatus;
        use futures_util::{SinkExt, StreamExt};
        use serde_json::{Value, json};
        use tokio::net::{UnixListener, UnixStream};
        use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
        use tokio::time::timeout;
        use tokio_tungstenite::{WebSocketStream, accept_async, tungstenite::Message};

        /// Retries and root checks are far off: after its first look, only a change in the
        /// control directory brings the watcher back to the socket.
        const TESTING: Timing = Timing {
            retry: Duration::from_secs(60),
            root_check: Duration::from_secs(60),
            debounce: Duration::from_millis(50),
        };

        fn attempts(socket: &Path) -> usize {
            let attempts = ATTEMPTS.lock().unwrap();
            attempts.iter().filter(|tried| *tried == socket).count()
        }

        /// A temporary directory short enough for a socket path: macOS caps one at 104
        /// bytes. Canonical, as FSEvents reports paths: `/tmp` links to `/private/tmp`.
        fn home() -> (tempfile::TempDir, PathBuf) {
            let dir = tempfile::Builder::new()
                .prefix("mk-")
                .tempdir_in("/tmp")
                .unwrap();
            let root = dir.path().canonicalize().unwrap();
            (dir, root)
        }

        /// Listens as Codex's daemon does: the socket is bound beside the control directory,
        /// and the control socket links to it. Only the link is seen: macOS (27) reports no
        /// FSEvents event for a socket bound in a watched directory.
        fn listen(socket: &Path) -> UnixListener {
            let control = socket.parent().unwrap();
            std::fs::create_dir_all(control).unwrap();
            let target = control.with_file_name("daemon.sock");
            // What the last daemon left behind.
            let _ = std::fs::remove_file(&target);
            let listener = UnixListener::bind(&target).unwrap();
            std::os::unix::fs::symlink(&target, socket).unwrap();
            listener
        }

        type Reports = UnboundedReceiver<DaemonSnapshot>;

        fn watch(root: &Path, timing: Timing) -> (LiveWatcher, Reports) {
            let (tx, rx) = unbounded_channel();
            let watcher = watch_daemon_timed(root.to_path_buf(), timing, move |snapshot| {
                let _ = tx.send(snapshot);
            })
            .unwrap();
            (watcher, rx)
        }

        async fn report(reports: &mut Reports) -> DaemonSnapshot {
            timeout(Duration::from_secs(3), reports.recv())
                .await
                .expect("nothing reported")
                .expect("the watcher ended")
        }

        async fn quiet(reports: &mut Reports, wait: Duration) {
            match timeout(wait, reports.recv()).await {
                Err(_) => {}
                Ok(Some(snapshot)) => panic!("reported {snapshot:?}"),
                Ok(None) => panic!("the watcher ended"),
            }
        }

        fn rollout(root: &Path, id: &str) -> PathBuf {
            root.join(format!("sessions/rollout-{id}.jsonl"))
        }

        fn touch(path: &Path) {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }

        /// A thread as the daemon describes it.
        fn wire(id: &str, status: Value, rollout: &Path) -> Value {
            json!({"id": id, "cwd": format!("/work/{id}"), "path": rollout,
                "preview": format!("hi {id}"), "ephemeral": false, "parentThreadId": null,
                "status": status, "turns": []})
        }

        fn thread(id: &str, status: ThreadStatus, rollout: &Path) -> DaemonThread {
            DaemonThread {
                originator: None,
                id: id.into(),
                cwd: format!("/work/{id}"),
                path: Some(rollout.to_path_buf()),
                preview: format!("hi {id}"),
                status,
            }
        }

        fn idle() -> Value {
            json!({"type": "idle"})
        }

        fn running() -> Value {
            json!({"type": "active", "activeFlags": []})
        }

        const RUNNING: ThreadStatus = ThreadStatus::Active {
            approval: false,
            input: false,
        };

        fn notice(method: &str, params: Value) -> Value {
            json!({"method": method, "params": params})
        }

        fn status(id: &str, status: Value) -> Value {
            notice(
                "thread/status/changed",
                json!({"threadId": id, "status": status}),
            )
        }

        struct Peer(WebSocketStream<UnixStream>);

        async fn accept(listener: &UnixListener) -> Peer {
            let (stream, _) = timeout(Duration::from_secs(3), listener.accept())
                .await
                .expect("the watcher did not connect")
                .unwrap();
            Peer(accept_async(stream).await.unwrap())
        }

        impl Peer {
            async fn recv(&mut self) -> Value {
                loop {
                    match timeout(Duration::from_secs(3), self.0.next())
                        .await
                        .expect("the watcher sent nothing")
                    {
                        Some(Ok(Message::Text(text))) => {
                            return serde_json::from_str(&text).unwrap();
                        }
                        Some(Ok(Message::Close(_))) | None => panic!("the watcher hung up"),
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

            /// Answers the monitor's handshake as a daemon with `threads` loaded; `during`
            /// arrives while the first of them is read.
            async fn serve(&mut self, threads: &[Value], during: &[Value]) {
                let init = self.recv().await;
                assert_eq!(init["method"], "initialize");
                self.reply(&init, json!({"userAgent": "fake-daemon"})).await;
                assert_eq!(self.recv().await["method"], "initialized");
                let list = self.recv().await;
                assert_eq!(list["method"], "thread/loaded/list");
                let ids: Vec<_> = threads.iter().map(|thread| thread["id"].clone()).collect();
                self.reply(&list, json!({"data": ids, "nextCursor": null}))
                    .await;
                for (i, thread) in threads.iter().enumerate() {
                    let read = self.recv().await;
                    assert_eq!(read["method"], "thread/read");
                    assert_eq!(read["params"]["threadId"], thread["id"]);
                    if i == 0 {
                        for frame in during {
                            self.send(frame.clone()).await;
                        }
                    }
                    self.reply(&read, json!({"thread": thread})).await;
                }
            }

            async fn hung_up(&mut self) {
                loop {
                    match timeout(Duration::from_secs(1), self.0.next())
                        .await
                        .expect("the watcher kept the connection")
                    {
                        Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                        Some(Ok(Message::Text(text))) => panic!("the watcher wrote {text}"),
                        Some(Ok(_)) => {}
                    }
                }
            }
        }

        #[tokio::test]
        async fn daemon_snapshot_follows_status_changes() {
            let (_dir, root) = home();
            let listener = listen(&control_socket(&root));
            let (a, b, c, r) = (
                rollout(&root, "a"),
                rollout(&root, "b"),
                rollout(&root, "c"),
                rollout(&root, "r"),
            );
            for path in [&a, &b, &c, &r] {
                touch(path);
            }
            let (watcher, mut reports) = watch(&root, TESTING);
            let mut peer = accept(&listener).await;
            let waiting = json!({"type": "active", "activeFlags": ["waitingOnApproval"]});
            // Arrives while the snapshot is read, which already holds it; replayed after it.
            let early = status("b", waiting.clone());
            let threads = [wire("b", waiting.clone(), &b), wire("a", idle(), &a)];
            peer.serve(&threads, &[early]).await;
            let approval = ThreadStatus::Active {
                approval: true,
                input: false,
            };
            assert_eq!(
                report(&mut reports).await,
                DaemonSnapshot {
                    connected: true,
                    threads: vec![
                        thread("a", ThreadStatus::Idle, &a),
                        thread("b", approval, &b)
                    ],
                }
            );

            // A helper thread's status adds nothing, once read; a repeated status changes
            // nothing.
            peer.send(status("helper", running())).await;
            let read = peer.recv().await;
            assert_eq!(read["params"]["threadId"], "helper");
            let mut helper = wire("helper", running(), &a);
            helper["parentThreadId"] = json!("a");
            peer.reply(&read, json!({"thread": helper})).await;
            peer.send(status("b", waiting)).await;
            peer.send(status("a", running())).await;
            assert_eq!(
                report(&mut reports).await.threads,
                [thread("a", RUNNING, &a), thread("b", approval, &b)]
            );
            peer.send(notice(
                "thread/started",
                json!({"thread": wire("c", idle(), &c)}),
            ))
            .await;
            assert_eq!(
                report(&mut reports).await.threads,
                [
                    thread("a", RUNNING, &a),
                    thread("b", approval, &b),
                    thread("c", ThreadStatus::Idle, &c)
                ]
            );
            // Resumed from its rollout by another client, "r" is announced by its status
            // alone, and listed once read.
            peer.send(status("r", idle())).await;
            let read = peer.recv().await;
            assert_eq!(read["method"], "thread/read");
            assert_eq!(read["params"]["threadId"], "r");
            peer.reply(&read, json!({"thread": wire("r", idle(), &r)}))
                .await;
            assert_eq!(
                report(&mut reports).await.threads,
                [
                    thread("a", RUNNING, &a),
                    thread("b", approval, &b),
                    thread("c", ThreadStatus::Idle, &c),
                    thread("r", ThreadStatus::Idle, &r)
                ]
            );
            peer.send(notice("thread/closed", json!({"threadId": "helper"})))
                .await;
            peer.send(notice("thread/closed", json!({"threadId": "b"})))
                .await;
            assert_eq!(
                report(&mut reports).await.threads,
                [
                    thread("a", RUNNING, &a),
                    thread("c", ThreadStatus::Idle, &c),
                    thread("r", ThreadStatus::Idle, &r)
                ]
            );
            quiet(&mut reports, Duration::from_millis(200)).await;

            // Dropped while it waits for the daemon, the watcher hangs up.
            drop(watcher);
            peer.hung_up().await;
        }

        #[tokio::test]
        async fn disconnect_reports_empty_and_reconnects_when_the_socket_returns() {
            let (_dir, root) = home();
            let socket = control_socket(&root);
            let listener = listen(&socket);
            let (_watcher, mut reports) = watch(&root, TESTING);
            let mut peer = accept(&listener).await;
            peer.serve(&[], &[]).await;
            // The first connection is reported, threads or not.
            assert_eq!(
                report(&mut reports).await,
                DaemonSnapshot {
                    connected: true,
                    threads: vec![],
                }
            );

            // The daemon stops, and its socket goes with it.
            drop(listener);
            peer.0.close(None).await.unwrap();
            std::fs::remove_file(&socket).unwrap();
            assert_eq!(report(&mut reports).await, DaemonSnapshot::default());
            // Reported once; nothing is tried without a socket.
            quiet(&mut reports, Duration::from_millis(300)).await;
            assert_eq!(attempts(&socket), 1);

            // It comes back.
            let a = rollout(&root, "a");
            touch(&a);
            let listener = listen(&socket);
            let mut peer = accept(&listener).await;
            peer.serve(&[wire("a", idle(), &a)], &[]).await;
            assert_eq!(
                report(&mut reports).await,
                DaemonSnapshot {
                    connected: true,
                    threads: vec![thread("a", ThreadStatus::Idle, &a)],
                }
            );
            assert_eq!(attempts(&socket), 2);
        }

        #[tokio::test]
        async fn no_socket_means_no_connection_attempts_until_it_appears() {
            let (_dir, home) = home();
            // `CODEX_HOME` itself is missing at first.
            let root = home.join("codex");
            let socket = control_socket(&root);
            // Retries and root checks come quickly: none of them may try to connect.
            let timing = Timing {
                retry: Duration::from_millis(100),
                root_check: Duration::from_millis(100),
                debounce: Duration::from_millis(50),
            };
            let (_watcher, mut reports) = watch(&root, timing);
            quiet(&mut reports, Duration::from_millis(300)).await;
            std::fs::create_dir(&root).unwrap();
            quiet(&mut reports, Duration::from_millis(300)).await;
            std::fs::create_dir(socket.parent().unwrap()).unwrap();
            quiet(&mut reports, Duration::from_millis(300)).await;
            // A link to a daemon socket that is gone, as a stopped daemon leaves behind.
            let target = root.join("daemon.sock");
            std::os::unix::fs::symlink(&target, &socket).unwrap();
            quiet(&mut reports, Duration::from_millis(300)).await;
            assert_eq!(attempts(&socket), 0);

            // The daemon starts again behind the link; the control directory does not change.
            let listener = UnixListener::bind(&target).unwrap();
            let mut peer = accept(&listener).await;
            peer.serve(&[], &[]).await;
            assert!(report(&mut reports).await.connected);
            assert_eq!(attempts(&socket), 1);
        }

        #[tokio::test]
        async fn threads_without_a_rollout_file_are_not_listed_until_it_exists() {
            let (_dir, root) = home();
            let listener = listen(&control_socket(&root));
            let (a, n, m) = (
                rollout(&root, "a"),
                rollout(&root, "n"),
                rollout(&root, "m"),
            );
            touch(&a);
            let (_watcher, mut reports) = watch(&root, TESTING);
            let mut peer = accept(&listener).await;
            // `p` has no path at all.
            let mut p = wire("p", idle(), &a);
            p["path"] = Value::Null;
            peer.serve(&[wire("a", idle(), &a), wire("n", idle(), &n), p], &[])
                .await;
            assert_eq!(
                report(&mut reports).await.threads,
                [thread("a", ThreadStatus::Idle, &a)]
            );

            // Started without a turn: no rollout yet, so nothing changes.
            peer.send(notice(
                "thread/started",
                json!({"thread": wire("m", idle(), &m)}),
            ))
            .await;
            quiet(&mut reports, Duration::from_millis(200)).await;
            // A first turn writes the rollout; the next event finds it.
            touch(&n);
            peer.send(status("n", running())).await;
            assert_eq!(
                report(&mut reports).await.threads,
                [
                    thread("a", ThreadStatus::Idle, &a),
                    thread("n", RUNNING, &n)
                ]
            );
            // Even an event that changes nothing else.
            touch(&m);
            peer.send(status("m", idle())).await;
            assert_eq!(
                report(&mut reports).await.threads,
                [
                    thread("a", ThreadStatus::Idle, &a),
                    thread("m", ThreadStatus::Idle, &m),
                    thread("n", RUNNING, &n)
                ]
            );
        }
    }
}
