use meerkat_connectivity::{ConnectivityConfig, Endpoint, SecretKey, control::into_stream};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[tokio::test]
async fn frame_envelope_roundtrip_and_drop_closes_connection() {
    let cfg = || ConnectivityConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        ..Default::default()
    };
    let host = Endpoint::bind(cfg(), SecretKey::from_bytes(&[41; 32]))
        .await
        .unwrap();
    let client = Endpoint::bind(cfg(), SecretKey::from_bytes(&[42; 32]))
        .await
        .unwrap();
    let (client, server) = tokio::join!(client.connect(host.address()), host.accept());
    let (client, server) = (client.unwrap(), server.unwrap());
    let stream = Arc::new(client.open_bi().await.unwrap());
    let mut io = into_stream(client.clone(), stream, 1024).unwrap();
    io.write_all(&[0, 0, 0, 3, 10, 1, 9]).await.unwrap();
    let peer = server.accept_bi().await.unwrap();
    let mut bytes = [0; 9];
    peer.read_exact(&mut bytes).await.unwrap();
    assert_eq!(bytes, [0, 0, 0, 5, 66, 3, 10, 1, 9]);
    peer.write_all(&bytes).await.unwrap();
    let mut reply = [0; 7];
    io.read_exact(&mut reply).await.unwrap();
    assert_eq!(reply, [0, 0, 0, 3, 10, 1, 9]);
    drop(io);
    assert!(client.is_closed());
}

#[tokio::test]
async fn invalid_envelopes_close_before_forwarding_any_frame_bytes() {
    // Oversized prefix, out-of-phase hello, inconsistent inner length, invalid varint.
    for bytes in [
        vec![0, 0, 4, 1],
        vec![0, 0, 0, 2, 10, 0],
        vec![0, 0, 0, 3, 66, 4, 0],
        vec![0, 0, 0, 7, 66, 255, 255, 255, 255, 31, 0],
    ] {
        let cfg = || ConnectivityConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        };
        let host = Endpoint::bind(cfg(), SecretKey::from_bytes(&[51; 32]))
            .await
            .unwrap();
        let client = Endpoint::bind(cfg(), SecretKey::from_bytes(&[52; 32]))
            .await
            .unwrap();
        let (a, b) = tokio::join!(client.connect(host.address()), host.accept());
        let (a, b) = (a.unwrap(), b.unwrap());
        let stream = a.open_bi().await.unwrap();
        stream.write_all(&bytes).await.unwrap();
        let incoming = b.accept_bi().await.unwrap();
        let mut transport = into_stream(b.clone(), Arc::new(incoming), 1024).unwrap();
        let mut result = [0; 4];
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_secs(1),
                transport.read_exact(&mut result)
            )
            .await
            .unwrap()
            .is_err()
        );
        assert!(b.is_closed());
    }
}

async fn connected() -> (
    meerkat_connectivity::PeerConnection,
    meerkat_connectivity::PeerConnection,
) {
    let cfg = || ConnectivityConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        ..Default::default()
    };
    let a = Endpoint::bind(cfg(), SecretKey::generate()).await.unwrap();
    let b = Endpoint::bind(cfg(), SecretKey::generate()).await.unwrap();
    let (a, b) = tokio::join!(a.connect(b.address()), b.accept());
    (a.unwrap(), b.unwrap())
}
#[tokio::test]
async fn shutdown_drains_complete_frame_and_acknowledges_fin_before_close() {
    let (a, b) = connected().await;
    let stream = Arc::new(a.open_bi().await.unwrap());
    let mut transport = into_stream(a, stream, 1024).unwrap();
    transport.write_all(&[0, 0, 0, 3, 10, 1, 9]).await.unwrap();
    let receive = async {
        let peer = b.accept_bi().await.unwrap();
        let mut frame = [0; 9];
        peer.read_exact(&mut frame).await.unwrap();
        assert_eq!(frame, [0, 0, 0, 5, 66, 3, 10, 1, 9]);
        let mut tail = [0; 1];
        assert_eq!(peer.read_some(&mut tail).await.unwrap(), 0);
        peer
    };
    let (sent, peer) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(transport.shutdown(), receive)
    })
    .await
    .unwrap();
    sent.unwrap();
    transport.shutdown().await.unwrap();
    drop(peer);
}
#[tokio::test]
async fn shutdown_rejects_partial_frame_instead_of_claiming_delivery() {
    for frame in [vec![0, 0], vec![0, 0, 0, 3, 10]] {
        let (a, b) = connected().await;
        let stream = Arc::new(a.open_bi().await.unwrap());
        let mut transport = into_stream(a.clone(), stream, 1024).unwrap();
        transport.write_all(&frame).await.unwrap();
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(5), transport.shutdown())
                .await
                .unwrap()
                .is_err()
        );
        assert!(a.is_closed());
        drop(b);
    }
}
#[cfg(feature = "test-support")]
#[tokio::test]
async fn cancelled_shutdown_drop_releases_bridge_buffers_and_connection() {
    use meerkat_connectivity::{
        budget::{ConnectionBudget, GlobalControlBudget},
        control::into_stream_accounted,
    };
    let (a, b) = connected().await;
    let budget = ConnectionBudget::new(
        GlobalControlBudget::isolated_for_test(),
        meerkat_protocol::connectivity::PeerCapabilities {
            max_frame_bytes: 1024 * 1024,
            max_bulk_streams: 0,
        },
    )
    .unwrap();
    let stream = Arc::new(a.open_bi().await.unwrap());
    let mut transport = into_stream_accounted(a.clone(), stream, 1024 * 1024, &budget)
        .await
        .unwrap();
    transport.write_all(&[0, 0, 0, 3, 10, 1, 9]).await.unwrap();
    // The peer never accepts/reads the stream. Abort remains independent of FIN ACK.
    let mut closing = Box::pin(transport.shutdown());
    let _ = futures_util::poll!(closing.as_mut());
    drop(closing);
    drop(transport);
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while budget.snapshot().send_control_bytes != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(a.is_closed());
    drop(b);
}
