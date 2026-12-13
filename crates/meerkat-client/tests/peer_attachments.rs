//! Synthetic malicious Host transfers exercise the real client stream decoder.
use meerkat_client::PeerResources;
use meerkat_connectivity::{
    ConnectivityConfig, Endpoint, SecretKey, attachment, budget::ConnectionBudget,
};
use meerkat_protocol::{
    v1::{self as pb, peer_attachment_frame::Body},
    view::{Provider, SessionAddress},
};
use std::sync::Arc;
#[tokio::test]
async fn truncated_corrupt_or_trailing_downloads_never_report_success() {
    for case in 0..3 {
        let config = || ConnectivityConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        };
        let server = Endpoint::bind(config(), SecretKey::generate())
            .await
            .unwrap();
        let client = Endpoint::bind(config(), SecretKey::generate())
            .await
            .unwrap();
        let (connection, remote) = tokio::join!(client.connect(server.address()), server.accept());
        let connection = connection.unwrap();
        let remote = remote.unwrap();
        let caps = meerkat_protocol::connectivity::PeerCapabilities {
            max_frame_bytes: 1024 * 1024,
            max_bulk_streams: 4,
        };
        let budget = ConnectionBudget::new(Default::default(), caps).unwrap();
        let grant = pb::PeerResourceGrant {
            grant: vec![1; 32],
            transfer_id: "download".into(),
            resource_id: "image".into(),
            offset: 0,
            length: 100,
            expires_unix_ms: u64::MAX,
            request_id: "request".into(),
            epoch: "epoch".into(),
            direction: pb::PeerTransferDirection::Download as i32,
            sha256: ring::digest::digest(&ring::digest::SHA256, &[3; 100])
                .as_ref()
                .into(),
            total_bytes: 100,
        };
        let descriptor = pb::DesktopResourcePrepared {
            grant: Some(grant.clone()),
            session: Some(
                SessionAddress::new(Provider::Claude, "session")
                    .unwrap()
                    .into(),
            ),
            image: Some(pb::ImageRef {
                id: "image".into(),
                media_type: "image/png".into(),
                bytes: 100,
                width: 1,
                height: 1,
                unavailable: false,
            }),
        };
        let resources = PeerResources {
            host_id: "host".into(),
            connection,
            connection_id: [1; 32],
            capabilities: caps,
            budget: budget.clone(),
            epoch: Some("epoch".into()),
            generation: 1,
        };
        let task = tokio::spawn(async move {
            let stream = Arc::new(remote.accept_bi().await.unwrap());
            let budget = ConnectionBudget::new(Default::default(), caps).unwrap();
            attachment::read::<pb::PeerStreamPreface>(&stream, &budget)
                .await
                .unwrap();
            assert_eq!(stream.read_some(&mut [0; 1]).await.unwrap(), 0);
            let data = if case == 0 {
                vec![3; 50]
            } else if case == 1 {
                vec![4; 100]
            } else {
                vec![3; 100]
            };
            attachment::write(
                &stream,
                &budget,
                &pb::PeerAttachmentFrame {
                    body: Some(Body::Chunk(pb::PeerAttachmentChunk { offset: 0, data })),
                },
            )
            .await
            .unwrap();
            if case != 0 {
                attachment::write(
                    &stream,
                    &budget,
                    &pb::PeerAttachmentFrame {
                        body: Some(Body::Result(pb::PeerAttachmentResult {
                            total_bytes: 100,
                            sha256: grant.sha256,
                            upload: None,
                        })),
                    },
                )
                .await
                .unwrap();
                if case == 2 {
                    stream.write_all(&[1]).await.unwrap();
                }
            }
            let _ = stream.finish().await;
        });
        let stream = resources.open_attachment(descriptor).await.unwrap();
        assert!(stream.download().await.is_err(), "case {case}");
        task.await.unwrap();
        assert_eq!(budget.snapshot().bulk_receive_bytes, 0);
    }
}
