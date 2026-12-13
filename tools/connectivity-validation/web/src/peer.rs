//! Temporary browser-only Meerkat/1 endpoint. No persisted network secrets.
use futures_util::{
    future::{Either, select},
    lock::Mutex,
};
use iroh::{Endpoint, EndpointAddr, RelayMap, RelayMode, SecretKey, endpoint::Connection};
use meerkat_protocol::{
    connectivity as wire,
    v1::{self as pb, peer_control::Body},
};
use prost::Message;
use serde_json::json;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    task::{Poll, Waker},
};
use wasm_bindgen::prelude::*;
use zeroize::{Zeroize, Zeroizing};

type Result<T> = std::result::Result<T, JsValue>;
fn error<T>(_: T) -> JsValue {
    JsValue::from_str("peer transport/protocol rejected")
}
fn invalid() -> JsValue {
    error("")
}
pub(super) async fn deadline<F: std::future::Future>(future: F, ms: u32) -> Result<F::Output> {
    match select(
        Box::pin(future),
        Box::pin(gloo_timers::future::TimeoutFuture::new(ms)),
    )
    .await
    {
        Either::Left((result, _)) => Ok(result),
        Either::Right(_) => Err(error("deadline")),
    }
}
// Preserve the wire observation even when its length is rejected. No payload
// allocation or memory reservation precedes this check.
fn observe_prefix(
    maximum: &Cell<u32>,
    prefix: &[u8; 4],
    limit: u32,
) -> std::result::Result<u32, wire::FrameError> {
    maximum.set(maximum.get().max(u32::from_be_bytes(*prefix)));
    wire::decode_length_prefix(prefix, limit)
}
fn relay_url(value: &str) -> std::result::Result<iroh::RelayUrl, &'static str> {
    let u = url::Url::parse(value).map_err(|_| "relay URL")?;
    if u.scheme() != "https"
        || !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
        || u.host_str().is_none()
    {
        return Err("relay URL");
    }
    value.parse().map_err(|_| "relay URL")
}
fn control(bytes: &[u8]) -> std::result::Result<Body, &'static str> {
    let value = pb::PeerControl::decode(bytes).map_err(|_| "control protobuf")?;
    value.body.ok_or("control body")
}
fn encoded(body: Body) -> Vec<u8> {
    pb::PeerControl { body: Some(body) }.encode_to_vec()
}
fn wrap_frame(bytes: &[u8], limit: u32) -> std::result::Result<Vec<u8>, &'static str> {
    wire::validate_frame_length(
        u32::try_from(bytes.len()).map_err(|_| "frame length")?,
        limit,
    )
    .map_err(|_| "frame length")?;
    let frame = pb::Frame::decode(bytes).map_err(|_| "frame protobuf")?;
    if frame.compression != pb::Compression::None as i32 {
        return Err("frame compression");
    }
    let out = encoded(Body::Frame(frame));
    wire::validate_frame_length(out.len() as u32, limit).map_err(|_| "envelope length")?;
    Ok(out)
}

/// The same semantic EndpointId check used by the authoritative Rust parser.
#[wasm_bindgen]
pub fn peer_valid_endpoint(bytes: &[u8]) -> bool {
    let Ok(bytes) = <&[u8; 32]>::try_from(bytes) else {
        return false;
    };
    iroh::EndpointId::from_bytes(bytes).is_ok()
}
#[wasm_bindgen]
pub fn peer_hello() -> Vec<u8> {
    encoded(Body::Hello(pb::PeerHello {
        version: wire::VERSION,
        capabilities: Some(pb::PeerCapabilities {
            max_frame_bytes: wire::WEB_FRAME_BYTES,
            max_bulk_streams: 4,
        }),
    }))
}
/// Validation-page negative fixtures, always generated prost. Never signs/sends proof.
#[wasm_bindgen]
pub fn validation_hello(version: u32, max_frame_bytes: u32, max_bulk_streams: u32) -> Vec<u8> {
    encoded(Body::Hello(pb::PeerHello {
        version,
        capabilities: Some(pb::PeerCapabilities {
            max_frame_bytes,
            max_bulk_streams,
        }),
    }))
}
#[wasm_bindgen]
pub fn validation_rejection(bytes: &[u8]) -> Result<i32> {
    match control(bytes).map_err(error)? {
        Body::Error(e) => Ok(e.code),
        _ => Err(invalid()),
    }
}
#[wasm_bindgen]
pub fn validation_invalid_grant(epoch: String) -> Vec<u8> {
    use sha2::Digest;
    pb::PeerResourceGrant {
        grant: vec![0; 32],
        transfer_id: "invalid-token".into(),
        resource_id: "invalid-resource".into(),
        offset: 0,
        length: 3,
        expires_unix_ms: 1,
        request_id: "invalid-request".into(),
        epoch,
        direction: 2,
        sha256: sha2::Sha256::digest(b"abc").to_vec(),
        total_bytes: 3,
    }
    .encode_to_vec()
}
#[wasm_bindgen]
pub fn peer_challenge(bytes: &[u8]) -> Result<String> {
    let Body::Challenge(c) = control(bytes).map_err(error)? else {
        return Err(invalid());
    };
    let b = c.binding.ok_or_else(invalid)?;
    let caps = c.capabilities.ok_or_else(invalid)?;
    wire::validate_version(c.version).map_err(error)?;
    let selected = wire::PeerCapabilities {
        max_frame_bytes: caps.max_frame_bytes,
        max_bulk_streams: caps.max_bulk_streams,
    };
    let offered = wire::PeerCapabilities {
        max_frame_bytes: wire::WEB_FRAME_BYTES,
        max_bulk_streams: 4,
    };
    if wire::negotiate(offered, selected).map_err(error)? != selected
        || c.nonce.len() != 32
        || c.connection_id.len() != 32
    {
        return Err(invalid());
    }
    Ok(json!({"version":c.version,"nonce":c.nonce,"connectionID":c.connection_id,"maxFrameBytes":caps.max_frame_bytes,"maxBulkStreams":caps.max_bulk_streams,"binding":{"hostID":b.host_id,"publicKey":b.host_public_key,"endpointID":b.endpoint_id,"revision":b.revision.to_string(),"signature":b.signature}}).to_string())
}
#[wasm_bindgen]
pub fn peer_pair(
    invitation: Vec<u8>,
    public_key: &[u8],
    name: String,
    signature: &[u8],
) -> Result<Vec<u8>> {
    let invitation = Zeroizing::new(invitation);
    if invitation.len() != wire::INVITATION_BYTES
        || public_key.len() != 65
        || public_key[0] != 4
        || name.is_empty()
        || name.len() > 256
        || signature.len() != 64
    {
        return Err(invalid());
    }
    let mut envelope = pb::PeerControl {
        body: Some(Body::Pair(pb::PeerPair {
            invitation: invitation.to_vec(),
            device_public_key: public_key.to_vec(),
            device_name: name,
            signature: signature.to_vec(),
        })),
    };
    let output = envelope.encode_to_vec();
    if let Some(Body::Pair(pair)) = &mut envelope.body {
        pair.invitation.zeroize();
    }
    Ok(output)
}
#[wasm_bindgen]
pub fn peer_authenticated(bytes: &[u8]) -> Result<String> {
    let Body::Authenticated(c) = control(bytes).map_err(error)? else {
        return Err(invalid());
    };
    if c.device_id.is_empty() || c.device_id.len() > 256 || c.connection_id.len() != 32 {
        return Err(invalid());
    }
    Ok(json!({"deviceID":c.device_id,"connectionID":c.connection_id}).to_string())
}
#[wasm_bindgen]
pub fn peer_wrap_frame(bytes: &[u8], limit: u32) -> Result<Vec<u8>> {
    wrap_frame(bytes, limit).map_err(error)
}
#[wasm_bindgen]
pub fn peer_unwrap_frame(bytes: &[u8]) -> Result<Vec<u8>> {
    let Body::Frame(frame) = control(bytes).map_err(error)? else {
        return Err(invalid());
    };
    if frame.compression != pb::Compression::None as i32 {
        return Err(invalid());
    }
    Ok(frame.encode_to_vec())
}

pub(super) struct State {
    key: RefCell<Option<SecretKey>>,
    endpoint: RefCell<Option<Endpoint>>,
    pub(super) connection: RefCell<Option<Connection>>,
    pub(super) bulk_count: Cell<u32>,
    pub(super) bulk_limit: Cell<u32>,
    pub(super) authenticated: Cell<bool>,
    max_received: Cell<u32>,
    tx: Mutex<Option<iroh::endpoint::SendStream>>,
    rx: Mutex<Option<iroh::endpoint::RecvStream>>,
    pub(super) closed: Cell<bool>,
    waiters: RefCell<Vec<(usize, Waker)>>,
    next_waiter: Cell<usize>,
    dialing: Cell<bool>,
    limit: Cell<u32>,
}
impl State {
    fn cancel(&self) {
        self.closed.set(true);
        let waiters = std::mem::take(&mut *self.waiters.borrow_mut());
        for (_, waker) in waiters {
            waker.wake();
        }
        self.key.borrow_mut().take();
        if let Some(c) = self.connection.borrow_mut().take() {
            c.close(0u32.into(), b"closed");
        }
    }
}
struct Waiter<'a> {
    state: &'a State,
    id: usize,
}
impl Drop for Waiter<'_> {
    fn drop(&mut self) {
        self.state
            .waiters
            .borrow_mut()
            .retain(|(id, _)| *id != self.id);
    }
}
pub(super) async fn cancelable<F: std::future::Future>(
    state: &State,
    future: F,
) -> Result<F::Output> {
    if state.closed.get() {
        return Err(invalid());
    }
    let id = state.next_waiter.get();
    state.next_waiter.set(id.wrapping_add(1));
    let _waiter = Waiter { state, id };
    let cancelled = futures_util::future::poll_fn(|cx| {
        if state.closed.get() {
            Poll::Ready(())
        } else {
            let mut waiters = state.waiters.borrow_mut();
            if let Some((_, w)) = waiters.iter_mut().find(|(key, _)| *key == id) {
                w.clone_from(cx.waker());
            } else {
                waiters.push((id, cx.waker().clone()));
            }
            Poll::Pending
        }
    });
    match select(Box::pin(future), Box::pin(cancelled)).await {
        Either::Left((result, _)) => Ok(result),
        Either::Right(_) => Err(invalid()),
    }
}
impl Drop for State {
    fn drop(&mut self) {
        self.cancel();
        if let Some(ep) = self.endpoint.borrow_mut().take() {
            wasm_bindgen_futures::spawn_local(async move {
                ep.close().await;
            });
        }
    }
}
#[wasm_bindgen]
pub struct PeerEndpoint {
    state: Rc<State>,
    id: iroh::EndpointId,
}
#[wasm_bindgen]
impl PeerEndpoint {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        let key = SecretKey::generate();
        let id = key.public();
        Self {
            state: Rc::new(State {
                key: RefCell::new(Some(key)),
                endpoint: RefCell::new(None),
                connection: RefCell::new(None),
                bulk_count: Cell::new(0),
                bulk_limit: Cell::new(0),
                authenticated: Cell::new(false),
                max_received: Cell::new(0),
                tx: Mutex::new(None),
                rx: Mutex::new(None),
                closed: Cell::new(false),
                waiters: RefCell::new(Vec::new()),
                next_waiter: Cell::new(0),
                dialing: Cell::new(false),
                limit: Cell::new(wire::MAX_HANDSHAKE_BYTES),
            }),
            id,
        }
    }
    pub fn endpoint_id(&self) -> String {
        self.id.to_string()
    }
    pub fn local_id(&self) -> Vec<u8> {
        self.id.as_bytes().to_vec()
    }
    /// Uses Minimal (no public discovery) and one explicit HTTPS relay. iroh Wasm
    /// has no UDP transport; selected relay path is checked after authentication.
    pub async fn dial(&self, remote: String, relay: String) -> Result<String> {
        if self.state.closed.get() || self.state.dialing.replace(true) {
            return Err(invalid());
        }
        let result = self.dial_inner(remote, relay).await;
        if result.is_err() {
            self.close().await;
        }
        result
    }
    async fn dial_inner(&self, remote: String, relay: String) -> Result<String> {
        let url = relay_url(&relay).map_err(error)?;
        let remote: iroh::EndpointId = remote.parse().map_err(error)?;
        let key = self.state.key.borrow_mut().take().ok_or_else(invalid)?;
        let ep = cancelable(
            &self.state,
            deadline(
                Endpoint::builder(iroh::endpoint::presets::Minimal)
                    .transport_config(
                        iroh::endpoint::QuicTransportConfig::builder()
                            .max_concurrent_bidi_streams(5u32.into())
                            .max_concurrent_uni_streams(0u32.into())
                            .stream_receive_window((1024 * 1024u32).into())
                            .receive_window((8 * 1024 * 1024u32).into())
                            .send_window(8 * 1024 * 1024)
                            .build(),
                    )
                    .secret_key(key)
                    .relay_mode(RelayMode::Custom(
                        RelayMap::try_from_iter([relay.as_str()]).map_err(error)?,
                    ))
                    .alpns(vec![wire::ALPN.to_vec()])
                    .bind(),
                20_000,
            ),
        )
        .await??
        .map_err(error)?;
        if self.state.closed.get() {
            ep.close().await;
            return Err(invalid());
        }
        *self.state.endpoint.borrow_mut() = Some(ep.clone());
        let c = cancelable(
            &self.state,
            deadline(
                ep.connect(EndpointAddr::new(remote).with_relay_url(url), wire::ALPN),
                20_000,
            ),
        )
        .await??
        .map_err(error)?;
        if self.state.closed.get() {
            c.close(0u32.into(), b"closed");
            return Err(invalid());
        }
        let mut exporter = [0; 32];
        c.export_keying_material(&mut exporter, wire::EXPORTER_LABEL, b"")
            .map_err(error)?;
        let remote_id = c.remote_id();
        *self.state.connection.borrow_mut() = Some(c.clone());
        let (tx, rx) = cancelable(&self.state, deadline(c.open_bi(), 10_000))
            .await??
            .map_err(error)?;
        if self.state.closed.get() {
            return Err(invalid());
        }
        *self.state.tx.lock().await = Some(tx);
        *self.state.rx.lock().await = Some(rx);
        Ok(json!({"remoteEndpoint":remote_id.as_bytes().as_slice(),"exporter":exporter.as_slice()}).to_string())
    }
    pub async fn send_control(&self, bytes: Vec<u8>) -> Result<()> {
        let _reservation = crate::memory::reserve(bytes.len() * 3).map_err(error)?;
        let bytes = Zeroizing::new(bytes);
        if self.state.closed.get() {
            return Err(invalid());
        }
        wire::validate_frame_length(
            u32::try_from(bytes.len()).map_err(error)?,
            self.state.limit.get(),
        )
        .map_err(error)?;
        let mut guard = self.state.tx.lock().await;
        let tx = guard.as_mut().ok_or_else(invalid)?;
        let result = cancelable(&self.state, async {
            tx.write_all(&(bytes.len() as u32).to_be_bytes())
                .await
                .map_err(error)?;
            for chunk in bytes.chunks(wire::BULK_CHUNK_BYTES as usize) {
                tx.write_all(chunk).await.map_err(error)?;
            }
            Ok(())
        })
        .await
        .and_then(|r| r);
        if result.is_err() {
            self.state.cancel();
        }
        result
    }
    pub async fn receive_control(&self) -> Result<Vec<u8>> {
        if self.state.closed.get() {
            return Err(invalid());
        }
        let mut guard = self.state.rx.lock().await;
        let rx = guard.as_mut().ok_or_else(invalid)?;
        let result = cancelable(&self.state, async {
            let mut prefix = [0; 4];
            rx.read_exact(&mut prefix).await.map_err(error)?;
            let length = observe_prefix(&self.state.max_received, &prefix, self.state.limit.get())
                .map_err(error)?;
            // Only one reader may allocate a complete <=1 MiB envelope.
            let _reservation = crate::memory::reserve(length as usize * 4).map_err(error)?;
            let mut bytes = vec![0; length as usize];
            for chunk in bytes.chunks_mut(wire::BULK_CHUNK_BYTES as usize) {
                rx.read_exact(chunk).await.map_err(error)?;
            }
            Ok(bytes)
        })
        .await
        .and_then(|r| r);
        if result.is_err() {
            self.state.cancel();
        }
        result
    }
    pub async fn open_resource(
        &self,
        grant: Vec<u8>,
        request: String,
        epoch: String,
        direction: i32,
    ) -> Result<crate::resource::PeerResource> {
        crate::resource::PeerResource::open(self.state.clone(), grant, request, epoch, direction)
            .await
    }
    pub fn authenticate(&self, limit: u32, bulk: u32) -> Result<()> {
        if self.state.closed.get() || limit == 0 || limit > wire::WEB_FRAME_BYTES || bulk > 4 {
            return Err(invalid());
        }
        self.state.limit.set(limit);
        self.state.authenticated.set(true);
        self.state.bulk_limit.set(bulk);
        Ok(())
    }
    pub fn max_received_frame(&self) -> u32 {
        self.state.max_received.get()
    }
    pub fn relay_selected(&self) -> bool {
        self.state
            .connection
            .borrow()
            .as_ref()
            .is_some_and(|c| c.paths().iter().any(|p| p.is_selected() && p.is_relay()))
    }
    pub async fn close(&self) {
        self.state.cancel();
        let ep = self.state.endpoint.borrow_mut().take();
        if let Some(ep) = ep {
            let _ = deadline(ep.close(), 1_000).await;
        }
        // Closing the connection wakes any reader/writer before lock acquisition.
        self.state.tx.lock().await.take();
        self.state.rx.lock().await.take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn oversized_prefix_is_observed_before_rejection_without_payload_reservation() {
        let maximum = Cell::new(0);
        assert!(observe_prefix(&maximum, &1048577u32.to_be_bytes(), 1048576).is_err());
        assert_eq!(maximum.get(), 1048577);
        assert_eq!(
            observe_prefix(&maximum, &3u32.to_be_bytes(), 1048576).unwrap(),
            3
        );
        assert_eq!(maximum.get(), 1048577);
    }
    fn unhex(value: &str) -> Vec<u8> {
        value
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u8::from_str_radix(std::str::from_utf8(b).unwrap(), 16).unwrap())
            .collect()
    }
    #[test]
    fn shared_control_tags_and_lengths() {
        for line in include_str!("../../../../proto/fixtures/connectivity/control.tsv").lines() {
            let fields: Vec<_> = line.split_whitespace().collect();
            let body = control(&unhex(fields[1])).unwrap();
            assert!(matches!(
                (fields[0], body),
                ("authenticate", Body::Authenticate(_))
                    | ("pair", Body::Pair(_))
                    | ("error", Body::Error(_))
                    | ("frame", Body::Frame(_))
            ));
        }
        for line in include_str!("../../../../proto/fixtures/connectivity/lengths.tsv")
            .lines()
            .filter(|l| !l.starts_with('#'))
        {
            let fields: Vec<_> = line.split_whitespace().collect();
            let prefix = unhex(fields[0]);
            let limit = fields[1].parse().unwrap();
            let expected: u32 = fields[2].parse().unwrap();
            assert_eq!(
                wire::decode_length_prefix(&prefix, limit).ok().unwrap_or(0),
                expected
            );
        }
        assert!(control(&[]).is_err());
        assert!(control(&[0x4a, 0]).is_err());
        assert!(
            wire::decode_length_prefix(&65_537u32.to_be_bytes(), wire::MAX_HANDSHAKE_BYTES)
                .is_err()
        );
    }
    #[test]
    fn envelope_limit_includes_tag_eight_overhead() {
        let frame = pb::Frame {
            compression: 0,
            body: vec![42; 100],
        }
        .encode_to_vec();
        let envelope = wrap_frame(&frame, 1048576).unwrap();
        assert_eq!(envelope[0], 0x42);
        assert!(matches!(control(&envelope), Ok(Body::Frame(_))));
        assert!(wrap_frame(&frame, frame.len() as u32).is_err());
        assert!(
            wrap_frame(
                &pb::Frame {
                    compression: 999,
                    body: vec![1]
                }
                .encode_to_vec(),
                1048576
            )
            .is_err()
        );
        let huge = pb::Frame {
            compression: 0,
            body: vec![1; 1048576],
        }
        .encode_to_vec();
        assert!(wrap_frame(&huge, 1048576).is_err());
    }
    #[test]
    fn hello_offers_bounded_bulk_and_relay_policy_is_explicit() {
        let Body::Hello(hello) = control(&peer_hello()).unwrap() else {
            panic!()
        };
        assert_eq!(hello.version, 1);
        let caps = hello.capabilities.unwrap();
        assert_eq!(caps.max_frame_bytes, 1048576);
        assert_eq!(caps.max_bulk_streams, 4);
        assert!(relay_url("https://relay.example/").is_ok());
        for value in [
            "http://relay.example/",
            "https://u:p@relay.example/",
            "https://relay.example/?x=1",
            "https://relay.example/#secret",
        ] {
            assert!(relay_url(value).is_err());
        }
    }
}

#[cfg(test)]
#[test]
fn endpoint_primitive_rejects_known_invalid_compressed_point() {
    assert!(iroh::EndpointId::from_bytes(&[2; 32]).is_err());
    assert!(!peer_valid_endpoint(&[2; 32]));
    assert!(!peer_valid_endpoint(&[2; 31]));
    assert!(peer_valid_endpoint(
        iroh::SecretKey::from_bytes(&[7; 32]).public().as_bytes()
    ));
}
