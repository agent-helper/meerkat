//! Bringing up this machine's Host service for the desktop.
//!
//! The order follows the service design (安装、发现与默认实例): connect to the service that
//! is running; when nothing answers, report what is missing (no installed Host) or start the
//! installed service when the user's launch setting asks for it, and wait until it answers.
//! State prepares the bundled Host on first use in production; later losses require explicit repair. A Host that
//! answers with another protocol is reported and never replaced or run beside; a start that
//! fails is reported, never retried with another copy. Start at login goes through the shared
//! service manager; the Host's business settings never do: they are protocol requests to the
//! running Host (see `hosts`).
//!
//! The desktop never runs a Host itself, and quitting it only disconnects (unless the user
//! chose to stop the service on quit): the service keeps running until it is stopped.

use crate::host_package::{HostPackage, StagedFile};
use meerkat_client::maintenance::{LocalMaintenance, StopError, StopOptions, Stopped};
use meerkat_client::{Client, ClientError, ClientOptions, Endpoint};
use meerkat_protocol::view::{HostId, ServiceWelcome};
use meerkat_service_manager::{
    AutoStartOutcome, ExecutableState, InstallOutcome, InstallRequest, InstallSource,
    InstanceGuard, InstancePaths, InstanceSpec, MaintenanceControl, RestoreState, ServiceError,
    ServiceManager, StartOutcome, UpgradeError, UpgradeOutcome,
};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

/// Whether the desktop uses this machine's Host at all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LocalHostPolicy {
    /// Connect to the local Host service, starting it when it is stopped and the launch
    /// setting is on.
    #[default]
    Managed,
    /// Only remote Hosts: nothing local is inspected, installed or started. Chosen in
    /// Settings → Hosts (`Config::use_local_host`), from the next start.
    RemoteOnly,
}

/// What is asked of the local Host service's installation. Business settings are not here:
/// they go to the running Host as protocol requests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocalSetupAction {
    /// Connect, starting the installed service first when nothing answers and the launch
    /// setting is on.
    Connect,
    /// Start the installed service and connect, whatever the launch setting says: an
    /// explicit ask.
    Start,
    /// Start the service at login, or not: an installation setting kept by the manager.
    SetAutoStart(bool),
    /// Install the staged Host program as this instance's service, then start it.
    Install(HostPackage),
    /// Replace the running Host with the staged program: the Host drains under a
    /// maintenance lease, which refuses while work runs unless `cancel_running`.
    Upgrade {
        package: HostPackage,
        cancel_running: bool,
    },
    /// Replace a Host that speaks an older protocol revision (it cannot do maintenance):
    /// stopped through the OS, switched offline, started again.
    Replace(HostPackage),
    /// Stop the service's Host: it drains under a maintenance lease, which refuses while
    /// work runs unless `cancel_running`.
    Stop { cancel_running: bool },
    /// Stop, then start it again and connect.
    Restart { cancel_running: bool },
}

/// What waits for the user's word when the Host is busy.
#[cfg_attr(
    windows,
    allow(
        clippy::large_enum_variant,
        reason = "The Windows package includes a hook, and only one request is pending."
    )
)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pending {
    Upgrade(HostPackage),
    Stop,
    Restart,
}

/// What a finished install or update tells beside the connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetupNotice {
    Upgraded { from: String, to: String },
    AlreadyCurrent,
}

/// Where bringing the local Host up stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupStep {
    Connecting,
    Installing,
    /// Replacing the Host program (draining the running Host first).
    Updating,
    Stopping,
    Starting,
    WaitingReady,
}

/// Why the local Host could not be brought up. Each is shown as it is; none is retried
/// with another copy of the Host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetupFailure {
    Inspect(String),
    Start(String),
    /// The installed program is missing or cannot run; nothing else is started in its
    /// place.
    ExecutableUnavailable(String),
    /// It was started, or runs already, but did not answer in time.
    NotReady(String),
    /// The desktop's own worker could not run.
    Worker(String),
    /// The Host program could not be installed.
    Install(String),
    /// The Host program could not be replaced; the previous one was left or put back.
    Upgrade(String),
    /// The new program failed after the previous Host stopped, and the previous program was
    /// put back and started; `ready`: whether it answered then (`Err`: why not).
    RolledBack {
        failure: String,
        ready: Result<(), String>,
    },
    /// The Host could not be stopped.
    Stop(String),
}

/// The local Host's setup as the desktop shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LocalSetup {
    #[default]
    NotStarted,
    /// Remote only: the local Host is not used.
    Skipped,
    Working(SetupStep),
    /// No Host is installed for this instance; State decides whether first-use preparation is needed.
    NotInstalled,
    /// A Host is installed but not running, and it was not started (the launch setting is
    /// off).
    Stopped,
    /// The Host there speaks another protocol revision; it is left as it is.
    Mismatch {
        host_revision: u32,
        host_version: String,
    },
    /// Connected; `installed` / `started`: this desktop installed or started the service.
    Ready {
        host_id: HostId,
        installed: bool,
        started: bool,
    },
    Failed(SetupFailure),
    /// The Host there speaks another protocol; it is left as it is.
    Incompatible(String),
    /// The Host runs work and was not stopped or replaced; the user decides whether to
    /// cancel it. `reasons` are the Host's own words for what keeps it busy.
    Busy {
        pending: Pending,
        reasons: Vec<String>,
    },
}

/// What the worker reports of local setup.
#[derive(Clone, Debug)]
pub enum LocalSetupEvent {
    Progress(SetupStep),
    Connected {
        welcome: ServiceWelcome,
        installed: bool,
        started: bool,
    },
    Failed(SetupFailure),
    Incompatible(String),
    NotInstalled,
    Stopped,
    Mismatch {
        host_revision: u32,
        host_version: String,
    },
    Busy {
        pending: Pending,
        reasons: Vec<String>,
    },
    /// The Host program was replaced (after [`LocalSetupEvent::Connected`] to the new run).
    Upgraded {
        from: String,
        to: String,
    },
    /// The staged program is the one installed already.
    AlreadyCurrent,
    /// The staged package was installed: its staging directory is gone. Names the package
    /// (`None`: the action named none), so only that package's offer is retired.
    PackageConsumed(Option<StagedFile>),
    /// Whether the service starts at login, as the manager keeps it: read once as the
    /// service is brought up, and after each change asked of it.
    AutoStart(Result<bool, String>),
    /// Something answers at the instance's endpoint while it showed as not installed or not
    /// running (a foreground `serve`, or a service started from a terminal): State brings
    /// it up.
    Appeared,
}

/// Where a development build finds a Host program to install from a file: `MEERKAT_HOST_SOURCE`,
/// else `meerkat-host` beside this program. Normal release builds have none (`None`): the
/// Host comes from a release download.
#[cfg(any(test, feature = "diagnostics"))]
pub fn dev_source() -> Option<PathBuf> {
    if !cfg!(any(debug_assertions, feature = "diagnostics")) {
        return None;
    }
    if let Some(path) = std::env::var_os("MEERKAT_HOST_SOURCE").filter(|path| !path.is_empty()) {
        return Some(PathBuf::from(path));
    }
    let program = std::env::current_exe().ok()?;
    let name = if cfg!(windows) {
        "meerkat-host.exe"
    } else {
        "meerkat-host"
    };
    Some(program.parent()?.join(name))
}

/// The Host delivered beside the desktop executable. Only development builds may
/// override this with MEERKAT_HOST_SOURCE; release bundles have one fixed source.
pub fn bundled_source() -> Option<PathBuf> {
    let program = std::env::current_exe().ok()?;
    source_beside(
        &program,
        cfg!(any(debug_assertions, feature = "diagnostics")),
        std::env::var_os("MEERKAT_HOST_SOURCE").map(PathBuf::from),
    )
}

fn source_beside(
    program: &Path,
    development: bool,
    override_path: Option<PathBuf>,
) -> Option<PathBuf> {
    if development && let Some(path) = override_path.filter(|p| !p.as_os_str().is_empty()) {
        return Some(path);
    }
    Some(program.parent()?.join(if cfg!(windows) {
        "meerkat-host.exe"
    } else {
        "meerkat-host"
    }))
}

/// The command that runs `spec`'s Host in the foreground from this repository, for a
/// development build to tell while none answers; `None` in a release build.
pub fn dev_command(spec: &InstanceSpec) -> Option<String> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let mut command = "cargo run -p meerkat-host-cli -- serve".to_owned();
    let own = InstanceSpec::for_build().ok().map(|own| own.config_dir);
    if own.as_ref() != Some(&spec.config_dir) {
        command.push_str(" --config-dir ");
        command.push_str(&shell_quoted(&spec.config_dir.to_string_lossy()));
    }
    Some(command)
}

/// `text` as one argument of the platform's shell: single quotes on Unix (a quote inside
/// closes, escapes and reopens them), double quotes on Windows.
fn shell_quoted(text: &str) -> String {
    if cfg!(windows) {
        format!("\"{text}\"")
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

pub type ConnectFuture = Pin<Box<dyn Future<Output = Result<Client, ClientError>> + Send>>;
/// One connection attempt to the instance at these paths, handshake included.
pub type ConnectFn = Arc<dyn Fn(InstancePaths) -> ConnectFuture + Send + Sync>;

/// The real local IPC connection.
pub fn local_connect(options: ClientOptions) -> ConnectFn {
    Arc::new(move |paths| Box::pin(Client::connect(Endpoint::Local(paths), options.clone())))
}

/// What local setup works with. The manager's calls block (install lock, OS tool), so they
/// run on the worker runtime's blocking pool.
#[derive(Clone)]
pub struct SetupEnv {
    pub manager: Arc<ServiceManager>,
    pub spec: InstanceSpec,
    pub connect: ConnectFn,
    /// How long a started service may take to answer.
    pub ready_timeout: Duration,
    /// Between connection attempts while waiting for it.
    pub ready_retry: Duration,
    /// Between attempts to reach a Host that is not installed or not running, until one
    /// answers ([`until_answering`]).
    pub watch_retry: Duration,
    /// Whether a stopped, installed service is started by bring-up (the user's launch
    /// setting). An explicit [`start_local`] ignores it.
    pub launch: bool,
    /// How the Host is asked to drain and stop.
    pub maintenance: MaintenanceEnv,
    /// How long a Host told to stop through the OS may take to release its instance.
    pub exit_timeout: Duration,
}

/// The caller's half of a managed shutdown for a Host at these paths; `true`: cancel
/// running work.
pub type ControlFactory = Arc<
    dyn Fn(InstancePaths, bool) -> Result<Box<dyn MaintenanceControl + Send>, String> + Send + Sync,
>;
pub type StopFn = Arc<
    dyn Fn(&ServiceManager, &InstanceSpec, &StopOptions) -> Result<Stopped, StopError>
        + Send
        + Sync,
>;
/// The maintenance calls of local setup. Real ones talk to the Host over local IPC; tests
/// script them.
#[derive(Clone)]
pub struct MaintenanceEnv {
    pub control: ControlFactory,
    pub stop: StopFn,
}

impl MaintenanceEnv {
    pub fn local(options: ClientOptions) -> Self {
        Self {
            control: Arc::new(move |paths, cancel_running| {
                let control = LocalMaintenance::with_options(paths, options.clone())
                    .map_err(|error| error.to_string())?;
                Ok(Box::new(if cancel_running {
                    control.cancelling_running()
                } else {
                    control
                }))
            }),
            stop: Arc::new(meerkat_client::maintenance::stop_local),
        }
    }
}

impl SetupEnv {
    /// The Host instance of the desktop's config folder, as the Host CLI manages it: the
    /// default folder (however spelled) is this user's default instance, any other
    /// (`--config-dir`) an isolated one ([`InstanceSpec::select`]). Tests never build it:
    /// it is the real OS service backend (launchd on macOS; none elsewhere yet).
    pub fn for_current_user(
        config_dir: &Path,
        options: ClientOptions,
        launch: bool,
    ) -> Result<Self, String> {
        let manager = ServiceManager::for_current_user().map_err(|error| error.to_string())?;
        let default = InstanceSpec::default_instance().map_err(|error| error.to_string())?;
        let spec = InstanceSpec::select(Some(config_dir.to_owned()), default);
        Ok(Self {
            manager: Arc::new(manager),
            spec,
            connect: local_connect(options.clone()),
            maintenance: MaintenanceEnv::local(options),
            exit_timeout: Duration::from_secs(25),
            ready_timeout: Duration::from_secs(10),
            ready_retry: Duration::from_millis(100),
            watch_retry: Duration::from_secs(1),
            launch,
        })
    }
}

/// How bringing the local Host up ended.
pub enum SetupResult {
    Connected {
        client: Client,
        installed: bool,
        started: bool,
        /// Whether the service starts at login, as its installation says (off when this
        /// call installed it, or when only a Host outside the service runs).
        auto_start: bool,
    },
    Failed(SetupFailure),
    Incompatible(String),
    NotInstalled,
    Stopped,
    Mismatch {
        host_revision: u32,
        host_version: String,
    },
    Busy {
        pending: Pending,
        reasons: Vec<String>,
    },
}

/// How an action ended, with what the worker does beside reporting the result.
pub struct Finished {
    pub result: SetupResult,
    pub notice: Option<SetupNotice>,
    /// The staged package took effect (installed or switched to): its staging directory is
    /// no longer needed.
    pub consumed: bool,
}

impl From<SetupResult> for Finished {
    fn from(result: SetupResult) -> Self {
        Self {
            result,
            notice: None,
            consumed: false,
        }
    }
}

/// Runs a manager call on the blocking pool.
async fn managed<T: Send + 'static>(
    env: &SetupEnv,
    call: impl FnOnce(&ServiceManager, &InstanceSpec) -> Result<T, ServiceError> + Send + 'static,
) -> Result<T, ServiceError> {
    on_pool(env, call).await.unwrap_or_else(|error| {
        Err(ServiceError::Backend {
            operation: "desktop",
            message: format!("the service manager call stopped: {error}"),
        })
    })
}

/// Runs `call` on the blocking pool; `Err`: the pool thread died.
async fn on_pool<T: Send + 'static>(
    env: &SetupEnv,
    call: impl FnOnce(&ServiceManager, &InstanceSpec) -> T + Send + 'static,
) -> Result<T, tokio::task::JoinError> {
    let (manager, spec) = (env.manager.clone(), env.spec.clone());
    tokio::task::spawn_blocking(move || call(&manager, &spec)).await
}

/// Connects to the local Host, starting its service first when nothing answers, it is
/// installed and the launch setting allows. `progress` hears each step as it begins. The
/// first attempt is one try; only a service this call started or found running is waited
/// for, on timers, never on frames. Nothing is ever installed.
pub async fn bring_up(env: &SetupEnv, progress: &(dyn Fn(SetupStep) + Send + Sync)) -> SetupResult {
    bring_up_as(env, false, progress).await
}

/// [`bring_up`] as an explicit ask to start: an installed, stopped service is started
/// whatever the launch setting and the development guard say.
pub async fn start_local(
    env: &SetupEnv,
    progress: &(dyn Fn(SetupStep) + Send + Sync),
) -> SetupResult {
    bring_up_as(env, true, progress).await
}

async fn bring_up_as(
    env: &SetupEnv,
    explicit_start: bool,
    progress: &(dyn Fn(SetupStep) + Send + Sync),
) -> SetupResult {
    progress(SetupStep::Connecting);
    // Registration and endpoint first: the paths of the instance come from the manager.
    let status = match managed(env, |manager, spec| manager.inspect(spec)).await {
        Ok(status) => status,
        Err(error) => return SetupResult::Failed(SetupFailure::Inspect(error.to_string())),
    };
    let auto_start = status
        .manifest
        .as_ref()
        .is_some_and(|manifest| manifest.auto_start);
    match (env.connect)(status.paths.clone()).await {
        Ok(client) => {
            return SetupResult::Connected {
                client,
                installed: false,
                started: false,
                auto_start,
            };
        }
        // Whatever answers there is left alone: no start, no second Host.
        Err(error) if error.is_incompatible() => return incompatible(error),
        Err(_) => {}
    }
    match &status.executable {
        None => return SetupResult::NotInstalled,
        Some(ExecutableState::Unavailable(reason)) => {
            return SetupResult::Failed(SetupFailure::ExecutableUnavailable(reason.clone()));
        }
        Some(ExecutableState::Ready) => {}
    }
    let mut started = false;
    let mut outside = false;
    if !status.service.process.is_running() {
        if !explicit_start && !env.launch {
            return SetupResult::Stopped;
        }
        progress(SetupStep::Starting);
        match managed(env, |manager, spec| manager.start(spec)).await {
            Ok(StartOutcome::Started { .. }) => started = true,
            Ok(StartOutcome::AlreadyRunning { .. }) => {}
            // A Host outside the service holds the instance: it is waited for, not doubled.
            Err(ServiceError::HostRunningOutsideService(_)) => outside = true,
            Err(error) => return SetupResult::Failed(SetupFailure::Start(error.to_string())),
        }
    }
    progress(SetupStep::WaitingReady);
    let ready = wait_ready(
        &env.connect,
        &status.paths,
        env.ready_timeout,
        env.ready_retry,
    );
    match ready.await {
        Ok(client) => SetupResult::Connected {
            client,
            installed: false,
            started,
            auto_start,
        },
        Err(error) if error.is_incompatible() => incompatible(error),
        Err(error) if outside => SetupResult::Failed(SetupFailure::NotReady(format!(
            "a Host outside the service holds this instance and does not answer: {error}"
        ))),
        Err(error) => SetupResult::Failed(SetupFailure::NotReady(error.to_string())),
    }
}

/// A Host that answers but cannot be talked to: another revision is reported with its
/// numbers, anything else with the reason.
fn incompatible(error: ClientError) -> SetupResult {
    match error {
        ClientError::RevisionMismatch {
            host_revision,
            host_version,
        } => SetupResult::Mismatch {
            host_revision,
            host_version,
        },
        ClientError::Incompatible(reason) => SetupResult::Incompatible(reason),
        other => SetupResult::Incompatible(other.to_string()),
    }
}

/// Waits until something answers at the instance's endpoint, a Host this desktop did not
/// start (a foreground `serve`, or a service started from a terminal): `Ok` once one
/// answers, even with another protocol, which bring-up then reports. Each attempt is one
/// connection on the runtime's timers, `watch_retry` apart; nothing is told until one
/// answers. `Err`: the instance's paths are unknown.
pub async fn until_answering(env: &SetupEnv) -> Result<(), String> {
    let paths = managed(env, |manager, spec| manager.paths(spec))
        .await
        .map_err(|error| error.to_string())?;
    loop {
        match (env.connect)(paths.clone()).await {
            Ok(client) => {
                client.close();
                return Ok(());
            }
            Err(error) if error.is_incompatible() => return Ok(()),
            Err(_) => tokio::time::sleep(env.watch_retry).await,
        }
    }
}

/// Connects until the Host answers or `timeout` passes.
async fn wait_ready(
    connect: &ConnectFn,
    paths: &InstancePaths,
    timeout: Duration,
    retry: Duration,
) -> Result<Client, ClientError> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        match connect(paths.clone()).await {
            Ok(client) => return Ok(client),
            Err(error) if error.is_incompatible() => return Err(error),
            Err(error) => {
                if tokio::time::Instant::now() + retry > deadline {
                    return Err(error);
                }
            }
        }
        tokio::time::sleep(retry).await;
    }
}

/// The Host's words for what keeps it busy, as the maintenance error carries them
/// ("The Host is busy: turn_running, queued_input" or only the reasons).
pub(crate) fn busy_reasons(text: &str) -> Vec<String> {
    let list = text
        .strip_prefix("The Host is busy: ")
        .or_else(|| text.strip_prefix("Host is busy: "))
        .unwrap_or(text);
    let reasons: Vec<String> = list
        .split(',')
        .map(|reason| reason.trim().to_owned())
        .filter(|reason| !reason.is_empty())
        .collect();
    if reasons.is_empty() {
        vec![text.to_owned()]
    } else {
        reasons
    }
}

/// A failed stop in the desktop's words: the CLI's flags are not offered here.
fn stop_text(error: &StopError) -> String {
    match error {
        StopError::Unreachable(reason) => format!("the Host does not answer ({reason})"),
        StopError::Busy(reasons) => format!("the Host is busy ({reasons})"),
        StopError::NotInstalled(_) => "no Host is installed for this instance".to_owned(),
        StopError::ExitTimeout(within) => {
            format!("the Host did not exit within {within:?}; it was not killed")
        }
        other => other.to_string(),
    }
}

/// A failed replacement in the desktop's words.
fn upgrade_text(error: &UpgradeError) -> String {
    match error {
        UpgradeError::Incompatible(reason) | UpgradeError::Unavailable(reason) => reason.clone(),
        UpgradeError::Busy(reasons) => format!("the Host is busy ({reasons})"),
        UpgradeError::RolledBack { failure, restore } => match restore {
            RestoreState::Restored { ready: Ok(_) } => {
                format!("the update failed ({failure}); the previous Host was put back")
            }
            RestoreState::Restored { ready: Err(error) } => format!(
                "the update failed ({failure}); the previous Host was put back but did not \
                 come up: {error}"
            ),
            RestoreState::Failed(restore) => {
                format!(
                    "the update failed ({failure}) and the previous Host could not be put back: {restore}"
                )
            }
        },
        other => other.to_string(),
    }
}

/// A failed replacement as the setup's failure: one rolled back to the previous Host says
/// whether that Host came up again.
fn upgrade_failure(error: &UpgradeError) -> SetupFailure {
    match error {
        UpgradeError::RolledBack {
            failure,
            restore: RestoreState::Restored { ready },
        } => SetupFailure::RolledBack {
            failure: failure.clone(),
            ready: ready
                .as_ref()
                .map(|_| ())
                .map_err(|error| error.to_string()),
        },
        other => SetupFailure::Upgrade(upgrade_text(other)),
    }
}

fn request_for(package: &HostPackage) -> InstallRequest {
    InstallRequest {
        source: package.staged.executable.clone(),
        version: package.version.clone(),
        origin: InstallSource::Desktop,
        auto_start: None,
    }
}

/// Registers the staged Host as this instance's service, then starts it and connects.
/// Whatever is running is left alone: the manager refuses to replace it.
pub async fn install_local(
    env: &SetupEnv,
    package: &HostPackage,
    progress: &(dyn Fn(SetupStep) + Send + Sync),
) -> Finished {
    progress(SetupStep::Installing);
    let request = request_for(package);
    let outcome = match managed(env, move |manager, spec| manager.install(spec, &request)).await {
        Ok(outcome) => outcome,
        Err(error) => {
            return SetupResult::Failed(SetupFailure::Install(error.to_string())).into();
        }
    };
    let installed = matches!(outcome, InstallOutcome::Installed { .. });
    let mut result = bring_up_as(env, true, progress).await;
    if let SetupResult::Connected {
        installed: marked, ..
    } = &mut result
    {
        *marked = installed;
    }
    Finished {
        result,
        notice: None,
        consumed: true,
    }
}

/// How an upgrade call ended, before the Host is reached again.
enum Switched {
    Done(UpgradeOutcome),
    Refused(UpgradeError),
    Lost(String),
}

async fn switch_program(env: &SetupEnv, package: &HostPackage, cancel_running: bool) -> Switched {
    let status = match managed(env, |manager, spec| manager.inspect(spec)).await {
        Ok(status) => status,
        Err(error) => return Switched::Refused(error.into()),
    };
    let (request, factory) = (request_for(package), env.maintenance.control.clone());
    let called = on_pool(env, move |manager, spec| {
        let mut control =
            factory(status.paths, cancel_running).map_err(UpgradeError::Unavailable)?;
        manager.upgrade(spec, &request, &mut *control)
    })
    .await;
    match called {
        Ok(Ok(outcome)) => Switched::Done(outcome),
        Ok(Err(error)) => Switched::Refused(error),
        Err(error) => Switched::Lost(format!("the update stopped: {error}")),
    }
}

fn notice_of(outcome: &UpgradeOutcome) -> SetupNotice {
    match outcome {
        UpgradeOutcome::Upgraded { from, to, .. }
        | UpgradeOutcome::SwitchedOffline { from, to } => SetupNotice::Upgraded {
            from: from.clone(),
            to: to.clone(),
        },
        UpgradeOutcome::AlreadyCurrent { .. } => SetupNotice::AlreadyCurrent,
    }
}

/// Replaces the running Host's program under a maintenance lease, then connects to the new
/// run. A busy Host is reported, not touched, unless `cancel_running`.
pub async fn upgrade_local(
    env: &SetupEnv,
    package: &HostPackage,
    cancel_running: bool,
    progress: &(dyn Fn(SetupStep) + Send + Sync),
) -> Finished {
    progress(SetupStep::Updating);
    let outcome = match switch_program(env, package, cancel_running).await {
        Switched::Done(outcome) => outcome,
        Switched::Refused(UpgradeError::Busy(reasons)) => {
            return SetupResult::Busy {
                pending: Pending::Upgrade(package.clone()),
                reasons: busy_reasons(&reasons),
            }
            .into();
        }
        Switched::Refused(error) => {
            return SetupResult::Failed(upgrade_failure(&error)).into();
        }
        Switched::Lost(reason) => {
            return SetupResult::Failed(SetupFailure::Upgrade(reason)).into();
        }
    };
    let notice = Some(notice_of(&outcome));
    // The new run is up already (or the Host was stopped and stays as the launch setting
    // says): this connects to it.
    Finished {
        result: bring_up(env, progress).await,
        notice,
        consumed: true,
    }
}

/// Replaces a Host of an older protocol revision. A Host that can drain is asked under a
/// lease like any update (and reported when busy); one that cannot is stopped through the
/// OS, waited for until it released the instance, switched offline and started. When that
/// fails after the stop, the previous Host is started again, or the failure says it is
/// stopped.
pub async fn replace_local(
    env: &SetupEnv,
    package: &HostPackage,
    progress: &(dyn Fn(SetupStep) + Send + Sync),
) -> Finished {
    progress(SetupStep::Updating);
    let outcome = match switch_program(env, package, false).await {
        Switched::Done(outcome) => outcome,
        Switched::Refused(UpgradeError::Busy(reasons)) => {
            return SetupResult::Busy {
                pending: Pending::Upgrade(package.clone()),
                reasons: busy_reasons(&reasons),
            }
            .into();
        }
        // It cannot do maintenance: the OS stops it.
        Switched::Refused(UpgradeError::Incompatible(_)) => {
            return replace_stopped(env, package, progress).await;
        }
        Switched::Refused(error) => {
            return SetupResult::Failed(upgrade_failure(&error)).into();
        }
        Switched::Lost(reason) => {
            return SetupResult::Failed(SetupFailure::Upgrade(reason)).into();
        }
    };
    let notice = Some(notice_of(&outcome));
    Finished {
        result: bring_up_as(env, true, progress).await,
        notice,
        consumed: true,
    }
}

async fn replace_stopped(
    env: &SetupEnv,
    package: &HostPackage,
    progress: &(dyn Fn(SetupStep) + Send + Sync),
) -> Finished {
    progress(SetupStep::Stopping);
    let stopped = on_pool(env, |manager, spec| {
        let status = manager.inspect(spec)?;
        manager.stop(spec)?;
        Ok::<_, ServiceError>(status.paths)
    })
    .await;
    let paths = match stopped {
        Ok(Ok(paths)) => paths,
        Ok(Err(error)) => {
            return SetupResult::Failed(SetupFailure::Stop(error.to_string())).into();
        }
        Err(error) => {
            return SetupResult::Failed(SetupFailure::Stop(error.to_string())).into();
        }
    };
    let within = env.exit_timeout;
    let released = tokio::task::spawn_blocking(move || {
        let deadline = std::time::Instant::now() + within;
        loop {
            match InstanceGuard::acquire(&paths) {
                Ok(Some(_)) => return Ok(()),
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Ok(None) => return Err(format!("the Host did not exit within {within:?}")),
                Err(error) => return Err(error.to_string()),
            }
        }
    })
    .await
    .unwrap_or_else(|error| Err(error.to_string()));
    if let Err(reason) = released {
        return after_stop(env, SetupFailure::Stop, reason).await;
    }
    progress(SetupStep::Updating);
    let outcome = match switch_program(env, package, false).await {
        Switched::Done(outcome) => outcome,
        Switched::Refused(error) => {
            return after_stop(env, SetupFailure::Upgrade, upgrade_text(&error)).await;
        }
        Switched::Lost(reason) => return after_stop(env, SetupFailure::Upgrade, reason).await,
    };
    let notice = Some(notice_of(&outcome));
    Finished {
        result: bring_up_as(env, true, progress).await,
        notice,
        consumed: true,
    }
}

/// The replacement failed after the Host was stopped: its previous program is started
/// again, and the failure says whether that worked.
async fn after_stop(
    env: &SetupEnv,
    failure: fn(String) -> SetupFailure,
    reason: String,
) -> Finished {
    let started = managed(env, |manager, spec| manager.start(spec)).await;
    let text = match started {
        Ok(_) => format!("{reason}; the previous Host was started again"),
        Err(error) => {
            format!("{reason}; the Host is now stopped and could not be started again: {error}")
        }
    };
    SetupResult::Failed(failure(text)).into()
}

/// Stops the service's Host under a maintenance lease. A busy Host is reported unless
/// `cancel_running`.
pub async fn stop_host(
    env: &SetupEnv,
    cancel_running: bool,
    progress: &(dyn Fn(SetupStep) + Send + Sync),
) -> Finished {
    progress(SetupStep::Stopping);
    let (stop, options) = (
        env.maintenance.stop.clone(),
        stop_options(env, cancel_running),
    );
    match on_pool(env, move |manager, spec| stop(manager, spec, &options)).await {
        Ok(Ok(_)) => SetupResult::Stopped.into(),
        Ok(Err(error)) => stop_failed(error, Pending::Stop).into(),
        Err(error) => SetupResult::Failed(SetupFailure::Stop(error.to_string())).into(),
    }
}

/// Stops the Host as [`stop_host`] does, then starts it again and connects to the new
/// run. A failure to start is a start failure, not a failed stop.
pub async fn restart_host(
    env: &SetupEnv,
    cancel_running: bool,
    progress: &(dyn Fn(SetupStep) + Send + Sync),
) -> Finished {
    let stopped = stop_host(env, cancel_running, progress).await;
    match stopped.result {
        SetupResult::Stopped => {}
        SetupResult::Busy { reasons, .. } => {
            return SetupResult::Busy {
                pending: Pending::Restart,
                reasons,
            }
            .into();
        }
        other => return other.into(),
    }
    // Connect to the new run, whatever the launch setting says: it was asked for.
    bring_up_as(env, true, progress).await.into()
}

fn stop_options(env: &SetupEnv, cancel_running: bool) -> StopOptions {
    StopOptions {
        cancel_running,
        exit_timeout: env.exit_timeout,
        ..StopOptions::default()
    }
}

fn stop_failed(error: StopError, pending: Pending) -> SetupResult {
    match error {
        StopError::Busy(reasons) => SetupResult::Busy {
            pending,
            reasons: busy_reasons(&reasons),
        },
        other => SetupResult::Failed(SetupFailure::Stop(stop_text(&other))),
    }
}

/// Start at login on or off, through the manager; the Host itself is not involved. Gives
/// what it is now.
pub async fn set_auto_start(env: &SetupEnv, enabled: bool) -> Result<bool, String> {
    managed(env, move |manager, spec| {
        manager.set_auto_start(spec, enabled)
    })
    .await
    .map(|outcome: AutoStartOutcome| outcome.current)
    .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hosts::fake::{FakeWorld, HOST_ID};
    use meerkat_service_manager::testing::{BackendCall, BackendOp};

    fn steps() -> (
        Arc<std::sync::Mutex<Vec<SetupStep>>>,
        impl Fn(SetupStep) + Send + Sync,
    ) {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let record = seen.clone();
        (seen, move |step| record.lock().unwrap().push(step))
    }

    fn connected(result: SetupResult) -> (Client, bool, bool) {
        match result {
            SetupResult::Connected {
                client,
                installed,
                started,
                ..
            } => (client, installed, started),
            SetupResult::Failed(failure) => panic!("setup failed: {failure:?}"),
            SetupResult::Incompatible(reason) => panic!("incompatible: {reason}"),
            SetupResult::NotInstalled => panic!("not installed"),
            SetupResult::Stopped => panic!("stopped"),
            SetupResult::Mismatch { .. } => panic!("mismatch"),
            SetupResult::Busy { .. } => panic!("busy"),
        }
    }

    fn starts(calls: &[BackendCall]) -> usize {
        calls
            .iter()
            .filter(|call| matches!(call, BackendCall::Start { .. }))
            .count()
    }

    #[tokio::test]
    async fn connects_to_the_running_service_without_changing_it() {
        let world = FakeWorld::new();
        world.install();
        world.start();
        let mark = world.mark();
        let (seen, progress) = steps();
        let (client, installed, started) = connected(bring_up(&world.env(), &progress).await);
        assert_eq!(client.welcome().unwrap().identity.host_id.as_str(), HOST_ID);
        assert!(!installed && !started);
        assert_eq!(world.changes_since(mark), Vec::new());
        assert_eq!(*seen.lock().unwrap(), [SetupStep::Connecting]);
    }

    #[tokio::test]
    async fn not_installed_is_reported_and_nothing_is_installed() {
        let world = FakeWorld::new();
        let (seen, progress) = steps();
        assert!(matches!(
            bring_up(&world.env(), &progress).await,
            SetupResult::NotInstalled
        ));
        // An explicit start has nothing to start either.
        assert!(matches!(
            start_local(&world.env(), &|_: SetupStep| {}).await,
            SetupResult::NotInstalled
        ));
        assert_eq!(world.changes_since(0), Vec::new());
        assert!(
            !world
                .calls_since(0)
                .iter()
                .any(|call| matches!(call, BackendCall::Register { .. }))
        );
        assert_eq!(*seen.lock().unwrap(), [SetupStep::Connecting]);
    }

    #[tokio::test]
    async fn stopped_host_is_started_only_when_launch_is_on() {
        let world = FakeWorld::new();
        world.install();
        let mut env = world.env();
        env.launch = false;
        let mark = world.mark();
        assert!(matches!(
            bring_up(&env, &|_: SetupStep| {}).await,
            SetupResult::Stopped
        ));
        assert_eq!(starts(&world.calls_since(mark)), 0);
        env.launch = true;
        let (_client, installed, started) = connected(bring_up(&env, &|_: SetupStep| {}).await);
        assert!(!installed && started);
        assert_eq!(starts(&world.calls_since(mark)), 1);
    }

    #[tokio::test]
    async fn start_action_starts_even_when_launch_is_off() {
        let world = FakeWorld::new();
        world.install();
        let mut env = world.env();
        env.launch = false;
        let mark = world.mark();
        let (_client, _, started) = connected(start_local(&env, &|_: SetupStep| {}).await);
        assert!(started);
        assert_eq!(starts(&world.calls_since(mark)), 1);
    }

    #[tokio::test]
    async fn revision_mismatch_becomes_mismatch_with_the_host_revision() {
        let world = FakeWorld::new();
        world.install();
        world.start();
        world.host.lock().unwrap().mismatch = Some((9, "9.9.9".into()));
        let mark = world.mark();
        match bring_up(&world.env(), &|_: SetupStep| {}).await {
            SetupResult::Mismatch {
                host_revision,
                host_version,
            } => assert_eq!((host_revision, host_version.as_str()), (9, "9.9.9")),
            _ => panic!("expected a mismatch"),
        }
        assert_eq!(world.changes_since(mark), Vec::new());
        // One found after starting it is the same.
        let world = FakeWorld::new();
        world.install();
        world.host.lock().unwrap().mismatch = Some((9, "9.9.9".into()));
        assert!(matches!(
            bring_up(&world.env(), &|_: SetupStep| {}).await,
            SetupResult::Mismatch {
                host_revision: 9,
                ..
            }
        ));
    }

    #[test]
    fn dev_command_names_another_config_dir_only() {
        let own = InstanceSpec::for_build().unwrap();
        if !cfg!(debug_assertions) {
            assert_eq!(dev_command(&own), None);
            return;
        }
        assert_eq!(
            dev_command(&own).as_deref(),
            Some("cargo run -p meerkat-host-cli -- serve")
        );
        let other = |dir: &str| InstanceSpec {
            config_dir: dir.into(),
            is_default: false,
        };
        if cfg!(unix) {
            assert_eq!(
                dev_command(&other("/tmp/my dir")).as_deref(),
                Some("cargo run -p meerkat-host-cli -- serve --config-dir '/tmp/my dir'")
            );
            assert_eq!(
                dev_command(&other("/tmp/it's")).as_deref(),
                Some("cargo run -p meerkat-host-cli -- serve --config-dir '/tmp/it'\\''s'")
            );
        }
    }

    #[test]
    fn release_bundle_source_ignores_environment_overrides() {
        let program = Path::new("/Applications/Meerkat.app/Contents/MacOS/meerkat");
        let chosen = PathBuf::from("/tmp/custom-host");
        assert_eq!(
            source_beside(program, false, Some(chosen.clone())),
            Some(program.parent().unwrap().join(if cfg!(windows) {
                "meerkat-host.exe"
            } else {
                "meerkat-host"
            }))
        );
        assert_eq!(
            source_beside(program, true, Some(chosen.clone())),
            Some(chosen)
        );
        assert!(bundled_source().is_some());
    }

    #[test]
    fn dev_source_is_only_offered_by_development_builds() {
        let source = dev_source();
        if cfg!(debug_assertions) {
            assert!(source.is_some());
        } else {
            assert_eq!(source, None);
        }
    }

    #[tokio::test]
    async fn starts_the_installed_service_when_it_is_stopped() {
        let world = FakeWorld::new();
        world.install();
        let mark = world.mark();
        let (_client, installed, started) =
            connected(bring_up(&world.env(), &|_: SetupStep| {}).await);
        assert!(!installed && started);
        let changes = world.changes_since(mark);
        assert!(
            matches!(changes.as_slice(), [BackendCall::Start { .. }]),
            "{changes:?}"
        );
    }

    #[tokio::test]
    async fn an_incompatible_host_is_reported_and_never_replaced_or_doubled() {
        let world = FakeWorld::new();
        world.install();
        world.start();
        world.host.lock().unwrap().incompatible = true;
        let mark = world.mark();
        match bring_up(&world.env(), &|_: SetupStep| {}).await {
            SetupResult::Incompatible(reason) => assert!(reason.contains("revision"), "{reason}"),
            _ => panic!("expected incompatible"),
        }
        assert_eq!(world.changes_since(mark), Vec::new());
    }

    #[tokio::test]
    async fn an_incompatible_host_found_after_starting_is_left_as_it_is() {
        let world = FakeWorld::new();
        world.install();
        world.host.lock().unwrap().incompatible = true;
        let mark = world.mark();
        assert!(matches!(
            bring_up(&world.env(), &|_: SetupStep| {}).await,
            SetupResult::Incompatible(_)
        ));
        let changes = world.changes_since(mark);
        assert_eq!(starts(&changes), 1, "{changes:?}");
        assert!(
            !changes
                .iter()
                .any(|call| matches!(call, BackendCall::Register { .. })),
            "{changes:?}"
        );
    }

    #[tokio::test]
    async fn a_failed_start_is_reported_without_starting_another_copy() {
        let world = FakeWorld::new();
        world.install();
        world.backend.fail_next(BackendOp::Start);
        let mark = world.mark();
        match bring_up(&world.env(), &|_: SetupStep| {}).await {
            SetupResult::Failed(SetupFailure::Start(reason)) => {
                assert!(reason.contains("injected"), "{reason}")
            }
            _ => panic!("expected a start failure"),
        }
        assert_eq!(starts(&world.calls_since(mark)), 1);
    }

    #[tokio::test]
    async fn an_unusable_installed_program_is_not_replaced_by_anything_else() {
        let world = FakeWorld::new();
        world.install();
        let program = world
            .manager()
            .inspect(&world.spec)
            .unwrap()
            .program
            .unwrap();
        std::fs::remove_file(&program.executable).unwrap();
        let mark = world.mark();
        assert!(matches!(
            bring_up(&world.env(), &|_: SetupStep| {}).await,
            SetupResult::Failed(SetupFailure::ExecutableUnavailable(_))
        ));
        assert_eq!(world.changes_since(mark), Vec::new());
    }

    #[tokio::test]
    async fn a_running_service_that_does_not_answer_is_waited_for_not_started_again() {
        let world = FakeWorld::new();
        world.install();
        world.start();
        world.host.lock().unwrap().answering = false;
        let mut env = world.env();
        env.ready_timeout = Duration::from_millis(100);
        let mark = world.mark();
        assert!(matches!(
            bring_up(&env, &|_: SetupStep| {}).await,
            SetupResult::Failed(SetupFailure::NotReady(_))
        ));
        assert_eq!(world.changes_since(mark), Vec::new());
    }

    #[tokio::test]
    async fn a_host_running_outside_the_service_is_used_not_doubled() {
        let world = FakeWorld::new();
        world.install();
        // A foreground `serve` holds the instance and answers; the service is not running.
        let _serving = meerkat_service_manager::InstanceGuard::acquire(&world.paths())
            .unwrap()
            .unwrap();
        world.host.lock().unwrap().outside = true;
        let mark = world.mark();
        let (_client, installed, started) =
            connected(bring_up(&world.env(), &|_: SetupStep| {}).await);
        assert!(!installed && !started);
        assert_eq!(world.changes_since(mark), Vec::new());
        // One that holds the instance but does not answer is waited for, not doubled.
        world.host.lock().unwrap().answering = false;
        let mut env = world.env();
        env.ready_timeout = Duration::from_millis(100);
        match bring_up(&env, &|_: SetupStep| {}).await {
            SetupResult::Failed(SetupFailure::NotReady(reason)) => {
                assert!(reason.contains("outside the service"), "{reason}")
            }
            _ => panic!("expected not ready"),
        }
        assert_eq!(starts(&world.calls_since(mark)), 0);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn nothing_listening_locally_is_a_connect_failure_not_an_incompatible_host() {
        let directory = tempfile::tempdir().unwrap();
        let spec = InstanceSpec {
            config_dir: directory.path().join("config"),
            is_default: false,
        };
        let paths = InstancePaths::resolve_in(&spec, &directory.path().join("run")).unwrap();
        let connect = local_connect(ClientOptions::default());
        match connect(paths).await {
            Err(ClientError::Connect(_)) => {}
            other => panic!("expected a connect failure, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn the_services_start_at_login_is_read_as_it_is_brought_up() {
        let world = FakeWorld::new();
        world.install();
        world.manager().set_auto_start(&world.spec, true).unwrap();
        world.start();
        let mark = world.mark();
        match bring_up(&world.env(), &|_: SetupStep| {}).await {
            SetupResult::Connected { auto_start, .. } => assert!(auto_start),
            _ => panic!("expected a connection"),
        }
        assert_eq!(world.changes_since(mark), Vec::new());
    }

    #[tokio::test]
    async fn a_running_service_that_answers_late_is_retried_until_it_does() {
        let world = FakeWorld::new();
        world.install();
        world.start();
        world.host.lock().unwrap().answering = false;
        let mark = world.mark();
        let (seen, progress) = steps();
        let progress = |step| {
            progress(step);
            if step == SetupStep::WaitingReady {
                world.host.lock().unwrap().answering = true;
            }
        };
        let (_client, installed, started) = connected(bring_up(&world.env(), &progress).await);
        assert!(!installed && !started);
        assert_eq!(world.changes_since(mark), Vec::new());
        assert_eq!(
            *seen.lock().unwrap(),
            [SetupStep::Connecting, SetupStep::WaitingReady]
        );
    }

    #[tokio::test]
    async fn start_at_login_is_an_installation_setting_of_the_manager() {
        let world = FakeWorld::new();
        world.install();
        let mark = world.mark();
        assert!(set_auto_start(&world.env(), true).await.unwrap());
        let changes = world.changes_since(mark);
        assert!(
            matches!(
                changes.as_slice(),
                [BackendCall::SetAutoStart { enabled: true, .. }]
            ),
            "{changes:?}"
        );
        assert!(!world.config_dir().join("host.sqlite3").exists());
    }

    #[test]
    fn busy_reasons_are_the_hosts_words_without_the_sentence_around_them() {
        assert_eq!(
            busy_reasons("The Host is busy: turn_running, queued_input"),
            ["turn_running", "queued_input"]
        );
        assert_eq!(busy_reasons("approval_pending"), ["approval_pending"]);
        assert_eq!(busy_reasons(""), [""]);
    }

    #[test]
    fn failures_shown_to_the_user_name_no_command_line_flags() {
        let unreachable = StopError::Unreachable("connection refused".into());
        let busy = StopError::Busy("The Host is busy: turn_running".into());
        let timeout = StopError::ExitTimeout(Duration::from_secs(25));
        for text in [
            stop_text(&unreachable),
            stop_text(&busy),
            stop_text(&timeout),
            upgrade_text(&UpgradeError::Busy("turn_running".into())),
            upgrade_text(&UpgradeError::Incompatible("no maintenance".into())),
        ] {
            assert!(!text.contains("--"), "{text}");
            assert!(!text.contains("force"), "{text}");
        }
    }

    #[test]
    fn a_rollback_names_whether_the_previous_host_came_up() {
        use meerkat_service_manager::MaintenanceError;
        let not_ready = UpgradeError::RolledBack {
            failure: "the new Host did not start".into(),
            restore: RestoreState::Restored {
                ready: Err(MaintenanceError::Unavailable("no answer".into())),
            },
        };
        assert_eq!(
            upgrade_failure(&not_ready),
            SetupFailure::RolledBack {
                failure: "the new Host did not start".into(),
                ready: Err("Host is unavailable: no answer".into()),
            }
        );
        // After an OS stop the same is said in the failure's own words.
        let text = upgrade_text(&not_ready);
        assert!(
            text.contains("put back but did not come up: Host is unavailable: no answer"),
            "{text}"
        );
        let lost = UpgradeError::RolledBack {
            failure: "the new Host did not start".into(),
            restore: RestoreState::Failed("no program".into()),
        };
        assert!(matches!(upgrade_failure(&lost), SetupFailure::Upgrade(text)
            if text.contains("could not be put back: no program")));
    }

    #[cfg(unix)]
    fn finished_connected(finished: &Finished) -> (bool, bool) {
        match &finished.result {
            SetupResult::Connected {
                installed, started, ..
            } => (*installed, *started),
            SetupResult::Failed(failure) => panic!("failed: {failure:?}"),
            _ => panic!("expected a connection"),
        }
    }

    #[cfg(unix)]
    fn registered_auto_start(world: &FakeWorld) -> Vec<bool> {
        world
            .backend
            .calls()
            .into_iter()
            .filter_map(|call| match call {
                BackendCall::Register { auto_start, .. } => Some(auto_start),
                _ => None,
            })
            .collect()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn install_registers_and_starts_with_auto_start_off() {
        let world = FakeWorld::new();
        let package = world.package("0.2.0");
        let (seen, progress) = steps();
        let finished = install_local(&world.env(), &package, &progress).await;
        assert_eq!(finished_connected(&finished), (true, true));
        assert!(finished.consumed && finished.notice.is_none());
        assert_eq!(registered_auto_start(&world), [false]);
        let calls = world.changes_since(0);
        assert!(
            matches!(
                calls.as_slice(),
                [BackendCall::Register { .. }, BackendCall::Start { .. }]
            ),
            "{calls:?}"
        );
        let status = world.manager().inspect(&world.spec).unwrap();
        let program = status.program.unwrap();
        assert_eq!(program.version, "0.2.0");
        assert!(!status.manifest.unwrap().auto_start);
        assert_eq!(seen.lock().unwrap()[0], SetupStep::Installing);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn install_failure_is_reported_and_keeps_the_package() {
        let world = FakeWorld::new();
        let package = world.package("0.2.0");
        world.backend.fail_next(BackendOp::Register);
        let finished = install_local(&world.env(), &package, &|_: SetupStep| {}).await;
        assert!(
            matches!(
                finished.result,
                SetupResult::Failed(SetupFailure::Install(_))
            ),
            "not a failed install"
        );
        assert!(!finished.consumed);
        assert!(package.staged.executable.exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn busy_upgrade_asks_and_forced_upgrade_cancels_running_work() {
        let world = FakeWorld::new();
        world.install();
        world.start();
        world.maintenance.lock().unwrap().busy = true;
        let package = world.package("0.2.0");
        let env = world.env();
        let mark = world.mark();
        let finished = upgrade_local(&env, &package, false, &|_: SetupStep| {}).await;
        match &finished.result {
            SetupResult::Busy { pending, reasons } => {
                assert_eq!(*pending, Pending::Upgrade(package.clone()));
                assert_eq!(reasons, &["turn_running", "queued_input"]);
            }
            _ => panic!("expected the Host to be busy"),
        }
        assert!(!finished.consumed && finished.notice.is_none());
        assert_eq!(world.changes_since(mark), Vec::new());
        // The user chose to cancel the work.
        let finished = upgrade_local(&env, &package, true, &|_: SetupStep| {}).await;
        let SetupResult::Connected { client, .. } = &finished.result else {
            panic!("expected a connection to the new run");
        };
        assert_eq!(
            client.welcome().unwrap().identity.epoch.as_str(),
            "epoch-after-update"
        );
        assert_eq!(
            finished.notice,
            Some(SetupNotice::Upgraded {
                from: "0.1.0-test".into(),
                to: "0.2.0".into()
            })
        );
        assert!(finished.consumed);
        assert_eq!(world.maintenance.lock().unwrap().asked, [false, true]);
        let program = world.manager().inspect(&world.spec).unwrap().program;
        assert_eq!(program.unwrap().version, "0.2.0");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn replace_stops_through_the_os_then_installs_offline() {
        let world = FakeWorld::new();
        world.install();
        world.start();
        world.host.lock().unwrap().mismatch = Some((1, "0.0.1".into()));
        assert!(matches!(
            bring_up(&world.env(), &|_: SetupStep| {}).await,
            SetupResult::Mismatch { .. }
        ));
        // The old Host cannot do maintenance; the new program speaks the right revision.
        world.maintenance.lock().unwrap().incompatible = true;
        world.host.lock().unwrap().mismatch = None;
        let package = world.package("0.2.0");
        let mark = world.mark();
        let (seen, progress) = steps();
        let finished = replace_local(&world.env(), &package, &progress).await;
        assert_eq!(finished_connected(&finished), (false, true));
        assert!(finished.consumed);
        assert_eq!(
            finished.notice,
            Some(SetupNotice::Upgraded {
                from: "0.1.0-test".into(),
                to: "0.2.0".into()
            })
        );
        let calls = world.changes_since(mark);
        let position = |wanted: fn(&BackendCall) -> bool| calls.iter().position(wanted);
        let stop = position(|call| matches!(call, BackendCall::Stop { .. })).expect("stopped");
        let register = position(|call| matches!(call, BackendCall::Register { .. }));
        let start = position(|call| matches!(call, BackendCall::Start { .. })).expect("started");
        assert!(
            stop < register.expect("switched") && register.unwrap() < start,
            "{calls:?}"
        );
        // No lease was asked of the old Host.
        assert!(world.maintenance.lock().unwrap().asked.is_empty());
        assert!(seen.lock().unwrap().contains(&SetupStep::Stopping));
        let program = world.manager().inspect(&world.spec).unwrap().program;
        assert_eq!(program.unwrap().version, "0.2.0");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn concurrent_upgrade_to_the_same_program_is_already_current() {
        let world = FakeWorld::new();
        world.install();
        let package = world.package("0.2.0");
        // Another desktop or the CLI installed the same file first.
        world
            .manager()
            .install(&world.spec, &request_for(&package))
            .unwrap();
        world.start();
        let mark = world.mark();
        let finished = upgrade_local(&world.env(), &package, false, &|_: SetupStep| {}).await;
        assert!(matches!(finished.result, SetupResult::Connected { .. }));
        assert_eq!(finished.notice, Some(SetupNotice::AlreadyCurrent));
        assert!(finished.consumed);
        assert_eq!(world.changes_since(mark), Vec::new());
        assert!(world.maintenance.lock().unwrap().asked.is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn failed_upgrade_keeps_the_old_program_and_reports() {
        let world = FakeWorld::new();
        world.install();
        world.start();
        let package = world.package("0.2.0");
        // The new program cannot be started once it is switched in.
        world.backend.fail_next(BackendOp::Start);
        let finished = upgrade_local(&world.env(), &package, false, &|_: SetupStep| {}).await;
        match &finished.result {
            // Put back, and it came up again.
            SetupResult::Failed(SetupFailure::RolledBack { failure, ready }) => {
                assert_eq!(ready, &Ok(()));
                assert!(!failure.contains("--"), "{failure}");
            }
            SetupResult::Failed(failure) => panic!("expected a rolled-back update: {failure:?}"),
            _ => panic!("expected a failed update"),
        }
        assert!(!finished.consumed && finished.notice.is_none());
        let program = world.manager().inspect(&world.spec).unwrap().program;
        assert_eq!(program.unwrap().version, "0.1.0-test");
        assert!(package.staged.executable.exists());
    }

    #[tokio::test]
    async fn busy_stop_asks_and_forced_stop_stops_the_service() {
        let world = FakeWorld::new();
        world.install();
        world.start();
        world.maintenance.lock().unwrap().busy = true;
        let env = world.env();
        let mark = world.mark();
        let finished = stop_host(&env, false, &|_: SetupStep| {}).await;
        match &finished.result {
            SetupResult::Busy { pending, reasons } => {
                assert_eq!(*pending, Pending::Stop);
                assert_eq!(reasons, &["turn_running", "queued_input"]);
            }
            _ => panic!("expected the Host to be busy"),
        }
        assert_eq!(world.changes_since(mark), Vec::new());
        let finished = stop_host(&env, true, &|_: SetupStep| {}).await;
        assert!(matches!(finished.result, SetupResult::Stopped));
        assert!(
            !world
                .backend
                .status_process(&world.paths().key)
                .is_running()
        );
        assert_eq!(world.maintenance.lock().unwrap().asked, [false, true]);
    }

    #[tokio::test]
    async fn restart_connects_to_the_new_run() {
        let world = FakeWorld::new();
        world.install();
        world.start();
        world.maintenance.lock().unwrap().busy = true;
        let env = world.env();
        let finished = restart_host(&env, false, &|_: SetupStep| {}).await;
        assert!(matches!(
            finished.result,
            SetupResult::Busy {
                pending: Pending::Restart,
                ..
            }
        ));
        let finished = restart_host(&env, true, &|_: SetupStep| {}).await;
        let SetupResult::Connected { client, .. } = &finished.result else {
            panic!("expected a connection");
        };
        assert_eq!(
            client.welcome().unwrap().identity.epoch.as_str(),
            "epoch-after-restart"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_real_maintenance_control_can_be_made_and_used_on_the_blocking_pool() {
        // It runs its own runtime: that must not panic inside the worker's.
        let directory = tempfile::tempdir().unwrap();
        let spec = InstanceSpec {
            config_dir: directory.path().join("config"),
            is_default: false,
        };
        let paths = InstancePaths::resolve_in(&spec, &directory.path().join("run")).unwrap();
        let factory = MaintenanceEnv::local(ClientOptions::default()).control;
        let current = tokio::task::spawn_blocking(move || {
            let mut control = factory(paths, true).unwrap();
            control.current()
        })
        .await
        .unwrap();
        assert!(current.is_err(), "nothing listens there");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn replacing_a_host_that_can_drain_asks_under_a_lease_and_never_stops_it_by_the_os() {
        let world = FakeWorld::new();
        world.install();
        world.start();
        world.maintenance.lock().unwrap().busy = true;
        let package = world.package("0.2.0");
        let mark = world.mark();
        let finished = replace_local(&world.env(), &package, &|_: SetupStep| {}).await;
        assert!(
            matches!(
                finished.result,
                SetupResult::Busy {
                    pending: Pending::Upgrade(_),
                    ..
                }
            ),
            "not busy"
        );
        assert!(!finished.consumed);
        assert_eq!(world.changes_since(mark), Vec::new());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_replacement_failing_after_the_stop_starts_the_previous_host_again() {
        let world = FakeWorld::new();
        world.install();
        world.start();
        world.maintenance.lock().unwrap().incompatible = true;
        let package = world.package("0.2.0");
        world.backend.fail_next(BackendOp::Register);
        let mark = world.mark();
        let finished = replace_local(&world.env(), &package, &|_: SetupStep| {}).await;
        match &finished.result {
            SetupResult::Failed(SetupFailure::Upgrade(text)) => {
                assert!(text.contains("previous Host was started again"), "{text}")
            }
            _ => panic!("expected a failed update"),
        }
        assert!(!finished.consumed);
        let calls = world.changes_since(mark);
        assert!(
            matches!(calls.last(), Some(BackendCall::Start { .. })),
            "{calls:?}"
        );
        assert!(
            world
                .backend
                .status_process(&world.paths().key)
                .is_running()
        );
        let program = world.manager().inspect(&world.spec).unwrap().program;
        assert_eq!(program.unwrap().version, "0.1.0-test");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_replacement_that_cannot_start_the_previous_host_says_it_is_stopped() {
        let world = FakeWorld::new();
        world.install();
        world.start();
        world.maintenance.lock().unwrap().incompatible = true;
        let package = world.package("0.2.0");
        world.backend.fail_next(BackendOp::Register);
        world.backend.fail_next(BackendOp::Start);
        let finished = replace_local(&world.env(), &package, &|_: SetupStep| {}).await;
        match &finished.result {
            SetupResult::Failed(SetupFailure::Upgrade(text)) => {
                assert!(text.contains("now stopped"), "{text}")
            }
            _ => panic!("expected a failed update"),
        }
    }

    #[tokio::test]
    async fn a_restart_that_cannot_start_is_a_start_failure_not_a_stop_failure() {
        let world = FakeWorld::new();
        world.install();
        world.start();
        world.backend.fail_next(BackendOp::Start);
        let finished = restart_host(&world.env(), false, &|_: SetupStep| {}).await;
        assert!(
            matches!(finished.result, SetupResult::Failed(SetupFailure::Start(_))),
            "not a start failure"
        );
    }
}
