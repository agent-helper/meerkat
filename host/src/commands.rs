//! The management commands. The OS service goes through the shared
//! [`ServiceManager`]; the running Host is reached with the standard client over local IPC.
//! Nothing here edits Host files or kills a process: stopping asks the Host for a
//! maintenance lease and lets it shut itself down, and an OS stop is the user's explicit
//! `--force`. Results are structured; printing is the bin's.

use meerkat_client::maintenance::{self, StopError};
use meerkat_client::{Client, ClientError, ClientOptions, Endpoint, LocalMaintenance};
use meerkat_protocol::view::{
    ClientOperation, ClientReplyPayload, DeviceRole, HostIdentity, HostSettingsPatch,
    ListenerState, MAX_DESKTOP_PAGE_ITEMS, ManagedDevice, OperationFailure, PairingSnapshot,
    PairingState, RemoteOperation, RemoteStatusSnapshot,
};
use meerkat_service_manager::{
    AutoStartOutcome, HostIncarnation, InstallOutcome, InstallRequest, InstallSource,
    InstancePaths, InstanceSpec, InstanceStatus, ServiceError, ServiceManager, StartOutcome,
    UninstallOutcome, UpgradeError, UpgradeOutcome,
};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

impl From<StopError> for CommandError {
    fn from(error: StopError) -> Self {
        match error {
            StopError::Busy(reasons) => Self::Busy(reasons),
            StopError::Unreachable(reason) => Self::Unreachable(reason),
            StopError::Refused(reason) => Self::Refused(reason),
            StopError::ExitTimeout(within) => Self::ExitTimeout(within),
            StopError::NotInstalled(dir) => Self::NotInstalled(dir),
            StopError::NotReady(reason) => Self::NotReady(reason),
            StopError::Service(error) => Self::Service(error),
            StopError::Client(error) => Self::Client(error),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CommandError {
    #[error("hooks: {0}")]
    Hooks(String),
    #[error("cannot sign Host ownership claim: {0}")]
    Claim(&'static str),
    #[error("GitHub update failed: {0}")]
    Update(String),
    #[error("relay trust: {0}")]
    RelayTrust(std::io::Error),
    #[error("trusted directories: {0}")]
    Trust(#[from] std::io::Error),
    #[error("no trusted directory entry for {0}")]
    Untrusted(PathBuf),
    #[error(transparent)]
    Service(#[from] ServiceError),
    #[error(transparent)]
    Upgrade(#[from] UpgradeError),
    #[error(
        "the Host is busy ({0}); finish or stop that work first, or pass --cancel-running to \
         cancel it"
    )]
    Busy(String),
    #[error("the Host is not running for {0}")]
    NotRunning(PathBuf),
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
    #[error("remote control is off; pass --enable-remote to turn it on for pairing")]
    RemoteOff,
    #[error(transparent)]
    Client(#[from] ClientError),
    #[error("unexpected reply from the Host: {0}")]
    Unexpected(String),
}

pub use meerkat_client::maintenance::{StopOptions, Stopped};

#[derive(Clone, Debug)]
pub struct Installed {
    pub outcome: InstallOutcome,
    /// Auto start changed on an installation that was already there.
    pub auto_start: Option<AutoStartOutcome>,
}

#[derive(Clone, Debug)]
pub struct Started {
    pub outcome: StartOutcome,
    pub ready: HostIncarnation,
}

#[derive(Clone, Debug)]
pub struct HostStatus {
    pub identity: HostIdentity,
    pub remote: RemoteStatusSnapshot,
    /// Why the Host's settings could not be read or saved, if so.
    pub settings_error: Option<OperationFailure>,
}

#[derive(Clone, Debug)]
pub struct Status {
    pub instance: InstanceStatus,
    /// Why the running Host could not be asked, when it could not.
    pub host: Result<HostStatus, String>,
}

pub fn status(manager: &ServiceManager, spec: &InstanceSpec) -> Result<Status, CommandError> {
    let instance = manager.inspect(spec)?;
    let host = block_on(host_status(&instance.paths)).map_err(|error| error.to_string());
    Ok(Status { instance, host })
}

async fn host_status(paths: &InstancePaths) -> Result<HostStatus, CommandError> {
    let client = connect(paths).await?;
    let identity = client
        .welcome()
        .ok_or_else(|| CommandError::Unexpected("no handshake".into()))?
        .identity;
    let remote = match ask(
        &client,
        ClientOperation::Remote(RemoteOperation::ReadStatus),
    )
    .await?
    {
        ClientReplyPayload::Remote(status) => *status,
        other => return Err(unexpected(&other)),
    };
    let settings_error = match ask(&client, ClientOperation::ReadSettings).await? {
        ClientReplyPayload::Settings(settings) => settings.error,
        other => return Err(unexpected(&other)),
    };
    Ok(HostStatus {
        identity,
        remote,
        settings_error,
    })
}

/// Installs `source` as `version` and registers it without starting it; `auto_start`
/// `Some` sets start-at-login either way.
pub fn install_service(
    manager: &ServiceManager,
    spec: &InstanceSpec,
    source: &Path,
    version: &str,
    auto_start: Option<bool>,
) -> Result<Installed, CommandError> {
    let request = InstallRequest {
        source: source.to_owned(),
        version: version.to_owned(),
        origin: InstallSource::Cli,
        auto_start,
    };
    let outcome = manager.install(spec, &request)?;
    let manifest = match &outcome {
        InstallOutcome::Installed { manifest, .. }
        | InstallOutcome::AlreadyInstalled { manifest, .. } => manifest,
    };
    let auto_start = match auto_start {
        Some(wanted) if manifest.auto_start != wanted => {
            Some(manager.set_auto_start(spec, wanted)?)
        }
        _ => None,
    };
    Ok(Installed {
        outcome,
        auto_start,
    })
}

/// Set up the packaged Host. Keep an existing service's preferences and ask a
/// running Host for a maintenance lease before replacing its program.
pub fn setup(
    manager: &ServiceManager,
    spec: &InstanceSpec,
    source: &Path,
    version: &str,
    ready_timeout: Duration,
) -> Result<Started, CommandError> {
    let status = manager.inspect(spec)?;
    if status.manifest.is_some() {
        upgrade(manager, spec, source, version)?;
        if !status.service.registered {
            install_service(manager, spec, source, version, None)?;
        }
    } else {
        install_service(manager, spec, source, version, Some(true))?;
    }
    start(manager, spec, ready_timeout)
}

/// Sets start-at-login for the installed service; without an installation there is
/// nothing to register, so it reports `NotInstalled`.
pub fn set_auto_start(
    manager: &ServiceManager,
    spec: &InstanceSpec,
    enabled: bool,
) -> Result<AutoStartOutcome, CommandError> {
    manager
        .set_auto_start(spec, enabled)
        .map_err(|error| match error {
            ServiceError::NotInstalled(dir) => CommandError::NotInstalled(dir),
            other => other.into(),
        })
}

/// Stops the Host as [`stop`] does, then removes the service registration. Host data stays.
pub fn uninstall_service(
    manager: &ServiceManager,
    spec: &InstanceSpec,
    options: &StopOptions,
) -> Result<(Stopped, UninstallOutcome), CommandError> {
    let stopped = stop(manager, spec, options)?;
    Ok((stopped, manager.uninstall(spec)?))
}

/// Starts the installed service and waits until the Host answers.
pub fn start(
    manager: &ServiceManager,
    spec: &InstanceSpec,
    ready_timeout: Duration,
) -> Result<Started, CommandError> {
    let (outcome, ready) = maintenance::start_local(manager, spec, ready_timeout)?;
    Ok(Started { outcome, ready })
}

/// Asks the running Host (service or foreground) for a maintenance lease and commits it,
/// so the Host shuts itself down; waits until it released the instance. Without an
/// answering Host, only `force` stops the service, through the OS.
pub fn stop(
    manager: &ServiceManager,
    spec: &InstanceSpec,
    options: &StopOptions,
) -> Result<Stopped, CommandError> {
    Ok(maintenance::stop_local(manager, spec, options)?)
}

/// Stops the service's Host as [`stop`] does, then starts it and waits until it answers.
pub fn restart(
    manager: &ServiceManager,
    spec: &InstanceSpec,
    options: &StopOptions,
    ready_timeout: Duration,
) -> Result<Started, CommandError> {
    let ready = maintenance::restart_local(manager, spec, options, ready_timeout)?;
    // A restart always starts afresh; the PID is the OS backend's, not printed.
    Ok(Started {
        outcome: StartOutcome::Started { pid: None },
        ready,
    })
}

/// Replaces the installed program with `source` as `version`: a running Host hands over
/// under a maintenance lease and only when idle (see [`ServiceManager::upgrade`]).
pub fn upgrade(
    manager: &ServiceManager,
    spec: &InstanceSpec,
    source: &Path,
    version: &str,
) -> Result<UpgradeOutcome, CommandError> {
    let paths = manager.inspect(spec)?.paths;
    let mut control = LocalMaintenance::new(paths)?;
    let request = InstallRequest {
        source: source.to_owned(),
        version: version.to_owned(),
        origin: InstallSource::Cli,
        auto_start: None,
    };
    Ok(manager.upgrade(spec, &request, &mut control)?)
}

/// Every paired device, all pages read.
pub async fn devices(client: &Client) -> Result<Vec<ManagedDevice>, CommandError> {
    Ok(device_pages(client).await?.0)
}

/// The devices and the revision their list was read at.
async fn device_pages(client: &Client) -> Result<(Vec<ManagedDevice>, u64), CommandError> {
    let mut devices = Vec::new();
    let mut cursor = None;
    loop {
        let read = RemoteOperation::ReadDevices {
            cursor,
            limit: MAX_DESKTOP_PAGE_ITEMS,
        };
        match ask(client, ClientOperation::Remote(read)).await? {
            ClientReplyPayload::Devices(page) => {
                devices.extend(page.devices);
                match page.next_cursor {
                    Some(next) => cursor = Some(next),
                    None => return Ok((devices, page.revision)),
                }
            }
            other => return Err(unexpected(&other)),
        }
    }
}

/// Revokes a paired device: it can no longer connect.
pub async fn revoke_device(client: &Client, device_id: &str) -> Result<(), CommandError> {
    let (_, revision) = device_pages(client).await?;
    let revoke = RemoteOperation::RevokeDevice {
        device_id: device_id.to_owned(),
        expected_revision: revision,
    };
    ask(client, ClientOperation::Remote(revoke)).await?;
    Ok(())
}

/// How often a pairing in progress is read again.
const PAIRING_READ: Duration = Duration::from_millis(500);

/// Pairs a device using the Host's default role (first owner, then controller): `show` gets the pairing payload (the QR code's text)
/// each time it changes; ends with the pairing's final state. Remote control must be on;
/// `enable_remote` turns it on in the saved settings first. Leaving early (closing the
/// connection) cancels the pairing.
pub async fn pair(
    client: &Client,
    enable_remote: bool,
    show: impl FnMut(&str),
) -> Result<PairingSnapshot, CommandError> {
    pair_as(client, enable_remote, None, show).await
}

pub async fn pair_as(
    client: &Client,
    enable_remote: bool,
    role: Option<DeviceRole>,
    mut show: impl FnMut(&str),
) -> Result<PairingSnapshot, CommandError> {
    if !remote_listening(client).await? {
        if !enable_remote {
            return Err(CommandError::RemoteOff);
        }
        enable_remote_control(client).await?;
    }
    let start = RemoteOperation::StartPairing { role };
    let pairing_id = match client.request(ClientOperation::Remote(start)).await {
        Ok(reply) => reply.id,
        Err(ClientError::Failed { failure, .. }) if failure.code == "remote_off" => {
            return Err(CommandError::RemoteOff);
        }
        Err(error) => return Err(error.into()),
    };
    let mut shown: Option<String> = None;
    loop {
        let read = RemoteOperation::ReadPairing {
            pairing_id: pairing_id.clone(),
        };
        match client.request(ClientOperation::Remote(read)).await {
            Ok(reply) => match reply.payload {
                ClientReplyPayload::Pairing(snapshot) => match snapshot.state {
                    PairingState::Showing => {
                        if let Some(payload) = &snapshot.payload
                            && shown.as_deref() != Some(payload.as_str())
                        {
                            show(payload.as_str());
                            shown = Some(payload.as_str().to_owned());
                        }
                    }
                    _ => return Ok(*snapshot),
                },
                other => return Err(unexpected(&other)),
            },
            // The code is on its way from the remote thread.
            Err(ClientError::Failed { failure, .. }) if failure.code == "pairing_pending" => {}
            Err(error) => return Err(error.into()),
        }
        tokio::time::sleep(PAIRING_READ).await;
    }
}

async fn remote_listening(client: &Client) -> Result<bool, CommandError> {
    match ask(client, ClientOperation::Remote(RemoteOperation::ReadStatus)).await? {
        ClientReplyPayload::Remote(status) => Ok(status.enabled
            && status
                .peer
                .is_some_and(|peer| peer.state == ListenerState::Listening)),
        other => Err(unexpected(&other)),
    }
}

/// Saves remote control on, then waits until it listens.
async fn enable_remote_control(client: &Client) -> Result<(), CommandError> {
    let revision = match ask(client, ClientOperation::ReadSettings).await? {
        ClientReplyPayload::Settings(settings) => settings.revision,
        other => return Err(unexpected(&other)),
    };
    let update = ClientOperation::UpdateSettings {
        expected_revision: revision,
        patch: HostSettingsPatch {
            remote_enabled: Some(true),
            ..Default::default()
        },
    };
    ask(client, update).await?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !remote_listening(client).await? {
        if Instant::now() >= deadline {
            return Err(CommandError::Refused(
                "remote control was turned on but does not listen; see `status`".into(),
            ));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    Ok(())
}

/// A client of the running Host of `paths`.
pub async fn connect(paths: &InstancePaths) -> Result<Client, CommandError> {
    Client::connect(Endpoint::Local(paths.clone()), ClientOptions::default())
        .await
        .map_err(|error| match error {
            ClientError::Connect(_) => CommandError::NotRunning(paths.config_dir.clone()),
            other => other.into(),
        })
}

async fn ask(
    client: &Client,
    operation: ClientOperation,
) -> Result<ClientReplyPayload, CommandError> {
    Ok(client.request(operation).await?.payload)
}

fn unexpected(payload: &ClientReplyPayload) -> CommandError {
    CommandError::Unexpected(format!("{payload:?}"))
}

/// Runs `future` on a current-thread runtime of its own.
pub fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a current-thread runtime")
        .block_on(future)
}
