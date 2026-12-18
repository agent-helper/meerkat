//! Unified discovery and startup health checks for Host machine CLI dependencies
//! (`git`, `gh`, `ssh`).
use super::{SearchPaths, login_env};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command};

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_OUTPUT_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HostTool {
    Git,
    Gh,
    Ssh,
}

impl HostTool {
    pub const ALL: [Self; 3] = [Self::Git, Self::Gh, Self::Ssh];

    pub const fn index(self) -> usize {
        match self {
            Self::Git => 0,
            Self::Gh => 1,
            Self::Ssh => 2,
        }
    }

    pub const fn command(self) -> &'static str {
        match self {
            Self::Git => "git",
            Self::Gh => "gh",
            Self::Ssh => "ssh",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Git => "Git",
            Self::Gh => "GitHub CLI (gh)",
            Self::Ssh => "OpenSSH (ssh)",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostToolAuth {
    NotApplicable,
    Authenticated { account: String },
    Unauthenticated { note: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedHostTool {
    pub tool: HostTool,
    pub executable: PathBuf,
    pub version: String,
    pub auth: HostToolAuth,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostToolError {
    pub code: &'static str,
    pub message: String,
}

impl HostToolError {
    pub fn not_found(tool: HostTool) -> Self {
        Self {
            code: "tool_not_found",
            message: format!("{} is not installed on this Host", tool.label()),
        }
    }

    pub fn probe_failed(message: impl Into<String>) -> Self {
        Self {
            code: "probe_failed",
            message: message.into(),
        }
    }
}

/// Searches `paths` for `command` (appending `.exe` on Windows), plus platform-standard
/// install locations for common Host tools.
pub fn find_executable(paths: &SearchPaths, tool: HostTool) -> Option<PathBuf> {
    let command = tool.command();
    let name = if cfg!(windows) {
        format!("{command}.exe")
    } else {
        command.to_owned()
    };
    if let Some(found) = paths
        .path
        .iter()
        .chain(&paths.install_dirs)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(&name))
        .find(|candidate| candidate.is_file())
    {
        return Some(found);
    }
    #[cfg(windows)]
    {
        for dir in windows_extra_dirs(tool) {
            let candidate = dir.join(&name);
            if candidate.is_absolute() && candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(windows)]
fn windows_extra_dirs(tool: HostTool) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let program_files = login_env::var_os("ProgramFiles").map(PathBuf::from);
    let system_root = login_env::var_os("SystemRoot").map(PathBuf::from);
    match tool {
        HostTool::Git => {
            if let Some(pf) = program_files {
                dirs.push(pf.join("Git/cmd"));
                dirs.push(pf.join("Git/bin"));
            }
        }
        HostTool::Gh => {
            if let Some(pf) = program_files {
                dirs.push(pf.join("GitHub CLI"));
            }
        }
        HostTool::Ssh => {
            if let Some(sr) = system_root {
                dirs.push(sr.join("System32/OpenSSH"));
            }
        }
    }
    dirs
}

/// Probes all Host tools concurrently in `paths` with a bounded timeout per command.
pub async fn probe_all(
    paths: &SearchPaths,
    timeout: Duration,
) -> [(HostTool, Result<ResolvedHostTool, HostToolError>); 3] {
    let (git, gh, ssh) = tokio::join!(
        probe_tool(paths, HostTool::Git, timeout),
        probe_tool(paths, HostTool::Gh, timeout),
        probe_tool(paths, HostTool::Ssh, timeout),
    );
    [
        (HostTool::Git, git),
        (HostTool::Gh, gh),
        (HostTool::Ssh, ssh),
    ]
}

/// Probes all Host tools using the current system search paths and default timeout.
pub async fn probe_system() -> [(HostTool, Result<ResolvedHostTool, HostToolError>); 3] {
    let paths = SearchPaths::system();
    probe_all(&paths, PROBE_TIMEOUT).await
}

pub async fn probe_tool(
    paths: &SearchPaths,
    tool: HostTool,
    timeout: Duration,
) -> Result<ResolvedHostTool, HostToolError> {
    let Some(executable) = find_executable(paths, tool) else {
        return Err(HostToolError::not_found(tool));
    };
    let version = probe_version(&executable, tool, timeout).await?;
    let auth = match tool {
        HostTool::Gh => probe_gh_auth(&executable, timeout).await,
        HostTool::Git | HostTool::Ssh => HostToolAuth::NotApplicable,
    };
    Ok(ResolvedHostTool {
        tool,
        executable,
        version,
        auth,
    })
}

async fn probe_version(
    executable: &Path,
    tool: HostTool,
    timeout: Duration,
) -> Result<String, HostToolError> {
    let args: &[&str] = match tool {
        HostTool::Git | HostTool::Gh => &["--version"],
        HostTool::Ssh => &["-V"],
    };
    let output = run_bounded(executable, args, &[], timeout).await?;
    if !output.success {
        let detail = first_line(&output.stderr)
            .or_else(|| first_line(&output.stdout))
            .unwrap_or_else(|| format!("exit status {}", output.status_text));
        return Err(HostToolError::probe_failed(format!(
            "{} failed: {detail}",
            tool.label()
        )));
    }
    // OpenSSH prints its version to stderr; git and gh print to stdout.
    let version = match tool {
        HostTool::Ssh => first_line(&output.stderr)
            .or_else(|| first_line(&output.stdout))
            .unwrap_or_default(),
        HostTool::Git | HostTool::Gh => first_line(&output.stdout)
            .or_else(|| first_line(&output.stderr))
            .unwrap_or_default(),
    };
    Ok(version)
}

async fn probe_gh_auth(executable: &Path, timeout: Duration) -> HostToolAuth {
    let envs = [
        ("GH_HOST", "github.com"),
        ("GH_PROMPT_DISABLED", "1"),
        ("GH_NO_UPDATE_NOTIFIER", "1"),
        ("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1"),
        ("GH_PAGER", "cat"),
        ("NO_COLOR", "1"),
    ];
    let args = [
        "auth",
        "status",
        "--active",
        "--hostname",
        "github.com",
        "--json",
        "hosts",
        "--jq",
        r#".hosts["github.com"] // [] | map({login,state}) | first // {}"#,
    ];
    match run_bounded(executable, &args, &envs, timeout).await {
        Ok(output) if output.success => match serde_json::from_slice::<Value>(&output.stdout) {
            Ok(v) if v["login"].is_string() => {
                let account = v["login"].as_str().unwrap_or_default();
                let account = account[..account.floor_char_boundary(100.min(account.len()))]
                    .trim()
                    .to_owned();
                if v["state"] == "success" && !account.is_empty() {
                    HostToolAuth::Authenticated { account }
                } else {
                    HostToolAuth::Unauthenticated {
                        note: "GitHub could not verify this account. Run gh auth login.".into(),
                    }
                }
            }
            _ => HostToolAuth::Unauthenticated {
                note: "No GitHub account is signed in. Run gh auth login.".into(),
            },
        },
        Ok(_) => HostToolAuth::Unauthenticated {
            note: "No GitHub account is signed in. Run gh auth login.".into(),
        },
        Err(error) => HostToolAuth::Unauthenticated {
            note: error.message,
        },
    }
}

struct CommandOutput {
    success: bool,
    status_text: String,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

async fn run_bounded(
    executable: &Path,
    args: &[&str],
    extra_env: &[(&str, &str)],
    timeout: Duration,
) -> Result<CommandOutput, HostToolError> {
    let mut cmd = Command::new(executable);
    cmd.args(args)
        .env_clear()
        .envs(login_env::current().iter())
        .env("LC_ALL", "C")
        .env("NoDefaultCurrentDirectoryInExePath", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    #[cfg(windows)]
    cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    let mut child = cmd.spawn().map_err(|e| {
        HostToolError::probe_failed(format!("cannot run {}: {e}", executable.display()))
    })?;
    let mut stdout_pipe = child.stdout.take().expect("piped stdout");
    let mut stderr_pipe = child.stderr.take().expect("piped stderr");
    let task = async {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let read_out = async {
            let _ = (&mut stdout_pipe)
                .take(MAX_OUTPUT_BYTES as u64)
                .read_to_end(&mut stdout)
                .await;
        };
        let read_err = async {
            let _ = (&mut stderr_pipe)
                .take(MAX_OUTPUT_BYTES as u64)
                .read_to_end(&mut stderr)
                .await;
        };
        tokio::join!(read_out, read_err);
        let status = child
            .wait()
            .await
            .map_err(|e| HostToolError::probe_failed(e.to_string()))?;
        Ok(CommandOutput {
            success: status.success(),
            status_text: status.to_string(),
            stdout,
            stderr,
        })
    };
    match tokio::time::timeout(timeout, task).await {
        Ok(result) => result,
        Err(_) => {
            let _ = child.kill().await;
            Err(HostToolError::probe_failed(format!(
                "timed out after {}s",
                timeout.as_secs()
            )))
        }
    }
}

fn first_line(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

/// Logs the Host startup dependency check summary and warnings for missing or unauthenticated tools.
pub fn log_startup_report(results: &[(HostTool, Result<ResolvedHostTool, HostToolError>)]) {
    let mut parts = Vec::with_capacity(results.len());
    for (tool, result) in results {
        match result {
            Ok(resolved) => {
                let auth_suffix = match &resolved.auth {
                    HostToolAuth::NotApplicable => String::new(),
                    HostToolAuth::Authenticated { account } => format!(" @{account}"),
                    HostToolAuth::Unauthenticated { .. } => " (not signed in)".into(),
                };
                let ver = if resolved.version.is_empty() {
                    "ok"
                } else {
                    resolved.version.as_str()
                };
                parts.push(format!(
                    "{}={ver}{auth_suffix} ({})",
                    tool.command(),
                    resolved.executable.display()
                ));
            }
            Err(error) => {
                parts.push(format!("{}=missing ({})", tool.command(), error.code));
            }
        }
    }
    log::info!("Host startup dependency check: {}", parts.join("; "));
    for (tool, result) in results {
        match (tool, result) {
            (HostTool::Git, Err(error)) => log::warn!(
                "Host dependency check: git unavailable ({}). Worktrees and workspace Git operations are disabled.",
                error.message
            ),
            (HostTool::Gh, Err(error)) => log::warn!(
                "Host dependency check: gh unavailable ({}). GitHub repository metadata, issue/PR search, and API budget checks are unavailable.",
                error.message
            ),
            (
                HostTool::Gh,
                Ok(ResolvedHostTool {
                    auth: HostToolAuth::Unauthenticated { note },
                    ..
                }),
            ) => log::warn!(
                "Host dependency check: gh is installed but not signed in ({note}). GitHub features require `gh auth login`."
            ),
            (HostTool::Ssh, Err(error)) => log::warn!(
                "Host dependency check: ssh unavailable ({}). SSH Git remotes are unavailable.",
                error.message
            ),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn write_script(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probes_git_gh_and_ssh_including_auth_and_stderr_version() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        write_script(&bin.join("git"), "echo 'git version 2.47.1'");
        write_script(
            &bin.join("gh"),
            r#"if [ "$1" = "--version" ]; then
  echo 'gh version 2.65.0 (2025-01-06)'
else
  echo '{"login":"octocat","state":"success"}'
fi"#,
        );
        write_script(&bin.join("ssh"), "echo 'OpenSSH_9.9p2, LibreSSL 3.3.6' >&2");

        let paths = SearchPaths {
            path: vec![bin.clone()],
            install_dirs: vec![],
            desktop_candidates: vec![],
        };
        let results = probe_all(&paths, Duration::from_secs(3)).await;
        let git = results[0].1.as_ref().unwrap();
        assert_eq!(git.version, "git version 2.47.1");
        assert_eq!(git.executable, bin.join("git"));
        assert_eq!(git.auth, HostToolAuth::NotApplicable);

        let gh = results[1].1.as_ref().unwrap();
        assert_eq!(gh.version, "gh version 2.65.0 (2025-01-06)");
        assert_eq!(
            gh.auth,
            HostToolAuth::Authenticated {
                account: "octocat".into()
            }
        );

        let ssh = results[2].1.as_ref().unwrap();
        assert_eq!(ssh.version, "OpenSSH_9.9p2, LibreSSL 3.3.6");
        assert_eq!(ssh.auth, HostToolAuth::NotApplicable);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reports_missing_tools_and_unauthenticated_gh() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        write_script(
            &bin.join("gh"),
            r#"if [ "$1" = "--version" ]; then
  echo 'gh version 2.65.0'
else
  exit 1
fi"#,
        );
        let paths = SearchPaths {
            path: vec![bin],
            install_dirs: vec![],
            desktop_candidates: vec![],
        };
        let results = probe_all(&paths, Duration::from_secs(3)).await;
        assert_eq!(results[0].1.as_ref().unwrap_err().code, "tool_not_found");
        let gh = results[1].1.as_ref().unwrap();
        assert!(matches!(gh.auth, HostToolAuth::Unauthenticated { .. }));
        assert_eq!(results[2].1.as_ref().unwrap_err().code, "tool_not_found");
    }
}
