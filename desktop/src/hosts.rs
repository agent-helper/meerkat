//! The Hosts the desktop uses through the standard protocol client, as State holds them.
//!
//! Each Host is a [`HostSlot`], keyed by its persistent [`HostId`]: this machine's and the
//! remote ones alike. The live `meerkat_client::Client`s belong to the
//! Host worker ([`worker`]), a Tokio runtime on its own thread; State only sees what they
//! report, as Actions: the handshake, re-read resources ([`ClientUpdate`]), and how each
//! request it queued ended ([`HostReply`]). Requests leave State as [`WorkerCommand`]s,
//! which the app hands to the worker. Nothing here waits, polls or wakes the UI by itself:
//! the worker requests a repaint only when it delivers an Action.
//!
//! Writes composed from cached data are bound to the Host run (epoch) that data came from
//! and are refused on another; a write whose reply was lost is reported as unknown and may
//! be looked up, never sent again.
//!
//! Every client watches the Host's root projection; UI areas add the resources they show
//! with [`Hosts::watch`] and drop them with [`Hosts::unwatch`]. The worker keeps those
//! watches across reconnects and new Host runs, and their re-reads land in the slot's
//! [`ReadModel`] like the root's.
//!
//! The local slot is this machine's Host service ([`LocalHostPolicy::Managed`]), brought up
//! through the shared service manager when nothing answers (`host_setup`); the desktop runs
//! no Host of its own. Turned off
//! ([`Hosts::use_local`]), only its client goes: the service runs on. Remote Hosts
//! are paired from Settings and kept in the desktop's config ([`RemoteHostConfig`]); their
//! clients reach them over LAN or relay with the device key in the Keychain. A slot is
//! keyed by the authenticated HostId, so one Host reached over IPC and the network is one
//! slot. The window lists every Host used at once ([`Hosts::listed`]), each request and
//! watch naming its own; Settings' Host pages manage one ([`Hosts::settings_host`]):
//! this machine's unless another is chosen. A Host away holds nothing up on another.

#[cfg(test)]
pub(crate) mod fake;
pub(crate) mod worker;

pub use crate::host_package::{Acquire, ReleaseEvent};
use crate::host_package::{CheckFailure, HostPackage, StagedFile};
use crate::host_setup::{
    LocalHostPolicy, LocalSetup, LocalSetupAction, LocalSetupEvent, Pending, SetupStep,
};
use meerkat::config::RemoteHostConfig;
use meerkat_client::{CachedResource, ClientError, ConnectionState, HostMachine, NotSentReason};
use meerkat_protocol::view::{
    ClientOperation, ClientReply, ClientReplyPayload, DesktopSnapshot, DeviceRole, Epoch,
    GlobalResource, HistoryQuery, HostId, HostSettingsPatch, HostSettingsSnapshot, InputRecord,
    IntegrationOperation, MAX_DESKTOP_PAGE_ITEMS, ObservationOperation, OperationFailure,
    ProjectOperation, RemoteOperation, ResourceKey, RuntimeOperation, ServiceOperation,
    ServiceWelcome, SessionAddress, SessionOperation, SessionResource, SessionSourceFilter,
    WorktreeOperation,
};
use meerkat_release::HostVersion;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// The read that refreshes `key` while it is watched: the whole resource, or the latest
/// page of a paged one (a session list is read whole by the client). `None`: nothing reads
/// the whole resource (a session's inputs are looked up one by one), so it is not watched.
pub fn watch_read(key: &ResourceKey) -> Option<ClientOperation> {
    use GlobalResource as G;
    use SessionResource as S;
    let limit = MAX_DESKTOP_PAGE_ITEMS;
    Some(match key {
        ResourceKey::Global(G::Root) => ClientOperation::ReadSnapshot {
            cursor: None,
            limit,
            source_filter: SessionSourceFilter::default(),
        },
        ResourceKey::Global(G::History) => {
            ClientOperation::Observe(ObservationOperation::ReadHistoryStatus)
        }
        // Handled notices stay listed, as the desktop shows them.
        ResourceKey::Global(G::Attention) => {
            ClientOperation::Observe(ObservationOperation::ReadAttention {
                cursor: None,
                limit,
                include_handled: true,
                source_filter: SessionSourceFilter::default(),
            })
        }
        ResourceKey::Global(G::Projects) => ClientOperation::Projects(ProjectOperation::Read {
            cursor: None,
            limit,
        }),
        ResourceKey::Global(G::Worktrees) => ClientOperation::Worktrees(WorktreeOperation::Read {
            cursor: None,
            limit,
        }),
        ResourceKey::Global(G::Runtimes) => ClientOperation::Runtimes(RuntimeOperation::Read),
        ResourceKey::Global(G::Integrations) => {
            ClientOperation::Integrations(IntegrationOperation::Read)
        }
        ResourceKey::Global(G::Remote) => ClientOperation::Remote(RemoteOperation::ReadStatus),
        ResourceKey::Global(G::Devices) => ClientOperation::Remote(RemoteOperation::ReadDevices {
            cursor: None,
            limit,
        }),
        ResourceKey::Session { session, resource } => {
            let session = session.clone();
            match resource {
                S::Conversation => ClientOperation::ReadConversation {
                    session,
                    before: None,
                    limit,
                },
                S::Queue => ClientOperation::ReadQueue {
                    session,
                    cursor: None,
                    limit,
                },
                S::Configuration => ClientOperation::ReadSessionConfiguration(session),
                S::Marks => ClientOperation::Sessions(SessionOperation::ReadMarks(session)),
                S::Worktree => ClientOperation::Worktrees(WorktreeOperation::ReadSession(session)),
                S::Inputs => return None,
            }
        }
        ResourceKey::Models(provider) => ClientOperation::ReadModelOptions(*provider),
        ResourceKey::AccountUsage(provider) => ClientOperation::ReadAccountUsage {
            provider: *provider,
            refresh: false,
            visible: false,
        },
        ResourceKey::DeferredFork(intent_id) => {
            ClientOperation::Observe(ObservationOperation::ReadDeferredFork {
                intent_id: intent_id.clone(),
            })
        }
        ResourceKey::Pairing(pairing_id) => ClientOperation::Remote(RemoteOperation::ReadPairing {
            pairing_id: pairing_id.clone(),
        }),
    })
}

/// Operations kept with their outcome for the UI; older ones are forgotten first.
const KEPT_OPERATIONS: usize = 256;

/// What the handshake of a slot's current (or last) connection negotiated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientSession {
    pub welcome: ServiceWelcome,
}

impl ClientSession {
    /// The Host run the slot talks to: writes are bound to it.
    pub fn epoch(&self) -> &Epoch {
        &self.welcome.identity.epoch
    }

    pub fn role(&self) -> DeviceRole {
        self.welcome.role
    }
}

/// The desktop's copy of the resources a Host's client watches, as last re-read.
#[derive(Clone, Debug, Default)]
pub struct ReadModel {
    resources: HashMap<ResourceKey, CachedResource>,
}

impl ReadModel {
    pub fn get(&self, key: &ResourceKey) -> Option<&CachedResource> {
        self.resources.get(key)
    }

    /// The Host's root projection, with the run it was read from.
    pub fn snapshot(&self) -> Option<(&DesktopSnapshot, &CachedResource)> {
        let cached = self.get(&ResourceKey::Global(GlobalResource::Root))?;
        match cached.payload.as_ref() {
            ClientReplyPayload::Snapshot(snapshot) => Some((snapshot, cached)),
            _ => None,
        }
    }

    /// The Host's business settings (owner only), with the run they were read from.
    pub fn settings(&self) -> Option<(&HostSettingsSnapshot, &Epoch)> {
        let (snapshot, cached) = self.snapshot()?;
        Some((snapshot.settings.as_ref()?, &cached.identity.epoch))
    }

    /// Whether anything shown may be out of date.
    #[cfg(test)]
    pub fn is_stale(&self) -> bool {
        self.resources.values().any(|cached| cached.stale)
    }

    /// What the client re-read; `None`: it holds nothing for `key` (a first read failed).
    fn store(&mut self, key: ResourceKey, cached: Option<CachedResource>) {
        match cached {
            Some(cached) => {
                self.resources.insert(key, cached);
            }
            None => {
                if let Some(kept) = self.resources.get_mut(&key) {
                    kept.stale = true;
                }
            }
        }
    }

    /// No longer watched: nothing keeps it current.
    fn remove(&mut self, key: &ResourceKey) {
        self.resources.remove(key);
    }

    fn clear_source_projections(&mut self) {
        self.remove(&ResourceKey::Global(GlobalResource::Attention));
        let Some(root) = self
            .resources
            .get_mut(&ResourceKey::Global(GlobalResource::Root))
        else {
            return;
        };
        let ClientReplyPayload::Snapshot(snapshot) = root.payload.as_ref() else {
            return;
        };
        // Keep the independent fields without cloning the old session or attention lists.
        root.payload = Arc::new(ClientReplyPayload::Snapshot(Box::new(DesktopSnapshot {
            identity: snapshot.identity.clone(),
            revision: snapshot.revision,
            projects: snapshot.projects.clone(),
            settings: snapshot.settings.clone(),
            sessions: Vec::new(),
            attention: Vec::new(),
            next_cursor: None,
            history_groups: Vec::new(),
            history_has_more: false,
        })));
        root.stale = true;
        root.error = None;
    }

    /// Disconnected or a new Host run: kept for reading, shown as possibly out of date
    /// until the client re-reads it.
    fn mark_stale(&mut self) {
        for cached in self.resources.values_mut() {
            cached.stale = true;
        }
    }
}

/// Latest on-demand resource metrics read from a Host.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostMetricsState {
    pub latest: Option<meerkat_protocol::view::HostMetricsView>,
    pub in_flight: bool,
    pub error: Option<String>,
}

/// One active local loopback port forward targeting a remote Host's loopback port (RM-001).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivePortForward {
    pub remote_port: u16,
    pub local_port: u16,
    pub remapped: bool,
}

/// One Host the desktop uses.
#[derive(Clone, Debug)]
pub struct HostSlot {
    pub host_id: HostId,
    pub client: ClientSession,
    pub connection_state: ConnectionState,
    pub read_model: ReadModel,
    /// Why the connection last dropped, while it is not back.
    pub disconnected: Option<String>,
    /// Why the Host refused the last watch it refused (its resources are not watched).
    pub watch_error: Option<String>,
    /// Set when this desktop stopped the Host; cleared when it connects again. Nobody here
    /// can start a remote Host.
    pub stopped_here: bool,
    /// What an owner here manages of the Host over the protocol.
    pub manage: RemoteManage,
    /// Latest on-demand resource metrics read for this Host.
    pub host_metrics: HostMetricsState,
    /// Active local TCP port forwards to this remote Host's loopback services.
    pub port_forwards: Vec<ActivePortForward>,
    /// Last port-forward start error for this Host, cleared on next update.
    pub port_forward_error: Option<String>,
    /// What the latest connection's device handshake said of the Host's computer: its
    /// name and addresses. Remote Hosts only; kept while it reconnects.
    pub machine: Option<HostMachine>,
    /// Startup usage reads still awaiting a final result. None until the first prefetch.
    usage_prefetch: Option<Vec<ResourceKey>>,
    /// What State watches beyond the defaults every client watches ([`Hosts::watch`]).
    watched: Vec<ResourceKey>,
    /// How many of State's areas hold each key watched: it is unwatched when the last lets go.
    holds: HashMap<ResourceKey, usize>,
    /// Last rendered resources of open tabs, retained without background subscriptions.
    retained: Vec<ResourceKey>,
}

fn usage_read_finished(cached: Option<&CachedResource>) -> bool {
    use meerkat_protocol::view::AccountUsageState;
    match cached {
        Some(cached) if cached.error.is_none() => match cached.payload.as_ref() {
            ClientReplyPayload::AccountUsage(view) => matches!(
                view.state,
                AccountUsageState::Ready | AccountUsageState::Failed
            ),
            _ => true,
        },
        _ => true,
    }
}

impl HostSlot {
    pub(crate) fn live_snapshot(&self) -> Option<&DesktopSnapshot> {
        if self.connection_state != ConnectionState::Connected {
            return None;
        }
        let (snapshot, cached) = self.read_model.snapshot()?;
        (!cached.stale && &cached.identity.epoch == self.client.epoch()).then_some(snapshot)
    }

    /// Inactive tab snapshots do not make the current live view stale. When that tab
    /// becomes watched again, its snapshot remains stale until the fresh read arrives.
    #[cfg(test)]
    pub fn watched_data_stale(&self) -> bool {
        self.read_model
            .resources
            .iter()
            .any(|(key, cached)| self.keeps(key) && cached.stale)
    }

    /// Resources watched beyond the defaults, in the order asked.
    pub fn watched(&self) -> &[ResourceKey] {
        &self.watched
    }

    /// Whether a re-read of `key` still belongs in the read model: one already on its way
    /// when its watch went is dropped.
    fn keeps(&self, key: &ResourceKey) -> bool {
        worker::is_default_watch(key) || self.watched.contains(key)
    }
}

/// What an owner can ask of a remote Host's service. Starting it and upgrading it are not
/// among them: nobody is there to start it, and upgrading a remote Host is not implemented.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteMaintenance {
    Stop,
    Restart,
}

/// How a remote maintenance ended, from the Host worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MaintenanceOutcome {
    /// The Host accepted the commit; it exits (and a managed Host comes back on restart).
    Done,
    /// Work keeps the Host busy (its own words); nothing was changed.
    Busy(Vec<String>),
    Failed(String),
    /// The Host does not run under a service manager, so it cannot restart itself.
    NotSupervised,
}

/// Why an auto-start call got no answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutoStartNote {
    /// Another service call was in flight on the Host: try again later.
    TryLater,
    Failed(String),
}

/// An owner's management of one remote Host, as the Hosts page shows it. Reset whenever the
/// Host connects.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemoteManage {
    /// A stop or restart on its way to the Host.
    pub working: Option<RemoteMaintenance>,
    /// Busy: what was asked and what keeps the Host busy; the user decides.
    pub busy: Option<(RemoteMaintenance, Vec<String>)>,
    pub failed: Option<String>,
    /// The Host accepted a restart and is coming back.
    pub restarting: bool,
    /// The Host says it is not under a service manager; `None` until it said.
    pub supervised: Option<bool>,
    /// Start at login, as the Host last said; read once per connection.
    pub auto_start: Option<bool>,
    pub auto_start_note: Option<AutoStartNote>,
}

/// A request State queued, to match its outcome with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Ticket(pub u64);

/// What a Host's client reported, with the resources it re-read already attached: State
/// has no client to ask.
#[derive(Clone, Debug)]
// `Connected` carries the whole welcome, sent once per connection; boxing it only moves
// the cost into every consumer and test.
#[allow(clippy::large_enum_variant)]
pub enum ClientUpdate {
    Path(meerkat_client::HostRoute),
    Connected {
        welcome: ServiceWelcome,
        machine: Option<HostMachine>,
        restarted: bool,
    },
    Changed {
        resources: Vec<(ResourceKey, Option<CachedResource>)>,
        source_filter: SessionSourceFilter,
    },
    /// The requests in flight then end on their own [`HostReply`]s.
    Disconnected {
        reason: String,
    },
    Incompatible {
        reason: String,
    },
    /// The Host refused this device (revoked, or not the paired key): the client stopped;
    /// only pairing again brings it back.
    Unauthorized {
        reason: String,
    },
    /// The Host or the client refused to watch `keys` (beyond a passing disconnect): they
    /// are not watched.
    WatchFailed {
        keys: Vec<ResourceKey>,
        reason: String,
    },
}

#[cfg(test)]
impl ClientUpdate {
    pub(crate) fn changed(resources: Vec<(ResourceKey, Option<CachedResource>)>) -> Self {
        Self::Changed {
            resources,
            source_filter: SessionSourceFilter::default(),
        }
    }
}

/// How a request State queued ended.
#[derive(Clone, Debug)]
pub enum HostReply {
    Done(Result<ClientReply, ClientError>),
    /// After an unknown outcome: what the Host knows of that input in the same run.
    LookedUp(Result<InputRecord, ClientError>),
}

/// A pairing asked of the worker: the Host's pairing string (its QR code's text), an
/// address typed beside it (only when the link's are not enough) and the relay to reach it
/// through when its addresses do not answer. Debug leaves the link (its one-time code) out.
#[derive(Clone, PartialEq, Eq)]
pub struct PairRequest {
    pub link: String,
    pub address: Option<String>,
    pub relay: Option<String>,
    pub known: Vec<meerkat_client::pairing_link::PeerHostRecord>,
}

impl std::fmt::Debug for PairRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairRequest")
            .field("link", &"<redacted>")
            .field("address", &self.address)
            .field("relay", &self.relay)
            .finish()
    }
}

/// What the worker reports of remote Hosts besides their clients' events.
// Pair completion carries one public record, once per pairing, like Connected's welcome.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug)]
pub enum RemoteHostEvent {
    /// Stable public network identity, available before consuming an invitation.
    EndpointIdentity(String),
    /// Paired, and the Host authenticated the new credentials: the record to save.
    Paired(RemoteHostConfig),
    DiscoveredRoute {
        host_id: HostId,
        route: meerkat_client::DiscoveredRoute,
    },
    PairFailed(String),
    /// A first connection did not come up; `retrying` unless the Host refused this device or
    /// is incompatible.
    ConnectFailed {
        host_id: HostId,
        error: ClientError,
        retrying: bool,
    },
}

/// Where the last pairing asked from Settings stands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum RemotePairing {
    #[default]
    Idle,
    Working,
    Failed(String),
    Paired(HostId),
    /// The link was this machine's own Host: it is shown already, not added twice.
    SameAsLocal,
}

/// A saved remote Host before its client first connects; then its slot says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteLink {
    Connecting,
    Failed {
        reason: String,
        retrying: bool,
    },
    /// The Host (or its relay) no longer accepts this device: only pairing again helps.
    Unauthorized(String),
}

/// What State asks of the Host worker.
// A handful wait between frames at most, and each goes to the worker at once: boxing the
// operation would only add an allocation per request.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum WorkerCommand {
    SetSessionSourceFilter(SessionSourceFilter),
    SetHistoryQuery(HostId, HistoryQuery),
    Setup(LocalSetupAction),
    Operation {
        host_id: HostId,
        ticket: Ticket,
        operation: ClientOperation,
        /// The run the operation was composed for; another run refuses it unsent.
        basis: Option<Epoch>,
        request_id: Option<String>,
    },
    /// Keeps `keys` of Host `host_id` read as they change, as one watch: across reconnects
    /// and new Host runs, and from the moment the Host is connected when it is not.
    Watch {
        host_id: HostId,
        keys: Vec<ResourceKey>,
    },
    /// Stops keeping `keys` read; what else their watches held stays watched.
    Unwatch {
        host_id: HostId,
        keys: Vec<ResourceKey>,
    },
    /// Pairs this desktop with a remote Host.
    PreparePeerIdentity,
    Pair(PairRequest),
    /// Keeps a client to a saved remote Host, connecting (and retrying) until it is up.
    ConnectRemote(RemoteHostConfig),
    ResetConfiguration(std::path::PathBuf, u64),
    /// Connects a saved remote Host anew as its record now says, closing the client it has:
    /// how it is reached changed.
    ReconnectRemote(RemoteHostConfig),
    /// Drops the remote Host's client; the Host itself is not asked anything.
    ForgetRemote(HostId),
    /// Stops connecting to a remote Host and closes its client, keeping what it watches
    /// for when it is connected again.
    DisconnectRemote(HostId),
    /// Drops the client to this machine's Host service, and one being brought up; the
    /// service is not asked anything and runs on.
    DisconnectLocal,
    /// Stops or restarts a remote Host the owner here manages: prepare, then commit, against
    /// that Host's client. The answer is an `Action::RemoteMaintenance`.
    Maintain {
        host_id: HostId,
        action: RemoteMaintenance,
        cancel_running: bool,
    },
    /// Checks the bundled Host against the installed local Host service; the answer is a
    /// [`ReleaseEvent::BundleChecked`].
    CheckHostRelease,
    /// Stages a bundled or developer-chosen Host program and verifies it.
    AcquireHost(Acquire),
    /// Starts (or reuses) a local loopback port forward to `remote_port` on remote Host `host_id`.
    StartPortForward {
        host_id: HostId,
        remote_port: u16,
        open_url: Option<String>,
    },
    /// Stops an active port forward to `remote_port` on `host_id`.
    StopPortForward {
        host_id: HostId,
        remote_port: u16,
    },
}

/// Where getting a Host program for this machine stands. Nothing here is run before it is
/// bundled, signed, or confirmed by the user.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LocalRelease {
    #[default]
    Unknown,
    Checking,
    UpToDate,
    CheckFailed(CheckFailure),
    Fetching,
    /// A staged file no signed manifest lists: the user decides whether to run it.
    NeedsConfirmation(StagedFile),
    Ready(HostPackage),
    /// A staged package that is not newer than the Host running: it replaces that Host only
    /// on the user's word ([`Hosts::replace_anyway`]).
    NotNewer(HostPackage),
    Failed(String),
}

/// Where a queued request stands, as far as the desktop knows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OperationStatus {
    Queued,
    Replied(Arc<ClientReplyPayload>),
    /// Never reached the Host; safe to ask again.
    NotSent(NotSentReason),
    Failed(OperationFailure),
    /// Reached the Host, reply lost: it may have run. Not sent again.
    Unknown {
        request_id: String,
        epoch: Epoch,
    },
    /// Looked up after an unknown outcome (boxed: the record carries the Host's identity).
    Resolved(Box<InputRecord>),
    /// The lookup did not settle it; it stays unknown.
    Unresolved(String),
    Error(String),
}

#[derive(Clone, Debug)]
pub struct OperationRecord {
    pub host_id: HostId,
    /// What was asked. The windows match outcomes by ticket.
    pub operation: ClientOperation,
    pub status: OperationStatus,
    /// The ID the request went out with, once the worker reports how it ended: what the
    /// Host names a resource it made for the request by (a pairing is its request's ID).
    pub request_id: Option<String>,
}

/// Why State did not queue a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    UnknownHost(HostId),
    /// Not connected: cached data is read-only until it is.
    Offline(ConnectionState),
    /// The Host's settings were not read (yet), so no revision to change them from.
    SettingsUnknown,
    /// Only the Host's owner reads this resource; the slot's connection is not the owner.
    OwnerOnly(ResourceKey),
    /// Nothing reads this resource whole, so it cannot be watched ([`watch_read`]).
    Unwatchable(ResourceKey),
}

/// Every Host slot, local setup, and the requests on their way.
#[derive(Debug, Default)]
pub struct Hosts {
    policy: LocalHostPolicy,
    pub local_setup: LocalSetup,
    local_id: Option<HostId>,
    slots: BTreeMap<HostId, HostSlot>,
    commands: Vec<WorkerCommand>,
    source_filter: SessionSourceFilter,
    next_ticket: u64,
    operations: BTreeMap<Ticket, OperationRecord>,
    /// Auto-start calls on remote Hosts on their way, to match their replies with.
    auto_start_asks: HashMap<Ticket, HostId>,
    /// On-demand resource metrics requests in flight.
    metrics_asks: HashMap<Ticket, HostId>,
    /// The last request State refused to queue.
    pub refused: Option<Refusal>,
    /// Start at login as the manager last reported it.
    pub auto_start: Option<Result<bool, String>>,
    /// Saved remote Hosts, in the order added.
    remotes: Vec<RemoteHostConfig>,
    pub endpoint_identity: Option<String>,
    /// A saved remote Host's first connection, until its slot exists.
    links: HashMap<HostId, RemoteLink>,
    pairing: RemotePairing,
    /// The Host Settings' Host pages manage when not this machine's.
    settings_choice: Option<HostId>,
    /// Getting a Host program for this machine.
    pub release: LocalRelease,
    /// The check at startup was asked for: once per desktop run.
    release_checked: bool,
    /// No check at startup (development builds): only the buttons ask for releases.
    no_startup_check: bool,
    /// How the last install or update ended, until the next change is asked.
    pub last_update: Option<LocalUpdate>,
    /// A package the user asked for (a click on install, update or a file) is applied as
    /// soon as it is ready; cleared once applied, declined or failed.
    apply_when_ready: bool,
    /// First-use acquisition may only install a missing service, never upgrade one that appeared.
    prepare_install_only: bool,
    /// What the local setup showed when the change now under way (or refused as busy)
    /// was asked: where "cancel" on a busy Host goes back to.
    before_change: Option<LocalSetup>,
    /// How a development build runs this instance's Host in a terminal, told while none
    /// answers ([`crate::host_setup::dev_command`]); `None` in a release build.
    pub dev_command: Option<String>,
}

/// What the last install or update did to the Host program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocalUpdate {
    Upgraded { from: String, to: String },
    AlreadyCurrent,
}

impl Hosts {
    /// At startup: brings the local Host up, unless only remote Hosts are used.
    pub fn start(&mut self, policy: LocalHostPolicy) {
        self.policy = policy;
        match policy {
            LocalHostPolicy::RemoteOnly => self.local_setup = LocalSetup::Skipped,
            LocalHostPolicy::Managed => self.setup(LocalSetupAction::Connect),
        }
    }

    /// Whether this machine's Host service is used: off, its client goes (the service runs
    /// on, with its tasks) and its slot with it; on, it is brought up as at startup. A
    /// saved remote record of the same Host is then reached over the network.
    pub fn use_local(&mut self, used: bool) {
        match (used, self.policy) {
            (true, LocalHostPolicy::RemoteOnly) => {
                self.policy = LocalHostPolicy::Managed;
                self.local_setup = LocalSetup::NotStarted;
                self.setup(LocalSetupAction::Connect);
            }
            (false, LocalHostPolicy::Managed) => {
                self.policy = LocalHostPolicy::RemoteOnly;
                self.local_setup = LocalSetup::Skipped;
                self.auto_start = None;
                self.commands.push(WorkerCommand::DisconnectLocal);
                if let Some(id) = self.local_id.take() {
                    self.slots.remove(&id);
                    if let Some(remote) = self
                        .remotes
                        .iter()
                        .find(|remote| remote.host_id == id.as_str() && !remote.disconnected)
                        .cloned()
                    {
                        self.links.insert(id, RemoteLink::Connecting);
                        self.commands.push(WorkerCommand::ConnectRemote(remote));
                    }
                }
            }
            _ => {}
        }
    }

    /// Asks about the local service's installation. Nothing local is touched when only
    /// remote Hosts are used; one bring-up runs at a time and a connected Host is not set
    /// up again (an incompatible or failed one only on this explicit ask).
    pub fn setup(&mut self, action: LocalSetupAction) {
        if self.policy == LocalHostPolicy::RemoteOnly {
            return;
        }
        let step = match &action {
            LocalSetupAction::Connect | LocalSetupAction::Start => SetupStep::Connecting,
            LocalSetupAction::SetAutoStart(_) => {
                self.commands.push(WorkerCommand::Setup(action));
                return;
            }
            LocalSetupAction::Install(_) => SetupStep::Installing,
            LocalSetupAction::Upgrade { .. } | LocalSetupAction::Replace(_) => SetupStep::Updating,
            LocalSetupAction::Stop { .. } | LocalSetupAction::Restart { .. } => SetupStep::Stopping,
        };
        // An OS stop, which cancels work without a lease, is only for a Host of an older
        // protocol revision.
        if let LocalSetupAction::Replace(_) = &action
            && !self.host_is_older()
        {
            return;
        }
        // One change at a time; a connected Host is not connected again.
        let busy = matches!(self.local_setup, LocalSetup::Working(_))
            || (action == LocalSetupAction::Connect
                && matches!(self.local_setup, LocalSetup::Ready { .. }));
        if busy {
            return;
        }
        self.last_update = None;
        // A busy Host being asked again keeps the state before the first ask.
        if !matches!(self.local_setup, LocalSetup::Busy { .. }) {
            self.before_change = Some(self.local_setup.clone());
        }
        self.local_setup = LocalSetup::Working(step);
        self.commands.push(WorkerCommand::Setup(action));
    }

    /// Whether the Host that did not match answers with an older protocol revision than
    /// this desktop speaks: only that one may be replaced.
    pub fn host_is_older(&self) -> bool {
        matches!(
            self.local_setup,
            LocalSetup::Mismatch { host_revision, .. }
                if host_revision < meerkat_protocol::view::ProtocolRevision::CURRENT.0
        )
    }

    /// The user left a busy Host as it is: back to what was shown before it was asked
    /// (connected stays connected; nothing reconnects).
    pub fn cancel_busy(&mut self) {
        if !matches!(self.local_setup, LocalSetup::Busy { .. }) {
            return;
        }
        self.local_setup = self.before_change.take().unwrap_or(LocalSetup::Stopped);
    }

    /// The user chose to cancel the work that keeps the Host busy: the same change is asked
    /// again, cancelling running tasks.
    pub fn force_busy(&mut self) {
        let LocalSetup::Busy { pending, .. } = &self.local_setup else {
            return;
        };
        let action = match pending.clone() {
            Pending::Upgrade(package) => LocalSetupAction::Upgrade {
                package,
                cancel_running: true,
            },
            Pending::Stop => LocalSetupAction::Stop {
                cancel_running: true,
            },
            Pending::Restart => LocalSetupAction::Restart {
                cancel_running: true,
            },
        };
        self.setup(action);
    }

    /// The version the local Host reported in its handshake (never read from a file).
    pub fn local_version(&self) -> Option<&str> {
        self.local()
            .map(|slot| slot.client.welcome.identity.service_version.as_str())
    }

    /// The local Host's process as its handshake reported it, while connected: a reconnect
    /// reads it again, so a Host the service manager brought back shows its new one.
    pub fn local_process_id(&self) -> Option<u32> {
        self.local()
            .filter(|slot| slot.connection_state == ConnectionState::Connected)?
            .client
            .welcome
            .identity
            .process_id
    }

    /// What applies a staged `package` to the Host as it stands now: install when there is
    /// none, update the one running or stopped, replace one of an older protocol revision.
    /// `None`: nothing can take it (another revision, a failed bring-up, a change under way).
    pub fn package_action(&self, package: &HostPackage) -> Option<LocalSetupAction> {
        match &self.local_setup {
            LocalSetup::NotInstalled
            | LocalSetup::Failed(crate::host_setup::SetupFailure::ExecutableUnavailable(_)) => {
                Some(LocalSetupAction::Install(package.clone()))
            }
            LocalSetup::Ready { .. } | LocalSetup::Stopped => Some(LocalSetupAction::Upgrade {
                package: package.clone(),
                cancel_running: false,
            }),
            LocalSetup::Mismatch { .. } if self.host_is_older() => {
                Some(LocalSetupAction::Replace(package.clone()))
            }
            _ => None,
        }
    }

    /// Whether the check at startup runs, as the worker's release settings say
    /// (`ReleaseEnv::check_at_startup`): on unless set off.
    pub fn set_startup_release_check(&mut self, enabled: bool) {
        self.no_startup_check = !enabled;
    }

    /// Asks once per desktop run, when this machine's Host is connected, whether a newer
    /// signed Host release exists. Remote Hosts are never checked, and nothing is asked when
    /// the startup check is off.
    pub fn check_release_once(&mut self) {
        if self.release_checked || self.no_startup_check || self.policy != LocalHostPolicy::Managed
        {
            return;
        }
        self.release_checked = true;
        self.check_release();
    }

    /// Asks for a bundled Host check now (the Settings button).
    pub fn check_release(&mut self) {
        // Never over a check or acquisition on its way, a file waiting for the user's
        // decision, or a staged package.
        if matches!(
            self.release,
            LocalRelease::Checking
                | LocalRelease::Fetching
                | LocalRelease::NeedsConfirmation(_)
                | LocalRelease::Ready(_)
                | LocalRelease::NotNewer(_)
        ) {
            return;
        }
        self.release = LocalRelease::Checking;
        self.commands.push(WorkerCommand::CheckHostRelease);
    }

    /// First-use preparation is install-only. A Host appearing during acquisition
    /// must be reused rather than silently upgraded or restarted.
    pub fn prepare_bundled(&mut self) {
        let queued = self.commands.len();
        self.acquire(Acquire::Bundled);
        if self.commands.len() > queued {
            self.prepare_install_only = true;
        }
    }

    /// Gets a Host program: downloaded, from a file, or a staged unverified file the user
    /// confirmed.
    pub fn acquire(&mut self, request: Acquire) {
        // One change to the Host at a time: its staging is not touched while one runs.
        if matches!(self.local_setup, LocalSetup::Working(_)) {
            return;
        }
        // Dropping a staged file is not an acquisition: it needs no staging directory of
        // its own, and what is staged is no longer offered.
        if matches!(request, Acquire::Discard(_)) {
            self.apply_when_ready = false;
            if matches!(
                self.release,
                LocalRelease::NeedsConfirmation(_)
                    | LocalRelease::Ready(_)
                    | LocalRelease::NotNewer(_)
            ) {
                self.release = LocalRelease::Unknown;
                self.commands.push(WorkerCommand::AcquireHost(request));
            }
            return;
        }
        // One staging directory at a time: a second acquisition would wipe the first's.
        if matches!(
            self.release,
            LocalRelease::Checking | LocalRelease::Fetching
        ) {
            return;
        }
        self.prepare_install_only = false;
        self.release = LocalRelease::Fetching;
        // The user asked for this program to be installed or updated: when it is ready it
        // is applied, without a second click (an unverified file waits for its own).
        self.apply_when_ready = true;
        self.commands.push(WorkerCommand::AcquireHost(request));
    }

    /// The user confirmed replacing the Host with a staged package that is not newer than
    /// the one running: it goes on as any other update (busy check included).
    pub fn replace_anyway(&mut self) {
        let LocalRelease::NotNewer(package) = &self.release else {
            return;
        };
        let package = package.clone();
        self.release = LocalRelease::Ready(package.clone());
        if let Some(action) = self.package_action(&package) {
            self.setup(action);
        }
    }

    /// Applies a package the user asked for as soon as it is ready: an update to a version
    /// that is not newer than the Host running waits for the user's word first.
    fn apply_ready(&mut self, package: HostPackage) {
        if std::mem::take(&mut self.prepare_install_only)
            && !matches!(self.local_setup, LocalSetup::NotInstalled)
        {
            self.release = LocalRelease::Unknown;
            self.commands
                .push(WorkerCommand::AcquireHost(Acquire::Discard(package.staged)));
            return;
        }
        let Some(action) = self.package_action(&package) else {
            return;
        };
        if package.staged.verification == crate::host_package::Verification::Bundled {
            if let (Some(running), Some(offered)) = (
                self.local_version().and_then(HostVersion::parse),
                HostVersion::parse(&package.version),
            ) && offered < running
            {
                self.commands
                    .push(WorkerCommand::AcquireHost(Acquire::Discard(package.staged)));
                self.release = LocalRelease::UpToDate;
                return;
            }
        } else if matches!(action, LocalSetupAction::Upgrade { .. })
            && !self.newer_than_running(&package.version)
        {
            self.release = LocalRelease::NotNewer(package);
            return;
        }
        self.setup(action);
    }

    /// What the worker reported of a release check or acquisition.
    /// An outcome that does not match what is under way (a late check, say) is dropped.
    pub fn on_release(&mut self, event: ReleaseEvent) {
        if matches!(event, ReleaseEvent::Discarded) {
            return;
        }
        let expected = match event {
            ReleaseEvent::BundleChecked(_) => matches!(self.release, LocalRelease::Checking),
            _ => matches!(self.release, LocalRelease::Fetching),
        };
        if !expected {
            return;
        }
        self.release = match event {
            ReleaseEvent::BundleChecked(Ok(Some(package))) => LocalRelease::Ready(package),
            ReleaseEvent::BundleChecked(Ok(None)) => LocalRelease::UpToDate,
            ReleaseEvent::BundleChecked(Err(error)) => LocalRelease::CheckFailed(error),
            ReleaseEvent::NeedsConfirmation(staged) => LocalRelease::NeedsConfirmation(staged),
            ReleaseEvent::Ready(package) => LocalRelease::Ready(package),
            ReleaseEvent::Failed(error) => {
                self.apply_when_ready = false;
                LocalRelease::Failed(error)
            }
            ReleaseEvent::Discarded => return,
        };
        if let LocalRelease::Ready(package) = &self.release
            && std::mem::take(&mut self.apply_when_ready)
        {
            self.apply_ready(package.clone());
        }
    }

    /// Whether `version` is newer than the local Host service's handshake version (an
    /// unreadable offer is not; a Host whose version is unreadable or unknown counts as
    /// older).
    fn newer_than_running(&self, version: &str) -> bool {
        let Some(offered) = HostVersion::parse(version) else {
            return false;
        };
        let running = self
            .local()
            .and_then(|slot| HostVersion::parse(&slot.client.welcome.identity.service_version));
        running.is_none_or(|running| offered > running)
    }

    pub fn slot(&self, host_id: &HostId) -> Option<&HostSlot> {
        self.slots.get(host_id)
    }

    /// The Hosts the window lists, each connected at least once: this machine's while its
    /// service is used, then the saved remote ones in the order added.
    pub fn listed(&self) -> impl Iterator<Item = &HostSlot> {
        let local = self
            .local_id
            .as_ref()
            .filter(|_| self.policy == LocalHostPolicy::Managed)
            .and_then(|id| self.slots.get(id));
        let remotes = self.remotes.iter().filter_map(|remote| {
            let id = HostId::new(remote.host_id.clone()).ok()?;
            (self.local_id.as_ref() != Some(&id))
                .then(|| self.slots.get(&id))
                .flatten()
        });
        local.into_iter().chain(remotes)
    }

    /// The Host Settings' Host pages manage: the one chosen (nothing while it is not
    /// connected), else this machine's, else the first listed.
    pub fn settings_host(&self) -> Option<&HostSlot> {
        if let Some(id) = &self.settings_choice {
            return self.slots.get(id);
        }
        self.local().or_else(|| self.listed().next())
    }

    /// The Host chosen for Settings, `None` for this machine's.
    pub fn chosen(&self) -> Option<&HostId> {
        self.settings_choice.as_ref()
    }

    /// Settings manage `host_id` (a saved remote Host), or this machine's Host for `None`.
    pub fn choose_settings_host(&mut self, host_id: Option<HostId>) {
        self.settings_choice = host_id.filter(|id| self.is_remote(id));
    }

    /// Whether `host_id` is a saved remote Host (and not this machine's).
    pub fn is_remote(&self, host_id: &HostId) -> bool {
        self.local_id.as_ref() != Some(host_id)
            && self
                .remotes
                .iter()
                .any(|remote| remote.host_id == host_id.as_str())
    }

    pub fn remotes(&self) -> &[RemoteHostConfig] {
        &self.remotes
    }

    /// Edits what is shown of saved remote Host `host_id` (its names); how it is reached
    /// is changed by pairing again, which reconnects.
    pub fn edit_remote(&mut self, host_id: &HostId, edit: impl FnOnce(&mut RemoteHostConfig)) {
        if let Some(remote) = self
            .remotes
            .iter_mut()
            .find(|remote| remote.host_id == host_id.as_str())
        {
            edit(remote);
        }
    }

    pub fn remote_link(&self, host_id: &HostId) -> Option<&RemoteLink> {
        self.links.get(host_id)
    }

    pub fn pairing(&self) -> &RemotePairing {
        &self.pairing
    }

    /// This machine's Host's ID, once connected.
    pub fn local_id(&self) -> Option<&HostId> {
        self.local_id.as_ref()
    }

    pub fn prepare_peer_identity(&mut self) {
        self.commands.push(WorkerCommand::PreparePeerIdentity);
    }

    pub fn pair(&mut self, request: PairRequest) {
        self.pairing = RemotePairing::Working;
        self.commands.push(WorkerCommand::Pair(request));
    }

    pub fn pair_failed(&mut self, reason: String) {
        self.pairing = RemotePairing::Failed(reason);
    }

    pub fn paired_local(&mut self) {
        self.pairing = RemotePairing::SameAsLocal;
    }

    pub fn paired(&mut self, host_id: HostId) {
        self.pairing = RemotePairing::Paired(host_id);
    }

    pub fn reset_configuration(&mut self, path: std::path::PathBuf, generation: u64) {
        self.commands
            .push(WorkerCommand::ResetConfiguration(path, generation));
    }

    /// Keep a client to a saved (or newly paired) Host unless disconnected here.
    pub fn connect_remote(&mut self, remote: RemoteHostConfig) {
        let Ok(host_id) = HostId::new(remote.host_id.clone()) else {
            return;
        };
        match self
            .remotes
            .iter_mut()
            .find(|known| known.host_id == remote.host_id)
        {
            Some(known) => *known = remote.clone(),
            None => self.remotes.push(remote.clone()),
        }
        if remote.disconnected {
            return;
        }
        if !self.slots.contains_key(&host_id) {
            self.links.insert(host_id, RemoteLink::Connecting);
        }
        self.commands.push(WorkerCommand::ConnectRemote(remote));
    }

    /// Saved remote Host `remote` is reached another way now: its client is replaced by one
    /// connecting as the record says.
    pub fn reconnect_remote(&mut self, remote: RemoteHostConfig) {
        let Ok(host_id) = HostId::new(remote.host_id.clone()) else {
            return;
        };
        match self
            .remotes
            .iter_mut()
            .find(|known| known.host_id == remote.host_id)
        {
            Some(known) => *known = remote.clone(),
            None => return,
        }
        // Disconnected here: it is reached the new way once connected again.
        if remote.disconnected {
            return;
        }
        match self.slots.get_mut(&host_id) {
            Some(slot) => {
                slot.connection_state = ConnectionState::Reconnecting;
                if let Some(machine) = &mut slot.machine {
                    machine.route = meerkat_client::HostRoute::Unknown;
                }
            }
            None => {
                self.links.insert(host_id, RemoteLink::Connecting);
            }
        }
        self.commands.push(WorkerCommand::ReconnectRemote(remote));
    }

    /// Whether saved remote Host `host_id` was disconnected here by the user.
    pub fn remote_disconnected(&self, host_id: &HostId) -> bool {
        self.remotes
            .iter()
            .any(|remote| remote.host_id == host_id.as_str() && remote.disconnected)
    }

    /// The user disconnects saved remote Host `host_id` here: its client closes and none
    /// is tried again until [`connect_again`](Self::connect_again); what it showed stays,
    /// offline, and its pairing with it.
    pub fn disconnect_remote(&mut self, host_id: &HostId) {
        if !self.is_remote(host_id) {
            return;
        }
        let Some(remote) = self
            .remotes
            .iter_mut()
            .find(|remote| remote.host_id == host_id.as_str() && !remote.disconnected)
        else {
            return;
        };
        remote.disconnected = true;
        self.links.remove(host_id);
        if let Some(slot) = self.slots.get_mut(host_id) {
            if let Some(machine) = &mut slot.machine {
                machine.route = meerkat_client::HostRoute::Unknown;
            }
            slot.connection_state = ConnectionState::Closed;
            slot.disconnected = None;
            slot.read_model.mark_stale();
        }
        self.commands
            .push(WorkerCommand::DisconnectRemote(host_id.clone()));
    }

    /// Connects a remote Host the user disconnected here, as at startup.
    pub fn connect_again(&mut self, host_id: &HostId) {
        let Some(remote) = self
            .remotes
            .iter_mut()
            .find(|remote| remote.host_id == host_id.as_str() && remote.disconnected)
        else {
            return;
        };
        remote.disconnected = false;
        let remote = remote.clone();
        if let Some(slot) = self.slots.get_mut(host_id) {
            slot.connection_state = ConnectionState::Reconnecting;
        }
        self.connect_remote(remote);
    }

    /// A first connection that did not come up.
    pub fn remote_failed(&mut self, host_id: HostId, error: ClientError, retrying: bool) {
        if !self
            .remotes
            .iter()
            .any(|remote| remote.host_id == host_id.as_str())
            || self.remote_disconnected(&host_id)
        {
            return;
        }
        let link = match error {
            ClientError::Unauthorized(reason) => RemoteLink::Unauthorized(reason),
            error => RemoteLink::Failed {
                reason: error.to_string(),
                retrying,
            },
        };
        self.links.insert(host_id, link);
    }

    /// Forgets a saved remote Host: its client, slot and what it showed.
    pub fn forget_remote(&mut self, host_id: &HostId) {
        self.remotes
            .retain(|remote| remote.host_id != host_id.as_str());
        self.links.remove(host_id);
        if self.settings_choice.as_ref() == Some(host_id) {
            self.settings_choice = None;
        }
        if self.local_id.as_ref() != Some(host_id) {
            self.slots.remove(host_id);
            self.operations
                .retain(|_, record| record.host_id != *host_id);
        }
        self.commands
            .push(WorkerCommand::ForgetRemote(host_id.clone()));
    }

    /// This machine's Host, once connected.
    pub fn local(&self) -> Option<&HostSlot> {
        self.slot(self.local_id.as_ref()?)
    }

    /// Drop a completed request after its consumer has processed the payload.
    pub(crate) fn forget_operation(&mut self, ticket: Ticket) {
        self.operations.remove(&ticket);
    }

    pub fn operation(&self, ticket: Ticket) -> Option<&OperationRecord> {
        self.operations.get(&ticket)
    }

    /// Whether the picker is still waiting for a model write from the configuration it shows.
    pub fn model_change_pending(
        &self,
        host: &HostId,
        session: &SessionAddress,
        revision: u64,
    ) -> bool {
        self.operations.values().rev().any(|record| {
            record.host_id == *host
                && record.status == OperationStatus::Queued
                && matches!(
                    &record.operation,
                    ClientOperation::SetModel { session: target, expected_revision, .. }
                        if target == session && *expected_revision == revision
                )
        })
    }

    pub fn set_session_source_filter(&mut self, filter: SessionSourceFilter) {
        if self.source_filter == filter {
            return;
        }
        self.source_filter = filter;
        for slot in self.slots.values_mut() {
            slot.read_model.clear_source_projections();
        }
        self.commands
            .push(WorkerCommand::SetSessionSourceFilter(filter));
    }

    /// What the worker is to do, in order; the app hands it over.
    pub fn take_commands(&mut self) -> Vec<WorkerCommand> {
        std::mem::take(&mut self.commands)
    }

    /// Whether [`take_commands`](Self::take_commands) would yield anything.
    #[cfg(test)]
    pub fn has_commands(&self) -> bool {
        !self.commands.is_empty()
    }

    pub fn on_setup(&mut self, event: LocalSetupEvent) {
        // A bring-up that ended after this machine's service was turned off: its client
        // went (the worker drops it), and nothing of it is shown.
        if self.policy == LocalHostPolicy::RemoteOnly {
            return;
        }
        match event {
            LocalSetupEvent::Progress(step) => {
                if matches!(self.local_setup, LocalSetup::Working(_)) {
                    self.local_setup = LocalSetup::Working(step);
                }
            }
            LocalSetupEvent::Connected {
                welcome,
                installed,
                started,
            } => {
                let host_id = welcome.identity.host_id.clone();
                self.connected(welcome, None, false);
                self.local_id = Some(host_id.clone());
                self.local_setup = LocalSetup::Ready {
                    host_id,
                    installed,
                    started,
                };
            }
            LocalSetupEvent::Failed(failure) => self.local_setup = LocalSetup::Failed(failure),
            LocalSetupEvent::Incompatible(reason) => {
                self.local_setup = LocalSetup::Incompatible(reason)
            }
            LocalSetupEvent::NotInstalled => self.local_setup = LocalSetup::NotInstalled,
            // A Host came up that the desktop did not start: brought up as at startup,
            // unless something else is under way or connected already.
            LocalSetupEvent::Appeared => {
                if matches!(
                    self.local_setup,
                    LocalSetup::NotInstalled | LocalSetup::Stopped
                ) {
                    self.setup(LocalSetupAction::Connect);
                }
            }
            LocalSetupEvent::Stopped => {
                self.local_setup = LocalSetup::Stopped;
                // Its client is gone with it: the slot is offline, not reconnecting.
                if let Some(slot) = self.local_id.clone().and_then(|id| self.slots.get_mut(&id)) {
                    slot.connection_state = ConnectionState::Closed;
                    slot.disconnected = Some("the Host was stopped".into());
                    slot.read_model.mark_stale();
                }
            }
            LocalSetupEvent::Mismatch {
                host_revision,
                host_version,
            } => {
                self.local_setup = LocalSetup::Mismatch {
                    host_revision,
                    host_version,
                }
            }
            LocalSetupEvent::Busy { pending, reasons } => {
                self.local_setup = LocalSetup::Busy { pending, reasons }
            }
            LocalSetupEvent::Upgraded { from, to } => {
                self.last_update = Some(LocalUpdate::Upgraded { from, to })
            }
            LocalSetupEvent::AlreadyCurrent => self.last_update = Some(LocalUpdate::AlreadyCurrent),
            LocalSetupEvent::PackageConsumed(consumed) => {
                // What was staged is in the service now: it is the newest there is. Another
                // package staged since stays offered.
                if let (LocalRelease::Ready(package), Some(consumed)) = (&self.release, consumed)
                    && package.staged == consumed
                {
                    self.release = LocalRelease::UpToDate;
                }
            }
            LocalSetupEvent::AutoStart(result) => self.auto_start = Some(result),
        }
    }

    /// A connection's handshake: the slot is made, or brought back to this run.
    fn connected(
        &mut self,
        welcome: ServiceWelcome,
        machine: Option<HostMachine>,
        restarted: bool,
    ) {
        let host_id = welcome.identity.host_id.clone();
        self.links.remove(&host_id);
        let client = ClientSession { welcome };
        match self.slots.get_mut(&host_id) {
            Some(slot) => {
                // Account usage belongs to the authenticated connection that read it.
                slot.read_model
                    .resources
                    .retain(|key, _| !matches!(key, ResourceKey::AccountUsage(_)));
                if restarted || slot.client.epoch() != client.epoch() {
                    slot.read_model.mark_stale();
                }
                slot.client = client;
                slot.connection_state = ConnectionState::Connected;
                slot.disconnected = None;
                // Back (started there, or restarted): what was true of the last run is not.
                slot.stopped_here = false;
                slot.manage = RemoteManage::default();
                slot.host_metrics = HostMetricsState::default();
                slot.machine = machine;
            }
            None => {
                self.slots.insert(
                    host_id.clone(),
                    HostSlot {
                        host_id: host_id.clone(),
                        client,
                        connection_state: ConnectionState::Connected,
                        read_model: ReadModel::default(),
                        disconnected: None,
                        watch_error: None,
                        stopped_here: false,
                        manage: RemoteManage::default(),
                        host_metrics: HostMetricsState::default(),
                        port_forwards: Vec::new(),
                        port_forward_error: None,
                        machine,
                        usage_prefetch: None,
                        watched: Vec::new(),
                        holds: HashMap::new(),
                        retained: Vec::new(),
                    },
                );
            }
        }
        // Read once per connection, not polled.
        let owner = self.slots[&host_id].client.role() == DeviceRole::Owner;
        if owner && self.is_remote(&host_id) {
            self.ask_auto_start(
                &host_id,
                ClientOperation::Service(ServiceOperation::ReadAutoStart),
            );
        }
    }

    fn ask_auto_start(&mut self, host_id: &HostId, operation: ClientOperation) {
        if let Ok(ticket) = self.submit(host_id, operation) {
            self.auto_start_asks.insert(ticket, host_id.clone());
        }
    }

    /// Whether this desktop manages `host_id`'s service: a remote Host it is the owner of.
    pub fn manages(&self, host_id: &HostId) -> bool {
        self.is_remote(host_id)
            && self
                .slots
                .get(host_id)
                .is_some_and(|slot| slot.client.role() == DeviceRole::Owner)
    }

    /// Asks the remote Host to stop or restart (after it finishes what it was doing, unless
    /// `cancel_running`). Nothing happens when this desktop does not manage it, it is not
    /// connected, or a change is already on its way.
    pub fn maintain(&mut self, host_id: &HostId, action: RemoteMaintenance, cancel_running: bool) {
        if !self.manages(host_id) || self.online(host_id).is_err() {
            return;
        }
        let Some(slot) = self.slots.get_mut(host_id) else {
            return;
        };
        if slot.manage.working.is_some() {
            return;
        }
        if action == RemoteMaintenance::Restart && slot.manage.supervised == Some(false) {
            return;
        }
        slot.manage.working = Some(action);
        slot.manage.busy = None;
        slot.manage.failed = None;
        self.commands.push(WorkerCommand::Maintain {
            host_id: host_id.clone(),
            action,
            cancel_running,
        });
    }

    /// The user leaves a busy remote Host as it is.
    pub fn dismiss_remote_busy(&mut self, host_id: &HostId) {
        if let Some(slot) = self.slots.get_mut(host_id) {
            slot.manage.busy = None;
        }
    }

    /// The user chose to cancel the work keeping a remote Host busy: asked again.
    pub fn force_remote_busy(&mut self, host_id: &HostId) {
        let Some((action, _)) = self
            .slots
            .get_mut(host_id)
            .and_then(|slot| slot.manage.busy.take())
        else {
            return;
        };
        self.maintain(host_id, action, true);
    }

    /// How a stop or restart of a remote Host ended.
    pub fn on_maintenance(&mut self, host_id: &HostId, outcome: MaintenanceOutcome) {
        let Some(slot) = self.slots.get_mut(host_id) else {
            return;
        };
        let Some(action) = slot.manage.working.take() else {
            return;
        };
        match outcome {
            MaintenanceOutcome::Done => match action {
                RemoteMaintenance::Stop => slot.stopped_here = true,
                RemoteMaintenance::Restart => slot.manage.restarting = true,
            },
            MaintenanceOutcome::Busy(reasons) => slot.manage.busy = Some((action, reasons)),
            MaintenanceOutcome::Failed(reason) => slot.manage.failed = Some(reason),
            MaintenanceOutcome::NotSupervised => slot.manage.supervised = Some(false),
        }
    }

    /// Start at login on or off for a remote Host this desktop manages.
    pub fn set_remote_auto_start(&mut self, host_id: &HostId, enabled: bool) {
        if !self.manages(host_id) {
            return;
        }
        if let Some(slot) = self.slots.get_mut(host_id) {
            slot.manage.auto_start_note = None;
        }
        self.ask_auto_start(
            host_id,
            ClientOperation::Service(ServiceOperation::SetAutoStart(enabled)),
        );
    }

    /// Whether a connected Host advertises on-demand resource metrics support.
    #[cfg(test)]
    pub fn host_metrics_supported(&self, host_id: &HostId) -> bool {
        self.slots
            .get(host_id)
            .is_some_and(|slot| slot.client.welcome.capabilities.host_metrics)
    }

    #[cfg(test)]
    pub(crate) fn set_host_metrics_supported(&mut self, host_id: &HostId, supported: bool) {
        if let Some(slot) = self.slots.get_mut(host_id) {
            slot.client.welcome.capabilities.host_metrics = supported;
        }
    }

    /// Latest resource metrics state for `host_id`.
    #[cfg(test)]
    pub fn host_metrics(&self, host_id: &HostId) -> Option<&HostMetricsState> {
        self.slots.get(host_id).map(|slot| &slot.host_metrics)
    }

    /// Requests one on-demand resource metrics sample from `host_id`.
    /// Skips offline Hosts, Hosts without the `host_metrics` capability, and Hosts with a
    /// request already in flight.
    pub fn request_host_metrics(&mut self, host_id: &HostId) -> bool {
        let can_ask = self.online(host_id).ok().is_some_and(|slot| {
            slot.client.welcome.capabilities.host_metrics && !slot.host_metrics.in_flight
        });
        if !can_ask {
            return false;
        }
        let Ok(ticket) = self.submit(host_id, ClientOperation::ReadHostMetrics) else {
            return false;
        };
        if let Some(slot) = self.slots.get_mut(host_id) {
            slot.host_metrics.in_flight = true;
        }
        self.metrics_asks.insert(ticket, host_id.clone());
        true
    }

    fn host_metrics_replied(&mut self, host_id: &HostId, status: &OperationStatus) {
        let Some(slot) = self.slots.get_mut(host_id) else {
            return;
        };
        slot.host_metrics.in_flight = false;
        match status {
            OperationStatus::Replied(payload) => {
                if let ClientReplyPayload::HostMetrics(metrics) = payload.as_ref() {
                    slot.host_metrics.latest = Some(**metrics);
                    slot.host_metrics.error = None;
                }
            }
            OperationStatus::Failed(failure) => {
                slot.host_metrics.error = Some(failure.message.clone());
            }
            OperationStatus::NotSent(reason) => {
                slot.host_metrics.error = Some(format!("{reason:?}"));
            }
            OperationStatus::Error(text) => {
                slot.host_metrics.error = Some(text.clone());
            }
            _ => {}
        }
    }

    /// What an auto-start call on a remote Host came to.
    fn auto_start_replied(&mut self, host_id: &HostId, status: &OperationStatus) {
        let Some(slot) = self.slots.get_mut(host_id) else {
            return;
        };
        let manage = &mut slot.manage;
        manage.auto_start_note = None;
        match status {
            OperationStatus::Replied(payload) => {
                if let ClientReplyPayload::AutoStart(enabled) = payload.as_ref() {
                    manage.auto_start = Some(*enabled);
                }
            }
            OperationStatus::Failed(failure) => match failure.code.as_str() {
                "not_supervised" => manage.supervised = Some(false),
                "service_busy" => manage.auto_start_note = Some(AutoStartNote::TryLater),
                _ => manage.auto_start_note = Some(AutoStartNote::Failed(failure.message.clone())),
            },
            OperationStatus::NotSent(reason) => {
                manage.auto_start_note = Some(AutoStartNote::Failed(format!("{reason:?}")))
            }
            OperationStatus::Error(text) => {
                manage.auto_start_note = Some(AutoStartNote::Failed(text.clone()))
            }
            _ => {}
        }
    }

    pub(crate) fn prefetch_account_usage(&mut self, host: &HostId) {
        let Some(slot) = self.slots.get(host) else {
            return;
        };
        if slot.usage_prefetch.is_some() {
            return;
        }
        let keys = crate::state::USAGE_AGENTS.map(ResourceKey::AccountUsage);
        if self.watch(host, keys.to_vec()).is_ok() {
            let slot = self.slots.get_mut(host).expect("watched Host");
            let pending: Vec<_> =
                keys.iter()
                    .filter(|key| {
                        !slot.read_model.get(key).is_some_and(|cached| {
                            !cached.stale && usage_read_finished(Some(cached))
                        })
                    })
                    .cloned()
                    .collect();
            let finished = pending.is_empty();
            slot.usage_prefetch = Some(pending);
            if finished {
                self.unwatch(host, keys.to_vec());
            }
        }
    }

    pub fn on_client(&mut self, host_id: HostId, update: ClientUpdate) {
        let local = self.local_id.as_ref() == Some(&host_id);
        // Disconnected here: what its closed client still sent on its way is not heard.
        if !local && self.remote_disconnected(&host_id) {
            return;
        }
        let slot = match update {
            ClientUpdate::Connected {
                welcome,
                machine,
                restarted,
            } => {
                // A remote Host forgotten while its client came up gets no slot.
                let id = &welcome.identity.host_id;
                if !local
                    && !self
                        .remotes
                        .iter()
                        .any(|remote| remote.host_id == id.as_str())
                {
                    return;
                }
                // Started another way while shown as stopped: it is up.
                if local && self.local_setup == LocalSetup::Stopped {
                    self.local_setup = LocalSetup::Ready {
                        host_id: id.clone(),
                        installed: false,
                        started: false,
                    };
                }
                return self.connected(welcome, machine, restarted);
            }
            _ => match self.slots.get_mut(&host_id) {
                Some(slot) => slot,
                None => return,
            },
        };
        let prefetch_active = slot
            .usage_prefetch
            .as_ref()
            .is_some_and(|pending| !pending.is_empty());
        match update {
            ClientUpdate::Connected { .. } => {}
            ClientUpdate::Path(route) => {
                if slot.connection_state == ConnectionState::Connected {
                    slot.machine
                        .get_or_insert_with(|| meerkat_client::HostMachine {
                            name: String::new(),
                            route: meerkat_client::HostRoute::Unknown,
                        })
                        .route = route;
                }
            }
            ClientUpdate::Changed {
                resources,
                source_filter,
            } => {
                for (key, cached) in resources {
                    let scoped = matches!(
                        key,
                        ResourceKey::Global(GlobalResource::Root | GlobalResource::Attention)
                    );
                    if (!scoped || source_filter == self.source_filter) && slot.keeps(&key) {
                        if let Some(pending) = &mut slot.usage_prefetch
                            && pending.contains(&key)
                            && usage_read_finished(cached.as_ref())
                        {
                            pending.retain(|waiting| waiting != &key);
                        }
                        slot.read_model.store(key, cached);
                    }
                }
            }
            ClientUpdate::WatchFailed { keys, reason } => {
                // Forgotten, so asking again watches them again.
                if let Some(pending) = &mut slot.usage_prefetch
                    && keys.iter().any(|key| pending.contains(key))
                {
                    pending.clear();
                }
                slot.watched.retain(|key| !keys.contains(key));
                slot.holds.retain(|key, _| !keys.contains(key));
                for key in &keys {
                    slot.read_model.remove(key);
                }
                slot.watch_error = Some(reason);
            }
            ClientUpdate::Disconnected { reason } => {
                if !local && let Some(machine) = &mut slot.machine {
                    machine.route = meerkat_client::HostRoute::Unknown;
                }
                slot.connection_state = ConnectionState::Reconnecting;
                slot.disconnected = Some(reason);
                slot.host_metrics.in_flight = false;
                slot.read_model.mark_stale();
            }
            ClientUpdate::Incompatible { reason } => {
                if !local && let Some(machine) = &mut slot.machine {
                    machine.route = meerkat_client::HostRoute::Unknown;
                }
                slot.connection_state = ConnectionState::Incompatible;
                slot.host_metrics.in_flight = false;
                slot.read_model.mark_stale();
                // Not set up again by itself: that would only find the same Host.
                if local {
                    self.local_setup = LocalSetup::Incompatible(reason);
                }
            }
            ClientUpdate::Unauthorized { reason } => {
                if !local && let Some(machine) = &mut slot.machine {
                    machine.route = meerkat_client::HostRoute::Unknown;
                }
                slot.connection_state = ConnectionState::Unauthorized;
                slot.disconnected = Some(reason);
                slot.host_metrics.in_flight = false;
                slot.read_model.mark_stale();
            }
        }
        if prefetch_active && slot.usage_prefetch.as_ref().is_some_and(Vec::is_empty) {
            self.unwatch(
                &host_id,
                crate::state::USAGE_AGENTS
                    .map(ResourceKey::AccountUsage)
                    .to_vec(),
            );
        }
    }

    /// Records how a request ended. Nothing is queued again from here: an unknown outcome
    /// is only ever looked up (by the worker), never resent.
    pub fn on_reply(&mut self, host_id: &HostId, ticket: Ticket, reply: HostReply) {
        let Some(record) = self
            .operations
            .get_mut(&ticket)
            .filter(|record| record.host_id == *host_id)
        else {
            return;
        };
        record.status = match reply {
            HostReply::Done(Ok(reply)) => {
                record.request_id = Some(reply.id);
                let payload = Arc::new(reply.payload);
                if let ClientOperation::SetModel {
                    session,
                    expected_revision,
                    ..
                } = &record.operation
                    && let ClientReplyPayload::SessionConfiguration(updated) = payload.as_ref()
                    && updated.session == *session
                    && let Some(slot) = self.slots.get_mut(host_id)
                    && slot.client.epoch() == &reply.identity.epoch
                    && let Some(cached) = slot.read_model.resources.get_mut(&ResourceKey::Session {
                        session: session.clone(),
                        resource: SessionResource::Configuration,
                    })
                    && cached.identity.epoch == reply.identity.epoch
                    && matches!(cached.payload.as_ref(), ClientReplyPayload::SessionConfiguration(c) if c.revision == *expected_revision)
                {
                    // The effort picker can use the new model's options before the watch re-reads.
                    cached.payload = payload.clone();
                }
                OperationStatus::Replied(payload)
            }
            HostReply::Done(Err(error)) => match error {
                ClientError::NotSent { reason } => OperationStatus::NotSent(reason),
                ClientError::Failed {
                    failure,
                    request_id,
                } => {
                    record.request_id = Some(request_id);
                    OperationStatus::Failed(failure)
                }
                ClientError::OutcomeUnknown {
                    request_id, epoch, ..
                } => {
                    record.request_id = Some(request_id.clone());
                    OperationStatus::Unknown { request_id, epoch }
                }
                error => OperationStatus::Error(error.to_string()),
            },
            HostReply::LookedUp(result) => {
                if !matches!(record.status, OperationStatus::Unknown { .. }) {
                    return;
                }
                match result {
                    Ok(input) => OperationStatus::Resolved(Box::new(input)),
                    Err(error) => OperationStatus::Unresolved(error.to_string()),
                }
            }
        };
        let status = record.status.clone();
        if self.auto_start_asks.remove(&ticket).is_some() {
            self.auto_start_replied(host_id, &status);
        }
        if self.metrics_asks.remove(&ticket).is_some() {
            self.host_metrics_replied(host_id, &status);
        }
    }

    /// Queues starting (or reusing) a local loopback port forward to remote `host_id`.
    pub fn start_port_forward(
        &mut self,
        host_id: HostId,
        remote_port: u16,
        open_url: Option<String>,
    ) {
        if let Some(slot) = self.slots.get_mut(&host_id) {
            slot.port_forward_error = None;
        }
        self.commands.push(WorkerCommand::StartPortForward {
            host_id,
            remote_port,
            open_url,
        });
    }

    /// Queues stopping an active local loopback port forward to remote `host_id`.
    pub fn stop_port_forward(&mut self, host_id: HostId, remote_port: u16) {
        self.commands.push(WorkerCommand::StopPortForward {
            host_id,
            remote_port,
        });
    }

    /// Applies the latest active port-forward list reported by the Host worker.
    pub fn port_forwards_updated(
        &mut self,
        host_id: &HostId,
        forwards: Vec<ActivePortForward>,
        error: Option<String>,
    ) {
        if let Some(slot) = self.slots.get_mut(host_id) {
            slot.port_forwards = forwards;
            slot.port_forward_error = error;
        }
    }

    /// Queues `operation` for `host_id`. A write is bound to the run the slot shows.
    pub fn submit(
        &mut self,
        host_id: &HostId,
        operation: ClientOperation,
    ) -> Result<Ticket, Refusal> {
        let basis = self.online(host_id)?.client.epoch().clone();
        let basis = operation.requires_epoch().then_some(basis);
        Ok(self.queue(host_id, operation, basis, None))
    }

    /// Queues `operation`, composed from data read in Host run `basis` (a revision it
    /// names): a write is bound to that run, so another run refuses it unsent rather than
    /// take an earlier run's revision.
    pub fn submit_from(
        &mut self,
        host_id: &HostId,
        operation: ClientOperation,
        basis: &Epoch,
    ) -> Result<Ticket, Refusal> {
        self.online(host_id)?;
        let basis = operation.requires_epoch().then(|| basis.clone());
        Ok(self.queue(host_id, operation, basis, None))
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub fn submit_buddy(
        &mut self,
        host_id: &HostId,
        operation: ClientOperation,
        basis: &Epoch,
        request_id: String,
    ) -> Result<Ticket, Refusal> {
        self.online(host_id)?;
        Ok(self.queue(host_id, operation, Some(basis.clone()), Some(request_id)))
    }

    /// How this desktop uses the local Host: it manages the service (its start at login
    /// among it) only when `Managed`.
    pub fn policy(&self) -> LocalHostPolicy {
        self.policy
    }

    /// Changes the Host's business settings from the revision its read model holds, bound
    /// to the run that revision was read from. Never a file write or a service restart.
    pub fn update_settings(
        &mut self,
        host_id: &HostId,
        patch: HostSettingsPatch,
    ) -> Result<Ticket, Refusal> {
        let slot = self.online(host_id)?;
        let Some((settings, epoch)) = slot.read_model.settings() else {
            self.refused = Some(Refusal::SettingsUnknown);
            return Err(Refusal::SettingsUnknown);
        };
        let operation = ClientOperation::UpdateSettings {
            expected_revision: settings.revision,
            patch,
        };
        let basis = Some(epoch.clone());
        Ok(self.queue(host_id, operation, basis, None))
    }

    /// Keeps `keys` of `host_id` read as they change, beyond the defaults every client
    /// watches: their re-reads arrive as [`ClientUpdate::Changed`] into the slot's read
    /// model. Offline the watch is kept and applied once the Host is back; the worker keeps
    /// it across reconnects and new Host runs. Keys watched already are left as they are,
    /// held once more: each area that asks for a key lets it go itself ([`Hosts::unwatch`]).
    /// Each call that adds keys is one subscription (at most 64 keys, and a connection
    /// has 8 including the defaults), so ask at once for keys that come and go together.
    /// Refused whole for an unknown Host, for a key only the owner reads when this
    /// connection is not the owner, and for a key nothing reads whole.
    pub fn watch(&mut self, host_id: &HostId, keys: Vec<ResourceKey>) -> Result<(), Refusal> {
        let refusal = match self.slots.get(host_id) {
            None => Some(Refusal::UnknownHost(host_id.clone())),
            Some(slot) => keys.iter().find_map(|key| {
                if watch_read(key).is_none() {
                    Some(Refusal::Unwatchable(key.clone()))
                } else if key.required_role() == DeviceRole::Owner
                    && slot.client.role() != DeviceRole::Owner
                {
                    Some(Refusal::OwnerOnly(key.clone()))
                } else {
                    None
                }
            }),
        };
        if let Some(refusal) = refusal {
            self.refused = Some(refusal.clone());
            return Err(refusal);
        }
        self.refused = None;
        let slot = self.slots.get_mut(host_id).expect("checked above");
        let mut added: Vec<ResourceKey> = Vec::new();
        let mut held: Vec<ResourceKey> = Vec::new();
        for key in keys {
            if worker::is_default_watch(&key) || held.contains(&key) {
                continue;
            }
            *slot.holds.entry(key.clone()).or_default() += 1;
            if !slot.watched.contains(&key) {
                added.push(key.clone());
            }
            held.push(key);
        }
        if added.is_empty() {
            return Ok(());
        }
        slot.watched.extend(added.iter().cloned());
        self.commands.push(WorkerCommand::Watch {
            host_id: host_id.clone(),
            keys: added,
        });
        Ok(())
    }

    /// Keeps open tabs readable while their subscriptions are inactive. Closed tabs drop
    /// their snapshots; a resource still watched by another area stays live.
    pub fn retain_tab_resources(&mut self, wanted: &[(HostId, Vec<ResourceKey>)]) {
        for slot in self.slots.values_mut() {
            let retained: Vec<_> = wanted
                .iter()
                .filter(|(host, _)| *host == slot.host_id)
                .flat_map(|(_, keys)| keys.iter().cloned())
                .collect();
            for key in &slot.retained {
                if !retained.contains(key) && !slot.keeps(key) {
                    slot.read_model.remove(key);
                }
            }
            slot.retained = retained;
        }
    }

    /// Stops keeping `keys` current for one area. Open tabs keep their last snapshot;
    /// a re-read already on its way is dropped when the last subscription lets go.
    pub fn unwatch(&mut self, host_id: &HostId, keys: Vec<ResourceKey>) {
        let Some(slot) = self.slots.get_mut(host_id) else {
            return;
        };
        let mut gone: Vec<ResourceKey> = Vec::new();
        let mut let_go: Vec<ResourceKey> = Vec::new();
        for key in keys {
            if !slot.watched.contains(&key) || let_go.contains(&key) {
                continue;
            }
            let_go.push(key.clone());
            // Another area still holds it: it stays watched.
            let holds = slot.holds.entry(key.clone()).or_insert(1);
            *holds = holds.saturating_sub(1);
            if *holds == 0 {
                slot.holds.remove(&key);
                gone.push(key);
            }
        }
        if gone.is_empty() {
            return;
        }
        slot.watched.retain(|key| !gone.contains(key));
        for key in &gone {
            if matches!(key, ResourceKey::AccountUsage(_)) {
                // Keep the last two dated Agent summaries without holding a live watch.
                slot.read_model.store(key.clone(), None);
            } else if !slot.retained.contains(key) {
                slot.read_model.remove(key);
            }
        }
        self.commands.push(WorkerCommand::Unwatch {
            host_id: host_id.clone(),
            keys: gone,
        });
    }

    /// The slot of `host_id` while connected; otherwise records why not.
    fn online(&mut self, host_id: &HostId) -> Result<&HostSlot, Refusal> {
        let refusal = match self.slots.get(host_id) {
            None => Refusal::UnknownHost(host_id.clone()),
            Some(slot) if slot.connection_state != ConnectionState::Connected => {
                Refusal::Offline(slot.connection_state)
            }
            Some(_) => {
                self.refused = None;
                return Ok(&self.slots[host_id]);
            }
        };
        self.refused = Some(refusal.clone());
        Err(refusal)
    }

    fn queue(
        &mut self,
        host_id: &HostId,
        operation: ClientOperation,
        basis: Option<Epoch>,
        request_id: Option<String>,
    ) -> Ticket {
        self.next_ticket += 1;
        let ticket = Ticket(self.next_ticket);
        self.operations.insert(
            ticket,
            OperationRecord {
                host_id: host_id.clone(),
                operation: operation.clone(),
                status: OperationStatus::Queued,
                request_id: None,
            },
        );
        while self.operations.len() > KEPT_OPERATIONS {
            self.operations.pop_first();
        }
        self.commands.push(WorkerCommand::Operation {
            host_id: host_id.clone(),
            ticket,
            operation,
            basis,
            request_id,
        });
        ticket
    }
}
