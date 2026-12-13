//! Authenticated unified remote control transport. Session/retry logic stays shared.
use super::{ConnectFuture, Connector, Opened};
use crate::{ClientError, RemoteCredentials};
use meerkat_connectivity::{
    Endpoint, PeerAddress, PeerConnection, RelayQadLease, candidates::MAX_RELAY_URLS,
    identity::IdentityBinding,
};
use meerkat_connectivity::{
    SecretKey,
    candidates::PeerCandidates,
    managed::{ControlClient, ControlConfig, RouteRecord},
};
use meerkat_protocol::connectivity::PeerCapabilities;
use meerkat_protocol::v1::RelayQadConfig;
use std::num::NonZeroU16;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct PeerConnector {
    pub endpoint: Arc<Endpoint>,
    pub address: PeerAddress,
    pub binding: IdentityBinding,
    pub credentials: RemoteCredentials,
    pub capabilities: PeerCapabilities,
}
/// Authenticated resource-channel context. Control transport remains its lifetime owner.
#[derive(Clone)]
pub struct PeerResources {
    pub host_id: String,
    pub connection: PeerConnection,
    pub connection_id: [u8; 32],
    pub capabilities: PeerCapabilities,
    pub budget: meerkat_connectivity::budget::ConnectionBudget,
    pub epoch: Option<String>,
    pub generation: u64,
}
impl Connector for PeerConnector {
    fn connect(&self) -> ConnectFuture<'_> {
        Box::pin(async move {
            if self.address.endpoint_id != self.binding.endpoint_id {
                return Err(ClientError::Unauthorized(
                    "peer address does not match trusted binding".into(),
                ));
            }
            let connection = self
                .endpoint
                .connect(self.address.clone())
                .await
                .map_err(|e| ClientError::Connect(e.to_string()))?;
            let peer = crate::peer::authenticate_peer(
                connection,
                &self.binding,
                &self.credentials,
                self.capabilities,
            )
            .await?;
            opened_peer(peer, self.binding.host_id.clone()).await
        })
    }

    fn claim_relay_qad(&self, config: RelayQadConfig) -> Option<RelayQadLease> {
        self.endpoint
            .claim_relay_qad(relay_qad_ports(&self.address.relay_urls, config))
    }
}

impl std::fmt::Debug for PeerConnector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PeerConnector")
            .field("address", &self.address)
            .field("host_id", &self.binding.host_id)
            .finish_non_exhaustive()
    }
}

async fn opened_peer(
    peer: crate::peer::AuthenticatedPeer,
    host_id: String,
) -> Result<Opened, ClientError> {
    let resources = PeerResources {
        budget: meerkat_connectivity::budget::ConnectionBudget::new(
            Default::default(),
            peer.capabilities,
        )
        .map_err(|e| ClientError::Protocol(e.to_string()))?,
        epoch: None,
        generation: 0,
        host_id,
        connection: peer.connection.clone(),
        connection_id: peer.connection_id,
        capabilities: peer.capabilities,
    };
    let stream = meerkat_connectivity::control::into_stream_accounted(
        peer.connection,
        peer.control,
        peer.capabilities.max_frame_bytes,
        &resources.budget,
    )
    .await
    .map_err(|e| ClientError::Protocol(e.to_string()))?;
    Ok(Opened {
        stream: Box::new(stream),
        machine: Some(crate::HostMachine::reported("", crate::HostRoute::Unknown)),
        resources: Some(resources),
    })
}

type EndpointFuture =
    std::pin::Pin<Box<dyn Future<Output = Result<Arc<Endpoint>, ClientError>> + Send>>;
type EndpointProvider = Arc<dyn Fn() -> EndpointFuture + Send + Sync>;

/// Typed hints are resolved afresh on every reconnect under the core's single dial budget.
#[derive(Clone)]
pub struct CandidatePeerConnector {
    endpoint: Arc<Mutex<Arc<Endpoint>>>,
    endpoint_provider: Option<EndpointProvider>,
    candidates: meerkat_connectivity::candidates::PeerCandidates,
    binding: IdentityBinding,
    credentials: RemoteCredentials,
    first: Arc<std::sync::Mutex<Option<Opened>>>,
    inherit_qad: bool,
    managed: Option<Arc<ManagedDial>>,
    discovered: Arc<Mutex<Option<DiscoveredRoute>>>,
}

#[derive(Clone, Debug)]
pub struct DiscoveredRoute {
    pub control: ControlConfig,
    pub record: RouteRecord,
    pub candidates: PeerCandidates,
}
struct ManagedDial {
    key: SecretKey,
    control: Mutex<Option<ControlConfig>>,
    fallback: Mutex<Option<PeerCandidates>>,
    revision: std::sync::atomic::AtomicU64,
}
impl CandidatePeerConnector {
    pub fn new(
        endpoint: Arc<Endpoint>,
        candidates: meerkat_connectivity::candidates::PeerCandidates,
        binding: IdentityBinding,
        credentials: RemoteCredentials,
    ) -> Result<Self, ClientError> {
        candidates
            .validate()
            .map_err(|e| ClientError::Connect(e.to_string()))?;
        if candidates.endpoint_id != binding.endpoint_id {
            return Err(ClientError::Unauthorized(
                "peer hints differ from trusted binding".into(),
            ));
        }
        Ok(Self {
            endpoint: Arc::new(Mutex::new(endpoint)),
            endpoint_provider: None,
            candidates,
            binding,
            credentials,
            first: Default::default(),
            inherit_qad: true,
            managed: None,
            discovered: Default::default(),
        })
    }
    /// Reacquires the current shared endpoint on each dial, including automatic reconnects.
    pub fn with_endpoint_provider<F, Fut>(mut self, provider: F) -> Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Arc<Endpoint>, ClientError>> + Send + 'static,
    {
        self.endpoint_provider = Some(Arc::new(move || Box::pin(provider())));
        self
    }

    pub fn with_managed_identity(
        mut self,
        key: SecretKey,
        config: Option<ControlConfig>,
        revision: u64,
    ) -> Self {
        self.managed = Some(Arc::new(ManagedDial {
            key,
            control: Mutex::new(config),
            fallback: Mutex::new(None),
            revision: std::sync::atomic::AtomicU64::new(revision),
        }));
        self
    }

    async fn dial(&self) -> Result<PeerConnection, ClientError> {
        let endpoint = match &self.endpoint_provider {
            Some(provider) => {
                let fresh = provider().await?;
                *self.endpoint.lock().unwrap() = fresh.clone();
                fresh
            }
            None => self.endpoint.lock().unwrap().clone(),
        };
        let cancel = meerkat_connectivity::CancellationToken::new();
        let Some(managed) = &self.managed else {
            return endpoint
                .connect_candidates(&self.candidates, &cancel)
                .await
                .map_err(|error| ClientError::Connect(error.to_string()));
        };
        let control = managed.control.lock().unwrap().clone();
        let Some(control) = control else {
            return endpoint
                .connect_candidates(&self.candidates, &cancel)
                .await
                .map_err(|error| ClientError::Connect(error.to_string()));
        };
        let fallback = managed.fallback.lock().unwrap().clone();
        let known =
            endpoint.connect_discovered(fallback.as_ref().unwrap_or(&self.candidates), &cancel);
        let directory = async {
            let client = ControlClient::with_trust(
                control.clone(),
                managed.key.clone(),
                endpoint.relay_trust(),
            )
            .ok()?;
            let route = client.lookup(self.binding.endpoint_id).await.ok()?;
            let prior = managed
                .revision
                .fetch_max(route.revision, std::sync::atomic::Ordering::Relaxed);
            if route.revision < prior {
                return None;
            }
            let candidates = route.candidates(self.binding.endpoint_id).ok()?;
            let connection = endpoint
                .connect_discovered(&candidates, &cancel)
                .await
                .ok()?;
            Some((
                connection,
                DiscoveredRoute {
                    control,
                    record: route,
                    candidates,
                },
            ))
        };
        tokio::pin!(known, directory);
        let dial = async {
            tokio::select! {
                result = &mut known => match result {
                    Ok(connection) => Ok((connection, None)),
                    Err(error) => directory.await
                        .map(|(connection, candidates)| (connection, Some(candidates)))
                        .ok_or(error),
                },
                result = &mut directory => match result {
                    Some((connection, candidates)) => Ok((connection, Some(candidates))),
                    None => known.await.map(|connection| (connection, None)),
                },
            }
        };
        let (connection, discovered) = tokio::time::timeout(
            std::time::Duration::from_secs(meerkat_protocol::connectivity::DIAL_TIMEOUT_SECS),
            dial,
        )
        .await
        .map_err(|_| ClientError::Connect("peer connection timed out".into()))?
        .map_err(|error| ClientError::Connect(error.to_string()))?;
        *self.discovered.lock().unwrap() = discovered;
        Ok(connection)
    }
    /// Reuses the invitation-authenticated stream for ServiceHello exactly once.
    /// This pairing connector does not enable QAD. Once the record is saved, the
    /// saved-Host connector inherits the configuration from its own Welcome.
    pub async fn with_authenticated(
        mut self,
        peer: crate::peer::AuthenticatedPeer,
    ) -> Result<Self, ClientError> {
        if peer.connection.remote_id() != self.binding.endpoint_id {
            return Err(ClientError::Unauthorized(
                "paired endpoint differs from trusted binding".into(),
            ));
        }
        let opened = opened_peer(peer, self.binding.host_id.clone()).await?;
        *self.first.lock().unwrap() = Some(opened);
        self.inherit_qad = false;
        Ok(self)
    }
}
impl Connector for CandidatePeerConnector {
    fn connect(&self) -> ConnectFuture<'_> {
        Box::pin(async move {
            if let Some(opened) = self.first.lock().unwrap().take() {
                return Ok(opened);
            }
            let connection = self.dial().await?;
            let peer = crate::peer::authenticate_peer(
                connection,
                &self.binding,
                &self.credentials,
                meerkat_protocol::connectivity::PeerCapabilities {
                    max_frame_bytes: meerkat_protocol::connectivity::MAX_FRAME_BYTES,
                    max_bulk_streams: meerkat_protocol::connectivity::MAX_BULK_STREAMS,
                },
            )
            .await?;
            opened_peer(peer, self.binding.host_id.clone()).await
        })
    }

    fn accept_managed_connection(&self, config: meerkat_protocol::v1::ManagedConnection) {
        if let Some(managed) = &self.managed
            && let Some(config) = ControlConfig::from_welcome(config)
        {
            let mut current = managed.control.lock().unwrap();
            if current.as_ref() != Some(&config) {
                *current = Some(config);
                managed
                    .revision
                    .store(0, std::sync::atomic::Ordering::Relaxed);
                *managed.fallback.lock().unwrap() = None;
                *self.discovered.lock().unwrap() = None;
            } else if let Some(route) = self.discovered.lock().unwrap().as_ref() {
                *managed.fallback.lock().unwrap() = Some(route.candidates.clone());
            }
        }
    }

    fn discovered_route(&self) -> Option<DiscoveredRoute> {
        self.discovered.lock().unwrap().clone()
    }

    fn claim_relay_qad(&self, config: RelayQadConfig) -> Option<RelayQadLease> {
        if !self.inherit_qad {
            return None;
        }
        let discovered = self.discovered.lock().unwrap();
        let fallback = self
            .managed
            .as_ref()
            .and_then(|managed| managed.fallback.lock().unwrap().clone());
        let candidates = discovered
            .as_ref()
            .map(|route| &route.candidates)
            .or(fallback.as_ref())
            .unwrap_or(&self.candidates);
        self.endpoint
            .lock()
            .unwrap()
            .claim_relay_qad(relay_qad_ports(&candidates.relay_urls, config))
    }
}

fn relay_qad_ports<T: AsRef<str> + Clone>(
    allowed: &[T],
    config: RelayQadConfig,
) -> Vec<(T, NonZeroU16)> {
    if config.ports.len() > MAX_RELAY_URLS {
        return Vec::new();
    }
    allowed
        .iter()
        .filter_map(|relay| {
            let mut matches = config
                .ports
                .iter()
                .filter(|hint| hint.relay_url == relay.as_ref());
            let hint = matches.next()?;
            if matches.next().is_some() {
                return None;
            }
            let port = NonZeroU16::new(u16::try_from(hint.udp_port).ok()?)?;
            Some((relay.clone(), port))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_protocol::v1::RelayQadPort;

    #[test]
    fn qad_hints_cannot_add_destinations_or_use_ambiguous_or_invalid_ports() {
        let port = |relay_url: &str, udp_port| RelayQadPort {
            relay_url: relay_url.into(),
            udp_port,
        };
        let allowed = ["https://one.test/", "https://two.test/"];
        let config = RelayQadConfig {
            ports: vec![
                port(allowed[0], 443),
                port(allowed[1], 7842),
                port(allowed[1], 0),
                port("https://untrusted.test/", 7842),
            ],
        };
        assert_eq!(
            relay_qad_ports(&allowed, config),
            vec![(allowed[0], std::num::NonZeroU16::new(443).unwrap())]
        );
        assert!(
            relay_qad_ports(
                &allowed,
                RelayQadConfig {
                    ports: vec![port(allowed[0], 65536)]
                },
            )
            .is_empty()
        );
    }
}
