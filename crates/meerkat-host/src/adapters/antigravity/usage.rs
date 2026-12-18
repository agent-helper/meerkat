//! Prefer the advertised ACP /usage command. Fall back to statusLine JSON.
//! The setting is passed for this invocation only. The private working directory
//! also keeps project configuration out of the probe.
use meerkat_protocol::view::AccountUsage;
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use std::{
    io::{Read, Write},
    path::Path,
    time::{Duration, Instant, SystemTime},
};

#[cfg(unix)]
const CAPTURE: &str = r#"cd "${MEERKAT_AGY_QUOTA_DIR:?}" && umask 077 && cat > quota.tmp && mv -f quota.tmp quota.json"#;
#[cfg(windows)]
const CAPTURE: &str = r#"powershell.exe -NoProfile -NonInteractive -Command "$p=Join-Path $env:MEERKAT_AGY_QUOTA_DIR 'quota.tmp'; $f=[IO.File]::Create($p); try {[Console]::OpenStandardInput().CopyTo($f)} finally {$f.Dispose()}; Move-Item -Force -LiteralPath $p -Destination (Join-Path $env:MEERKAT_AGY_QUOTA_DIR 'quota.json')""#;

fn status_line(executable: &Path) -> Result<AccountUsage, String> {
    let dir = tempfile::Builder::new();
    #[cfg(unix)]
    let dir = {
        use std::os::unix::fs::PermissionsExt;
        let mut dir = dir;
        dir.permissions(std::fs::Permissions::from_mode(0o700));
        dir
    };
    let dir = dir.tempdir().map_err(|e| e.to_string())?;
    let mut command = CommandBuilder::new(executable);
    command.cwd(dir.path());
    command.env_clear();
    for (key, value) in crate::runtime::login_env::current().iter() {
        command.env(key, value);
    }
    command.env("MEERKAT_AGY_QUOTA_DIR", dir.path());
    command.env("TERM", "xterm-256color");
    command.arg("--settings");
    command.arg(
        serde_json::json!({"statusLine":{"enabled":true,"type":"command","command":CAPTURE}})
            .to_string(),
    );

    let pty = native_pty_system()
        .openpty(PtySize {
            rows: 35,
            cols: 140,
            ..Default::default()
        })
        .map_err(|e| e.to_string())?;
    let mut reader = pty.master.try_clone_reader().map_err(|e| e.to_string())?;
    let mut writer = pty.master.take_writer().map_err(|e| e.to_string())?;
    let mut child = pty
        .slave
        .spawn_command(command)
        .map_err(|e| e.to_string())?;
    drop(pty.slave);
    // Drain TUI output on a worker so a full pseudoterminal cannot stall startup.
    let drain = std::thread::spawn(move || std::io::copy(&mut reader, &mut std::io::sink()));
    let deadline = Instant::now() + Duration::from_secs(20);
    let snapshot = dir.path().join("quota.json");
    let result = loop {
        if let Ok(file) = std::fs::File::open(&snapshot) {
            // A status line can also carry conversation metadata. Only quota fields leave this probe.
            if let Ok(row) = serde_json::from_reader::<_, serde_json::Value>(file.take(1024 * 1024))
                && row["quota"].as_object().is_some_and(|q| !q.is_empty())
            {
                break crate::account_usage::from_antigravity(&row, SystemTime::now());
            }
        }
        if let Ok(Some(_)) = child.try_wait() {
            break Err("Antigravity exited before reporting account quota".into());
        }
        if Instant::now() >= deadline {
            break Err(
                "Antigravity did not report account quota. Check /usage in agy on the Host.".into(),
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    // Let the CLI shut down its own language server before closing the terminal.
    let _ = writer.write_all(b"\x03\x03");
    let grace = Instant::now() + Duration::from_secs(1);
    while matches!(child.try_wait(), Ok(None)) && Instant::now() < grace {
        std::thread::sleep(Duration::from_millis(50));
    }
    if matches!(child.try_wait(), Ok(None)) {
        #[cfg(unix)]
        if let Some(pid) = child.process_id() {
            // SAFETY: portable-pty starts a new session; this unreaped child leads its group.
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        }
        let _ = child.kill();
    }
    let _ = child.wait();
    drop(writer);
    drop(pty.master);
    drop(drain);
    result
}

use super::{Transport, setup_call};
use serde_json::{Value, json};

pub(crate) async fn read(executable: &Path) -> Result<AccountUsage, String> {
    if let Ok(Ok(usage)) = tokio::time::timeout(Duration::from_secs(8), acp(executable)).await {
        return Ok(usage);
    }
    status_line(executable)
}

async fn acp(executable: &Path) -> Result<AccountUsage, String> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    // Avoid interpreting ambiguous local abbreviations like CST.
    let mut io = Transport::spawn_with_env(executable, dir.path(), &[("TZ", "UTC")])?;
    let result = query(&mut io, dir.path()).await;
    io.close().await;
    result
}

fn advertised(frame: &Value) -> Option<(&str, bool)> {
    let params = &frame["params"];
    let update = &params["update"];
    if frame["method"] != "session/update" || update["sessionUpdate"] != "available_commands_update"
    {
        return None;
    }
    Some((
        params["sessionId"].as_str()?,
        update["availableCommands"]
            .as_array()?
            .iter()
            .any(|c| c["name"] == "usage"),
    ))
}

async fn query(io: &mut Transport, cwd: &Path) -> Result<AccountUsage, String> {
    let init = setup_call(
        io,
        1,
        "initialize",
        json!({"protocolVersion":1,"clientCapabilities":{}}),
        |_| {},
    )
    .await?;
    if init["protocolVersion"] != 1 {
        return Err("Unsupported ACP version".into());
    }
    // The command list can arrive on either side of the session/new response.
    let mut early = None;
    let session = setup_call(
        io,
        2,
        "session/new",
        json!({"cwd":cwd,"mcpServers":[]}),
        |frame| {
            if let Some((id, available)) = advertised(frame) {
                early = Some((id.to_owned(), available));
            }
        },
    )
    .await?;
    let id = session["sessionId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("Missing ACP session")?;
    let mut available = early.filter(|(key, _)| key == id).map(|(_, v)| v);
    while available.is_none() {
        let frame = io.read().await?;
        if !frame["id"].is_null() {
            return Err("Unexpected ACP request".into());
        }
        available = advertised(&frame)
            .filter(|(key, _)| *key == id)
            .map(|(_, v)| v);
    }
    // Never send slash text as an ordinary prompt to an older runtime.
    if available != Some(true) {
        return Err("ACP /usage unavailable".into());
    }
    let mut report = String::new();
    let mut overflow = false;
    let result = setup_call(
        io,
        3,
        "session/prompt",
        json!({"sessionId":id,"prompt":[{"type":"text","text":"/usage"}]}),
        |frame| {
            let params = &frame["params"];
            let update = &params["update"];
            if frame["method"] == "session/update"
                && params["sessionId"] == id
                && update["sessionUpdate"] == "agent_message_chunk"
                && update["content"]["type"] == "text"
                && let Some(text) = update["content"]["text"].as_str()
            {
                if report.len() + text.len() > 64 * 1024 {
                    overflow = true;
                } else {
                    report.push_str(text);
                }
            }
        },
    )
    .await?;
    if overflow || result["stopReason"] != "end_turn" {
        return Err("Incomplete ACP /usage".into());
    }
    parse(&report).ok_or_else(|| "Unsupported ACP quota format".into())
}

// Only accept the known quota section. Session token totals include inherited history.
fn parse(report: &str) -> Option<AccountUsage> {
    let mut lines = report.lines().map(str::trim);
    lines.find(|line| *line == "### Quota")?;
    let mut group = None;
    let mut row = json!({"quota":{}});
    for line in lines.filter(|l| !l.is_empty()) {
        match line {
            "- **Gemini Models**" => {
                group = Some("gemini");
                continue;
            }
            "- **Claude and GPT models**" => {
                group = Some("3p");
                continue;
            }
            _ => {}
        }
        let (label, value) = line.split_once(" Limit Remaining: ")?;
        let kind = match label {
            "- Weekly" => "weekly",
            "- Five Hour" => "5h",
            _ => return None,
        };
        let (percent, reset) = value.split_once('%')?;
        let left = percent.parse::<f64>().ok()?;
        if !(0.0..=100.0).contains(&left) {
            return None;
        }
        let key = format!("{}-{kind}", group?);
        if !row["quota"][&key].is_null() {
            return None;
        }
        let mut bucket = json!({"remaining_fraction":left/100.0});
        if !reset.is_empty() {
            let at = reset.strip_prefix(" (resets ")?.strip_suffix(" UTC)")?;
            let stamp = format!("{}:00Z", at.replace(' ', "T"));
            crate::live::utc(&stamp)?;
            bucket["reset_time"] = json!(stamp);
        }
        row["quota"][key] = bucket;
    }
    crate::account_usage::from_antigravity(&row, SystemTime::now()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn acp_quota_preserves_groups_and_utc_resets() {
        let report = "### Session\n- Total tokens: 80\n### Quota\n- **Gemini Models**\n  - Weekly Limit Remaining: 75% (resets 2026-12-23 20:12 UTC)\n- **Claude and GPT models**\n  - Five Hour Limit Remaining: 0%";
        let usage = parse(report).unwrap();
        assert_eq!(usage.windows.len(), 2);
        let gemini = usage
            .windows
            .iter()
            .find(|w| w.scope.as_deref() == Some("Gemini"))
            .unwrap();
        assert_eq!(gemini.used.percent(), 25.0);
        assert!(gemini.resets_at.is_some());
        let other = usage
            .windows
            .iter()
            .find(|w| w.scope.as_deref() == Some("Claude / GPT"))
            .unwrap();
        assert_eq!(other.used.percent(), 100.0);
        assert_eq!(other.resets_at, None);
        assert!(parse(&report.replace("UTC", "CST")).is_none());
        assert!(parse(&report.replace("75%", "101%")).is_none());
    }

    #[test]
    fn usage_requires_explicit_command_advertisement() {
        let commands = |name: &str| {
            json!({"method":"session/update","params":{"sessionId":"s","update":{
                "sessionUpdate":"available_commands_update","availableCommands":[{"name":name}]
            }}})
        };
        assert_eq!(advertised(&commands("usage")), Some(("s", true)));
        assert_eq!(advertised(&commands("help")), Some(("s", false)));
        assert_eq!(advertised(&json!({})), None);
    }

    #[tokio::test]
    #[ignore = "requires signed-in agy with ACP /usage"]
    async fn live_acp_quota() {
        assert!(
            !tokio::time::timeout(Duration::from_secs(8), acp(Path::new("agy")))
                .await
                .unwrap()
                .unwrap()
                .windows
                .is_empty()
        );
    }
}
