//! The Host on a thread of its own: protocol clients (local IPC and remote QUIC) connect to it
//! ([`HostHandle::connect`] and [`HostHandle::open`]) and send requests; it answers each and
//! delivers subscription deltas.
//!
//! The thread waits on its inbox, where the clients' requests and the Host's own work
//! (Agents' workers, watchers, the remote thread, reads) arrive alike. It takes what is
//! there, runs the work that follows ([`effects`](crate::effects)) and publishes what
//! changed, once per batch. With nothing to do it blocks, until a message comes or the next
//! thing it waits for is due (a throttled history listing, a settings save); it never polls.

use crate::effects::Effects;
use crate::host_core::{CoreOptions, HostCore, HostSettings, Input};
use crate::language::Locale;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

/// How long [`Host::shutdown`] gives the Host to clean up by default; what still runs
/// after it is reported unconfirmed rather than waited for.
pub const SHUTDOWN_BUDGET: Duration = Duration::from_secs(15);

/// Why the Host left its loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopCause {
    /// [`Host::shutdown`] or its drop.
    Requested,
    /// A manager committed a maintenance lease: the Host stops by itself.
    Committed,
    /// A manager committed a lease to restart: the Host stops by itself and the process
    /// exits so the service manager starts it again.
    Restart,
}

/// How a shutdown that finished in time went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShutdownReport {
    pub cause: StopCause,
    /// Agents' workers still running when the Host stopped, each stopped and waited for.
    pub workers_stopped: usize,
    /// Settings that waited to be saved were saved.
    pub settings_saved: bool,
    /// From leaving the loop to the end of the cleanup.
    pub elapsed: Duration,
}

/// Why a shutdown is not a clean one: the bin exits with a failure then.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ShutdownError {
    /// The cleanup did not finish within the budget; whether what still ran ended is
    /// unknown. The Host's thread is left to the process's exit.
    #[error("the Host did not finish cleaning up within {0:?}")]
    Timeout(Duration),
    /// The Host stopped, but settings that waited to be saved could not be.
    #[error("the Host stopped, but its settings could not be saved: {0}")]
    Flush(String),
    #[error("the Host stopped, but an Antigravity conversation could not be saved: {0}")]
    History(String),
    #[error("the Host's thread panicked")]
    Panicked,
}

type Teardown = Result<ShutdownReport, ShutdownError>;

/// The Host's own registration with the OS service manager, which the executable that runs
/// the Host under that manager injects. Its calls run `launchctl`, `systemctl` or `schtasks`
/// and block: the Host calls them off its own thread.
pub trait ServiceControl: Send + Sync {
    /// Whether the service manager starts the Host at login.
    fn auto_start(&self) -> Result<bool, String>;
    /// Changes that, never starting or stopping the running Host; the value now in force.
    fn set_auto_start(&self, enabled: bool) -> Result<bool, String>;
}

/// What the Host starts with.
pub struct HostOptions {
    /// Instance directory for the Host database and remote identity files.
    pub config_dir: PathBuf,
    /// The per-user directory of `link.sock`: the desktop passes its single-instance one, so
    /// only the instance holding that lock listens there.
    pub user_dir: PathBuf,
    /// Whether the login shell's environment is read at start and installed as the
    /// process's (it names the Agents' config folders and `PATH`); otherwise the process's
    /// own environment is the intended one.
    pub capture_login_env: bool,
    /// The user's documents folder, which holds the folders of conversations without a
    /// project.
    pub documents: Option<PathBuf>,
    /// The system's temp folders, whose sessions have no project either.
    pub temp_dirs: Vec<PathBuf>,
    /// The language of the Host's own texts for this run (the system's, in `serve`): what a
    /// client shows in its own language it localizes from codes, and a client's
    /// `SetClientLocale` covers the texts the Host makes for that connection.
    pub locale: Locale,
    /// Where Meerkat creates git worktrees (`<root>/<id>/<repository>`).
    pub worktree_root: PathBuf,
    /// For tests only: one folder in place of both Agents' config folders, so a test never
    /// reads or watches the real ones. `None` in the app.
    ///
    /// Setting it does not isolate everything. These reads still use the real home folder:
    /// the Claude CLI model probe (`dirs::home_dir()` in `adapters`), `SearchPaths::system`
    /// in `runtime`, and the fallback working folder in `host_core`.
    pub provider_root: Option<PathBuf>,
    /// The program version the handshake reports as `service_version` (the executable
    /// that embeds the Host knows it; this crate does not).
    pub service_version: String,
    /// Run under the OS service manager, which starts the Host again after an exit asking
    /// for it; only such a Host accepts a restart over the protocol.
    pub supervised: bool,
    /// Whether an outdated Agent plugin is updated without asking. The plugin is installed
    /// for the user, not for one instance: only the user's default instance, which owns
    /// `meerkat-link`, updates it; an isolated instance only checks it.
    pub updates_integrations: bool,
    /// The Host's service registration, for a Host run under the service manager; `None`
    /// answers requests for it `not_supervised`.
    pub service: Option<std::sync::Arc<dyn ServiceControl>>,
}

/// What arrives in the Host's inbox.
pub(crate) enum Message {
    PeerInvitation(
        Option<meerkat_protocol::view::DeviceRole>,
        crate::remote::InvitationReply,
    ),
    EnablePeer(
        meerkat_connectivity::ConnectivityConfig,
        oneshot::Sender<Result<crate::remote::PeerListenerInfo, String>>,
    ),
    Input(Input),
    /// A protocol client connects; its connection ID and the Host's identity are sent
    /// back. Its subscription deltas go to the sink, if it has one.
    Connect(
        crate::application::Principal,
        meerkat_protocol::view::ClientProfile,
        Option<Box<dyn ChangeSink>>,
        oneshot::Sender<(
            crate::application::ConnectionId,
            meerkat_protocol::view::HostIdentity,
        )>,
    ),
    /// The Host's identity, for a refusal that has no connection.
    Identity(oneshot::Sender<meerkat_protocol::view::HostIdentity>),
    /// One client request and where its own reply goes.
    Request(
        crate::application::ApplicationRequest,
        crate::application::Responder,
    ),
    Resource(
        crate::application::ConnectionId,
        crate::remote::peer::attachments::ResourceCommand,
        oneshot::Sender<crate::remote::peer::attachments::ResourceResult>,
    ),
    Disconnect(crate::application::ConnectionId),
    /// A manager's maintenance request, answered on its own channel.
    Maintenance(
        crate::application::ConnectionId,
        MaintenanceRequest,
        oneshot::Sender<Result<Option<MaintenanceLease>, MaintenanceError>>,
    ),
    /// The Host shuts down (see [`Host`]'s drop).
    Stop,
}

use crate::application::{MaintenanceError, MaintenanceLease};

pub(crate) enum MaintenanceRequest {
    Prepare { require_idle: bool },
    Cancel(String),
    Commit(MaintenanceLease),
}

/// Where one connection's subscription deltas go. Called on the Host's thread after each
/// batch: it must hand them on without waiting (a transport's bounded send queue), and when
/// it cannot, it must tell the client the subscription is invalid rather than drop the
/// change silently.
pub trait ChangeSink: Send {
    fn deliver(&self, changes: meerkat_protocol::view::ResourceChanges);
}

/// Where the Host's own work reports back: the Host's inbox.
#[derive(Clone)]
pub(crate) struct Inbox(mpsc::Sender<Message>);

impl Inbox {
    pub(crate) fn handle(&self) -> HostHandle {
        HostHandle {
            inbox: self.0.clone(),
        }
    }
    /// Hands `input` to the Host; false once it has stopped (a watcher or worker may report
    /// once more after that).
    pub(crate) fn input(&self, input: Input) -> bool {
        self.0.send(Message::Input(input)).is_ok()
    }
}

/// The Host's thread. [`Host::shutdown`] shuts the Host down and says how it went: it stops
/// taking requests, its Agents' workers are stopped together and waited for, its watchers
/// stopped, `link.sock` removed, phones told goodbye (at most 500 ms), and the settings
/// saved if they wait to be. Dropping it does the same as a
/// fallback, waiting as long as that takes and reporting nothing.
pub struct Host {
    inbox: mpsc::Sender<Message>,
    thread: Option<std::thread::JoinHandle<()>>,
    teardown: mpsc::Receiver<Teardown>,
}

impl Host {
    /// What clients and the service connect to the Host through.
    pub fn handle(&self) -> HostHandle {
        HostHandle {
            inbox: self.inbox.clone(),
        }
    }

    /// Shuts the Host down, or waits for the shutdown a committed lease started, and reports
    /// it once the cleanup finished. Past `deadline` the cleanup is reported unfinished
    /// ([`ShutdownError::Timeout`]) and its thread left to the process's exit.
    pub fn shutdown(mut self, deadline: Duration) -> Result<ShutdownReport, ShutdownError> {
        // Already stopping by itself, the Host has dropped its inbox: nothing to tell.
        let _ = self.inbox.send(Message::Stop);
        match self.teardown.recv_timeout(deadline) {
            Ok(teardown) => {
                if let Some(thread) = self.thread.take() {
                    let _ = thread.join();
                }
                teardown
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Drop must not wait for what did not finish in time.
                drop(self.thread.take());
                log::error!("The Host did not finish cleaning up within {deadline:?}");
                Err(ShutdownError::Timeout(deadline))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(thread) = self.thread.take() {
                    let _ = thread.join();
                }
                Err(ShutdownError::Panicked)
            }
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.inbox.send(Message::Stop);
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            log::error!("The Host's thread panicked");
        }
    }
}

/// Connects clients to the Host and reaches it for the service, from any thread.
#[derive(Clone)]
pub struct HostHandle {
    inbox: mpsc::Sender<Message>,
}

impl std::fmt::Debug for HostHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HostHandle(..)")
    }
}

impl HostHandle {
    /// Issues a one-time invitation, or cancels it with None. Local owner API only.
    pub async fn peer_invitation(
        &self,
        role: Option<meerkat_protocol::view::DeviceRole>,
    ) -> Result<Option<crate::remote::peer::pairing::Invitation>, String> {
        let (reply, rx) = oneshot::channel();
        self.inbox
            .send(Message::PeerInvitation(role, reply))
            .map_err(|_| "Host stopped")?;
        rx.await.map_err(|_| "Host stopped".to_string())?
    }

    /// Explicitly starts the unified endpoint on the Host's sole remote owner.
    pub async fn enable_peer(
        &self,
        config: meerkat_connectivity::ConnectivityConfig,
    ) -> Result<crate::remote::PeerListenerInfo, String> {
        let (reply, rx) = oneshot::channel();
        self.inbox
            .send(Message::EnablePeer(config, reply))
            .map_err(|_| "Host stopped")?;
        rx.await.map_err(|_| "Host stopped".to_string())?
    }

    /// Opens a protocol connection for `principal`, as its transport authenticated it.
    /// Blocks until the Host's thread registers it; `None` once the Host has stopped.
    pub fn connect(
        &self,
        principal: crate::application::Principal,
        profile: meerkat_protocol::view::ClientProfile,
    ) -> Option<ClientConnection> {
        let (sender, receiver) = oneshot::channel();
        self.inbox
            .send(Message::Connect(principal, profile, None, sender))
            .ok()?;
        let (id, _) = receiver.blocking_recv().ok()?;
        Some(ClientConnection {
            id,
            inbox: self.inbox.clone(),
        })
    }

    /// The Host's identity, as the handshake would carry it, without a connection.
    /// `None` once the Host has stopped.
    pub async fn identity(&self) -> Option<meerkat_protocol::view::HostIdentity> {
        let (sender, receiver) = oneshot::channel();
        self.inbox.send(Message::Identity(sender)).ok()?;
        receiver.await.ok()
    }

    /// Opens a protocol connection for a transport: like [`HostHandle::connect`] without
    /// blocking, with the Host's identity for the handshake, and with `changes` receiving
    /// the connection's subscription deltas. `None` once the Host has stopped.
    pub async fn open(
        &self,
        principal: crate::application::Principal,
        profile: meerkat_protocol::view::ClientProfile,
        changes: Box<dyn ChangeSink>,
    ) -> Option<(ClientConnection, meerkat_protocol::view::HostIdentity)> {
        let (sender, receiver) = oneshot::channel();
        self.inbox
            .send(Message::Connect(principal, profile, Some(changes), sender))
            .ok()?;
        let (id, identity) = receiver.await.ok()?;
        Some((
            ClientConnection {
                id,
                inbox: self.inbox.clone(),
            },
            identity,
        ))
    }
}

/// One client's connection to the Host. Dropping it releases what was the connection's
/// alone; what it started on the Host keeps running.
pub struct ClientConnection {
    id: crate::application::ConnectionId,
    inbox: mpsc::Sender<Message>,
}

impl ClientConnection {
    pub fn resource(
        &self,
        command: crate::remote::peer::attachments::ResourceCommand,
    ) -> oneshot::Receiver<crate::remote::peer::attachments::ResourceResult> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.inbox.send(Message::Resource(self.id, command, reply));
        receiver
    }

    pub fn id(&self) -> crate::application::ConnectionId {
        self.id
    }

    /// Sends `request`; its own reply arrives on the receiver, never as a subscription delta.
    /// A dropped sender means the Host stopped before answering: the outcome is unknown.
    pub fn request(
        &self,
        request: meerkat_protocol::view::ClientRequest,
    ) -> oneshot::Receiver<meerkat_protocol::view::ClientReply> {
        let (sender, receiver) = oneshot::channel();
        let request = crate::application::ApplicationRequest {
            connection: self.id,
            request,
        };
        let _ = self.inbox.send(Message::Request(request, sender.into()));
        receiver
    }

    pub fn request_accounted(
        &self,
        request: meerkat_protocol::view::ClientRequest,
        permit: Option<meerkat_connectivity::budget::MemoryPermit>,
    ) -> oneshot::Receiver<(
        meerkat_protocol::view::ClientReply,
        Option<meerkat_connectivity::budget::MemoryPermit>,
    )> {
        let (reply, receiver) = oneshot::channel();
        let request = crate::application::ApplicationRequest {
            connection: self.id,
            request,
        };
        let responder = crate::application::Responder::Accounted { reply, permit };
        let _ = self.inbox.send(Message::Request(request, responder));
        receiver
    }

    fn maintenance(
        &self,
        request: MaintenanceRequest,
    ) -> Result<Option<MaintenanceLease>, MaintenanceError> {
        let (sender, receiver) = oneshot::channel();
        self.inbox
            .send(Message::Maintenance(self.id, request, sender))
            .map_err(|_| MaintenanceError::HostStopped)?;
        receiver
            .blocking_recv()
            .map_err(|_| MaintenanceError::HostStopped)?
    }

    /// Closes admission to new execution and, the Host idle (or `require_idle` false), grants
    /// a lease to shut it down; see [`HostCore::prepare_shutdown`]. Blocks until answered.
    pub fn prepare_shutdown(
        &self,
        require_idle: bool,
    ) -> Result<MaintenanceLease, MaintenanceError> {
        self.maintenance(MaintenanceRequest::Prepare { require_idle })?
            .ok_or(MaintenanceError::NoLease)
    }

    /// Withdraws the lease: admission opens again.
    pub fn cancel_maintenance(&self, token: &str) -> Result<(), MaintenanceError> {
        self.maintenance(MaintenanceRequest::Cancel(token.to_owned()))
            .map(|_| ())
    }

    /// Commits the lease: once answered, the Host shuts itself down and stops.
    pub fn commit_shutdown(&self, lease: &MaintenanceLease) -> Result<(), MaintenanceError> {
        self.maintenance(MaintenanceRequest::Commit(lease.clone()))
            .map(|_| ())
    }
}

impl Drop for ClientConnection {
    fn drop(&mut self) {
        let _ = self.inbox.send(Message::Disconnect(self.id));
    }
}

/// A Host about to start, its settings read (see [`prepare`]).
pub struct PreparedHost {
    options: HostOptions,
    settings: HostSettings,
    settings_error: Option<String>,
    on_stopping: Option<Box<dyn FnOnce(StopCause) + Send>>,
}

/// Reads the Host's settings in `options.config_dir` on the calling thread, so the
/// caller knows before anything shows whether they could be read.
pub fn prepare(options: HostOptions) -> PreparedHost {
    let (settings, settings_error) = load_settings(&options.config_dir);
    PreparedHost {
        options,
        settings,
        settings_error,
        on_stopping: None,
    }
}

impl PreparedHost {
    /// Why the settings could not be read or taken over, if so: the Host then runs with the
    /// defaults and leaves the file as it is until the user changes a setting. Clients are
    /// told it too, with the settings.
    pub fn settings_error(&self) -> Option<&str> {
        self.settings_error.as_deref()
    }
    /// `notify` runs once on the Host's thread when it stops taking requests, before it
    /// cleans up: for the bin to learn that a committed lease shuts the Host down. It must
    /// not wait.
    pub fn on_stopping(mut self, notify: impl FnOnce(StopCause) + Send + 'static) -> Self {
        self.on_stopping = Some(Box::new(notify));
        self
    }
    /// Starts the Host on its own thread for protocol clients alone, as `meerkat-host serve`
    /// runs it.
    pub fn serve(self) -> Result<Host, String> {
        let (sender, inbox) = mpsc::channel();
        let (finished, teardown) = mpsc::channel();
        let own = Inbox(sender.clone());
        let thread = std::thread::Builder::new()
            .name("meerkat-host".into())
            // The Host ran on the app's main thread before, with its 8 MiB stack: the same
            // headroom here.
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let _ = finished.send(run(self, own, inbox));
            })
            .map_err(|error| format!("Cannot start the Host: {error}"))?;
        Ok(Host {
            inbox: sender,
            thread: Some(thread),
            teardown,
        })
    }
}

/// The settings in `config_dir` and any error encountered while loading them.
fn load_settings(config_dir: &Path) -> (HostSettings, Option<String>) {
    match HostSettings::load(config_dir) {
        Ok(settings) => (settings, None),
        Err(error) => {
            log::error!(
                "Cannot load host settings in {}: {error}",
                config_dir.display()
            );
            (HostSettings::default(), Some(error))
        }
    }
}

fn committed_cause(core: &HostCore) -> StopCause {
    if core.restart_committed() {
        StopCause::Restart
    } else {
        StopCause::Committed
    }
}

/// The Host's thread: see the [module](self).
fn run(prepared: PreparedHost, own: Inbox, inbox: mpsc::Receiver<Message>) -> Teardown {
    let PreparedHost {
        options,
        settings,
        settings_error,
        on_stopping,
    } = prepared;
    let claude_json = match &options.provider_root {
        // A test's Agents keep their files in its folder.
        Some(_) => None,
        None => dirs::home_dir().map(|home| home.join(".claude.json")),
    };
    let mut core = HostCore::new(CoreOptions {
        config_dir: options.config_dir,
        user_dir: options.user_dir,
        settings,
        settings_error,
        documents: options.documents,
        temp_dirs: options.temp_dirs,
        locale: options.locale,
        worktree_root: options.worktree_root,
    });
    core.provider_root_override = options.provider_root;
    core.agent_history.load_antigravity();
    core.service_version = options.service_version;
    core.supervised = options.supervised;
    core.updates_integrations = options.updates_integrations;
    core.service = options.service;
    let mut effects = Effects::new(own, options.capture_login_env, claude_json);
    let mut sinks: std::collections::HashMap<
        crate::application::ConnectionId,
        Box<dyn ChangeSink>,
    > = Default::default();
    let cause = loop {
        let mut wake = effects.run(&mut core);
        // A lease that ran out reopens admission; the queues go on.
        if core.expire_maintenance() {
            core.advance_queues();
        }
        if let Some(delay) = core.maintenance_delay() {
            wake = Some(wake.map_or(delay, |wake| wake.min(delay)));
        }
        if let Some(delay) = core.save_delay() {
            if delay.is_zero() {
                // A failed save shows in Settings.
                core.flush();
            } else {
                wake = Some(wake.map_or(delay, |wake| wake.min(delay)));
            }
        }
        for (connection, changes) in core.take_resource_changes() {
            if let Some(sink) = sinks.get(&connection) {
                sink.deliver(changes);
            }
        }
        effects.publish_catalog(&core);
        let first = match wake {
            Some(delay) => match inbox.recv_timeout(delay) {
                Ok(message) => Some(message),
                // Due: a listing to start, the settings to save.
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => break StopCause::Requested,
            },
            None => match inbox.recv() {
                Ok(message) => Some(message),
                Err(mpsc::RecvError) => break StopCause::Requested,
            },
        };
        // What came meanwhile is one batch: what it changed goes out to clients once, after
        // it.
        let mut stop = None;
        for message in first
            .into_iter()
            .chain(std::iter::from_fn(|| inbox.try_recv().ok()))
        {
            match message {
                Message::Input(input) => core.input(input),
                Message::Connect(principal, profile, changes, reply) => {
                    let connection = core.connect(principal, profile);
                    if let Some(changes) = changes {
                        sinks.insert(connection, changes);
                    }
                    let _ = reply.send((connection, core.identity()));
                }
                Message::PeerInvitation(role, reply) => {
                    effects.forward_remote_commands(&mut core);
                    effects.peer_invitation(role, reply);
                }
                Message::EnablePeer(config, reply) => {
                    effects.forward_remote_commands(&mut core);
                    effects.enable_peer(config, reply);
                }
                Message::Identity(reply) => {
                    let _ = reply.send(core.identity());
                }
                Message::Request(request, reply) => {
                    core.apply(request, reply);
                    // Committed over the protocol: answered, then nothing more is taken in.
                    if core.shutdown_committed() {
                        stop = Some(committed_cause(&core));
                        break;
                    }
                }
                Message::Resource(connection, command, reply) => {
                    let result = core.resource_command(connection, command);
                    let _ = reply.send(result);
                }
                Message::Disconnect(connection) => {
                    sinks.remove(&connection);
                    core.disconnect(connection);
                }
                Message::Maintenance(connection, request, reply) => {
                    let result = match request {
                        MaintenanceRequest::Prepare { require_idle } => {
                            core.prepare_shutdown(connection, require_idle).map(Some)
                        }
                        MaintenanceRequest::Cancel(token) => {
                            core.cancel_maintenance(connection, &token).map(|()| None)
                        }
                        MaintenanceRequest::Commit(lease) => {
                            core.commit_shutdown(connection, &lease).map(|()| None)
                        }
                    };
                    let _ = reply.send(result);
                    // Committed: the Host shuts itself down; nothing after is taken in.
                    if core.shutdown_committed() {
                        stop = Some(committed_cause(&core));
                        break;
                    }
                }
                Message::Stop => {
                    stop = Some(StopCause::Requested);
                    break;
                }
            }
        }
        if let Some(cause) = stop {
            break cause;
        }
    };
    let started = Instant::now();
    // What is still queued goes unanswered at once, and so does what comes after: a phone's
    // request fails now instead of waiting out the goodbye. A read waiting for work off this
    // thread is told the Host stops.
    drop(inbox);
    core.stop_deferred();
    if let Some(notify) = on_stopping {
        notify(cause);
    }
    let history_saved = effects.flush_antigravity(&mut core);
    let workers_stopped = effects.shut_down();
    let settings_saved = core.flush_for_shutdown().map_err(ShutdownError::Flush)?;
    history_saved.map_err(ShutdownError::History)?;
    let report = ShutdownReport {
        cause,
        workers_stopped,
        settings_saved,
        elapsed: started.elapsed(),
    };
    log::info!("The Host stopped: {report:?}");
    Ok(report)
}

#[cfg(test)]
mod peer_accounting_tests {
    use super::*;
    #[test]
    fn queued_owner_payload_keeps_lease_after_network_runtime_and_receiver_are_gone() {
        use meerkat_connectivity::budget::ConnectionBudget;
        use meerkat_protocol::view::{AttachmentOperation, ClientOperation, ClientRequest};
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let budget = ConnectionBudget::new(
            meerkat_connectivity::budget::GlobalControlBudget::isolated_for_test(),
            meerkat_protocol::connectivity::PeerCapabilities {
                max_frame_bytes: 128 * 1024 * 1024,
                max_bulk_streams: 4,
            },
        )
        .unwrap();
        let before = budget.snapshot().global_control_bytes;
        let permit = runtime
            .block_on(budget.acquire_exchange(65536, 16 * 1024 * 1024))
            .unwrap();
        let reserved = permit.bytes();
        let (inbox, owner) = std::sync::mpsc::channel();
        let connection = ClientConnection {
            id: crate::application::ConnectionId(1),
            inbox,
        };
        let receiver = connection.request_accounted(
            ClientRequest {
                id: "queued".into(),
                epoch: None,
                operation: ClientOperation::Attachments(AttachmentOperation::Put {
                    upload_id: "upload".into(),
                    media_type: "image/png".into(),
                    bytes: 65536,
                    sha256: "a".repeat(64),
                    offset: 0,
                    chunk: vec![7; 65536],
                }),
            },
            Some(permit),
        );
        drop(receiver);
        drop(runtime);
        assert!(budget.snapshot().global_control_bytes >= before + reserved);
        let Message::Request(request, responder) = owner.recv().unwrap() else {
            panic!("queued request")
        };
        let ClientOperation::Attachments(AttachmentOperation::Put { chunk, .. }) =
            request.request.operation
        else {
            panic!("chunk")
        };
        assert_eq!(chunk.capacity(), 65536);
        assert!(budget.snapshot().global_control_bytes >= reserved);
        drop(chunk);
        drop(responder);
        assert_eq!(budget.snapshot().global_control_bytes, 0);
    }
}
