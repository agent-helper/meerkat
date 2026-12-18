//! Test-only TLS and relay-only fixture; production never disables verification.
use crate::{Endpoint, SecretKey, endpoint::EndpointInner};
use iroh::{
    RelayConfig, RelayMap, RelayMode,
    endpoint::{PortmapperConfig, presets::Minimal},
};
use iroh_dns::dns::DnsResolver;
use iroh_relay::server::{
    CertConfig, RelayConfig as ServerRelayConfig, Server, ServerConfig, TlsConfig,
};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use std::{net::SocketAddr, sync::Arc};
use url::Url;

fn relay_identity() -> (rustls::ServerConfig, CertificateDer<'static>) {
    let rcgen::CertifiedKey { cert, signing_key } =
        rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()]).unwrap();
    let cert = cert.der().clone();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.clone()],
            PrivatePkcs8KeyDer::from(signing_key.serialize_der()).into(),
        )
        .unwrap();
    (tls, cert)
}

async fn relay_at(tls: rustls::ServerConfig, address: SocketAddr) -> Server {
    let mut relay = ServerRelayConfig::new("127.0.0.1:0".parse::<SocketAddr>().unwrap());
    relay.tls = Some(TlsConfig::new(
        address,
        CertConfig::Manual { server_config: tls },
    ));
    let mut config = ServerConfig::default();
    config.relay = Some(relay);
    Server::spawn(config).await.unwrap()
}

pub async fn relay() -> (Server, CertificateDer<'static>) {
    let (tls, cert) = relay_identity();
    (relay_at(tls, "127.0.0.1:0".parse().unwrap()).await, cert)
}
pub(crate) fn private_relay_ca(
    builder: iroh::endpoint::Builder,
    cert: CertificateDer<'static>,
) -> iroh::endpoint::Builder {
    builder.ca_tls_config(iroh_relay::tls::CaTlsConfig::custom_roots(vec![cert]))
}
fn fixture_builder(url: Url, cert: CertificateDer<'static>, key: u8) -> iroh::endpoint::Builder {
    // The fixture installs only its ephemeral CA and disables IP transport to
    // deterministically test core connect/accept/path/streams through relay.
    let map: RelayMap = [RelayConfig::new(url.into(), None)].into_iter().collect();
    private_relay_ca(
        iroh::Endpoint::builder(Minimal)
            .secret_key(SecretKey::from_bytes(&[key; 32]))
            .alpns(vec![meerkat_protocol::connectivity::ALPN.to_vec()])
            .clear_address_lookup()
            .dns_resolver(
                DnsResolver::builder()
                    .with_system_defaults()
                    .disable_fallback()
                    .build(),
            )
            .portmapper_config(PortmapperConfig::Disabled)
            .relay_mode(RelayMode::Custom(map))
            .clear_ip_transports(),
        cert,
    )
}

pub async fn relay_endpoint(url: Url, cert: CertificateDer<'static>, key: u8) -> Endpoint {
    let raw = fixture_builder(url, cert, key).bind().await.unwrap();
    raw.online().await;
    Endpoint {
        inner: Arc::new(EndpointInner {
            relay_trust: Default::default(),
            raw,
            primary_ipv6: false,
            refresh: None,
            client_relays: None,
            relay_updates: None,
            private_relay_ca: true,
        }),
    }
}

/// Bounded infrastructure admission oracle; never carries a Host invitation.
/// Only an explicit HTTPS private fixture and its CA are accepted. HTTP 403 is
/// infrastructure denial; TLS/transport failures remain errors, never a denial PASS.
pub async fn relay_admission_status(
    url: Url,
    der: Vec<u8>,
    secret: SecretKey,
) -> crate::Result<&'static str> {
    crate::config::validate_relay(&url)?;
    if !crate::config::private_test_relay(&url)
        || url.path() != "/"
        || der.is_empty()
        || der.len() > 65536
    {
        return Err(crate::Error::Configuration(
            "invalid private relay admission fixture",
        ));
    }
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(CertificateDer::from(der))
        .map_err(|_| crate::Error::Configuration("invalid private relay CA"))?;
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(crate::transport)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        iroh_relay::client::ClientBuilder::new(
            url,
            secret,
            DnsResolver::builder()
                .with_system_defaults()
                .disable_fallback()
                .build(),
        )
        .tls_client_config(tls)
        .connect(),
    )
    .await
    .map_err(|_| crate::Error::Timeout)?;
    match result {
        Ok(client) => {
            drop(client);
            Ok("accepted")
        }
        Err(iroh_relay::client::ConnectError::UnexpectedUpgradeStatus { code, .. })
            if code.as_u16() == 403 =>
        {
            Ok("http-forbidden")
        }
        Err(iroh_relay::client::ConnectError::Handshake {
            source: iroh_relay::protos::handshake::Error::ServerDeniedAuth { reason, .. },
            ..
        }) if reason == "private relay admission denied" => Ok("server-denied-auth"),
        Err(_) => Err(crate::Error::Configuration(
            "relay admission TLS/transport failed",
        )),
    }
}
