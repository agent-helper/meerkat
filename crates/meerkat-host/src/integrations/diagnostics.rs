use super::{
    Agent, Process, Run, codex_trust_state, forwarder, plugin_enabled, refresh_forwarder,
    write_file,
};
use crate::runtime::Provider;
use serde_json::{Value, json};
use std::path::Path;

pub fn health_name(provider: Provider) -> &'static str {
    match provider {
        Provider::Claude => "claude",
        Provider::Codex => "codex",
        Provider::Antigravity => "antigravity",
    }
}

fn read_hooks(file: &Path) -> Result<Value, String> {
    let data = match std::fs::read(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(json!({})),
        Err(e) => return Err(format!("{}: {e}", file.display())),
        Ok(data) => data,
    };
    let hooks: Value =
        serde_json::from_slice(&data).map_err(|e| format!("{}: {e}", file.display()))?;
    if !hooks.is_object() {
        return Err("Expected a hooks.json object".into());
    }
    Ok(hooks)
}

fn entry(dir: &Path) -> Result<Value, String> {
    let path = forwarder(dir);
    let path = path.to_str().ok_or("Invalid forwarder path")?;
    if path.contains(['"', '$', '\u{60}', '%', '!', '\r', '\n']) {
        return Err("Unsupported shell characters in forwarder path".into());
    }
    let handler = json!([{"type":"command","command":format!("\"{path}\" antigravity")}]);
    Ok(json!({"SessionStart":handler,"UserPromptSubmit":handler,"Stop":handler}))
}

pub fn configure_antigravity(dir: &Path, file: &Path, install: bool) -> Result<(), String> {
    if !cfg!(any(target_os = "macos", target_os = "linux", windows)) {
        return Err("Antigravity hooks require Windows, macOS or Linux".into());
    }
    if !dir.is_absolute() || file.file_name().is_none_or(|s| s != "hooks.json") {
        return Err("Expected an absolute config directory and a hooks.json file".into());
    }
    let mut hooks = read_hooks(file)?;
    let expected = entry(dir)?;
    if let Some(current) = hooks.get("meerkat-link")
        && current != &expected
    {
        return Err(
            "Existing meerkat-link entry differs. Check hooks.json before changing it.".into(),
        );
    }
    if install {
        refresh_forwarder(dir)?;
        if hooks.get("meerkat-link").is_some() {
            return Ok(());
        }
        hooks["meerkat-link"] = expected;
    } else if hooks
        .as_object_mut()
        .unwrap()
        .remove("meerkat-link")
        .is_none()
    {
        return Ok(());
    }
    write_file(
        file,
        &serde_json::to_vec_pretty(&hooks).map_err(|e| e.to_string())?,
        0o600,
    )
}

pub(super) fn antigravity_status(dir: &Path, file: &Path) -> super::Status {
    use super::Status;
    read_hooks(file)
        .and_then(|v| match v.get("meerkat-link") {
            None => Ok(Status::Missing),
            Some(e) if e == &entry(dir)? => Ok(Status::Installed { trusted: None }),
            Some(_) => Err(format!(
                "Different meerkat-link entry in {}",
                file.display()
            )),
        })
        .unwrap_or_else(Status::Unavailable)
}
fn forwarder_state(path: &Path) -> &'static str {
    match std::fs::read(path) {
        Ok(bytes) => match super::shipped_forwarder() {
            Ok(expected) if bytes == expected => "current",
            Ok(_) => "outdated",
            Err(_) => "source unavailable",
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "missing",
        Err(_) => "unreadable",
    }
}
fn last_received(dir: &Path, name: &str) -> Option<u64> {
    std::fs::metadata(dir.join("hook-health").join(name))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct HookHealth {
    pub recent: Vec<(u64, String)>,
    pub received: Option<u64>,
    pub forwarder: &'static str,
}
impl HookHealth {
    #[cfg(any(windows, target_os = "linux", test))]
    pub(crate) fn record(&mut self, name: &str, at: u64) {
        // Never retain free-form fields supplied by an Agent.
        let label = match name {
            "SessionStart" | "SessionEnd" | "PreToolUse" | "PostToolUse" | "PostToolUseFailure"
            | "UserPromptSubmit" | "PermissionRequest" | "PermissionDenied" | "Notification"
            | "Elicitation" | "ElicitationResult" | "SubagentStart" | "SubagentStop"
            | "Interrupt" | "Stop" | "StopFailure" | "TurnComplete" | "StillRunning" => name,
            _ => "Other",
        };
        self.received = Some(at);
        self.recent.insert(0, (at, label.to_owned()));
        self.recent.truncate(5);
    }

    pub fn read(dir: &Path, agent: Agent) -> Self {
        Self {
            recent: Vec::new(),
            received: last_received(dir, health_name(agent.provider())),
            forwarder: if super::uses_forwarder(agent) {
                forwarder_state(&forwarder(dir))
            } else {
                "direct"
            },
        }
    }
}
pub fn hook_health(dir: &Path, file: &Path, codex: &Path) -> String {
    let mut report = json!({"config_dir":dir,"antigravity_file":file});
    let path = forwarder(dir);
    let state = forwarder_state(&path);
    report["forwarder"] = json!({"path":path,"state":state});
    for provider in [Provider::Claude, Provider::Codex, Provider::Antigravity] {
        let name = health_name(provider);
        let received = last_received(dir, name);
        let enabled = if provider != Provider::Antigravity {
            let agent = Agent::of(provider);
            Process
                .run(Path::new(name), &["plugin", "list", "--json"])
                .and_then(|s| plugin_enabled(agent, &s))
                .map(|s| match s {
                    None => "missing",
                    Some(false) => "disabled",
                    Some(true) => "enabled",
                })
        } else {
            read_hooks(file).and_then(|v| {
                Ok(match v.get("meerkat-link") {
                    None => "missing",
                    Some(e) if e == &entry(dir)? => "configured",
                    Some(_) => "different configuration",
                })
            })
        };
        report[name] = json!({
            "installation": enabled.map(str::to_owned).unwrap_or_else(|e|format!("unknown: {e}")),
            "last_received_unix": received
        });
    }
    report["codex"]["trusted"] = json!(
        std::fs::read_to_string(codex.join("config.toml"))
            .ok()
            .and_then(|s| codex_trust_state(&s))
    );
    format!("{report:#}")
}

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
#[test]
fn install_remove_preserves_unrelated_entries_and_refuses_conflicts() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let file = dir.join("hooks.json");
    let original = json!({"custom":{"Stop":[]}});
    std::fs::write(&file, original.to_string()).unwrap();
    for install in [true, true, false, false] {
        configure_antigravity(dir, &file, install).unwrap();
    }
    assert_eq!(read_hooks(&file).unwrap(), original);
    for data in ["{", r#"{"meerkat-link":{"custom":1}}"#] {
        std::fs::write(&file, data).unwrap();
        assert!(configure_antigravity(dir, &file, true).is_err());
        assert!(configure_antigravity(dir, &file, false).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), data);
    }
}

#[cfg(windows)]
pub(super) fn probe(dir: &Path) -> Result<(), String> {
    use std::{
        os::windows::process::CommandExt,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    let path = forwarder(dir);
    if forwarder_state(&path) != "current" {
        return Err("Repair the hook forwarder before testing its connection.".into());
    }
    let mut child = Command::new(&path)
        .arg("--test-forwarder")
        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Cannot run {}: {e}", path.display()))?;
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err("The Host did not acknowledge the hook probe.".into()),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("The hook connection test timed out.".into());
            }
        }
    }
}
#[cfg(not(windows))]
pub(super) fn probe(_: &Path) -> Result<(), String> {
    Err("The forwarder test requires Windows".into())
}

#[test]
fn recent_reports_are_bounded_and_never_store_arbitrary_input() {
    let mut health = HookHealth::default();
    for t in 1..=10 {
        health.record("Stop", t);
    }
    health.record("sensitive text", 11);
    assert_eq!(health.received, Some(11));
    assert_eq!(health.recent.len(), 5);
    assert_eq!(health.recent[0], (11, "Other".into()));
    assert_eq!(health.recent[4].0, 7);
}
