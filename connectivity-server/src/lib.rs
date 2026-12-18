//! Private TLS relay. EndpointId admission grants infrastructure access only;
//! Host pairing and business authorization remain a separate protocol layer.
mod managed;
use managed::Managed;
pub use managed::ManagedConfig;

use iroh_base::EndpointId;
use iroh_relay::server::{
    Access, AccessControl, CertConfig, ClientRateLimit, ClientRequest, ConnectionId, QuicConfig,
    RelayConfig, Server, ServerConfig, TlsConfig, clients::Clients,
};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{BufReader, Read},
    net::{Ipv4Addr, SocketAddr},
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

const MAX_CONFIG_BYTES: usize = 64 * 1024;
const MAX_ADMISSION_BYTES: usize = 256 * 1024;
const MAX_ENDPOINTS: usize = 4096;
const MAX_TLS_BYTES: usize = 1024 * 1024;

/// Fixed, non-sensitive errors: never formats request URLs, headers or keys.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("configuration is missing, unreadable, oversized or invalid")]
    Config,
    #[error("admission source is missing, unreadable, oversized or invalid")]
    Admission,
    #[error("TLS certificate or private key is missing, unreadable or invalid")]
    Tls,
    #[error("managed authorization state or deployment secret is missing, unreadable or invalid")]
    Managed,
    #[error("relay failed to bind or start")]
    Start,
    #[error("relay shutdown failed")]
    Shutdown,
}

/// Explicit private relay configuration. All paths resolve relative to this file.
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub https_bind_addr: SocketAddr,
    /// Optional explicit UDP QUIC Address Discovery listener.
    pub quic_bind_addr: Option<SocketAddr>,
    pub certificate: PathBuf,
    pub private_key: PathBuf,
    pub admission_file: PathBuf,
    #[serde(default)]
    pub browser_origins: Vec<String>,
    pub max_connections: usize,
    pub reload_interval_ms: u64,
    pub client_rx_bytes_per_second: u32,
    pub metrics_addr: Option<SocketAddr>,
    pub managed: Option<ManagedConfig>,
}
impl Config {
    pub fn load(path: &Path) -> Result<Self, Error> {
        let bytes = bounded_read(path, MAX_CONFIG_BYTES).map_err(|_| Error::Config)?;
        let mut config: Self =
            toml::from_str(std::str::from_utf8(&bytes).map_err(|_| Error::Config)?)
                .map_err(|_| Error::Config)?;
        let base = path.parent().unwrap_or(Path::new("."));
        for value in [
            &mut config.certificate,
            &mut config.private_key,
            &mut config.admission_file,
        ] {
            if value.is_relative() {
                *value = base.join(&*value);
            }
        }
        if let Some(managed) = &mut config.managed {
            for value in [&mut managed.secret_file, &mut managed.state_file] {
                if value.is_relative() {
                    *value = base.join(&*value);
                }
            }
        }
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<(), Error> {
        if !(1..=4096).contains(&self.max_connections)
            || !(50..=5000).contains(&self.reload_interval_ms)
            || !(1..=1024 * 1024 * 1024).contains(&self.client_rx_bytes_per_second)
            || self.browser_origins.len() > 16
            || self
                .metrics_addr
                .is_some_and(|addr| !addr.ip().is_loopback())
        {
            return Err(Error::Config);
        }
        let mut seen = HashSet::new();
        for origin in &self.browser_origins {
            let url = url::Url::parse(origin).map_err(|_| Error::Config)?;
            if origin.len() > 2048
                || url.scheme() != "https"
                || url.host_str().is_none()
                || url.origin().ascii_serialization() != *origin
                || !seen.insert(origin)
            {
                return Err(Error::Config);
            }
        }
        if let Some(managed) = &self.managed {
            managed.validate()?;
            if managed.state_file == self.certificate
                || managed.state_file == self.private_key
                || managed.state_file == self.admission_file
            {
                return Err(Error::Config);
            }
        }
        Ok(())
    }
}

fn bounded_read(path: &Path, max: usize) -> Result<Vec<u8>, ()> {
    if !std::fs::metadata(path).map_err(|_| ())?.is_file() {
        return Err(());
    }
    let file = File::open(path).map_err(|_| ())?;
    if !file.metadata().map_err(|_| ())?.is_file() {
        return Err(());
    }
    let mut bytes = Vec::new();
    file.take((max + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| ())?;
    if bytes.len() > max {
        return Err(());
    }
    Ok(bytes)
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct AdmissionFile {
    endpoint_ids: Vec<String>,
}
fn load_admission(path: &Path) -> Result<HashSet<EndpointId>, Error> {
    let bytes = bounded_read(path, MAX_ADMISSION_BYTES).map_err(|_| Error::Admission)?;
    let file: AdmissionFile =
        toml::from_str(std::str::from_utf8(&bytes).map_err(|_| Error::Admission)?)
            .map_err(|_| Error::Admission)?;
    if file.endpoint_ids.len() > MAX_ENDPOINTS {
        return Err(Error::Admission);
    }
    let mut ids = HashSet::new();
    for id in file.endpoint_ids {
        if id.len() > 64 || !ids.insert(id.parse().map_err(|_| Error::Admission)?) {
            return Err(Error::Admission);
        }
    }
    Ok(ids)
}

fn origin_allowed(headers: &http::HeaderMap, expected: &[String]) -> bool {
    let mut origins = headers.get_all(http::header::ORIGIN).iter();
    let Some(origin) = origins.next() else {
        return true;
    };
    origins.next().is_none()
        && expected
            .iter()
            .any(|value| value.as_bytes() == origin.as_bytes())
}

#[derive(Debug)]
struct State {
    allowed: Option<HashSet<EndpointId>>,
    managed_allowed: HashSet<EndpointId>,
    // Includes callbacks admitted before upstream has registered the socket.
    admitted: HashMap<ConnectionId, EndpointId>,
    // Revocation is terminal for a ConnectionId, even if source access returns
    // before upstream registration finishes. Only on_disconnect clears it.
    revoked: HashSet<ConnectionId>,
    clients: Option<Clients>,
}
impl State {
    fn allows(&self, endpoint: &EndpointId) -> bool {
        self.allowed
            .as_ref()
            .is_some_and(|ids| ids.contains(endpoint))
            || self.managed_allowed.contains(endpoint)
    }
}

#[derive(Debug)]
struct AdmissionGate {
    config: Arc<Config>,
    managed: Option<Arc<Managed>>,
    state: Mutex<State>,
}
impl AdmissionGate {
    fn refresh(&self) {
        let (clients, revoked) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            // Each source fails closed independently.
            state.allowed = load_admission(&self.config.admission_file).ok();
            if let Some(managed) = &self.managed {
                state.managed_allowed = managed.admitted_endpoints();
            }
            let newly_revoked: Vec<_> = state
                .admitted
                .iter()
                .filter_map(|(connection, endpoint)| {
                    (!state.allows(endpoint)).then_some(*connection)
                })
                .collect();
            state.revoked.extend(newly_revoked);
            let revoked = state
                .admitted
                .iter()
                .filter(|(connection, _)| state.revoked.contains(connection))
                .map(|(connection, endpoint)| (*connection, *endpoint))
                .collect::<Vec<_>>();
            (state.clients.clone(), revoked)
        };
        if let Some(clients) = clients {
            for (connection, endpoint) in revoked {
                // Retry every refresh until on_disconnect removes this admission.
                // This closes the callback-before-register race without evicting
                // an unrelated new connection for the same EndpointId.
                clients.disconnect(endpoint, Some(connection));
            }
        }
    }
}
impl AccessControl for AdmissionGate {
    async fn on_connect(&self, request: &ClientRequest) -> Access {
        self.refresh();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !origin_allowed(request.headers(), &self.config.browser_origins)
            || !state.allows(&request.endpoint_id())
            || state.admitted.len() >= self.config.max_connections
        {
            return Access::Deny {
                reason: Some("private relay admission denied".into()),
            };
        }
        state
            .admitted
            .insert(request.connection_id(), request.endpoint_id());
        Access::Allow
    }
    fn on_disconnect(&self, _endpoint: EndpointId, connection: ConnectionId) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.admitted.remove(&connection);
        state.revoked.remove(&connection);
    }
}

/// Owns the upstream server and the bounded admission refresh task.
pub struct PrivateRelay {
    server: Option<Server>,
    refresh_task: tokio::task::JoinHandle<()>,
    https_addr: SocketAddr,
    control: Option<(SocketAddr, tokio::task::JoinHandle<Result<(), Error>>)>,
}
impl PrivateRelay {
    pub async fn spawn(config: Config) -> Result<Self, Error> {
        config.validate()?;
        // Validate the whole source before opening any listening socket.
        let allowed = load_admission(&config.admission_file)?;
        let cert_bytes =
            bounded_read(&config.certificate, MAX_TLS_BYTES).map_err(|_| Error::Tls)?;
        let key_bytes = bounded_read(&config.private_key, MAX_TLS_BYTES).map_err(|_| Error::Tls)?;
        let certs = rustls_pemfile::certs(&mut BufReader::new(cert_bytes.as_slice()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| Error::Tls)?;
        let key = rustls_pemfile::private_key(&mut BufReader::new(key_bytes.as_slice()))
            .map_err(|_| Error::Tls)?
            .ok_or(Error::Tls)?;
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|_| Error::Tls)?
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .map_err(|_| Error::Tls)?;
        let control = if let Some(managed) = &config.managed {
            let state = Arc::new(Managed::open(managed.clone())?);
            let listener = tokio::net::TcpListener::bind(managed.bind_addr)
                .await
                .map_err(|_| Error::Start)?;
            let addr = listener.local_addr().map_err(|_| Error::Start)?;
            Some((addr, listener, state))
        } else {
            None
        };
        let control_tls = control.as_ref().map(|_| tls.clone());
        let config = Arc::new(config);
        let gate = Arc::new(AdmissionGate {
            config: config.clone(),
            managed: control.as_ref().map(|(_, _, state)| state.clone()),
            state: Mutex::new(State {
                allowed: Some(allowed),
                managed_allowed: HashSet::new(),
                admitted: HashMap::new(),
                revoked: HashSet::new(),
                clients: None,
            }),
        });
        // Upstream requires an HTTP captive-portal listener. Bind only loopback;
        // relay data is served on the mandatory TLS listener.
        let mut relay = RelayConfig::new((Ipv4Addr::LOCALHOST, 0));
        relay.tls = Some(TlsConfig::new(
            config.https_bind_addr,
            CertConfig::Manual { server_config: tls },
        ));
        relay.access = gate.clone();
        relay.key_cache_capacity = Some(MAX_ENDPOINTS);
        relay.limits.client_rx = Some(ClientRateLimit::new(
            NonZeroU32::new(config.client_rx_bytes_per_second).ok_or(Error::Config)?,
        ));
        let mut server_config = ServerConfig::default();
        server_config.relay = Some(relay);
        server_config.metrics_addr = config.metrics_addr;
        // Only the explicitly configured private UDP observation service is enabled.
        server_config.quic = config.quic_bind_addr.map(QuicConfig::new);
        let server = Server::spawn(server_config)
            .await
            .map_err(|_| Error::Start)?;
        let https_addr = server.https_addr().ok_or(Error::Start)?;
        gate.state.lock().unwrap_or_else(|e| e.into_inner()).clients = server
            .relay_service()
            .map(|service| service.clients().clone());
        let refresh_task = tokio::spawn(async move {
            let mut interval =
                tokio::time::interval(Duration::from_millis(config.reload_interval_ms));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                if let Some(managed) = &gate.managed {
                    tokio::select! {
                        _ = interval.tick() => {}
                        _ = managed.changed.notified() => {}
                    }
                } else {
                    interval.tick().await;
                }
                gate.refresh();
            }
        });
        Ok(Self {
            server: Some(server),
            refresh_task,
            https_addr,
            control: control
                .zip(control_tls)
                .map(|((addr, listener, state), tls)| {
                    (addr, tokio::spawn(managed::serve(listener, tls, state)))
                }),
        })
    }
    pub fn https_addr(&self) -> SocketAddr {
        self.https_addr
    }
    pub fn control_addr(&self) -> Option<SocketAddr> {
        self.control.as_ref().map(|(addr, _)| *addr)
    }

    /// Waits for an unexpected listener exit.
    pub async fn wait(&mut self) -> Result<(), Error> {
        let server = self.server.as_mut().ok_or(Error::Shutdown)?;
        let result = if let Some((_, control)) = &mut self.control {
            tokio::select! {
                result = server.join() => result,
                result = control => {
                    self.control.take();
                    return result.map_err(|_| Error::Shutdown)?;
                }
            }
        } else {
            server.join().await
        };
        // Once join resolves, its supervisor JoinHandle is consumed. Drop that
        // server rather than letting shutdown await the completed handle again.
        // If wait is cancelled while pending (e.g. by SIGTERM select), the
        // server remains owned here and normal graceful shutdown is available.
        self.server.take();
        self.refresh_task.abort();
        result
            .map_err(|_| Error::Shutdown)?
            .map_err(|_| Error::Shutdown)
    }
    pub async fn shutdown(mut self) -> Result<(), Error> {
        self.refresh_task.abort();
        let _ = (&mut self.refresh_task).await;
        if let Some((_, control)) = self.control.take() {
            control.abort();
            let _ = control.await;
        }
        if let Some(server) = self.server.take() {
            server.shutdown().await.map_err(|_| Error::Shutdown)?;
        }
        Ok(())
    }
}
impl Drop for PrivateRelay {
    fn drop(&mut self) {
        self.refresh_task.abort();
        if let Some((_, control)) = &self.control {
            control.abort();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};

    #[derive(Debug)]
    struct PauseFirstAdmission {
        gate: Arc<AdmissionGate>,
        entered: tokio::sync::Notify,
        release: tokio::sync::Notify,
        first: std::sync::atomic::AtomicBool,
    }
    impl AccessControl for PauseFirstAdmission {
        async fn on_connect(&self, request: &ClientRequest) -> Access {
            let result = self.gate.on_connect(request).await;
            if matches!(result, Access::Allow)
                && self.first.swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                self.entered.notify_one();
                self.release.notified().await;
            }
            result
        }
        fn on_disconnect(&self, endpoint: EndpointId, connection: ConnectionId) {
            self.gate.on_disconnect(endpoint, connection);
        }
    }

    #[tokio::test]
    async fn revoked_pending_registration_stays_revoked_after_source_restoration() {
        use iroh_relay::{
            client::ClientBuilder,
            protos::relay::{ClientToRelayMsg, RelayToClientMsg},
        };
        let dir = tempfile::tempdir().unwrap();
        let key = iroh_base::SecretKey::from_bytes(&[31; 32]);
        let source = dir.path().join("admission.toml");
        let allowed = format!("endpoint_ids = [\"{}\"]", key.public());
        std::fs::write(&source, &allowed).unwrap();
        let config = Arc::new(Config {
            https_bind_addr: "127.0.0.1:0".parse().unwrap(),
            quic_bind_addr: None,
            certificate: dir.path().join("unused-cert"),
            private_key: dir.path().join("unused-key"),
            admission_file: source.clone(),
            browser_origins: vec![],
            max_connections: 2,
            reload_interval_ms: 50,
            client_rx_bytes_per_second: 1048576,
            metrics_addr: None,
            managed: None,
        });
        let gate = Arc::new(AdmissionGate {
            config,
            managed: None,
            state: Mutex::new(State {
                allowed: Some(load_admission(&source).unwrap()),
                managed_allowed: HashSet::new(),
                admitted: HashMap::new(),
                revoked: HashSet::new(),
                clients: None,
            }),
        });
        let paused = Arc::new(PauseFirstAdmission {
            gate: gate.clone(),
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
            first: true.into(),
        });
        let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.cert.der().clone()],
                rustls::pki_types::PrivateKeyDer::Pkcs8(cert.signing_key.serialize_der().into()),
            )
            .unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(cert.cert.der().clone()).unwrap();
        let client_tls = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let mut relay_config = RelayConfig::new((Ipv4Addr::LOCALHOST, 0));
        relay_config.tls = Some(TlsConfig::new(
            (Ipv4Addr::LOCALHOST, 0),
            CertConfig::Manual { server_config: tls },
        ));
        relay_config.access = paused.clone();
        let mut config = ServerConfig::default();
        config.relay = Some(relay_config);
        let server = Server::spawn(config).await.unwrap();
        gate.state.lock().unwrap().clients = server.relay_service().map(|s| s.clients().clone());
        let builder = ClientBuilder::new(
            format!("https://{}", server.https_addr().unwrap())
                .parse::<iroh_base::RelayUrl>()
                .unwrap(),
            key,
            iroh_dns::dns::DnsResolver::new(),
        )
        .tls_client_config(client_tls);
        let new_builder = builder.clone();
        let connecting = tokio::spawn(async move { builder.connect().await.unwrap() });
        tokio::time::timeout(Duration::from_secs(3), paused.entered.notified())
            .await
            .unwrap();
        // Deterministically hold AccessControl before it can return and before
        // upstream registration; disconnect cannot find this admitted socket yet.
        std::fs::write(&source, "endpoint_ids = []").unwrap();
        gate.refresh();
        std::fs::write(&source, &allowed).unwrap();
        gate.refresh();
        paused.release.notify_one();
        let mut client = tokio::time::timeout(Duration::from_secs(3), connecting)
            .await
            .unwrap()
            .unwrap();
        client.send(ClientToRelayMsg::Ping([3; 8])).await.unwrap();
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(3), client.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap(),
            RelayToClientMsg::Pong(_)
        ));
        // Pong proves the real upstream registration completed. Restored source
        // must not pardon the old ConnectionId on this next reconciliation.
        gate.refresh();
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if !matches!(client.next().await, Some(Ok(_))) {
                    break;
                }
            }
        })
        .await
        .expect("revoked ConnectionId survived restored admission source");
        let mut replacement = new_builder.connect().await.unwrap();
        replacement
            .send(ClientToRelayMsg::Ping([4; 8]))
            .await
            .unwrap();
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(3), replacement.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap(),
            RelayToClientMsg::Pong(_)
        ));
        server.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn unexpected_upstream_exit_can_be_waited_then_cleaned_up_without_double_poll() {
        // Upstream's no-services configuration terminates its real supervisor
        // with NoRelayServicesEnabled, without a test-only abort API or timer.
        let server = Server::spawn(ServerConfig::default()).await.unwrap();
        let mut relay = PrivateRelay {
            server: Some(server),
            refresh_task: tokio::spawn(std::future::pending()),
            control: None,
            https_addr: "127.0.0.1:0".parse().unwrap(),
        };
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(3), relay.wait())
                .await
                .unwrap(),
            Err(Error::Shutdown)
        ));
        relay
            .shutdown()
            .await
            .expect("cleanup must not re-await a consumed supervisor JoinHandle");
    }

    #[test]
    fn origin_policy_requires_exact_single_configured_origin() {
        let expected = vec!["https://client.example".into()];
        for (origins, allowed) in [
            (vec![], true),
            (vec!["https://client.example"], true),
            (vec!["https://evil.example"], false),
            (vec!["null"], false),
            (
                vec!["https://client.example", "https://client.example"],
                false,
            ),
            (vec!["https://client.example, https://evil.example"], false),
        ] {
            let mut headers = http::HeaderMap::new();
            for value in &origins {
                headers.append("origin", value.parse().unwrap());
            }
            assert_eq!(
                origin_allowed(&headers, &expected),
                allowed,
                "origins={origins:?}"
            );
        }
        let mut headers = http::HeaderMap::new();
        headers.insert("origin", "https://client.example".parse().unwrap());
        assert!(
            !origin_allowed(&headers, &[]),
            "default must not grant arbitrary browser origins"
        );
    }
}
