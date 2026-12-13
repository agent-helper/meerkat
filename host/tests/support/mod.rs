//! A sandbox for `meerkat-host` runs: its own HOME, temp folder (the runtime directory of
//! the instance sockets) and config folder, a Host config whose Agent runtimes do not
//! exist, and a child environment without the user's Agent or Meerkat variables. Nothing
//! here reaches the user's Meerkat folders, launchd or a real Agent CLI.
#![allow(dead_code)]

use meerkat_service_manager::{InstancePaths, InstanceSpec};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

pub const EXE: &str = env!("CARGO_BIN_EXE_meerkat-host");
/// Waiting for a Host to come up or go: generous for a loaded machine.
pub const WAIT: Duration = Duration::from_secs(20);

pub struct Sandbox {
    _dir: tempfile::TempDir,
    pub root: PathBuf,
    pub home: PathBuf,
    /// TMPDIR for the child: the instance's runtime directory lives in it.
    pub tmp: PathBuf,
    pub config: PathBuf,
}

/// The caller's Agent, Meerkat and XDG variables, which every child drops. On Linux
/// `XDG_RUNTIME_DIR` would otherwise move the child's socket out of the sandbox's TMPDIR.
const CALLER_ENV: [&str; 6] = [
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "MEERKAT_LINK_SOCKET",
    "MEERKAT_CONFIG_DIR",
    "XDG_CONFIG_HOME",
    "XDG_RUNTIME_DIR",
];

/// Agent runtimes that do not exist: no Agent CLI ever runs.
pub const HOST_JSON: &str = r#"{"runtime_paths": {"codex": "/nonexistent/codex", "claude": "/nonexistent/claude", "antigravity": "/nonexistent/agy"}}"#;

impl Sandbox {
    pub fn new() -> Self {
        // Short, so socket paths stay within the 104 bytes macOS allows.
        let dir = tempfile::Builder::new()
            .prefix("mkh")
            .tempdir_in("/tmp")
            .unwrap();
        let root = dir.path().canonicalize().unwrap();
        let home = root.join("h");
        let tmp = root.join("t");
        let config = root.join("c");
        for dir in [&home, &tmp, &config] {
            std::fs::create_dir_all(dir).unwrap();
        }
        serde_json::from_str::<meerkat_host::HostSettings>(HOST_JSON)
            .unwrap()
            .save(&config)
            .unwrap();
        Self {
            _dir: dir,
            root,
            home,
            tmp,
            config,
        }
    }

    /// The default instance's directory inside this sandbox's HOME (the child has no
    /// `XDG_CONFIG_HOME`).
    pub fn default_config(&self) -> PathBuf {
        if cfg!(target_os = "macos") {
            self.home.join("Library/Application Support/Meerkat")
        } else {
            self.home.join(".config/Meerkat")
        }
    }

    pub fn spec(&self) -> InstanceSpec {
        InstanceSpec {
            config_dir: self.config.clone(),
            is_default: false,
        }
    }

    /// The paths the child resolves for the isolated instance.
    pub fn paths(&self) -> InstancePaths {
        InstancePaths::resolve_in(&self.spec(), &self.tmp).unwrap()
    }

    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(EXE);
        command
            .args(args)
            .env("HOME", &self.home)
            .env("TMPDIR", &self.tmp)
            // No Agent CLI on the search path either.
            .env("PATH", "/usr/bin:/bin")
            .env("RUST_LOG", "info")
            .stdin(Stdio::null());
        for name in CALLER_ENV {
            command.env_remove(name);
        }
        command
    }

    /// `serve` for the isolated instance, without reading a login shell.
    pub fn serve(&self) -> Served {
        self.serve_with(&[])
    }

    /// [`Self::serve`] with more arguments (`--supervised`).
    pub fn serve_with(&self, extra: &[&str]) -> Served {
        let config = self.config.to_str().unwrap();
        let mut args = vec!["serve", "--config-dir", config, "--no-login-env"];
        args.extend_from_slice(extra);
        let child = self
            .command(&args)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let served = Served { child: Some(child) };
        // The socket file appears at bind(), a moment before listen(): only a connection
        // that goes through says the Host listens.
        let endpoint = self.paths().endpoint;
        wait_for(
            || std::os::unix::net::UnixStream::connect(&endpoint).is_ok(),
            "the Host to listen",
        );
        served
    }
}

/// A `serve` child, killed if a test fails before it exits.
pub struct Served {
    child: Option<Child>,
}

impl Served {
    pub fn pid(&self) -> u32 {
        self.child.as_ref().unwrap().id()
    }

    /// Whether the process has not exited.
    pub fn running(&mut self) -> bool {
        self.child.as_mut().unwrap().try_wait().unwrap().is_none()
    }

    pub fn signal(&self, signal: i32) {
        // SAFETY: kill has no memory preconditions; the pid is our own child.
        assert_eq!(unsafe { libc::kill(self.pid() as i32, signal) }, 0);
    }

    /// Waits for the exit; returns its status and what it wrote to stderr.
    pub fn wait(mut self, within: Duration) -> (ExitStatus, String) {
        let mut child = self.child.take().unwrap();
        let deadline = Instant::now() + within;
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                panic!("the Host did not exit within {within:?}");
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let mut stderr = String::new();
        if let Some(mut pipe) = child.stderr.take() {
            use std::io::Read;
            let _ = pipe.read_to_string(&mut stderr);
        }
        (status, stderr)
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Runs `command` to its exit, killing it if it outlives [`WAIT`]: a refusal that regressed
/// fails the test instead of serving forever.
pub fn exits(mut command: Command) -> std::process::Output {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + WAIT;
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let output = child.wait_with_output().unwrap();
            panic!(
                "still running after {WAIT:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.wait_with_output().unwrap()
}

pub fn wait_for(mut done: impl FnMut() -> bool, what: &str) {
    let deadline = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Processes whose command line names `dir`: what a Host started there and left behind.
pub fn processes_in(dir: &Path) -> Vec<String> {
    let output = Command::new("/bin/ps")
        .args(["-Ao", "pid=,command="])
        .output()
        .unwrap();
    let needle = dir.to_string_lossy();
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| line.contains(needle.as_ref()))
        .map(str::to_owned)
        .collect()
}

/// A stand-in for launchd that really runs the registered program, in the sandbox's
/// environment and without a login shell: start spawns `serve`, stop sends SIGTERM and
/// waits, status reports the child's PID or last exit. It never relaunches anything.
#[derive(Clone)]
pub struct ProcessBackend {
    state: std::sync::Arc<std::sync::Mutex<Processes>>,
    home: PathBuf,
    tmp: PathBuf,
}

#[derive(Default)]
struct Processes {
    definitions: std::collections::HashMap<String, meerkat_service_manager::ServiceDefinition>,
    auto_start: std::collections::HashMap<String, bool>,
    loaded: std::collections::HashSet<String>,
    children: std::collections::HashMap<String, Child>,
    last_exit: std::collections::HashMap<String, Option<i32>>,
    starts: usize,
}

impl ProcessBackend {
    pub fn new(sandbox: &Sandbox) -> Self {
        Self {
            state: Default::default(),
            home: sandbox.home.clone(),
            tmp: sandbox.tmp.clone(),
        }
    }

    pub fn starts(&self) -> usize {
        self.state.lock().unwrap().starts
    }

    pub fn executable(&self, key: &str) -> Option<PathBuf> {
        let state = self.state.lock().unwrap();
        state.definitions.get(key).map(|d| d.executable.clone())
    }

    fn reap(state: &mut Processes, key: &str) {
        if let Some(child) = state.children.get_mut(key)
            && let Ok(Some(status)) = child.try_wait()
        {
            state.last_exit.insert(key.to_owned(), status.code());
            state.children.remove(key);
        }
    }
}

impl Drop for Processes {
    fn drop(&mut self) {
        for child in self.children.values_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl meerkat_service_manager::ServiceBackend for ProcessBackend {
    fn register(
        &self,
        definition: &meerkat_service_manager::ServiceDefinition,
    ) -> Result<(), meerkat_service_manager::ServiceError> {
        let mut state = self.state.lock().unwrap();
        state
            .auto_start
            .insert(definition.id.key.clone(), definition.auto_start);
        state
            .definitions
            .insert(definition.id.key.clone(), definition.clone());
        Ok(())
    }

    fn unregister(
        &self,
        id: &meerkat_service_manager::ServiceId,
    ) -> Result<(), meerkat_service_manager::ServiceError> {
        self.stop(id)?;
        let mut state = self.state.lock().unwrap();
        state.definitions.remove(&id.key);
        state.auto_start.remove(&id.key);
        Ok(())
    }

    fn start(
        &self,
        id: &meerkat_service_manager::ServiceId,
    ) -> Result<(), meerkat_service_manager::ServiceError> {
        let mut state = self.state.lock().unwrap();
        Self::reap(&mut state, &id.key);
        if state.children.contains_key(&id.key) {
            return Ok(());
        }
        let definition =
            state.definitions.get(&id.key).cloned().ok_or_else(|| {
                meerkat_service_manager::ServiceError::NotRegistered(id.key.clone())
            })?;
        let mut command = Command::new(&definition.executable);
        command
            .args(definition.arguments())
            .arg("--no-login-env")
            .env("HOME", &self.home)
            .env("TMPDIR", &self.tmp)
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for name in CALLER_ENV {
            command.env_remove(name);
        }
        let child =
            command
                .spawn()
                .map_err(|error| meerkat_service_manager::ServiceError::Backend {
                    operation: "start",
                    message: error.to_string(),
                })?;
        state.loaded.insert(id.key.clone());
        state.children.insert(id.key.clone(), child);
        state.starts += 1;
        Ok(())
    }

    fn stop(
        &self,
        id: &meerkat_service_manager::ServiceId,
    ) -> Result<(), meerkat_service_manager::ServiceError> {
        let mut state = self.state.lock().unwrap();
        state.loaded.remove(&id.key);
        if let Some(mut child) = state.children.remove(&id.key) {
            // SAFETY: kill has no memory preconditions; the pid is our own child.
            unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
            let status = child.wait().unwrap();
            state.last_exit.insert(id.key.clone(), status.code());
        }
        Ok(())
    }

    fn status(
        &self,
        id: &meerkat_service_manager::ServiceId,
    ) -> Result<meerkat_service_manager::ServiceStatus, meerkat_service_manager::ServiceError> {
        use meerkat_service_manager::ProcessState;
        let mut state = self.state.lock().unwrap();
        Self::reap(&mut state, &id.key);
        let process = match state.children.get(&id.key) {
            Some(child) => ProcessState::Running {
                pid: Some(child.id()),
            },
            None if state.loaded.contains(&id.key) => ProcessState::Stopped {
                last_exit: state.last_exit.get(&id.key).copied().flatten(),
            },
            None => ProcessState::NotLoaded,
        };
        Ok(meerkat_service_manager::ServiceStatus {
            registered: state.definitions.contains_key(&id.key),
            auto_start: state.auto_start.get(&id.key).copied().unwrap_or(false),
            process,
        })
    }

    fn set_auto_start(
        &self,
        id: &meerkat_service_manager::ServiceId,
        enabled: bool,
    ) -> Result<(), meerkat_service_manager::ServiceError> {
        self.state
            .lock()
            .unwrap()
            .auto_start
            .insert(id.key.clone(), enabled);
        Ok(())
    }
}

/// A manager over `backend` with its install root and runtime directory in the sandbox.
pub fn manager(
    sandbox: &Sandbox,
    backend: impl meerkat_service_manager::ServiceBackend + 'static,
) -> meerkat_service_manager::ServiceManager {
    meerkat_service_manager::ServiceManager::new(
        meerkat_service_manager::InstallRoot::new(sandbox.root.join("install")),
        Box::new(backend),
    )
    .with_runtime_base(sandbox.tmp.clone())
}

/// A current-thread runtime for the client.
pub fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

pub fn client(rt: &tokio::runtime::Runtime, paths: &InstancePaths) -> meerkat_client::Client {
    rt.block_on(meerkat_client::Client::connect(
        meerkat_client::Endpoint::Local(paths.clone()),
        meerkat_client::ClientOptions::default(),
    ))
    .unwrap()
}

/// A fake `codex` that asks for an approval on every turn and, once it is approved, says
/// so and ends the turn. It reads `mode` in its working folder (the project).
pub fn fake_codex(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let mut source = include_str!("../../../crates/codex-app-server/tests/peer.py").to_owned();
    for (from, to) in [
        (
            "import json, sys, os, subprocess, signal, time",
            "import json, sys, os, subprocess, signal, time\nif '--version' in sys.argv: print('codex-cli 1.0'); sys.exit(0)",
        ),
        ("open(\"pid\",\"w\").write(str(os.getpid()))", "pass"),
        // The Host leaves approval and sandbox to the user's Codex settings.
        (
            "assert v['params']['approvalPolicy']=='on-request'",
            "assert 'approvalPolicy' not in v['params']",
        ),
        (
            "assert v['params']['sandbox']=='read-only'",
            "assert 'sandbox' not in v['params']",
        ),
        (
            "        if mode=='accept-cancel': done('interrupted')",
            "        if mode=='accept-cancel': done('interrupted')\n        if mode=='approval':\n            notice('item/agentMessage/delta',dict(threadId=thread,turnId='turn-'+str(turn),itemId='reply-'+str(turn),delta='approved '+str(turn)))\n            done()",
        ),
    ] {
        assert!(source.contains(from), "peer.py changed: {from}");
        source = source.replacen(from, to, 1);
    }
    let cli = dir.join("codex");
    std::fs::write(&cli, source).unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    cli
}
