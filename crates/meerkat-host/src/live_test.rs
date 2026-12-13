//! Live tests run the real Agents with the user's login, and the Agents save their
//! sessions in the user's history like any other. Each test works in a [`Project`] that
//! takes those sessions away with it, so they never reach the sidebar.
//!
//! Tests on Codex's shared daemon use the one already running ([`require_daemon`]);
//! nothing here starts, stops or restarts it.
use crate::{
    agent_history,
    runtime::{Provider, login_env},
};
use serde_json::{Value, json};
use std::{
    io::{BufRead, Write},
    path::{Path, PathBuf},
    process::{ChildStdin, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

/// Every source a Codex thread can have; `thread/list` lists interactive ones by default.
const CODEX_SOURCES: [&str; 10] = [
    "cli",
    "vscode",
    "exec",
    "appServer",
    "subAgent",
    "subAgentReview",
    "subAgentCompact",
    "subAgentThreadSpawn",
    "subAgentOther",
    "unknown",
];

/// A temporary project directory. Dropped, it deletes the sessions both Agents saved for
/// it (and for the folders below it they ran in, see [`Project::also`]), then itself;
/// declare it before the Agents' processes so they are gone first.
pub struct Project {
    /// Canonical, as the Agents record it.
    pub cwd: PathBuf,
    /// Folders below `cwd` the Agents ran in too, such as a worktree's.
    others: Vec<PathBuf>,
    _dir: tempfile::TempDir,
}

impl Project {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self::at(tempfile::tempdir().unwrap())
    }

    /// One in `parent` rather than the system's temp folder, which Codex's
    /// `workspace-write` sandbox lets it write anywhere in.
    pub fn new_in(parent: &Path) -> Self {
        let dir = tempfile::Builder::new()
            .prefix(".meerkat-live-")
            .tempdir_in(parent)
            .unwrap();
        Self::at(dir)
    }

    fn at(dir: tempfile::TempDir) -> Self {
        let cwd = std::fs::canonicalize(dir.path()).unwrap();
        Self {
            cwd,
            others: Vec::new(),
            _dir: dir,
        }
    }

    /// The sessions the Agents save for `cwd`, a folder below this project's, go with it
    /// too: they are recorded under the folder an Agent ran in, not under the project's.
    pub fn also(&mut self, cwd: &Path) {
        assert!(
            cwd.starts_with(&self.cwd),
            "{} is not in {}",
            cwd.display(),
            self.cwd.display()
        );
        self.others.push(cwd.to_owned());
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        for cwd in std::iter::once(&self.cwd).chain(&self.others) {
            delete_sessions(&cwd.to_string_lossy());
        }
    }
}

/// Deletes the sessions both Agents saved for exactly `cwd`.
fn delete_sessions(cwd: &str) {
    // Claude Code keeps a project's sessions in one folder, named after its path with
    // every character but ASCII letters and digits as `-`.
    if let Ok(root) = agent_history::root(Provider::Claude) {
        let name: String = cwd
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let folder = root.join("projects").join(name);
        if let Err(error) = std::fs::remove_dir_all(&folder)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("live test: cannot remove {}: {error}", folder.display());
        }
    }
    // The daemon keeps a thread loaded, holding its writer lock, long after its last
    // client left: such threads are deleted through it, which unloads them, rather
    // than under it by a private app-server.
    #[cfg(unix)]
    let on_daemon = daemon::delete_threads(cwd).unwrap_or_else(|error| {
        eprintln!("live test: Codex threads in {cwd} not deleted on the daemon: {error}");
        Vec::new()
    });
    #[cfg(not(unix))]
    let on_daemon: Vec<String> = Vec::new();
    match delete_codex_threads(cwd) {
        Ok((deleted, remaining)) => {
            if !on_daemon.is_empty() || !deleted.is_empty() {
                println!(
                    "live test: deleted Codex threads in {cwd}: on the daemon {on_daemon:?}, \
                     privately {deleted:?}; saved after: {remaining:?}"
                );
            }
            if !remaining.is_empty() {
                eprintln!("live test: Codex threads in {cwd} remain: {remaining:?}");
            }
        }
        Err(error) => eprintln!("live test: Codex threads in {cwd} were not deleted: {error}"),
    }
}

/// The control socket of the Codex daemon already running for the user's `CODEX_HOME`.
/// Fails the test when none answers there: it is never started for a test.
pub fn require_daemon() -> PathBuf {
    let root = agent_history::root(Provider::Codex).expect("Codex home");
    let socket = crate::daemon::control_socket(&root);
    #[cfg(unix)]
    let reached = daemon::Daemon::connect(&socket).map(drop);
    #[cfg(not(unix))]
    let reached: Result<(), String> = Err("it is reached over a Unix socket".into());
    if let Err(error) = reached {
        panic!(
            "this test needs a running Codex daemon (需要已运行的 daemon), which it never \
             starts: {} does not answer ({error}). Start one with `codex` in a terminal.",
            socket.display()
        );
    }
    socket
}

/// A page of `thread/list` for `cwd`, archived or not; only [`in_cwd`] decides what of
/// it is deleted.
fn list_params(cwd: &str, archived: bool) -> Value {
    json!({
        "cwd": [cwd],
        "archived": archived,
        "sourceKinds": CODEX_SOURCES,
        "modelProviders": [],
        "limit": 100,
        "useStateDbOnly": true,
    })
}

/// The ids of the threads in `page` (a `thread/list` result) whose `cwd` is exactly
/// `cwd`. The filter in the request is not trusted: a Codex that ignored it would list the
/// user's own threads, and those are never deleted. Any other thread is reported.
fn in_cwd(page: &Value, cwd: &str) -> Vec<String> {
    let threads = page["data"].as_array().into_iter().flatten();
    threads
        .filter_map(|thread| {
            let id = thread["id"].as_str()?;
            if thread["cwd"].as_str() == Some(cwd) {
                return Some(id.to_owned());
            }
            eprintln!(
                "live test: not deleting Codex thread {id}: its cwd {} is not {cwd}",
                thread["cwd"]
            );
            None
        })
        .collect()
}

/// Deletes Codex's threads in `cwd`, archived or not, through `codex app-server`: its
/// thread store keeps them after their rollout files are gone. meerkat's own app-server
/// client only reads, so this one speaks the protocol itself. Returns those deleted, and
/// those still listed after.
fn delete_codex_threads(cwd: &str) -> Result<(Vec<String>, Vec<String>), String> {
    let root = agent_history::root(Provider::Codex)?;
    if !root.is_dir() {
        return Ok(Default::default());
    }
    let executable =
        agent_history::codex_executable(None, None).ok_or("no Codex executable found")?;
    let mut child = Command::new(&executable)
        .arg("app-server")
        .current_dir(&root)
        .env_clear()
        .envs(login_env::current().iter())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("start {}: {e}", executable.display()))?;
    let stdout = child.stdout.take().expect("piped stdout");
    let (tx, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(stdout)
            .lines()
            .map_while(Result::ok)
        {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut rpc = Rpc {
        stdin: child.stdin.take().expect("piped stdin"),
        lines,
        sent: 0,
    };
    let result = (|| {
        rpc.call(
            "initialize",
            json!({"clientInfo": {"name": "meerkat-live-test", "title": "Meerkat live test", "version": "0"}}),
        )?;
        rpc.send(json!({"method": "initialized", "params": {}}))?;
        let list = |rpc: &mut Rpc| -> Result<Vec<String>, String> {
            let mut ids = Vec::new();
            for archived in [false, true] {
                let page = rpc.call("thread/list", list_params(cwd, archived))?;
                ids.extend(in_cwd(&page, cwd));
            }
            Ok(ids)
        };
        let deleted = list(&mut rpc)?;
        for id in &deleted {
            rpc.call("thread/delete", json!({ "threadId": id }))?;
        }
        Ok((deleted, list(&mut rpc)?))
    })();
    let _ = child.kill();
    let _ = child.wait();
    result
}

/// Line-delimited JSON-RPC with `codex app-server`, one call at a time.
struct Rpc {
    stdin: ChildStdin,
    lines: mpsc::Receiver<String>,
    sent: u64,
}

impl Rpc {
    fn send(&mut self, message: Value) -> Result<(), String> {
        self.stdin
            .write_all(format!("{message}\n").as_bytes())
            .map_err(|e| e.to_string())
    }

    /// The `result` of `method`, skipping notifications and server requests meanwhile.
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.sent += 1;
        let id = self.sent;
        self.send(json!({"id": id, "method": method, "params": params}))?;
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let left = deadline
                .checked_duration_since(Instant::now())
                .ok_or_else(|| format!("{method}: no response"))?;
            let line = self
                .lines
                .recv_timeout(left)
                .map_err(|e| format!("{method}: {e}"))?;
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if value["id"] == id && value.get("method").is_none() {
                return match value.get("error") {
                    Some(error) => Err(format!("{method}: {error}")),
                    None => Ok(value["result"].clone()),
                };
            }
        }
    }
}

/// Codex's shared daemon, spoken to the way meerkat does: WebSocket over its control
/// socket, one JSON-RPC message per text frame.
#[cfg(unix)]
pub mod daemon {
    use super::{in_cwd, list_params};
    use crate::{agent_history, runtime::Provider};
    use futures_util::{SinkExt, StreamExt};
    use serde_json::{Value, json};
    use std::{path::Path, time::Duration};
    use tokio::net::UnixStream;
    use tokio_tungstenite::{WebSocketStream, client_async, tungstenite::Message};

    pub struct Daemon {
        runtime: tokio::runtime::Runtime,
        ws: WebSocketStream<UnixStream>,
        sent: u64,
    }

    impl Daemon {
        /// Connected and initialized, or why the daemon does not answer on `socket`.
        pub fn connect(socket: &Path) -> Result<Self, String> {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?;
            let ws = runtime.block_on(async {
                let stream = UnixStream::connect(socket)
                    .await
                    .map_err(|e| e.to_string())?;
                let connect = client_async("ws://localhost/", stream);
                let (ws, _) = tokio::time::timeout(Duration::from_secs(10), connect)
                    .await
                    .map_err(|_| "no WebSocket handshake".to_owned())?
                    .map_err(|e| e.to_string())?;
                Ok::<_, String>(ws)
            })?;
            let mut daemon = Self {
                runtime,
                ws,
                sent: 0,
            };
            daemon.call(
                "initialize",
                json!({
                    "clientInfo": {"name": "meerkat-live-test", "title": "Meerkat live test", "version": "0"},
                    "capabilities": {"experimentalApi": true},
                }),
            )?;
            daemon.write(json!({"method": "initialized", "params": {}}))?;
            Ok(daemon)
        }

        fn write(&mut self, message: Value) -> Result<(), String> {
            let ws = &mut self.ws;
            self.runtime
                .block_on(ws.send(Message::text(message.to_string())))
                .map_err(|e| e.to_string())
        }

        /// The `result` of `method`, skipping notifications and server requests meanwhile
        /// (left unanswered: they are for the clients that run the threads).
        pub fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
            self.sent += 1;
            let id = self.sent;
            self.write(json!({"id": id, "method": method, "params": params}))?;
            let ws = &mut self.ws;
            self.runtime.block_on(async {
                let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
                loop {
                    let frame = tokio::time::timeout_at(deadline, ws.next())
                        .await
                        .map_err(|_| format!("{method}: no response"))?;
                    let text = match frame {
                        Some(Ok(Message::Text(text))) => text,
                        Some(Ok(_)) => continue,
                        Some(Err(e)) => return Err(format!("{method}: {e}")),
                        None => return Err(format!("{method}: the daemon hung up")),
                    };
                    let Ok(value) = serde_json::from_str::<Value>(&text) else {
                        continue;
                    };
                    if value["id"] == id && value.get("method").is_none() {
                        return match value.get("error") {
                            Some(error) => Err(format!("{method}: {error}")),
                            None => Ok(value["result"].clone()),
                        };
                    }
                }
            })
        }

        /// The ids `thread/loaded/list` returns.
        pub fn loaded(&mut self) -> Result<Vec<String>, String> {
            let mut ids = Vec::new();
            let mut cursor = Value::Null;
            loop {
                let page = self.call("thread/loaded/list", json!({ "cursor": cursor }))?;
                let data = page["data"].as_array().into_iter().flatten();
                ids.extend(data.filter_map(|id| id.as_str().map(String::from)));
                cursor = page["nextCursor"].clone();
                if cursor.is_null() {
                    return Ok(ids);
                }
            }
        }
    }

    impl Drop for Daemon {
        fn drop(&mut self) {
            let ws = &mut self.ws;
            let _ = self.runtime.block_on(ws.close(None));
        }
    }

    /// Deletes the threads saved for `cwd`, archived or not, through the running daemon;
    /// none when it does not run.
    pub(super) fn delete_threads(cwd: &str) -> Result<Vec<String>, String> {
        let root = agent_history::root(Provider::Codex)?;
        let socket = crate::daemon::control_socket(&root);
        if !socket.exists() {
            return Ok(Vec::new());
        }
        let mut daemon = Daemon::connect(&socket)?;
        let mut ids = Vec::new();
        for archived in [false, true] {
            let page = daemon.call("thread/list", list_params(cwd, archived))?;
            ids.extend(in_cwd(&page, cwd));
        }
        for id in &ids {
            daemon.call("thread/delete", json!({ "threadId": id }))?;
        }
        Ok(ids)
    }
}

#[test]
fn only_threads_of_the_project_directory_are_deleted() {
    let cwd = "/private/var/folders/x/T/.tmpAbc123";
    let page = json!({"data": [
        {"id": "mine", "cwd": cwd},
        {"id": "other", "cwd": "/Users/me/project"},
        {"id": "nested", "cwd": format!("{cwd}/sub")},
        {"id": "prefix", "cwd": "/private/var/folders/x/T/.tmpAbc"},
        {"id": "unlinked", "cwd": "/var/folders/x/T/.tmpAbc123"},
        {"id": "missing"},
        {"id": "null", "cwd": null},
        {"cwd": cwd},
        {"id": "also-mine", "cwd": cwd},
    ]});
    assert_eq!(in_cwd(&page, cwd), ["mine", "also-mine"]);
    assert!(in_cwd(&json!({}), cwd).is_empty());
}
