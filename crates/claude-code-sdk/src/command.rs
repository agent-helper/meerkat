use crate::{CliOptions, ConfigScope, SdkError};
use std::process::{Command, Stdio};

pub fn build(o: &CliOptions) -> Result<Command, SdkError> {
    if !o.executable.is_absolute()
        || !o.executable.is_file()
        || !o.cwd.is_absolute()
        || !o.cwd.is_dir()
        || o.config_dir
            .as_ref()
            .is_some_and(|d| !d.is_absolute() || !d.is_dir())
        || o.limits.frame_bytes == 0
        || o.limits.queued_events == 0
        || o.limits.queued_writes == 0
        || o.limits.queued_writes > 65536
        || o.limits.queued_events > 65536
        || o.limits.init_timeout.is_zero()
        || o.limits.control_timeout.is_zero()
        || o.limits.approval_timeout.is_zero()
        || o.limits.close_grace.is_zero()
        || o.model
            .as_ref()
            .is_some_and(|s| s.is_empty() || s.starts_with('-'))
        || o.effort
            .as_ref()
            .is_some_and(|s| s.is_empty() || s.starts_with('-'))
        || o.resume
            .as_ref()
            .is_some_and(|s| s.is_empty() || s.starts_with('-'))
        || o.resume_session_at
            .as_ref()
            .is_some_and(|s| s.is_empty() || s.starts_with('-'))
        || o.append_system_prompt
            .as_ref()
            .is_some_and(|s| s.is_empty() || s.starts_with('-'))
        || o.permission_mode
            .as_ref()
            .is_some_and(|s| s.is_empty() || s.starts_with('-'))
    {
        return Err(SdkError::InvalidOptions);
    }
    #[cfg(windows)]
    if !o
        .executable
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
    {
        return Err(SdkError::InvalidOptions);
    }
    for k in o.env.keys() {
        let Some(k) = k.to_str() else {
            return Err(SdkError::InvalidOptions);
        };
        if [
            "CLAUDE_CONFIG_DIR",
            "CLAUDE_CODE_ENTRYPOINT",
            "CLAUDE_CODE_SDK_READS_SESSION_STATE",
        ]
        .iter()
        .any(|reserved| k == *reserved || (cfg!(windows) && k.eq_ignore_ascii_case(reserved)))
        {
            return Err(SdkError::InvalidOptions);
        }
    }
    if (o.fork_session || o.resume_session_at.is_some()) && o.resume.is_none() {
        return Err(SdkError::InvalidOptions);
    }
    let mut c = Command::new(&o.executable);
    c.args([
        "--output-format",
        "stream-json",
        "--verbose",
        "--input-format",
        "stream-json",
        "--include-partial-messages",
        "--permission-prompt-tool",
        "stdio",
    ]);
    let isolated = o.config_scope == ConfigScope::Isolated;
    if isolated {
        c.args(["--setting-sources=", "--strict-mcp-config"]);
    }
    if let Some(mode) = o
        .permission_mode
        .as_deref()
        .or(isolated.then_some("default"))
    {
        c.arg("--permission-mode").arg(mode);
    }
    if let Some(model) = &o.model {
        c.arg("--model").arg(model);
    }
    if let Some(effort) = &o.effort {
        c.arg("--effort").arg(effort);
    }
    if o.no_session_persistence {
        c.arg("--no-session-persistence");
    }
    if let Some(text) = &o.append_system_prompt {
        c.arg("--append-system-prompt").arg(text);
    }
    if let Some(resume) = &o.resume {
        c.arg("--resume").arg(resume);
    }
    if o.fork_session {
        c.arg("--fork-session");
    }
    if let Some(uuid) = &o.resume_session_at {
        c.arg("--resume-session-at").arg(uuid);
    }
    // No CLAUDE_CODE_ENTRYPOINT: the CLI then records the session as `sdk-cli`, which
    // Claude's interactive `/resume` leaves out, as it does the official SDKs' sessions.
    c.current_dir(&o.cwd)
        .env_clear()
        .envs(&o.env)
        .env("CLAUDE_CODE_SDK_READS_SESSION_STATE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = &o.config_dir {
        c.env("CLAUDE_CONFIG_DIR", dir);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        c.process_group(0);
    }
    Ok(c)
}
