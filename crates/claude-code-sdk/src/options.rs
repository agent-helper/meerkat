use std::{collections::BTreeMap, ffi::OsString, path::PathBuf, time::Duration};

#[derive(Clone, Debug)]
pub struct Limits {
    /// Per stream-json message, not total session size. Claude's Python SDK
    /// defaults to 1 MiB but exposes max_buffer_size; allow large tool results here.
    pub frame_bytes: usize,
    pub queued_events: usize,
    pub queued_writes: usize,
    pub stderr_bytes: usize,
    pub init_timeout: Duration,
    pub control_timeout: Duration,
    pub approval_timeout: Duration,
    pub close_grace: Duration,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            frame_bytes: 64 * 1024 * 1024,
            queued_events: 256,
            queued_writes: 64,
            stderr_bytes: 64 * 1024,
            init_timeout: Duration::from_secs(60),
            control_timeout: Duration::from_secs(60),
            approval_timeout: Duration::from_secs(600),
            close_grace: Duration::from_secs(2),
        }
    }
}
/// Which Claude Code configuration the launched CLI loads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConfigScope {
    /// No settings sources, no user MCP servers, default permission mode.
    #[default]
    Isolated,
    /// Behave like the terminal: user/project settings, MCP and permission mode apply.
    User,
}
#[derive(Clone)]
pub struct CliOptions {
    pub executable: PathBuf,
    pub cwd: PathBuf,
    /// `CLAUDE_CONFIG_DIR` for the CLI. `None` keeps Claude Code's own default
    /// (`~/.claude` plus `~/.claude.json`): setting it, even to `~/.claude`, moves the
    /// global config to `<dir>/.claude.json` and the macOS keychain entry with it.
    pub config_dir: Option<PathBuf>,
    pub model: Option<String>,
    /// Pass `--effort`: `low`, `medium`, `high`, `xhigh`, `max`. `None` leaves it to the
    /// settings.
    pub effort: Option<String>,
    pub resume: Option<String>,
    /// Pass `--fork-session`; requires `resume`.
    pub fork_session: bool,
    /// Pass `--resume-session-at`: the resumed session keeps its messages up to and
    /// including the one with this `uuid`; requires `resume`.
    pub resume_session_at: Option<String>,
    /// Pass `--permission-mode`: `default`, `acceptEdits`, `plan`, `auto`, ... `None` leaves the
    /// mode to the settings, or `default` under `ConfigScope::Isolated`.
    pub permission_mode: Option<String>,
    /// Pass `--no-session-persistence`: the CLI saves no transcript, so the session leaves
    /// nothing behind and cannot be resumed.
    pub no_session_persistence: bool,
    /// Pass `--append-system-prompt`: extra instructions added to Claude Code's own system
    /// prompt. Not valid empty or starting with `-`.
    pub append_system_prompt: Option<String>,
    pub config_scope: ConfigScope,
    /// Passed through as-is except keys owned by the SDK (see command::build).
    pub env: BTreeMap<OsString, OsString>,
    pub limits: Limits,
}
