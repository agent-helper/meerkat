//! `meerkat-host serve` as a process on Windows: it serves its Named Pipe, ends cleanly when
//! the Task Scheduler backend's explicit stop sets the instance's stop event, releases the
//! instance, and refuses to run beside another Host of the instance. Runs only on Windows
//! (CI or a Windows machine); no scheduled task is registered.

#![cfg(windows)]

use meerkat_client::{Client, ClientOptions, Endpoint};
use meerkat_service_manager::win32::request_stop;
use meerkat_service_manager::{InstanceGuard, InstancePaths, InstanceSpec};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

const EXE: &str = env!("CARGO_BIN_EXE_meerkat-host");
const WAIT: Duration = Duration::from_secs(20);
/// The Host's 15 s budget plus the process's own start and exit.
const STOP_WITHIN: Duration = Duration::from_secs(20);

struct Sandbox {
    _dir: tempfile::TempDir,
    root: PathBuf,
    config: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_owned();
        let config = root.join("c");
        std::fs::create_dir_all(&config).unwrap();
        // Agent runtimes that do not exist: no Agent CLI ever runs.
        meerkat_host::HostSettings {
            runtime_paths: meerkat_host::runtime::RuntimePaths {
                codex: Some(r"C:/nonexistent/codex.exe".into()),
                claude: Some(r"C:/nonexistent/claude.exe".into()),
                antigravity: Some(r"C:/nonexistent/agy.exe".into()),
            },
            ..Default::default()
        }
        .save(&config)
        .unwrap();
        Self {
            _dir: dir,
            root,
            config,
        }
    }

    fn paths(&self) -> InstancePaths {
        InstancePaths::resolve(&InstanceSpec {
            config_dir: self.config.clone(),
            is_default: false,
        })
        .unwrap()
    }

    fn serve(&self) -> Child {
        let agents = |name: &str| {
            let dir = self.root.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            dir
        };
        Command::new(EXE)
            .args(["serve", "--config-dir"])
            .arg(&self.config)
            .arg("--no-login-env")
            // The Agents' folders, so nothing of the user's is read.
            .env("CLAUDE_CONFIG_DIR", agents("claude"))
            .env("CODEX_HOME", agents("codex"))
            .env_remove("MEERKAT_LINK_SOCKET")
            .env("RUST_LOG", "info")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// Connects until the Host answers its handshake.
fn wait_serving(paths: &InstancePaths) {
    let rt = runtime();
    let deadline = Instant::now() + WAIT;
    loop {
        let connected = rt.block_on(Client::connect(
            Endpoint::Local(paths.clone()),
            ClientOptions::default(),
        ));
        match connected {
            Ok(client) => {
                assert!(client.welcome().is_some());
                return;
            }
            Err(error) => {
                assert!(Instant::now() < deadline, "the Host never served: {error}");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

fn wait_exit(child: &mut Child, within: Duration) -> ExitStatus {
    let deadline = Instant::now() + within;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("the Host did not exit within {within:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn stderr(child: &mut Child) -> String {
    use std::io::Read as _;
    let mut text = String::new();
    if let Some(mut pipe) = child.stderr.take() {
        let _ = pipe.read_to_string(&mut text);
    }
    text
}

fn released(paths: &Path) -> bool {
    InstanceGuard::acquire(
        &InstancePaths::resolve(&InstanceSpec {
            config_dir: paths.to_owned(),
            is_default: false,
        })
        .unwrap(),
    )
    .unwrap()
    .is_some()
}

#[test]
fn the_stop_event_ends_serve_cleanly_and_releases_the_instance() {
    let sandbox = Sandbox::new();
    let paths = sandbox.paths();
    let mut served = sandbox.serve();
    wait_serving(&paths);
    let asked = Instant::now();
    assert!(request_stop(&paths.key).unwrap(), "serve waits for it");
    let status = wait_exit(&mut served, STOP_WITHIN);
    assert_eq!(status.code(), Some(0), "{}", stderr(&mut served));
    assert!(asked.elapsed() < STOP_WITHIN);
    assert!(released(&sandbox.config), "the instance is free again");
    assert!(!request_stop(&paths.key).unwrap(), "nothing waits any more");
    let rt = runtime();
    assert!(
        rt.block_on(Client::connect(
            Endpoint::Local(paths),
            ClientOptions::default()
        ))
        .is_err(),
        "the pipe is gone"
    );
}

#[test]
fn a_second_serve_of_the_instance_refuses_to_run() {
    let sandbox = Sandbox::new();
    let paths = sandbox.paths();
    let mut first = sandbox.serve();
    wait_serving(&paths);
    let mut second = sandbox.serve();
    let status = wait_exit(&mut second, WAIT);
    assert_eq!(status.code(), Some(3), "{}", stderr(&mut second));
    // The first one still serves, and still stops on request.
    wait_serving(&paths);
    assert!(request_stop(&paths.key).unwrap());
    assert_eq!(wait_exit(&mut first, STOP_WITHIN).code(), Some(0));
}
