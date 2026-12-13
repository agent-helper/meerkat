//! Real peer mobile fixture; business requests use the unchanged protobuf handler.
#![allow(dead_code)]
use meerkat_client::DeviceKey;
use meerkat_connectivity::{Endpoint, PeerConnection, SecretKey, control::ControlTransport};
pub use meerkat_host::remote::protocol::{ClientMessage, HostMessage};
pub use meerkat_protocol::v1 as pb;
use meerkat_protocol::{decode_frame, encode_frame};
pub use pb::host_message::Kind as Host;
use prost::Message as _;
use std::{sync::Mutex, time::Duration};
use tokio::io::{AsyncRead, AsyncWrite};
pub const WAIT: Duration = Duration::from_secs(5);
pub type QrPayload = meerkat_connectivity::pairing_link::PairingCode;
pub struct Phone {
    pub key: DeviceKey,
    pub device_id: Mutex<Option<String>>,
}
impl Phone {
    pub fn new() -> Self {
        Self {
            key: DeviceKey::generate().unwrap(),
            device_id: Mutex::new(None),
        }
    }
}
// Endpoint and connection are held for exactly the lifetime of the stream.
pub struct Ws {
    stream: ControlTransport,
    _endpoint: Endpoint,
    _connection: PeerConnection,
}
impl AsyncRead for Ws {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}
impl AsyncWrite for Ws {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.stream).poll_write(cx, buf)
    }
    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.stream).poll_flush(cx)
    }
    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}
pub async fn pair(phone: &Phone, qr: &QrPayload) -> (Ws, String) {
    let endpoint = Endpoint::bind(Default::default(), SecretKey::generate())
        .await
        .unwrap();
    let connection = endpoint
        .connect_candidates(&qr.candidates(), &Default::default())
        .await
        .unwrap();
    let paired = meerkat_client::peer::pair_peer_from_code_with_key(
        connection,
        qr,
        &[],
        "Phone",
        phone.key.clone(),
    )
    .await
    .unwrap();
    let id = paired.credentials.device_id.clone();
    *phone.device_id.lock().unwrap() = Some(id.clone());
    (service(endpoint, paired.peer).await, id)
}
async fn service(endpoint: Endpoint, peer: meerkat_client::peer::AuthenticatedPeer) -> Ws {
    let connection = peer.connection.clone();
    let stream = meerkat_connectivity::control::into_stream(
        peer.connection,
        peer.control,
        peer.capabilities.max_frame_bytes,
    )
    .unwrap();
    let mut ws = Ws {
        stream,
        _endpoint: endpoint,
        _connection: connection,
    };
    send(
        &mut ws,
        &client(pb::client_message::Kind::ServiceHello(pb::ServiceHello {
            request_id: "mobile-service".into(),
            profile: pb::ClientProfile::Mobile as i32,
            protocol_revision: meerkat_protocol::view::ProtocolRevision::CURRENT.0,
        })),
    )
    .await;
    assert!(matches!(
        kind(&recv(&mut ws).await),
        Some(Host::ServiceWelcome(_))
    ));
    ws
}
/// Wraps one branch of `ClientMessage`.
pub fn client(kind: pb::client_message::Kind) -> ClientMessage {
    ClientMessage { kind: Some(kind) }
}

/// A request with `kind` under `id`.
pub fn request(id: &str, kind: pb::request::Kind) -> ClientMessage {
    client(pb::client_message::Kind::Request(pb::Request {
        id: id.into(),
        kind: Some(kind),
    }))
}

/// The phone's `change` under `id`.
pub fn control(id: &str, change: &meerkat_host::remote::control::Change) -> ClientMessage {
    request(id, pb::request::Kind::Control(change.to_pb()))
}

/// The branch a message from the computer is, if any.
pub fn kind(message: &Option<HostMessage>) -> Option<&Host> {
    message.as_ref()?.kind.as_ref()
}

/// Wraps one branch of `HostMessage`.
pub fn host(kind: Host) -> Option<HostMessage> {
    Some(HostMessage { kind: Some(kind) })
}

/// The notification that subscription `id` changed.
pub fn updates(id: &str) -> Option<HostMessage> {
    host(Host::Updates(pb::Updates { id: id.into() }))
}

/// Sends one message: a binary frame holding a `Frame`.
pub async fn send<S: AsyncRead + AsyncWrite + Unpin>(ws: &mut S, message: &ClientMessage) {
    send_bytes(ws, encode_frame(message))
        .await
        .expect("send to the computer");
}

/// Sends `bytes` as one binary frame, whatever they are.
pub async fn send_bytes<S: AsyncRead + AsyncWrite + Unpin>(
    ws: &mut S,
    bytes: Vec<u8>,
) -> Result<(), String> {
    meerkat_protocol::ipc::write_frame(ws, &bytes)
        .await
        .map_err(|e| e.to_string())
}

/// Sends a request written as JSON (`{"type", "id", ...}`) in the protobuf branch for its
/// type: `updates_subscribe` and `updates_unsubscribe` are typed; any other
/// type has no branch, so it goes as a request with its id and no kind.
pub async fn send_json<S: AsyncRead + AsyncWrite + Unpin>(ws: &mut S, message: serde_json::Value) {
    let id = message["id"].as_str().unwrap_or_default().to_owned();
    let message = match message["type"].as_str() {
        Some("updates_subscribe") => {
            use pb::updates_subscribe::Scope;
            let scope = &message["scope"];
            let scope = match scope["type"].as_str() {
                Some("catalog") => Some(Scope::Catalog(pb::CatalogScope {
                    source_filter: None,
                })),
                Some("conversation") => Some(Scope::Conversation(pb::ConversationScope {
                    source_filter: None,
                    provider: match scope["provider"].as_str() {
                        Some("claude") => pb::Provider::Claude as i32,
                        Some("codex") => pb::Provider::Codex as i32,
                        _ => pb::Provider::Unspecified as i32,
                    },
                    session_id: scope["session_id"].as_str().unwrap_or_default().into(),
                })),
                _ => None,
            };
            request(
                &id,
                pb::request::Kind::UpdatesSubscribe(pb::UpdatesSubscribe { scope }),
            )
        }
        Some("updates_unsubscribe") => client(pb::client_message::Kind::UpdatesUnsubscribe(
            pb::UpdatesUnsubscribe { id },
        )),
        _ => client(pb::client_message::Kind::Request(pb::Request {
            id,
            kind: None,
        })),
    };
    send(ws, &message).await;
}

/// A reply's result as `/v1` gave it: `{"error": code}` for an error, and the typed
/// results' fields.
pub fn reply_json(reply: &pb::Reply) -> serde_json::Value {
    use pb::reply::Result;
    match &reply.result {
        Some(Result::Error(code)) => serde_json::json!({ "error": code }),
        Some(Result::UpdatesSubscribe(result)) => {
            serde_json::json!({ "updates_version": result.updates_version })
        }
        Some(Result::Catalog(result)) => panic!("a typed catalog reply: {result:?}"),
        Some(Result::Control(result)) => panic!("a typed control reply: {result:?}"),
        Some(Result::Attention(result)) => panic!("a typed attention reply: {result:?}"),
        None => panic!("a reply without a result: {reply:?}"),
    }
}

/// A catalog reply's page, or the code the Host refused the read with.
pub fn catalog_reply(reply: &pb::Reply) -> Result<pb::catalog_reply::Kind, String> {
    use pb::reply::Result;
    match &reply.result {
        Some(Result::Catalog(pb::CatalogReply { kind: Some(kind) })) => Ok(kind.clone()),
        Some(Result::Error(code)) => Err(code.clone()),
        _ => panic!("not a catalog reply: {reply:?}"),
    }
}

/// Reads the catalog under `id` and waits for the reply; see [`catalog_reply`].
pub async fn catalog<S: AsyncRead + AsyncWrite + Unpin>(
    ws: &mut S,
    id: &str,
    read: pb::catalog_request::Kind,
) -> Result<pb::catalog_reply::Kind, String> {
    send(
        ws,
        &request(
            id,
            pb::request::Kind::Catalog(pb::CatalogRequest {
                source_filter: None,
                kind: Some(read),
            }),
        ),
    )
    .await;
    let message = recv(ws).await;
    match kind(&message) {
        Some(Host::Reply(reply)) if reply.id == id => catalog_reply(reply),
        _ => panic!("not the reply to {id}: {message:?}"),
    }
}

/// A control reply's result, or the code the Host refused the request with.
pub fn control_reply(reply: &pb::Reply) -> Result<pb::control_reply::Kind, String> {
    use pb::reply::Result;
    match &reply.result {
        Some(Result::Control(pb::ControlReply { kind: Some(kind) })) => Ok(kind.clone()),
        Some(Result::Error(code)) => Err(code.clone()),
        _ => panic!("not a control reply: {reply:?}"),
    }
}

/// The protobuf control request `kind` under `id`.
pub fn control_request(id: &str, kind: pb::control_request::Kind) -> ClientMessage {
    request(
        id,
        pb::request::Kind::Control(pb::ControlRequest { kind: Some(kind) }),
    )
}

/// Sends the protobuf control request `kind` under `id` and waits for the reply; see
/// [`control_reply`].
pub async fn control_typed<S: AsyncRead + AsyncWrite + Unpin>(
    ws: &mut S,
    id: &str,
    kind: pb::control_request::Kind,
) -> Result<pb::control_reply::Kind, String> {
    send(ws, &control_request(id, kind)).await;
    let message = recv(ws).await;
    match self::kind(&message) {
        Some(Host::Reply(reply)) if reply.id == id => control_reply(reply),
        _ => panic!("not the reply to {id}: {message:?}"),
    }
}

/// The `conversation` read of `session_id`.
pub fn conversation_request(provider: pb::Provider, session_id: &str) -> pb::control_request::Kind {
    pb::control_request::Kind::Conversation(pb::Conversation {
        provider: provider as i32,
        session_id: session_id.into(),
        since: None,
    })
}

/// The receipt a change was answered with; panics for anything else.
pub fn receipt(reply: &pb::Reply) -> pb::Receipt {
    match control_reply(reply) {
        Ok(pb::control_reply::Kind::Receipt(receipt)) => receipt,
        other => panic!("not a receipt: {other:?}"),
    }
}

/// The sessions request for the first page, with the default limit.
pub fn sessions_request() -> pb::catalog_request::Kind {
    pb::catalog_request::Kind::Sessions(pb::SessionsRequest {
        offset: 0,
        limit: None,
    })
}

/// A reply's id and result (see [`reply_json`]), leaving out when it was made.
pub fn bridge_reply(message: Option<HostMessage>) -> (String, serde_json::Value) {
    match kind(&message) {
        Some(Host::Reply(reply)) => (reply.id.clone(), reply_json(reply)),
        _ => panic!("not a reply: {message:?}"),
    }
}

/// Reads one bounded framed protobuf message on the authenticated peer stream.
pub async fn recv<S: AsyncRead + AsyncWrite + Unpin>(ws: &mut S) -> Option<HostMessage> {
    let bytes = tokio::time::timeout(WAIT, meerkat_protocol::ipc::read_frame(ws))
        .await
        .expect("host deadline")
        .ok()?;
    let body = decode_frame(&bytes).expect("a frame");
    Some(HostMessage::decode(body.as_slice()).expect("a host message"))
}
