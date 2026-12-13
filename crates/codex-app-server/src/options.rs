use serde_json::{Value, json};
use std::{collections::BTreeMap, ffi::OsString, path::PathBuf, time::Duration};

#[derive(Clone, Debug)]
pub struct Limits {
    /// Per JSON-RPC message, not total thread history. Matches the upstream
    /// Codex app-server client's 128 MiB WebSocket receive limit.
    pub frame_bytes: usize,
    pub queued_events: usize,
    pub queued_writes: usize,
    pub stderr_bytes: usize,
    pub init_timeout: Duration,
    pub control_timeout: Duration,
    pub approval_timeout: Duration,
    pub close_grace: Duration,
    pub pending_requests: usize,
    pub pending_approvals: usize,
}
impl Limits {
    /// Zero sizes would make bounded channels panic; huge ones defeat the bounds.
    pub(crate) fn valid(&self) -> bool {
        (1..=65536).contains(&self.pending_requests)
            && (1..=65536).contains(&self.pending_approvals)
            && self.frame_bytes != 0
            && (1..=65536).contains(&self.queued_events)
            && (1..=65536).contains(&self.queued_writes)
            && !self.init_timeout.is_zero()
            && !self.control_timeout.is_zero()
            && !self.approval_timeout.is_zero()
            && !self.close_grace.is_zero()
    }
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            frame_bytes: 128 * 1024 * 1024,
            queued_events: 256,
            queued_writes: 64,
            stderr_bytes: 64 * 1024,
            init_timeout: Duration::from_secs(60),
            control_timeout: Duration::from_secs(60),
            approval_timeout: Duration::from_secs(600),
            close_grace: Duration::from_secs(2),
            pending_requests: 64,
            pending_approvals: 64,
        }
    }
}
#[derive(Clone)]
pub struct CliOptions {
    pub executable: PathBuf,
    pub cwd: PathBuf,
    pub config_dir: PathBuf,
    pub model: Option<String>,
    pub resume: Option<String>,
    /// Fork this thread instead of resuming it; mutually exclusive with `resume`.
    pub fork: Option<String>,
    /// With `fork`: the fork keeps the thread's turns through this one, inclusive.
    pub last_turn: Option<String>,
    /// Sent as `developerInstructions` with thread start, resume and fork.
    pub developer_instructions: Option<String>,
    /// Sent as `config` (overrides of config.toml keys) with thread start, resume and fork.
    pub config: Option<Value>,
    /// Only explicitly permitted environment keys are accepted by command::build.
    pub env: BTreeMap<OsString, OsString>,
    pub limits: Limits,
    /// `None` leaves permissions to the server, which may restore saved thread settings.
    pub permission: Option<Permission>,
    /// Resolve and verify the project's current defaults before returning a resumed thread.
    pub resume_with_defaults: bool,
    pub transport: Transport,
}

/// Where the app-server runs. On the daemon, `executable`, `config_dir` and `env` are unused.
#[derive(Clone, Debug, Default)]
pub enum Transport {
    /// A private `codex app-server --listen stdio://` child owned by this client.
    #[default]
    Stdio,
    /// Codex's shared daemon, reached at this control socket and never started or stopped here.
    Daemon(PathBuf),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sandbox {
    #[default]
    ReadOnly,
    WorkspaceWrite,
    DangerFullAccess,
}
impl Sandbox {
    /// The `SandboxPolicy` Codex's built-in profile of this mode stands for: no extra
    /// writable roots, no network.
    pub fn policy(self) -> Value {
        match self {
            Self::ReadOnly => json!({"type":"readOnly","networkAccess":false}),
            Self::WorkspaceWrite => {
                json!({"type":"workspaceWrite","writableRoots":[],"networkAccess":false,"excludeTmpdirEnvVar":false,"excludeSlashTmp":false})
            }
            Self::DangerFullAccess => json!({"type":"dangerFullAccess"}),
        }
    }
}
/// What a thread runs under, in the protocol's own values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Permission {
    /// `AskForApproval`: `"untrusted"`, `"on-request"`, `"never"` or `{"granular":{..}}`.
    pub approval_policy: Value,
    /// `ApprovalsReviewer`: `user`, `auto_review` or `guardian_subagent`.
    pub reviewer: String,
    /// `SandboxPolicy`, as `turn/start` takes it; a thread request sends only its mode.
    pub sandbox: Value,
}
impl Permission {
    pub fn new(approval_policy: &str, reviewer: &str, sandbox: Sandbox) -> Self {
        Self {
            approval_policy: json!(approval_policy),
            reviewer: reviewer.into(),
            sandbox: sandbox.policy(),
        }
    }
    /// The `SandboxMode` a thread request takes for `sandbox`.
    pub(crate) fn sandbox_mode(&self) -> Option<&'static str> {
        match self.sandbox["type"].as_str()? {
            "readOnly" => Some("read-only"),
            "workspaceWrite" => Some("workspace-write"),
            "dangerFullAccess" => Some("danger-full-access"),
            _ => None,
        }
    }
    pub(crate) fn valid(&self) -> bool {
        (self.approval_policy.is_string() || self.approval_policy["granular"].is_object())
            && !self.reviewer.is_empty()
            && self.sandbox_mode().is_some()
    }
}
impl CliOptions {
    pub fn new(executable: PathBuf, cwd: PathBuf, config_dir: PathBuf) -> Self {
        Self {
            executable,
            cwd,
            config_dir,
            model: None,
            resume: None,
            fork: None,
            last_turn: None,
            developer_instructions: None,
            config: None,
            env: BTreeMap::new(),
            limits: Limits::default(),
            permission: Some(Permission::new("on-request", "user", Sandbox::ReadOnly)),
            resume_with_defaults: false,
            transport: Transport::Stdio,
        }
    }
    /// Checks shared by both transports; launching a stdio child checks more.
    pub(crate) fn valid(&self) -> bool {
        let arg = |s: &Option<String>| {
            s.as_ref()
                .is_none_or(|s| !s.is_empty() && !s.starts_with('-'))
        };
        self.cwd.is_absolute()
            && self.cwd.is_dir()
            && self.limits.valid()
            && arg(&self.model)
            && arg(&self.resume)
            && arg(&self.fork)
            && !(self.fork.is_some() && self.resume.is_some())
            && (!self.resume_with_defaults || (self.resume.is_some() && self.permission.is_none()))
            && (self.last_turn.is_none() || self.fork.is_some())
            && self.last_turn.as_ref().is_none_or(|s| !s.is_empty())
            && self.permission.as_ref().is_none_or(Permission::valid)
    }
}
