//! One logical Host connection: handshake, request path, supervisor with reconnect, and
//! the background task that keeps the read model current.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use meerkat_connectivity::budget::MemoryPermit;
use meerkat_protocol::ipc::{MAX_FRAME_BYTES, read_frame, write_frame};
use meerkat_protocol::v1 as pb;
use meerkat_protocol::view::{
    ClientOperation, ClientProfile, ClientReply, ClientReplyPayload, ClientRequest, Epoch,
    HistoryQuery, HostIdentity, ProtocolError, ProtocolRevision, ResourceChanges, ResourceKey,
    ServiceWelcome, SessionSourceFilter, SubscriptionInvalidated, SubscriptionOperation,
};
use meerkat_protocol::{decode_frame_ref, encode_frame};
use prost::Message as _;
use tokio::io::{AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio::task::{JoinHandle, JoinSet};

use crate::events::{ClientEvent, EventQueue, EventStream};
use crate::model::{
    CachedResource, Model, ReadGeneration, Registration, RegistrationStatus, WatchId,
};
use crate::pending::Pending;
use crate::reconnect::{Backoff, Retry};
use crate::transport::{BoxTransport, Connector};
use crate::{ClientError, Endpoint, HostMachine, NotSentReason, UnknownReason};

#[derive(Clone, Debug)]
pub struct ClientOptions {
    pub profile: ClientProfile,
    pub expected_host_id: Option<meerkat_protocol::view::HostId>,
    /// From queuing a request to its reply.
    pub request_timeout: Duration,
    /// Connect plus hello/welcome.
    pub handshake_timeout: Duration,
    /// Frames waiting for the transport; beyond it requests fail `SendQueueFull`.
    pub send_queue: usize,
    /// Requests awaiting replies; beyond it requests fail `TooManyPending`.
    pub max_pending: usize,
    pub reconnect: Backoff,
    /// Undelivered events kept for the consumer.
    pub event_queue: usize,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            profile: ClientProfile::Desktop,
            expected_host_id: None,
            request_timeout: Duration::from_secs(30),
            handshake_timeout: Duration::from_secs(10),
            send_queue: 64,
            max_pending: 256,
            reconnect: Backoff::default(),
            event_queue: 64,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionState {
    Connected,
    /// Lost; reconnecting in the background. Cache is stale and read-only.
    Reconnecting,
    /// Stopped: incompatible protocol or a different Host at the endpoint.
    Incompatible,
    /// Stopped: the Host no longer accepts this device (revoked, or the key is not the
    /// paired one). Only pairing again helps.
    Unauthorized,
    Closed,
}

/// Handle to one Host connection. Cheap to clone; the connection closes when the last
/// clone is dropped or [`Client::close`] is called.
#[derive(Clone)]
pub struct Client {
    shared: Arc<Shared>,
    _guard: Arc<CloseGuard>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("state", &self.state())
            .finish_non_exhaustive()
    }
}

struct CloseGuard(Arc<Shared>);

impl Drop for CloseGuard {
    fn drop(&mut self) {
        self.0.shutdown.send_replace(true);
    }
}

struct Shared {
    options: ClientOptions,
    connector: Arc<dyn Connector>,
    ids: Ids,
    state: Mutex<State>,
    model: Mutex<Model>,
    model_wake: Notify,
    events: Arc<EventQueue>,
    events_taken: AtomicBool,
    shutdown: watch::Sender<bool>,
}

struct State {
    resources: Option<crate::PeerResources>,
    discovered_route: Option<crate::DiscoveredRoute>,
    link: Link,
    welcome: Option<ServiceWelcome>,
    /// What the latest device handshake said of the Host's computer (remote Hosts).
    machine: Option<HostMachine>,
    pending: Pending,
}

enum Link {
    Connected(Conn),
    Reconnecting,
    Incompatible,
    Unauthorized,
    Closed,
}

struct Conn {
    generation: u64,
    epoch: Epoch,
    outbound: mpsc::Sender<Outbound>,
}

struct Outbound {
    id: String,
    frame: Vec<u8>,
    _permit: Option<MemoryPermit>,
}

/// Request IDs unique across clients and reconnects: write IDs double as input IDs the
/// Host deduplicates and looks up, so a counter alone would collide.
struct Ids {
    prefix: String,
    next: AtomicU64,
}

impl Ids {
    fn new() -> Self {
        use std::hash::{BuildHasher, Hasher};
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        hasher.write_u128(now.as_nanos());
        hasher.write_u32(std::process::id());
        Self {
            prefix: format!("{:016x}", hasher.finish()),
            next: AtomicU64::new(1),
        }
    }

    fn next(&self, kind: &str) -> String {
        let n = self.next.fetch_add(1, Ordering::Relaxed);
        format!("{kind}-{}-{n}", self.prefix)
    }
}

struct Established {
    resources: Option<crate::PeerResources>,
    relay_qad: Option<meerkat_connectivity::RelayQadLease>,
    reader: ReadHalf<BoxTransport>,
    writer: WriteHalf<BoxTransport>,
    welcome: ServiceWelcome,
    machine: Option<HostMachine>,
}

struct Tasks {
    reader: JoinHandle<String>,
    writer: JoinHandle<String>,
    relay_qad: Option<meerkat_connectivity::RelayQadLease>,
}

impl Tasks {
    fn abort(&mut self) {
        self.reader.abort();
        self.writer.abort();
        drop(self.relay_qad.take());
    }
}

impl Client {
    /// Connects and completes the handshake once; fails rather than retrying, so callers
    /// can report "Host not running". Reconnects happen only after a successful connect.
    pub async fn connect(endpoint: Endpoint, options: ClientOptions) -> Result<Self, ClientError> {
        Self::connect_with(endpoint.connector()?, options).await
    }

    pub async fn connect_with(
        connector: Arc<dyn Connector>,
        options: ClientOptions,
    ) -> Result<Self, ClientError> {
        let shared = Arc::new(Shared {
            events: Arc::new(EventQueue::new(options.event_queue)),
            options,
            connector,
            ids: Ids::new(),
            state: Mutex::new(State {
                link: Link::Reconnecting,
                welcome: None,
                machine: None,
                resources: None,
                discovered_route: None,
                pending: Pending::default(),
            }),
            model: Mutex::new(Model::default()),
            model_wake: Notify::new(),
            events_taken: AtomicBool::new(false),
            shutdown: watch::Sender::new(false),
        });
        let established = establish(&shared, None).await?;
        let identity = established.welcome.identity.clone();
        let tasks = activate(&shared, established, false, 1);
        tokio::spawn(supervise(shared.clone(), tasks, identity));
        tokio::spawn(model_loop(shared.clone()));
        Ok(Self {
            _guard: Arc::new(CloseGuard(shared.clone())),
            shared,
        })
    }

    /// Sends `operation`. Writes carry the current connection's epoch; use
    /// [`Client::request_for`] when the write was composed from data of a known run.
    pub async fn request(&self, operation: ClientOperation) -> Result<ClientReply, ClientError> {
        self.shared.send(operation, None, false, None).await
    }

    /// Sends only if the Host is still the run `epoch`; otherwise `NotSent(EpochChanged)`.
    pub async fn request_for(
        &self,
        epoch: &Epoch,
        operation: ClientOperation,
    ) -> Result<ClientReply, ClientError> {
        self.shared.send(operation, Some(epoch), false, None).await
    }

    /// Sends a write bound to an epoch with the originating device's idempotency key.
    pub async fn request_with_id_for(
        &self,
        epoch: &Epoch,
        operation: ClientOperation,
        request_id: String,
    ) -> Result<ClientReply, ClientError> {
        if !operation.requires_epoch()
            || request_id.len() != 32
            || !request_id
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(ClientError::not_sent(NotSentReason::Invalid(
                "invalid external mutation request ID".into(),
            )));
        }
        self.shared
            .send(operation, Some(epoch), false, Some(request_id))
            .await
    }

    /// Subscribes to `resources`, then reads each with its paired read operation and keeps
    /// the results in the cache. Returns once subscribed and the due reads finished; a read
    /// the background task picked up instead arrives as `ClientEvent::Changed`. A session
    /// list (`ReadSnapshot`) is cached whole: every page its cursors lead to, read again
    /// from the start when the list moves between them. Other paged reads keep the page
    /// asked for (the Host's queues, notices and project lists fit in one).
    pub async fn watch(
        &self,
        resources: Vec<(ResourceKey, ClientOperation)>,
    ) -> Result<WatchId, ClientError> {
        let id = WatchId(self.shared.ids.next("watch"));
        let registration = self
            .shared
            .model
            .lock()
            .unwrap()
            .add_watch(id.as_str(), &resources)
            .map_err(|message| ClientError::not_sent(NotSentReason::Invalid(message)))?;
        if let Err(error) = subscribe(&self.shared, registration).await {
            self.shared.model.lock().unwrap().remove_watch(id.as_str());
            return Err(error);
        }
        read_due(&self.shared).await;
        Ok(id)
    }

    /// Re-registers the root and attention watches with this client-local filter.
    /// Reads in flight for the previous filter cannot overwrite the refreshed cache.
    pub fn set_session_source_filter(&self, filter: SessionSourceFilter) {
        if self
            .shared
            .model
            .lock()
            .unwrap()
            .set_session_source_filter(filter)
        {
            self.shared.model_wake.notify_one();
        }
    }

    /// Update just this desktop client's scoped snapshot read. The root subscription
    /// already tells it when the underlying sessions change.
    pub fn set_history_query(&self, query: HistoryQuery) {
        if self.shared.model.lock().unwrap().set_history_query(query) {
            self.shared.model_wake.notify_one();
        }
    }

    pub async fn unwatch(&self, id: &WatchId) -> Result<(), ClientError> {
        if !self.shared.model.lock().unwrap().remove_watch(id.as_str()) {
            return Ok(());
        }
        unsubscribe(&self.shared, id.as_str().to_owned()).await
    }

    pub fn cached(&self, key: &ResourceKey) -> Option<CachedResource> {
        let connected = self.state() == ConnectionState::Connected;
        self.shared.model.lock().unwrap().cached(key, connected)
    }

    pub fn state(&self) -> ConnectionState {
        match self.shared.state.lock().unwrap().link {
            Link::Connected(_) => ConnectionState::Connected,
            Link::Reconnecting => ConnectionState::Reconnecting,
            Link::Incompatible => ConnectionState::Incompatible,
            Link::Unauthorized => ConnectionState::Unauthorized,
            Link::Closed => ConnectionState::Closed,
        }
    }

    /// The latest welcome (current connection, or the last one while reconnecting).
    pub fn welcome(&self) -> Option<ServiceWelcome> {
        self.shared.state.lock().unwrap().welcome.clone()
    }

    pub fn discovered_route(&self) -> Option<crate::DiscoveredRoute> {
        self.shared.state.lock().unwrap().discovered_route.clone()
    }

    /// Prepare on control before opening a stream; never replay an uncertain mutation.
    pub async fn prepare_attachment(
        &self,
        request: pb::DesktopPrepareTransfer,
    ) -> Result<crate::PreparedAttachment, ClientError> {
        let resources = self
            .peer_resources()
            .ok_or_else(|| ClientError::Protocol("attachment streams unavailable".into()))?;
        let reply = self
            .request(ClientOperation::ResourceTransfer(
                meerkat_protocol::view::ResourceTransfer::Prepare(Box::new(request)),
            ))
            .await?;
        let current = self
            .peer_resources()
            .ok_or_else(|| ClientError::Protocol("connection changed".into()))?;
        if current.connection_id != resources.connection_id
            || current.generation != resources.generation
        {
            return Err(ClientError::Protocol("connection changed".into()));
        }
        match reply.payload {
            ClientReplyPayload::ResourcePrepared(descriptor) => {
                if descriptor.0.grant.as_ref().is_none_or(|g| {
                    g.request_id != reply.id || g.epoch != reply.identity.epoch.as_str()
                }) {
                    return Err(ClientError::Protocol(
                        "resource reply identity mismatch".into(),
                    ));
                }
                Ok(crate::PreparedAttachment::Ready {
                    descriptor: Box::new(descriptor.0),
                    connection_id: resources.connection_id,
                    generation: resources.generation,
                })
            }
            ClientReplyPayload::AttachmentUpload(complete) if complete.photo.is_some() => {
                Ok(crate::PreparedAttachment::Complete(*complete))
            }
            ClientReplyPayload::Failure(error) => Err(ClientError::Protocol(error.code)),
            _ => Err(ClientError::Protocol(
                "invalid resource preparation reply".into(),
            )),
        }
    }
    pub async fn open_attachment(
        &self,
        prepared: &crate::PreparedAttachment,
    ) -> Result<crate::AttachmentStream, ClientError> {
        let crate::PreparedAttachment::Ready {
            descriptor,
            connection_id,
            generation,
        } = prepared
        else {
            return Err(ClientError::Protocol("upload already complete".into()));
        };
        let resources = self
            .peer_resources()
            .ok_or_else(|| ClientError::Protocol("attachment streams unavailable".into()))?;
        if &resources.connection_id != connection_id || &resources.generation != generation {
            return Err(ClientError::Protocol("stale resource grant".into()));
        }
        resources.open_attachment(*descriptor.clone()).await
    }

    /// Resource context for the current authenticated peer connection, if still live.
    pub fn peer_resources(&self) -> Option<crate::PeerResources> {
        self.shared
            .state
            .lock()
            .unwrap()
            .resources
            .clone()
            .filter(|r| !r.connection.is_closed())
    }

    /// The Host's computer as the latest connection's device handshake named it: only
    /// remote Hosts say (local IPC is this computer).
    pub fn machine(&self) -> Option<HostMachine> {
        self.shared.state.lock().unwrap().machine.clone()
    }

    /// The event stream; there is one consumer, so later calls return `None`.
    pub fn take_events(&self) -> Option<EventStream> {
        if self.shared.events_taken.swap(true, Ordering::SeqCst) {
            return None;
        }
        Some(EventStream {
            queue: self.shared.events.clone(),
        })
    }

    /// Closes the connection and stops reconnecting. Pending requests fail.
    pub fn close(&self) {
        self.shared.shutdown.send_replace(true);
    }
}

impl Shared {
    async fn send(
        &self,
        operation: ClientOperation,
        expected: Option<&Epoch>,
        internal: bool,
        request_id: Option<String>,
    ) -> Result<ClientReply, ClientError> {
        // Clone and network synchronization can legitimately outlive ordinary UI reads.
        // Keep the usual short deadline for acquiring a send permit and for other requests.
        use meerkat_protocol::view::{ProjectOperation, WorkspaceOperation as Git};
        let reply_timeout = match &operation {
            ClientOperation::Projects(ProjectOperation::Workspace(
                Git::Clone { .. } | Git::Fetch { .. } | Git::Pull { .. } | Git::Push { .. },
            )) => self
                .options
                .request_timeout
                .max(Duration::from_secs(10 * 60)),
            _ => self.options.request_timeout,
        };
        let write = operation.requires_epoch();
        let (generation, epoch, budget) = {
            let state = self.state.lock().unwrap();
            let conn = connected(&state)?;
            if let Some(expected) = expected.filter(|expected| *expected != &conn.epoch) {
                return Err(ClientError::not_sent(NotSentReason::EpochChanged {
                    expected: expected.clone(),
                    current: conn.epoch.clone(),
                }));
            }
            (
                conn.generation,
                conn.epoch.clone(),
                state.resources.as_ref().map(|r| r.budget.clone()),
            )
        };
        let id = request_id.unwrap_or_else(|| self.ids.next("req"));
        let request = ClientRequest {
            id: id.clone(),
            epoch: Some(epoch.clone()),
            operation,
        };
        let message = pb::ClientMessage {
            kind: Some(pb::client_message::Kind::DesktopRequest(request.into())),
        };
        let permit = if let Some(budget) = budget {
            Some(tokio::time::timeout(self.options.request_timeout, budget.acquire_control_frame(meerkat_protocol::encoded_frame_len(&message) as u32)).await
                .map_err(|_| ClientError::not_sent(NotSentReason::Timeout))?.map_err(|e| ClientError::Protocol(e.to_string()))?)
        } else {
            None
        };
        let frame = encode_frame(&message);
        drop(message);
        if frame.len() > MAX_FRAME_BYTES {
            return Err(ClientError::not_sent(NotSentReason::Invalid(format!(
                "request frame of {} bytes exceeds the IPC limit",
                frame.len()
            ))));
        }
        let (reply, mut receiver) = oneshot::channel();
        {
            let mut state = self.state.lock().unwrap();
            let conn = connected(&state)?;
            if conn.generation != generation {
                // Reconnected while encoding: `expected`/epoch were checked on the old link.
                return Err(ClientError::not_sent(NotSentReason::Disconnected));
            }
            if state.pending.len() >= self.options.max_pending {
                return Err(ClientError::not_sent(NotSentReason::TooManyPending));
            }
            if state.pending.contains(&id) {
                return Err(ClientError::not_sent(NotSentReason::Invalid(
                    "request ID already in flight".into(),
                )));
            }
            let outbound = Outbound {
                id: id.clone(),
                frame,
                _permit: permit,
            };
            match conn.outbound.try_send(outbound) {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Full(_)) => {
                    return Err(ClientError::not_sent(NotSentReason::SendQueueFull));
                }
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    return Err(ClientError::not_sent(NotSentReason::Disconnected));
                }
            }
            state
                .pending
                .insert(id.clone(), epoch.clone(), write, internal, reply);
        }
        let mut guard = PendingGuard {
            shared: self,
            id: &id,
            armed: true,
        };
        let result = match tokio::time::timeout(reply_timeout, &mut receiver).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(unknown(&id, &epoch, UnknownReason::Closed)),
            Err(_) => {
                let expired = self
                    .state
                    .lock()
                    .unwrap()
                    .pending
                    .expire(&id, UnknownReason::Timeout);
                match expired {
                    Some(error) => Err(error),
                    // The reply won the race with the timer.
                    None => receiver
                        .await
                        .unwrap_or_else(|_| Err(unknown(&id, &epoch, UnknownReason::Closed))),
                }
            }
        };
        self.state.lock().unwrap().pending.consumed(&id);
        guard.armed = false;
        result
    }

    fn disconnect(&self, reason: String) {
        let pending = {
            let mut state = self.state.lock().unwrap();
            if matches!(state.link, Link::Connected(_)) {
                state.resources = None;
                state.link = Link::Reconnecting;
            }
            state
                .pending
                .fail_all(UnknownReason::Disconnected, NotSentReason::Disconnected)
        };
        self.model.lock().unwrap().disconnected();
        self.events
            .push(ClientEvent::Disconnected { reason, pending });
    }

    fn incompatible(&self, reason: String) {
        self.state.lock().unwrap().link = Link::Incompatible;
        self.events.push(ClientEvent::Incompatible { reason });
    }

    fn unauthorized(&self, reason: String) {
        self.state.lock().unwrap().link = Link::Unauthorized;
        self.events.push(ClientEvent::Unauthorized { reason });
    }

    fn finish_closed(&self) {
        {
            let mut state = self.state.lock().unwrap();
            state.resources = None;
            state.link = Link::Closed;
            state
                .pending
                .fail_all(UnknownReason::Closed, NotSentReason::Closed);
        }
        self.model.lock().unwrap().disconnected();
        self.events.close();
        self.model_wake.notify_one();
    }

    fn is_shut_down(&self) -> bool {
        *self.shutdown.borrow()
    }
}

fn connected(state: &State) -> Result<&Conn, ClientError> {
    match &state.link {
        Link::Connected(conn) => Ok(conn),
        Link::Reconnecting => Err(ClientError::not_sent(NotSentReason::Disconnected)),
        Link::Incompatible => Err(ClientError::not_sent(NotSentReason::Incompatible)),
        Link::Unauthorized => Err(ClientError::not_sent(NotSentReason::Unauthorized)),
        Link::Closed => Err(ClientError::not_sent(NotSentReason::Closed)),
    }
}

fn unknown(id: &str, epoch: &Epoch, reason: UnknownReason) -> ClientError {
    ClientError::OutcomeUnknown {
        request_id: id.to_owned(),
        epoch: epoch.clone(),
        reason,
    }
}

/// Drops the pending slot if the caller abandons the request future.
struct PendingGuard<'a> {
    shared: &'a Shared,
    id: &'a str,
    armed: bool,
}

impl Drop for PendingGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            let mut state = self.shared.state.lock().unwrap();
            state.pending.expire(self.id, UnknownReason::Closed);
        }
    }
}

fn handshake_error(error: ProtocolError) -> ClientError {
    match error {
        ProtocolError::RevisionMismatch { .. } | ProtocolError::UnsupportedProfile => {
            ClientError::Incompatible(error.to_string())
        }
        ProtocolError::InvalidField(field) => {
            ClientError::Protocol(format!("invalid service welcome: {field}"))
        }
    }
}

/// Connects and runs hello/welcome. `previous`: the Host this client already talks to;
/// a different Host ID at the endpoint is incompatible, not a reconnect.
async fn establish(
    shared: &Shared,
    previous: Option<&HostIdentity>,
) -> Result<Established, ClientError> {
    let limit = shared.options.handshake_timeout;
    let timed_out = || ClientError::Connect("handshake timed out".into());
    let opened = tokio::time::timeout(limit, shared.connector.connect())
        .await
        .map_err(|_| timed_out())??;
    let (mut reader, mut writer) = tokio::io::split(opened.stream);
    let hello_id = shared.ids.next("hello");
    let profile = pb::ClientProfile::from(shared.options.profile) as i32;
    let hello = encode_frame(&pb::ClientMessage {
        kind: Some(pb::client_message::Kind::ServiceHello(pb::ServiceHello {
            request_id: hello_id.clone(),
            protocol_revision: ProtocolRevision::CURRENT.0,
            profile,
        })),
    });
    let bytes = tokio::time::timeout(limit, async {
        write_frame(&mut writer, &hello).await?;
        writer.flush().await?;
        if let Some(resources) = &opened.resources {
            let frame = meerkat_connectivity::frame::read(&mut reader, &resources.budget)
                .await
                .map_err(meerkat_protocol::ipc::IpcError::from)?;
            Ok((frame.value, Some(frame.permit)))
        } else {
            read_frame(&mut reader).await.map(|bytes| (bytes, None))
        }
    })
    .await
    .map_err(|_| timed_out())?
    .map_err(|error| ClientError::Connect(error.to_string()))?;
    let (bytes, _permit) = bytes;
    let message = decode_host_message(&bytes).map_err(ClientError::Protocol)?;
    use pb::host_message::Kind;
    let (welcome, relay_qad) = match message {
        Kind::ServiceWelcome(mut welcome) => {
            let relay_qad = welcome.relay_qad.take();
            (
                ServiceWelcome::try_from(welcome).map_err(handshake_error)?,
                relay_qad,
            )
        }
        Kind::Error(error) => {
            return Err(match error.code.as_str() {
                "revision_mismatch" => match error.identity {
                    Some(identity) => ClientError::RevisionMismatch {
                        host_revision: identity.protocol_revision,
                        host_version: identity.service_version,
                    },
                    None => ClientError::Incompatible(error.code),
                },
                "unsupported_profile" | "incompatible" => ClientError::Incompatible(error.code),
                _ => ClientError::Connect(error.code),
            });
        }
        Kind::Bye(bye) => return Err(ClientError::Connect(bye.reason)),
        _ => {
            return Err(ClientError::Protocol("expected service welcome".into()));
        }
    };
    if welcome.request_id != hello_id || pb::ClientProfile::from(welcome.profile) as i32 != profile
    {
        return Err(ClientError::Protocol(
            "service welcome does not answer this hello".into(),
        ));
    }
    if let Some(resources) = &opened.resources
        && resources.host_id != welcome.identity.host_id.as_str()
    {
        return Err(ClientError::Incompatible(
            "service HostId differs from authenticated binding".into(),
        ));
    }
    if let Some(expected) = &shared.options.expected_host_id
        && expected != &welcome.identity.host_id
    {
        return Err(ClientError::Incompatible(
            "authenticated HostId does not match the saved Host".into(),
        ));
    }
    if let Some(previous) = previous
        && previous.host_id != welcome.identity.host_id
    {
        return Err(ClientError::Incompatible(format!(
            "endpoint now serves Host {} instead of {}",
            welcome.identity.host_id.as_str(),
            previous.host_id.as_str()
        )));
    }
    if opened.resources.is_some()
        && let Some(config) = welcome.managed_connection.clone()
    {
        shared.connector.accept_managed_connection(config);
    }
    Ok(Established {
        relay_qad: if opened.resources.is_some() {
            relay_qad.and_then(|config| shared.connector.claim_relay_qad(config))
        } else {
            None
        },
        resources: opened.resources,
        reader,
        writer,
        welcome,
        machine: opened.machine,
    })
}

fn decode_host_message(bytes: &[u8]) -> Result<pb::host_message::Kind, String> {
    let body = decode_frame_ref(bytes).map_err(|error| error.to_string())?;
    pb::HostMessage::decode(body)
        .map_err(|error| error.to_string())?
        .kind
        .ok_or_else(|| "empty Host message".into())
}

fn activate(
    shared: &Arc<Shared>,
    established: Established,
    restarted: bool,
    generation: u64,
) -> Tasks {
    let (outbound, queue) = mpsc::channel(shared.options.send_queue.max(1));
    let (welcome, machine) = (established.welcome, established.machine);
    {
        let mut state = shared.state.lock().unwrap();
        state.link = Link::Connected(Conn {
            generation,
            epoch: welcome.identity.epoch.clone(),
            outbound,
        });
        state.welcome = Some(welcome.clone());
        state.discovered_route = shared.connector.discovered_route();
        state.machine = machine.clone();
        state.resources = established.resources.map(|mut resources| {
            resources.generation = generation;
            resources.epoch = Some(welcome.identity.epoch.as_str().into());
            resources
        });
    }
    let identity = welcome.identity.clone();
    shared.events.push(ClientEvent::Connected {
        welcome: Box::new(welcome),
        machine,
        restarted,
    });
    shared.model_wake.notify_one();
    Tasks {
        relay_qad: established.relay_qad,
        writer: tokio::spawn(write_loop(shared.clone(), established.writer, queue)),
        reader: tokio::spawn(read_loop(shared.clone(), established.reader, identity)),
    }
}

async fn write_loop(
    shared: Arc<Shared>,
    mut writer: WriteHalf<BoxTransport>,
    mut queue: mpsc::Receiver<Outbound>,
) -> String {
    while let Some(outbound) = queue.recv().await {
        // From here on the request counts as sent: a failed or stalled write may still
        // have delivered it.
        if !shared
            .state
            .lock()
            .unwrap()
            .pending
            .mark_written(&outbound.id)
        {
            continue;
        }
        if let Err(error) = write_frame(&mut writer, &outbound.frame).await {
            return format!("write failed: {error}");
        }
        if let Err(error) = writer.flush().await {
            return format!("write failed: {error}");
        }
    }
    "send queue closed".into()
}

async fn read_loop(
    shared: Arc<Shared>,
    mut reader: ReadHalf<BoxTransport>,
    identity: HostIdentity,
) -> String {
    use pb::host_message::Kind;
    let same_run =
        |other: &HostIdentity| other.host_id == identity.host_id && other.epoch == identity.epoch;
    loop {
        let budget = shared
            .state
            .lock()
            .unwrap()
            .resources
            .as_ref()
            .map(|r| r.budget.clone());
        let (bytes, permit) = if let Some(budget) = budget {
            match meerkat_connectivity::frame::read(&mut reader, &budget).await {
                Ok(frame) => (frame.value, Some(frame.permit)),
                Err(error) => return format!("connection lost: {error}"),
            }
        } else {
            match read_frame(&mut reader).await {
                Ok(bytes) => (bytes, None),
                Err(error) => return format!("connection lost: {error}"),
            }
        };
        let message = match decode_host_message(&bytes) {
            Ok(message) => message,
            Err(error) => return format!("protocol violation: {error}"),
        };
        drop(bytes);
        match message {
            Kind::DesktopReply(reply) => {
                let reply = match ClientReply::try_from(reply) {
                    Ok(reply) => reply,
                    Err(error) => return format!("protocol violation: invalid reply: {error}"),
                };
                if !same_run(&reply.identity) {
                    return "protocol violation: reply from another Host run".into();
                }
                let id = reply.id.clone();
                let result = match reply.payload {
                    ClientReplyPayload::Failure(failure) => Err(ClientError::Failed {
                        request_id: id.clone(),
                        failure: *failure,
                    }),
                    _ => Ok(reply),
                };
                shared
                    .state
                    .lock()
                    .unwrap()
                    .pending
                    .complete_accounted(&id, result, permit);
            }
            Kind::ResourceChanges(changes) => {
                let changes = match ResourceChanges::try_from(changes) {
                    Ok(changes) => changes,
                    Err(error) => return format!("protocol violation: invalid changes: {error}"),
                };
                if !same_run(&changes.identity) {
                    return "protocol violation: changes from another Host run".into();
                }
                if shared.model.lock().unwrap().apply_changes(changes) {
                    shared.model_wake.notify_one();
                }
            }
            Kind::SubscriptionInvalidated(invalidated) => {
                let invalidated = match SubscriptionInvalidated::try_from(invalidated) {
                    Ok(invalidated) => invalidated,
                    Err(error) => {
                        return format!("protocol violation: invalid invalidation: {error}");
                    }
                };
                if !same_run(&invalidated.identity) {
                    return "protocol violation: invalidation from another Host run".into();
                }
                if shared
                    .model
                    .lock()
                    .unwrap()
                    .invalidate(&invalidated.subscription_id)
                {
                    shared.model_wake.notify_one();
                }
            }
            Kind::Bye(bye) => return format!("Host closed the connection: {}", bye.reason),
            Kind::Error(error) => return format!("Host connection error: {}", error.code),
            _ => return "protocol violation: unexpected Host message".into(),
        }
    }
}

async fn shut_down(shutdown: &mut watch::Receiver<bool>) {
    // A dropped sender also means shutdown.
    let _ = shutdown.wait_for(|closed| *closed).await;
}

/// Owns the connection lifecycle: waits for loss, fails pending requests, reconnects on
/// background deadlines, restores state. Writes of unknown outcome are never resent.
async fn supervise(shared: Arc<Shared>, mut tasks: Tasks, mut identity: HostIdentity) {
    let mut shutdown = shared.shutdown.subscribe();
    let mut generation = 1;
    loop {
        let reason = tokio::select! {
            reason = &mut tasks.reader => reason.unwrap_or_else(|error| format!("reader stopped: {error}")),
            reason = &mut tasks.writer => reason.unwrap_or_else(|error| format!("writer stopped: {error}")),
            _ = shut_down(&mut shutdown) => {
                tasks.abort();
                shared.finish_closed();
                return;
            }
        };
        tasks.abort();
        shared.disconnect(reason);
        let mut retry = Retry::new(shared.options.reconnect);
        loop {
            let deadline = retry.next_deadline();
            let attempt = tokio::select! {
                attempt = async {
                    tokio::time::sleep_until(deadline).await;
                    establish(&shared, Some(&identity)).await
                } => attempt,
                _ = shut_down(&mut shutdown) => {
                    shared.finish_closed();
                    return;
                }
            };
            match attempt {
                Ok(established) => {
                    let restarted = established.welcome.identity.epoch != identity.epoch;
                    identity = established.welcome.identity.clone();
                    generation += 1;
                    tasks = activate(&shared, established, restarted, generation);
                    break;
                }
                Err(error) if error.is_incompatible() => {
                    shared.incompatible(error.to_string());
                    return;
                }
                Err(ClientError::Unauthorized(reason)) => {
                    shared.unauthorized(reason);
                    return;
                }
                Err(_) => {}
            }
        }
    }
}

/// Subscribes (atomically on the Host) before any read of the subscription's resources.
async fn subscribe(shared: &Arc<Shared>, registration: Registration) -> Result<(), ClientError> {
    let Registration {
        id,
        keys,
        source_filter,
    } = registration;
    let operation = ClientOperation::Subscriptions(SubscriptionOperation::Subscribe {
        subscription_id: id.clone(),
        resources: keys,
        after: None,
        source_filter,
    });
    let result = shared
        .send(operation, None, true, None)
        .await
        .and_then(|reply| match reply.payload {
            ClientReplyPayload::Subscription(ready) if ready.subscription_id == id => {
                Ok(ready.revision)
            }
            _ => Err(ClientError::Protocol(
                "subscribe was not answered with its subscription".into(),
            )),
        });
    let status = shared
        .model
        .lock()
        .unwrap()
        .subscription_finished(&id, result.as_ref().ok().copied());
    match status {
        RegistrationStatus::Current => {}
        RegistrationStatus::Superseded => shared.model_wake.notify_one(),
        RegistrationStatus::Removed => {
            // The watch was removed while the replacement request was in flight.
            let _ = unsubscribe(shared, id).await;
        }
    }
    result.map(|_| ())
}

async fn unsubscribe(shared: &Shared, subscription_id: String) -> Result<(), ClientError> {
    let operation =
        ClientOperation::Subscriptions(SubscriptionOperation::Unsubscribe { subscription_id });
    match shared.send(operation, None, true, None).await {
        // A dropped connection already released the subscription.
        Ok(_) | Err(ClientError::NotSent { .. }) => Ok(()),
        Err(error) => Err(error),
    }
}

/// How often a watched session list that moves between its pages is read from the start
/// again before the read counts as failed (and is retried with the next change).
const SNAPSHOT_RESTARTS: usize = 3;

/// `read`, whole: a session list ([`ClientOperation::ReadSnapshot`]) is read page after page
/// by its cursors into one snapshot, the first page's projects, attention and settings with
/// every page's sessions. A cursor the Host refuses as stale (the list moved meanwhile) reads
/// it again from the start, so two versions are never mixed. Any other read is one request.
async fn read_whole(
    shared: &Arc<Shared>,
    read: &ClientOperation,
    generation: Option<ReadGeneration>,
) -> Option<Result<ClientReply, ClientError>> {
    if !matches!(
        read,
        ClientOperation::ReadSnapshot { .. } | ClientOperation::ReadHistorySnapshot { .. }
    ) {
        return Some(shared.send(read.clone(), None, true, None).await);
    }
    let mut restarts = 0;
    let current = || shared.model.lock().unwrap().read_is_current(generation);
    'list: loop {
        if !current() {
            return None;
        }
        let mut reply = match shared.send(read.clone(), None, true, None).await {
            Ok(reply) => reply,
            Err(error) => return Some(Err(error)),
        };
        let ClientReplyPayload::Snapshot(whole) = &mut reply.payload else {
            return Some(Ok(reply));
        };
        while let Some(cursor) = whole.next_cursor.take() {
            if !current() {
                return None;
            }
            let mut next = read.clone();
            match &mut next {
                ClientOperation::ReadSnapshot {
                    cursor: next_cursor,
                    ..
                }
                | ClientOperation::ReadHistorySnapshot {
                    cursor: next_cursor,
                    ..
                } => *next_cursor = Some(cursor),
                _ => unreachable!("only snapshots are read page by page"),
            }
            let page = match shared.send(next, None, true, None).await {
                Ok(page) => page,
                Err(ClientError::Failed { failure, .. })
                    if failure.code == "cursor_stale" && restarts < SNAPSHOT_RESTARTS =>
                {
                    restarts += 1;
                    continue 'list;
                }
                Err(error) => return Some(Err(error)),
            };
            match page.payload {
                // Pages of one list: the same Host run, at the same revision.
                ClientReplyPayload::Snapshot(page)
                    if page.identity == whole.identity && page.revision == whole.revision =>
                {
                    whole.sessions.extend(page.sessions);
                    whole.next_cursor = page.next_cursor;
                }
                _ if restarts < SNAPSHOT_RESTARTS => {
                    restarts += 1;
                    continue 'list;
                }
                other => {
                    return Some(Err(ClientError::Protocol(format!(
                        "a session list page was answered with {other:?}"
                    ))));
                }
            }
        }
        return Some(Ok(reply));
    }
}

/// Re-reads every due resource concurrently, then reports what changed in one event.
async fn read_due(shared: &Arc<Shared>) {
    let reads = shared.model.lock().unwrap().take_reads();
    if reads.is_empty() {
        return;
    }
    let mut set = JoinSet::new();
    for (index, (key, read, generation)) in reads.into_iter().enumerate() {
        let shared = shared.clone();
        set.spawn(async move {
            let result = read_whole(&shared, &read, generation).await?;
            Some((index, key, read, generation, result))
        });
    }
    let mut results = Vec::new();
    while let Some(joined) = set.join_next().await {
        if let Ok(Some(result)) = joined {
            results.push(result);
        }
    }
    results.sort_by_key(|result| result.0);
    let changed: Vec<ResourceKey> = {
        let mut model = shared.model.lock().unwrap();
        results
            .into_iter()
            .filter_map(|(_, key, read, generation, result)| {
                if model.retry_history_read(&key, &read, generation, &result) {
                    shared.model_wake.notify_one();
                    return None;
                }
                model.store(&key, generation, result).then_some(key)
            })
            .collect()
    };
    if !changed.is_empty() {
        shared.events.push(ClientEvent::Changed(changed));
    }
}

/// Restores subscriptions after reconnect/invalidation and re-reads changed resources.
async fn model_loop(shared: Arc<Shared>) {
    loop {
        shared.model_wake.notified().await;
        if shared.is_shut_down() {
            return;
        }
        let resubscribes = {
            let state = shared.state.lock().unwrap();
            // A filter edit may wake the model while the connection is still down.
            // Keep pending registrations for the wake after reconnect.
            if !matches!(state.link, Link::Connected(_)) {
                continue;
            }
            shared.model.lock().unwrap().take_resubscribes()
        };
        for registration in resubscribes {
            // A failure leaves the resources stale; the next reconnect or invalidation
            // retries, rather than hammering the Host.
            let _ = subscribe(&shared, registration).await;
        }
        read_due(&shared).await;
    }
}
