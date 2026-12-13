//! Incremental product resource stream. Generated prost only; no whole-resource buffer.
use crate::{
    memory,
    peer::{State, cancelable, deadline},
};
use futures_util::{
    future::{AbortHandle, Abortable},
    lock::Mutex,
};
use meerkat_protocol::{connectivity as wire, v1 as pb};
use prost::Message;
use sha2::{Digest, Sha256};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use wasm_bindgen::prelude::*;
type Result<T> = std::result::Result<T, &'static str>;
fn invalid<T>(_: T) -> JsValue {
    JsValue::from_str("resource stream rejected")
}
pub fn validate_grant(
    g: &pb::PeerResourceGrant,
    request: &str,
    epoch: &str,
    direction: i32,
) -> Result<()> {
    if g.grant.len() != 32
        || g.transfer_id.is_empty()
        || g.transfer_id.len() > 128
        || g.resource_id.is_empty()
        || g.resource_id.len() > 1024
        || g.request_id != request
        || g.epoch != epoch
        || ![1, 2].contains(&direction)
        || g.direction != direction
        || g.sha256.len() != 32
        || g.length == 0
        || g.total_bytes > 128 * 1024 * 1024
        || g.offset
            .checked_add(g.length)
            .is_none_or(|end| end > g.total_bytes)
        || g.expires_unix_ms == 0
    {
        return Err("grant");
    }
    // Download grants hash the exact range. Fresh uploads hash the complete image;
    // resume needs a caller-supplied prefix hash state, outside this temporary API.
    if direction == 1 && (g.offset != 0 || g.length != g.total_bytes) {
        return Err("upload resume unsupported");
    }
    Ok(())
}
struct Progress {
    grant: pb::PeerResourceGrant,
    next: u64,
    hash: Sha256,
    terminal: bool,
}
impl Progress {
    fn new(grant: pb::PeerResourceGrant) -> Self {
        Self {
            next: grant.offset,
            grant,
            hash: Sha256::new(),
            terminal: false,
        }
    }
    fn chunk(&mut self, offset: u64, bytes: &[u8]) -> Result<()> {
        if self.terminal
            || bytes.is_empty()
            || bytes.len() > 65536
            || offset != self.next
            || offset
                .checked_add(bytes.len() as u64)
                .is_none_or(|v| v > self.grant.offset + self.grant.length)
        {
            return Err("offset");
        }
        self.hash.update(bytes);
        self.next += bytes.len() as u64;
        Ok(())
    }
    fn terminal(&mut self, r: &pb::PeerAttachmentResult) -> Result<()> {
        if self.terminal
            || self.next != self.grant.offset + self.grant.length
            || r.total_bytes != self.grant.length
            || r.sha256 != self.grant.sha256
            || self.hash.clone().finalize().as_slice() != self.grant.sha256
        {
            return Err("terminal");
        }
        if self.grant.direction == 1
            && r.upload.as_ref().is_none_or(|u| {
                u.attachment_id != self.grant.resource_id
                    || u.next_offset != self.grant.total_bytes
                    || u.photo.as_ref().is_none_or(|p| {
                        p.bytes != self.grant.total_bytes
                            || p.id != self.grant.resource_id
                            || p.sha256
                                != self
                                    .grant
                                    .sha256
                                    .iter()
                                    .map(|b| format!("{b:02x}"))
                                    .collect::<String>()
                    })
            })
        {
            return Err("upload terminal");
        }
        if self.grant.direction == 2 && r.upload.is_some() {
            return Err("direction");
        }
        self.terminal = true;
        Ok(())
    }
    fn fin(&self, byte: Option<u8>) -> Result<()> {
        if self.terminal && byte.is_none() {
            Ok(())
        } else {
            Err("clean FIN required")
        }
    }
}
struct Bulk {
    parent: Rc<State>,
    tx: Mutex<Option<iroh::endpoint::SendStream>>,
    rx: Mutex<Option<iroh::endpoint::RecvStream>>,
    progress: RefCell<Progress>,
    closed: Cell<bool>,
    busy: Cell<bool>,
    abort: RefCell<Option<AbortHandle>>,
}
impl Drop for Bulk {
    fn drop(&mut self) {
        self.parent.bulk_count.set(self.parent.bulk_count.get() - 1);
        if let Some(a) = self.abort.get_mut().take() {
            a.abort();
        }
        if let Some(tx) = self.tx.get_mut().as_mut() {
            let _ = tx.reset(0u32.into());
        }
        if let Some(rx) = self.rx.get_mut().as_mut() {
            let _ = rx.stop(0u32.into());
        }
    }
}
#[wasm_bindgen]
pub struct PeerResource {
    inner: Rc<Bulk>,
}
impl PeerResource {
    pub(crate) async fn open(
        parent: Rc<State>,
        grant: Vec<u8>,
        request: String,
        epoch: String,
        direction: i32,
    ) -> std::result::Result<Self, JsValue> {
        if parent.closed.get()
            || !parent.authenticated.get()
            || parent.bulk_count.get() >= parent.bulk_limit.get()
            || grant.len() > 8192
        {
            return Err(invalid(()));
        }
        let grant = pb::PeerResourceGrant::decode(grant.as_slice()).map_err(invalid)?;
        validate_grant(&grant, &request, &epoch, direction).map_err(invalid)?;
        let c = parent
            .connection
            .borrow()
            .clone()
            .ok_or_else(|| invalid(()))?;
        parent.bulk_count.set(parent.bulk_count.get() + 1);
        let inner = Rc::new(Bulk {
            parent,
            tx: Mutex::new(None),
            rx: Mutex::new(None),
            progress: RefCell::new(Progress::new(grant.clone())),
            closed: Cell::new(false),
            busy: Cell::new(false),
            abort: RefCell::new(None),
        });
        let (tx, rx) = cancelable(&inner.parent, deadline(c.open_bi(), 10000))
            .await??
            .map_err(invalid)?;
        *inner.tx.lock().await = Some(tx);
        *inner.rx.lock().await = Some(rx);
        let stream = Self { inner };
        let p = pb::PeerStreamPreface {
            version: 1,
            kind: 2,
            transfer_id: grant.transfer_id,
            grant: grant.grant,
            resource_id: grant.resource_id,
            offset: grant.offset,
            length: grant.length,
            direction: grant.direction,
            epoch: grant.epoch,
        };
        let result = stream.operation(async { stream.write(&p).await }).await;
        if let Err(e) = result {
            stream.cancel().await;
            return Err(e);
        }
        Ok(stream)
    }
    async fn operation<T>(
        &self,
        future: impl std::future::Future<Output = Result<T>>,
    ) -> std::result::Result<T, JsValue> {
        if self.inner.closed.get()
            || self.inner.parent.closed.get()
            || self.inner.busy.replace(true)
        {
            return Err(invalid(()));
        }
        let (handle, registration) = AbortHandle::new_pair();
        *self.inner.abort.borrow_mut() = Some(handle);
        let out = Abortable::new(deadline(future, 10000), registration).await;
        self.inner.abort.borrow_mut().take();
        self.inner.busy.set(false);
        match out {
            Ok(Ok(Ok(value))) => Ok(value),
            _ => {
                self.cancel().await;
                Err(invalid(()))
            }
        }
    }
    async fn write<M: Message>(&self, message: &M) -> Result<()> {
        let n = message.encoded_len();
        if n == 0 || n > 66560 {
            return Err("frame");
        }
        let _reservation = memory::reserve((n + 4) * 3)?;
        let mut bytes = Vec::with_capacity(n + 4);
        bytes.extend_from_slice(&(n as u32).to_be_bytes());
        message.encode(&mut bytes).map_err(|_| "encode")?;
        let mut guard = self.inner.tx.lock().await;
        let tx = guard.as_mut().ok_or("closed")?;
        tx.write_all(&bytes).await.map_err(|_| "write")
    }
    async fn read(&self) -> Result<pb::PeerAttachmentFrame> {
        let mut guard = self.inner.rx.lock().await;
        let rx = guard.as_mut().ok_or("closed")?;
        let mut prefix = [0; 4];
        rx.read_exact(&mut prefix).await.map_err(|_| "prefix")?;
        let n = u32::from_be_bytes(prefix) as usize;
        if n == 0 || n > 66560 {
            return Err("frame");
        }
        let _reservation = memory::reserve(n * 3)?;
        let mut bytes = vec![0; n];
        rx.read_exact(&mut bytes).await.map_err(|_| "truncated")?;
        pb::PeerAttachmentFrame::decode(bytes.as_slice()).map_err(|_| "decode")
    }
    async fn terminal_fin(&self, frame: pb::PeerAttachmentFrame) -> Result<String> {
        let Some(pb::peer_attachment_frame::Body::Result(result)) = frame.body else {
            return Err("terminal");
        };
        self.inner.progress.borrow_mut().terminal(&result)?;
        let mut guard = self.inner.rx.lock().await;
        let rx = guard.as_mut().ok_or("closed")?;
        let byte = rx
            .read_chunk(1)
            .await
            .map_err(|_| "reset")?
            .and_then(|c| c.first().copied());
        self.inner.progress.borrow().fin(byte)?;
        Ok(serde_json::json!({"bytes":result.total_bytes.to_string(),"sha256":result.sha256,"photo":result.upload.and_then(|u|u.photo).map(|p|serde_json::json!({"id":p.id,"bytes":p.bytes.to_string(),"mediaType":p.media_type}))}).to_string())
    }
}
#[wasm_bindgen]
impl PeerResource {
    pub async fn upload_chunk(&self, bytes: Vec<u8>) -> std::result::Result<(), JsValue> {
        if bytes.len() > wire::BULK_CHUNK_BYTES as usize {
            return Err(invalid(()));
        }
        self.operation(async {
            let offset = self.inner.progress.borrow().next;
            if self.inner.progress.borrow().grant.direction != 1 {
                return Err("direction");
            }
            self.inner.progress.borrow_mut().chunk(offset, &bytes)?;
            self.write(&pb::PeerAttachmentFrame {
                body: Some(pb::peer_attachment_frame::Body::Chunk(
                    pb::PeerAttachmentChunk {
                        offset,
                        data: bytes,
                    },
                )),
            })
            .await?;
            let Some(pb::peer_attachment_frame::Body::Ack(ack)) = self.read().await?.body else {
                return Err("ack");
            };
            if ack.next_offset != self.inner.progress.borrow().next {
                return Err("ack offset");
            };
            Ok(())
        })
        .await
    }
    pub async fn finish_upload(&self) -> std::result::Result<String, JsValue> {
        self.operation(async {
            self.inner
                .tx
                .lock()
                .await
                .as_mut()
                .ok_or("closed")?
                .finish()
                .map_err(|_| "finish")?;
            self.terminal_fin(self.read().await?).await
        })
        .await
    }
    pub async fn finish_request(&self) -> std::result::Result<(), JsValue> {
        self.operation(async {
            if self.inner.progress.borrow().grant.direction != 2 {
                return Err("direction");
            };
            self.inner
                .tx
                .lock()
                .await
                .as_mut()
                .ok_or("closed")?
                .finish()
                .map_err(|_| "finish")
        })
        .await
    }
    pub async fn download_chunk(&self) -> std::result::Result<Vec<u8>, JsValue> {
        self.operation(async {
            if self.inner.progress.borrow().grant.direction != 2 {
                return Err("direction");
            }
            let Some(pb::peer_attachment_frame::Body::Chunk(chunk)) = self.read().await?.body
            else {
                return Err("chunk");
            };
            self.inner
                .progress
                .borrow_mut()
                .chunk(chunk.offset, &chunk.data)?;
            Ok(chunk.data)
        })
        .await
    }
    pub async fn finish_download(&self) -> std::result::Result<String, JsValue> {
        self.operation(async { self.terminal_fin(self.read().await?).await })
            .await
    }
    pub async fn cancel(&self) {
        self.inner.closed.set(true);
        if let Some(a) = self.inner.abort.borrow_mut().take() {
            a.abort();
        }
        if let Some(tx) = self.inner.tx.lock().await.as_mut() {
            let _ = tx.reset(0u32.into());
        }
        if let Some(rx) = self.inner.rx.lock().await.as_mut() {
            let _ = rx.stop(0u32.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_protocol::v1 as pb;
    use sha2::{Digest, Sha256};
    fn grant() -> pb::PeerResourceGrant {
        pb::PeerResourceGrant {
            grant: vec![1; 32],
            transfer_id: "transfer".into(),
            resource_id: "image".into(),
            offset: 0,
            length: 3,
            expires_unix_ms: 1,
            request_id: "request".into(),
            epoch: "epoch".into(),
            direction: 2,
            sha256: Sha256::digest(b"abc").to_vec(),
            total_bytes: 3,
        }
    }
    #[test]
    fn grant_is_bound_to_request_epoch_direction_range_and_digest_before_open() {
        let g = grant();
        assert!(validate_grant(&g, "request", "epoch", 2).is_ok());
        // Unix time is display-only: Host's monotonic lifetime is authoritative.
        assert!(validate_grant(&g, "other", "epoch", 2).is_err());
        assert!(validate_grant(&g, "request", "other", 2).is_err());
        assert!(validate_grant(&g, "request", "epoch", 1).is_err());
        for changed in [
            pb::PeerResourceGrant {
                grant: vec![],
                ..g.clone()
            },
            pb::PeerResourceGrant {
                offset: u64::MAX,
                ..g.clone()
            },
            pb::PeerResourceGrant {
                length: 4,
                ..g.clone()
            },
            pb::PeerResourceGrant {
                sha256: vec![0; 31],
                ..g.clone()
            },
        ] {
            assert!(validate_grant(&changed, "request", "epoch", 2).is_err());
        }
    }
    #[test]
    fn transfer_requires_exact_offsets_digest_terminal_and_clean_fin() {
        let g = grant();
        let mut s = Progress::new(g.clone());
        assert!(s.chunk(1, b"a").is_err());
        assert!(s.chunk(0, &[0; 65537]).is_err());
        s.chunk(0, b"ab").unwrap();
        assert!(
            s.terminal(&pb::PeerAttachmentResult {
                total_bytes: 3,
                sha256: g.sha256.clone(),
                upload: None
            })
            .is_err()
        );
        s.chunk(2, b"c").unwrap();
        s.terminal(&pb::PeerAttachmentResult {
            total_bytes: 3,
            sha256: g.sha256.clone(),
            upload: None,
        })
        .unwrap();
        assert!(s.chunk(3, b"z").is_err());
        assert!(s.fin(Some(0)).is_err());
        assert!(s.fin(None).is_ok());
        let mut bad = Progress::new(g.clone());
        bad.chunk(0, b"abd").unwrap();
        assert!(
            bad.terminal(&pb::PeerAttachmentResult {
                total_bytes: 3,
                sha256: g.sha256,
                upload: None
            })
            .is_err()
        );
    }
}
