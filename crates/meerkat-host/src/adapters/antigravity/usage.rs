//! Read the CLI's documented statusLine JSON without starting a model turn.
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

pub(crate) fn read(executable: &Path) -> Result<AccountUsage, String> {
    let mut dir = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        dir.permissions(std::fs::Permissions::from_mode(0o700));
    }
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
