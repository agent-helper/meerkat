//! `meerkat-host serve`: one Host instance in the foreground, the program the OS service
//! runs. It holds the instance lock, starts the Host and its local IPC, and waits for
//! SIGINT/SIGTERM/SIGHUP or for the Host to stop by itself (a committed maintenance lease);
//! then it stops serving clients, shuts the Host down within its budget and exits 0 only if
//! that went cleanly — launchd relaunches only a failed exit. It never daemonizes itself and
//! never restarts the Host in a loop; supervision is the OS service's. On Windows, which has
//! no signals, console events and the instance's stop event (set by the Task Scheduler
//! backend's explicit stop) take their place; see `console`.
//!
//! Network entries follow the saved Host settings alone: serving opens local IPC only.
//!
//! `link.sock` (the Agents' hook reports) sits beside the instance's config: for the default
//! instance that is the per-user Meerkat directory the hooks report to, so the default Host
//! owns it; an isolated `--config-dir` instance keeps its own and never takes the default
//! one. The instance lock and a live hook listener both prevent a second Host from starting.

use meerkat_host::host::{HostOptions, SHUTDOWN_BUDGET, ShutdownError, ShutdownReport, StopCause};
use meerkat_host::transport::{LocalError, LocalListener, LocalService};
use meerkat_service_manager::{
    InstanceGuard, InstancePaths, InstanceSpec, ServiceError, ServiceManager,
};
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct ServeOptions {
    /// `None`: the default instance.
    pub config_dir: Option<PathBuf>,
    /// Read the login shell's environment, as desktop does: the OS service starts with a
    /// minimal `PATH` that finds no Agent CLI. Off keeps this process's environment.
    pub login_env: bool,
    /// Run under the OS service manager (`--supervised`): a restart asked over the protocol
    /// is accepted, ending the process with [`RESTART_EXIT_CODE`].
    pub supervised: bool,
    /// How long to wait for a Host that still holds the instance (one finishing its
    /// shutdown while the next is started).
    pub lock_wait: Duration,
    pub shutdown_budget: Duration,
    /// How often to check that the endpoint still exists: temp cleanup may remove it.
    pub endpoint_check: Duration,
    /// Where the instance's runtime directory lives; `None` is the system's.
    pub runtime_base: Option<PathBuf>,
    /// Start the process's logger (once per process).
    pub logging: bool,
    /// Tests only: one folder in place of both Agents' config folders (see
    /// [`HostOptions::provider_root`]). `None` in the service.
    pub provider_root: Option<PathBuf>,
}

impl Default for ServeOptions {
    fn default() -> Self {
        Self {
            config_dir: None,
            login_env: true,
            supervised: false,
            lock_wait: Duration::from_secs(1),
            shutdown_budget: SHUTDOWN_BUDGET,
            endpoint_check: Duration::from_secs(60),
            runtime_base: None,
            logging: true,
            provider_root: None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ServeError {
    #[error(transparent)]
    Service(#[from] ServiceError),
    #[error("another Host is already running for {0}")]
    InstanceBusy(PathBuf),
    #[error("the hook socket {0} already has a listener")]
    HookSocketBusy(PathBuf),
    #[error("cannot start logging: {0}")]
    Logging(String),
    #[error("cannot start the Host: {0}")]
    Start(String),
    #[error("cannot serve local clients: {0}")]
    Listen(#[from] LocalError),
    #[error("cannot wait for signals: {0}")]
    Signals(std::io::Error),
    #[error("the Host did not stop cleanly: {0}")]
    Shutdown(#[from] ShutdownError),
}

impl ServeError {
    /// 3: the instance is someone else's; 1: anything else failed.
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::InstanceBusy(_) | Self::HookSocketBusy(_) => 3,
            _ => 1,
        }
    }
}

/// The exit status that asks the service manager to start the Host again (sysexits
/// `EX_TEMPFAIL`): non-zero, so launchd's `SuccessfulExit=false` and systemd's
/// `Restart=on-failure` relaunch it.
pub const RESTART_EXIT_CODE: u8 = 75;

/// What ends serving.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A signal, or a test standing in for one.
    Stop(i32),
    /// The service manager asked for an explicit stop (Windows: the instance's stop event).
    ServiceStop,
    /// The Host stopped taking requests by itself: a manager committed its lease.
    Committed,
    /// The Host stopped by itself for the service manager to start it again.
    Restart,
}

/// Serves until a signal or a committed lease; `Ok` only for a clean shutdown. Call it
/// before the process starts any thread, so signals reach only the serve loop.
pub fn serve(options: ServeOptions) -> Result<ShutdownReport, ServeError> {
    let (events, inbox) = mpsc::channel();
    #[cfg(unix)]
    {
        let events = events.clone();
        crate::signals::forward(move |signal| {
            let _ = events.send(Event::Stop(signal));
        })
        .map_err(ServeError::Signals)?;
    }
    #[cfg(windows)]
    {
        // Started by Task Scheduler: no window of its own stays open.
        crate::console::detach_own_console();
        let events = events.clone();
        crate::console::forward(move |signal| {
            let _ = events.send(Event::Stop(signal));
        })
        .map_err(ServeError::Signals)?;
    }
    run(options, events, inbox)
}

/// [`serve`] with the caller delivering what ends it.
pub fn run(
    options: ServeOptions,
    events: mpsc::Sender<Event>,
    inbox: mpsc::Receiver<Event>,
) -> Result<ShutdownReport, ServeError> {
    let spec = InstanceSpec::from_config_dir(options.config_dir.clone())?;
    let resolve = || match &options.runtime_base {
        Some(base) => InstancePaths::resolve_in(&spec, base),
        None => InstancePaths::resolve(&spec),
    };
    let paths = resolve()?;
    let guard = acquire(&paths, options.lock_wait)?;
    if paths.is_default {
        check_hook_socket(&paths)?;
    }
    guard.clear_stale_endpoint()?;
    // Only the instance's holder waits on its stop event.
    #[cfg(windows)]
    let stop_requests = {
        let events = events.clone();
        meerkat_service_manager::win32::StopListener::spawn(&paths.key, move || {
            let _ = events.send(Event::ServiceStop);
        })
        .map_err(ServeError::Signals)?
    };
    let _logging = if options.logging {
        Some(
            crate::logging::init(&paths.config_dir)
                .map_err(|e| ServeError::Logging(e.to_string()))?,
        )
    } else {
        None
    };
    log::info!(
        "Meerkat Host {} serving {} ({})",
        crate::version(),
        paths.config_dir.display(),
        if paths.is_default {
            "default instance"
        } else {
            "isolated instance"
        }
    );
    let mut host_options = host_options(&paths, options.login_env);
    host_options.provider_root = options.provider_root.clone();
    host_options.supervised = options.supervised;
    if options.supervised {
        host_options.service = Some(Arc::new(ManagerServiceControl {
            manager: ServiceManager::for_current_user()?,
            spec: spec.clone(),
        }));
    }
    let prepared = meerkat_host::host::prepare(host_options);
    if let Some(error) = prepared.settings_error() {
        // The Host runs with defaults and leaves the file as it is until a setting is
        // changed on purpose; clients read the error with the settings.
        log::error!("Running with default settings: {error}");
    }
    let committed = events;
    let host = prepared
        .on_stopping(move |cause| match cause {
            StopCause::Committed => {
                let _ = committed.send(Event::Committed);
            }
            StopCause::Restart => {
                let _ = committed.send(Event::Restart);
            }
            StopCause::Requested => {}
        })
        .serve()
        .map_err(ServeError::Start)?;
    let mut listeners = match bind(&paths, &host) {
        Ok(listener) => vec![listener],
        Err(error) => {
            if let Err(shutdown) = host.shutdown(options.shutdown_budget) {
                log::error!("{shutdown}");
            }
            return Err(error);
        }
    };
    log::info!("Listening on {}", paths.endpoint.display());
    if !cfg!(debug_assertions) && paths.is_default && !options.supervised {
        let _ = std::thread::Builder::new()
            .name("host-update".into())
            .spawn(|| {
                crate::update::notice(crate::version());
            });
    }
    let cause = loop {
        match inbox.recv_timeout(options.endpoint_check) {
            Ok(Event::Stop(signal)) => {
                log::info!("Signal {signal}: shutting down");
                break StopCause::Requested;
            }
            Ok(Event::ServiceStop) => {
                log::info!("Stopped through the service manager: shutting down");
                break StopCause::Requested;
            }
            Ok(Event::Committed) => {
                log::info!("Maintenance lease committed: shutting down");
                break StopCause::Committed;
            }
            Ok(Event::Restart) => {
                log::info!("Restart committed: shutting down for the service manager");
                break StopCause::Restart;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Err(error) = rebind_if_removed(&paths, &resolve, &host, &mut listeners) {
                    log::error!("Cannot listen again after the endpoint was removed: {error}");
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break StopCause::Requested,
        }
    };
    let result = match cause {
        // Asked from outside: clients see their connections close, then the Host stops.
        StopCause::Requested => {
            drop(listeners);
            host.shutdown(options.shutdown_budget)
        }
        // The committer's reply may still be on its way out: the Host stops first.
        StopCause::Committed | StopCause::Restart => {
            let result = host.shutdown(options.shutdown_budget);
            drop(listeners);
            result
        }
    };
    match &result {
        Ok(report) => log::info!("Stopped cleanly in {:?}", report.elapsed),
        Err(error) => log::error!("{error}"),
    }
    // No longer waiting on the stop event before the next Host can make it again.
    #[cfg(windows)]
    drop(stop_requests);
    // Released last: the next run starts only once this one is gone.
    drop(guard);
    Ok(result?)
}

/// The Host's registration with the service manager that runs it: the start-at-login
/// setting of this instance, which lives in the install manifest.
struct ManagerServiceControl {
    manager: ServiceManager,
    spec: InstanceSpec,
}

impl meerkat_host::ServiceControl for ManagerServiceControl {
    fn auto_start(&self) -> Result<bool, String> {
        let status = self
            .manager
            .inspect(&self.spec)
            .map_err(|e| e.to_string())?;
        Ok(status.manifest.is_some_and(|manifest| manifest.auto_start))
    }

    fn set_auto_start(&self, enabled: bool) -> Result<bool, String> {
        self.manager
            .set_auto_start(&self.spec, enabled)
            .map(|outcome| outcome.current)
            .map_err(|e| e.to_string())
    }
}

/// What the Host of `paths` starts with.
pub fn host_options(paths: &InstancePaths, login_env: bool) -> HostOptions {
    let worktree_root = match dirs::home_dir() {
        Some(home) if paths.is_default => home.join(".meerkat").join("worktrees"),
        _ => paths.config_dir.join("worktrees"),
    };
    HostOptions {
        config_dir: paths.config_dir.clone(),
        // `link.sock` beside the instance's config (see the module).
        user_dir: paths.config_dir.clone(),
        capture_login_env: login_env && cfg!(unix),
        documents: dirs::document_dir(),
        temp_dirs: meerkat_host::agent_chat::temp_dirs(),
        locale: meerkat_host::language::system_locale(),
        service_version: crate::version().into(),
        supervised: false,
        service: None,
        updates_integrations: paths.is_default,
        worktree_root,
        provider_root: None,
    }
}

/// The instance lock, waiting `wait` for a Host that is still stopping.
fn acquire(paths: &InstancePaths, wait: Duration) -> Result<InstanceGuard, ServeError> {
    let deadline = Instant::now() + wait;
    loop {
        if let Some(guard) = InstanceGuard::acquire(paths)? {
            return Ok(guard);
        }
        if Instant::now() >= deadline {
            // A desktop beside it is no clue: this one holds no Host lock.
            return Err(ServeError::InstanceBusy(paths.config_dir.clone()));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Leave a live hook socket to its current owner.
#[cfg(unix)]
fn check_hook_socket(paths: &InstancePaths) -> Result<(), ServeError> {
    let link = meerkat_host::link::socket_path(&paths.config_dir);
    match std::os::unix::net::UnixStream::connect(&link) {
        Ok(_) => Err(ServeError::HookSocketBusy(link)),
        // Absent or stale: the Host's link replaces it.
        Err(_) => Ok(()),
    }
}

#[cfg(not(unix))]
fn check_hook_socket(_paths: &InstancePaths) -> Result<(), ServeError> {
    Ok(())
}

fn bind(
    paths: &InstancePaths,
    host: &meerkat_host::host::Host,
) -> Result<LocalService, ServeError> {
    Ok(LocalListener::bind(paths, host.handle())?.spawn()?)
}

/// Listens again when the endpoint vanished (macOS removes old files from the temp folder):
/// clients connected through the old one keep their connections.
fn rebind_if_removed(
    paths: &InstancePaths,
    resolve: &impl Fn() -> Result<InstancePaths, ServiceError>,
    host: &meerkat_host::host::Host,
    listeners: &mut Vec<LocalService>,
) -> Result<(), ServeError> {
    // A Named Pipe is no file anything cleans up, and looking at its path would connect to
    // it: nothing to check on Windows.
    if cfg!(windows) || std::fs::symlink_metadata(&paths.endpoint).is_ok() {
        return Ok(());
    }
    log::warn!("{} was removed; listening again", paths.endpoint.display());
    // Recreates the private runtime directory if it went too.
    let paths = resolve()?;
    listeners.push(bind(&paths, host)?);
    Ok(())
}
