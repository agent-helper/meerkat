//! The caller's half of a managed shutdown ([`MaintenanceControl`]) over local IPC, shared by
//! the Host CLI and desktop: the service manager drives it, the Host decides. Blocking — it
//! runs its own current-thread runtime, so call it from a worker thread, never from inside
//! an async runtime.

use crate::{Client, ClientError, ClientOptions, Endpoint, NotSentReason};
use meerkat_protocol::view::{
    ClientOperation, ClientReplyPayload, Epoch, LeaseRef, MaintenanceOperation, SecretString,
};
use meerkat_service_manager::{
    HostIncarnation, InstanceGuard, InstancePaths, InstanceSpec, MaintenanceControl,
    MaintenanceError, MaintenanceLease, ProcessState, ServiceError, ServiceManager, StartOutcome,
};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Between connection attempts while waiting for a Host to come up.
const RETRY: Duration = Duration::from_millis(100);

pub struct LocalMaintenance {
    paths: InstancePaths,
    options: ClientOptions,
    runtime: tokio::runtime::Runtime,
    client: Option<Client>,
    /// What [`MaintenanceControl::prepare`] asks for: see [`Self::cancelling_running`].
    cancel_running: bool,
}

impl LocalMaintenance {
    pub fn new(paths: InstancePaths) -> Result<Self, ClientError> {
        Self::with_options(paths, ClientOptions::default())
    }

    pub fn with_options(paths: InstancePaths, options: ClientOptions) -> Result<Self, ClientError> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| ClientError::Connect(format!("Cannot start a runtime: {error}")))?;
        Ok(Self {
            paths,
            options,
            runtime,
            client: None,
            cancel_running: false,
        })
    }

    /// Makes [`MaintenanceControl::prepare`] ask for its lease even while work runs, which
    /// the shutdown then cancels: only for the user's explicit choice (a forced update).
    pub fn cancelling_running(mut self) -> Self {
        self.cancel_running = true;
        self
    }

    /// Like [`MaintenanceControl::prepare`], but `cancel_running` asks for the lease even
    /// while work runs, which the shutdown then cancels: only on the user's explicit choice.
    pub fn prepare_shutdown(
        &mut self,
        cancel_running: bool,
    ) -> Result<MaintenanceLease, MaintenanceError> {
        let reply = self.request(MaintenanceOperation::PrepareShutdown { cancel_running })?;
        match reply {
            ClientReplyPayload::MaintenanceLease(grant) => Ok(MaintenanceLease {
                token: grant.token.as_str().to_owned(),
                epoch: grant.identity.epoch.as_str().to_owned(),
                generation: grant.generation,
                ttl: Duration::from_millis(u64::from(grant.expires_in_ms)),
            }),
            other => Err(MaintenanceError::Incompatible(format!(
                "unexpected reply to prepare_shutdown: {other:?}"
            ))),
        }
    }

    /// A connected client, connecting first when there is none or it lost its Host.
    fn client(&mut self) -> Result<&Client, MaintenanceError> {
        let live = self
            .client
            .as_ref()
            .is_some_and(|client| client.state() == crate::ConnectionState::Connected);
        if !live {
            self.client = None;
            let endpoint = Endpoint::Local(self.paths.clone());
            let client = self
                .runtime
                .block_on(Client::connect(endpoint, self.options.clone()))
                .map_err(unavailable)?;
            self.client = Some(client);
        }
        Ok(self.client.as_ref().expect("connected above"))
    }

    fn incarnation(&mut self) -> Result<HostIncarnation, MaintenanceError> {
        let welcome = self.client()?.welcome().ok_or_else(|| {
            MaintenanceError::Unavailable("the Host did not complete its handshake".into())
        })?;
        Ok(HostIncarnation {
            epoch: welcome.identity.epoch.as_str().to_owned(),
            // The handshake does not carry it; the OS backend's PID is authoritative.
            pid: None,
        })
    }

    fn request(
        &mut self,
        operation: MaintenanceOperation,
    ) -> Result<ClientReplyPayload, MaintenanceError> {
        self.send(None, operation)
    }

    fn send(
        &mut self,
        epoch: Option<&Epoch>,
        operation: MaintenanceOperation,
    ) -> Result<ClientReplyPayload, MaintenanceError> {
        let client = self.client()?.clone();
        let operation = ClientOperation::Maintenance(operation);
        let reply = match epoch {
            Some(epoch) => self.runtime.block_on(client.request_for(epoch, operation)),
            None => self.runtime.block_on(client.request(operation)),
        };
        reply.map(|reply| reply.payload).map_err(refusal)
    }
}

impl MaintenanceControl for LocalMaintenance {
    fn current(&mut self) -> Result<HostIncarnation, MaintenanceError> {
        self.incarnation()
    }

    fn prepare(&mut self) -> Result<MaintenanceLease, MaintenanceError> {
        self.prepare_shutdown(self.cancel_running)
    }

    fn cancel(&mut self, lease: &MaintenanceLease) -> Result<(), MaintenanceError> {
        let token = secret(&lease.token)?;
        self.request(MaintenanceOperation::CancelMaintenance { token })
            .map(|_| ())
    }

    fn commit(&mut self, lease: &MaintenanceLease) -> Result<(), MaintenanceError> {
        let epoch = Epoch::new(lease.epoch.clone())
            .map_err(|error| MaintenanceError::Rejected(error.to_string()))?;
        let lease = LeaseRef {
            token: secret(&lease.token)?,
            epoch: epoch.clone(),
            generation: lease.generation,
        };
        // Sent only to the run the lease is bound to.
        self.send(Some(&epoch), MaintenanceOperation::CommitShutdown(lease))
            .map(|_| ())
    }

    fn wait_ready(&mut self, timeout: Duration) -> Result<HostIncarnation, MaintenanceError> {
        // The old run's connection says nothing about the new one.
        self.client = None;
        let deadline = Instant::now() + timeout;
        loop {
            match self.incarnation() {
                Ok(ready) => return Ok(ready),
                Err(MaintenanceError::Unavailable(reason)) => {
                    if Instant::now() + RETRY > deadline {
                        return Err(MaintenanceError::Unavailable(format!(
                            "the Host was not ready within {timeout:?}: {reason}"
                        )));
                    }
                    std::thread::sleep(RETRY);
                }
                Err(error) => return Err(error),
            }
        }
    }
}

fn secret(token: &str) -> Result<SecretString, MaintenanceError> {
    SecretString::new(token).map_err(|_| MaintenanceError::Rejected("invalid lease token".into()))
}

fn unavailable(error: ClientError) -> MaintenanceError {
    match error {
        ClientError::Incompatible(reason) => MaintenanceError::Incompatible(reason),
        other @ ClientError::RevisionMismatch { .. } => {
            MaintenanceError::Incompatible(other.to_string())
        }
        other => MaintenanceError::Unavailable(other.to_string()),
    }
}

/// How the manager reads each way a maintenance request can end: a busy Host carries its
/// reasons in `Busy`. Shared with callers that send maintenance over a remote client.
pub fn refusal(error: ClientError) -> MaintenanceError {
    match error {
        ClientError::Failed { failure, .. } => match failure.code.as_str() {
            "busy" => MaintenanceError::Busy(failure.message),
            "unsupported_operation" => MaintenanceError::Incompatible(failure.message),
            _ => MaintenanceError::Rejected(format!("{}: {}", failure.code, failure.message)),
        },
        ClientError::NotSent {
            reason: NotSentReason::EpochChanged { .. },
        } => MaintenanceError::Rejected("the Host restarted since the lease was granted".into()),
        other => unavailable(other),
    }
}

/// What stopping the local Host may do.
#[derive(Clone, Debug)]
pub struct StopOptions {
    /// Stop even while work runs, is queued or waits for an answer: the Host cancels it.
    pub cancel_running: bool,
    /// The Host does not answer: stop it through the OS service instead.
    pub force: bool,
    /// After the commit: the Host's 15 s cleanup budget plus margin.
    pub exit_timeout: Duration,
}

impl Default for StopOptions {
    fn default() -> Self {
        Self {
            cancel_running: false,
            force: false,
            exit_timeout: Duration::from_secs(25),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stopped {
    /// The Host shut itself down under a maintenance lease. `last_exit`: as the service saw
    /// it, when it ran there.
    ByLease {
        epoch: String,
        last_exit: Option<i32>,
    },
    /// Stopped through the OS service on `force`.
    ByService,
    NotRunning,
}

#[derive(Debug, thiserror::Error)]
pub enum StopError {
    #[error(
        "the Host is busy ({0}); finish or stop that work first, or pass --cancel-running to \
         cancel it"
    )]
    Busy(String),
    #[error(
        "the Host does not answer ({0}); `stop --force` stops it through the OS service, \
         cancelling its running work"
    )]
    Unreachable(String),
    #[error("the Host refused: {0}")]
    Refused(String),
    #[error("the Host did not exit within {0:?}; it was not killed")]
    ExitTimeout(Duration),
    #[error(
        "{0} is not installed as a service: run `install-service` first, or stop and start a \
         foreground `serve` yourself"
    )]
    NotInstalled(PathBuf),
    #[error("the Host did not become ready: {0}")]
    NotReady(String),
    #[error(transparent)]
    Service(#[from] ServiceError),
    #[error(transparent)]
    Client(#[from] ClientError),
}

fn refused(error: MaintenanceError) -> StopError {
    match error {
        MaintenanceError::Busy(reasons) => StopError::Busy(reasons),
        MaintenanceError::Unavailable(reason) => StopError::Unreachable(reason),
        other => StopError::Refused(other.to_string()),
    }
}

/// Asks the running Host (service or foreground) for a maintenance lease and commits it,
/// so the Host shuts itself down; waits until it released the instance. Without an
/// answering Host, only `force` stops the service, through the OS. Blocking.
pub fn stop_local(
    manager: &ServiceManager,
    spec: &InstanceSpec,
    options: &StopOptions,
) -> Result<Stopped, StopError> {
    let status = manager.inspect(spec)?;
    let paths = status.paths.clone();
    let mut control = LocalMaintenance::new(paths.clone())?;
    let before = match control.current() {
        Ok(before) => before,
        Err(error) => {
            let running = status.service.process.is_running();
            if !running && InstanceGuard::acquire(&paths)?.is_some() {
                // Nothing runs; an idle loaded job is unloaded so it cannot start again.
                if status.service.registered {
                    manager.stop(spec)?;
                }
                return Ok(Stopped::NotRunning);
            }
            if options.force && running {
                manager.stop(spec)?;
                return Ok(Stopped::ByService);
            }
            return Err(StopError::Unreachable(error.to_string()));
        }
    };
    let lease = control
        .prepare_shutdown(options.cancel_running)
        .map_err(refused)?;
    match control.commit(&lease) {
        // A lost reply may still have committed: the exit decides.
        Ok(()) | Err(MaintenanceError::Unavailable(_)) => {}
        Err(error) => return Err(refused(error)),
    }
    wait_released(&paths, options.exit_timeout)?;
    let last_exit = match manager.inspect(spec)?.service.process {
        ProcessState::Stopped { last_exit } => last_exit,
        _ => None,
    };
    // Unloaded: the supervisor does not start it again before an explicit start (auto start
    // at the next login stays as configured).
    if status.service.registered {
        manager.stop(spec)?;
    }
    Ok(Stopped::ByLease {
        epoch: before.epoch,
        last_exit,
    })
}

/// Starts the installed service and waits until the Host answers.
pub fn start_local(
    manager: &ServiceManager,
    spec: &InstanceSpec,
    ready_timeout: Duration,
) -> Result<(StartOutcome, HostIncarnation), StopError> {
    let outcome = manager.start(spec)?;
    let paths = manager.inspect(spec)?.paths;
    let ready = LocalMaintenance::new(paths)?
        .wait_ready(ready_timeout)
        .map_err(|error| StopError::NotReady(error.to_string()))?;
    Ok((outcome, ready))
}

/// Stops the service's Host as [`stop_local`] does, then starts it and waits until it
/// answers. Refused before anything is asked of the Host when it is not installed.
pub fn restart_local(
    manager: &ServiceManager,
    spec: &InstanceSpec,
    options: &StopOptions,
    ready_timeout: Duration,
) -> Result<HostIncarnation, StopError> {
    let status = manager.inspect(spec)?;
    if status.manifest.is_none() {
        return Err(StopError::NotInstalled(status.paths.config_dir));
    }
    stop_local(manager, spec, options)?;
    start_local(manager, spec, ready_timeout).map(|(_, ready)| ready)
}

/// Waits until no Host holds the instance: the one asked to stop has exited.
fn wait_released(paths: &InstancePaths, within: Duration) -> Result<(), StopError> {
    let deadline = Instant::now() + within;
    loop {
        if InstanceGuard::acquire(paths)?.is_some() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(StopError::ExitTimeout(within));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
