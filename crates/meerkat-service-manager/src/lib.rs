//! Host instance identity, locks, endpoints, the managed install manifest, OS service
//! backends and upgrade orchestration. Shared by desktop and the Host CLI; it never
//! links Host core or the client, and never runs sessions.

mod backend;
mod install;
mod instance;
mod linux;
mod macos;
mod manifest;
mod paths;
pub mod testing;
pub mod trusted_directories;
mod upgrade;
#[cfg(windows)]
pub mod win32;
mod windows;

pub use backend::{
    CommandOutput, CommandRunner, ProcessState, ServiceBackend, ServiceDefinition, ServiceId,
    ServiceStatus, SystemRunner,
};
pub use install::{
    AutoStartOutcome, ExecutableState, InstallOutcome, InstallRequest, InstanceStatus,
    ServiceManager, StartOutcome, StopOutcome, UninstallOutcome,
};
pub use instance::InstanceGuard;
pub use linux::{SystemdUserBackend, SystemdUserLayout};
pub use macos::{LaunchAgentBackend, LaunchAgentLayout};
pub use manifest::{
    InstallLock, InstallManifest, InstallRoot, InstallSource, InstalledProgram, ReplacedProgram,
    StagedProgram,
};
pub use paths::{InstancePaths, InstanceSpec, tree_name};
pub use upgrade::{
    AbortReason, Clock, HostIncarnation, MaintenanceControl, MaintenanceError, MaintenanceLease,
    RestoreState, SystemClock, UpgradeError, UpgradeOptions, UpgradeOutcome,
};
pub use windows::{StopRequest, TaskSchedulerBackend, TaskSchedulerLayout, stop_event_name};

#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },
    #[error("runtime directory {0} is not a private directory owned by this user")]
    UnsafeRuntimeDir(std::path::PathBuf),
    #[error("{0} is not a socket owned by this user; refusing to remove it")]
    ForeignEndpoint(std::path::PathBuf),
    #[error("invalid Host version {0:?}")]
    InvalidVersion(String),
    #[error("install manifest {path} is invalid: {message}")]
    InvalidManifest {
        path: std::path::PathBuf,
        message: String,
    },
    #[error("cannot locate the user {0} directory")]
    NoUserDirectory(&'static str),
    #[error("unsupported on this platform: {0}")]
    Unsupported(&'static str),
    #[error("no Host is installed for {0}")]
    NotInstalled(std::path::PathBuf),
    #[error("service {0} is not registered")]
    NotRegistered(String),
    #[error("installed Host {path} cannot run: {reason}")]
    ExecutableUnavailable {
        path: std::path::PathBuf,
        reason: String,
    },
    #[error("Host {installed} is running; use upgrade to switch to {requested}")]
    UpgradeRequired {
        installed: String,
        requested: String,
    },
    #[error("a Host outside the service is running for {0}")]
    HostRunningOutsideService(std::path::PathBuf),
    /// Every instance runs the one installed program.
    #[error(
        "the installed Host program also runs for {}; stop those instances first",
        listed(.0)
    )]
    ProgramInUse(Vec<std::path::PathBuf>),
    #[error("cannot write service definition: {0}")]
    InvalidDefinition(String),
    #[error("service {operation} failed: {message}")]
    Backend {
        operation: &'static str,
        message: String,
    },
    #[error("{error}; restoring the previous install also failed: {rollback}")]
    RollbackFailed {
        error: Box<ServiceError>,
        rollback: Box<ServiceError>,
    },
}

fn listed(paths: &[std::path::PathBuf]) -> String {
    let paths: Vec<_> = paths
        .iter()
        .map(|path| path.display().to_string())
        .collect();
    paths.join(", ")
}

pub(crate) fn io(context: impl std::fmt::Display) -> impl FnOnce(std::io::Error) -> ServiceError {
    let context = context.to_string();
    move |source| ServiceError::Io { context, source }
}
