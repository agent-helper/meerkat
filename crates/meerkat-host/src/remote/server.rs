//! The remote owner: authenticates peer connections on the local
//! network, shows pairing codes and registers paired phones.
//!
//! One std thread runs a current-thread tokio runtime for the whole life of
//! the app (the device list is needed while remote control is off, too). Its
//! main loop alone owns the device store, the pairing codes, the host
//! identity and the endpoint. Connection tasks do QUIC authentication and message I/O; whatever touches shared state they ask of the
//! main loop (a request with a oneshot reply), which handles one request at a
//! time — so two phones racing with one code cannot both win.

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use meerkat_protocol::{
    connectivity::{INVITATION_BYTES, INVITATION_TTL_SECS},
    v1 as pb,
    view::{DeviceRole, OperationFailure},
};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;

use super::devices::{Device, DeviceStore};
use super::identity::HostIdentity;
use super::managed;
use super::{devices_path, key_path};
use meerkat_connectivity::identity::{decode_p256_spki, encode_p256_spki};
use meerkat_connectivity::managed::endpoint_hex;

/// The most characters of a phone's name or model that are kept.
const MAX_LABEL: usize = 64;
/// How long quitting waits for connections to say `bye`.
const SHUTDOWN_GRACE: Duration = Duration::from_millis(500);
/// Pause after a failed `accept` (such as too many open files), which would
/// otherwise fail again at once.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);

/// How the remote peer owner accesses Host services and limits connections.
#[derive(Clone, Debug)]
pub struct RemoteOptions {
    pub dispatcher: Option<crate::host::HostHandle>,
    pub control: Option<super::control::Handler>,
    pub catalog: super::catalog::Catalog,
    /// Instance directory containing the Host database and the remote identity keys.
    pub config_dir: PathBuf,
    /// Shown by clients in the authenticated session welcome.
    /// Empty: the remote thread asks [`computer_name`](super::computer_name),
    /// which may block (on DNS), so a UI thread need not.
    pub host_name: String,
    pub max_connections: usize,
}

impl RemoteOptions {
    pub fn new(config_dir: PathBuf, host_name: String) -> Self {
        Self {
            dispatcher: None,
            control: None,
            catalog: super::catalog::Catalog::default(),
            config_dir,
            host_name,
            max_connections: 16,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteCommand {
    /// Reports that peer setup is required for an enabled configuration without an endpoint.
    PeerSetupRequired,
    /// Says `bye` to paired phones, stops listening, drops the pairing code.
    Disable,
    ConfigurePeer(Option<crate::host_core::settings::PeerConfig>, bool),
    /// Shows a pairing code (only while listening); it is renewed until a
    /// phone pairs or pairing is cancelled.
    StartPairing,
    StartPairingWith(Option<meerkat_protocol::view::DeviceRole>),
    /// HostCore-owned generation, returned with every result from this invitation.
    StartPairingTracked {
        generation: u64,
        role: Option<meerkat_protocol::view::DeviceRole>,
    },
    CancelPairing,
    CancelPairingTracked(u64),
    /// Removes a paired phone by device id, whether listening or not, and
    /// closes its connections with `device_revoked`.
    Revoke(String),
    RevokeChecked {
        id: String,
        change_id: Option<String>,
        protect_owner: bool,
    },
    SetRole {
        id: String,
        change_id: Option<String>,
        role: meerkat_protocol::view::DeviceRole,
        protect_owner: bool,
    },
    /// Desktop-only alias, available even while remote control is off.
    Rename {
        id: String,
        name: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteEvent {
    DeviceChangeFinished(String),
    /// The paired phones, sent at start and whenever the list changes.
    Devices(Result<Vec<Device>, String>),
    PeerStatus(meerkat_protocol::view::PeerStatus),
    Pairing(u64, PairingView),
    PairingError(u64, RemoteError),
    /// Something the user should be told, such as a failed save.
    Error(RemoteError),
}

/// What the remote thread could not do, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteError {
    pub kind: RemoteErrorKind,
    /// Why, in English, as the store or the file system said.
    pub message: String,
}

impl RemoteError {
    pub fn new(kind: RemoteErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteErrorKind {
    /// The phone is removed for this run, but its removal did not save: it comes back
    /// after a restart.
    RevokeNotSaved,
    /// A phone's new name did not save.
    RenameNotSaved,
    RoleNotSaved,
    /// The phone to rename is no longer paired.
    DeviceNotPaired,
    /// A newly paired phone did not save; its code is spent.
    PairingNotSaved,
    /// A reconnected phone's last connection did not save; it was turned away.
    ReconnectNotSaved,
}

#[derive(Clone, PartialEq, Eq)]
pub enum PairingView {
    Idle,
    /// The QR code's text, and when its code runs out (the server's monotonic
    /// clock, for the countdown). The text holds the pairing code: never log it
    /// (`Debug` leaves it out).
    Showing {
        url: String,
        expires_at: Instant,
        role: DeviceRole,
    },
    Paired {
        name: String,
        model: String,
    },
}

impl fmt::Debug for PairingView {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Idle => formatter.write_str("Idle"),
            Self::Showing {
                expires_at, role, ..
            } => formatter
                .debug_struct("Showing")
                .field("url", &format_args!("<redacted>"))
                .field("expires_at", expires_at)
                .field("role", role)
                .finish(),
            Self::Paired { name, model } => formatter
                .debug_struct("Paired")
                .field("name", name)
                .field("model", model)
                .finish(),
        }
    }
}

/// Commands go to the remote thread without blocking. Dropping the handle
/// says `bye` to paired phones, waits for that at most 500 ms, stops the
/// thread and joins it.
pub struct RemoteHandle {
    peer_admission: Arc<tokio::sync::Semaphore>,
    commands: Option<mpsc::UnboundedSender<OwnerCommand>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

pub struct PeerListenerInfo {
    pub address: meerkat_connectivity::PeerAddress,
    pub binding: meerkat_connectivity::identity::IdentityBinding,
}
enum PeerCommand {
    Enable {
        config: meerkat_connectivity::ConnectivityConfig,
        reply: oneshot::Sender<Result<PeerListenerInfo, String>>,
    },
    Invite {
        role: Option<meerkat_protocol::view::DeviceRole>,
        reply: InvitationReply,
    },
}
// One FIFO for all invitation/settings effects; peer requests retain one queued slot.
enum OwnerCommand {
    Control(RemoteCommand),
    Peer(PeerCommand, tokio::sync::OwnedSemaphorePermit),
}
impl PeerCommand {
    fn reject(self) {
        match self {
            Self::Enable { reply, .. } => {
                let _ = reply.send(Err("peer startup busy or stopped".into()));
            }
            Self::Invite { reply, .. } => {
                let _ = reply.send(Err("peer startup busy or stopped".into()));
            }
        }
    }
}
pub(crate) type InvitationReply =
    oneshot::Sender<Result<Option<super::peer::pairing::Invitation>, String>>;

impl RemoteHandle {
    fn try_peer(&self, command: PeerCommand) {
        let Some(commands) = &self.commands else {
            command.reject();
            return;
        };
        let Ok(permit) = self.peer_admission.clone().try_acquire_owned() else {
            command.reject();
            return;
        };
        if let Err(error) = commands.send(OwnerCommand::Peer(command, permit))
            && let OwnerCommand::Peer(command, _) = error.0
        {
            command.reject();
        }
    }
    pub(crate) fn request_invitation(
        &self,
        role: Option<meerkat_protocol::view::DeviceRole>,
        reply: InvitationReply,
    ) {
        self.try_peer(PeerCommand::Invite { role, reply });
    }
    pub(crate) fn request_peer(
        &self,
        config: meerkat_connectivity::ConnectivityConfig,
        reply: oneshot::Sender<Result<PeerListenerInfo, String>>,
    ) {
        self.try_peer(PeerCommand::Enable { config, reply });
    }
    /// Explicit unified endpoint startup; serialized with all other owner effects.
    pub async fn enable_peer(
        &self,
        config: meerkat_connectivity::ConnectivityConfig,
    ) -> Result<PeerListenerInfo, String> {
        let (reply, rx) = oneshot::channel();
        let permit = self
            .peer_admission
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| "remote stopped")?;
        self.commands
            .as_ref()
            .ok_or("remote stopped")?
            .send(OwnerCommand::Peer(
                PeerCommand::Enable { config, reply },
                permit,
            ))
            .map_err(|_| "remote stopped")?;
        rx.await.map_err(|_| "remote stopped".to_string())?
    }

    pub fn send(&self, command: RemoteCommand) {
        if let Some(commands) = &self.commands {
            let _ = commands.send(OwnerCommand::Control(command));
        }
    }
}

impl Drop for RemoteHandle {
    fn drop(&mut self) {
        // Closing the channel is the remote thread's signal to shut down.
        self.commands = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Starts the remote thread. It loads the device list and reports
/// `Devices(..)` and `Status(Off)`; `on_event` runs on that thread.
pub fn spawn(
    options: RemoteOptions,
    on_event: impl FnMut(RemoteEvent) + Send + 'static,
) -> std::io::Result<RemoteHandle> {
    let (commands, received) = mpsc::unbounded_channel();
    let peer_admission = Arc::new(tokio::sync::Semaphore::new(1));
    let thread = std::thread::Builder::new()
        .name("meerkat-remote".into())
        .spawn(move || {
            let (mut options, mut on_event) = (options, on_event);
            if options.host_name.is_empty() {
                options.host_name = super::computer_name();
            }
            match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime.block_on(Server::new(options, on_event).run(received)),
                Err(error) => on_event(peer_worker_failed(format!(
                    "couldn't start the remote control runtime: {error}"
                ))),
            }
        })?;
    Ok(RemoteHandle {
        peer_admission,
        commands: Some(commands),
        thread: Some(thread),
    })
}

pub(crate) fn peer_worker_failed(message: String) -> RemoteEvent {
    use meerkat_protocol::view::{ListenerState, PeerStatus};
    RemoteEvent::PeerStatus(PeerStatus {
        state: ListenerState::Failed,
        bound_address: None,
        endpoint_id: Vec::new(),
        direct_addresses: Vec::new(),
        relay_urls: Vec::new(),
        error: Some(OperationFailure {
            code: "peer_listen_failed".into(),
            message,
        }),
    })
}

// ---------------------------------------------------------------------------
// The main loop
// ---------------------------------------------------------------------------

struct Server<F> {
    peer_tasks: JoinSet<()>,
    pending_admission: Arc<tokio::sync::Semaphore>,
    peer_config: Option<crate::host_core::settings::PeerConfig>,
    peer_relay_qad: Option<pb::RelayQadConfig>,
    managed_control: Option<managed::Control>,
    managed_candidates: Option<meerkat_connectivity::candidates::PeerCandidates>,
    managed_leases: managed::Leases,
    managed_sync: JoinSet<managed::Synced>,
    managed_issues: JoinSet<(String, Instant, Option<String>)>,
    managed_invitation: Option<(String, Instant)>,
    peer_retiring: Option<tokio::task::JoinHandle<()>>,
    peer_invites: super::peer::pairing::InvitationBook,
    // Kept across owner select turns: cancelling Endpoint::accept after it consumes
    // Incoming would drop an in-progress QUIC handshake.
    peer_accept: Option<PeerAccept>,
    peer_endpoint: Option<meerkat_connectivity::Endpoint>,
    peer_binding: Option<meerkat_connectivity::identity::IdentityBinding>,
    peer_connections: HashMap<String, meerkat_connectivity::PeerConnection>,
    options: RemoteOptions,
    on_event: F,
    store: Result<DeviceStore, String>,
    pairing_role: meerkat_protocol::view::DeviceRole,
    pairing_generation: u64,
    requests: mpsc::UnboundedReceiver<Ask>,
    ask: mpsc::UnboundedSender<Ask>,
}

/// A connection task's request to the main loop.
enum Ask {
    Pair {
        secret: [u8; INVITATION_BYTES],
        key: [u8; 65],
        name: String,
        connection: meerkat_connectivity::PeerConnection,
        reply: oneshot::Sender<Option<(String, meerkat_protocol::view::DeviceRole)>>,
    },
    DeviceKey {
        device_id: String,
        reply: oneshot::Sender<Option<[u8; 65]>>,
    },
    CommitAuthentication {
        device_id: String,
        key: [u8; 65],
        connection: meerkat_connectivity::PeerConnection,
        reply: oneshot::Sender<Option<meerkat_protocol::view::DeviceRole>>,
    },
    ManagedRelayReady {
        device_id: String,
        endpoint_id: String,
        reply: oneshot::Sender<bool>,
    },
    SetProfile {
        device_id: String,
        key: [u8; 65],
        connection: meerkat_connectivity::PeerConnection,
        profile: meerkat_protocol::view::ClientProfile,
        reply: oneshot::Sender<Result<(), &'static str>>,
    },
}

impl<F: FnMut(RemoteEvent)> Server<F> {
    fn new(options: RemoteOptions, on_event: F) -> Self {
        let store = DeviceStore::load(&devices_path(&options.config_dir));
        if let Err(error) = &store {
            log::warn!("Couldn't load the paired phones: {error}");
        }
        let managed_control = load_managed(&options.config_dir, || {
            super::peer::identity::load_network_key_with_provisioning(
                &super::peer::identity::network_key_path(&options.config_dir),
                false,
            )
        });
        let (ask, requests) = mpsc::unbounded_channel();
        Self {
            peer_tasks: JoinSet::new(),
            pending_admission: Arc::new(tokio::sync::Semaphore::new(options.max_connections)),
            peer_config: None,
            peer_relay_qad: None,
            managed_control,
            managed_candidates: None,
            managed_leases: Default::default(),
            managed_sync: JoinSet::new(),
            managed_issues: JoinSet::new(),
            managed_invitation: None,
            peer_retiring: None,
            peer_invites: Default::default(),
            peer_accept: None,
            peer_endpoint: None,
            peer_binding: None,
            peer_connections: HashMap::new(),
            pairing_role: meerkat_protocol::view::DeviceRole::Controller,
            pairing_generation: 0,
            options,
            on_event,
            store,
            requests,
            ask,
        }
    }

    async fn run(mut self, mut commands: mpsc::UnboundedReceiver<OwnerCommand>) {
        self.emit_devices();
        self.publish_peer_status(None);
        let mut managed_tick = tokio::time::interval(Duration::from_secs(5));
        managed_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = managed_tick.tick(), if self.managed_control.is_some() => self.sync_managed(),
                Some(result) = self.managed_sync.join_next() => {
                    if let (Ok(result), Ok(store)) = (result, &mut self.store) {
                        self.managed_leases.apply(store, result);
                    }
                },
                Some(Ok((id, expires, ticket))) = self.managed_issues.join_next() => {
                    if self.managed_invitation.as_ref().is_some_and(|(current, _)| current == &id) {
                        self.show_code_with_ticket(ticket.as_deref());
                    } else {
                        self.managed_leases.cancel(id, expires);
                    }
                },
                accepted = async {
                    match self.peer_accept.as_mut() {
                        Some(accept) => accept.await,
                        None => std::future::pending().await,
                    }
                } => {
                    self.peer_accept = self.peer_endpoint.as_ref().map(|endpoint| accept_peer(endpoint, accepted.is_err()));
                    if let Ok(connection) = accepted {
                        self.start_peer(connection);
                    }
                },
                command = commands.recv() => match command {
                    Some(OwnerCommand::Control(RemoteCommand::ConfigurePeer(config, provision))) => self.configure_peer(config, provision).await,
                    Some(OwnerCommand::Control(command)) => self.command(command),
                    Some(OwnerCommand::Peer(command, permit)) => {
                        // Admission bounds queued peer work, as the old channel did.
                        drop(permit);
                        match command {
                            PeerCommand::Enable { config, reply } => { let _ = reply.send(self.enable_peer(config, true).await); }
                            PeerCommand::Invite { role, reply } => {
                                let previous_generation = self.pairing_generation;
                                self.cancel_managed_invitation();
                                let result = if self.peer_endpoint.is_none() { Err("peer endpoint disabled".into()) }
                                else if let Some(role) = role { self.peer_invites.issue(role, Instant::now()).map(Some).map_err(str::to_string) }
                                else { self.peer_invites = Default::default(); Ok(None) };
                                if result.is_ok() {
                                    if previous_generation != 0 { self.emit(RemoteEvent::Pairing(previous_generation, PairingView::Idle)); }
                                    self.pairing_generation = 0;
                                }
                                let _ = reply.send(result);
                            }
                        }
                    }
                    None => break,
                },
                Some(request) = self.requests.recv() => self.answer(request),
                Some(_) = self.peer_tasks.join_next() => {
                    self.peer_connections.retain(|_, connection| !connection.is_closed());
                },
            }
        }
        self.shutdown().await;
    }

    async fn enable_peer(
        &mut self,
        config: meerkat_connectivity::ConnectivityConfig,
        provision: bool,
    ) -> Result<PeerListenerInfo, String> {
        self.retire_peer();
        if let Some(retiring) = self.peer_retiring.take() {
            let _ = retiring.await;
        }
        while self.peer_tasks.join_next().await.is_some() {}
        if let Err(error) = &self.store {
            return Err(error.clone());
        }
        let dispatcher = self
            .options
            .dispatcher
            .as_ref()
            .ok_or("Host dispatcher unavailable")?;
        let host = dispatcher.identity().await.ok_or("Host stopped")?;
        let business_path = key_path(&self.options.config_dir);
        if !provision
            && !business_path
                .try_exists()
                .map_err(|_| "Cannot inspect Host identity")?
        {
            return Err("Stored Host identity is missing; explicit setup required".into());
        }
        let identity = HostIdentity::load_or_create(&business_path)?;
        let secret = super::peer::identity::load_network_key_with_provisioning(
            &super::peer::identity::network_key_path(&self.options.config_dir),
            provision,
        )?;
        let managed_control = load_managed(&self.options.config_dir, || Ok(secret.clone()));
        if !matches!((&self.managed_control, &managed_control), (Some(old), Some(new)) if old.same_deployment(new))
        {
            self.managed_leases = Default::default();
            self.managed_sync.abort_all();
            self.managed_issues.abort_all();
            while self.managed_sync.join_next().await.is_some() {}
            while self.managed_issues.join_next().await.is_some() {}
        }
        self.managed_control = managed_control;
        let managed_candidates = self
            .managed_control
            .as_ref()
            .map(|_| managed::configured_candidates(&config, secret.public()))
            .transpose()?;
        let requested_port = config.bind_addr.port();
        let ports: Vec<_> = config
            .relay_qad_ports
            .iter()
            .filter(|(url, _)| config.relay_urls.contains(url))
            .map(|(url, port)| pb::RelayQadPort {
                relay_url: url.to_string(),
                udp_port: port.get().into(),
            })
            .collect();
        let relay_qad = (!ports.is_empty()).then_some(pb::RelayQadConfig { ports });
        let mut config = config;
        config.relay_trust =
            meerkat_connectivity::trust::RelayTrust::load(&self.options.config_dir)
                .map_err(|e| e.to_string())?;
        let endpoint = meerkat_connectivity::Endpoint::bind(config, secret)
            .await
            .map_err(|e| e.to_string())?;
        if requested_port != 0 && endpoint.bound_addr().port() != requested_port {
            return Err("Fixed UDP port unavailable".into());
        }
        let binding = identity.peer_binding(host.host_id.as_str(), endpoint.id(), 1)?;
        let info = PeerListenerInfo {
            address: endpoint.address(),
            binding: binding.clone(),
        };
        self.peer_accept = Some(accept_peer(&endpoint, false));
        self.peer_endpoint = Some(endpoint);
        self.peer_binding = Some(binding);
        self.peer_relay_qad = relay_qad;
        self.managed_candidates = managed_candidates;
        self.sync_managed();
        Ok(info)
    }

    async fn configure_peer(
        &mut self,
        config: Option<crate::host_core::settings::PeerConfig>,
        provision: bool,
    ) {
        self.peer_config = config.clone();
        let result = match config {
            Some(config) => match config.connectivity() {
                Ok(config) => self.enable_peer(config, provision).await.map(|_| ()),
                Err(error) => Err(error),
            },
            None => {
                self.retire_peer();
                if let Some(task) = self.peer_retiring.take() {
                    let _ = task.await;
                }
                Ok(())
            }
        };
        self.publish_peer_status(result.err().map(|message| OperationFailure {
            code: "peer_listen_failed".into(),
            message,
        }));
    }
    fn publish_peer_status(&mut self, error: Option<OperationFailure>) {
        use meerkat_protocol::view::{ListenerState, PeerStatus};
        let endpoint = self.peer_endpoint.as_ref();
        let config = self.peer_config.as_ref();
        self.emit(RemoteEvent::PeerStatus(PeerStatus {
            state: if error.is_some() {
                ListenerState::Failed
            } else if endpoint.is_some() {
                ListenerState::Listening
            } else {
                ListenerState::Off
            },
            bound_address: endpoint.map(|e| e.bound_addr().to_string()),
            endpoint_id: endpoint
                .map(|e| e.id().as_bytes().to_vec())
                .unwrap_or_default(),
            direct_addresses: config
                .map(|c| c.project().advertised_addresses)
                .unwrap_or_default(),
            relay_urls: config
                .and_then(|c| c.effective_candidates().ok())
                .map(|c| c.relay_urls.into_iter().map(Into::into).collect())
                .unwrap_or_default(),
            error,
        }));
    }
    fn retire_peer(&mut self) {
        self.cancel_managed_invitation();
        self.peer_tasks.abort_all();
        self.peer_invites = Default::default();
        self.peer_accept = None;
        self.peer_binding = None;
        self.peer_relay_qad = None;
        self.managed_candidates = None;
        for (_, connection) in self.peer_connections.drain() {
            connection.close(b"remote disabled");
        }
        if let Some(endpoint) = self.peer_endpoint.take() {
            self.peer_retiring = Some(tokio::spawn(async move {
                endpoint.close().await;
            }));
        }
        self.emit(RemoteEvent::Pairing(
            self.pairing_generation,
            PairingView::Idle,
        ));
    }

    fn start_peer(&mut self, connection: meerkat_connectivity::PeerConnection) {
        let Ok(admission) = self.pending_admission.clone().try_acquire_owned() else {
            connection.close(b"pending authentication limit");
            return;
        };
        let (Some(binding), Some(dispatcher)) =
            (self.peer_binding.clone(), self.options.dispatcher.clone())
        else {
            connection.close(b"Host unavailable");
            return;
        };
        let authority = Authority(self.ask.clone());
        let mut mobile = super::mobile::MobileServices {
            catalog: self.options.catalog.clone(),
            control: self.options.control.clone(),
            host_name: Arc::from(self.options.host_name.as_str()),
            relay_qad: self.peer_relay_qad.clone(),
            managed_connection: self.managed_control.as_ref().map(|control| {
                let relays = self
                    .managed_candidates
                    .as_ref()
                    .map(|candidates| {
                        candidates
                            .relay_urls
                            .iter()
                            .map(ToString::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                control.welcome(relays)
            }),
        };
        self.peer_tasks.spawn(async move {
            let result =
                super::peer::auth::authenticate_peer(connection, &binding, &authority).await;
            // Pre-auth bytes/time are bounded by authenticate_peer. Drop the count
            // permit on every result before serving the authenticated session.
            drop(admission);
            if let Ok(authenticated) = result {
                if let Some(config) = mobile.managed_connection.as_mut() {
                    let (reply, received) = oneshot::channel();
                    if authority
                        .0
                        .send(Ask::ManagedRelayReady {
                            device_id: authenticated.device_id.clone(),
                            endpoint_id: endpoint_hex(authenticated.connection.remote_id()),
                            reply,
                        })
                        .is_ok()
                    {
                        config.relay_ready = received.await.unwrap_or(false);
                    }
                }
                let dispatcher = PeerDispatcher {
                    inner: dispatcher,
                    ask: authority.0.clone(),
                    device_id: authenticated.device_id.clone(),
                    key: authenticated.public_key,
                    connection: authenticated.connection.clone(),
                };
                let _ = super::peer::session::run_peer_session(
                    super::peer::session::PeerSession {
                        authenticated,
                        mobile: Some(mobile),
                    },
                    dispatcher,
                )
                .await;
            }
        });
    }

    fn command(&mut self, command: RemoteCommand) {
        let completed = match &command {
            RemoteCommand::SetRole { change_id, .. }
            | RemoteCommand::RevokeChecked { change_id, .. } => change_id.clone(),
            _ => None,
        };
        match command {
            RemoteCommand::ConfigurePeer(..) => unreachable!("handled by async owner command lane"),
            RemoteCommand::PeerSetupRequired => {
                self.publish_peer_status(Some(OperationFailure {
                    code: "peer_setup_required".into(),
                    message: "Save Peer connectivity settings to start remote control.".into(),
                }));
            }
            RemoteCommand::Disable => self.disable(),
            RemoteCommand::StartPairing => {
                self.pairing_generation = 0;
                self.pairing_role = meerkat_protocol::view::DeviceRole::Controller;
                self.show_code();
            }
            RemoteCommand::StartPairingWith(role) => self.start_pairing(0, role),
            RemoteCommand::StartPairingTracked { generation, role } => {
                self.start_pairing(generation, role)
            }
            RemoteCommand::SetRole {
                id,
                change_id: _,
                role,
                protect_owner,
            } => {
                let result = self
                    .store
                    .as_mut()
                    .map_err(|e| e.clone())
                    .and_then(|s| s.set_role(&id, role, protect_owner));
                match result {
                    Ok(true) => {
                        self.close_device(&id);
                        self.emit_devices();
                    }
                    Ok(false) => self.failed(
                        RemoteErrorKind::DeviceNotPaired,
                        "Device is no longer paired",
                    ),
                    Err(error) => self.failed(RemoteErrorKind::RoleNotSaved, error),
                }
            }
            RemoteCommand::RevokeChecked {
                id,
                protect_owner,
                change_id: _,
            } => {
                let protected = self.store.as_ref().ok().is_some_and(|s| {
                    protect_owner
                        && s.find(&id)
                            .is_some_and(|d| d.role == meerkat_protocol::view::DeviceRole::Owner)
                        && s.list()
                            .iter()
                            .filter(|d| d.role == meerkat_protocol::view::DeviceRole::Owner)
                            .count()
                            == 1
                });
                if protected {
                    self.failed(
                        RemoteErrorKind::RoleNotSaved,
                        "last_owner: the last owner can only be changed locally",
                    );
                } else {
                    self.revoke(&id);
                }
            }
            RemoteCommand::CancelPairingTracked(generation)
                if generation != self.pairing_generation => {}
            RemoteCommand::CancelPairing | RemoteCommand::CancelPairingTracked(_) => {
                self.cancel_managed_invitation();
                self.peer_invites = Default::default();
                self.emit(RemoteEvent::Pairing(
                    self.pairing_generation,
                    PairingView::Idle,
                ));
            }
            RemoteCommand::Revoke(id) => self.revoke(&id),
            RemoteCommand::Rename { id, name } => {
                let result = match &mut self.store {
                    Ok(store) => store.rename(&id, &label(&name)),
                    Err(error) => Err(error.clone()),
                };
                match result {
                    Ok(true) => self.emit_devices(),
                    Ok(false) => self.failed(
                        RemoteErrorKind::DeviceNotPaired,
                        "Device is no longer paired",
                    ),
                    Err(error) => self.failed(RemoteErrorKind::RenameNotSaved, error),
                }
            }
        }
        if let Some(id) = completed {
            self.emit(RemoteEvent::DeviceChangeFinished(id));
        }
    }

    fn disable(&mut self) {
        self.retire_peer();
        self.publish_peer_status(None);
    }

    fn start_pairing(&mut self, generation: u64, role: Option<meerkat_protocol::view::DeviceRole>) {
        self.pairing_generation = generation;
        let has_owner = self.store.as_ref().is_ok_and(|store| store.has_owner());
        self.pairing_role = role.unwrap_or(if has_owner {
            meerkat_protocol::view::DeviceRole::Controller
        } else {
            meerkat_protocol::view::DeviceRole::Owner
        });
        self.show_code();
    }

    fn cancel_managed_invitation(&mut self) {
        if let Some((id, expires)) = self.managed_invitation.take() {
            self.managed_leases.cancel(id, expires);
            self.sync_managed();
        }
    }

    fn sync_managed(&mut self) {
        let (Some(control), Ok(store)) = (&self.managed_control, &mut self.store) else {
            return;
        };
        if !self.managed_sync.is_empty() {
            return;
        }
        let route = self
            .peer_endpoint
            .as_ref()
            .zip(self.managed_candidates.as_ref())
            .map(|(endpoint, config)| managed::candidates(config, endpoint))
            .map(managed::Route::new);
        if let Some(work) = self.managed_leases.prepare(store, route) {
            self.managed_sync.spawn(work.run(control.clone()));
        }
    }

    /// Issues a finite peer invitation; only explicit pairing can start a new one.
    fn show_code(&mut self) {
        self.cancel_managed_invitation();
        if let (Some(control), Some(_), Some(_)) = (
            self.managed_control.clone(),
            &self.peer_config,
            &self.peer_endpoint,
        ) {
            self.peer_invites = Default::default();
            let id = super::protocol::random_token(16);
            let expires = Instant::now() + Duration::from_secs(INVITATION_TTL_SECS + 8);
            self.managed_invitation = Some((id.clone(), expires));
            if self.managed_issues.len() >= 4 {
                self.show_code_with_ticket(None);
                return;
            }
            let register = !self.managed_leases.registered();
            self.managed_issues.spawn(async move {
                let ticket = control.issue(&id, register).await.ok();
                (id, expires, ticket)
            });
        } else {
            self.show_code_with_ticket(None);
        }
    }

    fn show_code_with_ticket(&mut self, ticket: Option<&str>) {
        let generation = self.pairing_generation;
        if let Some(config) = &self.peer_config {
            let result = (|| {
                let binding = self
                    .peer_binding
                    .as_ref()
                    .ok_or("Peer endpoint unavailable".to_string())?;
                let mut candidates = match (&self.managed_candidates, &self.peer_endpoint) {
                    (Some(configured), Some(endpoint)) => managed::candidates(configured, endpoint),
                    _ => config.effective_candidates()?,
                };
                if self.managed_control.is_none() && !candidates.relay_urls.is_empty() {
                    // Iroh can discover a direct path from the relayed connection.
                    candidates.addresses.clear();
                } else if candidates.addresses.is_empty()
                    && let Some(endpoint) = &self.peer_endpoint
                {
                    use meerkat_connectivity::candidates::DirectAddress;
                    candidates.addresses = super::addresses::for_listeners(
                        &endpoint.bound_addrs(),
                        super::addresses::MAX_PAIRING_ADDRESSES,
                    )
                    .into_iter()
                    .map(|addr| DirectAddress::new(addr.ip().to_string(), addr.port()))
                    .collect::<Result<_, _>>()
                    .map_err(|error| error.to_string())?;
                }
                if candidates.addresses.is_empty() && candidates.relay_urls.is_empty() {
                    return Err(
                        "Connect the Host to a network or configure a relay before pairing.".into(),
                    );
                }
                let now = Instant::now();
                let invitation = self
                    .peer_invites
                    .issue_tracked(self.pairing_role, generation, now)
                    .map_err(str::to_string)?;
                let link = meerkat_connectivity::pairing_link::PairingCode::new(
                    binding,
                    candidates.addresses,
                    candidates.relay_urls,
                    *invitation.as_bytes(),
                )
                .map_err(|e| e.to_string())?;
                let base = link.to_link().map_err(|e| e.to_string())?;
                let url = match &self.managed_control {
                    Some(control) => control.invitation(&base, ticket)?,
                    None => base,
                };
                Ok::<_, String>((url, now + Duration::from_secs(INVITATION_TTL_SECS)))
            })();
            match result {
                Ok((url, expires_at)) => self.emit(RemoteEvent::Pairing(
                    generation,
                    PairingView::Showing {
                        url,
                        expires_at,
                        role: self.pairing_role,
                    },
                )),
                Err(error) => {
                    self.cancel_managed_invitation();
                    self.peer_invites = Default::default();
                    self.pairing_failed(generation, error);
                    self.emit(RemoteEvent::Pairing(generation, PairingView::Idle));
                }
            }
            return;
        }
        self.pairing_failed(
            generation,
            "peer_setup_required: explicitly configure unified connectivity",
        );
        self.emit(RemoteEvent::Pairing(generation, PairingView::Idle));
    }

    fn answer(&mut self, request: Ask) {
        match request {
            Ask::Pair {
                secret,
                key,
                name,
                connection,
                reply,
            } => {
                let result = self.pair_peer(&secret, &key, &name, connection);
                let _ = reply.send(result);
            }
            Ask::DeviceKey { device_id, reply } => {
                let key = self
                    .peer_endpoint
                    .as_ref()
                    .and_then(|_| self.find(&device_id))
                    .and_then(peer_key);
                let _ = reply.send(key);
            }
            Ask::CommitAuthentication {
                device_id,
                key,
                connection,
                reply,
            } => {
                self.peer_connections.retain(|_, c| !c.is_closed());
                if !self.peer_connections.contains_key(&device_id)
                    && self.peer_connections.len() >= self.options.max_connections
                {
                    let _ = reply.send(None);
                    return;
                }
                // One owner turn: final key/role check, save, install, old close.
                let role = self
                    .peer_endpoint
                    .as_ref()
                    .and_then(|_| self.find(&device_id))
                    .filter(|device| peer_key(device) == Some(key))
                    .map(|device| device.role);
                if role.is_some() && !connection.is_closed() {
                    match self
                        .store
                        .as_mut()
                        .expect("authorized store")
                        .peer_connected_with_endpoint(
                            &device_id,
                            unix_now(),
                            self.managed_control
                                .as_ref()
                                .map(|_| endpoint_hex(connection.remote_id())),
                        ) {
                        Ok(true) => {}
                        Err(error) => {
                            self.failed(RemoteErrorKind::ReconnectNotSaved, error);
                            let _ = reply.send(None);
                            return;
                        }
                        Ok(false) => {
                            let _ = reply.send(None);
                            return;
                        }
                    }
                    self.close_device(&device_id);
                    self.peer_connections.insert(device_id, connection);
                    self.sync_managed();
                    self.emit_devices();
                    let _ = reply.send(role);
                } else {
                    let _ = reply.send(None);
                }
            }
            Ask::ManagedRelayReady {
                device_id,
                endpoint_id,
                reply,
            } => {
                let ready = self
                    .store
                    .as_ref()
                    .ok()
                    .and_then(|store| store.authorization(&device_id, &endpoint_id))
                    .is_some_and(|authorization| self.managed_leases.ready(authorization));
                let _ = reply.send(ready);
            }
            Ask::SetProfile {
                device_id,
                key,
                connection,
                profile,
                reply,
            } => {
                let current = self.peer_endpoint.is_some()
                    && !connection.is_closed()
                    && self
                        .find(&device_id)
                        .is_some_and(|device| peer_key(device) == Some(key))
                    && self.peer_connections.get(&device_id).is_some_and(|active| {
                        !active.is_closed()
                            && active.exporter().ok().is_some_and(|exporter| {
                                connection.exporter().ok() == Some(exporter)
                            })
                    });
                let result = if !current {
                    Err("unauthenticated")
                } else {
                    let kind = match profile {
                        meerkat_protocol::view::ClientProfile::Mobile => {
                            meerkat_protocol::view::ManagedDeviceKind::Mobile
                        }
                        meerkat_protocol::view::ClientProfile::Desktop => {
                            meerkat_protocol::view::ManagedDeviceKind::Desktop
                        }
                    };
                    match self
                        .store
                        .as_mut()
                        .expect("authorized store")
                        .peer_kind(&device_id, kind)
                    {
                        Ok(true) => {
                            self.emit_devices();
                            Ok(())
                        }
                        Ok(false) => Err("unauthenticated"),
                        Err(error) => {
                            self.failed(RemoteErrorKind::ReconnectNotSaved, error);
                            Err("reconnect_not_saved")
                        }
                    }
                };
                let _ = reply.send(result);
            }
        }
    }

    fn pair_peer(
        &mut self,
        secret: &[u8; INVITATION_BYTES],
        key: &[u8; 65],
        name: &str,
        connection: meerkat_connectivity::PeerConnection,
    ) -> Option<(String, meerkat_protocol::view::DeviceRole)> {
        if self.peer_endpoint.is_none() || connection.is_closed() {
            return None;
        }
        self.peer_connections.retain(|_, c| !c.is_closed());
        let same_device = self
            .store
            .as_ref()
            .ok()?
            .list()
            .iter()
            .find(|d| peer_key(d) == Some(*key))
            .map(|d| d.id.as_str())
            .is_some_and(|id| self.peer_connections.contains_key(id));
        if !same_device && self.peer_connections.len() >= self.options.max_connections {
            return None;
        }
        let (role, generation) = self.peer_invites.consume_tracked(secret, Instant::now())?;
        let public_key = encode_p256_spki(key);
        // Pair proof has no model/profile. Preserve a model already known for
        // this key; the authenticated service will classify the client kind.
        let model = self
            .store
            .as_ref()
            .ok()?
            .list()
            .iter()
            .find(|device| device.public_key == public_key)
            .map(|device| device.model.clone())
            .unwrap_or_default();
        let association = self.managed_invitation.take();
        let managed = self.managed_control.as_ref().map(|_| {
            (
                endpoint_hex(connection.remote_id()),
                association.as_ref().map(|(id, _)| id.clone()),
            )
        });
        let device = match self.store.as_mut().ok()?.upsert_with_endpoint(
            &public_key,
            &label(name),
            &model,
            unix_now(),
            role,
            meerkat_protocol::view::ManagedDeviceKind::Desktop,
            managed,
        ) {
            Ok(device) => device,
            Err(error) => {
                self.managed_invitation = association;
                self.cancel_managed_invitation();
                self.pairing_failed(generation, error);
                self.emit(RemoteEvent::Pairing(generation, PairingView::Idle));
                return None;
            }
        };
        self.close_device(&device.id);
        self.peer_connections.insert(device.id.clone(), connection);
        self.sync_managed();
        self.emit_devices();
        self.emit(RemoteEvent::Pairing(
            generation,
            PairingView::Paired {
                name: device.name.clone(),
                model: device.model.clone(),
            },
        ));
        Some((device.id, device.role))
    }

    fn find(&self, device_id: &str) -> Option<&Device> {
        self.store.as_ref().ok()?.find(device_id)
    }

    fn close_device(&self, id: &str) {
        if let Some(connection) = self.peer_connections.get(id) {
            connection.close(b"device replaced or revoked");
        }
    }

    /// Removes the phone from the device list, listening or not, and closes
    /// its connections. If saving fails it stays removed for this run.
    fn revoke(&mut self, id: &str) {
        let Ok(store) = &mut self.store else {
            log::warn!("Can't remove a phone: the paired phones didn't load");
            return;
        };
        let saved = store.remove(id);
        self.sync_managed();
        if let Some(connection) = self.peer_connections.remove(id) {
            connection.close(b"device revoked");
        }
        self.emit_devices();
        if let Err(error) = saved {
            log::warn!("Couldn't save the removal of a phone: {error}");
            self.failed(RemoteErrorKind::RevokeNotSaved, error);
        }
    }

    /// Quitting closes pending and authenticated connections and drains their owners.
    async fn shutdown(mut self) {
        self.disable();
        self.requests.close();
        while self.requests.try_recv().is_ok() {}
        let _ = tokio::time::timeout(SHUTDOWN_GRACE, async {
            while self.peer_tasks.join_next().await.is_some() {}
        })
        .await;
        if let Some(retiring) = self.peer_retiring.take() {
            let _ = retiring.await;
        }
    }

    fn emit(&mut self, event: RemoteEvent) {
        (self.on_event)(event);
    }

    fn failed(&mut self, kind: RemoteErrorKind, message: impl Into<String>) {
        self.emit(RemoteEvent::Error(RemoteError::new(kind, message)));
    }

    fn pairing_failed(&mut self, generation: u64, message: impl Into<String>) {
        let error = RemoteError::new(RemoteErrorKind::PairingNotSaved, message);
        self.emit(RemoteEvent::PairingError(generation, error));
    }

    fn emit_devices(&mut self) {
        let devices = match &self.store {
            Ok(store) => Ok(store.list().to_vec()),
            Err(error) => Err(error.clone()),
        };
        self.emit(RemoteEvent::Devices(devices));
    }
}

/// A phone's name or model as shown, logged and saved: without control
/// characters or invisible ones that reorder or hide text, and at most
/// [`MAX_LABEL`] characters.
fn label(text: &str) -> String {
    text.chars()
        .filter(|&c| !c.is_control() && !is_invisible_format(c))
        .take(MAX_LABEL)
        .collect()
}

/// Unicode format characters that change how text reads without showing:
/// bidi marks, embeddings, overrides and isolates, zero-width characters, the
/// BOM.
fn is_invisible_format(c: char) -> bool {
    matches!(
        c,
        '\u{061C}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
    )
}

fn load_managed(
    dir: &std::path::Path,
    endpoint_key: impl FnOnce() -> Result<meerkat_connectivity::SecretKey, String>,
) -> Option<managed::Control> {
    match managed::Control::load(dir, endpoint_key) {
        Ok(control) => control,
        Err(error) => {
            log::warn!("Managed relay unavailable: {error}");
            None
        }
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

// ---------------------------------------------------------------------------
// Listening sockets
// ---------------------------------------------------------------------------

fn peer_key(device: &Device) -> Option<[u8; 65]> {
    decode_p256_spki(&device.public_key)
}
struct Authority(mpsc::UnboundedSender<Ask>);

#[derive(Clone)]
struct PeerDispatcher<D> {
    inner: D,
    ask: mpsc::UnboundedSender<Ask>,
    device_id: String,
    key: [u8; 65],
    connection: meerkat_connectivity::PeerConnection,
}
impl<D: crate::transport::Dispatcher> crate::transport::Dispatcher for PeerDispatcher<D> {
    type Connection = D::Connection;

    async fn identity(&self) -> Option<meerkat_protocol::view::HostIdentity> {
        self.inner.identity().await
    }
    async fn open(
        &self,
        principal: crate::application::Principal,
        profile: meerkat_protocol::view::ClientProfile,
        changes: Box<dyn crate::host::ChangeSink>,
    ) -> Option<(Self::Connection, meerkat_protocol::view::HostIdentity)> {
        self.inner.open(principal, profile, changes).await
    }
    async fn service_ready(
        &self,
        profile: meerkat_protocol::view::ClientProfile,
    ) -> Result<(), &'static str> {
        let (reply, rx) = oneshot::channel();
        self.ask
            .send(Ask::SetProfile {
                device_id: self.device_id.clone(),
                key: self.key,
                connection: self.connection.clone(),
                profile,
                reply,
            })
            .map_err(|_| "host_stopped")?;
        rx.await.unwrap_or(Err("host_stopped"))
    }
}
impl super::peer::auth::PeerAuthority for Authority {
    async fn pair_device(
        &self,
        secret: &[u8; INVITATION_BYTES],
        key: &[u8; 65],
        name: &str,
        connection: &meerkat_connectivity::PeerConnection,
    ) -> Option<(String, meerkat_protocol::view::DeviceRole)> {
        let (reply, rx) = oneshot::channel();
        self.0
            .send(Ask::Pair {
                secret: *secret,
                key: *key,
                name: name.into(),
                connection: connection.clone(),
                reply,
            })
            .ok()?;
        rx.await.ok()?
    }
    async fn device_key(&self, device_id: &str) -> Option<[u8; 65]> {
        let (reply, rx) = oneshot::channel();
        self.0
            .send(Ask::DeviceKey {
                device_id: device_id.into(),
                reply,
            })
            .ok()?;
        rx.await.ok()?
    }
    async fn commit_authenticated(
        &self,
        device_id: &str,
        key: &[u8; 65],
        connection: &meerkat_connectivity::PeerConnection,
    ) -> Option<meerkat_protocol::view::DeviceRole> {
        let (reply, rx) = oneshot::channel();
        self.0
            .send(Ask::CommitAuthentication {
                device_id: device_id.into(),
                key: *key,
                connection: connection.clone(),
                reply,
            })
            .ok()?;
        rx.await.ok()?
    }
}
type PeerAccept = std::pin::Pin<
    Box<
        dyn std::future::Future<
                Output = meerkat_connectivity::Result<meerkat_connectivity::PeerConnection>,
            > + Send,
    >,
>;

fn accept_peer(endpoint: &meerkat_connectivity::Endpoint, backoff: bool) -> PeerAccept {
    let endpoint = endpoint.clone();
    Box::pin(async move {
        if backoff {
            tokio::time::sleep(ACCEPT_BACKOFF).await;
        }
        endpoint.accept().await
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stale_cancel_preserves_a_newer_tracked_or_direct_invitation() {
        for newer_generation in [0, 9] {
            let dir = tempfile::tempdir().unwrap();
            let mut worker =
                Server::new(RemoteOptions::new(dir.path().into(), "test".into()), |_| {});
            worker.pairing_generation = newer_generation;
            let b = worker
                .peer_invites
                .issue_tracked(
                    meerkat_protocol::view::DeviceRole::Controller,
                    newer_generation,
                    Instant::now(),
                )
                .unwrap();
            // This cancel was enqueued for earlier tracked A, before B reached the
            // worker through either its command lane or the direct invitation lane.
            worker.command(RemoteCommand::CancelPairingTracked(7));
            assert_eq!(
                worker
                    .peer_invites
                    .consume_tracked(b.as_bytes(), Instant::now()),
                Some((
                    meerkat_protocol::view::DeviceRole::Controller,
                    newer_generation
                ))
            );
        }
    }

    #[tokio::test]
    async fn shutdown_closes_peer_endpoint() {
        use meerkat_connectivity::{ConnectivityConfig, Endpoint, Error, SecretKey};

        let dir = tempfile::tempdir().unwrap();
        let mut server = Server::new(RemoteOptions::new(dir.path().into(), "test".into()), |_| {});
        let config = ConnectivityConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        };
        let endpoint = Endpoint::bind(config, SecretKey::generate()).await.unwrap();
        server.peer_endpoint = Some(endpoint.clone());

        server.shutdown().await;
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(1), endpoint.accept()).await,
            Ok(Err(Error::Closed))
        ));
    }

    #[tokio::test]
    async fn peer_metadata_owner_rejects_stale_closed_revoked_and_changed_key() {
        use meerkat_connectivity::{ConnectivityConfig, Endpoint, SecretKey};
        use meerkat_protocol::view::{ClientProfile, DeviceRole, ManagedDeviceKind};
        let dir = tempfile::tempdir().unwrap();
        let mut owner = Server::new(RemoteOptions::new(dir.path().into(), "test".into()), |_| {});
        let key = meerkat_client::DeviceKey::generate().unwrap();
        let device = owner
            .store
            .as_mut()
            .unwrap()
            .upsert_as(
                &key.public_key(),
                "name",
                "model",
                1,
                DeviceRole::Owner,
                ManagedDeviceKind::Desktop,
            )
            .unwrap();
        let key = peer_key(&device).unwrap();
        let cfg = || ConnectivityConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        };
        let host = Endpoint::bind(cfg(), SecretKey::from_bytes(&[92; 32]))
            .await
            .unwrap();
        let client = Endpoint::bind(cfg(), SecretKey::from_bytes(&[93; 32]))
            .await
            .unwrap();
        let (a, b) = tokio::join!(client.connect(host.address()), host.accept());
        let (_first_client, first) = (a.unwrap(), b.unwrap());
        let (a, b) = tokio::join!(client.connect(host.address()), host.accept());
        let (_second_client, second) = (a.unwrap(), b.unwrap());
        owner.peer_endpoint = Some(host);
        owner
            .peer_connections
            .insert(device.id.clone(), second.clone());
        // Simulate a delayed service callback from the former connection while
        // the replacement is already current, without relying on network races.
        for (connection, proof_key) in [(first.clone(), key), (second.clone(), [0; 65])] {
            let (reply, rx) = oneshot::channel();
            owner.answer(Ask::SetProfile {
                device_id: device.id.clone(),
                key: proof_key,
                connection,
                profile: ClientProfile::Mobile,
                reply,
            });
            assert_eq!(rx.await.unwrap(), Err("unauthenticated"));
            assert_eq!(owner.find(&device.id), Some(&device));
        }
        // A stale proof's key cannot refresh the timestamp or replace the good connection.
        let (reply, rx) = oneshot::channel();
        owner.answer(Ask::CommitAuthentication {
            device_id: device.id.clone(),
            key: [0; 65],
            connection: first.clone(),
            reply,
        });
        assert!(rx.await.unwrap().is_none());
        assert_eq!(owner.find(&device.id), Some(&device));
        assert!(!second.is_closed());
        first.close(b"test closed");
        let (reply, rx) = oneshot::channel();
        owner.answer(Ask::CommitAuthentication {
            device_id: device.id.clone(),
            key,
            connection: first,
            reply,
        });
        assert!(rx.await.unwrap().is_none());
        assert_eq!(owner.find(&device.id), Some(&device));
        owner.store.as_mut().unwrap().remove(&device.id).unwrap();
        for profile in [true, false] {
            if profile {
                let (reply, rx) = oneshot::channel();
                owner.answer(Ask::SetProfile {
                    device_id: device.id.clone(),
                    key,
                    connection: second.clone(),
                    profile: ClientProfile::Mobile,
                    reply,
                });
                assert_eq!(rx.await.unwrap(), Err("unauthenticated"));
            } else {
                let (reply, rx) = oneshot::channel();
                owner.answer(Ask::CommitAuthentication {
                    device_id: device.id.clone(),
                    key,
                    connection: second.clone(),
                    reply,
                });
                assert!(rx.await.unwrap().is_none());
            }
        }
        assert!(owner.store.as_ref().unwrap().list().is_empty());
    }

    #[test]
    fn default_peer_connection_limit_matches_the_spec() {
        let options = RemoteOptions::new(PathBuf::from("/c"), "Mac".into());
        assert_eq!(options.max_connections, 16);
    }

    #[test]
    fn peer_device_labels_keep_the_old_invisible_character_and_length_safety() {
        assert_eq!(label("ab\u{200b}\u{202e}\ncd"), "abcd");
        assert_eq!(label(&"界".repeat(100)).chars().count(), MAX_LABEL);
    }

    #[test]
    fn pairing_view_debug_hides_the_url() {
        let showing = PairingView::Showing {
            url: "meerkat://pair#SECRETCODE".into(),
            expires_at: Instant::now(),
            role: DeviceRole::Controller,
        };
        let shown = format!("{showing:?}");
        assert!(
            shown.starts_with("Showing { url: <redacted>, expires_at: "),
            "{shown}"
        );
        let event = format!("{:?}", RemoteEvent::Pairing(0, showing));
        assert!(!event.contains("SECRETCODE"), "{event}");
        assert_eq!(format!("{:?}", PairingView::Idle), "Idle");
        let paired = PairingView::Paired {
            name: "iPhone".into(),
            model: "iPhone17,1".into(),
        };
        assert_eq!(
            format!("{paired:?}"),
            r#"Paired { name: "iPhone", model: "iPhone17,1" }"#
        );
    }
}
