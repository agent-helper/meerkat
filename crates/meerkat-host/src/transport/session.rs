//! One authenticated connection after framing: handshake, requests, replies and deltas.
//!
//! Requests are dispatched in the order read, without waiting for the replies before:
//! a read the Host answers later (see `application::deferred`) holds up nothing else the
//! client asks. At most [`MAX_IN_FLIGHT`] wait for their replies; each reply goes out as it
//! comes back, matched by its request ID, and waits for room in the connection's send
//! queue, so a client that does not read stops being read from, and nothing else waits on
//! it. Subscription deltas come from the Host's thread and never
//! wait: one that does not fit is replaced by a `SubscriptionInvalidated` for its
//! subscription, sent ahead of anything else queued, so a client is never left believing it
//! is in sync after a change was dropped.

use super::{DispatchConnection, Dispatcher};
use crate::application::Principal;
use crate::host::ChangeSink;
use futures_util::StreamExt as _;
use futures_util::stream::FuturesUnordered;
use meerkat_connectivity::budget::{ConnectionBudget, MemoryPermit};
#[cfg(test)]
use meerkat_protocol::decode_frame;
use meerkat_protocol::handshake::{AuthenticatedRole, HandshakeError, negotiate};
use meerkat_protocol::ipc::{read_frame, write_frame};
use meerkat_protocol::v1 as pb;
use meerkat_protocol::view::{
    ClientProfile, ClientReply, ClientReplyPayload, ClientRequest, HostIdentity, OperationFailure,
    ProtocolRevision, ResourceChanges, SubscriptionInvalidated,
};
use meerkat_protocol::{decode_frame_ref, encode_frame};
use prost::Message as _;
use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc, oneshot};

/// Per-connection bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Frames waiting to be written.
    pub max_frames: usize,
    /// Their encoded bytes together (a single larger reply still goes alone).
    pub max_bytes: usize,
    /// From accepting the stream to the client's `ServiceHello`.
    pub handshake_timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_frames: 32,
            max_bytes: 16 * 1024 * 1024,
            handshake_timeout: Duration::from_secs(10),
        }
    }
}

/// Subscriptions owed an invalidation beyond which the connection is closed instead.
const MAX_OWED: usize = 64;

/// Requests read and not yet answered, per connection: twice what the Host lets one
/// connection have waiting on slow reads, so its other requests still go through; each
/// holds at most one reply in memory beyond the send queue.
const MAX_IN_FLIGHT: usize = 2 * crate::application::MAX_DEFERRED_PER_CONNECTION;

/// The shared connection handling after a transport authenticated its peer.
pub struct ConnectionSession;

impl ConnectionSession {
    /// Serves one connection until either side closes it, with the default [`Limits`].
    pub async fn run<T, D>(principal: Principal, transport: T, dispatcher: D)
    where
        T: AsyncRead + AsyncWrite + Send + Unpin + 'static,
        D: Dispatcher,
    {
        Self::run_with(Limits::default(), principal, transport, dispatcher).await;
    }

    pub async fn run_with<T, D>(limits: Limits, principal: Principal, transport: T, dispatcher: D)
    where
        T: AsyncRead + AsyncWrite + Send + Unpin + 'static,
        D: Dispatcher,
    {
        Self::run_registered(limits, principal, transport, dispatcher, None, None).await;
    }
    pub async fn run_registered<T, D>(
        limits: Limits,
        principal: Principal,
        transport: T,
        dispatcher: D,
        resource: Option<crate::remote::peer::attachments::ResourceContext>,
        registered: Option<oneshot::Sender<Arc<D::Connection>>>,
    ) where
        T: AsyncRead + AsyncWrite + Send + Unpin + 'static,
        D: Dispatcher,
    {
        Self::run_registered_with_mobile(
            limits, principal, transport, dispatcher, resource, registered, None,
        )
        .await;
    }
    pub async fn run_registered_with_mobile<T, D>(
        limits: Limits,
        principal: Principal,
        transport: T,
        dispatcher: D,
        resource: Option<crate::remote::peer::attachments::ResourceContext>,
        registered: Option<oneshot::Sender<Arc<D::Connection>>>,
        mobile: Option<crate::remote::mobile::MobileServices>,
    ) where
        T: AsyncRead + AsyncWrite + Send + Unpin + 'static,
        D: Dispatcher,
    {
        let budget = resource.as_ref().map(|r| r.budget.clone());
        let (mut reader, mut writer) = tokio::io::split(transport);
        let hello = match tokio::time::timeout(limits.handshake_timeout, async {
            if let Some(budget) = &budget {
                let frame = meerkat_connectivity::frame::read(&mut reader, budget).await?;
                Ok((frame.value, Some(frame.permit)))
            } else {
                read_frame(&mut reader)
                    .await
                    .map(|bytes| (bytes, None))
                    .map_err(std::io::Error::other)
            }
        })
        .await
        {
            Ok(Ok((bytes, permit))) => {
                let hello = match decode_client(&bytes) {
                    Some(pb::client_message::Kind::ServiceHello(hello)) => Some(hello),
                    _ => None,
                };
                drop(bytes);
                drop(permit);
                match hello {
                    Some(hello) => hello,
                    None => {
                        return refuse_budgeted(
                            &mut writer,
                            "handshake_required",
                            None,
                            budget.as_ref(),
                        )
                        .await;
                    }
                }
            }
            Ok(Err(error)) => {
                log::debug!("Local client left before its hello: {error}");
                return;
            }
            Err(_) => {
                return refuse_budgeted(&mut writer, "handshake_timeout", None, budget.as_ref())
                    .await;
            }
        };
        // Checked before the Host registers anything for this connection.
        if hello.protocol_revision != ProtocolRevision::CURRENT.0 {
            // Its own identity tells the client which side is the older one.
            let identity = dispatcher.identity().await.map(pb::HostIdentity::from);
            return refuse_budgeted(&mut writer, "revision_mismatch", identity, budget.as_ref())
                .await;
        }
        let Ok(profile) = ClientProfile::try_from(hello.profile) else {
            return refuse_budgeted(&mut writer, "unsupported_profile", None, budget.as_ref())
                .await;
        };
        if profile == ClientProfile::Mobile && mobile.is_none() && budget.is_some() {
            return refuse_budgeted(&mut writer, "unsupported_profile", None, budget.as_ref())
                .await;
        }
        let device = match &principal {
            Principal::Device { id, .. } => id.clone(),
            Principal::LocalUser => String::new(),
        };
        let role = if principal.is_owner() {
            AuthenticatedRole::Owner
        } else {
            AuthenticatedRole::Controller
        };
        let outbox = Arc::new(Outbox::with_budget(limits, budget.clone()));
        let Some((connection, identity)) = dispatcher
            .open(principal, profile, Box::new(Sink(outbox.clone())))
            .await
        else {
            return refuse_budgeted(&mut writer, "host_stopped", None, budget.as_ref()).await;
        };
        let connection = Arc::new(connection);
        if let Some(resource) = resource
            && !matches!(
                connection
                    .resource(crate::remote::peer::attachments::ResourceCommand::Attach(
                        resource
                    ))
                    .await,
                Ok(Ok(_))
            )
        {
            return refuse_budgeted(&mut writer, "unsupported", None, budget.as_ref()).await;
        }
        let capabilities = pb::ServiceCapabilities {
            github: true,
            github_icon_refresh: true,
            host_metrics: true,
            desktop: true,
            management: true,
        };
        let mut welcome = match negotiate(&hello, &identity, role, capabilities) {
            Ok(welcome) => welcome,
            Err(error) => {
                return refuse_budgeted(&mut writer, handshake_code(&error), None, budget.as_ref())
                    .await;
            }
        };
        if let Err(code) = dispatcher.service_ready(profile).await {
            return refuse_budgeted(&mut writer, code, None, budget.as_ref()).await;
        }
        if let Some(registered) = registered {
            let _ = registered.send(connection.clone());
        }
        if let Some(services) = &mobile {
            welcome.host_name = Some(services.host_name.to_string());
            welcome.relay_qad = services.relay_qad.clone();
            welcome.managed_connection = services.managed_connection.clone();
        }
        if send(
            &mut writer,
            pb::host_message::Kind::ServiceWelcome(welcome),
            budget.as_ref(),
        )
        .await
        .is_err()
        {
            return;
        }
        let writing = write_loop(outbox.clone(), writer);
        if profile == ClientProfile::Mobile
            && let Some(services) = mobile
        {
            let mobile = Arc::new(crate::remote::mobile::MobileSession::new(services));
            mobile.authenticated();
            let reading = mobile_loop(
                &outbox,
                connection.clone(),
                identity.clone(),
                reader,
                mobile,
                device,
            );
            tokio::select! { biased; () = writing => {}, () = reading => {} }
            outbox.close();
            return;
        }
        let reading = read_loop(&outbox, connection.as_ref(), &identity, reader);
        tokio::select! {
            () = writing => {}
            () = reading => {}
        }
        outbox.close();
        // Dropping the connection releases its context and subscriptions on the Host.
        drop(connection);
    }
}

fn handshake_code(error: &HandshakeError) -> &'static str {
    match error {
        HandshakeError::RevisionMismatch { .. } => "revision_mismatch",
        HandshakeError::UnsupportedProfile => "unsupported_profile",
        HandshakeError::InvalidField(_) => "incompatible",
    }
}

fn decode_client(bytes: &[u8]) -> Option<pb::client_message::Kind> {
    let body = decode_frame_ref(bytes).ok()?;
    pb::ClientMessage::decode(body).ok()?.kind
}

#[derive(Debug)]
struct FrameBuffer {
    bytes: Vec<u8>,
    _permit: Option<MemoryPermit>,
}
impl std::ops::Deref for FrameBuffer {
    type Target = Vec<u8>;
    fn deref(&self) -> &Self::Target {
        &self.bytes
    }
}
impl From<Vec<u8>> for FrameBuffer {
    fn from(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            _permit: None,
        }
    }
}
async fn send<W: AsyncWrite + Unpin>(
    writer: &mut W,
    kind: pb::host_message::Kind,
    budget: Option<&ConnectionBudget>,
) -> std::io::Result<()> {
    let message = pb::HostMessage { kind: Some(kind) };
    let permit = match budget {
        Some(budget) => Some(
            budget
                .acquire_control_frame(meerkat_protocol::encoded_frame_len(&message) as u32)
                .await
                .map_err(std::io::Error::other)?,
        ),
        None => None,
    };
    let frame = FrameBuffer {
        bytes: encode_frame(&message),
        _permit: permit,
    };
    write_frame(writer, &frame)
        .await
        .map_err(std::io::Error::other)?;
    writer.flush().await
}

/// Tells the peer why it is refused, then closes.
/// `identity` is the Host's own, given only for `revision_mismatch`.
pub(super) async fn refuse<W: AsyncWrite + Unpin>(
    writer: &mut W,
    code: &str,
    identity: Option<pb::HostIdentity>,
) {
    refuse_budgeted(writer, code, identity, None).await;
}
async fn refuse_budgeted<W: AsyncWrite + Unpin>(
    writer: &mut W,
    code: &str,
    identity: Option<pb::HostIdentity>,
    budget: Option<&ConnectionBudget>,
) {
    let error = pb::host_message::Kind::Error(pb::ConnectionError {
        code: code.into(),
        identity,
    });
    let _ = send(writer, error, budget).await;
    let _ = tokio::time::timeout(Duration::from_secs(1), writer.shutdown()).await;
}

/// A reply on its way, holding its request's slot until it is queued to be written; `Err`:
/// the Host stopped before answering.
type Answer = Pin<
    Box<
        dyn Future<
                Output = (
                    Result<(ClientReply, Option<MemoryPermit>), oneshot::error::RecvError>,
                    OwnedSemaphorePermit,
                ),
            > + Send,
    >,
>;

/// Reads requests and hands each to the Host as it comes, while their replies go out as
/// they come back.
async fn read_loop<C: DispatchConnection, R: AsyncRead + Unpin>(
    outbox: &Outbox,
    connection: &C,
    identity: &HostIdentity,
    reader: R,
) {
    let (answers, waiting) = mpsc::channel(MAX_IN_FLIGHT);
    tokio::select! {
        () = read_requests(outbox, connection, identity, reader, answers) => {}
        () = send_replies(outbox, waiting) => {}
    }
}

/// Dispatches requests in the order read, each as soon as one of [`MAX_IN_FLIGHT`] slots is
/// free: a client whose replies are not taken stops being read from.
async fn read_requests<C: DispatchConnection, R: AsyncRead + Unpin>(
    outbox: &Outbox,
    connection: &C,
    identity: &HostIdentity,
    mut reader: R,
    answers: mpsc::Sender<Answer>,
) {
    let slots = Arc::new(Semaphore::new(MAX_IN_FLIGHT));
    loop {
        let Ok(slot) = slots.clone().acquire_owned().await else {
            return;
        };
        let (bytes, permit) = if let Some(budget) = &outbox.budget {
            match meerkat_connectivity::frame::read_exchange(
                &mut reader,
                budget,
                meerkat_protocol::view::MAX_DESKTOP_REPLY_BYTES as u32,
            )
            .await
            {
                Ok(frame) => (frame.value, Some(frame.permit)),
                Err(_) => return,
            }
        } else {
            match read_frame(&mut reader).await {
                Ok(bytes) => (bytes, None),
                Err(_) => return,
            }
        };
        // Accounted(None) is valid for IPC; a peer must never reach that owner
        // fallback. Keep this invariant at the dispatch boundary as well as read_exchange.
        if outbox.budget.is_some() && permit.is_none() {
            outbox.fail("resource_limit");
            return;
        }
        if outbox.budget.is_some()
            && meerkat_protocol::decode_frame_ref(&bytes)
                .and_then(meerkat_protocol::peer_request::validate)
                .is_err()
        {
            outbox.fail("invalid_request");
            return;
        }
        let request = match decode_client(&bytes) {
            Some(pb::client_message::Kind::DesktopRequest(request)) => request,
            _ => {
                outbox.fail("unexpected_message");
                return;
            }
        };
        drop(bytes);
        let id = request.id.clone();
        let answer: Answer = match ClientRequest::try_from(request) {
            Ok(request) => {
                let reply = connection.request_accounted(request, permit);
                Box::pin(async move { (reply.await, slot) })
            }
            // A request that names itself is answered; one that cannot is a broken peer.
            Err(error) if !id.is_empty() && id.len() <= 256 => {
                let reply = ClientReply {
                    id,
                    identity: identity.clone(),
                    host_now_ms: None,
                    payload: ClientReplyPayload::Failure(Box::new(OperationFailure {
                        code: "invalid_request".into(),
                        message: error.to_string(),
                    })),
                };
                Box::pin(std::future::ready((Ok((reply, permit)), slot)))
            }
            Err(_) => {
                outbox.fail("invalid_request");
                return;
            }
        };
        if answers.send(answer).await.is_err() {
            return;
        }
    }
}

type MobileAnswer = Pin<
    Box<
        dyn Future<
                Output = (
                    Option<(pb::HostMessage, Option<MemoryPermit>)>,
                    OwnedSemaphorePermit,
                ),
            > + Send,
    >,
>;
async fn mobile_loop<C: DispatchConnection, R: AsyncRead + Unpin>(
    outbox: &Outbox,
    connection: Arc<C>,
    identity: HostIdentity,
    reader: R,
    mobile: Arc<crate::remote::mobile::MobileSession>,
    device: String,
) {
    let (answers, waiting) = mpsc::channel(MAX_IN_FLIGHT);
    let mut notifications = mobile.notifications(outbox.budget.clone());
    let notify = async {
        while let Some(messages) = notifications.next().await {
            for message in messages.messages {
                let Some(frame) = outbox.small_frame(message.kind.unwrap()) else {
                    return;
                };
                if !outbox.push_reply(frame).await {
                    return;
                }
            }
        }
    };
    tokio::select! {
        biased;
        () = read_mobile(outbox, connection, identity, reader, mobile, device, answers) => {},
        () = send_mobile_replies(outbox, waiting) => {},
        () = notify => {},
    }
}
/// Mobile uses its original envelope for conversations. Only these shared operations
/// use the desktop envelope on an authenticated mobile stream.
fn shared_mobile_operation(operation: &meerkat_protocol::view::ClientOperation) -> bool {
    use meerkat_protocol::view::{ClientOperation, ProjectOperation};
    match operation {
        ClientOperation::ResourceTransfer(_) => true,
        ClientOperation::Projects(ProjectOperation::Workspace(operation)) => {
            operation.is_github_read()
        }
        _ => false,
    }
}

async fn read_mobile<C: DispatchConnection, R: AsyncRead + Unpin>(
    outbox: &Outbox,
    connection: Arc<C>,
    identity: HostIdentity,
    mut reader: R,
    mobile: Arc<crate::remote::mobile::MobileSession>,
    device: String,
    answers: mpsc::Sender<MobileAnswer>,
) {
    let slots = Arc::new(Semaphore::new(MAX_IN_FLIGHT));
    loop {
        let Ok(slot) = slots.clone().acquire_owned().await else {
            return;
        };
        let (bytes, permit) = match &outbox.budget {
            Some(budget) => match meerkat_connectivity::frame::read_exchange(
                &mut reader,
                budget,
                meerkat_protocol::view::MAX_DESKTOP_REPLY_BYTES as u32,
            )
            .await
            {
                Ok(frame) => (frame.value, Some(frame.permit)),
                Err(_) => return,
            },
            None => match read_frame(&mut reader).await {
                Ok(bytes) => (bytes, None),
                Err(_) => return,
            },
        };
        if outbox.budget.is_some()
            && meerkat_protocol::decode_frame_ref(&bytes)
                .and_then(meerkat_protocol::peer_request::validate)
                .is_err()
        {
            return;
        }
        let kind = decode_client(&bytes);
        drop(bytes);
        let answer: MobileAnswer = match kind {
            Some(pb::client_message::Kind::Request(request)) => {
                let prepared = mobile.prepare(request, outbox.budget.is_some());
                let mobile = mobile.clone();
                let device = device.clone();
                Box::pin(async move {
                    (
                        Some(mobile.handle_prepared(device, prepared, permit).await),
                        slot,
                    )
                })
            }
            Some(pb::client_message::Kind::UpdatesUnsubscribe(unsubscribe)) => {
                mobile.unsubscribe(&unsubscribe.id);
                continue;
            }
            Some(pb::client_message::Kind::DesktopRequest(request)) => {
                let id = request.id.clone();
                let identity = identity.clone();
                match ClientRequest::try_from(request) {
                    Ok(request) if shared_mobile_operation(&request.operation) => {
                        let reply = connection.request_accounted(request, permit);
                        Box::pin(async move {
                            (
                                reply.await.ok().map(|(r, p)| {
                                    (
                                        pb::HostMessage {
                                            kind: Some(pb::host_message::Kind::DesktopReply(
                                                r.into(),
                                            )),
                                        },
                                        p,
                                    )
                                }),
                                slot,
                            )
                        })
                    }
                    _ => Box::pin(std::future::ready((
                        Some((
                            pb::HostMessage {
                                kind: Some(pb::host_message::Kind::DesktopReply(
                                    ClientReply {
                                        id,
                                        identity,
                                        host_now_ms: None,
                                        payload: ClientReplyPayload::Failure(Box::new(
                                            OperationFailure {
                                                code: "unsupported".into(),
                                                message: "Operation unavailable on mobile".into(),
                                            },
                                        )),
                                    }
                                    .into(),
                                )),
                            },
                            permit,
                        )),
                        slot,
                    ))),
                }
            }
            _ => Box::pin(std::future::ready((
                Some((
                    crate::remote::protocol::connection_error(
                        crate::remote::protocol::ErrorCode::Unsupported,
                    ),
                    permit,
                )),
                slot,
            ))),
        };
        if answers.send(answer).await.is_err() {
            return;
        }
    }
}
async fn send_mobile_replies(outbox: &Outbox, mut answers: mpsc::Receiver<MobileAnswer>) {
    let mut waiting = FuturesUnordered::new();
    loop {
        tokio::select! {
            answer = answers.recv() => match answer { Some(answer) => waiting.push(answer), None => return },
            Some((reply, slot)) = waiting.next(), if !waiting.is_empty() => {
                let Some((message, mut permit)) = reply else { return; };
                let len = meerkat_protocol::encoded_frame_len(&message);
                if let Some(budget) = &outbox.budget && (permit.as_ref().is_none_or(|p| len.saturating_mul(2) > p.bytes() as usize) || len > budget.max_frame_bytes() as usize || len > meerkat_protocol::view::MAX_DESKTOP_REPLY_BYTES + 1024) { return; }
                let bytes = encode_frame(&message);
                drop(message);
                if let Some(p) = &mut permit { p.shrink_to(bytes.capacity() as u32); }
                if !outbox.push_reply(FrameBuffer { bytes, _permit: permit }).await { return; }
                drop(slot);
            }
        }
    }
}

/// Queues each reply as it comes back, matched to its request by ID (the order replies
/// leave in is not the order requests came in), waiting for room in the send queue.
async fn send_replies(outbox: &Outbox, mut answers: mpsc::Receiver<Answer>) {
    let mut waiting = FuturesUnordered::new();
    loop {
        tokio::select! {
            answer = answers.recv() => match answer {
                Some(answer) => waiting.push(answer),
                None => return,
            },
            Some((reply, slot)) = waiting.next(), if !waiting.is_empty() => {
                let Ok((reply, mut permit)) = reply else {
                    // The Host stopped before answering: what it did is unknown to the client.
                    outbox.fail("host_stopped");
                    return;
                };
                let message = pb::HostMessage { kind: Some(pb::host_message::Kind::DesktopReply(reply.into())) };
                let len = meerkat_protocol::encoded_frame_len(&message);
                if let Some(budget) = &outbox.budget {
                    if len > meerkat_protocol::view::MAX_DESKTOP_REPLY_BYTES + 1024 || len > budget.max_frame_bytes() as usize {
                        outbox.fail("resource_limit"); return;
                    }
                    // The exchange lease was reserved before decoding/dispatch. While
                    // encoding it covers the reply payload and this new byte buffer.
                    if permit.is_none() { outbox.fail("resource_limit"); return; }
                }
                let bytes = encode_frame(&message);
                drop(message);
                if let Some(permit) = &mut permit { permit.shrink_to(bytes.capacity() as u32); }
                let frame = FrameBuffer { bytes, _permit: permit };
                if !outbox.push_reply(frame).await {
                    return;
                }
                drop(slot);
            }
        }
    }
}

async fn write_loop<W: AsyncWrite + Unpin>(outbox: Arc<Outbox>, mut writer: W) {
    while let Some(next) = outbox.next().await {
        let last = matches!(next, Next::Last(_));
        let (Next::Frame(frame) | Next::Last(frame)) = next;
        if write_frame(&mut writer, &frame).await.is_err() || writer.flush().await.is_err() {
            return;
        }
        if last {
            let _ = writer.shutdown().await;
            return;
        }
    }
}

/// Hands the Host's deltas to the connection's queue without waiting.
struct Sink(Arc<Outbox>);

impl ChangeSink for Sink {
    fn deliver(&self, changes: ResourceChanges) {
        self.0.push_change(changes);
    }
}

enum Next {
    Frame(FrameBuffer),
    /// Sent, then the connection closes.
    Last(FrameBuffer),
}

struct Outbox {
    budget: Option<ConnectionBudget>,
    limits: Limits,
    state: Mutex<State>,
    /// The writer has something to send.
    ready: Notify,
    /// Room was made for a waiting reply.
    room: Notify,
}

#[derive(Default)]
struct State {
    frames: VecDeque<FrameBuffer>,
    bytes: usize,
    /// Subscriptions whose delta did not fit, with the identity and revision to tell.
    owed: BTreeMap<String, (HostIdentity, u64)>,
    /// A connection error to send last.
    failure: Option<String>,
    closed: bool,
}

impl Outbox {
    #[cfg(test)]
    fn new(limits: Limits) -> Self {
        Self::with_budget(limits, None)
    }
    fn with_budget(limits: Limits, budget: Option<ConnectionBudget>) -> Self {
        Self {
            budget,
            limits,
            state: Mutex::new(State::default()),
            ready: Notify::new(),
            room: Notify::new(),
        }
    }

    fn small_frame(&self, kind: pb::host_message::Kind) -> Option<FrameBuffer> {
        let message = pb::HostMessage { kind: Some(kind) };
        let permit = match &self.budget {
            Some(budget) => Some(
                budget
                    .try_control_frame(meerkat_protocol::encoded_frame_len(&message) as u32)
                    .ok()?,
            ),
            None => None,
        };
        Some(FrameBuffer {
            bytes: encode_frame(&message),
            _permit: permit,
        })
    }

    fn fits(&self, state: &State, len: usize) -> bool {
        (self.budget.is_none() && state.frames.is_empty())
            || (state.frames.len() < self.limits.max_frames
                && state.bytes + len <= self.limits.max_bytes)
    }

    /// From the Host's thread: queued if it fits, otherwise its subscription is owed an
    /// invalidation (and later deltas of it go the same way until that is sent).
    fn push_change(&self, changes: ResourceChanges) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.closed || state.failure.is_some() {
            return;
        }
        if let Some(owed) = state.owed.get_mut(&changes.subscription_id) {
            owed.1 = owed.1.max(changes.to_revision);
            return;
        }
        let message = pb::HostMessage {
            kind: Some(pb::host_message::Kind::ResourceChanges(
                changes.clone().into(),
            )),
        };
        let len = meerkat_protocol::encoded_frame_len(&message);
        let reservation = self
            .budget
            .as_ref()
            .map(|b| b.try_control_frame(len as u32));
        let reserved = reservation.as_ref().is_none_or(|p| p.is_ok());
        if state.frames.len() < self.limits.max_frames
            && state.bytes + len <= self.limits.max_bytes
            && reserved
        {
            let frame = FrameBuffer {
                bytes: encode_frame(&message),
                _permit: reservation.and_then(Result::ok),
            };
            state.bytes += frame.len();
            state.frames.push_back(frame);
        } else if state.owed.len() < MAX_OWED {
            log::info!(
                "Local client is not reading; subscription {} must resync",
                changes.subscription_id
            );
            state.owed.insert(
                changes.subscription_id,
                (changes.identity, changes.to_revision),
            );
        } else {
            state.failure = Some("backpressure".into());
        }
        drop(state);
        self.ready.notify_one();
    }

    /// Waits for room; false once the connection is closing.
    async fn push_reply(&self, frame: impl Into<FrameBuffer>) -> bool {
        let frame = frame.into();
        if self.budget.is_some() && frame.len() > self.limits.max_bytes {
            self.fail("resource_limit");
            return false;
        }
        loop {
            let room = self.room.notified();
            tokio::pin!(room);
            room.as_mut().enable();
            {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if state.closed || state.failure.is_some() {
                    return false;
                }
                if self.fits(&state, frame.len()) {
                    state.bytes += frame.len();
                    state.frames.push_back(frame);
                    drop(state);
                    self.ready.notify_one();
                    return true;
                }
            }
            room.await;
        }
    }

    /// Ends the connection with `code`, after what is already owed.
    fn fail(&self, code: &str) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.failure.get_or_insert_with(|| code.into());
        drop(state);
        self.ready.notify_one();
        self.room.notify_waiters();
    }

    fn close(&self) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).closed = true;
        self.ready.notify_one();
        self.room.notify_waiters();
    }

    /// The next frame to write: owed invalidations first, then the queue, then a closing
    /// error; `None` once closed.
    async fn next(&self) -> Option<Next> {
        loop {
            let ready = self.ready.notified();
            tokio::pin!(ready);
            ready.as_mut().enable();
            {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if state.closed {
                    return None;
                }
                if let Some((id, (identity, revision))) = state.owed.pop_first() {
                    let invalidated = SubscriptionInvalidated {
                        identity,
                        subscription_id: id,
                        revision,
                        reason: "backpressure".into(),
                    };
                    return self
                        .small_frame(pb::host_message::Kind::SubscriptionInvalidated(
                            invalidated.into(),
                        ))
                        .map(Next::Frame);
                }
                if let Some(frame) = state.frames.pop_front() {
                    state.bytes -= frame.len();
                    drop(state);
                    self.room.notify_waiters();
                    return Some(Next::Frame(frame));
                }
                if let Some(code) = state.failure.take() {
                    state.closed = true;
                    let error = pb::host_message::Kind::Error(pb::ConnectionError {
                        code,
                        identity: None,
                    });
                    return self.small_frame(error).map(Next::Last);
                }
            }
            ready.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_protocol::view::{Epoch, GlobalResource, HostId, ResourceChange, ResourceKey};

    fn identity() -> HostIdentity {
        HostIdentity {
            host_id: HostId::new("host").unwrap(),
            epoch: Epoch::new("epoch").unwrap(),
            protocol_revision: ProtocolRevision::CURRENT,
            service_version: "test".into(),
            process_id: None,
            os_name: None,
            os_version: None,
            config_dir: None,
        }
    }

    fn changes(id: &str, from: u64, to: u64) -> ResourceChanges {
        ResourceChanges {
            identity: identity(),
            subscription_id: id.into(),
            from_revision: from,
            to_revision: to,
            changes: vec![ResourceChange {
                key: ResourceKey::Global(GlobalResource::Projects),
                revision: to,
            }],
        }
    }

    fn decode(next: Next) -> pb::host_message::Kind {
        let (Next::Frame(frame) | Next::Last(frame)) = next;
        pb::HostMessage::decode(decode_frame(&frame).unwrap().as_slice())
            .unwrap()
            .kind
            .unwrap()
    }

    #[tokio::test]
    async fn a_delta_that_does_not_fit_becomes_an_invalidation_sent_first() {
        let outbox = Outbox::new(Limits {
            max_frames: 2,
            ..Limits::default()
        });
        outbox.push_change(changes("a", 1, 2));
        outbox.push_change(changes("b", 1, 3));
        // Full: neither is dropped silently.
        outbox.push_change(changes("a", 2, 4));
        outbox.push_change(changes("a", 4, 5));
        match decode(outbox.next().await.unwrap()) {
            pb::host_message::Kind::SubscriptionInvalidated(invalid) => {
                assert_eq!(invalid.subscription_id, "a");
                assert_eq!(invalid.revision, 5);
                assert_eq!(invalid.reason, "backpressure");
            }
            other => panic!("{other:?}"),
        }
        let queued: Vec<_> = [outbox.next().await.unwrap(), outbox.next().await.unwrap()]
            .into_iter()
            .map(decode)
            .collect();
        assert!(matches!(
            &queued[..],
            [
                pb::host_message::Kind::ResourceChanges(_),
                pb::host_message::Kind::ResourceChanges(_)
            ]
        ));
    }

    #[tokio::test]
    async fn the_byte_bound_holds_but_one_large_reply_still_goes() {
        let outbox = Arc::new(Outbox::new(Limits {
            max_bytes: 100,
            ..Limits::default()
        }));
        assert!(outbox.push_reply(vec![0; 500]).await, "alone it goes");
        let waiting = tokio::spawn({
            let outbox = outbox.clone();
            async move { outbox.push_reply(vec![1; 10]).await }
        });
        tokio::task::yield_now().await;
        assert!(!waiting.is_finished(), "waits for room");
        assert!(matches!(outbox.next().await, Some(Next::Frame(f)) if f.len() == 500));
        assert!(waiting.await.unwrap());
    }

    /// Requests held for the test to answer, by ID.
    type Held = Vec<(String, oneshot::Sender<ClientReply>)>;

    /// A dispatcher answering each request at once, except those whose ID starts with
    /// `slow`: they wait until the test answers them.
    #[derive(Clone, Default)]
    struct Fake {
        held: Arc<Mutex<Held>>,
        seen: Arc<std::sync::atomic::AtomicUsize>,
    }

    fn reply(id: String) -> ClientReply {
        ClientReply {
            id,
            identity: identity(),
            host_now_ms: None,
            payload: ClientReplyPayload::Acknowledged(Box::new(
                meerkat_protocol::view::OperationAcknowledged { revision: None },
            )),
        }
    }

    impl Dispatcher for Fake {
        type Connection = Fake;
        async fn identity(&self) -> Option<HostIdentity> {
            Some(identity())
        }
        fn open(
            &self,
            _principal: Principal,
            _profile: ClientProfile,
            _changes: Box<dyn ChangeSink>,
        ) -> impl std::future::Future<Output = Option<(Fake, HostIdentity)>> + Send {
            let fake = self.clone();
            async move { Some((fake, identity())) }
        }
    }

    impl DispatchConnection for Fake {
        fn resource(
            &self,
            _command: crate::remote::peer::attachments::ResourceCommand,
        ) -> oneshot::Receiver<crate::remote::peer::attachments::ResourceResult> {
            let (reply, receive) = oneshot::channel();
            let _ = reply.send(Ok(crate::remote::peer::attachments::ResourceReply::Ready));
            receive
        }

        fn request(&self, request: ClientRequest) -> tokio::sync::oneshot::Receiver<ClientReply> {
            let (sender, receiver) = tokio::sync::oneshot::channel();
            self.seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if request.id.starts_with("slow") {
                self.held.lock().unwrap().push((request.id, sender));
            } else {
                let _ = sender.send(reply(request.id));
            }
            receiver
        }
    }

    impl Fake {
        fn answer(&self, id: &str) {
            let mut held = self.held.lock().unwrap();
            let at = held.iter().position(|(held, _)| held == id).unwrap();
            let (id, sender) = held.remove(at);
            let _ = sender.send(reply(id));
        }
        fn seen(&self) -> usize {
            self.seen.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    /// A client of a session served by `fake`, past the handshake.
    async fn served(fake: &Fake) -> tokio::io::DuplexStream {
        let (mut client, server) = tokio::io::duplex(1 << 20);
        tokio::spawn(ConnectionSession::run(
            Principal::LocalUser,
            server,
            fake.clone(),
        ));
        let hello = pb::client_message::Kind::ServiceHello(pb::ServiceHello {
            request_id: "hello".into(),
            protocol_revision: ProtocolRevision::CURRENT.0,
            profile: pb::ClientProfile::Desktop as i32,
        });
        let frame = encode_frame(&pb::ClientMessage { kind: Some(hello) });
        write_frame(&mut client, &frame).await.unwrap();
        assert!(matches!(
            next_from_host(&mut client).await,
            pb::host_message::Kind::ServiceWelcome(_)
        ));
        client
    }

    async fn ask(client: &mut tokio::io::DuplexStream, id: &str) {
        let request = ClientRequest {
            id: id.into(),
            epoch: None,
            operation: meerkat_protocol::view::ClientOperation::ReadSettings,
        };
        let kind = pb::client_message::Kind::DesktopRequest(request.into());
        let frame = encode_frame(&pb::ClientMessage { kind: Some(kind) });
        write_frame(client, &frame).await.unwrap();
    }

    async fn next_from_host(client: &mut tokio::io::DuplexStream) -> pb::host_message::Kind {
        let bytes = tokio::time::timeout(Duration::from_secs(5), read_frame(client))
            .await
            .expect("a frame in time")
            .unwrap();
        pb::HostMessage::decode(decode_frame(&bytes).unwrap().as_slice())
            .unwrap()
            .kind
            .unwrap()
    }

    async fn replied(client: &mut tokio::io::DuplexStream) -> String {
        match next_from_host(client).await {
            pb::host_message::Kind::DesktopReply(reply) => reply.id,
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn a_reply_that_takes_long_does_not_hold_up_the_next_request() {
        let fake = Fake::default();
        let mut client = served(&fake).await;
        ask(&mut client, "slow-1").await;
        ask(&mut client, "fast").await;
        assert_eq!(replied(&mut client).await, "fast", "answered meanwhile");
        fake.answer("slow-1");
        assert_eq!(replied(&mut client).await, "slow-1", "matched by its ID");
    }

    #[tokio::test]
    async fn requests_waiting_for_replies_are_bounded() {
        let fake = Fake::default();
        let mut client = served(&fake).await;
        for n in 0..=MAX_IN_FLIGHT {
            ask(&mut client, &format!("slow-{n}")).await;
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while fake.seen() < MAX_IN_FLIGHT {
            assert!(std::time::Instant::now() < deadline, "{}", fake.seen());
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(fake.seen(), MAX_IN_FLIGHT, "the one beyond is not read yet");
        fake.answer("slow-0");
        assert_eq!(replied(&mut client).await, "slow-0");
        while fake.seen() <= MAX_IN_FLIGHT {
            assert!(
                std::time::Instant::now() < deadline,
                "read once there is room"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    #[tokio::test]
    async fn too_many_owed_subscriptions_close_the_connection() {
        let outbox = Outbox::new(Limits {
            max_frames: 1,
            ..Limits::default()
        });
        outbox.push_change(changes("queued", 1, 2));
        for n in 0..=MAX_OWED {
            outbox.push_change(changes(&format!("s{n}"), 1, 2));
        }
        let mut last = None;
        while let Some(next) = outbox.next().await {
            last = Some(decode(next));
        }
        assert!(
            matches!(last, Some(pb::host_message::Kind::Error(ref e)) if e.code == "backpressure"),
            "{last:?}"
        );
    }
    async fn mobile_served(
        handler: crate::remote::control::Handler,
        catalog: crate::remote::catalog::Catalog,
        budget: ConnectionBudget,
    ) -> (tokio::io::DuplexStream, tokio::task::JoinHandle<()>) {
        let (mut client, server) = tokio::io::duplex(8 * 1024 * 1024);
        let services = crate::remote::mobile::MobileServices {
            catalog,
            control: Some(handler),
            host_name: Arc::from("fixture"),
            relay_qad: None,
            managed_connection: None,
        };
        let task = tokio::spawn(ConnectionSession::run_registered_with_mobile(
            Default::default(),
            Principal::Device {
                id: "device".into(),
                role: meerkat_protocol::view::DeviceRole::Controller,
            },
            server,
            Fake::default(),
            Some(crate::remote::peer::attachments::ResourceContext {
                network_id: [1; 32],
                budget,
            }),
            None,
            Some(services),
        ));
        let message = pb::ClientMessage {
            kind: Some(pb::client_message::Kind::ServiceHello(pb::ServiceHello {
                request_id: "hello".into(),
                profile: pb::ClientProfile::Mobile as i32,
                protocol_revision: ProtocolRevision::CURRENT.0,
            })),
        };
        write_frame(&mut client, &encode_frame(&message))
            .await
            .unwrap();
        assert!(matches!(
            next_from_host(&mut client).await,
            pb::host_message::Kind::ServiceWelcome(_)
        ));
        (client, task)
    }
    fn mobile_budget() -> ConnectionBudget {
        ConnectionBudget::new(
            meerkat_connectivity::budget::GlobalControlBudget::isolated_for_test(),
            meerkat_protocol::connectivity::PeerCapabilities {
                max_frame_bytes: 128 * 1024 * 1024,
                max_bulk_streams: 4,
            },
        )
        .unwrap()
    }
    async fn send_mobile(client: &mut tokio::io::DuplexStream, id: &str, kind: pb::request::Kind) {
        write_frame(
            client,
            &encode_frame(&pb::ClientMessage {
                kind: Some(pb::client_message::Kind::Request(pb::Request {
                    id: id.into(),
                    kind: Some(kind),
                })),
            }),
        )
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn mobile_catalog_fresh_wait_does_not_block_control_and_teardown_releases_online() {
        let catalog = crate::remote::catalog::Catalog::default();
        catalog.defer();
        let handler = crate::remote::control::Handler::new(|job| {
            job.finish(crate::remote::control::Reply::from(
                pb::control_reply::Kind::Options(pb::OptionsResult::default()),
            ))
        });
        let budget = mobile_budget();
        let (mut client, task) = mobile_served(handler, catalog.clone(), budget.clone()).await;
        assert!(catalog.is_online());
        send_mobile(
            &mut client,
            "slow",
            pb::request::Kind::Catalog(pb::CatalogRequest {
                source_filter: None,
                kind: Some(pb::catalog_request::Kind::Sessions(
                    pb::SessionsRequest::default(),
                )),
            }),
        )
        .await;
        send_mobile(
            &mut client,
            "fast",
            pb::request::Kind::Control(pb::ControlRequest {
                kind: Some(pb::control_request::Kind::Options(pb::Options {})),
            }),
        )
        .await;
        assert!(
            matches!(next_from_host(&mut client).await, pb::host_message::Kind::Reply(r) if r.id == "fast")
        );
        catalog.publish(Vec::new(), false, None);
        assert!(
            matches!(next_from_host(&mut client).await, pb::host_message::Kind::Reply(r) if r.id == "slow")
        );
        drop(client);
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap();
        assert!(!catalog.is_online());
        assert_eq!(budget.snapshot().global_control_bytes, 0);
    }
    #[tokio::test]
    async fn mobile_queued_owner_payload_retains_actual_lease_after_network_cancellation() {
        let (queued, mut jobs) = mpsc::unbounded_channel();
        let handler = crate::remote::control::Handler::new(move |job| {
            queued.send(job).unwrap();
        });
        let catalog = crate::remote::catalog::Catalog::default();
        let budget = mobile_budget();
        let (mut client, task) = mobile_served(handler, catalog.clone(), budget.clone()).await;
        send_mobile(
            &mut client,
            "held",
            pb::request::Kind::Control(pb::ControlRequest {
                kind: Some(pb::control_request::Kind::Send(pb::Send {
                    id: "held".into(),
                    epoch: "epoch".into(),
                    provider: pb::Provider::Codex as i32,
                    session_id: "session".into(),
                    text: "x".repeat(1024 * 1024),
                    attachments: Vec::new(),
                })),
            }),
        )
        .await;
        let job = jobs.recv().await.unwrap();
        let crate::remote::control::Request::Change(crate::remote::control::Change::Send {
            text,
            ..
        }) = &job.request
        else {
            panic!("send")
        };
        assert!(text.capacity() >= 1024 * 1024);
        drop(client);
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap();
        assert!(!catalog.is_online());
        assert!(!job.pending());
        assert!(budget.snapshot().global_control_bytes >= 32 * 1024 * 1024);
        // The actual queued payload is still owned here, even though its network future ended.
        drop(job);
        assert_eq!(budget.snapshot().global_control_bytes, 0);
    }
    fn mobile_pipeline(
        handler: crate::remote::control::Handler,
        catalog: crate::remote::catalog::Catalog,
        budget: ConnectionBudget,
    ) -> (
        tokio::io::DuplexStream,
        tokio::task::JoinHandle<()>,
        Arc<crate::remote::mobile::MobileSession>,
    ) {
        let (client, server) = tokio::io::duplex(8 * 1024 * 1024);
        let mobile = Arc::new(crate::remote::mobile::MobileSession::new(
            crate::remote::mobile::MobileServices {
                catalog,
                control: Some(handler),
                host_name: Arc::from("fixture"),
                relay_qad: None,
                managed_connection: None,
            },
        ));
        mobile.authenticated();
        let observed = mobile.clone();
        let task = tokio::spawn(async move {
            let outbox = Arc::new(Outbox::with_budget(Limits::default(), Some(budget)));
            let (reader, writer) = tokio::io::split(server);
            tokio::select! { () = write_loop(outbox.clone(), writer) => {}, () = mobile_loop(&outbox, Arc::new(Fake::default()), identity(), reader, mobile, "device".into()) => {} }
            outbox.close();
        });
        (client, task, observed)
    }
    fn subscribe(scope: pb::updates_subscribe::Scope) -> pb::request::Kind {
        pb::request::Kind::UpdatesSubscribe(pb::UpdatesSubscribe { scope: Some(scope) })
    }
    async fn unsubscribe_frame(client: &mut tokio::io::DuplexStream, id: &str) {
        write_frame(
            client,
            &encode_frame(&pb::ClientMessage {
                kind: Some(pb::client_message::Kind::UpdatesUnsubscribe(
                    pb::UpdatesUnsubscribe { id: id.into() },
                )),
            }),
        )
        .await
        .unwrap();
    }
    async fn control_barrier(client: &mut tokio::io::DuplexStream) {
        send_mobile(
            client,
            "barrier",
            pb::request::Kind::Control(pb::ControlRequest {
                kind: Some(pb::control_request::Kind::Options(pb::Options {})),
            }),
        )
        .await;
        assert!(
            matches!(next_from_host(client).await, pb::host_message::Kind::Reply(r) if r.id == "barrier")
        );
    }
    fn options_job(job: crate::remote::control::Job) {
        job.finish(crate::remote::control::Reply::from(
            pb::control_reply::Kind::Options(pb::OptionsResult::default()),
        ));
    }
    async fn assert_no_subscribed_update(
        client: &mut tokio::io::DuplexStream,
        mobile: &crate::remote::mobile::MobileSession,
        catalog: &crate::remote::catalog::Catalog,
    ) {
        assert!(
            mobile.updates.lock().unwrap().is_empty(),
            "unsubscribe must cancel setup that was already received"
        );
        catalog.invalidate_history();
        assert!(
            tokio::time::timeout(Duration::from_millis(150), read_frame(client))
                .await
                .is_err(),
            "cancelled subscription emitted an update"
        );
    }
    #[tokio::test]
    async fn mobile_deferred_subscribe_cannot_resurrect_after_unsubscribe_during_freshness() {
        let catalog = crate::remote::catalog::Catalog::default();
        catalog.defer();
        let (mut client, task, mobile) = mobile_pipeline(
            crate::remote::control::Handler::new(options_job),
            catalog.clone(),
            mobile_budget(),
        );
        let id = "00000000-0000-4000-8000-000000000001";
        send_mobile(
            &mut client,
            id,
            subscribe(pb::updates_subscribe::Scope::Catalog(pb::CatalogScope {
                source_filter: None,
            })),
        )
        .await;
        unsubscribe_frame(&mut client, id).await;
        control_barrier(&mut client).await;
        catalog.publish(Vec::new(), false, None);
        assert!(
            matches!(next_from_host(&mut client).await, pb::host_message::Kind::Reply(r) if r.id == id)
        );
        assert_no_subscribed_update(&mut client, &mobile, &catalog).await;
        drop(client);
        task.await.unwrap();
    }
    #[tokio::test]
    async fn mobile_deferred_subscribe_cannot_resurrect_after_unsubscribe_during_owned_lookup() {
        let catalog = crate::remote::catalog::Catalog::default();
        let (queued, mut jobs) = mpsc::unbounded_channel();
        let handler = crate::remote::control::Handler::new(move |job| {
            if matches!(
                job.request,
                crate::remote::control::Request::Conversation { .. }
            ) {
                queued.send(job).unwrap();
            } else {
                options_job(job);
            }
        });
        let (mut client, task, mobile) = mobile_pipeline(handler, catalog.clone(), mobile_budget());
        let id = "00000000-0000-4000-8000-000000000002";
        send_mobile(
            &mut client,
            id,
            subscribe(pb::updates_subscribe::Scope::Conversation(
                pb::ConversationScope {
                    source_filter: None,
                    provider: pb::Provider::Codex as i32,
                    session_id: "owned".into(),
                },
            )),
        )
        .await;
        let job = jobs.recv().await.unwrap();
        unsubscribe_frame(&mut client, id).await;
        control_barrier(&mut client).await;
        job.finish(crate::remote::control::Reply::from(
            pb::control_reply::Kind::Conversation(pb::Snapshot {
                session: Some(pb::snapshot::Session {
                    session_id: "owned".into(),
                    kind: pb::SessionKind::Owned as i32,
                    ..Default::default()
                }),
                ..Default::default()
            }),
        ));
        assert!(
            matches!(next_from_host(&mut client).await, pb::host_message::Kind::Reply(r) if r.id == id)
        );
        assert_no_subscribed_update(&mut client, &mobile, &catalog).await;
        drop(client);
        task.await.unwrap();
    }
    #[tokio::test]
    async fn mobile_large_subscribe_id_is_bounded_before_wait_or_owned_lease_handoff() {
        let catalog = crate::remote::catalog::Catalog::default();
        catalog.defer();
        let (queued, mut jobs) = mpsc::unbounded_channel();
        let handler = crate::remote::control::Handler::new(move |job| {
            if matches!(
                job.request,
                crate::remote::control::Request::Conversation { .. }
            ) {
                queued.send(job).unwrap();
            } else {
                options_job(job);
            }
        });
        let budget = mobile_budget();
        let (mut client, task, _) = mobile_pipeline(handler, catalog.clone(), budget.clone());
        send_mobile(
            &mut client,
            &"x".repeat(4 * 1024 * 1024),
            subscribe(pb::updates_subscribe::Scope::Conversation(
                pb::ConversationScope {
                    source_filter: None,
                    provider: pb::Provider::Codex as i32,
                    session_id: "owned".into(),
                },
            )),
        )
        .await;
        // Reader must pass the large invalid request without transferring anything to the owner.
        send_mobile(
            &mut client,
            "barrier",
            pb::request::Kind::Control(pb::ControlRequest {
                kind: Some(pb::control_request::Kind::Options(pb::Options {})),
            }),
        )
        .await;
        let first = next_from_host(&mut client).await;
        assert!(
            matches!(first, pb::host_message::Kind::Error(pb::ConnectionError { ref code, .. }) if code == "invalid_input"),
            "invalid UUID was not rejected before freshness: {first:?}"
        );
        assert!(
            matches!(next_from_host(&mut client).await, pb::host_message::Kind::Reply(r) if r.id == "barrier")
        );
        catalog.publish(Vec::new(), false, None);
        assert!(
            tokio::time::timeout(Duration::from_millis(100), jobs.recv())
                .await
                .is_err(),
            "invalid ID reached the owned-ID owner"
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(150), read_frame(&mut client))
                .await
                .is_err()
        );
        drop(client);
        task.await.unwrap();
        assert_eq!(budget.snapshot().global_control_bytes, 0);
    }
    #[tokio::test]
    async fn mobile_encoding_refuses_before_allocating_beyond_actual_returned_lease() {
        let budget = mobile_budget();
        let outbox = Outbox::with_budget(Limits::default(), Some(budget.clone()));
        let permit = budget.acquire_control_batch(2048).await.unwrap();
        let (answers, waiting) = mpsc::channel(1);
        let slot = Arc::new(Semaphore::new(1)).acquire_owned().await.unwrap();
        let message = crate::remote::protocol::refused("x".repeat(1024 * 1024), "not_found");
        let answer: MobileAnswer =
            Box::pin(std::future::ready((Some((message, Some(permit))), slot)));
        answers
            .send(answer)
            .await
            .unwrap_or_else(|_| panic!("queue"));
        let mut sending = Box::pin(send_mobile_replies(&outbox, waiting));
        let mut context = std::task::Context::from_waker(futures_util::task::noop_waker_ref());
        let (poll, largest) = crate::application::reply_budget::tests::watched(|| {
            std::future::Future::poll(sending.as_mut(), &mut context)
        });
        assert!(poll.is_ready());
        eprintln!(
            "oversized reply refusal: largest_encoder_allocation={largest}, returned_lease=2048"
        );
        assert!(
            largest < 2048,
            "encoding allocated beyond the returned lease: {largest}"
        );
        let state = outbox.state.lock().unwrap();
        assert!(
            state.frames.is_empty(),
            "encoded a MiB reply with a 2 KiB lease"
        );
        assert_eq!(budget.snapshot().global_control_bytes, 0);
    }

    #[tokio::test]
    async fn mobile_timeout_reply_stays_accounted_after_owner_drop_before_encoding() {
        for wait_for_timeout in [false, true] {
            let budget = mobile_budget();
            let outbox = Arc::new(Outbox::with_budget(Limits::default(), Some(budget.clone())));
            let (queued, mut jobs) = mpsc::unbounded_channel();
            let handler = crate::remote::control::Handler::new(move |job| {
                queued.send(job).unwrap();
            });
            let mobile = Arc::new(crate::remote::mobile::MobileSession::new(
                crate::remote::mobile::MobileServices {
                    catalog: Default::default(),
                    control: Some(handler),
                    host_name: Arc::from("fixture"),
                    relay_qad: None,
                    managed_connection: None,
                },
            ));
            let (mut client, server) = tokio::io::duplex(1024 * 1024);
            let (answers, mut waiting) = mpsc::channel(1);
            let reader_box = outbox.clone();
            let reading = tokio::spawn(async move {
                read_mobile(
                    &reader_box,
                    Arc::new(Fake::default()),
                    identity(),
                    server,
                    mobile,
                    "device".into(),
                    answers,
                )
                .await;
            });
            send_mobile(
                &mut client,
                "timeout",
                pb::request::Kind::Control(pb::ControlRequest {
                    kind: Some(pb::control_request::Kind::Conversation(pb::Conversation {
                        provider: pb::Provider::Codex as i32,
                        session_id: "held".into(),
                        since: None,
                    })),
                }),
            )
            .await;
            // This future came from the production framed reader; inspect its returned
            // owner envelope before the production encoder gets access to it.
            let answer = waiting.recv().await.unwrap();
            let resolving = tokio::spawn(answer);
            let mut job = Some(jobs.recv().await.unwrap());
            assert!(budget.snapshot().global_control_bytes > 32 * 1024 * 1024);
            if !wait_for_timeout {
                drop(job.take());
            }
            let (reply, slot) = tokio::time::timeout(Duration::from_secs(8), resolving)
                .await
                .unwrap()
                .unwrap();
            drop(job);
            let (message, permit) = reply.unwrap();
            let permit = permit.unwrap();
            let Some(pb::host_message::Kind::Reply(reply)) = &message.kind else {
                panic!("timeout reply")
            };
            let Some(pb::reply::Result::Error(error)) = &reply.result else {
                panic!("timeout error")
            };
            assert_eq!(error, "control_timeout");
            let actual_payload_capacity = reply.id.capacity() + error.capacity();
            assert_eq!(permit.bytes(), 2048);
            assert!(
                actual_payload_capacity + meerkat_protocol::encoded_frame_len(&message)
                    <= permit.bytes() as usize
            );
            assert_eq!(
                budget.snapshot().global_control_bytes,
                2048,
                "the large owner lease must already be gone"
            );
            let (ready, receive) = mpsc::channel(1);
            let answer: MobileAnswer =
                Box::pin(std::future::ready((Some((message, Some(permit))), slot)));
            ready.send(answer).await.unwrap_or_else(|_| panic!("queue"));
            let mut encoding = Box::pin(send_mobile_replies(&outbox, receive));
            let mut context = std::task::Context::from_waker(futures_util::task::noop_waker_ref());
            let (_, largest) = crate::application::reply_budget::tests::watched(|| {
                std::future::Future::poll(encoding.as_mut(), &mut context)
            });
            assert!(
                largest <= 2048,
                "timeout encoding allocated {largest} after owner release"
            );
            {
                let state = outbox.state.lock().unwrap();
                let frame = state.frames.front().expect("queued timeout frame");
                assert_eq!(
                    frame.bytes.capacity(),
                    frame._permit.as_ref().unwrap().bytes() as usize
                );
                assert_eq!(
                    budget.snapshot().global_control_bytes as usize,
                    frame.bytes.capacity()
                );
                eprintln!(
                    "timeout wait={wait_for_timeout}: actual_payload_capacity={actual_payload_capacity}, returned_lease=2048, largest_encoder_allocation={largest}, encoded_capacity={}, queued_permit={}",
                    frame.bytes.capacity(),
                    frame._permit.as_ref().unwrap().bytes()
                );
            }
            drop(encoding);
            drop(ready);
            drop(client);
            reading.abort();
            let _ = reading.await;
            drop(outbox);
            assert_eq!(budget.snapshot().global_control_bytes, 0);
        }
    }
}
