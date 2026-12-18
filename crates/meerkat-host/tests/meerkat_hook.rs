#![cfg(unix)]
//! The `meerkat-hook` forwarder that the Codex plugin's hooks run, against a receiver on a
//! temporary socket. `MEERKAT_LINK_SOCKET` always points into a temporary directory, and
//! `HOME` too, so the real `link.sock` is never reached.
use meerkat_host::link::{self, LinkRequest};
use meerkat_host::runtime::Provider;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const SCRIPT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../integrations/meerkat-hook"
);
const HOOKS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../integrations/codex/meerkat-link/hooks/hooks.json"
);

// macOS limits socket paths to 104 bytes, so keep the directory short.
fn short_dir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("mk")
        .tempdir_in("/tmp")
        .unwrap()
}

/// Runs the script as Codex would, `sh` reading the hook's JSON from stdin.
fn forward(dir: &Path, socket: &Path, stdin: &str) -> (Output, Duration) {
    sh(&[SCRIPT], dir, socket, stdin)
}

/// The command the Codex plugin's hooks run, as shipped (the same for every event).
fn hook_command() -> String {
    let hooks: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(HOOKS).unwrap()).unwrap();
    hooks["hooks"]["Stop"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// Runs the plugin's hook command as Codex does, through `sh -c`, with `dir` as `HOME`.
fn hook(dir: &Path, socket: &Path, stdin: &str) -> (Output, Duration) {
    sh(&["-c", &hook_command()], dir, socket, stdin)
}

/// Runs `sh` with `args`, the hook's JSON on its stdin.
fn sh(args: &[&str], dir: &Path, socket: &Path, stdin: &str) -> (Output, Duration) {
    let started = Instant::now();
    let mut child = Command::new("sh")
        .args(args)
        .env("HOME", dir)
        .env("MEERKAT_LINK_SOCKET", socket)
        .env("TERM_PROGRAM", "WezTerm")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A script that ended early has closed its stdin; that is its own business.
    let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    let output = child.wait_with_output().unwrap();
    (output, started.elapsed())
}

const STOP: &str =
    r#"{"hook_event_name":"Stop","session_id":"t-1","last_assistant_message":"done"}"#;

#[test]
fn forwarder_posts_stdin_with_parent() {
    let dir = short_dir();
    let path = link::socket_path(dir.path());
    let (tx, rx) = mpsc::channel::<LinkRequest>();
    let tx = std::sync::Mutex::new(tx);
    let _server = link::serve(&path, move |req| {
        let _ = tx.lock().unwrap().send(req);
    })
    .unwrap();

    let (output, _) = forward(dir.path(), &path, STOP);
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty(), "{:?}", output.stdout);
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
    let req = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(req.provider, Provider::Codex);
    assert_eq!(req.hook["hook_event_name"], "Stop");
    assert_eq!(req.hook["session_id"], "t-1");
    // `sh` is the test's child, so its parent is this process.
    assert_eq!(req.parent_pid, Some(std::process::id()));
}

#[test]
fn forwarder_without_listener_exits_zero_silently_and_fast() {
    let dir = short_dir();
    let missing = dir.path().join("none.sock");
    // A socket left behind by a Meerkat that is gone: the file is there, nobody listens.
    let stale = dir.path().join("stale.sock");
    drop(std::os::unix::net::UnixListener::bind(&stale).unwrap());
    assert!(stale.exists());
    for socket in [missing, stale] {
        let (output, took) = forward(dir.path(), &socket, STOP);
        assert_eq!(output.status.code(), Some(0), "{socket:?}");
        assert!(output.stdout.is_empty(), "{socket:?}: {:?}", output.stdout);
        assert!(output.stderr.is_empty(), "{socket:?}: {:?}", output.stderr);
        assert!(
            took < Duration::from_millis(1500),
            "{socket:?} took {took:?}"
        );
    }
}

#[test]
fn hook_command_without_the_forwarder_exits_zero_silently_and_fast() {
    // Meerkat's directory is gone (removed with the app, say) while the plugin stays.
    let dir = short_dir();
    assert!(!dir.path().join("Library").exists());
    let (output, took) = hook(dir.path(), &dir.path().join("none.sock"), STOP);
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty(), "{:?}", output.stdout);
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(took < Duration::from_millis(500), "took {took:?}");
}

#[test]
fn hook_command_runs_the_forwarder_in_its_place() {
    use std::os::unix::fs::PermissionsExt;
    let dir = short_dir();
    let bin = dir.path().join("Library/Application Support/Meerkat/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let forwarder = bin.join("meerkat-hook");
    std::fs::copy(SCRIPT, &forwarder).unwrap();
    std::fs::set_permissions(&forwarder, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = link::socket_path(dir.path());
    let (tx, rx) = mpsc::channel::<LinkRequest>();
    let _server = link::serve(&path, move |req| {
        let _ = tx.send(req);
    })
    .unwrap();

    let (output, _) = hook(dir.path(), &path, STOP);
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty(), "{:?}", output.stdout);
    let req = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(req.hook["session_id"], "t-1");
    // The forwarder takes the shell's place: its parent is what ran the hook (Codex; the
    // test here).
    assert_eq!(req.parent_pid, Some(std::process::id()));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn installed_antigravity_commands_reach_only_their_own_host() {
    use meerkat_host::integrations::configure_antigravity;
    use serde_json::{Value, json};

    let temp = short_dir();
    let mut hosts = Vec::new();
    for name in ["Host A", "Host B"] {
        let dir = temp.path().join(name);
        let file = dir.join("hooks.json");
        std::fs::create_dir_all(&dir).unwrap();
        configure_antigravity(&dir, &file, true).unwrap();
        let hooks: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        let (tx, rx) = mpsc::channel();
        let server =
            link::serve(&link::socket_path(&dir), move |req| tx.send(req).unwrap()).unwrap();
        hosts.push((name, dir, file, hooks, rx, server));
    }
    for event in ["SessionStart", "UserPromptSubmit", "Stop"] {
        for (name, dir, _, hooks, rx, _) in &hosts {
            let command = hooks["meerkat-link"][event][0]["command"].as_str().unwrap();
            let mut child = Command::new("sh")
                .args(["-c", command])
                .env("HOME", dir)
                .env_remove("MEERKAT_LINK_SOCKET")
                .stdin(Stdio::piped())
                .spawn()
                .unwrap();
            let input = json!({"conversationId": name, "hookEventName": event});
            child
                .stdin
                .take()
                .unwrap()
                .write_all(input.to_string().as_bytes())
                .unwrap();
            assert!(child.wait().unwrap().success());
            let req = rx.recv_timeout(Duration::from_secs(2)).unwrap();
            assert_eq!(req.provider, Provider::Antigravity);
            assert_eq!(req.hook["session_id"], *name);
            assert_eq!(req.hook["hook_event_name"], event);
        }
    }
    for (_, dir, file, _, rx, _server) in hosts {
        assert!(rx.try_recv().is_err());
        configure_antigravity(&dir, &file, false).unwrap();
        let hooks: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        assert!(hooks.get("meerkat-link").is_none());
        assert!(dir.join("bin/meerkat-hook").is_file());
    }
}

#[test]
fn forwarder_filters_private_fields_and_bounds_tool_input() {
    let dir = short_dir();
    let path = link::socket_path(dir.path());
    let (tx, rx) = mpsc::channel();
    let _server = link::serve(&path, move |req| tx.send(req).unwrap()).unwrap();
    let input = serde_json::json!({
        "hook_event_name": "PostToolUse", "session_id": "t-1",
        "tool_response": "private", "lastUserInput": "private", "transcriptPath": "private",
        "tool_input": {"text": "界".repeat(6000)}
    });
    let (output, _) = forward(dir.path(), &path, &input.to_string());
    assert!(output.status.success());
    let req = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(
        req.hook,
        serde_json::json!({
            "hook_event_name": "PostToolUse", "session_id": "t-1",
            "tool_input": {"truncated": true}
        })
    );
}

#[cfg(target_os = "linux")]
#[test]
fn linux_codex_install_uses_xdg_or_home_and_reaches_the_default_socket() {
    use meerkat_host::integrations::{Agent, Run, install};
    struct Cli;
    impl Run for Cli {
        fn run(&self, _: &Path, args: &[&str]) -> Result<String, String> {
            Ok(match args {
                ["plugin", "marketplace", "list", "--json"] => r#"{"marketplaces":[]}"#,
                ["plugin", "list", "--json"] => r#"{"installed":[],"available":[]}"#,
                ["plugin", "marketplace", "add", _] | ["plugin", "add", "meerkat-link@meerkat"] => {
                    ""
                }
                _ => panic!("unexpected command: {args:?}"),
            }
            .into())
        }
    }
    for config in [".config", "custom config"] {
        let home = short_dir();
        let base = home.path().join(config);
        let dir = base.join("Meerkat");
        install(Agent::Codex, Path::new("codex"), &dir, &Cli).unwrap();
        let hooks: serde_json::Value = serde_json::from_slice(
            &std::fs::read(dir.join("integrations/codex/meerkat-link/hooks/hooks.json")).unwrap(),
        )
        .unwrap();
        let command = hooks["hooks"]["Stop"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap();
        let (tx, rx) = mpsc::channel();
        let _server =
            link::serve(&link::socket_path(&dir), move |req| tx.send(req).unwrap()).unwrap();
        let mut shell = Command::new("sh");
        shell
            .args(["-c", command])
            .env("HOME", home.path())
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("MEERKAT_LINK_SOCKET");
        if config != ".config" {
            shell.env("XDG_CONFIG_HOME", base);
        }
        let mut child = shell.stdin(Stdio::piped()).spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(STOP.as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
        let req = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(req.provider, Provider::Codex);
        assert_eq!(req.hook["session_id"], "t-1");
    }
}
