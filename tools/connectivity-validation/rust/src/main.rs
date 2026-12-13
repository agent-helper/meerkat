//! Isolated interoperability oracle. No product configuration or public discovery.
use iroh::{Endpoint, EndpointAddr, RelayMap, RelayMode};
use sha2::{Digest, Sha256};
use std::{net::SocketAddr, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
const ALPN: &[u8] = b"meerkat-probe/1";
const CHUNK: usize = 65536;
#[derive(Debug)]
struct FileAllowlist(std::path::PathBuf, Option<String>);
fn denied(
    request: &iroh_relay::server::ClientRequest,
    reason: &'static str,
) -> iroh_relay::server::Access {
    // Public temporary identity and a fixed enum-like reason only: never headers,
    // URLs, tokens or key bytes. This is the negative-test oracle, not a timeout.
    eprintln!(
        "{}",
        serde_json::json!({"event":"access_denied","endpoint_id":request.endpoint_id().to_string(),"reason":reason})
    );
    iroh_relay::server::Access::Deny {
        reason: Some(reason.into()),
    }
}
impl iroh_relay::server::AccessControl for FileAllowlist {
    async fn on_connect(
        &self,
        r: &iroh_relay::server::ClientRequest,
    ) -> iroh_relay::server::Access {
        // Native clients omit Origin. A browser Origin is an additional policy,
        // never a substitute for the authenticated endpoint allowlist below.
        if let Some(expected) = &self.1 {
            let mut origins = r.headers().get_all("origin").iter();
            if let Some(origin) = origins.next()
                && (origin.as_bytes() != expected.as_bytes() || origins.next().is_some())
            {
                return denied(r, "origin_not_allowed");
            }
        }
        let allowed = tokio::fs::read_to_string(&self.0).await.unwrap_or_default();
        if allowed
            .lines()
            .any(|line| line.trim() == r.endpoint_id().to_string())
        {
            eprintln!(
                "{}",
                serde_json::json!({"event":"relay_open","endpoint_id":r.endpoint_id().to_string(),"connection_id":format!("{:?}",r.connection_id())})
            );
            iroh_relay::server::Access::Allow
        } else {
            denied(r, "not_allowlisted")
        }
    }
    fn on_disconnect(
        &self,
        endpoint_id: iroh::EndpointId,
        connection_id: iroh_relay::server::ConnectionId,
    ) {
        eprintln!(
            "{}",
            serde_json::json!({"event":"relay_drop","endpoint_id":endpoint_id.to_string(),"connection_id":format!("{connection_id:?}")})
        );
    }
}

// Scope guards report actual destruction of the probe-owned stream/connection task.
struct ResourceGuard(&'static str);
impl ResourceGuard {
    fn new(kind: &'static str) -> Self {
        eprintln!(
            "{}",
            serde_json::json!({"event":"resource_open","kind":kind})
        );
        Self(kind)
    }
}
impl Drop for ResourceGuard {
    fn drop(&mut self) {
        eprintln!(
            "{}",
            serde_json::json!({"event":"resource_drop","kind":self.0})
        );
    }
}

async fn endpoint(relay: Option<&str>, only: bool, bind: &str) -> Result<Endpoint> {
    let mut b = Endpoint::builder(iroh::endpoint::presets::Minimal)
        .portmapper_config(iroh::endpoint::PortmapperConfig::Disabled)
        .alpns(vec![ALPN.to_vec()]);
    if let Ok(file) = std::env::var("PROBE_KEY_FILE") {
        let key: [u8; 32] = std::fs::read(file)?.try_into().map_err(|_| "key length")?;
        b = b.secret_key(iroh::SecretKey::from_bytes(&key));
    }
    if let Ok(file) = std::env::var("PROBE_CA_FILE") {
        let certs = rustls_pemfile::certs(&mut std::io::BufReader::new(std::fs::File::open(file)?))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        b = b.ca_tls_config(iroh_relay::tls::CaTlsConfig::custom_roots(certs));
    }
    if only {
        b = b.clear_ip_transports();
    } else {
        b = b
            .clear_ip_transports()
            .bind_addr(bind.parse::<SocketAddr>()?)?;
    }
    if let Some(url) = relay {
        let quic = std::env::var("PROBE_QAD_PORT")
            .ok()
            .map(|p| p.parse::<u16>())
            .transpose()?
            .map(iroh_relay::RelayQuicConfig::new);
        let map: RelayMap = [iroh::RelayConfig::new(url.parse()?, quic)]
            .into_iter()
            .collect();
        b = b.relay_mode(RelayMode::Custom(map));
    }
    Ok(b.bind().await?)
}
fn path(c: &iroh::endpoint::Connection) -> &'static str {
    let paths = c.paths();
    match paths.iter().find(|p| p.is_selected()) {
        Some(p) if p.is_relay() => "relay",
        Some(_) => "direct",
        None => "unknown",
    }
}
async fn serve(ep: Endpoint) -> Result<()> {
    loop {
        let Some(incoming) = ep.accept().await else {
            return Ok(());
        };
        tokio::spawn(async move {
            let _task = ResourceGuard::new("host_task");
            let result: Result<()> = async {
                let c = incoming.await?;
                let _connection = ResourceGuard::new("host_connection");
                let (mut tx, mut rx) = c.accept_bi().await?;
                let _stream = ResourceGuard::new("host_stream");
                let mut exporter = [0u8; 32];
                c.export_keying_material(&mut exporter, b"meerkat-probe", b"v1")
                    .map_err(|_| "exporter failed")?;
                // Echo stream: u32 byte length, bounded chunk payload; zero terminates.
                loop {
                    let n = rx.read_u32().await? as usize;
                    if n == 0 {
                        tx.write_all(&exporter).await?;
                        tx.finish()?;
                        c.closed().await;
                        break;
                    }
                    if n > CHUNK {
                        return Err("chunk exceeds bound".into());
                    }
                    let mut buf = vec![0; n];
                    rx.read_exact(&mut buf).await?;
                    tx.write_u32(n as u32).await?;
                    tx.write_all(&buf).await?;
                }
                Ok(())
            }
            .await;
            if let Err(e) = result {
                eprintln!("connection error: {e}");
            }
        });
    }
}
async fn check(ep: &Endpoint, addr: EndpointAddr, bytes: usize) -> Result<serde_json::Value> {
    let start = std::time::Instant::now();
    let c = ep.connect(addr, ALPN).await?;
    let interval = std::env::var("PROBE_INTERVAL_MS")
        .ok()
        .map(|v| v.parse::<u64>())
        .transpose()?
        .unwrap_or(0);
    let (mut tx, mut rx) = c.open_bi().await?;
    let mut digest = Sha256::new();
    let mut done = 0;
    while done < bytes {
        let n = (bytes - done).min(CHUNK);
        let data: Vec<u8> = (done..done + n).map(|i| (i % 251) as u8).collect();
        tx.write_u32(n as u32).await?;
        tx.write_all(&data).await?;
        if rx.read_u32().await? as usize != n {
            return Err("echo length mismatch".into());
        }
        let mut got = vec![0; n];
        rx.read_exact(&mut got).await?;
        if got != data {
            return Err("echo content/order mismatch".into());
        }
        digest.update(&got);
        done += n;
        if interval > 0 {
            println!(
                "{}",
                serde_json::json!({"event":"progress","bytes":done,"path":path(&c),"elapsed_ms":start.elapsed().as_millis()})
            );
            tokio::time::sleep(Duration::from_millis(interval)).await;
        }
    }
    tx.write_u32(0).await?;
    tx.finish()?;
    let mut peer_exporter = [0; 32];
    rx.read_exact(&mut peer_exporter).await?;
    let mut own = [0; 32];
    c.export_keying_material(&mut own, b"meerkat-probe", b"v1")
        .map_err(|_| "exporter failed")?;
    if peer_exporter != own {
        return Err("channel binding mismatch".into());
    }
    let result = serde_json::json!({"status":"PASS","bytes":done,"sha256":format!("{:x}",digest.finalize()),"path":path(&c),"elapsed_ms":start.elapsed().as_millis(),"exporter_match":true});
    c.close(0u32.into(), b"probe done");
    Ok(result)
}
#[tokio::main]
async fn main() -> Result<()> {
    if let Ok(filter) = std::env::var("RUST_LOG") {
        tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_ansi(false)
            .with_writer(std::io::stderr)
            .init();
    }
    let a: Vec<String> = std::env::args().collect();
    match a.get(1).map(String::as_str) {
        Some("key-id") => {
            let key:[u8;32]=std::fs::read(a.get(2).ok_or("key path")?)?.try_into().map_err(|_|"key length")?;
            println!("{}",iroh::SecretKey::from_bytes(&key).public());
        }
        Some("tls-relay") => {
            use std::{io::BufReader,fs::File,sync::Arc};
            use iroh_relay::server::{ServerConfig,RelayConfig,TlsConfig,CertConfig,Server};
            let bind=a.get(2).ok_or("bind")?.parse::<SocketAddr>()?;
            let certs=rustls_pemfile::certs(&mut BufReader::new(File::open(a.get(3).ok_or("cert")?)?)).collect::<std::result::Result<Vec<_>,_>>()?;
            let key=rustls_pemfile::private_key(&mut BufReader::new(File::open(a.get(4).ok_or("key")?)?))?.ok_or("missing TLS key")?;
            let tls=rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()?.with_no_client_auth().with_single_cert(certs,key)?;
            let mut relay=RelayConfig::new("127.0.0.1:0".parse::<SocketAddr>()?);
            relay.tls=Some(TlsConfig::new(bind,CertConfig::Manual {server_config:tls}));
            relay.access=Arc::new(FileAllowlist(a.get(5).ok_or("allowlist")?.into(), a.get(6).cloned()));
            let mut cfg=ServerConfig::default();cfg.relay=Some(relay);
            cfg.quic=Some(iroh_relay::server::QuicConfig::new(bind));
            let server=Server::spawn(cfg).await?;
            println!("{}",serde_json::json!({"https_addr":server.https_addr().unwrap().to_string()}));
            tokio::signal::ctrl_c().await?;server.shutdown().await?;
        }
        Some("relay") => {
            let bind=a.get(2).map(String::as_str).unwrap_or("127.0.0.1:0").parse::<SocketAddr>()?;
            if !bind.ip().is_loopback() { return Err("insecure probe relay must bind loopback; use SSH tunnel or TLS deployment".into()); }
            let mut cfg=iroh_relay::server::ServerConfig::default();
            cfg.relay=Some(iroh_relay::server::RelayConfig::new(bind));
            let server=iroh_relay::server::Server::spawn(cfg).await?;
            println!("{}",serde_json::json!({"relay_url":format!("http://{}",server.http_addr().unwrap())}));
            tokio::signal::ctrl_c().await?;server.shutdown().await?;
        }
        Some("host") => {
            let relay=a.get(2).filter(|v|v.as_str()!="-").map(String::as_str);
            let bind=a.get(3).map(String::as_str).unwrap_or("127.0.0.1:0");
            let only=a.get(4).is_some_and(|s|s=="relay-only");
            let ep=endpoint(relay,only,bind).await?;
            if relay.is_some(){tokio::time::timeout(Duration::from_secs(15),ep.online()).await?;}
            if std::env::var_os("PROBE_QAD_PORT").is_some() {
                use iroh::Watcher as _;
                let report=tokio::time::timeout(Duration::from_secs(20),ep.net_report().initialized()).await?;
                eprintln!("NET_REPORT {report:?}");
            }
            println!("{}",serde_json::to_string(&ep.addr())?);
            tokio::select!{r=serve(ep.clone())=>r?, _=tokio::signal::ctrl_c()=>{}}
            ep.close().await;
        }
        Some("client")=>{
            let addr:EndpointAddr=serde_json::from_slice(&std::fs::read(a.get(2).ok_or("ticket path")?)?)?;
            let relay=a.get(3).filter(|v|v.as_str()!="-").map(String::as_str);
            let only=a.get(4).is_some_and(|x|x=="relay-only");
            let bytes=a.get(5).map(|s|s.parse()).transpose()?.unwrap_or(1048576);
            let ep=endpoint(relay,only,"0.0.0.0:0").await?;
            let deadline=std::env::var("PROBE_TIMEOUT_SECS").ok().map(|s|s.parse::<u64>()).transpose()?.unwrap_or(60);
            let r=tokio::time::timeout(Duration::from_secs(deadline),check(&ep,addr,bytes)).await;
            ep.close().await;
            println!("{}",r??);
        }
        Some("capabilities")=>println!("{}",serde_json::json!({"core":"1.4.1","relay":"1.4.1","alpn":"meerkat-probe/1","chunk":CHUNK,"public_discovery":false,"exporter":true})),
        _=>return Err("usage: peer-probe relay [loopback:port] | host RELAY_OR_- [bind] | client TICKET RELAY_OR_- [relay-only|auto] [bytes] | capabilities".into())
    }
    Ok(())
}

#[cfg(test)]
#[path = "g0_tests.rs"]
mod g0_tests;
