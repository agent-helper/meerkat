use crate::{
    ConnectivityConfig, EndpointId, Error, PeerAddress, PeerConnection, Result, SecretKey,
    config::validate_relay, transport,
};
use futures_util::StreamExt;
use iroh::{
    EndpointAddr, RelayConfig, RelayMap, RelayMode,
    endpoint::{BindOpts, PortmapperConfig, presets::Minimal},
};
use iroh_dns::dns::DnsResolver;
use iroh_relay::RelayQuicConfig;
use std::{
    collections::{BTreeMap, BTreeSet},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    num::NonZeroU16,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::sync::Notify;
use url::Url;

const MAX_CLIENT_RELAYS: usize = 32;
const DIAL_BUDGET: Duration =
    Duration::from_secs(meerkat_protocol::connectivity::DIAL_TIMEOUT_SECS);
pub(crate) struct EndpointInner {
    pub(crate) relay_trust: crate::trust::RelayTrust,
    pub(crate) raw: iroh::Endpoint,
    pub(crate) primary_ipv6: bool,
    pub(crate) refresh: Option<tokio::task::JoinHandle<()>>,
    pub(crate) client_relays: Option<Arc<ClientRelays>>,
    pub(crate) relay_updates: Option<tokio::task::JoinHandle<()>>,
    #[cfg(feature = "test-support")]
    pub(crate) private_relay_ca: bool,
}
impl EndpointInner {
    pub(crate) fn id(&self) -> EndpointId {
        self.raw.id()
    }
}
impl Drop for EndpointInner {
    fn drop(&mut self) {
        // Abort background tasks before dropping their captured endpoint clones.
        if let Some(task) = &self.refresh {
            task.abort();
        }
        if let Some(task) = &self.relay_updates {
            task.abort();
        }
    }
}

pub(crate) struct ClientRelays {
    // Includes reserved insertions whose actor notification may still be pending.
    // Also serializes Iroh upserts with the QAD reconciler.
    reserved: tokio::sync::Mutex<BTreeSet<Url>>,
    leased: Mutex<BTreeMap<Url, usize>>,
    map: RelayMap,
    claims: Mutex<BTreeMap<Url, BTreeMap<NonZeroU16, usize>>>,
    changed: Notify,
}

impl ClientRelays {
    fn check_capacity(&self, reserved: &BTreeSet<Url>, urls: &[Url]) -> Result<()> {
        let leased = self.leased.lock().expect("relay leases lock poisoned");
        let installed: Vec<Url> = self
            .map
            .urls::<Vec<_>>()
            .into_iter()
            .map(Into::into)
            .collect();
        let registered: BTreeSet<_> = reserved
            .iter()
            .chain(leased.keys())
            .chain(urls)
            .chain(&installed)
            .collect();
        if registered.len() > MAX_CLIENT_RELAYS {
            return Err(Error::Configuration(
                "client endpoint supports at most 32 explicit relays; close connections before replacing them",
            ));
        }
        Ok(())
    }

    fn config_for(&self, url: &Url) -> Arc<RelayConfig> {
        let relay = iroh::RelayUrl::from(url.clone());
        self.map
            .get(&relay)
            .unwrap_or_else(|| Arc::new(RelayConfig::new(relay, None)))
    }

    async fn update_ports(&self, raw: &iroh::Endpoint) {
        loop {
            self.changed.notified().await;
            let reserved = self.reserved.lock().await;
            for config in self.map.relays::<Vec<_>>() {
                let keep = reserved.contains(&*config.url)
                    || self
                        .leased
                        .lock()
                        .expect("relay leases lock poisoned")
                        .contains_key(&*config.url);
                if !keep {
                    raw.remove_relay(&config.url).await;
                    continue;
                }
                // Claim and release never wait for Iroh. A change during an
                // upsert leaves a permit for another pass.
                let port = self
                    .claims
                    .lock()
                    .expect("relay claims lock poisoned")
                    .get(&*config.url)
                    .filter(|ports| ports.len() == 1)
                    .and_then(|ports| ports.keys().next())
                    .map(|port| port.get());
                if config.quic.as_ref().map(|quic| quic.port) == port {
                    continue;
                }
                let mut config = (*config).clone();
                config.quic = port.map(RelayQuicConfig::new);
                raw.insert_relay(config.url.clone(), Arc::new(config)).await;
            }
        }
    }
}

pub(crate) struct RelayRouteLease {
    relays: Weak<ClientRelays>,
    urls: Vec<Url>,
}

impl Drop for RelayRouteLease {
    fn drop(&mut self) {
        if let Some(relays) = self.relays.upgrade() {
            let mut leased = relays.leased.lock().expect("relay leases lock poisoned");
            for url in &self.urls {
                let count = leased.get_mut(url).expect("leased relay exists");
                *count -= 1;
                if *count == 0 {
                    leased.remove(url);
                }
            }
            relays.changed.notify_one();
        }
    }
}

/// Owns one authenticated connection's claims on the client endpoint.
/// Dropping it removes only those claims, even if a new connection already claimed a port.
pub struct RelayQadLease {
    relays: Weak<ClientRelays>,
    ports: Vec<(Url, NonZeroU16)>,
}

impl Drop for RelayQadLease {
    fn drop(&mut self) {
        if let Some(relays) = self.relays.upgrade() {
            let mut claims = relays.claims.lock().expect("relay claims lock poisoned");
            for (url, port) in &self.ports {
                let ports = claims.get_mut(url).expect("leased URL exists");
                let count = ports.get_mut(port).expect("leased port exists");
                *count -= 1;
                if *count == 0 {
                    ports.remove(port);
                }
                if ports.is_empty() {
                    claims.remove(url);
                }
            }
            relays.changed.notify_one();
        }
    }
}

#[derive(Clone)]
pub struct Endpoint {
    pub(crate) inner: Arc<EndpointInner>,
}
impl Endpoint {
    pub fn relay_trust(&self) -> &crate::trust::RelayTrust {
        &self.inner.relay_trust
    }
    pub async fn bind(config: ConnectivityConfig, secret: SecretKey) -> Result<Self> {
        tokio::time::timeout(DIAL_BUDGET, Self::bind_inner(config, secret, false))
            .await
            .map_err(|_| Error::Timeout)?
    }
    /// A client keeps an initially empty explicit relay transport, allowing later paired
    /// Hosts to add private relays without rebinding the shared endpoint identity.
    pub async fn bind_client(config: ConnectivityConfig, secret: SecretKey) -> Result<Self> {
        tokio::time::timeout(DIAL_BUDGET, Self::bind_inner(config, secret, true))
            .await
            .map_err(|_| Error::Timeout)?
    }
    pub async fn add_relay_urls(&self, urls: &[url::Url]) -> Result<()> {
        self.add_relay_urls_with(urls, |config| async move {
            self.inner
                .raw
                .insert_relay(config.url.clone(), config)
                .await;
        })
        .await
    }

    /// Applies authenticated hints only to relay URLs already registered on this client.
    /// Probes and relay updates run independently of the connection using this lease.
    pub fn claim_relay_qad(&self, ports: Vec<(Url, NonZeroU16)>) -> Option<RelayQadLease> {
        let relays = self.inner.client_relays.as_ref()?;
        let mut seen = BTreeSet::new();
        let mut duplicates = BTreeSet::new();
        for (url, _) in &ports {
            if !seen.insert(url.clone()) {
                duplicates.insert(url.clone());
            }
        }
        let ports: Vec<_> = ports
            .into_iter()
            .filter(|(url, _)| {
                !duplicates.contains(url) && relays.map.contains(&url.clone().into())
            })
            .collect();
        if ports.is_empty() {
            return None;
        }
        let mut claims = relays.claims.lock().expect("relay claims lock poisoned");
        for (url, port) in &ports {
            *claims
                .entry(url.clone())
                .or_default()
                .entry(*port)
                .or_default() += 1;
        }
        relays.changed.notify_one();
        Some(RelayQadLease {
            relays: Arc::downgrade(relays),
            ports,
        })
    }

    async fn add_relay_urls_with<F, Fut>(&self, urls: &[url::Url], insert: F) -> Result<()>
    where
        F: Fn(Arc<RelayConfig>) -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        self.validate_client_relays(urls)?;
        let relays = self.client_relays()?;
        let mut active = relays.reserved.lock().await;
        let union: BTreeSet<_> = active.iter().chain(urls.iter()).cloned().collect();
        relays.check_capacity(&union, &[])?;
        *active = union;
        for url in urls {
            insert(relays.config_for(url)).await;
        }
        Ok(())
    }

    fn validate_client_relays(&self, urls: &[Url]) -> Result<()> {
        if urls.len() > crate::candidates::MAX_RELAY_URLS {
            return Err(Error::Configuration("too many relay URLs"));
        }
        for url in urls {
            validate_relay(url)?;
            #[cfg(feature = "test-support")]
            if self.inner.private_relay_ca && !crate::config::private_test_relay(url) {
                return Err(Error::Configuration(
                    "private test CA requires explicit loopback or RFC1918 IPv4 relays",
                ));
            }
            if url.path() != "/" || url.as_str().len() > 512 || url.port() == Some(0) {
                return Err(Error::Configuration("invalid relay URL"));
            }
        }
        Ok(())
    }

    fn client_relays(&self) -> Result<&Arc<ClientRelays>> {
        self.inner
            .client_relays
            .as_ref()
            .ok_or(Error::Configuration(
                "dynamic relays require a client endpoint",
            ))
    }

    /// A discovered route belongs to this dial and its resulting connection.
    pub async fn connect_discovered(
        &self,
        candidates: &crate::candidates::PeerCandidates,
        cancel: &crate::CancellationToken,
    ) -> Result<PeerConnection> {
        self.validate_client_relays(&candidates.relay_urls)?;
        let relays = self.client_relays()?;
        let lease = {
            let reserved = relays.reserved.lock().await;
            relays.check_capacity(&reserved, &candidates.relay_urls)?;
            let urls = candidates.relay_urls.clone();
            {
                let mut leased = relays.leased.lock().expect("relay leases lock poisoned");
                for url in &urls {
                    *leased.entry(url.clone()).or_default() += 1;
                }
            }
            let lease = RelayRouteLease {
                relays: Arc::downgrade(relays),
                urls,
            };
            for url in &lease.urls {
                let config = relays.config_for(url);
                self.inner
                    .raw
                    .insert_relay(config.url.clone(), config)
                    .await;
            }
            lease
        };
        let mut connection = self.connect_candidates(candidates, cancel).await?;
        connection.retain_relay_route(lease);
        Ok(connection)
    }
    async fn bind_inner(
        config: ConnectivityConfig,
        secret: SecretKey,
        client: bool,
    ) -> Result<Self> {
        if client && config.relay_urls.iter().collect::<BTreeSet<_>>().len() > MAX_CLIENT_RELAYS {
            return Err(Error::Configuration("too many client relay URLs"));
        }
        for relay in &config.relay_urls {
            validate_relay(relay)?;
        }
        let dns = DnsResolver::builder()
            .with_system_defaults()
            .disable_fallback()
            .build();
        let advertised = resolve_advertised(&dns, &config.advertised_addrs).await?;
        let map: RelayMap = config
            .relay_urls
            .iter()
            .map(|url| {
                let quic = if client {
                    None
                } else {
                    config
                        .relay_qad_ports
                        .get(url)
                        .map(|port| RelayQuicConfig::new(port.get()))
                };
                RelayConfig::new(url.clone().into(), quic)
            })
            .collect();
        let mut builder = iroh::Endpoint::builder(Minimal)
            .transport_config(
                iroh::endpoint::QuicTransportConfig::builder()
                    .max_concurrent_bidi_streams(64u32.into())
                    .max_concurrent_uni_streams(0u32.into())
                    .stream_receive_window((1024 * 1024u32).into())
                    .receive_window((8 * 1024 * 1024u32).into())
                    .send_window(8 * 1024 * 1024)
                    .build(),
            )
            .secret_key(secret)
            .alpns(vec![meerkat_protocol::connectivity::ALPN.to_vec()])
            .clear_address_lookup()
            .dns_resolver(dns.clone())
            .relay_mode(if config.relay_urls.is_empty() && !client {
                RelayMode::Disabled
            } else {
                RelayMode::Custom(map.clone())
            })
            .portmapper_config(if config.automatic_port_mapping {
                PortmapperConfig::default()
            } else {
                PortmapperConfig::Disabled
            })
            .clear_ip_transports()
            .bind_addr(config.bind_addr)
            .map_err(transport)?;
        if let Some(companion) = companion_bind_addr(config.bind_addr) {
            builder = builder
                .bind_addr_with_opts(companion, BindOpts::default().set_is_required(false))
                .map_err(transport)?;
        }
        #[cfg(feature = "test-support")]
        let private_relay_ca = config.test_relay_ca_der.is_some();
        #[cfg(feature = "test-support")]
        if let Some(der) = config.test_relay_ca_der {
            if der.is_empty()
                || der.len() > 64 * 1024
                || (config.relay_urls.is_empty() && !client)
                || config
                    .relay_urls
                    .iter()
                    .any(|u| !crate::config::private_test_relay(u))
            {
                return Err(Error::Configuration(
                    "private test CA requires explicit loopback or RFC1918 IPv4 relays",
                ));
            }
            builder = crate::test_support::private_relay_ca(builder, der.into());
        }
        for addr in &advertised {
            builder = builder.external_addr(*addr);
        }
        let builder = config.relay_trust.apply(builder).map_err(transport)?;
        let raw = builder.bind().await.map_err(transport)?;
        let client_relays = client.then(|| {
            Arc::new(ClientRelays {
                reserved: tokio::sync::Mutex::new(config.relay_urls.iter().cloned().collect()),
                leased: Mutex::default(),
                map,
                claims: Mutex::default(),
                changed: Notify::new(),
            })
        });
        let relay_updates = client_relays.as_ref().map(|relays| {
            let relays = relays.clone();
            let raw = raw.clone();
            tokio::spawn(async move { relays.update_ports(&raw).await })
        });
        let refresh = if config
            .advertised_addrs
            .iter()
            .any(|s| s.parse::<SocketAddr>().is_err())
        {
            let endpoint = raw.clone();
            Some(tokio::spawn(async move {
                let mut previous = advertised;
                loop {
                    // Resolver cache respects DNS TTL. Refresh samples at most every
                    // 30s; expiry does not require UI polling or endpoint replacement.
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    let next = refresh_advertised(&dns, &config.advertised_addrs).await;
                    for old in previous.difference(&next) {
                        endpoint.remove_external_addr(old).await;
                    }
                    for new in next.difference(&previous) {
                        endpoint.add_external_addr(*new).await;
                    }
                    previous = next;
                }
            }))
        } else {
            None
        };
        Ok(Self {
            inner: Arc::new(EndpointInner {
                relay_trust: config.relay_trust,
                raw,
                primary_ipv6: config.bind_addr.is_ipv6(),
                refresh,
                client_relays,
                relay_updates,
                #[cfg(feature = "test-support")]
                private_relay_ca,
            }),
        })
    }
    /// Closes the shared endpoint and waits for QUIC connections to drain.
    pub async fn close(&self) {
        self.inner.raw.close().await;
    }
    pub fn id(&self) -> EndpointId {
        self.inner.raw.id()
    }
    pub fn bound_addr(&self) -> SocketAddr {
        let sockets = self.inner.raw.bound_sockets();
        sockets
            .iter()
            .copied()
            .find(|addr| addr.is_ipv6() == self.inner.primary_ipv6)
            .unwrap_or(sockets[0])
    }
    pub fn bound_addrs(&self) -> Vec<SocketAddr> {
        let mut sockets = self.inner.raw.bound_sockets();
        sockets.sort_by_key(|addr| addr.is_ipv6() != self.inner.primary_ipv6);
        sockets
    }
    pub fn address(&self) -> PeerAddress {
        let addr = self.inner.raw.addr();
        PeerAddress {
            endpoint_id: addr.id,
            relay_urls: addr.relay_urls().map(|u| u.clone().into()).collect(),
            direct_addrs: addr.ip_addrs().copied().collect(),
        }
    }
    pub async fn connect(&self, peer: PeerAddress) -> Result<PeerConnection> {
        self.connect_until(peer, tokio::time::Instant::now() + DIAL_BUDGET)
            .await
    }
    /// Resolves fresh hints and dials the pinned EndpointId within one 20s budget.
    /// Cancellation drops both DNS and QUIC futures; no result escapes into an old generation.
    pub async fn connect_candidates(
        &self,
        candidates: &crate::candidates::PeerCandidates,
        cancel: &crate::CancellationToken,
    ) -> Result<PeerConnection> {
        let deadline = tokio::time::Instant::now() + crate::candidates::DIAL_BUDGET;
        let peer = crate::candidates::resolve_candidates(candidates, deadline, cancel).await?;
        crate::candidates::within_deadline(deadline, cancel, self.connect_until(peer, deadline))
            .await
    }
    async fn connect_until(
        &self,
        peer: PeerAddress,
        deadline: tokio::time::Instant,
    ) -> Result<PeerConnection> {
        if peer.relay_urls.is_empty() && peer.direct_addrs.is_empty() {
            return Err(Error::NoRoute);
        }
        let mut address = EndpointAddr::new(peer.endpoint_id);
        for url in peer.relay_urls {
            validate_relay(&url)?;
            address = address.with_relay_url(url.into());
        }
        for addr in peer.direct_addrs {
            address = address.with_ip_addr(addr);
        }
        let connection = tokio::time::timeout_at(
            deadline,
            self.inner
                .raw
                .connect(address, meerkat_protocol::connectivity::ALPN),
        )
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(transport)?;
        Ok(PeerConnection::new(connection, self.inner.clone()))
    }
    pub async fn accept(&self) -> Result<PeerConnection> {
        let incoming = self.inner.raw.accept().await.ok_or(Error::Closed)?;
        let connection = tokio::time::timeout(DIAL_BUDGET, incoming)
            .await
            .map_err(|_| Error::Timeout)?
            .map_err(transport)?;
        Ok(PeerConnection::new(connection, self.inner.clone()))
    }
}
/// Unspecified wildcard binds add an optional companion socket for the other
/// address family so native peers can holepunch and connect over public IPv6
/// alongside IPv4. Loopback and single-interface binds remain strictly single-socket.
fn companion_bind_addr(primary: SocketAddr) -> Option<SocketAddr> {
    match primary {
        SocketAddr::V4(v4) if v4.ip().is_unspecified() => Some(SocketAddr::new(
            IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            v4.port(),
        )),
        SocketAddr::V6(v6) if v6.ip().is_unspecified() => Some(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            v6.port(),
        )),
        _ => None,
    }
}

async fn resolve_advertised(
    dns: &DnsResolver,
    addresses: &[String],
) -> Result<BTreeSet<SocketAddr>> {
    let mut out = BTreeSet::new();
    for address in addresses {
        if let Ok(addr) = address.parse::<SocketAddr>() {
            out.insert(addr);
            continue;
        }
        let url = Url::parse(&format!("udp://{address}"))
            .map_err(|_| Error::Configuration("invalid advertised host:port"))?;
        let port = url.port().ok_or(Error::Configuration(
            "advertised address needs explicit port",
        ))?;
        if !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || !matches!(url.path(), "" | "/")
        {
            return Err(Error::Configuration("invalid advertised host:port"));
        }
        let mut ips = std::pin::pin!(dns.resolve_host_all(&url, DIAL_BUDGET));
        while let Some(ip) = ips.next().await {
            out.insert(SocketAddr::new(ip.map_err(transport)?, port));
        }
    }
    Ok(out)
}

async fn refresh_advertised(dns: &DnsResolver, addresses: &[String]) -> BTreeSet<SocketAddr> {
    // Resolve each configured entry independently and concurrently. A failing
    // hostname can withdraw only its own expired candidates, never fixed IPs.
    futures_util::future::join_all(addresses.iter().map(|address| async move {
        tokio::time::timeout(
            DIAL_BUDGET,
            resolve_advertised(dns, std::slice::from_ref(address)),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default()
    }))
    .await
    .into_iter()
    .flatten()
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn discovered_relay_lives_only_as_long_as_the_connection() {
        let config = ConnectivityConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        };
        let host = Endpoint::bind(config.clone(), SecretKey::generate())
            .await
            .unwrap();
        let client = Endpoint::bind_client(config, SecretKey::generate())
            .await
            .unwrap();
        let route: Url = "https://127.0.0.1:9/".parse().unwrap();
        let candidates = crate::candidates::PeerCandidates {
            endpoint_id: host.id(),
            addresses: vec![
                crate::candidates::DirectAddress::parse_authority(&host.bound_addr().to_string())
                    .unwrap(),
            ],
            relay_urls: vec![route.clone()],
        };
        let cancel = crate::CancellationToken::new();
        let (connection, incoming) = tokio::join!(
            client.connect_discovered(&candidates, &cancel),
            host.accept(),
        );
        let connection = connection.unwrap();
        let incoming = incoming.unwrap();
        let relays = client.client_relays().unwrap();
        let url = route.into();
        assert!(relays.map.contains(&url));
        drop(connection);
        tokio::time::timeout(Duration::from_secs(2), async {
            while relays.map.contains(&url) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        drop(incoming);
    }

    #[tokio::test]
    async fn explicit_relays_skip_qad_by_default_at_bind_and_after_insertion() {
        let relay: Url = "https://127.0.0.1:9/".parse().unwrap();
        let host = Endpoint::bind(
            ConnectivityConfig {
                bind_addr: "127.0.0.1:0".parse().unwrap(),
                relay_urls: vec![relay.clone()],
                ..Default::default()
            },
            SecretKey::from_bytes(&[107; 32]),
        )
        .await
        .unwrap();
        let client = Endpoint::bind_client(
            ConnectivityConfig {
                bind_addr: "127.0.0.1:0".parse().unwrap(),
                ..Default::default()
            },
            SecretKey::from_bytes(&[108; 32]),
        )
        .await
        .unwrap();
        client
            .add_relay_urls(std::slice::from_ref(&relay))
            .await
            .unwrap();

        for (name, endpoint) in [("host", host), ("client", client)] {
            let installed = endpoint
                .inner
                .raw
                .remove_relay(&relay.clone().into())
                .await
                .unwrap();
            assert_eq!(
                installed.quic.as_ref().map(|config| config.port),
                None,
                "{name}"
            );
        }
    }

    #[tokio::test]
    async fn client_qad_leases_merge_conflict_and_release_independently() {
        let relay: Url = "https://127.0.0.1:9/".parse().unwrap();
        let other: Url = "https://127.0.0.1:10/".parse().unwrap();
        let client = Endpoint::bind_client(
            ConnectivityConfig {
                bind_addr: "127.0.0.1:0".parse().unwrap(),
                ..Default::default()
            },
            SecretKey::generate(),
        )
        .await
        .unwrap();
        let claims = client.inner.client_relays.as_ref().unwrap();
        let port = NonZeroU16::new(18442).unwrap();
        let changed_port = NonZeroU16::new(28442).unwrap();
        let relay_id = relay.clone().into();
        let applied = |expected| {
            let relay_id = &relay_id;
            async move {
                tokio::time::timeout(Duration::from_secs(2), async {
                    loop {
                        let config = claims.map.get(relay_id).unwrap();
                        if config.quic.as_ref().map(|q| q.port) == expected {
                            break;
                        }
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .expect("Iroh relay map did not reach the claimed port");
            }
        };
        let add = || client.add_relay_urls(std::slice::from_ref(&relay));
        assert!(
            client
                .claim_relay_qad(vec![(relay.clone(), port)])
                .is_none()
        );
        add().await.unwrap();
        assert!(
            client
                .claim_relay_qad(vec![
                    (other, port),
                    (relay.clone(), port),
                    (relay.clone(), changed_port),
                ])
                .is_none()
        );
        let old = client.claim_relay_qad(vec![(relay.clone(), port)]).unwrap();
        let replacement = client.claim_relay_qad(vec![(relay.clone(), port)]).unwrap();
        applied(Some(port.get())).await;

        // Cancel an upsert while the original lease is replaced. The upsert
        // sees the active port and its cancellation cannot cancel reconciliation.
        let mut adding = Box::pin(client.add_relay_urls_with(
            std::slice::from_ref(&relay),
            |config| {
                assert_eq!(config.quic.as_ref().unwrap().port, port.get());
                std::future::pending()
            },
        ));
        assert!(futures_util::poll!(adding.as_mut()).is_pending());
        drop(old);
        drop(adding);
        add().await.unwrap();
        assert_eq!(
            claims
                .map
                .get(&relay_id)
                .unwrap()
                .quic
                .as_ref()
                .unwrap()
                .port,
            port.get()
        );

        let conflict = client
            .claim_relay_qad(vec![(relay.clone(), changed_port)])
            .unwrap();
        applied(None).await;
        drop(replacement);
        applied(Some(changed_port.get())).await;
        drop(conflict);
        applied(None).await;
    }

    /// The injected transport matches pinned iroh's ordering: mutate the map, then
    /// await an actor notification. A full bounded channel makes cancellation exact.
    #[tokio::test]
    async fn cancelled_backpressured_relay_insertions_keep_quota_and_retry_unfinished_urls() {
        let endpoint = Endpoint::bind_client(
            ConnectivityConfig {
                bind_addr: "127.0.0.1:0".parse().unwrap(),
                ..Default::default()
            },
            SecretKey::from_bytes(&[106; 32]),
        )
        .await
        .unwrap();
        let retained = endpoint.clone();
        let installed = Arc::new(std::sync::Mutex::new(BTreeSet::new()));
        let (notify, mut receiver) = tokio::sync::mpsc::channel(1);
        notify.send(()).await.unwrap();
        let patches: Vec<Vec<Url>> = (0..8)
            .map(|patch| {
                (0..4)
                    .map(|index| {
                        format!("https://127.0.0.1:{}/", 11000 + patch * 4 + index)
                            .parse()
                            .unwrap()
                    })
                    .collect()
            })
            .collect();
        for (index, patch) in patches.iter().enumerate() {
            let insert = |config: Arc<RelayConfig>| {
                installed.lock().unwrap().insert(config.url.to_string());
                let notify = notify.clone();
                async move {
                    notify.send(()).await.unwrap();
                }
            };
            let mut adding = Box::pin(endpoint.add_relay_urls_with(patch, insert));
            assert!(futures_util::poll!(adding.as_mut()).is_pending());
            drop(adding);
            assert_eq!(installed.lock().unwrap().len(), index + 1);
            assert_eq!(
                retained
                    .inner
                    .client_relays
                    .as_ref()
                    .unwrap()
                    .reserved
                    .lock()
                    .await
                    .len(),
                (index + 1) * 4,
                "all requested URLs must remain charged when insertion is cancelled"
            );
        }
        drop(endpoint);
        let before = installed.lock().unwrap().clone();
        let over_limit = [
            patches[0][0].clone(),
            "https://127.0.0.1:12000/".parse().unwrap(),
        ];
        let rejected_insertions = std::cell::Cell::new(0);
        let rejected = retained
            .add_relay_urls_with(&over_limit, |config| {
                rejected_insertions.set(rejected_insertions.get() + 1);
                installed.lock().unwrap().insert(config.url.to_string());
                std::future::ready(())
            })
            .await;
        assert!(matches!(rejected, Err(Error::Configuration(_))));
        assert_eq!(
            rejected_insertions.get(),
            0,
            "reject the complete patch before any transport insertion"
        );
        assert_eq!(
            *installed.lock().unwrap(),
            before,
            "over-limit patch must not partially mutate transport"
        );
        // Free the deliberately full actor slot, then drain notifications while retrying.
        assert_eq!(receiver.try_recv(), Ok(()));
        for patch in &patches {
            let retry = retained.add_relay_urls_with(patch, |config| {
                installed.lock().unwrap().insert(config.url.to_string());
                let notify = notify.clone();
                async move {
                    notify.send(()).await.unwrap();
                }
            });
            let drain = async {
                for _ in 0..4 {
                    receiver.recv().await.unwrap();
                }
            };
            let (retried, ()) =
                tokio::time::timeout(Duration::from_secs(3), async { tokio::join!(retry, drain) })
                    .await
                    .expect("retry must install every reserved URL and notify the actor");
            retried.unwrap();
        }
        assert_eq!(installed.lock().unwrap().len(), MAX_CLIENT_RELAYS);
        assert_eq!(
            retained
                .inner
                .client_relays
                .as_ref()
                .unwrap()
                .reserved
                .lock()
                .await
                .len(),
            MAX_CLIENT_RELAYS
        );
        for patch in &patches {
            for url in patch {
                assert!(installed.lock().unwrap().contains(url.as_str()));
            }
        }
    }

    #[tokio::test]
    async fn explicit_port_443_is_not_lost_by_url_normalization() {
        let dns = DnsResolver::builder().disable_fallback().build();
        let error = resolve_advertised(&dns, &["host.invalid:443".into()])
            .await
            .unwrap_err();
        assert!(
            matches!(error, Error::Transport(_)),
            "valid host:443 must reach DNS, got {error}"
        );
    }
    #[tokio::test]
    async fn failed_hostname_does_not_withdraw_fixed_external_address() {
        let dns = DnsResolver::builder().disable_fallback().build();
        let fixed: SocketAddr = "127.0.0.1:4444".parse().unwrap();
        let addresses = vec![fixed.to_string(), "host.invalid:443".into()];
        let result = refresh_advertised(&dns, &addresses).await;
        assert_eq!(result, BTreeSet::from([fixed]));
    }

    #[test]
    fn companion_bind_only_applies_to_unspecified_wildcards() {
        assert_eq!(
            companion_bind_addr("0.0.0.0:47615".parse().unwrap()),
            Some("[::]:47615".parse().unwrap())
        );
        assert_eq!(
            companion_bind_addr("0.0.0.0:0".parse().unwrap()),
            Some("[::]:0".parse().unwrap())
        );
        assert_eq!(
            companion_bind_addr("[::]:47615".parse().unwrap()),
            Some("0.0.0.0:47615".parse().unwrap())
        );
        for explicit in ["127.0.0.1:0", "[::1]:0", "192.168.1.10:47615"] {
            assert_eq!(companion_bind_addr(explicit.parse().unwrap()), None);
        }
    }

    #[tokio::test]
    async fn wildcard_bind_enables_dual_stack_while_loopback_stays_single_socket() {
        let loopback = Endpoint::bind(
            ConnectivityConfig {
                bind_addr: "127.0.0.1:0".parse().unwrap(),
                ..Default::default()
            },
            SecretKey::generate(),
        )
        .await
        .unwrap();
        assert_eq!(loopback.bound_addrs(), vec![loopback.bound_addr()]);
        assert!(loopback.bound_addr().is_ipv4());

        let host = Endpoint::bind(ConnectivityConfig::default(), SecretKey::generate())
            .await
            .unwrap();
        assert!(host.bound_addr().is_ipv4());
        let addrs = host.bound_addrs();
        assert_eq!(addrs[0], host.bound_addr());
        if let Some(v6_port) = addrs
            .iter()
            .find(|addr| addr.is_ipv6())
            .map(SocketAddr::port)
        {
            let client =
                Endpoint::bind_client(ConnectivityConfig::default(), SecretKey::generate())
                    .await
                    .unwrap();
            assert!(client.bound_addr().is_ipv4());
            assert!(client.bound_addrs().iter().any(SocketAddr::is_ipv6));
            let v6_peer = PeerAddress {
                endpoint_id: host.id(),
                relay_urls: vec![],
                direct_addrs: vec![SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), v6_port)],
            };
            let (outgoing, incoming) = tokio::join!(client.connect(v6_peer), host.accept());
            let outgoing = outgoing.unwrap();
            let incoming = incoming.unwrap();
            assert_eq!(outgoing.path(), crate::PathState::Direct);
            assert!(matches!(
                outgoing.selected_path(),
                crate::SelectedPath::Direct(addr) if addr.is_ipv6()
            ));
            outgoing.close(b"done");
            drop(incoming);
        }
    }
}

#[cfg(test)]
#[path = "relay_tests.rs"]
mod relay_tests;
