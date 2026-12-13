use iroh::{Endpoint, EndpointAddr, RelayMap, RelayMode};
use sha2::{Digest, Sha256};
use std::cell::{Cell, RefCell};
use wasm_bindgen::prelude::*;
thread_local! { static PROGRESS: Cell<u32> = const { Cell::new(0) }; static ACTIVE: RefCell<Option<Endpoint>> = const { RefCell::new(None) }; }
#[wasm_bindgen]
pub fn active_count() -> u32 {
    ACTIVE.with(|a| u32::from(a.borrow().is_some()))
}
#[wasm_bindgen]
pub fn bytes_transferred() -> u32 {
    PROGRESS.with(|p| p.get())
}
#[wasm_bindgen]
pub fn network_id(key: Vec<u8>) -> Result<String, JsValue> {
    let key: [u8; 32] = key.try_into().map_err(|_| err("key length"))?;
    Ok(iroh::SecretKey::from_bytes(&key).public().to_string())
}
#[wasm_bindgen]
pub async fn cancel_probe() {
    let ep = ACTIVE.with(|a| a.borrow().clone());
    if let Some(ep) = ep {
        ep.close().await;
    }
}
fn err(e: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&e.to_string())
}
#[wasm_bindgen]
pub async fn probe(
    id: String,
    relay: String,
    bytes: u32,
    key: Vec<u8>,
    timeout_ms: u32,
) -> Result<String, JsValue> {
    if active_count() != 0 {
        return Err(err("probe already running"));
    }
    if bytes > 128 * 1024 * 1024 {
        return Err(err("payload limit"));
    }
    let url: iroh::RelayUrl = relay.parse().map_err(err)?;
    let key: [u8; 32] = key.try_into().map_err(|_| err("key length"))?;
    let ep = Endpoint::builder(iroh::endpoint::presets::Minimal)
        .transport_config(
            iroh::endpoint::QuicTransportConfig::builder()
                .max_concurrent_bidi_streams(5u32.into())
                .max_concurrent_uni_streams(0u32.into())
                .stream_receive_window((1024 * 1024u32).into())
                .receive_window((8 * 1024 * 1024u32).into())
                .send_window(8 * 1024 * 1024)
                .build(),
        )
        .secret_key(iroh::SecretKey::from_bytes(&key))
        .relay_mode(RelayMode::Custom(
            RelayMap::try_from_iter([relay.as_str()]).map_err(err)?,
        ))
        .alpns(vec![b"meerkat-probe/1".to_vec()])
        .bind()
        .await
        .map_err(err)?;
    PROGRESS.with(|p| p.set(0));
    ACTIVE.with(|a| *a.borrow_mut() = Some(ep.clone()));
    let result = async {
        let addr = EndpointAddr::new(id.parse().map_err(err)?).with_relay_url(url);
        let c = ep.connect(addr, b"meerkat-probe/1").await.map_err(err)?;
        let (mut tx, mut rx) = c.open_bi().await.map_err(err)?;
        let mut digest = Sha256::new();
        let mut done = 0;
        while done < bytes {
            let n = (bytes - done).min(65536);
            let data: Vec<u8> = (done..done + n).map(|i| (i % 251) as u8).collect();
            tx.write_all(&n.to_be_bytes()).await.map_err(err)?;
            tx.write_all(&data).await.map_err(err)?;
            let mut len = [0; 4];
            rx.read_exact(&mut len).await.map_err(err)?;
            if u32::from_be_bytes(len) != n {
                return Err(err("length mismatch"));
            }
            let mut got = vec![0; n as usize];
            rx.read_exact(&mut got).await.map_err(err)?;
            if got != data {
                return Err(err("payload mismatch"));
            }
            digest.update(&got);
            done += n;
            PROGRESS.with(|p| p.set(done));
        }
        tx.write_all(&0u32.to_be_bytes()).await.map_err(err)?;
        tx.finish().map_err(err)?;
        let mut other = [0; 32];
        rx.read_exact(&mut other).await.map_err(err)?;
        let mut own = [0; 32];
        c.export_keying_material(&mut own, b"meerkat-probe", b"v1")
            .map_err(|_| err("exporter"))?;
        if own != other {
            return Err(err("channel binding mismatch"));
        }
        let relay_selected = c.paths().iter().any(|p| p.is_selected() && p.is_relay());
        c.close(0u32.into(), b"done");
        if !relay_selected {
            return Err(err("relay path not confirmed"));
        }
        Ok(format!(
            "PASS bytes={done} sha256={:x} path=relay exporter_match=true",
            digest.finalize()
        ))
    };
    let timeout = gloo_timers::future::TimeoutFuture::new(timeout_ms.clamp(100, 600_000));
    let result = match futures_util::future::select(Box::pin(result), Box::pin(timeout)).await {
        futures_util::future::Either::Left((result, _)) => result,
        futures_util::future::Either::Right(_) => Err(err(format!(
            "probe deadline exceeded after {} bytes",
            PROGRESS.with(|p| p.get())
        ))),
    };
    ep.close().await;
    ACTIVE.with(|a| *a.borrow_mut() = None);
    result
}

mod peer;

mod desktop;
mod memory;
mod resource;
