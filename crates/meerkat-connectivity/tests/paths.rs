use futures_util::StreamExt;
use meerkat_connectivity::{ConnectivityConfig, Endpoint, PathState, PeerAddress, SecretKey};
use std::{net::UdpSocket, time::Duration};

fn config() -> ConnectivityConfig {
    ConnectivityConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        ..Default::default()
    }
}
async fn endpoint(key: u8) -> Endpoint {
    Endpoint::bind(config(), SecretKey::from_bytes(&[key; 32]))
        .await
        .unwrap()
}
async fn pair() -> (
    Endpoint,
    Endpoint,
    meerkat_connectivity::PeerConnection,
    meerkat_connectivity::PeerConnection,
) {
    let host = endpoint(1).await;
    let client = endpoint(2).await;
    let (a, b) = tokio::join!(client.connect(host.address()), host.accept());
    (host, client, a.unwrap(), b.unwrap())
}

#[tokio::test]
async fn fixed_port_conflict_is_an_error_without_port_fallback() {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut cfg = config();
    cfg.bind_addr = socket.local_addr().unwrap();
    assert!(
        Endpoint::bind(cfg, SecretKey::from_bytes(&[1; 32]))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn known_address_connects_without_discovery_or_relay_and_exporter_matches() {
    let (_host, _client, a, b) = pair().await;
    assert_eq!(a.path(), PathState::Direct);
    assert_eq!(
        a.selected_path(),
        meerkat_connectivity::SelectedPath::Direct(_host.bound_addr())
    );
    let mut selected = std::pin::pin!(a.selected_path_events());
    assert_eq!(
        selected.next().await,
        Some(meerkat_connectivity::SelectedPath::Direct(
            _host.bound_addr()
        ))
    );
    assert_eq!(a.exporter().unwrap(), b.exporter().unwrap());
    assert_eq!(a.remote_id(), _host.id());
    let mut events = std::pin::pin!(a.path_events());
    assert_eq!(events.next().await, Some(PathState::Direct));
    let outgoing = a.open_bi().await.unwrap();
    outgoing.write_all(b"hello").await.unwrap();
    let incoming = b.accept_bi().await.unwrap();
    let mut buf = [0; 5];
    incoming.read_exact(&mut buf).await.unwrap();
    assert_eq!(&buf, b"hello");
}

#[tokio::test]
async fn cancel_dial_releases_endpoint_socket_when_last_owner_drops() {
    let ep = endpoint(3).await;
    let local = ep.bound_addr();
    let silent = UdpSocket::bind("127.0.0.1:0").unwrap();
    let peer = PeerAddress {
        endpoint_id: SecretKey::from_bytes(&[4; 32]).public(),
        relay_urls: vec![],
        direct_addrs: vec![silent.local_addr().unwrap()],
    };
    assert!(
        tokio::time::timeout(Duration::from_millis(50), ep.connect(peer))
            .await
            .is_err()
    );
    drop(ep);
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if let Ok(socket) = UdpSocket::bind(local) {
                drop(socket);
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("endpoint retained after canceled dial");
}

#[tokio::test]
async fn cancelled_read_closes_only_its_stream_and_connection_close_cancels_all() {
    let (_host, _client, a, b) = pair().await;
    let first = a.open_bi().await.unwrap();
    first.write_all(b"x").await.unwrap();
    let other = b.accept_bi().await.unwrap();
    let mut byte = [0];
    other.read_exact(&mut byte).await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(20), other.read_exact(&mut byte))
            .await
            .is_err()
    );
    assert!(other.write_all(b"invalid").await.is_err());
    let second = a.open_bi().await.unwrap();
    second.write_all(b"y").await.unwrap();
    let accepted = b.accept_bi().await.unwrap();
    accepted.read_exact(&mut byte).await.unwrap();
    assert_eq!(byte, [b'y']);
    b.close(b"test");
    assert!(accepted.read_exact(&mut byte).await.is_err());
}

#[tokio::test]
async fn missing_route_fails_without_public_discovery() {
    let ep = endpoint(5).await;
    let peer = PeerAddress {
        endpoint_id: SecretKey::from_bytes(&[6; 32]).public(),
        relay_urls: vec![],
        direct_addrs: vec![],
    };
    assert!(ep.connect(peer).await.is_err());
}

#[tokio::test]
async fn cancelling_blocked_write_releases_all_stream_and_endpoint_owners() {
    let (host, client, a, b) = pair().await;
    let addresses = [host.bound_addr(), client.bound_addr()];
    let outgoing = a.open_bi().await.unwrap();
    outgoing.write_all(b"start").await.unwrap();
    let incoming = b.accept_bi().await.unwrap();
    let chunk = vec![42; 65536];
    let mut sent = 0;
    assert!(
        tokio::time::timeout(Duration::from_millis(100), async {
            loop {
                outgoing.write_all(&chunk).await.unwrap();
                sent += chunk.len();
            }
        })
        .await
        .is_err()
    );
    assert!(sent > 0, "must exercise active flow before cancellation");
    assert!(outgoing.write_all(b"after cancellation").await.is_err());
    drop((incoming, outgoing, a, b, host, client));
    for address in addresses {
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if let Ok(socket) = UdpSocket::bind(address) {
                    drop(socket);
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("stream/connection owner retained endpoint");
    }
}

#[tokio::test]
async fn relay_credentials_are_rejected_before_any_network_request() {
    for value in [
        "https://secret@example.test",
        "https://example.test/?token=secret",
        "http://example.test",
    ] {
        let mut cfg = config();
        cfg.relay_urls = vec![value.parse().unwrap()];
        assert!(
            Endpoint::bind(cfg, SecretKey::from_bytes(&[7; 32]))
                .await
                .is_err()
        );
    }
}

#[tokio::test(start_paused = true)]
async fn unreachable_known_peer_has_a_total_dial_deadline() {
    let ep = endpoint(8).await;
    let silent = UdpSocket::bind("127.0.0.1:0").unwrap();
    let peer = PeerAddress {
        endpoint_id: SecretKey::from_bytes(&[9; 32]).public(),
        relay_urls: vec![],
        direct_addrs: vec![silent.local_addr().unwrap()],
    };
    let start = tokio::time::Instant::now();
    assert!(ep.connect(peer).await.is_err());
    assert!(start.elapsed() <= Duration::from_secs(20));
}

#[tokio::test]
async fn finished_stream_delivers_all_bytes_after_owner_drop() {
    let (_host, _client, a, b) = pair().await;
    let outgoing = a.open_bi().await.unwrap();
    outgoing.write_all(&[42; 65536]).await.unwrap();
    outgoing.finish().await.unwrap();
    drop(outgoing);
    tokio::time::sleep(Duration::from_millis(20)).await;
    let incoming = b.accept_bi().await.unwrap();
    let mut data = vec![0; 65536];
    incoming.read_exact(&mut data).await.unwrap();
    assert!(data.iter().all(|v| *v == 42));
}

#[tokio::test]
async fn a_pending_read_does_not_block_a_control_write() {
    let (_host, _client, a, b) = pair().await;
    let outgoing = a.open_bi().await.unwrap();
    outgoing.write_all(b"start").await.unwrap();
    let incoming = b.accept_bi().await.unwrap();
    let mut start = [0; 5];
    incoming.read_exact(&mut start).await.unwrap();
    let mut reply = [0; 1];
    let (read, write, ()) = tokio::join!(
        outgoing.read_exact(&mut reply),
        outgoing.write_all(b"q"),
        async {
            let mut q = [0];
            incoming.read_exact(&mut q).await.unwrap();
            assert_eq!(q, [b'q']);
            incoming.write_all(b"r").await.unwrap();
        }
    );
    read.unwrap();
    write.unwrap();
    assert_eq!(reply, [b'r']);
}

#[tokio::test]
async fn dropping_endpoint_aborts_hostname_refresh_owner() {
    let mut cfg = config();
    cfg.advertised_addrs = vec!["localhost:443".into()];
    let ep = Endpoint::bind(cfg, SecretKey::from_bytes(&[10; 32]))
        .await
        .unwrap();
    let local = ep.bound_addr();
    drop(ep);
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if let Ok(socket) = UdpSocket::bind(local) {
                drop(socket);
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("refresh task retained the endpoint");
}

#[tokio::test]
async fn handshake_rejects_oversized_prefix_before_waiting_for_payload() {
    let (_host, _client, a, b) = pair().await;
    let outgoing = a.open_bi().await.unwrap();
    outgoing.write_all(&65537u32.to_be_bytes()).await.unwrap();
    let incoming = b.accept_bi().await.unwrap();
    assert!(
        meerkat_connectivity::handshake::read_control(&incoming)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn typed_candidates_dial_the_pinned_endpoint_and_honor_generation_cancellation() {
    use meerkat_connectivity::{
        CancellationToken,
        candidates::{DirectAddress, PeerCandidates},
    };
    let host = endpoint(31).await;
    let client = endpoint(32).await;
    let address = host.bound_addr();
    let candidates = PeerCandidates {
        endpoint_id: host.id(),
        addresses: vec![DirectAddress::new(address.ip().to_string(), address.port()).unwrap()],
        relay_urls: vec![],
    };
    let cancel = CancellationToken::new();
    let (dial, accept) = tokio::join!(
        client.connect_candidates(&candidates, &cancel),
        host.accept()
    );
    let dial = dial.unwrap();
    let accepted = accept.unwrap();
    assert_eq!(dial.remote_id(), host.id());
    assert_eq!(dial.exporter().unwrap(), accepted.exporter().unwrap());
    cancel.cancel();
    assert!(matches!(
        client.connect_candidates(&candidates, &cancel).await,
        Err(meerkat_connectivity::Error::Cancelled)
    ));
    dial.close(b"test finished");
}

#[tokio::test]
async fn client_can_add_first_explicit_relay_without_rebinding_or_closing_direct_peers() {
    use meerkat_connectivity::{ConnectivityConfig, Endpoint, SecretKey};
    let client = Endpoint::bind_client(
        ConnectivityConfig::default(),
        SecretKey::from_bytes(&[97; 32]),
    )
    .await
    .unwrap();
    let a = Endpoint::bind(
        ConnectivityConfig::default(),
        SecretKey::from_bytes(&[98; 32]),
    )
    .await
    .unwrap();
    let b = Endpoint::bind(
        ConnectivityConfig::default(),
        SecretKey::from_bytes(&[99; 32]),
    )
    .await
    .unwrap();
    let address = |endpoint: &Endpoint| {
        let mut addr = endpoint.address();
        addr.direct_addrs = vec![std::net::SocketAddr::from((
            [127, 0, 0, 1],
            endpoint.bound_addr().port(),
        ))];
        addr
    };
    let (one, inbound_one) = tokio::join!(client.connect(address(&a)), a.accept());
    let one = one.unwrap();
    let inbound_one = inbound_one.unwrap();
    client
        .add_relay_urls(&[url::Url::parse("https://127.0.0.1:9/").unwrap()])
        .await
        .unwrap();
    let (two, inbound_two) = tokio::join!(client.connect(address(&b)), b.accept());
    let two = two.unwrap();
    let _inbound_two = inbound_two.unwrap();
    assert_eq!(one.local_id(), two.local_id());
    assert_eq!(client.id(), one.local_id());
    assert!(!one.is_closed() && !inbound_one.is_closed());
    assert!(
        client
            .add_relay_urls(&[url::Url::parse("http://127.0.0.1/").unwrap()])
            .await
            .is_err()
    );
    assert!(!one.is_closed());
    // A live endpoint has a bounded cumulative union, not just a per-edit bound.
    for port in 10000..10031 {
        client
            .add_relay_urls(&[url::Url::parse(&format!("https://127.0.0.1:{port}/")).unwrap()])
            .await
            .unwrap();
    }
    assert!(
        client
            .add_relay_urls(&[url::Url::parse("https://127.0.0.1:10032/").unwrap()])
            .await
            .is_err()
    );
    assert!(!one.is_closed() && !two.is_closed());
    one.close(b"done");
    assert_eq!(
        one.selected_path(),
        meerkat_connectivity::SelectedPath::Unknown
    );
}

#[cfg(feature = "test-support")]
#[tokio::test]
async fn unresponsive_qad_preserves_private_relay_and_known_direct_routes() {
    let (relay, cert) = meerkat_connectivity::test_support::relay().await;
    let url: url::Url = format!("https://{}/", relay.https_addr().unwrap())
        .parse()
        .unwrap();
    let client = Endpoint::bind_client(
        ConnectivityConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            test_relay_ca_der: Some(cert.as_ref().to_vec()),
            ..Default::default()
        },
        SecretKey::from_bytes(&[103; 32]),
    )
    .await
    .unwrap();
    let direct_host = endpoint(104).await;
    let (direct, incoming) =
        tokio::join!(client.connect(direct_host.address()), direct_host.accept());
    let direct = direct.unwrap();
    let incoming = incoming.unwrap();
    client
        .add_relay_urls(std::slice::from_ref(&url))
        .await
        .unwrap();
    // The socket records the attempt and deliberately sends no QAD response.
    let silent_qad = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let qad_port = std::num::NonZeroU16::new(silent_qad.local_addr().unwrap().port()).unwrap();
    let _lease = client
        .claim_relay_qad(vec![(url.clone(), qad_port)])
        .unwrap();
    let mut packet = [0; 2048];
    tokio::time::timeout(Duration::from_secs(5), silent_qad.recv_from(&mut packet))
        .await
        .expect("expected a QAD attempt on the advertised port")
        .unwrap();
    let remote = meerkat_connectivity::test_support::relay_endpoint(url.clone(), cert, 105).await;
    let relay_address = PeerAddress {
        endpoint_id: remote.id(),
        relay_urls: vec![url.clone()],
        direct_addrs: vec![],
    };
    let (relayed, accepted) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(client.connect(relay_address), remote.accept())
    })
    .await
    .unwrap();
    let relayed = relayed.unwrap();
    let accepted = accepted.unwrap();
    assert_eq!(
        relayed.selected_path(),
        meerkat_connectivity::SelectedPath::Relay(url)
    );
    assert_eq!(direct.local_id(), relayed.local_id());
    assert!(!direct.is_closed() && !incoming.is_closed());
    tokio::time::timeout(Duration::from_secs(5), async {
        let stream = direct.open_bi().await.unwrap();
        stream
            .write_all(b"direct survives relay insertion")
            .await
            .unwrap();
        let direct_stream = incoming.accept_bi().await.unwrap();
        let mut payload = [0; 31];
        direct_stream.read_exact(&mut payload).await.unwrap();
        assert_eq!(&payload, b"direct survives relay insertion");
        let stream = relayed.open_bi().await.unwrap();
        stream.write_all(b"WSS survives silent QAD").await.unwrap();
        let incoming = accepted.accept_bi().await.unwrap();
        let mut payload = [0; 23];
        incoming.read_exact(&mut payload).await.unwrap();
        assert_eq!(&payload, b"WSS survives silent QAD");
    })
    .await
    .unwrap();
    assert!(
        client
            .add_relay_urls(&["https://public.example/".parse().unwrap()])
            .await
            .is_err(),
        "private fixture CA remains loopback-only after dynamic insertion"
    );
    relayed.close(b"done");
    assert!(!direct.is_closed());
}

#[cfg(feature = "test-support")]
#[tokio::test]
async fn explicit_private_ipv4_fixture_ca_accepts_rfc1918_and_rejects_other_hosts() {
    let (relay, cert) = meerkat_connectivity::test_support::relay().await;
    for host in ["10.1.2.3", "172.16.0.1", "172.31.255.254", "192.168.50.10"] {
        let endpoint = Endpoint::bind_client(
            ConnectivityConfig {
                bind_addr: "127.0.0.1:0".parse().unwrap(),
                relay_urls: vec![format!("https://{host}:19053/").parse().unwrap()],
                test_relay_ca_der: Some(cert.as_ref().to_vec()),
                ..Default::default()
            },
            SecretKey::generate(),
        )
        .await;
        assert!(endpoint.is_ok(), "explicit RFC1918 fixture relay {host}");
    }
    let endpoint = Endpoint::bind_client(
        ConnectivityConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            test_relay_ca_der: Some(cert.as_ref().to_vec()),
            ..Default::default()
        },
        SecretKey::generate(),
    )
    .await
    .unwrap();
    for host in [
        "8.8.8.8",
        "172.32.0.1",
        "169.254.1.1",
        "100.64.0.1",
        "192.168.50.10.example",
        "private.example",
        "[fd00::1]",
    ] {
        assert!(
            endpoint
                .add_relay_urls(&[format!("https://{host}/").parse().unwrap()])
                .await
                .is_err(),
            "non RFC1918 host {host}"
        );
    }
    endpoint
        .add_relay_urls(&["https://192.168.50.10:19053/".parse().unwrap()])
        .await
        .unwrap();
    relay.shutdown().await.unwrap();
}

#[cfg(feature = "test-support")]
#[tokio::test]
async fn infrastructure_admission_probe_preserves_private_tls_validation() {
    let (relay, cert) = meerkat_connectivity::test_support::relay().await;
    let (other, wrong_cert) = meerkat_connectivity::test_support::relay().await;
    let url: url::Url = format!("https://{}/", relay.https_addr().unwrap())
        .parse()
        .unwrap();
    assert!(
        meerkat_connectivity::test_support::relay_admission_status(
            url.clone(),
            wrong_cert.as_ref().to_vec(),
            SecretKey::generate()
        )
        .await
        .is_err(),
        "untrusted TLS certificate must not become admission denial/success"
    );
    assert_eq!(
        meerkat_connectivity::test_support::relay_admission_status(
            url,
            cert.as_ref().to_vec(),
            SecretKey::generate()
        )
        .await
        .unwrap(),
        "accepted"
    );
    relay.shutdown().await.unwrap();
    other.shutdown().await.unwrap();
}
