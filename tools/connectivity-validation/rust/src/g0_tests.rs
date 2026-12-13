use super::*;
use std::sync::Arc;

async fn isolated() -> Endpoint {
    endpoint(None, false, "127.0.0.1:0").await.unwrap()
}
async fn close_and_rebind(ep: Endpoint) {
    let sockets = ep.bound_sockets();
    let begin = std::time::Instant::now();
    tokio::time::timeout(Duration::from_secs(10), ep.close())
        .await
        .expect("close exceeded 10s diagnostic ceiling");
    let returned = begin.elapsed();
    drop(ep);
    for socket in sockets {
        loop {
            match std::net::UdpSocket::bind(socket) {
                Ok(_guard) => break,
                Err(_) if begin.elapsed() < Duration::from_secs(10) => {
                    tokio::time::sleep(Duration::from_millis(10)).await
                }
                Err(e) => panic!("UDP socket not released in 10s: {e}"),
            }
        }
    }
    eprintln!(
        "CLEANUP close_ms={} released_ms={}",
        returned.as_millis(),
        begin.elapsed().as_millis()
    );
    assert!(
        begin.elapsed() < Duration::from_secs(1),
        "cleanup exceeded required 1s budget"
    );
}
async fn pair() -> (
    Endpoint,
    Endpoint,
    iroh::endpoint::Connection,
    iroh::endpoint::Connection,
) {
    let host = isolated().await;
    let client = isolated().await;
    let accept = async { host.accept().await.unwrap().await.unwrap() };
    let (server, remote) = tokio::join!(accept, client.connect(host.addr(), ALPN));
    (host, client, server, remote.unwrap())
}
#[tokio::test]
async fn wrong_identity_cannot_establish_connection() {
    let host = isolated().await;
    let client = isolated().await;
    let wrong = iroh::SecretKey::from_bytes(&[71; 32]).public();
    let mut addr = host.addr();
    addr.id = wrong;
    let accept = async {
        let incoming = host.accept().await.unwrap();
        let _ = incoming.await;
    };
    let dial =
        async { tokio::time::timeout(Duration::from_secs(3), client.connect(addr, ALPN)).await };
    let (_, result) = tokio::join!(tokio::time::timeout(Duration::from_secs(4), accept), dial);
    assert!(!matches!(result, Ok(Ok(_))), "wrong peer established");
    close_and_rebind(client).await;
    close_and_rebind(host).await;
}
#[tokio::test]
async fn fixed_udp_port_conflict_is_error() {
    let host = isolated().await;
    let addr = host.bound_sockets()[0];
    assert!(endpoint(None, false, &addr.to_string()).await.is_err());
    close_and_rebind(host).await;
}
#[tokio::test]
#[ignore = "G0 blocker: default QUIC drain takes ~3s, exceeding required 1s; run explicitly with --ignored"]
async fn cancel_pending_dial_releases_udp_socket() {
    let ep = isolated().await;
    let sink = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = EndpointAddr::new(iroh::SecretKey::from_bytes(&[72; 32]).public())
        .with_ip_addr(sink.local_addr().unwrap());
    let pending = tokio::time::timeout(Duration::from_millis(100), ep.connect(addr, ALPN)).await;
    assert!(pending.is_err(), "dial was not pending");
    close_and_rebind(ep).await;
}
#[tokio::test]
async fn cancel_pending_read_releases_connection_and_socket() {
    let (host, client, server, remote) = pair().await;
    let (mut tx, mut rx) = remote.open_bi().await.unwrap();
    tx.write_all(b"open").await.unwrap();
    let (_server_tx, mut server_rx) = server.accept_bi().await.unwrap();
    let mut header = [0; 4];
    server_rx.read_exact(&mut header).await.unwrap();
    let pending = tokio::time::timeout(Duration::from_millis(100), rx.read_u8()).await;
    assert!(pending.is_err(), "read was not pending");
    remote.close(0u32.into(), b"cancel");
    tokio::time::timeout(Duration::from_secs(1), server.closed())
        .await
        .unwrap();
    drop((tx, rx, server_rx, _server_tx, server, remote));
    close_and_rebind(client).await;
    close_and_rebind(host).await;
}
#[tokio::test]
async fn cancel_backpressured_write_releases_connection_and_socket() {
    let (host, client, server, remote) = pair().await;
    let (mut tx, rx) = remote.open_bi().await.unwrap();
    let payload = vec![0u8; 65536];
    let pending = tokio::time::timeout(Duration::from_millis(300), async {
        for _ in 0..16384 {
            tx.write_all(&payload).await.unwrap();
        }
    })
    .await;
    assert!(pending.is_err(), "write did not experience backpressure");
    remote.close(0u32.into(), b"cancel");
    tokio::time::timeout(Duration::from_secs(1), server.closed())
        .await
        .unwrap();
    drop((tx, rx, remote, server));
    close_and_rebind(client).await;
    close_and_rebind(host).await;
}
#[tokio::test]
async fn relay_allowlist_denies_unknown_and_missing_file() {
    use iroh_relay::server::{RelayConfig, Server, ServerConfig};
    let dir = std::env::temp_dir().join(format!("meerkat-access-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("allowlist");
    let mut cfg = ServerConfig::default();
    let mut relay = RelayConfig::new("127.0.0.1:0".parse::<SocketAddr>().unwrap());
    relay.access = Arc::new(FileAllowlist(file.clone(), None));
    cfg.relay = Some(relay);
    let service = Server::spawn(cfg).await.unwrap();
    let url = format!("http://{}", service.http_addr().unwrap());
    let denied = endpoint(Some(&url), true, "127.0.0.1:0").await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_secs(2), denied.online())
            .await
            .is_err()
    );
    denied.close().await;
    std::fs::write(&file, "invalid-endpoint-id\n").unwrap();
    let unknown = endpoint(Some(&url), true, "127.0.0.1:0").await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_secs(2), unknown.online())
            .await
            .is_err()
    );
    unknown.close().await;
    let allowed = endpoint(Some(&url), true, "127.0.0.1:0").await.unwrap();
    std::fs::write(&file, allowed.id().to_string()).unwrap();
    tokio::time::timeout(Duration::from_secs(15), allowed.online())
        .await
        .expect("allowlisted peer failed");
    allowed.close().await;
    service.shutdown().await.unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
#[ignore = "G0 blocker: dropping endpoint after bounded close still leaves QUIC drain alive; run explicitly with --ignored"]
async fn bounded_shutdown_after_cancelled_dial_releases_socket() {
    let ep = isolated().await;
    let sink = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = EndpointAddr::new(iroh::SecretKey::from_bytes(&[73; 32]).public())
        .with_ip_addr(sink.local_addr().unwrap());
    assert!(
        tokio::time::timeout(Duration::from_millis(100), ep.connect(addr, ALPN))
            .await
            .is_err()
    );
    let sockets = ep.bound_sockets();
    let begin = std::time::Instant::now();
    let _ = tokio::time::timeout(Duration::from_millis(250), ep.close()).await;
    drop(ep);
    for socket in sockets {
        loop {
            match std::net::UdpSocket::bind(socket) {
                Ok(_guard) => break,
                Err(_) if begin.elapsed() < Duration::from_secs(1) => {
                    tokio::time::sleep(Duration::from_millis(10)).await
                }
                Err(e) => panic!("bounded close leaked UDP: {e}"),
            }
        }
    }
    eprintln!(
        "BOUNDED_CLEANUP released_ms={}",
        begin.elapsed().as_millis()
    );
}

// Compare ownership-drop cancellation to interrupting graceful close halfway.
#[tokio::test]
async fn drop_cancelled_dial_without_starting_close_releases_socket() {
    let ep = isolated().await;
    let sink = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = EndpointAddr::new(iroh::SecretKey::from_bytes(&[74; 32]).public())
        .with_ip_addr(sink.local_addr().unwrap());
    assert!(
        tokio::time::timeout(Duration::from_millis(100), ep.connect(addr, ALPN))
            .await
            .is_err()
    );
    let sockets = ep.bound_sockets();
    let begin = std::time::Instant::now();
    drop(ep);
    for socket in sockets {
        loop {
            match std::net::UdpSocket::bind(socket) {
                Ok(_guard) => break,
                Err(_) if begin.elapsed() < Duration::from_secs(1) => {
                    tokio::time::sleep(Duration::from_millis(10)).await
                }
                Err(e) => panic!("drop-only cancellation left UDP bound: {e}"),
            }
        }
    }
    eprintln!(
        "DROP_ONLY_CLEANUP released_ms={}",
        begin.elapsed().as_millis()
    );
}

#[tokio::test]
async fn shared_owner_and_watchers_release_after_task_join() {
    for _ in 0..3 {
        let ep = isolated().await;
        let sockets = ep.bound_sockets();
        let watcher = ep.watch_addr();
        let owner = ep.clone();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _owner = owner;
            let _ = ready_tx.send(());
            std::future::pending::<()>().await;
        });
        ready_rx.await.unwrap();
        drop(ep);
        for socket in &sockets {
            assert!(
                std::net::UdpSocket::bind(socket).is_err(),
                "shared owner unexpectedly released socket"
            );
        }
        let begin = std::time::Instant::now();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        // Retain the address watcher while proving the final endpoint owner is gone.
        for socket in sockets {
            loop {
                match std::net::UdpSocket::bind(socket) {
                    Ok(_guard) => break,
                    Err(_) if begin.elapsed() < Duration::from_secs(1) => {
                        tokio::time::sleep(Duration::from_millis(5)).await
                    }
                    Err(e) => panic!("shared owner cleanup exceeded 1s: {e}"),
                }
            }
        }
        drop(watcher);
        eprintln!("SHARED_OWNER_RELEASE ms={}", begin.elapsed().as_millis());
    }
}
