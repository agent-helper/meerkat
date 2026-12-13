//! Upgrade of a running service without linking Host or the client: the caller supplies
//! [`MaintenanceControl`] over its client connection, and the Host shuts itself down
//! under a maintenance lease. The manager never kills a Host; an OS stop stays a
//! separate, explicit user action ([`ServiceManager::stop`]).

use crate::backend::{ProcessState, ServiceId};
use crate::install::check_executable;
use crate::{
    InstallLock, InstallManifest, InstallOutcome, InstallRequest, InstanceGuard, InstancePaths,
    InstanceSpec, ReplacedProgram, ServiceError, ServiceManager,
};
use std::time::{Duration, Instant};

pub trait Clock: Send + Sync {
    fn now(&self) -> Instant;
    fn sleep(&self, duration: Duration);
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

/// Which Host process answered: its epoch from the handshake, plus its PID when known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostIncarnation {
    pub epoch: String,
    pub pid: Option<u32>,
}

/// Granted by the Host after it closed admission and found itself idle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaintenanceLease {
    pub token: String,
    pub epoch: String,
    pub generation: u64,
    /// Lifetime from the Host's grant; uncommitted leases expire and restore admission.
    pub ttl: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MaintenanceError {
    /// Running, queued or approval-pending work.
    #[error("Host is busy: {0}")]
    Busy(String),
    /// Handshake or protocol does not support managed maintenance.
    #[error("Host protocol is incompatible: {0}")]
    Incompatible(String),
    /// The Host refused (expired or stale lease, other epoch).
    #[error("Host rejected the request: {0}")]
    Rejected(String),
    /// The Host could not be reached or the reply was lost.
    #[error("Host is unavailable: {0}")]
    Unavailable(String),
}

/// The caller's client-side half of an upgrade (Host CLI and desktop implement it over
/// the standard client).
pub trait MaintenanceControl {
    /// Handshake with the running Host; `Incompatible` when it cannot do maintenance.
    fn current(&mut self) -> Result<HostIncarnation, MaintenanceError>;
    /// `prepare_shutdown(require_idle = true)`.
    fn prepare(&mut self) -> Result<MaintenanceLease, MaintenanceError>;
    fn cancel(&mut self, lease: &MaintenanceLease) -> Result<(), MaintenanceError>;
    /// `commit_shutdown`: the Host stops itself and exits normally.
    fn commit(&mut self, lease: &MaintenanceLease) -> Result<(), MaintenanceError>;
    /// Reconnects and completes the handshake with the freshly started Host.
    fn wait_ready(&mut self, timeout: Duration) -> Result<HostIncarnation, MaintenanceError>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpgradeOptions {
    /// After commit: Host cleanup budget (15 s) plus margin.
    pub exit_timeout: Duration,
    pub ready_timeout: Duration,
    pub poll_interval: Duration,
    /// Do not commit a lease that has less than this left.
    pub commit_margin: Duration,
}

impl Default for UpgradeOptions {
    fn default() -> Self {
        Self {
            exit_timeout: Duration::from_secs(25),
            ready_timeout: Duration::from_secs(30),
            poll_interval: Duration::from_millis(250),
            commit_margin: Duration::from_secs(3),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpgradeOutcome {
    Upgraded {
        from: String,
        to: String,
        ready: HostIncarnation,
    },
    AlreadyCurrent {
        version: String,
    },
    /// The service was not running: switched and left stopped.
    SwitchedOffline {
        from: String,
        to: String,
    },
}

/// The old Host was not replaced; whatever runs is still the old program.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AbortReason {
    #[error("the Host restarted before the lease was committed")]
    EpochChanged,
    #[error("the maintenance lease was about to expire")]
    LeaseExpiring,
    #[error("preparation failed: {0}")]
    PreCommit(String),
    #[error("the Host rejected the shutdown commit: {0}")]
    CommitRejected(String),
    #[error("the Host was restarted (pid {before:?} -> {after:?})")]
    HostRestarted {
        before: Option<u32>,
        after: Option<u32>,
    },
    #[error("the Host exited abnormally (code {0:?}); the supervisor restarts it")]
    ExitedAbnormally(Option<i32>),
    #[error("the Host did not exit in time; it was not killed")]
    ExitTimeout,
    #[error("the service was unloaded by someone else")]
    ServiceUnloaded,
    #[error("cannot observe the service: {0}")]
    Observe(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestoreState {
    /// Old manifest, registration and program are back and started; `ready` is its
    /// handshake.
    Restored {
        ready: Result<HostIncarnation, MaintenanceError>,
    },
    Failed(String),
}

#[derive(Debug, thiserror::Error)]
pub enum UpgradeError {
    #[error(transparent)]
    Service(#[from] ServiceError),
    /// Stop the service explicitly, then install offline.
    #[error("{0}; stop the Host explicitly and install the new version offline")]
    Incompatible(String),
    #[error("{0}; finish or stop the work first")]
    Busy(String),
    #[error("{0}")]
    Unavailable(String),
    #[error("upgrade aborted: {0}")]
    Aborted(AbortReason),
    /// Failed after the old Host exited; the old program was put back.
    #[error("upgrade failed after the Host stopped ({failure}); restore: {restore:?}")]
    RolledBack {
        failure: String,
        restore: RestoreState,
    },
}

/// Cancels the lease unless committed — covers every early return and unwinding.
struct LeaseGuard<'a> {
    control: &'a mut dyn MaintenanceControl,
    lease: Option<MaintenanceLease>,
}

impl LeaseGuard<'_> {
    fn commit(mut self) -> Result<(), MaintenanceError> {
        let lease = self.lease.take().expect("lease held until commit");
        self.control.commit(&lease)
    }
}

impl Drop for LeaseGuard<'_> {
    fn drop(&mut self) {
        if let Some(lease) = self.lease.take() {
            // A failed cancel is covered by the Host's own lease expiry.
            let _ = self.control.cancel(&lease);
        }
    }
}

fn refusal(error: MaintenanceError) -> UpgradeError {
    match error {
        MaintenanceError::Busy(reason) => UpgradeError::Busy(reason),
        MaintenanceError::Incompatible(reason) => UpgradeError::Incompatible(reason),
        other => UpgradeError::Unavailable(other.to_string()),
    }
}

impl ServiceManager {
    /// precheck → stage → lease → commit → normal exit → switch → start → readiness.
    pub fn upgrade(
        &self,
        spec: &InstanceSpec,
        request: &InstallRequest,
        control: &mut dyn MaintenanceControl,
    ) -> Result<UpgradeOutcome, UpgradeError> {
        let lock = self.root.lock()?;
        let paths = self.paths(spec)?;
        let id = ServiceId::new(&paths);
        let old = self.installed(&paths)?;
        let Some(installed) = self.root.load_program()? else {
            return Err(ServiceError::NotInstalled(paths.config_dir.clone()).into());
        };
        // The same build under another version, or another build under the same one, is
        // told apart by its contents.
        if self.root.holds(&request.source)? {
            return Ok(UpgradeOutcome::AlreadyCurrent {
                version: installed.version,
            });
        }
        check_executable(&request.source)?;
        self.ensure_unshared(&paths)?;
        let status = self.backend.status(&id)?;
        if !status.process.is_running() {
            self.ensure_instance_free(&paths)?;
            return Ok(
                match self.install_locked(&lock, &paths, request, &status)? {
                    InstallOutcome::Installed { program, .. } => UpgradeOutcome::SwitchedOffline {
                        from: installed.version,
                        to: program.version,
                    },
                    InstallOutcome::AlreadyInstalled { program, .. } => {
                        UpgradeOutcome::AlreadyCurrent {
                            version: program.version,
                        }
                    }
                },
            );
        }

        let before = control.current().map_err(refusal)?;
        let before_pid = status.process.pid().or(before.pid);
        let staged =
            self.root
                .stage_program(&lock, &request.source, &request.version, request.origin)?;
        let new = InstallManifest {
            auto_start: request.auto_start.unwrap_or(old.auto_start),
            ..old.clone()
        };

        // The lease may have been granted at any moment of the call: count from before.
        let asked = self.clock.now();
        let lease = control.prepare().map_err(refusal)?;
        let expires = asked + lease.ttl;
        let epoch_matches = lease.epoch == before.epoch;
        let guard = LeaseGuard {
            control: &mut *control,
            lease: Some(lease),
        };
        if !epoch_matches {
            return Err(UpgradeError::Aborted(AbortReason::EpochChanged));
        }
        match self.backend.status(&id) {
            Err(error) => {
                return Err(UpgradeError::Aborted(AbortReason::PreCommit(
                    error.to_string(),
                )));
            }
            Ok(now) if now.process.pid() != before_pid || !now.process.is_running() => {
                return Err(UpgradeError::Aborted(AbortReason::HostRestarted {
                    before: before_pid,
                    after: now.process.pid(),
                }));
            }
            Ok(_) => {}
        }
        if self.clock.now() + self.options.commit_margin >= expires {
            return Err(UpgradeError::Aborted(AbortReason::LeaseExpiring));
        }
        match guard.commit() {
            Ok(()) => {}
            // A lost reply may still have committed: the exit observation decides.
            Err(MaintenanceError::Unavailable(_)) => {}
            Err(error) => {
                return Err(UpgradeError::Aborted(AbortReason::CommitRejected(
                    error.to_string(),
                )));
            }
        }

        self.wait_for_exit(&id, before_pid)?;
        // Holding the instance lock proves no Host (old or relaunched) is running while
        // the program is switched.
        let Some(instance) = InstanceGuard::acquire(&paths)? else {
            return Err(UpgradeError::Aborted(AbortReason::HostRestarted {
                before: before_pid,
                after: None,
            }));
        };
        let replaced = match staged.commit(&lock) {
            Ok(replaced) => replaced,
            Err(error) => {
                drop(instance);
                return Err(self.restore(&lock, &paths, &old, None, control, error.to_string()));
            }
        };
        if let Err(error) = self.switch(&lock, &paths, Some(&old), &new, &status) {
            drop(instance);
            let failure = error.to_string();
            return Err(self.restore(&lock, &paths, &old, Some(replaced), control, failure));
        }
        drop(instance);
        if let Err(error) = self.backend.start(&id) {
            let failure = error.to_string();
            return Err(self.restore(&lock, &paths, &old, Some(replaced), control, failure));
        }
        let failure = match control.wait_ready(self.options.ready_timeout) {
            Ok(ready) if ready.epoch != before.epoch => {
                replaced.finish();
                return Ok(UpgradeOutcome::Upgraded {
                    from: installed.version,
                    to: request.version.clone(),
                    ready,
                });
            }
            Ok(ready) => format!("ready Host still reports old epoch {}", ready.epoch),
            Err(error) => error.to_string(),
        };
        // The new Host never became ready, so it accepted no work: stopping it is safe.
        let failure = match self.backend.stop(&id) {
            Ok(()) => failure,
            Err(error) => format!("{failure}; stopping the new Host failed: {error}"),
        };
        Err(self.restore(&lock, &paths, &old, Some(replaced), control, failure))
    }

    fn wait_for_exit(&self, id: &ServiceId, before_pid: Option<u32>) -> Result<(), UpgradeError> {
        let deadline = self.clock.now() + self.options.exit_timeout;
        loop {
            let status = self
                .backend
                .status(id)
                .map_err(|error| UpgradeError::Aborted(AbortReason::Observe(error.to_string())))?;
            match status.process {
                ProcessState::Running { pid } if pid == before_pid => {}
                ProcessState::Running { pid } => {
                    return Err(UpgradeError::Aborted(AbortReason::HostRestarted {
                        before: before_pid,
                        after: pid,
                    }));
                }
                ProcessState::Stopped { last_exit: Some(0) } => return Ok(()),
                ProcessState::Stopped { last_exit } => {
                    return Err(UpgradeError::Aborted(AbortReason::ExitedAbnormally(
                        last_exit,
                    )));
                }
                ProcessState::NotLoaded => {
                    return Err(UpgradeError::Aborted(AbortReason::ServiceUnloaded));
                }
            }
            if self.clock.now() >= deadline {
                return Err(UpgradeError::Aborted(AbortReason::ExitTimeout));
            }
            self.clock.sleep(self.options.poll_interval);
        }
    }

    /// Puts the old program (when it was replaced), manifest and registration back and
    /// starts the old program.
    fn restore(
        &self,
        lock: &InstallLock,
        paths: &InstancePaths,
        old: &InstallManifest,
        replaced: Option<ReplacedProgram>,
        control: &mut dyn MaintenanceControl,
        failure: String,
    ) -> UpgradeError {
        let id = ServiceId::new(paths);
        let restored = replaced
            .map_or(Ok(()), ReplacedProgram::restore)
            .and_then(|()| self.root.save_manifest(lock, old))
            .and_then(|()| self.backend.register(&self.definition(paths, old)))
            .and_then(|()| self.backend.start(&id));
        let restore = match restored {
            Ok(()) => RestoreState::Restored {
                ready: control.wait_ready(self.options.ready_timeout),
            },
            Err(error) => RestoreState::Failed(error.to_string()),
        };
        UpgradeError::RolledBack { failure, restore }
    }
}
