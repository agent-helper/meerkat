//! The Host worker: one thread running a Tokio runtime that owns every Host client and the
//! service manager's calls, so the UI thread never waits for a Host or the OS. It takes
//! [`WorkerCommand`]s from State and gives back Actions through `notify`, which the app
//! makes queue the Action and request a repaint: the UI wakes only when something arrived.
//! Reconnect and readiness waits run on the runtime's timers, never on UI frames.
//!
//! A write whose reply was lost ([`ClientError::OutcomeUnknown`]) is reported as such and,
//! when it carried an input, looked up by its input ID in the same Host run once connected
//! (`Sessions(ReadInput)`); it is never sent again.

use super::{
    Acquire, ClientUpdate, HostReply, MaintenanceOutcome, ReleaseEvent, RemoteHostEvent,
    RemoteMaintenance, Ticket, WorkerCommand, watch_read,
};
use crate::host_setup::{
    Finished, LocalSetupAction, LocalSetupEvent, SetupEnv, SetupFailure, SetupNotice, SetupResult,
    SetupStep, bring_up, install_local, replace_local, restart_host, set_auto_start, start_local,
    stop_host, until_answering, upgrade_local,
};
use crate::remote_hosts::{self, RemoteEnv};
use crate::tray::Action;
use meerkat::config::RemoteHostConfig;
use meerkat_client::{
    Client, ClientError, ClientEvent, ConnectionState, NotSentReason, UnknownReason, WatchId,
};
use meerkat_protocol::view::{
    ClientOperation, ClientReplyPayload, Epoch, GlobalResource, HistoryQuery, HostId, LeaseRef,
    MaintenanceOperation, ObservationOperation, ResourceKey, SessionAddress, SessionOperation,
    SessionSourceFilter,
};
use meerkat_release::ReleaseSource;
use meerkat_service_manager::MaintenanceError;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

/// Before asking again for an input whose lookup met a dropping connection.
const LOOKUP_RETRY: Duration = Duration::from_millis(50);

/// Hands an Action to State and wakes the UI for it; called on the worker thread.
pub(crate) type Notify = Arc<dyn Fn(Action) + Send + Sync>;

pub(crate) struct WorkerOptions {
    /// How this machine's Host service is reached, installed and started when needed.
    pub local: SetupEnv,
    /// How remote Hosts are paired and reached.
    pub remote: RemoteEnv,
    /// What every connected Host's client watches from the start.
    pub watches: Vec<(ResourceKey, ClientOperation)>,
    /// Where Host releases are found and which keys sign them.
    pub release: ReleaseEnv,
}

/// How the worker finds, downloads and stages Host programs.
#[derive(Clone)]
pub(crate) struct ReleaseEnv {
    /// Production uses only the Host delivered with desktop; tests may use a fake release server.
    pub bundled: Option<PathBuf>,
    pub source: Arc<dyn ReleaseSource>,
    /// Release manifest keys that are trusted.
    pub keys: Vec<[u8; 32]>,
    /// `<InstallRoot>/downloads`; `None`: the install root is unknown.
    pub staging_root: Option<PathBuf>,
    /// Whether State checks the bundle once the local Host connects at startup. Off in
    /// development builds; production local Host checks never contact GitHub.
    pub check_at_startup: bool,
}

impl ReleaseEnv {
    /// The desktop bundle and real install root; release source remains for developer files.
    #[cfg(not(test))]
    fn production() -> Self {
        Self {
            bundled: Some(crate::host_setup::bundled_source().unwrap_or_default()),
            source: Arc::new(meerkat_release::GithubSource),
            keys: meerkat_release::TRUSTED_KEYS.to_vec(),
            staging_root: meerkat_service_manager::InstallRoot::default_root()
                .ok()
                .map(|root| root.path().join("downloads")),
            check_at_startup: !cfg!(debug_assertions),
        }
    }

    /// Tests never reach the network: nothing is found, and no file lands in the real root.
    #[cfg(test)]
    fn production() -> Self {
        use meerkat_release::{
            FetchError,
            github::{BoxFuture, GithubRelease},
        };
        use std::path::Path;
        struct Offline;
        impl ReleaseSource for Offline {
            fn list(&self) -> BoxFuture<'_, Result<Vec<GithubRelease>, FetchError>> {
                Box::pin(async { Err(FetchError::Io("offline".into())) })
            }
            fn get<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<Vec<u8>, FetchError>> {
                Box::pin(async { Err(FetchError::Io("offline".into())) })
            }
            fn download<'a>(
                &'a self,
                _: &'a str,
                _: &'a Path,
                _: u64,
            ) -> BoxFuture<'a, Result<String, FetchError>> {
                Box::pin(async { Err(FetchError::Io("offline".into())) })
            }
        }
        Self {
            bundled: None,
            source: Arc::new(Offline),
            keys: Vec::new(),
            staging_root: None,
            check_at_startup: true,
        }
    }
}

impl WorkerOptions {
    pub fn new(setup: SetupEnv, remote: RemoteEnv) -> Self {
        Self {
            local: setup,
            remote,
            watches: default_watches(),
            release: ReleaseEnv::production(),
        }
    }
}

/// What every client watches from the start: the Host's root projection (sessions,
/// projects, attention and, for an owner, settings).
const DEFAULT_WATCHES: [ResourceKey; 1] = [ResourceKey::Global(GlobalResource::Root)];

pub(crate) fn default_watches() -> Vec<(ResourceKey, ClientOperation)> {
    DEFAULT_WATCHES
        .iter()
        .filter_map(|key| Some((key.clone(), watch_read(key)?)))
        .collect()
}

/// Whether every client watches `key` from the start.
pub(crate) fn is_default_watch(key: &ResourceKey) -> bool {
    DEFAULT_WATCHES.contains(key)
}

/// Resources State watches beyond the defaults, as one [`WorkerCommand::Watch`] asked for
/// them: one client watch. Kept across reconnects (the client subscribes its watches again
/// itself) and applied again to a new client of the same Host.
struct Group {
    id: u64,
    keys: Vec<ResourceKey>,
    /// The client watch, once made.
    watch: Option<WatchId>,
    /// A watch call on its way.
    asking: bool,
}

/// Runs one action on the local Host. A package named by the action must be what was
/// staged: inside the staging root and unchanged. Gives the staged file a successful
/// install or update leaves to remove.
async fn run_setup(
    env: &SetupEnv,
    action: LocalSetupAction,
    staging_root: Option<&std::path::Path>,
    progress: &(dyn Fn(SetupStep) + Send + Sync),
) -> (Finished, Option<crate::host_package::StagedFile>) {
    let package = match &action {
        LocalSetupAction::Install(package) | LocalSetupAction::Replace(package) => Some(package),
        LocalSetupAction::Upgrade { package, .. } => Some(package),
        _ => None,
    };
    if let (Some(package), Some(root)) = (package, staging_root) {
        let (staged, root) = (package.staged.clone(), root.to_path_buf());
        let checked = tokio::task::spawn_blocking(move || {
            crate::host_package::check_staged(&staged, &root).map_err(|error| error.to_string())
        })
        .await
        .unwrap_or_else(|error| Err(error.to_string()));
        if let Err(reason) = checked {
            let failure = match action {
                LocalSetupAction::Install(_) => SetupFailure::Install(reason),
                _ => SetupFailure::Upgrade(reason),
            };
            return (SetupResult::Failed(failure).into(), None);
        }
    }
    // A desktop update may carry an older Host than one already installed. Recheck
    // immediately before maintenance, including stopped services with no handshake.
    if let Some(package) = package
        && package.staged.verification == crate::host_package::Verification::Bundled
    {
        let (manager, spec, offered) = (
            env.manager.clone(),
            env.spec.clone(),
            package.version.clone(),
        );
        let checked = tokio::task::spawn_blocking(move || {
            let status = manager.inspect(&spec).map_err(|e| e.to_string())?;
            crate::host_package::bundle_update_needed(
                status.program.as_ref().map(|p| p.version.as_str()),
                &offered,
                false,
            )
            .map_err(|e| e.to_string())
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
        if !matches!(checked, Ok(true)) {
            let reason = checked.err().unwrap_or_else(|| {
                "The installed Host is newer than the bundled Host; it was left unchanged".into()
            });
            return (
                SetupResult::Failed(SetupFailure::Upgrade(reason)).into(),
                None,
            );
        }
    }
    let staged = package.map(|package| package.staged.clone());
    let finished = match action {
        LocalSetupAction::Connect => bring_up(env, progress).await.into(),
        LocalSetupAction::Start => start_local(env, progress).await.into(),
        LocalSetupAction::SetAutoStart(_) => unreachable!("asked of the manager directly"),
        LocalSetupAction::Install(package) => install_local(env, &package, progress).await,
        LocalSetupAction::Upgrade {
            package,
            cancel_running,
        } => upgrade_local(env, &package, cancel_running, progress).await,
        LocalSetupAction::Replace(package) => replace_local(env, &package, progress).await,
        LocalSetupAction::Stop { cancel_running } => stop_host(env, cancel_running, progress).await,
        LocalSetupAction::Restart { cancel_running } => {
            restart_host(env, cancel_running, progress).await
        }
    };
    (finished, staged)
}

/// Whether a failed watch call may work later: the connection dropped or the client is
/// being replaced. Anything else (limits, a Host refusal) will not.
fn passing(error: &ClientError) -> bool {
    match error {
        ClientError::NotSent { reason } => !matches!(reason, NotSentReason::Invalid(_)),
        ClientError::OutcomeUnknown { .. } | ClientError::Connect(_) => true,
        other => other.is_incompatible(),
    }
}

/// The running worker; dropping it closes every client (the Hosts keep running: nothing
/// here stops or uninstalls a service) and stops the thread without waiting for a manager
/// call still blocked on the OS.
pub(crate) struct HostWorker {
    inbox: mpsc::UnboundedSender<Message>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl HostWorker {
    pub fn spawn(options: WorkerOptions, notify: Notify) -> std::io::Result<Self> {
        let (inbox, messages) = mpsc::unbounded_channel();
        let own = inbox.clone();
        let thread = std::thread::Builder::new()
            .name("meerkat-hosts".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        log::error!("Cannot start the Host worker: {error}");
                        notify(Action::LocalSetup(LocalSetupEvent::Failed(
                            SetupFailure::Worker(error.to_string()),
                        )));
                        return;
                    }
                };
                runtime.block_on(Worker::new(options, notify, own).run(messages));
                runtime.shutdown_background();
            })?;
        Ok(Self {
            inbox,
            thread: Some(thread),
        })
    }

    pub fn send(&self, command: WorkerCommand) {
        let _ = self.inbox.send(Message::Command(command));
    }
}

impl Drop for HostWorker {
    fn drop(&mut self) {
        let _ = self.inbox.send(Message::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

enum Message {
    Command(WorkerCommand),
    SetupDone(Finished, Option<crate::host_package::StagedFile>),
    /// What the Host's client of `generation` reported: one replaced since is not heard.
    Event(HostId, u64, ClientEvent),
    Path(HostId, u64, u64, meerkat_client::HostRoute),
    RemoteFailed(HostId, u64, ClientError, bool),
    PairEvent(u64, RemoteHostEvent),
    Lookup(Lookup),
    /// How the watch call of a group ended, on the Host's client `generation`.
    Watched {
        host_id: HostId,
        group: u64,
        generation: u64,
        result: Result<WatchId, ClientError>,
    },
    /// Make the Host's groups not watched yet, if it is connected.
    Rewatch(HostId),
    /// A saved remote Host's first connection (attempt `u64`) came up.
    RemoteUp(HostId, u64, Client),
    /// A saved remote Host's first connection (attempt `u64`) stopped trying: refused or
    /// incompatible.
    RemoteGaveUp(HostId, u64),
    /// Result of asynchronously binding a local loopback port forward for a remote Host.
    PortForwardStarted {
        host_id: HostId,
        generation: u64,
        remote_port: u16,
        open_url: Option<String>,
        result: Result<meerkat_client::LocalPortForward, String>,
    },
    Shutdown,
}

/// An input lookup after an unknown outcome: by input ID (the request ID), in that run.
struct Lookup {
    host_id: HostId,
    ticket: Ticket,
    epoch: Epoch,
    session: Option<SessionAddress>,
    input_id: String,
}

/// Whether `operation` carries an input the Host records by request ID, and the session to
/// look it up in (`None`: a new session's, unknown to the caller until the reply).
fn input_lookup(operation: &ClientOperation) -> Option<Option<SessionAddress>> {
    match operation {
        ClientOperation::SubmitInput { session, .. } => Some(Some(session.clone())),
        ClientOperation::Sessions(
            SessionOperation::Create { .. }
            | SessionOperation::Fork { .. }
            | SessionOperation::Resume { input: Some(_), .. },
        )
        | ClientOperation::Observe(ObservationOperation::CommitDeferredFork { .. }) => Some(None),
        _ => None,
    }
}

struct Worker {
    options: WorkerOptions,
    notify: Notify,
    inbox: mpsc::UnboundedSender<Message>,
    clients: HashMap<HostId, Client>,
    source_filter: SessionSourceFilter,
    history_queries: HashMap<HostId, HistoryQuery>,
    /// Per Host, which of its clients is current: the groups' watches and the events heard
    /// belong to it. Never reset, so a later client is told from every earlier one.
    generations: HashMap<HostId, u64>,
    setting_up: bool,
    /// This machine's service was turned off while being brought up: what comes up goes.
    local_dropped: bool,
    /// Lookups waiting for their Host to reconnect.
    deferred: HashMap<HostId, Vec<Lookup>>,
    /// Per Host, what State watches beyond the defaults.
    groups: HashMap<HostId, Vec<Group>>,
    next_group: u64,
    /// This machine's Host, once its client is up: preferred over a remote client to it.
    local_id: Option<HostId>,
    /// Saved remote Hosts' first connections on their way, each with its attempt number:
    /// what a replaced attempt still sends is told apart.
    connecting: HashMap<HostId, (u64, tokio::task::AbortHandle)>,
    next_attempt: u64,
    /// Waiting for this machine's Host to answer while it is not installed or not running.
    local_watch: Option<tokio::task::AbortHandle>,
    path_watches: HashMap<HostId, tokio::task::AbortHandle>,
    port_forwards: HashMap<(HostId, u16), meerkat_client::LocalPortForward>,
    pairing: Option<(u64, tokio::task::AbortHandle)>,
}

impl Worker {
    fn new(options: WorkerOptions, notify: Notify, inbox: mpsc::UnboundedSender<Message>) -> Self {
        Self {
            options,
            notify,
            inbox,
            clients: HashMap::new(),
            source_filter: SessionSourceFilter::default(),
            history_queries: HashMap::new(),
            generations: HashMap::new(),
            setting_up: false,
            local_dropped: false,
            deferred: HashMap::new(),
            groups: HashMap::new(),
            next_group: 0,
            local_id: None,
            connecting: HashMap::new(),
            next_attempt: 0,
            local_watch: None,
            path_watches: HashMap::new(),
            port_forwards: HashMap::new(),
            pairing: None,
        }
    }

    async fn run(mut self, mut messages: mpsc::UnboundedReceiver<Message>) {
        while let Some(message) = messages.recv().await {
            match message {
                Message::Shutdown => break,
                Message::Command(WorkerCommand::Setup(LocalSetupAction::SetAutoStart(enabled))) => {
                    let (notify, env) = (self.notify.clone(), self.options.local.clone());
                    tokio::spawn(async move {
                        let result = set_auto_start(&env, enabled).await;
                        notify(Action::LocalSetup(LocalSetupEvent::AutoStart(result)));
                    });
                }
                Message::Command(WorkerCommand::Setup(action)) => self.set_up(action),
                Message::Command(WorkerCommand::SetSessionSourceFilter(filter)) => {
                    self.source_filter = filter;
                    for client in self.clients.values() {
                        client.set_session_source_filter(filter);
                    }
                }
                Message::Command(WorkerCommand::SetHistoryQuery(host_id, query)) => {
                    if let Some(client) = self.clients.get(&host_id) {
                        client.set_history_query(query.clone());
                    }
                    self.history_queries.insert(host_id, query);
                }
                Message::Command(WorkerCommand::Operation {
                    host_id,
                    ticket,
                    operation,
                    basis,
                    request_id,
                }) => self.operate(host_id, ticket, operation, basis, request_id),
                Message::Command(WorkerCommand::Watch { host_id, keys }) => {
                    self.watch(host_id, keys)
                }
                Message::Command(WorkerCommand::Unwatch { host_id, keys }) => {
                    self.unwatch(host_id, keys)
                }
                Message::SetupDone(result, staged) => self.set_up_done(result, staged),
                Message::Event(host_id, generation, event) => {
                    if self.generations.get(&host_id) == Some(&generation) {
                        self.event(host_id, event);
                    }
                }
                Message::Path(host_id, generation, connection_generation, route) => {
                    if self.generations.get(&host_id) == Some(&generation)
                        && self
                            .clients
                            .get(&host_id)
                            .and_then(Client::peer_resources)
                            .is_some_and(|resources| resources.generation == connection_generation)
                    {
                        (self.notify)(Action::ClientEvent {
                            host_id,
                            event: ClientUpdate::Path(route),
                        });
                    }
                }
                Message::PairEvent(attempt, event) => {
                    if self.pairing.as_ref().map(|(at, _)| *at) == Some(attempt) {
                        let terminal = !matches!(event, RemoteHostEvent::EndpointIdentity(_));
                        (self.notify)(Action::RemoteHost(event));
                        if terminal {
                            self.pairing = None;
                        }
                    }
                }
                Message::RemoteFailed(host_id, attempt, error, retrying) => {
                    if self.connecting.get(&host_id).map(|(at, _)| *at) == Some(attempt) {
                        (self.notify)(Action::RemoteHost(RemoteHostEvent::ConnectFailed {
                            host_id,
                            error,
                            retrying,
                        }));
                    }
                }
                Message::Lookup(lookup) => self.look_up(lookup),
                Message::Watched {
                    host_id,
                    group,
                    generation,
                    result,
                } => self.watched(host_id, group, generation, result),
                Message::Rewatch(host_id) => self.rewatch(&host_id),
                Message::Command(WorkerCommand::PreparePeerIdentity) => {
                    let (env, notify) = (self.options.remote.clone(), self.notify.clone());
                    tokio::spawn(async move {
                        let event = match remote_hosts::network_key(&env, true).await {
                            Ok(secret) => {
                                RemoteHostEvent::EndpointIdentity(secret.public().to_string())
                            }
                            Err(error) => RemoteHostEvent::PairFailed(error.to_string()),
                        };
                        notify(Action::RemoteHost(event));
                    });
                }
                Message::Command(WorkerCommand::Pair(request)) => self.pair(request),
                Message::Command(WorkerCommand::ResetConfiguration(path, generation)) => {
                    let notify = self.notify.clone();
                    tokio::spawn(async move {
                        let result = tokio::task::spawn_blocking(move || {
                            meerkat::config::Config::reset_to_defaults(&path)
                        })
                        .await
                        .unwrap_or_else(|error| {
                            Err(format!("Configuration worker failed: {error}"))
                        });
                        notify(Action::ConfigurationRecovered(
                            result.map(Box::new),
                            generation,
                        ));
                    });
                }
                Message::Command(WorkerCommand::ConnectRemote(remote)) => {
                    self.connect_remote(remote)
                }
                Message::Command(WorkerCommand::ReconnectRemote(remote)) => {
                    self.reconnect_remote(remote)
                }
                Message::Command(WorkerCommand::ForgetRemote(host_id)) => self.forget(&host_id),
                Message::Command(WorkerCommand::DisconnectRemote(host_id)) => {
                    self.disconnect_remote(&host_id)
                }
                Message::Command(WorkerCommand::DisconnectLocal) => self.disconnect_local(),
                Message::Command(WorkerCommand::Maintain {
                    host_id,
                    action,
                    cancel_running,
                }) => self.maintain(host_id, action, cancel_running),
                Message::Command(WorkerCommand::CheckHostRelease) => self.check_release(),
                Message::Command(WorkerCommand::AcquireHost(request)) => self.acquire_host(request),
                Message::Command(WorkerCommand::StartPortForward {
                    host_id,
                    remote_port,
                    open_url,
                }) => self.start_port_forward(host_id, remote_port, open_url),
                Message::Command(WorkerCommand::StopPortForward {
                    host_id,
                    remote_port,
                }) => self.stop_port_forward(&host_id, remote_port),
                Message::PortForwardStarted {
                    host_id,
                    generation,
                    remote_port,
                    open_url,
                    result,
                } => self.port_forward_started(host_id, generation, remote_port, open_url, result),
                Message::RemoteUp(host_id, attempt, client) => {
                    self.remote_up(host_id, attempt, client)
                }
                Message::RemoteGaveUp(host_id, attempt) => {
                    if self.connecting.get(&host_id).map(|(at, _)| *at) == Some(attempt) {
                        self.connecting.remove(&host_id);
                    }
                }
            }
        }
        for (_, (_, task)) in self.connecting.drain() {
            task.abort();
        }
        for (_, task) in self.path_watches.drain() {
            task.abort();
        }
        if let Some((_, task)) = self.pairing.take() {
            task.abort();
        }
        // Disconnecting is all a desktop exit does to its Hosts.
        for client in self.clients.values() {
            client.close();
        }
    }

    /// Check the bundled version; desktop never asks GitHub for a local Host.
    fn check_release(&self) {
        let (env, notify) = (self.options.release.clone(), self.notify.clone());
        let local = self.options.local.clone();
        tokio::spawn(async move {
            let result = match &env.bundled {
                Some(source) => async {
                    let root = env.staging_root.as_deref().ok_or_else(|| {
                        crate::host_package::PackageError::Io(
                            "The Host install directory is unknown".into(),
                        )
                    })?;
                    let package =
                        crate::host_package::bundled_package(source, root, cfg!(windows)).await?;
                    let staged = package.staged.clone();
                    let checked = tokio::task::spawn_blocking(move || {
                        let status = local
                            .manager
                            .inspect(&local.spec)
                            .map_err(|e| crate::host_package::PackageError::Io(e.to_string()))?;
                        let identical = match &status.program {
                            Some(program) => {
                                crate::host_package::bundle_matches(&package, &program.executable)?
                            }
                            None => false,
                        };
                        let needed = crate::host_package::bundle_update_needed(
                            status.program.as_ref().map(|p| p.version.as_str()),
                            &package.version,
                            identical,
                        )?;
                        Ok::<_, crate::host_package::PackageError>(needed.then_some(package))
                    })
                    .await
                    .map_err(|e| crate::host_package::PackageError::Io(e.to_string()));
                    let result = checked.and_then(|v| v);
                    if !matches!(result, Ok(Some(_))) {
                        let _ = crate::host_package::discard(&staged, root);
                    }
                    result
                }
                .await
                .map_err(crate::host_package::CheckFailure::from),
                None => Err(crate::host_package::CheckFailure::Other(
                    "The bundled Host is missing; reinstall Meerkat".into(),
                )),
            };
            notify(Action::HostRelease(ReleaseEvent::BundleChecked(result)));
        });
    }

    /// Stages the bundled Host, or an explicitly chosen development file.
    fn acquire_host(&self, request: Acquire) {
        let (env, notify) = (self.options.release.clone(), self.notify.clone());
        tokio::spawn(async move {
            let event = match (&request, &env.staging_root) {
                (Acquire::Bundled, Some(root)) => match &env.bundled {
                    Some(source) => {
                        match crate::host_package::bundled_package(source, root, cfg!(windows))
                            .await
                        {
                            Ok(package) => ReleaseEvent::Ready(package),
                            Err(error) => ReleaseEvent::Failed(error.to_string()),
                        }
                    }
                    None => ReleaseEvent::Failed(
                        "The bundled Host is missing; reinstall Meerkat".into(),
                    ),
                },
                (_, Some(root)) => {
                    crate::host_package::acquire(request, &*env.source, &env.keys, root).await
                }
                (_, None) => ReleaseEvent::Failed("The Host install directory is unknown".into()),
            };
            notify(Action::HostRelease(event));
        });
    }

    fn set_up(&mut self, action: LocalSetupAction) {
        // Asked again while the last bring-up still runs: what it brings is wanted again.
        self.local_dropped = false;
        // What this asks decides what comes next: a Host that answers meanwhile is its.
        self.unwatch_local();
        if self.setting_up {
            // A bring-up is a wish that is already being met; a change to the Host is not,
            // and State waits for its answer.
            // State shows the change under way, and its result is the answer; the second ask
            // is dropped, never reported as the Host being out of reach.
            if !matches!(action, LocalSetupAction::Connect | LocalSetupAction::Start) {
                log::warn!("Another change to the Host is under way: {action:?} was not run");
            }
            return;
        }
        self.setting_up = true;
        let (local, notify, inbox) = (
            self.options.local.clone(),
            self.notify.clone(),
            self.inbox.clone(),
        );
        let staging_root = self.options.release.staging_root.clone();
        tokio::spawn(async move {
            let progress = {
                let notify = notify.clone();
                move |step| notify(Action::LocalSetup(LocalSetupEvent::Progress(step)))
            };
            let (finished, staged) =
                run_setup(&local, action, staging_root.as_deref(), &progress).await;
            let consumed = finished.consumed.then(|| staged.clone()).flatten();
            if finished.consumed
                && let (Some(staged), Some(root)) = (staged, staging_root)
            {
                // Its program is in the service now: the staging directory is not needed.
                let removed = tokio::task::spawn_blocking(move || {
                    crate::host_package::discard(&staged, &root).map_err(|error| error.to_string())
                })
                .await;
                match removed {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => log::warn!("Cannot remove the staged Host: {error}"),
                    Err(error) => log::warn!("Cannot remove the staged Host: {error}"),
                }
            }
            let _ = inbox.send(Message::SetupDone(finished, consumed));
        });
    }

    fn set_up_done(
        &mut self,
        finished: Finished,
        consumed_package: Option<crate::host_package::StagedFile>,
    ) {
        self.setting_up = false;
        let Finished {
            result,
            notice,
            consumed,
        } = finished;
        self.set_up_result(result, notice);
        // After the connection is told: what is staged is in the service, whatever came of
        // reaching it.
        if consumed {
            (self.notify)(Action::LocalSetup(LocalSetupEvent::PackageConsumed(
                consumed_package,
            )));
        }
    }

    fn set_up_result(&mut self, result: SetupResult, notice: Option<SetupNotice>) {
        if std::mem::take(&mut self.local_dropped) {
            if let SetupResult::Connected { client, .. } = result {
                client.close();
            }
            return;
        }
        let (client, installed, started, auto_start) = match result {
            SetupResult::Connected {
                client,
                installed,
                started,
                auto_start,
            } => (client, installed, started, auto_start),
            SetupResult::Failed(failure) => {
                (self.notify)(Action::LocalSetup(LocalSetupEvent::Failed(failure)));
                return;
            }
            SetupResult::Incompatible(reason) => {
                (self.notify)(Action::LocalSetup(LocalSetupEvent::Incompatible(reason)));
                return;
            }
            SetupResult::NotInstalled => {
                (self.notify)(Action::LocalSetup(LocalSetupEvent::NotInstalled));
                self.watch_local();
                return;
            }
            SetupResult::Stopped => {
                // Nothing runs there: its client does not wait for a Host that was stopped,
                // but one started another way is noticed.
                self.disconnect_local();
                (self.notify)(Action::LocalSetup(LocalSetupEvent::Stopped));
                self.watch_local();
                return;
            }
            SetupResult::Mismatch {
                host_revision,
                host_version,
            } => {
                (self.notify)(Action::LocalSetup(LocalSetupEvent::Mismatch {
                    host_revision,
                    host_version,
                }));
                return;
            }
            SetupResult::Busy { pending, reasons } => {
                (self.notify)(Action::LocalSetup(LocalSetupEvent::Busy {
                    pending,
                    reasons,
                }));
                return;
            }
        };
        let Some(welcome) = client.welcome() else {
            let failure = SetupFailure::NotReady("the Host did not complete its handshake".into());
            (self.notify)(Action::LocalSetup(LocalSetupEvent::Failed(failure)));
            return;
        };
        let host_id = welcome.identity.host_id.clone();
        // The same Host saved as a remote one is reached through local IPC instead.
        self.local_id = Some(host_id.clone());
        if let Some((_, connecting)) = self.connecting.remove(&host_id) {
            connecting.abort();
        }
        if let Some(previous) = self.clients.insert(host_id.clone(), client.clone()) {
            previous.close();
        }
        (self.notify)(Action::LocalSetup(LocalSetupEvent::Connected {
            welcome,
            installed,
            started,
        }));
        match notice {
            Some(SetupNotice::Upgraded { from, to }) => {
                (self.notify)(Action::LocalSetup(LocalSetupEvent::Upgraded { from, to }));
            }
            Some(SetupNotice::AlreadyCurrent) => {
                (self.notify)(Action::LocalSetup(LocalSetupEvent::AlreadyCurrent));
            }
            None => {}
        }
        // Read with the installation as it was brought up: Settings shows it from the
        // start, without asking the manager again.
        (self.notify)(Action::LocalSetup(LocalSetupEvent::AutoStart(Ok(
            auto_start,
        ))));
        self.adopt(host_id, client);
    }

    /// Takes `client` as Host `host_id`'s: its events go to State, and what State watches
    /// is watched again on it.
    fn adopt(&mut self, host_id: HostId, client: Client) {
        client.set_session_source_filter(self.source_filter);
        if let Some(query) = self.history_queries.get(&host_id) {
            client.set_history_query(query.clone());
        }
        // A new client: what State watches is watched again on it, and what the one before
        // still reports is not heard.
        let generation = {
            let generation = self.generations.entry(host_id.clone()).or_default();
            *generation += 1;
            *generation
        };
        self.watch_path(&host_id, &client);
        if let Some(mut events) = client.take_events() {
            let (inbox, host_id) = (self.inbox.clone(), host_id.clone());
            tokio::spawn(async move {
                while let Some(event) = events.recv().await {
                    let message = Message::Event(host_id.clone(), generation, event);
                    if inbox.send(message).is_err() {
                        break;
                    }
                }
            });
        }
        for group in self.groups.get_mut(&host_id).into_iter().flatten() {
            group.watch = None;
            group.asking = false;
        }
        self.rewatch(&host_id);
        (self.notify)(Action::PrefetchAccountUsage(host_id.clone()));
        let watches = self.options.watches.clone();
        tokio::spawn(async move {
            // What it read arrives as `ClientEvent::Changed`.
            if let Err(error) = client.watch(watches).await {
                log::warn!("Cannot watch Host {}: {error}", host_id.as_str());
            }
        });
    }

    fn pair(&mut self, request: super::PairRequest) {
        if let Some((_, task)) = self.pairing.take() {
            task.abort();
        }
        self.next_attempt += 1;
        let attempt = self.next_attempt;
        let (env, inbox) = (self.options.remote.clone(), self.inbox.clone());
        let task = tokio::spawn(async move {
            let event = match remote_hosts::pair(&env, request, |id| {
                let _ = inbox.send(Message::PairEvent(
                    attempt,
                    RemoteHostEvent::EndpointIdentity(id),
                ));
            })
            .await
            {
                Ok(remote) => RemoteHostEvent::Paired(remote),
                Err(error) => RemoteHostEvent::PairFailed(error.to_string()),
            };
            let _ = inbox.send(Message::PairEvent(attempt, event));
        });
        self.pairing = Some((attempt, task.abort_handle()));
    }

    /// Keeps one client to a saved remote Host: tries until its first connection is up
    /// (the client reconnects by itself from then on), unless the Host refuses this device
    /// or is incompatible. A Host that has a client already (this machine's through local
    /// IPC, or one connected before) is not connected twice; one still being tried is
    /// tried from now on as `remote` says (paired again, at another address).
    fn connect_remote(&mut self, remote: RemoteHostConfig) {
        let Ok(host_id) = HostId::new(remote.host_id.clone()) else {
            return;
        };
        if let Some((_, previous)) = self.connecting.remove(&host_id) {
            previous.abort();
        }
        if let Some(client) = self.clients.get(&host_id) {
            if self.local_id.as_ref() == Some(&host_id)
                || matches!(
                    client.state(),
                    ConnectionState::Connected | ConnectionState::Reconnecting
                )
            {
                return;
            }
            // Stopped (refused, incompatible): paired again, it is connected anew.
            client.close();
            self.clients.remove(&host_id);
        }
        let (env, inbox) = (self.options.remote.clone(), self.inbox.clone());
        let up = host_id.clone();
        self.next_attempt += 1;
        let attempt = self.next_attempt;
        let failure_inbox = inbox.clone();
        let id = host_id.clone();
        let failed = move |error, retrying| {
            let _ = failure_inbox.send(Message::RemoteFailed(id.clone(), attempt, error, retrying));
        };
        let task = tokio::spawn(async move {
            let endpoint = match remote_hosts::prepare_endpoint(&env, &remote).await {
                Ok(endpoint) => endpoint,
                Err(error) => {
                    failed(error, false);
                    let _ = inbox.send(Message::RemoteGaveUp(up, attempt));
                    return;
                }
            };
            let mut delay = env.retry.initial;
            loop {
                match remote_hosts::connect(&env, endpoint.clone()).await {
                    Ok(client) => {
                        let _ = inbox.send(Message::RemoteUp(up, attempt, client));
                        return;
                    }
                    Err(error)
                        if matches!(error, ClientError::Unauthorized(_))
                            || error.is_incompatible() =>
                    {
                        failed(error, false);
                        let _ = inbox.send(Message::RemoteGaveUp(up, attempt));
                        return;
                    }
                    Err(error) => failed(error, true),
                }
                // A background timer: no UI frame drives these attempts.
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(env.retry.max);
            }
        });
        self.connecting
            .insert(host_id, (attempt, task.abort_handle()));
    }

    fn remote_up(&mut self, host_id: HostId, attempt: u64, client: Client) {
        let current = self.connecting.get(&host_id).map(|(at, _)| *at) == Some(attempt);
        if !current || self.clients.contains_key(&host_id) {
            // Replaced or forgotten meanwhile, or reached another way first (local IPC).
            client.close();
            return;
        }
        self.connecting.remove(&host_id);
        let Some(welcome) = client.welcome() else {
            client.close();
            return;
        };
        self.clients.insert(host_id.clone(), client.clone());
        (self.notify)(Action::ClientEvent {
            host_id: host_id.clone(),
            event: ClientUpdate::Connected {
                welcome,
                machine: client.machine(),
                restarted: false,
            },
        });
        self.adopt(host_id, client);
    }

    /// Closes a remote Host's client, keeping what it watches, and connects anew as `remote`
    /// says: the way it is reached changed. This machine's is never closed here.
    fn reconnect_remote(&mut self, remote: RemoteHostConfig) {
        let Ok(host_id) = HostId::new(remote.host_id.clone()) else {
            return;
        };
        if self.local_id.as_ref() == Some(&host_id) {
            return;
        }
        self.disconnect_remote(&host_id);
        self.connect_remote(remote);
    }

    /// Closes a remote Host's client (or stops it connecting), keeping what it watches for
    /// a client made later. This machine's is never closed here.
    fn disconnect_remote(&mut self, host_id: &HostId) {
        self.stop_path(host_id);
        if self.local_id.as_ref() == Some(host_id) {
            return;
        }
        if let Some((_, connecting)) = self.connecting.remove(host_id) {
            connecting.abort();
        }
        if let Some(client) = self.clients.remove(host_id) {
            // What the client before it reports, still on its way, is not heard.
            *self.generations.entry(host_id.clone()).or_default() += 1;
            client.close();
            for lookup in self.deferred.remove(host_id).unwrap_or_default() {
                self.looked_up(lookup, Err(not_sent(NotSentReason::Closed)));
            }
        }
    }

    /// Drops a remote Host's client and what was kept for it; this machine's is never
    /// dropped here.
    fn forget(&mut self, host_id: &HostId) {
        if self.local_id.as_ref() == Some(host_id) {
            return;
        }
        self.history_queries.remove(host_id);
        if let Some((_, connecting)) = self.connecting.remove(host_id) {
            connecting.abort();
        }
        self.drop_client(host_id);
    }

    /// Waits on the runtime's timers until this machine's Host answers, then tells State
    /// once ([`LocalSetupEvent::Appeared`]); replaces an earlier wait.
    fn watch_local(&mut self) {
        self.unwatch_local();
        let (env, notify) = (self.options.local.clone(), self.notify.clone());
        let watch = tokio::spawn(async move {
            match until_answering(&env).await {
                Ok(()) => notify(Action::LocalSetup(LocalSetupEvent::Appeared)),
                Err(error) => log::warn!("Cannot wait for this computer's Host: {error}"),
            }
        });
        self.local_watch = Some(watch.abort_handle());
    }

    fn unwatch_local(&mut self) {
        if let Some(watch) = self.local_watch.take() {
            watch.abort();
        }
    }

    /// Drops the client to this machine's Host service (and one being brought up), not the
    /// service: it runs on with its tasks.
    fn disconnect_local(&mut self) {
        self.unwatch_local();
        if self.setting_up {
            self.local_dropped = true;
        }
        if let Some(host_id) = self.local_id.take() {
            self.drop_client(&host_id);
        }
    }

    /// Closes `host_id`'s client and forgets what was kept for it; lookups waiting for it
    /// end unsent.
    fn drop_client(&mut self, host_id: &HostId) {
        self.stop_path(host_id);
        self.stop_all_port_forwards(host_id);
        // What the client before it reports, still on its way, is not heard.
        *self.generations.entry(host_id.clone()).or_default() += 1;
        if let Some(client) = self.clients.remove(host_id) {
            client.close();
        }
        self.groups.remove(host_id);
        // Its generation stays counted: a client made later is told from this one.
        for lookup in self.deferred.remove(host_id).unwrap_or_default() {
            self.looked_up(lookup, Err(not_sent(NotSentReason::Closed)));
        }
    }

    fn watch(&mut self, host_id: HostId, keys: Vec<ResourceKey>) {
        self.next_group += 1;
        let group = Group {
            id: self.next_group,
            keys,
            watch: None,
            asking: false,
        };
        self.groups.entry(host_id.clone()).or_default().push(group);
        self.rewatch(&host_id);
    }

    /// Asks the Host's client for each group not watched yet, while it is connected;
    /// otherwise they wait for it to be (`ClientEvent::Connected`) or for a new client.
    fn rewatch(&mut self, host_id: &HostId) {
        let Some(client) = self.clients.get(host_id) else {
            return;
        };
        if client.state() != ConnectionState::Connected {
            return;
        }
        let generation = self.generations.get(host_id).copied().unwrap_or_default();
        for group in self.groups.get_mut(host_id).into_iter().flatten() {
            if group.watch.is_some() || group.asking {
                continue;
            }
            group.asking = true;
            let resources = group
                .keys
                .iter()
                .filter_map(|key| Some((key.clone(), watch_read(key)?)))
                .collect();
            let (client, inbox, host_id, id) = (
                client.clone(),
                self.inbox.clone(),
                host_id.clone(),
                group.id,
            );
            tokio::spawn(async move {
                // What it read arrives as `ClientEvent::Changed`.
                let result = client.watch(resources).await;
                let _ = inbox.send(Message::Watched {
                    host_id,
                    group: id,
                    generation,
                    result,
                });
            });
        }
    }

    fn watched(
        &mut self,
        host_id: HostId,
        group: u64,
        generation: u64,
        result: Result<WatchId, ClientError>,
    ) {
        // An earlier client's: that client is gone, and its watches with it.
        if self.generations.get(&host_id).copied().unwrap_or_default() != generation {
            return;
        }
        let client = self.clients.get(&host_id).cloned();
        let groups = self.groups.entry(host_id.clone()).or_default();
        let Some(at) = groups.iter().position(|kept| kept.id == group) else {
            // Unwatched while on its way.
            if let (Ok(id), Some(client)) = (result, client) {
                tokio::spawn(async move { client.unwatch(&id).await });
            }
            return;
        };
        match result {
            Ok(id) => {
                groups[at].asking = false;
                groups[at].watch = Some(id);
            }
            Err(error) if passing(&error) => {
                groups[at].asking = false;
                // Connected again meanwhile: asked again after a pause, which keeps a
                // dropping link from making this a busy loop. Otherwise on `Connected`.
                if client.is_some_and(|client| client.state() == ConnectionState::Connected) {
                    let inbox = self.inbox.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(LOOKUP_RETRY).await;
                        let _ = inbox.send(Message::Rewatch(host_id));
                    });
                }
            }
            Err(error) => {
                let failed = groups.remove(at);
                log::warn!(
                    "Cannot watch {:?} on Host {}: {error}",
                    failed.keys,
                    host_id.as_str()
                );
                (self.notify)(Action::ClientEvent {
                    host_id,
                    event: ClientUpdate::WatchFailed {
                        keys: failed.keys,
                        reason: error.to_string(),
                    },
                });
            }
        }
    }

    /// Stops watching `keys`. A group that also held other keys is watched again with
    /// those alone. Released even while offline, so the client does not subscribe it again.
    fn unwatch(&mut self, host_id: HostId, keys: Vec<ResourceKey>) {
        let Some(groups) = self.groups.get_mut(&host_id) else {
            return;
        };
        let mut released = Vec::new();
        let mut kept = Vec::new();
        groups.retain(|group| {
            if !group.keys.iter().any(|key| keys.contains(key)) {
                return true;
            }
            let rest: Vec<ResourceKey> = group
                .keys
                .iter()
                .filter(|key| !keys.contains(key))
                .cloned()
                .collect();
            if !rest.is_empty() {
                kept.push(rest);
            }
            released.extend(group.watch.clone());
            false
        });
        if let Some(client) = self.clients.get(&host_id) {
            for id in released {
                let client = client.clone();
                tokio::spawn(async move { client.unwatch(&id).await });
            }
        }
        for rest in kept {
            self.watch(host_id.clone(), rest);
        }
    }

    fn stop_path(&mut self, host_id: &HostId) {
        if let Some(task) = self.path_watches.remove(host_id) {
            task.abort();
        }
    }

    fn active_port_forwards(&self, host_id: &HostId) -> Vec<crate::hosts::ActivePortForward> {
        let mut forwards: Vec<_> = self
            .port_forwards
            .iter()
            .filter(|((id, _), _)| id == host_id)
            .map(|(_, fwd)| crate::hosts::ActivePortForward {
                remote_port: fwd.remote_port(),
                local_port: fwd.local_port(),
                remapped: fwd.remapped(),
            })
            .collect();
        forwards.sort_by_key(|f| f.remote_port);
        forwards
    }

    fn notify_port_forwards(
        &self,
        host_id: HostId,
        error: Option<String>,
        open_url: Option<String>,
    ) {
        let forwards = self.active_port_forwards(&host_id);
        (self.notify)(Action::PortForwardsUpdated {
            host_id,
            forwards,
            error,
            open_url,
        });
    }

    fn stop_all_port_forwards(&mut self, host_id: &HostId) {
        let before = self.port_forwards.len();
        self.port_forwards.retain(|(id, _), _| id != host_id);
        if self.port_forwards.len() != before {
            self.notify_port_forwards(host_id.clone(), None, None);
        }
    }

    fn stop_port_forward(&mut self, host_id: &HostId, remote_port: u16) {
        self.port_forwards.remove(&(host_id.clone(), remote_port));
        self.notify_port_forwards(host_id.clone(), None, None);
    }

    fn start_port_forward(&mut self, host_id: HostId, remote_port: u16, open_url: Option<String>) {
        let Some(resources) = self.clients.get(&host_id).and_then(Client::peer_resources) else {
            self.notify_port_forwards(
                host_id,
                Some("Remote Host is not connected over a peer tunnel.".into()),
                None,
            );
            return;
        };
        if let Some(existing) = self.port_forwards.get(&(host_id.clone(), remote_port))
            && existing.generation() == resources.generation
        {
            let rewritten = open_url.as_deref().map(|url| {
                crate::state::port_forwards::rewrite_loopback_url(url, existing.local_port())
            });
            self.notify_port_forwards(host_id, None, rewritten);
            return;
        }
        let generation = self.generations.get(&host_id).copied().unwrap_or(0);
        let inbox = self.inbox.clone();
        tokio::spawn(async move {
            let result = resources
                .start_port_forward(remote_port)
                .await
                .map_err(|err| err.to_string());
            let _ = inbox.send(Message::PortForwardStarted {
                host_id,
                generation,
                remote_port,
                open_url,
                result,
            });
        });
    }

    fn port_forward_started(
        &mut self,
        host_id: HostId,
        generation: u64,
        remote_port: u16,
        open_url: Option<String>,
        result: Result<meerkat_client::LocalPortForward, String>,
    ) {
        if self.generations.get(&host_id).copied().unwrap_or(0) != generation {
            return;
        }
        match result {
            Ok(forward) => {
                let local_port = forward.local_port();
                self.port_forwards
                    .insert((host_id.clone(), remote_port), forward);
                let rewritten = open_url
                    .as_deref()
                    .map(|url| crate::state::port_forwards::rewrite_loopback_url(url, local_port));
                self.notify_port_forwards(host_id, None, rewritten);
            }
            Err(error) => {
                self.notify_port_forwards(host_id, Some(error), None);
            }
        }
    }
    fn watch_path(&mut self, host_id: &HostId, client: &Client) {
        use futures_util::StreamExt;
        self.stop_path(host_id);
        let Some(resources) = client.peer_resources() else {
            return;
        };
        let host_id = host_id.clone();
        let generation = self.generations.get(&host_id).copied().unwrap_or_default();
        let connection_generation = resources.generation;
        let inbox = self.inbox.clone();
        let task_id = host_id.clone();
        let task = tokio::spawn(async move {
            let send = |path| {
                let route = match path {
                    meerkat_connectivity::SelectedPath::Direct(address) => {
                        meerkat_client::HostRoute::Direct(address.to_string())
                    }
                    meerkat_connectivity::SelectedPath::Relay(url) => {
                        meerkat_client::HostRoute::Relay(url.to_string())
                    }
                    meerkat_connectivity::SelectedPath::Unknown => {
                        meerkat_client::HostRoute::Unknown
                    }
                };
                let _ = inbox.send(Message::Path(
                    host_id.clone(),
                    generation,
                    connection_generation,
                    route,
                ));
            };
            let mut previous = resources.connection.selected_path();
            send(previous.clone());
            let events = resources.connection.selected_path_events();
            let mut events = std::pin::pin!(events);
            loop {
                tokio::select! { biased;
                    _ = resources.connection.closed() => { send(meerkat_connectivity::SelectedPath::Unknown); break; }
                    event = events.next() => match event {
                        Some(path) if path != previous => { send(path.clone()); previous = path; }
                        Some(_) => {},
                        None => break,
                    },
                }
            }
        });
        self.path_watches.insert(task_id, task.abort_handle());
    }

    fn event(&mut self, host_id: HostId, event: ClientEvent) {
        let Some(client) = self.clients.get(&host_id).cloned() else {
            return;
        };
        let update = match event {
            ClientEvent::Connected {
                welcome,
                machine,
                restarted,
            } => {
                self.watch_path(&host_id, &client);
                // An earlier run's lookup is refused unsent by the client itself.
                for lookup in self.deferred.remove(&host_id).unwrap_or_default() {
                    self.spawn_lookup(client.clone(), lookup);
                }
                // Watches made before stay with the client; those asked offline go now.
                self.rewatch(&host_id);
                if let Some(route) = client.discovered_route() {
                    (self.notify)(Action::RemoteHost(RemoteHostEvent::DiscoveredRoute {
                        host_id: host_id.clone(),
                        route,
                    }));
                }
                ClientUpdate::Connected {
                    welcome: *welcome,
                    machine,
                    restarted,
                }
            }
            ClientEvent::Changed(keys) => ClientUpdate::Changed {
                resources: keys
                    .into_iter()
                    .map(|key| {
                        let cached = client.cached(&key);
                        (key, cached)
                    })
                    .collect(),
                source_filter: self.source_filter,
            },
            ClientEvent::Disconnected { reason, .. } => {
                self.stop_path(&host_id);
                self.stop_all_port_forwards(&host_id);
                ClientUpdate::Disconnected { reason }
            }
            ClientEvent::Incompatible { reason } => {
                self.stop_path(&host_id);
                self.stop_all_port_forwards(&host_id);
                for lookup in self.deferred.remove(&host_id).unwrap_or_default() {
                    self.looked_up(lookup, Err(not_sent(NotSentReason::Incompatible)));
                }
                ClientUpdate::Incompatible { reason }
            }
            ClientEvent::Unauthorized { reason } => {
                self.stop_path(&host_id);
                self.stop_all_port_forwards(&host_id);
                for lookup in self.deferred.remove(&host_id).unwrap_or_default() {
                    self.looked_up(lookup, Err(not_sent(NotSentReason::Unauthorized)));
                }
                ClientUpdate::Unauthorized { reason }
            }
        };
        (self.notify)(Action::ClientEvent {
            host_id,
            event: update,
        });
    }

    fn operate(
        &mut self,
        host_id: HostId,
        ticket: Ticket,
        operation: ClientOperation,
        basis: Option<Epoch>,
        request_id: Option<String>,
    ) {
        let Some(client) = self.clients.get(&host_id).cloned() else {
            let reply = HostReply::Done(Err(not_sent(NotSentReason::Closed)));
            (self.notify)(Action::HostReply {
                host_id,
                ticket,
                reply,
            });
            return;
        };
        let lookup = input_lookup(&operation);
        let (notify, inbox) = (self.notify.clone(), self.inbox.clone());
        tokio::spawn(async move {
            let result = match (&basis, request_id) {
                (Some(epoch), Some(id)) => client.request_with_id_for(epoch, operation, id).await,
                (Some(epoch), None) => client.request_for(epoch, operation).await,
                (None, _) => client.request(operation).await,
            };
            let unknown = match (&result, lookup) {
                (
                    Err(ClientError::OutcomeUnknown {
                        request_id, epoch, ..
                    }),
                    Some(session),
                ) => Some(Lookup {
                    host_id: host_id.clone(),
                    ticket,
                    epoch: epoch.clone(),
                    session,
                    input_id: request_id.clone(),
                }),
                _ => None,
            };
            notify(Action::HostReply {
                host_id,
                ticket,
                reply: HostReply::Done(result),
            });
            if let Some(lookup) = unknown {
                let _ = inbox.send(Message::Lookup(lookup));
            }
        });
    }

    /// A stop or restart of a remote Host: its maintenance lease, then the commit, on that
    /// Host's client. The outcome is an Action.
    fn maintain(&self, host_id: HostId, action: RemoteMaintenance, cancel_running: bool) {
        let client = self.clients.get(&host_id).cloned();
        let notify = self.notify.clone();
        tokio::spawn(async move {
            let outcome = match client {
                Some(client) => maintenance(&client, action, cancel_running).await,
                None => MaintenanceOutcome::Failed("the Host is not connected".into()),
            };
            notify(Action::RemoteMaintenance(host_id, outcome));
        });
    }

    fn look_up(&mut self, lookup: Lookup) {
        let Some(client) = self.clients.get(&lookup.host_id).cloned() else {
            return self.looked_up(lookup, Err(not_sent(NotSentReason::Closed)));
        };
        match client.state() {
            ConnectionState::Connected => self.spawn_lookup(client, lookup),
            ConnectionState::Reconnecting => self
                .deferred
                .entry(lookup.host_id.clone())
                .or_default()
                .push(lookup),
            ConnectionState::Incompatible => {
                self.looked_up(lookup, Err(not_sent(NotSentReason::Incompatible)))
            }
            ConnectionState::Unauthorized => {
                self.looked_up(lookup, Err(not_sent(NotSentReason::Unauthorized)))
            }
            ConnectionState::Closed => self.looked_up(lookup, Err(not_sent(NotSentReason::Closed))),
        }
    }

    fn spawn_lookup(&self, client: Client, lookup: Lookup) {
        let (notify, inbox) = (self.notify.clone(), self.inbox.clone());
        tokio::spawn(async move {
            let operation = ClientOperation::Sessions(SessionOperation::ReadInput {
                session: lookup.session.clone(),
                input_id: lookup.input_id.clone(),
            });
            let result = client.request_for(&lookup.epoch, operation).await;
            if matches!(
                result,
                Err(ClientError::NotSent {
                    reason: NotSentReason::Disconnected
                }) | Err(ClientError::OutcomeUnknown {
                    reason: UnknownReason::Disconnected,
                    ..
                })
            ) {
                // Only a read: asked again once the Host is back. The pause keeps a link
                // that is going down from turning this into a busy loop.
                tokio::time::sleep(LOOKUP_RETRY).await;
                let _ = inbox.send(Message::Lookup(lookup));
                return;
            }
            let record = result.and_then(|reply| match reply.payload {
                ClientReplyPayload::Input(record) => Ok(*record),
                other => Err(ClientError::Protocol(format!(
                    "unexpected reply to an input lookup: {other:?}"
                ))),
            });
            notify(Action::HostReply {
                host_id: lookup.host_id,
                ticket: lookup.ticket,
                reply: HostReply::LookedUp(record),
            });
        });
    }

    fn looked_up(
        &self,
        lookup: Lookup,
        result: Result<meerkat_protocol::view::InputRecord, ClientError>,
    ) {
        (self.notify)(Action::HostReply {
            host_id: lookup.host_id,
            ticket: lookup.ticket,
            reply: HostReply::LookedUp(result),
        });
    }
}

/// Prepare, then commit, a stop or restart on `client`'s Host.
async fn maintenance(
    client: &Client,
    action: RemoteMaintenance,
    cancel_running: bool,
) -> MaintenanceOutcome {
    let prepare =
        ClientOperation::Maintenance(MaintenanceOperation::PrepareShutdown { cancel_running });
    let grant = match client.request(prepare).await {
        Ok(reply) => match reply.payload {
            ClientReplyPayload::MaintenanceLease(grant) => grant,
            other => {
                return MaintenanceOutcome::Failed(format!(
                    "unexpected reply to prepare: {other:?}"
                ));
            }
        },
        Err(error) => return refused(error),
    };
    let epoch = grant.identity.epoch.clone();
    let lease = LeaseRef {
        token: grant.token.clone(),
        epoch: epoch.clone(),
        generation: grant.generation,
    };
    let commit = match action {
        RemoteMaintenance::Stop => MaintenanceOperation::CommitShutdown(lease),
        RemoteMaintenance::Restart => MaintenanceOperation::CommitRestart(lease),
    };
    match client
        .request_for(&epoch, ClientOperation::Maintenance(commit))
        .await
    {
        Ok(_) => MaintenanceOutcome::Done,
        // The Host may exit before its reply gets out: the disconnect says the rest.
        Err(ClientError::OutcomeUnknown { .. }) => MaintenanceOutcome::Done,
        Err(error) => {
            // Not left holding the Host in maintenance.
            let cancel = MaintenanceOperation::CancelMaintenance { token: grant.token };
            let _ = client.request(ClientOperation::Maintenance(cancel)).await;
            refused(error)
        }
    }
}

/// How a refused maintenance request reads: a busy Host with its reasons, a Host not under
/// a service manager, else the Host's own words.
fn refused(error: ClientError) -> MaintenanceOutcome {
    if let ClientError::Failed { failure, .. } = &error
        && failure.code == "not_supervised"
    {
        return MaintenanceOutcome::NotSupervised;
    }
    match meerkat_client::maintenance::refusal(error) {
        MaintenanceError::Busy(text) => {
            MaintenanceOutcome::Busy(crate::host_setup::busy_reasons(&text))
        }
        other => MaintenanceOutcome::Failed(other.to_string()),
    }
}

fn not_sent(reason: NotSentReason) -> ClientError {
    ClientError::NotSent { reason }
}

#[cfg(test)]
mod peer_lifecycle_tests {
    use super::*;
    use crate::hosts::fake::{FakeRemote, FakeWorld};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn peer_record() -> RemoteHostConfig {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../proto/fixtures/connectivity/pairing.json"
        ))
        .unwrap();
        let peer = meerkat_client::pairing_link::PeerHostRecord::from_json(
            &fixture["publicRecord"].to_string(),
        )
        .unwrap();
        RemoteHostConfig {
            host_id: peer.binding().host_id.clone(),
            name: "Peer".into(),
            alias: None,
            device_id: "device".into(),
            disconnected: false,
            managed: None,
            managed_route_revision: 0,
            peer,
        }
    }
    #[tokio::test]
    async fn peer_refusal_stops_retry_relay_failure_retries_and_keys_survive() {
        for identity_refused in [true, false] {
            let world = FakeWorld::new();
            let fake = FakeRemote::new(Vec::new());
            let mut env = fake.env();
            remote_hosts::device_key(&env).await.unwrap();
            remote_hosts::network_key(&env, true).await.unwrap();
            let calls = Arc::new(AtomicUsize::new(0));
            let count = calls.clone();
            env.peer_connect = Arc::new(move |_| {
                count.fetch_add(1, Ordering::SeqCst);
                Box::pin(async move {
                    Err(if identity_refused {
                        ClientError::Unauthorized("wrong identity".into())
                    } else {
                        ClientError::Connect("private relay admission denied".into())
                    })
                })
            });
            let (inbox, messages) = mpsc::unbounded_channel();
            let (actions, mut received) = mpsc::unbounded_channel();
            let notify: Notify = Arc::new(move |action| {
                let _ = actions.send(action);
            });
            let mut worker = Worker::new(
                WorkerOptions::new(world.env(), env.clone()),
                notify,
                inbox.clone(),
            );
            let record = peer_record();
            let id = HostId::new(record.host_id.clone()).unwrap();
            worker.connect_remote(record);
            let task = tokio::spawn(worker.run(messages));
            let observed = tokio::time::timeout(Duration::from_secs(3), async {
                loop {
                    if let Some(Action::RemoteHost(RemoteHostEvent::ConnectFailed {
                        retrying,
                        ..
                    })) = received.recv().await
                    {
                        break retrying;
                    }
                }
            })
            .await
            .unwrap();
            assert_eq!(observed, !identity_refused);
            tokio::time::sleep(Duration::from_millis(65)).await;
            if identity_refused {
                assert_eq!(calls.load(Ordering::SeqCst), 1);
            } else {
                assert!(calls.load(Ordering::SeqCst) >= 2);
            }
            inbox
                .send(Message::Command(WorkerCommand::DisconnectRemote(id)))
                .unwrap();
            inbox.send(Message::Shutdown).unwrap();
            task.await.unwrap();
            assert_eq!(fake.store.len(), 2);
            assert!(env.store.load(&env.account).unwrap().is_some());
        }
    }
    #[tokio::test]
    async fn peer_path_subscription_reports_selected_address_and_fences_both_generations() {
        let dir = tempfile::tempdir().unwrap();
        let host = crate::remote_hosts::peer_product_tests::host(dir.path());
        let env = FakeRemote::new(Vec::new()).env();
        let link = crate::remote_hosts::peer_product_tests::invitation(
            &host,
            meerkat_protocol::view::DeviceRole::Owner,
            false,
        )
        .await;
        let remote = remote_hosts::pair(
            &env,
            super::super::PairRequest {
                link,
                address: None,
                relay: None,
                known: Vec::new(),
            },
            |_| {},
        )
        .await
        .unwrap();
        let client = remote_hosts::connect(
            &env,
            remote_hosts::prepare_endpoint(&env, &remote).await.unwrap(),
        )
        .await
        .unwrap();
        let resources = client.peer_resources().unwrap();
        let id = client.welcome().unwrap().identity.host_id;
        let world = FakeWorld::new();
        let (inbox, mut messages) = mpsc::unbounded_channel();
        let (actions, mut received) = mpsc::unbounded_channel();
        let notify: Notify = Arc::new(move |action| {
            let _ = actions.send(action);
        });
        let mut worker = Worker::new(WorkerOptions::new(world.env(), env), notify, inbox.clone());
        worker.clients.insert(id.clone(), client);
        worker.generations.insert(id.clone(), 8);
        let watching = worker.clients.get(&id).unwrap().clone();
        worker.watch_path(&id, &watching);
        let actual = tokio::time::timeout(Duration::from_secs(3), messages.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(&actual, Message::Path(_, 8, _, meerkat_client::HostRoute::Direct(address)) if address.starts_with("127.0.0.1:"))
        );
        worker.stop_path(&id);
        inbox
            .send(Message::Path(
                id.clone(),
                7,
                resources.generation,
                meerkat_client::HostRoute::Direct("stale worker".into()),
            ))
            .unwrap();
        inbox
            .send(Message::Path(
                id,
                8,
                resources.generation + 1,
                meerkat_client::HostRoute::Direct("stale connection".into()),
            ))
            .unwrap();
        inbox.send(actual).unwrap();
        inbox.send(Message::Shutdown).unwrap();
        worker.run(messages).await;
        assert!(
            matches!(received.try_recv(), Ok(Action::ClientEvent { event: ClientUpdate::Path(meerkat_client::HostRoute::Direct(address)), .. }) if address.starts_with("127.0.0.1:"))
        );
        assert!(received.try_recv().is_err());
    }

    #[tokio::test]
    async fn old_attempt_and_pairing_results_are_discarded_and_other_host_stays_current() {
        let world = FakeWorld::new();
        let env = FakeRemote::new(Vec::new()).env();
        let (inbox, messages) = mpsc::unbounded_channel();
        let (actions, mut received) = mpsc::unbounded_channel();
        let notify: Notify = Arc::new(move |action| {
            let _ = actions.send(action);
        });
        let mut worker = Worker::new(WorkerOptions::new(world.env(), env), notify, inbox.clone());
        let a = HostId::new("a").unwrap();
        let b = HostId::new("b").unwrap();
        let pending = || tokio::spawn(std::future::pending::<()>()).abort_handle();
        worker.connecting.insert(a.clone(), (2, pending()));
        worker.connecting.insert(b.clone(), (3, pending()));
        worker.pairing = Some((5, pending()));
        inbox
            .send(Message::RemoteFailed(
                a.clone(),
                1,
                ClientError::Connect("stale".into()),
                true,
            ))
            .unwrap();
        inbox
            .send(Message::PairEvent(
                4,
                RemoteHostEvent::PairFailed("stale pairing".into()),
            ))
            .unwrap();
        inbox
            .send(Message::Command(WorkerCommand::DisconnectRemote(a)))
            .unwrap();
        inbox
            .send(Message::RemoteFailed(
                b.clone(),
                3,
                ClientError::Connect("current".into()),
                true,
            ))
            .unwrap();
        inbox
            .send(Message::PairEvent(
                5,
                RemoteHostEvent::EndpointIdentity("current-public-id".into()),
            ))
            .unwrap();
        inbox.send(Message::Shutdown).unwrap();
        worker.run(messages).await;
        assert!(
            matches!(received.try_recv(), Ok(Action::RemoteHost(RemoteHostEvent::ConnectFailed { host_id, .. })) if host_id == b)
        );
        assert!(
            matches!(received.try_recv(), Ok(Action::RemoteHost(RemoteHostEvent::EndpointIdentity(id))) if id == "current-public-id")
        );
        assert!(received.try_recv().is_err());
    }
}
