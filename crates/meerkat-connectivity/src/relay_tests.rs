//! Test-only TLS and relay-only fixture; production never disables verification.
use super::*;
use iroh_relay::server::{
    CertConfig, RelayConfig as ServerRelayConfig, Server, ServerConfig, TlsConfig,
};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};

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
    relay_at_with_qad(tls, address, None).await
}

async fn relay_at_with_qad(
    tls: rustls::ServerConfig,
    address: SocketAddr,
    qad: Option<SocketAddr>,
) -> Server {
    let mut relay = ServerRelayConfig::new("127.0.0.1:0".parse::<SocketAddr>().unwrap());
    relay.tls = Some(TlsConfig::new(
        address,
        CertConfig::Manual { server_config: tls },
    ));
    let mut config = ServerConfig::default();
    config.relay = Some(relay);
    config.quic = qad.map(iroh_relay::server::QuicConfig::new);
    Server::spawn(config).await.unwrap()
}

async fn relay() -> (Server, CertificateDer<'static>) {
    let (tls, cert) = relay_identity();
    (relay_at(tls, "127.0.0.1:0".parse().unwrap()).await, cert)
}
fn fixture_builder(url: Url, cert: CertificateDer<'static>, key: u8) -> iroh::endpoint::Builder {
    // The fixture installs only its ephemeral CA and disables IP transport to
    // deterministically test core connect/accept/path/streams through relay.
    let map: RelayMap = [RelayConfig::new(url.into(), None)].into_iter().collect();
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
        .ca_tls_config(iroh_relay::tls::CaTlsConfig::custom_roots(vec![cert]))
        .clear_ip_transports()
}

async fn fixture_endpoint(url: Url, cert: CertificateDer<'static>, key: u8) -> Endpoint {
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
            #[cfg(feature = "test-support")]
            private_relay_ca: true,
        }),
    }
}

#[cfg(feature = "test-support")]
#[tokio::test]
async fn qad_on_the_explicit_udp_port_discovers_a_candidate_and_can_be_released() {
    use iroh::Watcher as _;

    let ephemeral = "127.0.0.1:0".parse().unwrap();
    let (tls, cert) = relay_identity();
    let relay = relay_at_with_qad(tls, ephemeral, Some(ephemeral)).await;
    let qad_server = relay.quic_addr().unwrap();
    let relay_url: Url = format!("https://{}/", relay.https_addr().unwrap())
        .parse()
        .unwrap();
    // Forward through a different UDP port so the QAD server sees a candidate
    // distinct from the endpoint's local socket. WSS goes directly to the relay.
    let https_port = relay.https_addr().unwrap().port();
    let forward = tokio::net::UdpSocket::bind(ephemeral).await.unwrap();
    let forward = if forward.local_addr().unwrap().port() == https_port {
        tokio::net::UdpSocket::bind(ephemeral).await.unwrap()
    } else {
        forward
    };
    let public_qad = forward.local_addr().unwrap();
    assert_ne!(https_port, public_qad.port());
    let port = NonZeroU16::new(public_qad.port()).unwrap();
    let cfg = || ConnectivityConfig {
        bind_addr: ephemeral,
        relay_urls: vec![relay_url.clone()],
        test_relay_ca_der: Some(cert.as_ref().to_vec()),
        ..Default::default()
    };
    let serve = |endpoint_addr| {
        let forward = &forward;
        async move {
            let mut packet = [0; 65536];
            loop {
                let (len, source) = forward.recv_from(&mut packet).await.unwrap();
                if source == qad_server {
                    forward
                        .send_to(&packet[..len], endpoint_addr)
                        .await
                        .unwrap();
                } else if source == endpoint_addr {
                    forward.send_to(&packet[..len], qad_server).await.unwrap();
                }
            }
        }
    };
    let expect_candidate = |endpoint: &Endpoint, expected| {
        let mut addresses = endpoint.inner.raw.watch_addr().stream();
        async move {
            tokio::time::timeout(Duration::from_secs(10), async {
                while let Some(address) = addresses.next().await {
                    if address.ip_addrs().any(|addr| *addr == public_qad) == expected {
                        return;
                    }
                }
                panic!("endpoint watcher stopped");
            })
            .await
            .expect("QAD candidate state did not converge");
        }
    };

    let host = Endpoint::bind(
        ConnectivityConfig {
            relay_qad_ports: [(relay_url.clone(), port)].into(),
            ..cfg()
        },
        SecretKey::generate(),
    )
    .await
    .unwrap();
    tokio::select! {
        () = serve(host.bound_addr()) => unreachable!(),
        () = expect_candidate(&host, true) => {}
    }
    drop(host);

    let client = Endpoint::bind_client(cfg(), SecretKey::generate())
        .await
        .unwrap();
    let client_addr = client.bound_addr();
    let client_test = async {
        client.inner.raw.online().await;
        assert!(!client.address().direct_addrs.contains(&public_qad));
        let lease = client.claim_relay_qad(vec![(relay_url, port)]).unwrap();
        expect_candidate(&client, true).await;
        drop(lease);
        expect_candidate(&client, false).await;
    };
    tokio::select! {
        () = serve(client_addr) => unreachable!(),
        result = tokio::time::timeout(Duration::from_secs(25), client_test) => result.unwrap()
    }
    drop(client);
    relay.shutdown().await.unwrap();
}

#[tokio::test]
async fn private_tls_relay_carries_core_streams_and_reports_current_path() {
    tokio::time::timeout(Duration::from_secs(20), async {
        let (relay, cert) = relay().await;
        let url: Url = format!("https://{}", relay.https_addr().unwrap())
            .parse()
            .unwrap();
        let host = fixture_endpoint(url.clone(), cert.clone(), 21).await;
        let client = fixture_endpoint(url.clone(), cert, 22).await;
        for _ in 0..3 {
            let address = PeerAddress {
                endpoint_id: host.id(),
                relay_urls: vec![url.clone()],
                direct_addrs: vec![],
            };
            let (a, b) = tokio::join!(client.connect(address), host.accept());
            let (a, b) = (a.unwrap(), b.unwrap());
            assert_eq!(a.path(), crate::PathState::Relay);
            assert_eq!(a.exporter().unwrap(), b.exporter().unwrap());
            let outgoing = a.open_bi().await.unwrap();
            outgoing.write_all(b"hello").await.unwrap();
            let incoming = b.accept_bi().await.unwrap();
            let mut data = [0; 5];
            incoming.read_exact(&mut data).await.unwrap();
            assert_eq!(&data, b"hello");
            incoming.write_all(b"world").await.unwrap();
            outgoing.read_exact(&mut data).await.unwrap();
            assert_eq!(&data, b"world");
            a.close(b"done");
        }
        drop((host, client));
        relay.shutdown().await.unwrap();
    })
    .await
    .unwrap();
}

// Catches loss of endpoint reuse/reconnect after its only route disappears.
#[tokio::test]
async fn relay_restart_restores_core_route_without_replacing_endpoints() {
    tokio::time::timeout(Duration::from_secs(35), async {
        let (tls, cert) = relay_identity();
        let relay = relay_at(tls.clone(), "127.0.0.1:0".parse().unwrap()).await;
        let address = relay.https_addr().unwrap();
        let url: Url = format!("https://{address}").parse().unwrap();
        let host = fixture_endpoint(url.clone(), cert.clone(), 31).await;
        let client = fixture_endpoint(url.clone(), cert, 32).await;
        let peer = PeerAddress {
            endpoint_id: host.id(),
            relay_urls: vec![url],
            direct_addrs: vec![],
        };
        let (a, b) = tokio::join!(client.connect(peer.clone()), host.accept());
        let (a, b) = (a.unwrap(), b.unwrap());
        let outgoing = a.open_bi().await.unwrap();
        outgoing.write_all(b"before").await.unwrap();
        let incoming = b.accept_bi().await.unwrap();
        let mut bytes = [0; 6];
        incoming.read_exact(&mut bytes).await.unwrap();
        assert_eq!(&bytes, b"before");
        relay.shutdown().await.unwrap();
        // There is no IP transport, so fresh traffic cannot bypass the stopped relay.
        outgoing.write_all(b"during").await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(150), incoming.read_exact(&mut bytes))
                .await
                .is_err()
        );
        // A canceled partial read is terminal; reconnect with the same endpoints.
        a.close(b"route failed");
        b.close(b"route failed");
        drop((outgoing, incoming, a, b));
        let relay = relay_at(tls, address).await;
        tokio::join!(host.inner.raw.online(), client.inner.raw.online());
        let (a, b) = tokio::join!(client.connect(peer), host.accept());
        let (a, b) = (a.unwrap(), b.unwrap());
        assert_eq!(a.path(), crate::PathState::Relay);
        let outgoing = a.open_bi().await.unwrap();
        outgoing.write_all(b"after!").await.unwrap();
        let incoming = b.accept_bi().await.unwrap();
        incoming.read_exact(&mut bytes).await.unwrap();
        assert_eq!(&bytes, b"after!");
        drop((outgoing, incoming, a, b, host, client));
        relay.shutdown().await.unwrap();
    })
    .await
    .expect("relay route recovery exceeded its test budget");
}

// Catches bypass of proxy denial and unbounded core dial. IP transports are
// absent, not blocked by host firewall.
#[tokio::test]
async fn relay_only_proxy_denial_is_bounded_and_cancellable() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy: Url = format!("http://{}", listener.local_addr().unwrap())
        .parse()
        .unwrap();
    let (tx, mut requests) = tokio::sync::mpsc::unbounded_channel();
    let server = tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = vec![];
            loop {
                let byte = socket.read_u8().await.unwrap();
                request.push(byte);
                if request.ends_with(b"\r\n\r\n") {
                    break;
                }
                assert!(request.len() <= 8192);
            }
            tx.send(String::from_utf8(request).unwrap()).unwrap();
            socket
                .write_all(
                    b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await
                .unwrap();
        }
    });
    let (_, cert) = relay_identity();
    // The target is loopback even if a regression bypasses the proxy.
    let sink = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = sink.local_addr().unwrap();
    let url: Url = format!("https://{target}").parse().unwrap();
    let raw = fixture_builder(url.clone(), cert, 41)
        .proxy_url(proxy)
        .bind()
        .await
        .unwrap();
    let endpoint = Endpoint {
        inner: Arc::new(EndpointInner {
            relay_trust: Default::default(),
            raw,
            primary_ipv6: false,
            refresh: None,
            client_relays: None,
            relay_updates: None,
            #[cfg(feature = "test-support")]
            private_relay_ca: true,
        }),
    };
    let peer = PeerAddress {
        endpoint_id: SecretKey::from_bytes(&[42; 32]).public(),
        relay_urls: vec![url],
        direct_addrs: vec![],
    };
    let dial = endpoint.connect(peer.clone());
    let request = async {
        let request = tokio::time::timeout(Duration::from_secs(5), requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            request.starts_with(&format!("CONNECT {target} HTTP/1.1\r\n")),
            "unexpected proxy request: {request}"
        );
    };
    let (result, ()) = tokio::join!(tokio::time::timeout(Duration::from_secs(21), dial), request);
    assert!(
        result
            .expect("core dial did not respect its 20-second deadline")
            .is_err()
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(100), endpoint.connect(peer))
            .await
            .is_err()
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(100), sink.accept())
            .await
            .is_err(),
        "relay bypassed denied proxy"
    );
    drop(endpoint);
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
}

// A server-observed EOF proves pending proxy I/O actually released its socket;
// merely not observing retries during a backoff window would not prove cleanup.
#[tokio::test]
async fn cancelled_dial_and_endpoint_drop_close_pending_proxy_socket() {
    use tokio::io::AsyncReadExt;
    tokio::time::timeout(Duration::from_secs(5), async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy: Url = format!("http://{}", listener.local_addr().unwrap())
            .parse()
            .unwrap();
        let (_, cert) = relay_identity();
        let url: Url = "https://127.0.0.1:9".parse().unwrap();
        let raw = fixture_builder(url.clone(), cert, 51)
            .proxy_url(proxy)
            .bind()
            .await
            .unwrap();
        let endpoint = Endpoint {
            inner: Arc::new(EndpointInner {
                relay_trust: Default::default(),
                raw,
                primary_ipv6: false,
                refresh: None,
                client_relays: None,
                relay_updates: None,
                #[cfg(feature = "test-support")]
                private_relay_ca: true,
            }),
        };
        let peer = PeerAddress {
            endpoint_id: SecretKey::from_bytes(&[52; 32]).public(),
            relay_urls: vec![url],
            direct_addrs: vec![],
        };
        let dial = tokio::time::timeout(Duration::from_millis(100), endpoint.connect(peer));
        let accept = async {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = vec![];
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.unwrap());
                assert!(request.len() <= 8192);
            }
            assert!(request.starts_with(b"CONNECT 127.0.0.1:9 HTTP/1.1\r\n"));
            socket
        };
        let (result, mut socket) = tokio::join!(dial, accept);
        assert!(result.is_err());
        drop(endpoint);
        let mut byte = [0];
        let eof = tokio::time::timeout(Duration::from_secs(1), socket.read(&mut byte))
            .await
            .expect("endpoint drop retained pending proxy socket")
            .unwrap();
        assert_eq!(eof, 0, "expected proxy-side EOF after endpoint drop");
    })
    .await
    .expect("proxy cancellation fixture did not complete");
}

#[tokio::test]
async fn scoped_ca_authenticates_only_the_imported_port_for_relay_and_control() {
    use crate::{
        managed::{ControlClient, ControlConfig, Error as ControlError},
        trust::RelayTrust,
    };
    use base64::{Engine, engine::general_purpose::STANDARD};
    use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};

    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca_key = KeyPair::generate().unwrap();
    let ca = params.self_signed(&ca_key).unwrap();
    let issuer = Issuer::new(params, ca_key);
    let leaf_key = KeyPair::generate().unwrap();
    let leaf = CertificateParams::new(vec!["127.0.0.1".into()])
        .unwrap()
        .signed_by(&leaf_key, &issuer)
        .unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![leaf.der().clone()],
            PrivatePkcs8KeyDer::from(leaf_key.serialize_der()).into(),
        )
        .unwrap();
    let bind = "127.0.0.1:0".parse().unwrap();
    let approved = relay_at(tls.clone(), bind).await;
    let other = tokio::net::TcpListener::bind(bind).await.unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls));
    let origin = format!("https://{}", approved.https_addr().unwrap());
    let trust = RelayTrust::from_bundle(
        &serde_json::to_vec(&serde_json::json!({
            "version": 1, "origin": origin, "ca_der": STANDARD.encode(ca.der())
        }))
        .unwrap(),
    )
    .unwrap();
    let endpoint = Endpoint::bind_client(
        ConnectivityConfig {
            bind_addr: bind,
            relay_trust: trust.clone(),
            ..Default::default()
        },
        SecretKey::generate(),
    )
    .await
    .unwrap();
    endpoint
        .add_relay_urls(&[origin.parse().unwrap()])
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(12), endpoint.inner.raw.online())
        .await
        .expect("imported relay must pass both the latency probe and the WebSocket handshake");
    // A peer-provided relay URL can carry a query that differs from the
    // canonical origin URL; the TLS policy follows the HTTPS origin.
    let path_endpoint = Endpoint::bind_client(
        ConnectivityConfig {
            bind_addr: bind,
            relay_trust: trust.clone(),
            ..Default::default()
        },
        SecretKey::generate(),
    )
    .await
    .unwrap();
    let path_url: iroh::RelayUrl = format!("{origin}/?other=1").parse().unwrap();
    path_endpoint
        .inner
        .raw
        .insert_relay(path_url.clone(), Arc::new(RelayConfig::new(path_url, None)))
        .await;
    tokio::time::timeout(Duration::from_secs(8), path_endpoint.inner.raw.online())
        .await
        .expect("same-origin query must preserve both probe and WebSocket TLS policy");
    path_endpoint.close().await;
    let control = |origin: String| {
        ControlClient::with_trust(
            ControlConfig {
                origin,
                deployment_id: "test".into(),
            },
            SecretKey::generate(),
            &trust,
        )
        .unwrap()
    };
    let result = control(origin)
        .call::<_, serde_json::Value>("lookup", &(), None)
        .await;
    assert!(
        matches!(result, Err(ControlError::Rejected)),
        "trusted relay answered HTTPS, but has no managed API: {result:?}"
    );

    let other_origin = format!("https://{}", other.local_addr().unwrap());
    let reject_tls = || async {
        let (socket, _) = other.accept().await.unwrap();
        let result = acceptor.accept(socket).await;
        assert!(
            result.is_err_and(|e| e.to_string().to_lowercase().contains("unknownca")),
            "TLS client must reject an operator-signed certificate on a different port"
        );
    };
    let other_control = control(other_origin.clone());
    let result = tokio::time::timeout(Duration::from_secs(6), async {
        tokio::join!(
            other_control.call::<_, serde_json::Value>("lookup", &(), None),
            reject_tls()
        )
        .0
    })
    .await
    .unwrap();
    assert!(matches!(result, Err(ControlError::Unavailable)));

    // No relay-map insertion here. A peer can supply an arbitrary relay candidate
    // directly to Iroh while our own endpoint already uses the imported CA.
    let peer = PeerAddress {
        endpoint_id: SecretKey::generate().public(),
        relay_urls: vec![other_origin.parse().unwrap()],
        direct_addrs: vec![],
    };
    tokio::time::timeout(Duration::from_secs(12), async {
        tokio::select! {
            result = endpoint.connect(peer) => panic!("dial returned before certificate failure: {:?}", result.err()),
            () = reject_tls() => {},
        }
    }).await.expect("observe the certificate failure on the peer-supplied port");
    endpoint.close().await;
    approved.shutdown().await.unwrap();
}
