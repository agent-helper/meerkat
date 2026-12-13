use meerkat_client::{Connector, DeviceKey, PeerConnector, RemoteCredentials};
use meerkat_connectivity::{ConnectivityConfig, Endpoint, SecretKey};
use meerkat_host::remote::{self, devices::DeviceStore};
use meerkat_protocol::{
    decode_frame, encode_frame,
    ipc::{read_frame, write_frame},
    v1 as pb,
    view::{DeviceRole, ManagedDeviceKind, ProtocolRevision},
};
use prost::Message;
use std::sync::Arc;
#[path = "support/client.rs"]
mod client;

#[tokio::test]
async fn background_peer_serves_real_handler_without_wss_and_replaces_only_valid_auth() {
    let dir = tempfile::tempdir().unwrap();
    let options = client::options(dir.path());
    remote::HostIdentity::load_or_create(&remote::key_path(&options.config_dir)).unwrap();
    let key = DeviceKey::generate().unwrap();
    let device = DeviceStore::load(&remote::devices_path(&options.config_dir))
        .unwrap()
        .upsert_as(
            &key.public_key(),
            "peer",
            "test",
            1,
            DeviceRole::Owner,
            ManagedDeviceKind::Desktop,
        )
        .unwrap();
    let credentials = RemoteCredentials {
        device_id: device.id,
        key,
        name: "peer".into(),
    };
    DeviceStore::load(&remote::devices_path(&options.config_dir))
        .unwrap()
        .upsert(
            &DeviceKey::generate().unwrap().public_key(),
            "second-device",
            "test",
            1,
        )
        .unwrap();
    let host = meerkat_host::host::prepare(options).serve().unwrap();
    let config = || ConnectivityConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        ..Default::default()
    };
    let info = host.handle().enable_peer(config()).await.unwrap();
    let endpoint = Endpoint::bind(config(), SecretKey::from_bytes(&[61; 32]))
        .await
        .unwrap();
    let connector = PeerConnector {
        endpoint: Arc::new(endpoint),
        address: info.address,
        binding: info.binding,
        credentials: credentials.clone(),
        capabilities: meerkat_protocol::connectivity::PeerCapabilities {
            max_frame_bytes: 1024 * 1024,
            max_bulk_streams: 0,
        },
    };
    let mut first = connector.connect().await.unwrap();
    let connection = first.resources.as_ref().unwrap().connection.clone();
    let hello = encode_frame(&pb::ClientMessage {
        kind: Some(pb::client_message::Kind::ServiceHello(pb::ServiceHello {
            request_id: "hello".into(),
            protocol_revision: ProtocolRevision::CURRENT.0,
            profile: pb::ClientProfile::Desktop as i32,
        })),
    });
    write_frame(&mut first.stream, &hello).await.unwrap();
    let bytes = read_frame(&mut first.stream).await.unwrap();
    let reply = pb::HostMessage::decode(decode_frame(&bytes).unwrap().as_slice()).unwrap();
    assert!(matches!(
        reply.kind,
        Some(pb::host_message::Kind::ServiceWelcome(welcome))
            if welcome.host_name.as_ref().is_some_and(|name| !name.is_empty())
                && welcome.relay_qad.is_none()
    ));
    let first_page = peer_request(
        &mut first,
        "page1",
        meerkat_protocol::view::ClientOperation::Remote(
            meerkat_protocol::view::RemoteOperation::ReadDevices {
                cursor: None,
                limit: 1,
            },
        ),
    )
    .await;
    let meerkat_protocol::view::ClientReplyPayload::Devices(first_page) = first_page.payload else {
        panic!("devices expected")
    };
    let cursor = first_page.next_cursor.clone().expect("second page");
    let mut wrong = connector.clone();
    wrong.credentials.key = DeviceKey::generate().unwrap();
    assert!(wrong.connect().await.is_err());
    assert!(!connection.is_closed());
    let mut second = connector.connect().await.unwrap();
    write_frame(&mut second.stream, &hello).await.unwrap();
    read_frame(&mut second.stream).await.unwrap();
    let stale_page = peer_request(
        &mut second,
        "page2",
        meerkat_protocol::view::ClientOperation::Remote(
            meerkat_protocol::view::RemoteOperation::ReadDevices {
                cursor: Some(cursor),
                limit: 1,
            },
        ),
    )
    .await;
    assert!(matches!(
        stale_page.payload,
        meerkat_protocol::view::ClientReplyPayload::Failure(failure) if failure.code == "cursor_stale"
    ));
    // A successful authentication publishes the device's connection time. Start
    // from the new list revision instead of mixing pages from before reconnect.
    let refreshed = peer_request(
        &mut second,
        "refreshed",
        meerkat_protocol::view::ClientOperation::Remote(
            meerkat_protocol::view::RemoteOperation::ReadDevices {
                cursor: None,
                limit: 50,
            },
        ),
    )
    .await;
    let meerkat_protocol::view::ClientReplyPayload::Devices(refreshed) = refreshed.payload else {
        panic!("refreshed devices expected")
    };
    assert!(refreshed.revision > first_page.revision);
    assert_eq!(refreshed.devices.len(), 2);
    let current = refreshed
        .devices
        .iter()
        .find(|device| device.id == credentials.device_id)
        .unwrap();
    assert!(current.last_connected_at.unwrap() > 1);
    assert_eq!(current.paired_at, 1);

    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while !connection.is_closed() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let handle = host.handle();
    tokio::task::spawn_blocking(move || {
        use meerkat_protocol::view::{
            ClientOperation as O, ClientReplyPayload as R, RemoteOperation,
        };
        let owner = handle
            .connect(
                meerkat_host::application::Principal::LocalUser,
                meerkat_protocol::view::ClientProfile::Desktop,
            )
            .unwrap();
        let revision = match client::ask(
            &owner,
            "devices",
            O::Remote(RemoteOperation::ReadDevices {
                cursor: None,
                limit: 50,
            }),
        )
        .payload
        {
            R::Devices(page) => page.revision,
            other => panic!("{other:?}"),
        };
        client::ask(
            &owner,
            "revoke",
            O::Remote(RemoteOperation::RevokeDevice {
                device_id: credentials.device_id,
                expected_revision: revision,
            }),
        )
    })
    .await
    .unwrap();
    let connection = &second.resources.as_ref().unwrap().connection;
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while !connection.is_closed() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn actual_owner_issues_one_time_pairing_invitation() {
    use meerkat_client::{ClientError, CredentialStore};
    struct Memory(std::sync::Mutex<Option<Vec<u8>>>);
    impl CredentialStore for Memory {
        fn load(&self, _: &str) -> Result<Option<Vec<u8>>, ClientError> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn add(&self, _: &str, bytes: &[u8]) -> Result<bool, ClientError> {
            *self.0.lock().unwrap() = Some(bytes.to_vec());
            Ok(true)
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let host = meerkat_host::host::prepare(client::options(dir.path()))
        .serve()
        .unwrap();
    let config = || ConnectivityConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        ..Default::default()
    };
    let info = host.handle().enable_peer(config()).await.unwrap();
    let host_address = info.address.direct_addrs[0];
    let invite = host
        .handle()
        .peer_invitation(Some(DeviceRole::Owner))
        .await
        .unwrap()
        .unwrap();
    let endpoint = Endpoint::bind(config(), SecretKey::from_bytes(&[62; 32]))
        .await
        .unwrap();
    let store = Memory(Default::default());
    // Ported from bad_pair_signature_does_not_consume_the_code: a malformed
    // possession proof cannot spend the valid invitation later used below.
    let invalid = endpoint.connect(info.address.clone()).await.unwrap();
    let stream = invalid.open_bi().await.unwrap();
    meerkat_connectivity::handshake::write_control(
        &stream,
        &pb::PeerControl {
            body: Some(pb::peer_control::Body::Hello(pb::PeerHello {
                version: 1,
                capabilities: Some(pb::PeerCapabilities {
                    max_frame_bytes: 1048576,
                    max_bulk_streams: 0,
                }),
            })),
        },
    )
    .await
    .unwrap();
    assert!(matches!(
        meerkat_connectivity::handshake::read_control(&stream)
            .await
            .unwrap()
            .body,
        Some(pb::peer_control::Body::Challenge(_))
    ));
    let invalid_key = DeviceKey::generate().unwrap();
    let spki = invalid_key.public_key_der();
    meerkat_connectivity::handshake::write_control(
        &stream,
        &pb::PeerControl {
            body: Some(pb::peer_control::Body::Pair(pb::PeerPair {
                invitation: invite.as_bytes().to_vec(),
                device_public_key: spki[spki.len() - 65..].to_vec(),
                device_name: "bad-proof".into(),
                signature: vec![0; 64],
            })),
        },
    )
    .await
    .unwrap();
    let rejected = meerkat_connectivity::handshake::read_control(&stream).await;
    assert!(!matches!(
        rejected.map(|r| r.body),
        Ok(Some(pb::peer_control::Body::Authenticated(_)))
    ));
    let connection = endpoint.connect(info.address.clone()).await.unwrap();
    let paired = meerkat_client::peer::pair_peer(
        connection,
        &info.binding,
        invite.as_bytes(),
        "paired",
        &store,
        "test",
    )
    .await
    .unwrap();
    let reused = endpoint.connect(info.address.clone()).await.unwrap();
    assert!(
        meerkat_client::peer::pair_peer(
            reused,
            &info.binding,
            invite.as_bytes(),
            "duplicate",
            &store,
            "test"
        )
        .await
        .is_err()
    );
    let cancelled = host
        .handle()
        .peer_invitation(Some(DeviceRole::Controller))
        .await
        .unwrap()
        .unwrap();
    host.handle().peer_invitation(None).await.unwrap();
    let connection = endpoint.connect(info.address.clone()).await.unwrap();
    assert!(
        meerkat_client::peer::pair_peer(
            connection,
            &info.binding,
            cancelled.as_bytes(),
            "cancelled",
            &store,
            "test"
        )
        .await
        .is_err()
    );
    let connector = PeerConnector {
        endpoint: Arc::new(endpoint),
        address: info.address.clone(),
        binding: info.binding.clone(),
        credentials: paired.credentials,
        capabilities: paired.peer.capabilities,
    };
    drop(paired.peer);
    let client = meerkat_client::Client::connect_with(Arc::new(connector), Default::default())
        .await
        .unwrap();
    assert!(client.peer_resources().is_some());
    assert!(
        client
            .request(meerkat_protocol::view::ClientOperation::ReadSettings)
            .await
            .is_ok()
    );
    let connection = client.peer_resources().unwrap().connection;
    let handle = host.handle();
    tokio::task::spawn_blocking(move || {
        use meerkat_protocol::view::{ClientOperation as O, HostSettingsPatch};
        let owner = handle
            .connect(
                meerkat_host::application::Principal::LocalUser,
                meerkat_protocol::view::ClientProfile::Desktop,
            )
            .unwrap();
        for enabled in [true, false] {
            let meerkat_protocol::view::ClientReplyPayload::Settings(settings) =
                client::ask(&owner, "current-settings", O::ReadSettings).payload
            else {
                panic!("settings expected")
            };
            let reply = client::ask(
                &owner,
                "toggle-remote",
                O::UpdateSettings {
                    expected_revision: settings.revision,
                    patch: HostSettingsPatch {
                        remote_enabled: Some(enabled),
                        ..Default::default()
                    },
                },
            );
            assert!(
                !matches!(
                    reply.payload,
                    meerkat_protocol::view::ClientReplyPayload::Failure(_)
                ),
                "{:?}",
                reply.payload
            );
        }
    })
    .await
    .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while !connection.is_closed() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        loop {
            if let Ok(socket) = std::net::UdpSocket::bind(host_address) {
                drop(socket);
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("disabled endpoint retained its UDP socket");
    client.close();
}

#[tokio::test]
async fn private_tls_relay_and_direct_return_identical_real_handler_frames() {
    use meerkat_connectivity::{PeerConnection, test_support};
    use meerkat_host::remote::peer::{
        auth::{PeerAuthority, authenticate_peer},
        session::{PeerSession, run_peer_session},
    };
    struct Authority([u8; 65]);
    impl PeerAuthority for Authority {
        async fn device_key(&self, _: &str) -> Option<[u8; 65]> {
            Some(self.0)
        }
        async fn commit_authenticated(
            &self,
            _: &str,
            key: &[u8; 65],
            _: &PeerConnection,
        ) -> Option<DeviceRole> {
            (*key == self.0).then_some(DeviceRole::Owner)
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let options = client::options(dir.path());
    remote::HostIdentity::load_or_create(&remote::key_path(&options.config_dir)).unwrap();
    let key = DeviceKey::generate().unwrap();
    let device = DeviceStore::load(&remote::devices_path(&options.config_dir))
        .unwrap()
        .upsert_as(
            &key.public_key(),
            "relay-test",
            "",
            1,
            DeviceRole::Owner,
            ManagedDeviceKind::Desktop,
        )
        .unwrap();
    let host = meerkat_host::host::prepare(options).serve().unwrap();
    let identity = remote::HostIdentity::load_or_create(&dir.path().join("business-key")).unwrap();
    let authority = Arc::new(Authority(key.public_key_der()[26..].try_into().unwrap()));
    let credentials = RemoteCredentials {
        key,
        device_id: device.id,
        name: "test".into(),
    };
    let host_id = host.handle().identity().await.unwrap().host_id;
    let (relay, cert) = test_support::relay().await;
    let url: url::Url = format!("https://{}", relay.https_addr().unwrap())
        .parse()
        .unwrap();
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(1, 1)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let png = png.into_inner();
    let digest = hex::encode(ring::digest::digest(&ring::digest::SHA256, &png).as_ref());
    let mut replies = vec![];
    let mut mutation_replies = vec![];
    for relay_only in [false, true] {
        let config = || ConnectivityConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        };
        let (server, client) = if relay_only {
            (
                test_support::relay_endpoint(url.clone(), cert.clone(), 71).await,
                test_support::relay_endpoint(url.clone(), cert.clone(), 72).await,
            )
        } else {
            (
                Endpoint::bind(config(), SecretKey::from_bytes(&[73; 32]))
                    .await
                    .unwrap(),
                Endpoint::bind(config(), SecretKey::from_bytes(&[74; 32]))
                    .await
                    .unwrap(),
            )
        };
        let binding = identity
            .peer_binding(host_id.as_str(), server.id(), 1)
            .unwrap();
        let connector = PeerConnector {
            endpoint: Arc::new(client),
            address: server.address(),
            binding: binding.clone(),
            credentials: credentials.clone(),
            capabilities: meerkat_protocol::connectivity::PeerCapabilities {
                max_frame_bytes: 1024 * 1024,
                max_bulk_streams: 0,
            },
        };
        let dispatcher = host.handle();
        let authority = authority.clone();
        let task = tokio::spawn(async move {
            let authenticated =
                authenticate_peer(server.accept().await.unwrap(), &binding, &*authority)
                    .await
                    .unwrap();
            run_peer_session(
                PeerSession {
                    authenticated,
                    mobile: None,
                },
                dispatcher,
            )
            .await
            .unwrap();
        });
        let mut opened = connector.connect().await.unwrap();
        assert_eq!(
            opened.resources.as_ref().unwrap().connection.path(),
            if relay_only {
                meerkat_connectivity::PathState::Relay
            } else {
                meerkat_connectivity::PathState::Direct
            }
        );
        let hello = encode_frame(&pb::ClientMessage {
            kind: Some(pb::client_message::Kind::ServiceHello(pb::ServiceHello {
                request_id: "same-hello".into(),
                protocol_revision: ProtocolRevision::CURRENT.0,
                profile: pb::ClientProfile::Desktop as i32,
            })),
        });
        write_frame(&mut opened.stream, &hello).await.unwrap();
        replies.push(read_frame(&mut opened.stream).await.unwrap());
        use meerkat_protocol::view::{
            AttachmentOperation, ClientOperation as O, ClientReplyPayload as R,
        };
        let request = meerkat_protocol::view::ClientRequest {
            id: "same-mutation-across-reconnect".into(),
            epoch: Some(host.handle().identity().await.unwrap().epoch),
            operation: O::Attachments(AttachmentOperation::Put {
                upload_id: "same-upload".into(),
                media_type: "image/png".into(),
                bytes: png.len() as u64,
                sha256: digest.clone(),
                offset: 0,
                chunk: png.clone(),
            }),
        };
        let mut payloads = vec![];
        for _ in 0..2 {
            let frame = encode_frame(&pb::ClientMessage {
                kind: Some(pb::client_message::Kind::DesktopRequest(
                    request.clone().into(),
                )),
            });
            write_frame(&mut opened.stream, &frame).await.unwrap();
            let bytes = read_frame(&mut opened.stream).await.unwrap();
            let message =
                pb::HostMessage::decode(decode_frame(&bytes).unwrap().as_slice()).unwrap();
            let Some(pb::host_message::Kind::DesktopReply(reply)) = message.kind else {
                panic!("reply expected")
            };
            let reply = meerkat_protocol::view::ClientReply::try_from(reply).unwrap();
            assert!(
                !matches!(reply.payload, R::Failure(_)),
                "{:?}",
                reply.payload
            );
            payloads.push(reply.payload);
        }
        assert_eq!(payloads[0], payloads[1], "same id reuses committed result");
        mutation_replies.push(payloads.remove(0));
        drop(opened);
        task.await.unwrap();
    }
    assert_eq!(replies[0], replies[1]);
    assert_eq!(mutation_replies[0], mutation_replies[1]);
    relay.shutdown().await.unwrap();
}

async fn peer_request(
    opened: &mut meerkat_client::Opened,
    id: &str,
    operation: meerkat_protocol::view::ClientOperation,
) -> meerkat_protocol::view::ClientReply {
    let request = meerkat_protocol::view::ClientRequest {
        id: id.into(),
        epoch: None,
        operation,
    };
    let frame = encode_frame(&pb::ClientMessage {
        kind: Some(pb::client_message::Kind::DesktopRequest(request.into())),
    });
    write_frame(&mut opened.stream, &frame).await.unwrap();
    let bytes = read_frame(&mut opened.stream).await.unwrap();
    let message = pb::HostMessage::decode(decode_frame(&bytes).unwrap().as_slice()).unwrap();
    let Some(pb::host_message::Kind::DesktopReply(reply)) = message.kind else {
        panic!("reply expected")
    };
    reply.try_into().unwrap()
}

/// Drops business replies at the receiver boundary after forwarding the service welcome.
/// The real Host still receives and executes requests over its peer handler.
struct SilentReplies {
    inner: meerkat_client::BoxTransport,
    prefix: Vec<u8>,
    remaining: Option<usize>,
}
impl tokio::io::AsyncRead for SilentReplies {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        use std::task::Poll;
        if self.remaining == Some(0) {
            return Poll::Pending;
        }
        let limit = self
            .remaining
            .unwrap_or(4 - self.prefix.len())
            .min(buf.remaining());
        if limit == 0 {
            return Poll::Ready(Ok(()));
        }
        let mut part = tokio::io::ReadBuf::new(buf.initialize_unfilled_to(limit));
        match std::pin::Pin::new(&mut self.inner).poll_read(cx, &mut part) {
            Poll::Ready(Ok(())) => {
                let count = part.filled().len();
                if let Some(left) = &mut self.remaining {
                    *left -= count;
                } else {
                    self.prefix.extend_from_slice(part.filled());
                    if self.prefix.len() == 4 {
                        self.remaining = Some(u32::from_be_bytes(
                            self.prefix.as_slice().try_into().unwrap(),
                        ) as usize);
                    }
                }
                buf.advance(count);
                Poll::Ready(Ok(()))
            }
            other => other,
        }
    }
}
impl tokio::io::AsyncWrite for SilentReplies {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        bytes: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.inner).poll_write(cx, bytes)
    }
    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}
struct LostReplies {
    connector: PeerConnector,
    attempts: Arc<std::sync::atomic::AtomicUsize>,
}
impl Connector for LostReplies {
    fn connect(&self) -> meerkat_client::ConnectFuture<'_> {
        Box::pin(async move {
            self.attempts
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut opened = self.connector.connect().await?;
            opened.stream = Box::new(SilentReplies {
                inner: opened.stream,
                prefix: Vec::new(),
                remaining: None,
            });
            Ok(opened)
        })
    }
}

#[tokio::test]
async fn lost_peer_reply_is_unknown_and_never_blindly_resubmitted() {
    use meerkat_protocol::view::{
        ClientOperation as O, ClientReplyPayload as R, HostSettingsPatch,
    };
    let dir = tempfile::tempdir().unwrap();
    let options = client::options(dir.path());
    remote::HostIdentity::load_or_create(&remote::key_path(&options.config_dir)).unwrap();
    let key = DeviceKey::generate().unwrap();
    let device = DeviceStore::load(&remote::devices_path(&options.config_dir))
        .unwrap()
        .upsert_as(
            &key.public_key(),
            "loss-test",
            "",
            1,
            DeviceRole::Owner,
            ManagedDeviceKind::Desktop,
        )
        .unwrap();
    let host = meerkat_host::host::prepare(options).serve().unwrap();
    let cfg = || ConnectivityConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        ..Default::default()
    };
    let info = host.handle().enable_peer(cfg()).await.unwrap();
    let endpoint = Endpoint::bind(cfg(), SecretKey::from_bytes(&[81; 32]))
        .await
        .unwrap();
    let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let connector = LostReplies {
        attempts: attempts.clone(),
        connector: PeerConnector {
            endpoint: Arc::new(endpoint),
            address: info.address,
            binding: info.binding,
            credentials: RemoteCredentials {
                device_id: device.id,
                key,
                name: "test".into(),
            },
            capabilities: meerkat_protocol::connectivity::PeerCapabilities {
                max_frame_bytes: 1024 * 1024,
                max_bulk_streams: 0,
            },
        },
    };
    let client = meerkat_client::Client::connect_with(
        Arc::new(connector),
        meerkat_client::ClientOptions {
            request_timeout: std::time::Duration::from_millis(150),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let outcome = client
        .request(O::UpdateSettings {
            expected_revision: 1,
            patch: HostSettingsPatch {
                hide_claude_imports: Some(true),
                ..Default::default()
            },
        })
        .await;
    assert!(
        matches!(
            outcome,
            Err(meerkat_client::ClientError::OutcomeUnknown { .. })
        ),
        "{outcome:?}"
    );
    let handle = host.handle();
    let settings = tokio::task::spawn_blocking(move || {
        let owner = handle
            .connect(
                meerkat_host::application::Principal::LocalUser,
                meerkat_protocol::view::ClientProfile::Desktop,
            )
            .unwrap();
        client::ask(&owner, "verify-committed", O::ReadSettings)
    })
    .await
    .unwrap();
    let R::Settings(settings) = settings.payload else {
        panic!("settings expected")
    };
    assert!(settings.effective.hide_claude_imports);
    assert_eq!(settings.revision, 2, "exactly one commit");
    assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 1);
    client.close();
}

#[tokio::test]
async fn owner_command_during_quic_handshake_does_not_cancel_dial() {
    // Hold the server's first handshake flight until an owner command completes.
    // No sleeps or probabilistic command floods: both milestones are acknowledged.
    let dir = tempfile::tempdir().unwrap();
    let options = client::options(dir.path());
    remote::HostIdentity::load_or_create(&remote::key_path(&options.config_dir)).unwrap();
    let key = DeviceKey::generate().unwrap();
    let record = DeviceStore::load(&remote::devices_path(&options.config_dir))
        .unwrap()
        .upsert_as(
            &key.public_key(),
            "gated",
            "",
            1,
            DeviceRole::Owner,
            ManagedDeviceKind::Desktop,
        )
        .unwrap();
    let credentials = RemoteCredentials {
        key,
        device_id: record.id,
        name: "gated".into(),
    };
    let host = meerkat_host::host::prepare(options).serve().unwrap();
    let cfg = || ConnectivityConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        ..Default::default()
    };
    let info = host.handle().enable_peer(cfg()).await.unwrap();
    let host_address = info.address.direct_addrs[0];
    let proxy = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let proxy_address = proxy.local_addr().unwrap();
    let (seen, first_flight) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel();
    let forwarding = tokio::spawn(async move {
        let mut seen = Some(seen);
        let mut release = Some(released);
        let mut client = None;
        let mut packet = vec![0; 65536];
        loop {
            let (length, from) = proxy.recv_from(&mut packet).await.unwrap();
            if from == host_address {
                // Gate a QUIC long-header flight, not an earlier discovery/STUN packet.
                if length > 0 && packet[0] & 0x80 != 0 {
                    if let Some(seen) = seen.take() {
                        let _ = seen.send(());
                    }
                    if let Some(release) = release.take() {
                        release.await.unwrap();
                    }
                }
                if let Some(client) = client {
                    proxy.send_to(&packet[..length], client).await.unwrap();
                }
            } else {
                client = Some(from);
                proxy
                    .send_to(&packet[..length], host_address)
                    .await
                    .unwrap();
            }
        }
    });
    let endpoint = Endpoint::bind(cfg(), SecretKey::from_bytes(&[91; 32]))
        .await
        .unwrap();
    let mut address = info.address;
    address.direct_addrs = vec![proxy_address];
    let dialing = tokio::spawn(async move { endpoint.connect(address).await });
    tokio::time::timeout(std::time::Duration::from_secs(5), first_flight)
        .await
        .unwrap()
        .unwrap();
    host.handle().peer_invitation(None).await.unwrap();
    release.send(()).unwrap();
    let connection = tokio::time::timeout(std::time::Duration::from_secs(5), dialing)
        .await
        .unwrap()
        .unwrap();
    let connection = connection.expect("QUIC dial");
    let result = meerkat_client::peer::authenticate_peer(
        connection,
        &info.binding,
        &credentials,
        meerkat_protocol::connectivity::PeerCapabilities {
            max_frame_bytes: 1024 * 1024,
            max_bulk_streams: 0,
        },
    )
    .await;
    forwarding.abort();
    assert!(
        result.is_ok(),
        "owner command cancelled accepted handshake: {:?}",
        result.err()
    );
}

struct ReconnectGate {
    peer: PeerConnector,
    attempts: std::sync::atomic::AtomicUsize,
    resume: tokio::sync::Notify,
}
impl Connector for ReconnectGate {
    fn connect(&self) -> meerkat_client::ConnectFuture<'_> {
        Box::pin(async move {
            if self
                .attempts
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                != 0
            {
                self.resume.notified().await;
            }
            self.peer.connect().await
        })
    }
}

#[tokio::test]
async fn peer_resource_events_and_reconnect_resynchronize_watched_state() {
    use meerkat_protocol::view::{
        ClientOperation as O, ClientReplyPayload as R, GlobalResource, ProjectOperation,
        ResourceKey,
    };
    let dir = tempfile::tempdir().unwrap();
    let options = client::options(dir.path());
    remote::HostIdentity::load_or_create(&remote::key_path(&options.config_dir)).unwrap();
    let key = DeviceKey::generate().unwrap();
    let record = DeviceStore::load(&remote::devices_path(&options.config_dir))
        .unwrap()
        .upsert_as(
            &key.public_key(),
            "watch",
            "",
            1,
            DeviceRole::Owner,
            ManagedDeviceKind::Desktop,
        )
        .unwrap();
    let host = meerkat_host::host::prepare(options).serve().unwrap();
    let cfg = || ConnectivityConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        ..Default::default()
    };
    let info = host.handle().enable_peer(cfg()).await.unwrap();
    let endpoint = Endpoint::bind(cfg(), SecretKey::from_bytes(&[92; 32]))
        .await
        .unwrap();
    let connector = Arc::new(ReconnectGate {
        peer: PeerConnector {
            endpoint: Arc::new(endpoint),
            address: info.address,
            binding: info.binding,
            credentials: RemoteCredentials {
                key,
                device_id: record.id,
                name: "watch".into(),
            },
            capabilities: meerkat_protocol::connectivity::PeerCapabilities {
                max_frame_bytes: 1024 * 1024,
                max_bulk_streams: 0,
            },
        },
        attempts: Default::default(),
        resume: Default::default(),
    });
    let client = meerkat_client::Client::connect_with(connector.clone(), Default::default())
        .await
        .unwrap();
    let mut events = client.take_events().unwrap();
    let key = ResourceKey::Global(GlobalResource::Projects);
    client
        .watch(vec![(
            key.clone(),
            O::Projects(ProjectOperation::Read {
                cursor: None,
                limit: 10,
            }),
        )])
        .await
        .unwrap();
    async fn wait_count(
        client: &meerkat_client::Client,
        events: &mut meerkat_client::EventStream,
        key: &ResourceKey,
        expected: usize,
    ) -> u64 {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if let Some(cached) = client.cached(key)
                    && !cached.stale
                    && let R::Projects(page) = &*cached.payload
                    && page.projects.len() == expected
                {
                    return page.revision;
                }
                events.recv().await.expect("events open");
            }
        })
        .await
        .expect("watched projects did not refresh")
    }
    let baseline = wait_count(&client, &mut events, &key, 0).await;
    async fn add(host: &meerkat_host::host::Host, path: std::path::PathBuf) {
        std::fs::create_dir_all(&path).unwrap();
        let handle = host.handle();
        tokio::task::spawn_blocking(move || {
            let owner = handle
                .connect(
                    meerkat_host::application::Principal::LocalUser,
                    meerkat_protocol::view::ClientProfile::Desktop,
                )
                .unwrap();
            client::add_project(&owner, path.to_str().unwrap());
        })
        .await
        .unwrap();
    }
    add(&host, dir.path().join("first-project")).await;
    let first = wait_count(&client, &mut events, &key, 1).await;
    // Project revisions are content fingerprints, not a monotonic counter.
    assert_ne!(first, baseline, "resource delta refreshes current cache");
    client
        .peer_resources()
        .unwrap()
        .connection
        .close(b"test gap");
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !matches!(
            events.recv().await,
            Some(meerkat_client::ClientEvent::Disconnected { .. })
        ) {}
    })
    .await
    .unwrap();
    assert!(client.cached(&key).unwrap().stale);
    // The reconnect is gated: this publication definitely occurs while disconnected.
    add(&host, dir.path().join("missed-project")).await;
    connector.resume.notify_one();
    let restored = wait_count(&client, &mut events, &key, 2).await;
    assert_ne!(
        restored, first,
        "resubscribe and reread recover missed publication"
    );
    assert_eq!(
        connector.attempts.load(std::sync::atomic::Ordering::SeqCst),
        2
    );
    client.close();
}

#[tokio::test]
async fn authenticated_remote_welcome_includes_ports_from_the_live_peer_endpoint() {
    let dir = tempfile::tempdir().unwrap();
    let options = client::options(dir.path());
    remote::HostIdentity::load_or_create(&remote::key_path(&options.config_dir)).unwrap();
    let key = DeviceKey::generate().unwrap();
    let device = DeviceStore::load(&remote::devices_path(&options.config_dir))
        .unwrap()
        .upsert_as(
            &key.public_key(),
            "peer",
            "test",
            1,
            DeviceRole::Owner,
            ManagedDeviceKind::Desktop,
        )
        .unwrap();
    let host = meerkat_host::host::prepare(options).serve().unwrap();
    let (relay_server, cert) = meerkat_connectivity::test_support::relay().await;
    let relay: url::Url = format!("https://{}/", relay_server.https_addr().unwrap())
        .parse()
        .unwrap();
    // The QAD socket observes packets but never replies.
    let qad = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let port = std::num::NonZeroU16::new(qad.local_addr().unwrap().port()).unwrap();
    let info = host
        .handle()
        .enable_peer(ConnectivityConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            relay_urls: vec![relay.clone()],
            relay_qad_ports: std::collections::BTreeMap::from([(relay.clone(), port)]),
            test_relay_ca_der: Some(cert.as_ref().to_vec()),
            ..Default::default()
        })
        .await
        .unwrap();
    let endpoint = Endpoint::bind_client(
        ConnectivityConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            test_relay_ca_der: Some(cert.as_ref().to_vec()),
            ..Default::default()
        },
        SecretKey::from_bytes(&[62; 32]),
    )
    .await
    .unwrap();
    endpoint
        .add_relay_urls(std::slice::from_ref(&relay))
        .await
        .unwrap();
    let client_addr = endpoint.bound_addr();
    let mut address = info.address;
    address.relay_urls = vec![relay.clone()];
    let connector = PeerConnector {
        endpoint: Arc::new(endpoint),
        address,
        binding: info.binding,
        credentials: RemoteCredentials {
            device_id: device.id,
            key,
            name: "peer".into(),
        },
        capabilities: meerkat_protocol::connectivity::PeerCapabilities {
            max_frame_bytes: 1024 * 1024,
            max_bulk_streams: 0,
        },
    };
    let mut opened = connector.connect().await.unwrap();
    let hello = encode_frame(&pb::ClientMessage {
        kind: Some(pb::client_message::Kind::ServiceHello(pb::ServiceHello {
            request_id: "hello".into(),
            protocol_revision: ProtocolRevision::CURRENT.0,
            profile: pb::ClientProfile::Desktop as i32,
        })),
    });
    write_frame(&mut opened.stream, &hello).await.unwrap();
    let bytes = read_frame(&mut opened.stream).await.unwrap();
    let reply = pb::HostMessage::decode(decode_frame(&bytes).unwrap().as_slice()).unwrap();
    let Some(pb::host_message::Kind::ServiceWelcome(welcome)) = reply.kind else {
        panic!("expected authenticated welcome");
    };
    assert_eq!(
        welcome.relay_qad,
        Some(pb::RelayQadConfig {
            ports: vec![pb::RelayQadPort {
                relay_url: relay.to_string(),
                udp_port: port.get().into(),
            }],
        })
    );
    opened
        .resources
        .as_ref()
        .unwrap()
        .connection
        .close(b"raw handshake observed");
    drop(opened);
    let client = meerkat_client::Client::connect_with(Arc::new(connector), Default::default())
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(12), async {
        let mut packet = [0; 1500];
        loop {
            let (_, from) = qad.recv_from(&mut packet).await.unwrap();
            if from == client_addr {
                break;
            }
        }
    })
    .await
    .expect("authenticated client did not send a QAD probe");
    let reply = client
        .request(meerkat_protocol::view::ClientOperation::ReadSettings)
        .await
        .unwrap();
    assert!(matches!(
        reply.payload,
        meerkat_protocol::view::ClientReplyPayload::Settings(_)
    ));
    drop(client);
    relay_server.shutdown().await.unwrap();
}

#[tokio::test]
async fn remote_desktop_owner_reads_trusted_git_status_over_iroh() {
    use meerkat_protocol::view::{
        ClientOperation, ClientReplyPayload, ProjectOperation, WorkspaceOperation, WorkspaceReply,
    };

    let dir = tempfile::tempdir().unwrap();
    let options = client::options(dir.path());
    let repo = dir.path().join("repo");
    assert!(
        std::process::Command::new("git")
            .args(["init", "-q"])
            .arg(&repo)
            .status()
            .unwrap()
            .success()
    );
    let config_dir = options.config_dir.clone();
    meerkat_service_manager::trusted_directories::add(&config_dir, &repo).unwrap();
    remote::HostIdentity::load_or_create(&remote::key_path(&options.config_dir)).unwrap();
    let key = DeviceKey::generate().unwrap();
    let record = DeviceStore::load(&remote::devices_path(&options.config_dir))
        .unwrap()
        .upsert_as(
            &key.public_key(),
            "Git desktop",
            "",
            1,
            DeviceRole::Owner,
            ManagedDeviceKind::Desktop,
        )
        .unwrap();
    let host = meerkat_host::host::prepare(options).serve().unwrap();
    let config = || ConnectivityConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        ..Default::default()
    };
    let info = host.handle().enable_peer(config()).await.unwrap();
    let endpoint = Endpoint::bind(config(), SecretKey::from_bytes(&[89; 32]))
        .await
        .unwrap();
    let connector = PeerConnector {
        endpoint: Arc::new(endpoint),
        address: info.address,
        binding: info.binding,
        credentials: RemoteCredentials {
            key,
            device_id: record.id,
            name: "Git desktop".into(),
        },
        capabilities: meerkat_protocol::connectivity::PeerCapabilities {
            max_frame_bytes: meerkat_protocol::connectivity::MAX_FRAME_BYTES,
            max_bulk_streams: 0,
        },
    };
    let client = meerkat_client::Client::connect_with(Arc::new(connector), Default::default())
        .await
        .unwrap();
    let project = ClientOperation::Projects;
    let read = client
        .request(project(ProjectOperation::Read {
            cursor: None,
            limit: 10,
        }))
        .await
        .unwrap();
    let ClientReplyPayload::Projects(page) = read.payload else {
        panic!("expected project catalog")
    };
    let add = client
        .request(project(ProjectOperation::Add {
            path: repo.to_str().unwrap().into(),
            name: None,
            expected_revision: page.revision,
        }))
        .await
        .unwrap();
    let ClientReplyPayload::Projects(page) = add.payload else {
        panic!("could not register project")
    };
    std::fs::write(repo.join("peer.txt"), b"peer change").unwrap();
    let status_request = || {
        project(ProjectOperation::Workspace(WorkspaceOperation::Status {
            project_id: page.projects[0].id.clone(),
        }))
    };
    let reply = client.request(status_request()).await.unwrap();
    let ClientReplyPayload::Workspace(result) = reply.payload else {
        panic!("workspace operation refused: {:?}", reply.payload)
    };
    let WorkspaceReply::Status(status) = *result else {
        panic!("expected Git status")
    };
    assert_eq!(status.files.len(), 1);
    assert_eq!(status.files[0].path, "peer.txt");
    meerkat_service_manager::trusted_directories::remove(&config_dir, &repo).unwrap();
    let refused = client.request(status_request()).await.unwrap_err();
    assert!(
        matches!(refused, meerkat_client::ClientError::Failed { failure, .. } if failure.code == "workspace_git_failed")
    );
    client.close();
}
