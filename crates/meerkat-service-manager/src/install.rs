use crate::backend::{ServiceBackend, ServiceDefinition, ServiceId, ServiceStatus};
use crate::upgrade::{Clock, SystemClock, UpgradeOptions};
use crate::{
    InstallLock, InstallManifest, InstallRoot, InstallSource, InstalledProgram, InstanceGuard,
    InstancePaths, InstanceSpec, ReplacedProgram, ServiceError,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The one management entry point desktop and the Host CLI share. Every operation takes
/// the instance spec and serializes with other installers through `install.lock`.
pub struct ServiceManager {
    pub(crate) root: InstallRoot,
    pub(crate) backend: Box<dyn ServiceBackend>,
    runtime_base: Option<PathBuf>,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) options: UpgradeOptions,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallRequest {
    /// Program to copy in (app bundle or CLI download); never registered directly.
    pub source: PathBuf,
    pub version: String,
    pub origin: InstallSource,
    /// Applies when a new manifest is written; `None` keeps the previous setting
    /// (off for a first install). Use `set_auto_start` to change it otherwise.
    pub auto_start: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallOutcome {
    Installed {
        manifest: InstallManifest,
        program: InstalledProgram,
        previous: Option<InstallManifest>,
    },
    /// The same program is installed and this instance registered; nothing changed.
    AlreadyInstalled {
        manifest: InstallManifest,
        program: InstalledProgram,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartOutcome {
    /// Asked the supervisor to start it; readiness is the caller's handshake.
    Started {
        pid: Option<u32>,
    },
    AlreadyRunning {
        pid: Option<u32>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopOutcome {
    Stopped,
    NotRunning,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AutoStartOutcome {
    pub previous: bool,
    pub current: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UninstallOutcome {
    Removed { was_running: bool },
    NotInstalled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExecutableState {
    Ready,
    Unavailable(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstanceStatus {
    pub paths: InstancePaths,
    pub manifest: Option<InstallManifest>,
    /// The program every instance runs, installed for this one or another.
    pub program: Option<InstalledProgram>,
    /// `None` when this instance is not installed.
    pub executable: Option<ExecutableState>,
    pub service: ServiceStatus,
}

impl ServiceManager {
    pub fn new(root: InstallRoot, backend: Box<dyn ServiceBackend>) -> Self {
        Self {
            root,
            backend,
            runtime_base: None,
            clock: Arc::new(SystemClock),
            options: UpgradeOptions::default(),
        }
    }

    /// Where endpoint directories live; tests pass a temporary directory.
    pub fn with_runtime_base(mut self, runtime_base: PathBuf) -> Self {
        self.runtime_base = Some(runtime_base);
        self
    }

    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    pub fn with_upgrade_options(mut self, options: UpgradeOptions) -> Self {
        self.options = options;
        self
    }

    /// The default install root with this platform's user service backend.
    pub fn for_current_user() -> Result<Self, ServiceError> {
        #[cfg(target_os = "macos")]
        {
            let root = InstallRoot::default_root()?;
            let backend = crate::macos::LaunchAgentBackend::for_current_user(root.path())?;
            Ok(Self::new(root, Box::new(backend)))
        }
        #[cfg(target_os = "linux")]
        {
            let root = InstallRoot::default_root()?;
            let backend = crate::linux::SystemdUserBackend::for_current_user()?;
            Ok(Self::new(root, Box::new(backend)))
        }
        #[cfg(windows)]
        {
            let root = InstallRoot::default_root()?;
            let backend = crate::windows::TaskSchedulerBackend::for_current_user(root.path())?;
            Ok(Self::new(root, Box::new(backend)))
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        {
            Err(ServiceError::Unsupported(
                "no user service backend exists for this platform",
            ))
        }
    }

    pub fn inspect(&self, spec: &InstanceSpec) -> Result<InstanceStatus, ServiceError> {
        let paths = self.paths(spec)?;
        let manifest = self.root.load_manifest(&paths.key)?;
        let program = self.root.load_program()?;
        let executable =
            manifest
                .as_ref()
                .map(|_| match check_executable(&self.root.executable()) {
                    Ok(()) => ExecutableState::Ready,
                    Err(error) => ExecutableState::Unavailable(error.to_string()),
                });
        let service = self.backend.status(&ServiceId::new(&paths))?;
        Ok(InstanceStatus {
            paths,
            manifest,
            program,
            executable,
            service,
        })
    }

    /// Installs the program unless the same one is installed, and registers this
    /// instance, without starting. Another program replaces the installed one only while
    /// no instance runs it: this one running needs [`ServiceManager::upgrade`], another
    /// one running is refused.
    pub fn install(
        &self,
        spec: &InstanceSpec,
        request: &InstallRequest,
    ) -> Result<InstallOutcome, ServiceError> {
        let lock = self.root.lock()?;
        let paths = self.paths(spec)?;
        let status = self.backend.status(&ServiceId::new(&paths))?;
        self.install_locked(&lock, &paths, request, &status)
    }

    pub(crate) fn install_locked(
        &self,
        lock: &InstallLock,
        paths: &InstancePaths,
        request: &InstallRequest,
        status: &ServiceStatus,
    ) -> Result<InstallOutcome, ServiceError> {
        check_executable(&request.source)?;
        let previous = self.root.load_manifest(&paths.key)?;
        let (program, replaced) = match self.root.load_program()? {
            Some(program) if self.root.holds(&request.source)? => {
                if let Some(previous) = previous {
                    if !status.registered {
                        self.backend.register(&self.definition(paths, &previous))?;
                    }
                    return Ok(InstallOutcome::AlreadyInstalled {
                        manifest: previous,
                        program,
                    });
                }
                (program, None)
            }
            installed => {
                if let Some(installed) = installed
                    && status.process.is_running()
                {
                    return Err(ServiceError::UpgradeRequired {
                        installed: installed.version,
                        requested: request.version.clone(),
                    });
                }
                self.ensure_unshared(paths)?;
                let staged = self.root.stage_program(
                    lock,
                    &request.source,
                    &request.version,
                    request.origin,
                )?;
                let program = staged.program().clone();
                (program, Some(staged.commit(lock)?))
            }
        };
        let manifest = InstallManifest {
            instance_key: paths.key.clone(),
            config_dir: paths.config_dir.clone(),
            is_default: paths.is_default,
            auto_start: request
                .auto_start
                .or(previous.as_ref().map(|m| m.auto_start))
                .unwrap_or(false),
        };
        if let Err(error) = self.switch(lock, paths, previous.as_ref(), &manifest, status) {
            return Err(match replaced.map(ReplacedProgram::restore) {
                Some(Err(rollback)) => ServiceError::RollbackFailed {
                    error: Box::new(error),
                    rollback: Box::new(rollback),
                },
                _ => error,
            });
        }
        if let Some(replaced) = replaced {
            replaced.finish();
        }
        Ok(InstallOutcome::Installed {
            manifest,
            program,
            previous,
        })
    }

    /// Saves `manifest` and registers it; on failure puts the previous manifest and
    /// registration back.
    pub(crate) fn switch(
        &self,
        lock: &InstallLock,
        paths: &InstancePaths,
        previous: Option<&InstallManifest>,
        manifest: &InstallManifest,
        status_before: &ServiceStatus,
    ) -> Result<(), ServiceError> {
        let result = self
            .root
            .save_manifest(lock, manifest)
            .and_then(|()| self.backend.register(&self.definition(paths, manifest)));
        let Err(error) = result else {
            return Ok(());
        };
        let rollback = match previous {
            Some(previous) => self
                .root
                .save_manifest(lock, previous)
                .and_then(|()| self.backend.register(&self.definition(paths, previous))),
            None => self.root.uninstall(lock, &paths.key).and_then(|()| {
                // Only clean up a registration this call created.
                if status_before.registered {
                    Ok(())
                } else {
                    self.backend.unregister(&ServiceId::new(paths))
                }
            }),
        };
        Err(match rollback {
            Ok(()) => error,
            Err(rollback) => ServiceError::RollbackFailed {
                error: Box::new(error),
                rollback: Box::new(rollback),
            },
        })
    }

    pub fn start(&self, spec: &InstanceSpec) -> Result<StartOutcome, ServiceError> {
        let _lock = self.root.lock()?;
        let paths = self.paths(spec)?;
        self.start_locked(&paths)
    }

    pub(crate) fn start_locked(&self, paths: &InstancePaths) -> Result<StartOutcome, ServiceError> {
        let manifest = self.installed(paths)?;
        check_executable(&self.root.executable())?;
        let id = ServiceId::new(paths);
        let status = self.backend.status(&id)?;
        if status.process.is_running() {
            return Ok(StartOutcome::AlreadyRunning {
                pid: status.process.pid(),
            });
        }
        self.ensure_instance_free(paths)?;
        if !status.registered {
            self.backend.register(&self.definition(paths, &manifest))?;
        }
        self.backend.start(&id)?;
        Ok(StartOutcome::Started {
            pid: self.backend.status(&id)?.process.pid(),
        })
    }

    /// Explicit OS stop (graceful signal, not relaunched). Callers offer it as a user
    /// choice: running tasks are cancelled by the Host's shutdown.
    pub fn stop(&self, spec: &InstanceSpec) -> Result<StopOutcome, ServiceError> {
        let _lock = self.root.lock()?;
        let paths = self.paths(spec)?;
        let id = ServiceId::new(&paths);
        let process = self.backend.status(&id)?.process;
        match process {
            crate::ProcessState::NotLoaded => Ok(StopOutcome::NotRunning),
            crate::ProcessState::Stopped { .. } => {
                // Unload the idle job too, so it cannot be relaunched.
                self.backend.stop(&id)?;
                Ok(StopOutcome::NotRunning)
            }
            crate::ProcessState::Running { .. } => {
                self.backend.stop(&id)?;
                Ok(StopOutcome::Stopped)
            }
        }
    }

    /// Start at login only; never starts or stops the process.
    pub fn set_auto_start(
        &self,
        spec: &InstanceSpec,
        enabled: bool,
    ) -> Result<AutoStartOutcome, ServiceError> {
        let lock = self.root.lock()?;
        let paths = self.paths(spec)?;
        let manifest = self.installed(&paths)?;
        let id = ServiceId::new(&paths);
        let previous = manifest.auto_start;
        if !self.backend.status(&id)?.registered {
            self.backend.register(&self.definition(&paths, &manifest))?;
        }
        self.backend.set_auto_start(&id, enabled)?;
        let updated = InstallManifest {
            auto_start: enabled,
            ..manifest
        };
        if let Err(error) = self.root.save_manifest(&lock, &updated) {
            return Err(match self.backend.set_auto_start(&id, previous) {
                Ok(()) => error,
                Err(rollback) => ServiceError::RollbackFailed {
                    error: Box::new(error),
                    rollback: Box::new(rollback),
                },
            });
        }
        Ok(AutoStartOutcome {
            previous,
            current: enabled,
        })
    }

    /// Removes the registration (stopping it) and the manifest. Host data in the config
    /// directory and the installed program stay.
    pub fn uninstall(&self, spec: &InstanceSpec) -> Result<UninstallOutcome, ServiceError> {
        let lock = self.root.lock()?;
        let paths = self.paths(spec)?;
        let id = ServiceId::new(&paths);
        let manifest = self.root.load_manifest(&paths.key)?;
        let status = self.backend.status(&id)?;
        if manifest.is_none()
            && !status.registered
            && status.process == crate::ProcessState::NotLoaded
        {
            return Ok(UninstallOutcome::NotInstalled);
        }
        self.backend.unregister(&id)?;
        self.root.uninstall(&lock, &paths.key)?;
        Ok(UninstallOutcome::Removed {
            was_running: status.process.is_running(),
        })
    }

    /// The instance's paths (its config folder and private endpoint folder are created);
    /// asks no OS tool, unlike [`ServiceManager::inspect`].
    pub fn paths(&self, spec: &InstanceSpec) -> Result<InstancePaths, ServiceError> {
        match &self.runtime_base {
            Some(base) => InstancePaths::resolve_in(spec, base),
            None => InstancePaths::resolve(spec),
        }
    }

    pub(crate) fn installed(&self, paths: &InstancePaths) -> Result<InstallManifest, ServiceError> {
        self.root
            .load_manifest(&paths.key)?
            .ok_or_else(|| ServiceError::NotInstalled(paths.config_dir.clone()))
    }

    /// A Host outside the service (foreground `serve`) holds the instance lock; starting
    /// the service would only make it fail and be relaunched.
    pub(crate) fn ensure_instance_free(&self, paths: &InstancePaths) -> Result<(), ServiceError> {
        match InstanceGuard::acquire(paths)? {
            Some(_guard) => Ok(()),
            None => Err(ServiceError::HostRunningOutsideService(
                paths.config_dir.clone(),
            )),
        }
    }

    /// The program is every instance's: replacing it is refused while another one runs
    /// it, whose next start would otherwise skip its own handover.
    pub(crate) fn ensure_unshared(&self, paths: &InstancePaths) -> Result<(), ServiceError> {
        let mut running = Vec::new();
        for other in self.root.manifests()? {
            if other.instance_key == paths.key {
                continue;
            }
            let id = ServiceId {
                key: other.instance_key,
                is_default: other.is_default,
            };
            if self.backend.status(&id)?.process.is_running() {
                running.push(other.config_dir);
            }
        }
        if running.is_empty() {
            Ok(())
        } else {
            Err(ServiceError::ProgramInUse(running))
        }
    }

    pub(crate) fn definition(
        &self,
        paths: &InstancePaths,
        manifest: &InstallManifest,
    ) -> ServiceDefinition {
        ServiceDefinition {
            id: ServiceId::new(paths),
            executable: self.root.executable(),
            config_dir: manifest.config_dir.clone(),
            auto_start: manifest.auto_start,
        }
    }
}

/// The installed program must exist and be runnable; there is no fallback copy.
pub(crate) fn check_executable(path: &Path) -> Result<(), ServiceError> {
    let unavailable = |reason: String| ServiceError::ExecutableUnavailable {
        path: path.to_owned(),
        reason,
    };
    let meta = std::fs::metadata(path).map_err(|error| unavailable(error.to_string()))?;
    if !meta.is_file() {
        return Err(unavailable("not a regular file".into()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return Err(unavailable("not executable".into()));
        }
    }
    Ok(())
}
