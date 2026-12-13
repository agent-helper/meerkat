use crate::{InstancePaths, ServiceError};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Names one instance's OS service; the label is derived, never stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceId {
    pub key: String,
    /// The default instance gets a stable, key-free label.
    pub is_default: bool,
}

impl ServiceId {
    pub fn new(paths: &InstancePaths) -> Self {
        Self {
            key: paths.key.clone(),
            is_default: paths.is_default,
        }
    }
}

/// What the OS supervisor runs: `<executable> serve --config-dir <config_dir>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceDefinition {
    pub id: ServiceId,
    /// The installed copy in the install root's `bin/`, the same across upgrades — never
    /// an app bundle or download path.
    pub executable: PathBuf,
    pub config_dir: PathBuf,
    pub auto_start: bool,
}

impl ServiceDefinition {
    pub fn arguments(&self) -> Vec<OsString> {
        vec![
            "serve".into(),
            "--config-dir".into(),
            self.config_dir.clone().into_os_string(),
            // The service manager starts the Host again after a restart exit.
            "--supervised".into(),
        ]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessState {
    /// Not loaded into the supervisor this session.
    NotLoaded,
    /// Loaded, not running. `last_exit` is the last exit code when known.
    Stopped {
        last_exit: Option<i32>,
    },
    Running {
        pid: Option<u32>,
    },
}

impl ProcessState {
    pub fn is_running(&self) -> bool {
        matches!(self, Self::Running { .. })
    }

    pub fn pid(&self) -> Option<u32> {
        match self {
            Self::Running { pid } => *pid,
            _ => None,
        }
    }
}

/// OS view of a service. It says what the process is doing, never whether the Host is
/// idle; only the Host's maintenance lease answers that.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceStatus {
    /// A service definition exists.
    pub registered: bool,
    /// The supervisor will start it at login.
    pub auto_start: bool,
    pub process: ProcessState,
}

/// One OS supervisor. Each call is a single structured operation; ordering, locking and
/// rollback live in [`crate::ServiceManager`].
pub trait ServiceBackend: Send + Sync {
    /// Writes or replaces the definition without starting or stopping anything. A loaded
    /// but idle job picks up the new definition on its next start; a running job keeps
    /// its current program until it exits.
    fn register(&self, definition: &ServiceDefinition) -> Result<(), ServiceError>;
    /// Stops the job if loaded and removes its definition.
    fn unregister(&self, id: &ServiceId) -> Result<(), ServiceError>;
    /// Starts the registered definition; a running job is left alone.
    fn start(&self, id: &ServiceId) -> Result<(), ServiceError>;
    /// Explicit OS stop: graceful signal, and the supervisor must not relaunch it.
    fn stop(&self, id: &ServiceId) -> Result<(), ServiceError>;
    fn status(&self, id: &ServiceId) -> Result<ServiceStatus, ServiceError>;
    /// Changes start-at-login only; the running state is untouched.
    fn set_auto_start(&self, id: &ServiceId, enabled: bool) -> Result<(), ServiceError>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandOutput {
    /// `None` when terminated by a signal.
    pub status: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// Runs one OS tool with an argument array; never through a shell.
pub trait CommandRunner: Send + Sync {
    fn run(&self, program: &Path, args: &[OsString]) -> std::io::Result<CommandOutput>;
}

/// The real runner: `std::process::Command` with separate arguments.
pub struct SystemRunner;

impl CommandRunner for SystemRunner {
    fn run(&self, program: &Path, args: &[OsString]) -> std::io::Result<CommandOutput> {
        let output = std::process::Command::new(program)
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()?;
        Ok(CommandOutput {
            status: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}
