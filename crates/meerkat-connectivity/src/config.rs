use crate::{EndpointId, Error, Result};
use std::{collections::BTreeMap, net::SocketAddr, num::NonZeroU16};
use url::Url;

/// Default UDP port for a Host initialized by this build. Debug and release
/// builds can listen on the same computer with their respective default settings.
pub const fn default_host_udp_port() -> u16 {
    if cfg!(debug_assertions) { 47616 } else { 47615 }
}

#[derive(Debug, Clone)]
pub struct ConnectivityConfig {
    pub relay_trust: crate::trust::RelayTrust,
    pub bind_addr: SocketAddr,
    /// Explicit host:port or IP:port. Re-resolved periodically with system DNS only.
    pub advertised_addrs: Vec<String>,
    pub relay_urls: Vec<Url>,
    /// Explicit QAD UDP ports for matching relay URLs on a Host endpoint.
    /// Client endpoints use authenticated leases instead.
    pub relay_qad_ports: BTreeMap<Url, NonZeroU16>,
    pub automatic_port_mapping: bool,
    /// Only explicit private-CA relay fixtures; unavailable in production builds.
    #[cfg(feature = "test-support")]
    pub test_relay_ca_der: Option<Vec<u8>>,
}
impl Default for ConnectivityConfig {
    fn default() -> Self {
        Self {
            relay_trust: Default::default(),
            bind_addr: "0.0.0.0:0".parse().expect("literal"),
            advertised_addrs: vec![],
            relay_urls: vec![],
            relay_qad_ports: BTreeMap::new(),
            automatic_port_mapping: false,
            #[cfg(feature = "test-support")]
            test_relay_ca_der: None,
        }
    }
}
#[derive(Debug, Clone)]
pub struct PeerAddress {
    pub endpoint_id: EndpointId,
    pub relay_urls: Vec<Url>,
    pub direct_addrs: Vec<SocketAddr>,
}

pub(crate) fn validate_relay(url: &Url) -> Result<()> {
    if url.scheme() != "https"
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(Error::Configuration(
            "relay must be HTTPS without credentials/query/fragment",
        ));
    }
    Ok(())
}

/// Explicit fixture destinations only; DNS must not expand the private trust scope.
#[cfg(feature = "test-support")]
pub(crate) fn private_test_relay(url: &Url) -> bool {
    matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
        || matches!(url.host(), Some(url::Host::Ipv4(ip)) if ip.is_private())
}
