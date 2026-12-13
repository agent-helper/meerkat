use meerkat_client::{
    Client, ClientOptions, DeviceKey, PeerConnector, PreparedAttachment, RemoteCredentials,
};
use meerkat_connectivity::{ConnectivityConfig, Endpoint, SecretKey};
use meerkat_host::remote::{self, devices::DeviceStore};
use meerkat_protocol::{
    v1 as pb,
    view::{
        ClientOperation as O, ClientReplyPayload as R, DeviceRole, ManagedDeviceKind,
        ResourceTransfer,
    },
};
use std::{sync::Arc, time::Duration};
#[path = "support/client.rs"]
mod support;
struct Fixture {
    _dir: tempfile::TempDir,
    _host: meerkat_host::host::Host,
    connector: PeerConnector,
    client: Client,
}
impl Fixture {
    async fn new() -> Self {
        Self::with_image(None).await
    }
    async fn with_image(image: Option<&[u8]>) -> Self {
        Self::with_history(image, None).await
    }
    async fn with_history(image: Option<&[u8]>, text: Option<&str>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let options = support::options(dir.path());
        remote::HostIdentity::load_or_create(&remote::key_path(&options.config_dir)).unwrap();
        if image.is_some() || text.is_some() {
            use base64::Engine as _;
            let agents = dir.path().join("agents");
            let project = dir.path().join("project");
            std::fs::create_dir_all(&project).unwrap();
            let project_key: String = project
                .to_string_lossy()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .collect();
            let folder = agents.join("projects").join(project_key);
            std::fs::create_dir_all(&folder).unwrap();
            let mut content =
                vec![serde_json::json!({"type":"text","text":text.unwrap_or("photo")})];
            if let Some(image) = image {
                content.push(serde_json::json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":base64::engine::general_purpose::STANDARD.encode(image)}}));
            }
            let row = serde_json::json!({"type":"user","uuid":"message","parentUuid":null,"sessionId":SESSION,"cwd":project,
                "message":{"content":content}});
            std::fs::write(folder.join(format!("{SESSION}.jsonl")), format!("{row}\n")).unwrap();
            std::fs::create_dir_all(agents.join("sessions")).unwrap();
            let pid = std::process::id();
            std::fs::write(agents.join(format!("sessions/{pid}.json")), serde_json::json!({"pid":pid,"sessionId":SESSION,"cwd":project,"status":"busy","entrypoint":"cli"}).to_string()).unwrap();
        }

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
        let config = || ConnectivityConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        };
        let info = host.handle().enable_peer(config()).await.unwrap();
        let connector = PeerConnector {
            endpoint: Arc::new(
                Endpoint::bind(config(), SecretKey::generate())
                    .await
                    .unwrap(),
            ),
            address: info.address,
            binding: info.binding,
            credentials: RemoteCredentials {
                device_id: device.id,
                key,
                name: "peer".into(),
            },
            capabilities: meerkat_protocol::connectivity::PeerCapabilities {
                max_frame_bytes: 1024 * 1024,
                max_bulk_streams: 4,
            },
        };
        let client = Client::connect_with(Arc::new(connector.clone()), ClientOptions::default())
            .await
            .unwrap();
        Self {
            _dir: dir,
            _host: host,
            connector,
            client,
        }
    }
}
fn png() -> Vec<u8> {
    let mut seed = 7u64;
    let image = image::RgbImage::from_fn(300, 300, |_, _| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        image::Rgb([seed as u8, (seed >> 8) as u8, (seed >> 16) as u8])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}
fn prepare(bytes: &[u8], transfer: &str, upload: &str, offset: u64) -> pb::DesktopPrepareTransfer {
    pb::DesktopPrepareTransfer {
        transfer_id: transfer.into(),
        offset,
        length: bytes.len() as u64 - offset,
        resource: Some(pb::desktop_prepare_transfer::Resource::Upload(
            pb::DesktopTransferUpload {
                upload_id: upload.into(),
                media_type: "image/png".into(),
                total_bytes: bytes.len() as u64,
                sha256: ring::digest::digest(&ring::digest::SHA256, bytes)
                    .as_ref()
                    .into(),
            },
        )),
    }
}
#[tokio::test]
async fn real_authorized_upload_is_validated_and_completed_staging_is_reused() {
    let f = Fixture::new().await;
    let bytes = png();
    let prepared = f
        .client
        .prepare_attachment(prepare(&bytes, "transfer", "upload", 0))
        .await
        .unwrap();
    let stream = f.client.open_attachment(&prepared).await.unwrap();
    let uploaded = tokio::time::timeout(Duration::from_secs(10), stream.upload(&bytes))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(uploaded.next_offset, bytes.len() as u64);
    assert!(uploaded.photo.is_some());
    let again = f
        .client
        .prepare_attachment(prepare(&bytes, "again", "upload", 0))
        .await
        .unwrap();
    assert!(matches!(again, PreparedAttachment::Complete(ref complete) if complete == &uploaded));
    assert!(matches!(
        f.client.request(O::ReadSettings).await.unwrap().payload,
        R::Settings(_)
    ));
}
#[tokio::test]
async fn cancelled_stream_does_not_close_control_and_stale_connection_grant_is_rejected() {
    let f = Fixture::new().await;
    let bytes = png();
    let prepared = f
        .client
        .prepare_attachment(prepare(&bytes, "cancel", "upload", 0))
        .await
        .unwrap();
    let stream = f.client.open_attachment(&prepared).await.unwrap();
    stream.cancel();
    drop(stream);
    assert!(matches!(
        f.client.request(O::ReadSettings).await.unwrap().payload,
        R::Settings(_)
    ));
    f.client
        .request(O::ResourceTransfer(ResourceTransfer::Cancel {
            transfer_id: "cancel".into(),
        }))
        .await
        .unwrap();
    let replacement = Client::connect_with(Arc::new(f.connector.clone()), ClientOptions::default())
        .await
        .unwrap();
    assert!(replacement.open_attachment(&prepared).await.is_err());
    let prepared = replacement
        .prepare_attachment(prepare(&bytes, "new", "upload", 0))
        .await
        .unwrap();
    let stream = replacement.open_attachment(&prepared).await.unwrap();
    let network = replacement.peer_resources().unwrap().connection;
    replacement.close();
    tokio::time::timeout(Duration::from_secs(2), async {
        while !network.is_closed() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(stream.upload(&bytes).await.is_err());
    f.client.close();
}

const SESSION: &str = "0b5e7a1c-0000-4000-8000-00000000c0de";
#[tokio::test]
async fn real_authorized_history_image_download_pins_the_snapshot_and_checks_digest() {
    use meerkat_protocol::view::{Provider, SessionAddress};
    let bytes = png();
    let image_id = meerkat_presentation::images::Image::from_bytes(bytes.clone().into()).id;
    let f = Fixture::with_image(Some(&bytes)).await;
    let session = SessionAddress::new(Provider::Claude, SESSION).unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let reply = f.client.request(O::ReadSnapshot { source_filter: Default::default(),  cursor: None, limit: 200 }).await.unwrap();
            if matches!(reply.payload, R::Snapshot(ref snapshot) if snapshot.sessions.iter().any(|s| s.address == session)) { break; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();
    let prepared = f
        .client
        .prepare_attachment(pb::DesktopPrepareTransfer {
            transfer_id: "download".into(),
            offset: 0,
            length: bytes.len() as u64,
            resource: Some(pb::desktop_prepare_transfer::Resource::Image(
                pb::DesktopReadImage {
                    session: Some(session.into()),
                    image_id,
                },
            )),
        })
        .await
        .unwrap();
    std::fs::remove_dir_all(f._dir.path().join("agents/projects")).unwrap();
    let stream = f.client.open_attachment(&prepared).await.unwrap();
    let downloaded = tokio::time::timeout(Duration::from_secs(10), stream.download())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(downloaded.value, bytes);
    let budget = f.client.peer_resources().unwrap().budget;
    assert!(budget.snapshot().bulk_receive_bytes >= downloaded.value.capacity() as u32);
    drop(downloaded);
    assert_eq!(budget.snapshot().bulk_receive_bytes, 0);
}

fn descriptor(prepared: &PreparedAttachment) -> pb::DesktopResourcePrepared {
    let PreparedAttachment::Ready { descriptor, .. } = prepared else {
        panic!("grant expected")
    };
    *descriptor.clone()
}
#[tokio::test]
async fn truncated_upload_never_succeeds_and_new_transfer_resumes_only_committed_chunks() {
    use meerkat_connectivity::attachment;
    use pb::peer_attachment_frame::Body;
    let f = Fixture::new().await;
    let bytes = png();
    let prepared = f
        .client
        .prepare_attachment(prepare(&bytes, "partial", "upload", 0))
        .await
        .unwrap();
    let grant = descriptor(&prepared).grant.unwrap();
    let resources = f.client.peer_resources().unwrap();
    let stream = resources.connection.open_bi().await.unwrap();
    attachment::write(&stream, &resources.budget, &attachment::preface(&grant))
        .await
        .unwrap();
    attachment::write(
        &stream,
        &resources.budget,
        &pb::PeerAttachmentFrame {
            body: Some(Body::Chunk(pb::PeerAttachmentChunk {
                offset: 0,
                data: bytes[..65536].to_vec(),
            })),
        },
    )
    .await
    .unwrap();
    let ack = attachment::read::<pb::PeerAttachmentFrame>(&stream, &resources.budget)
        .await
        .unwrap();
    assert!(matches!(ack.value.body, Some(Body::Ack(ref ack)) if ack.next_offset == 65536));
    stream.finish().await.unwrap();
    assert!(
        attachment::read::<pb::PeerAttachmentFrame>(&stream, &resources.budget)
            .await
            .is_err(),
        "EOF before all bytes is not a terminal result"
    );
    let resumed = f
        .client
        .prepare_attachment(prepare(&bytes, "resume", "upload", 0))
        .await
        .unwrap();
    assert_eq!(descriptor(&resumed).grant.unwrap().offset, 65536);
    let uploaded = f
        .client
        .open_attachment(&resumed)
        .await
        .unwrap()
        .upload(&bytes[65536..])
        .await
        .unwrap();
    assert_eq!(uploaded.next_offset, bytes.len() as u64);
}
#[tokio::test]
async fn unknown_purpose_wrong_range_and_replayed_grants_fail_without_poisoning_control() {
    use meerkat_connectivity::attachment;
    let f = Fixture::new().await;
    let bytes = png();
    let prepared = f
        .client
        .prepare_attachment(prepare(&bytes, "abuse", "upload", 0))
        .await
        .unwrap();
    let grant = descriptor(&prepared).grant.unwrap();
    let resources = f.client.peer_resources().unwrap();
    for variant in 0..3 {
        let mut preface = attachment::preface(&grant);
        match variant {
            0 => preface.kind = 99,
            1 => preface.length += 1,
            _ => preface.resource_id.push('x'),
        }
        let stream = resources.connection.open_bi().await.unwrap();
        attachment::write(&stream, &resources.budget, &preface)
            .await
            .unwrap();
        assert!(stream.read_exact(&mut [0; 1]).await.is_err());
        assert!(matches!(
            f.client.request(O::ReadSettings).await.unwrap().payload,
            R::Settings(_)
        ));
    }
    let uploaded = f
        .client
        .open_attachment(&prepared)
        .await
        .unwrap()
        .upload(&bytes)
        .await
        .unwrap();
    assert!(uploaded.photo.is_some());
    let stream = f.client.open_attachment(&prepared).await.unwrap();
    assert!(stream.upload(&bytes).await.is_err());
}
#[tokio::test]
async fn an_attachment_preface_before_authentication_is_rejected() {
    use prost::Message;
    let f = Fixture::new().await;
    let endpoint = Endpoint::bind(
        ConnectivityConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        },
        SecretKey::generate(),
    )
    .await
    .unwrap();
    let peer = endpoint.connect(f.connector.address.clone()).await.unwrap();
    let stream = peer.open_bi().await.unwrap();
    let message = pb::PeerStreamPreface {
        version: 1,
        kind: pb::PeerStreamKind::Attachment as i32,
        transfer_id: "not-authenticated".into(),
        ..Default::default()
    }
    .encode_to_vec();
    let mut bytes = (message.len() as u32).to_be_bytes().to_vec();
    bytes.extend(message);
    stream.write_all(&bytes).await.unwrap();
    let _ = stream.finish().await;
    tokio::time::timeout(Duration::from_secs(2), async {
        while !peer.is_closed() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(matches!(
        f.client.request(O::ReadSettings).await.unwrap().payload,
        R::Settings(_)
    ));
}

#[tokio::test]
async fn synthetic_allocated_bulk_queue_pressure_leaves_control_and_revocation_responsive() {
    use meerkat_connectivity::{attachment, budget::SendClass};
    use meerkat_protocol::view::{ClientProfile, ClientRequest, RemoteOperation};
    let f = Fixture::new().await;
    let bytes = png();
    let prepared = f
        .client
        .prepare_attachment(prepare(&bytes, "pressure", "upload", 0))
        .await
        .unwrap();
    let resources = f.client.peer_resources().unwrap();
    let stream = resources.connection.open_bi().await.unwrap();
    attachment::write(
        &stream,
        &resources.budget,
        &attachment::preface(&descriptor(&prepared).grant.unwrap()),
    )
    .await
    .unwrap();
    // A deliberately synthetic transport backlog, since four ordinary photos cannot
    // reach seven MiB. Each queued owner has a real allocated 64-KiB buffer and permit.
    let mut queued = Vec::new();
    for _ in 0..112 {
        let permit = resources
            .budget
            .acquire_send(SendClass::Bulk, 65536)
            .await
            .unwrap();
        queued.push((vec![7u8; 65536], permit));
    }
    let allocated: usize = queued.iter().map(|(bytes, _)| bytes.capacity()).sum();
    assert_eq!(allocated, 7 * 1024 * 1024);
    assert_eq!(
        resources.budget.snapshot().send_bulk_bytes as usize,
        allocated
    );
    let mut blocked = Box::pin(resources.budget.acquire_send(SendClass::Bulk, 1));
    assert!(futures_util::poll!(blocked.as_mut()).is_pending());
    let reply = tokio::time::timeout(Duration::from_secs(3), f.client.request(O::ReadSettings))
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(reply.payload, R::Settings(_)));
    let page = f
        .client
        .request(O::Remote(RemoteOperation::ReadDevices {
            cursor: None,
            limit: 50,
        }))
        .await
        .unwrap();
    let R::Devices(page) = page.payload else {
        panic!("devices")
    };
    let handle = f._host.handle();
    let owner = tokio::task::spawn_blocking(move || {
        handle
            .connect(
                meerkat_host::application::Principal::LocalUser,
                ClientProfile::Desktop,
            )
            .unwrap()
    })
    .await
    .unwrap();
    let reply = owner.request(ClientRequest {
        id: "revoke-pressure".into(),
        epoch: Some(f.client.welcome().unwrap().identity.epoch),
        operation: O::Remote(RemoteOperation::RevokeDevice {
            device_id: f.connector.credentials.device_id.clone(),
            expected_revision: page.revision,
        }),
    });
    assert!(!matches!(reply.await.unwrap().payload, R::Failure(_)));
    tokio::time::timeout(Duration::from_secs(3), async {
        while !resources.connection.is_closed() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(stream.read_exact(&mut [0; 1]).await.is_err());
    drop(blocked);
    drop(queued);
    assert_eq!(resources.budget.snapshot().send_bulk_bytes, 0);
    f.client.close();
}

#[tokio::test]
async fn oversized_preface_is_rejected_from_prefix_before_waiting_for_body() {
    let f = Fixture::new().await;
    let resources = f.client.peer_resources().unwrap();
    let stream = resources.connection.open_bi().await.unwrap();
    stream.write_all(&65537u32.to_be_bytes()).await.unwrap();
    let result = tokio::time::timeout(Duration::from_secs(1), stream.read_exact(&mut [0; 1])).await;
    assert!(
        matches!(result, Ok(Err(_))),
        "preface metadata must use 64-KiB ceiling, not the chunk envelope ceiling"
    );
}

#[tokio::test]
async fn fresh_explicit_begin_round_trips_and_keeps_the_control_connection() {
    use meerkat_protocol::view::AttachmentOperation;
    let f = Fixture::new().await;
    let result = f
        .client
        .request(O::Attachments(AttachmentOperation::Begin {
            upload_id: "fresh-begin".into(),
            media_type: "image/png".into(),
            bytes: 123,
            sha256: "a".repeat(64),
        }))
        .await
        .expect("fresh Begin must pass the typed client decoder");
    let R::AttachmentUpload(result) = result.payload else {
        panic!("Begin result")
    };
    assert_eq!(result.next_offset, 0);
    assert!(result.photo.is_none());
    assert!(matches!(
        f.client.request(O::ReadSettings).await.unwrap().payload,
        R::Settings(_)
    ));
}

#[tokio::test]
async fn real_peer_refuses_large_history_in_the_owner_and_keeps_control_connected() {
    use meerkat_protocol::view::{Provider, SessionAddress};
    let text = "x".repeat(8 * 1024 * 1024);
    let f = Fixture::with_history(None, Some(&text)).await;
    let session = SessionAddress::new(Provider::Claude, SESSION).unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let reply = f.client.request(O::ReadSnapshot { source_filter: Default::default(),  cursor: None, limit: 200 }).await.unwrap();
            if matches!(reply.payload, R::Snapshot(ref s) if s.sessions.iter().any(|s| s.address == session)) { break; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();
    let reply = tokio::time::timeout(
        Duration::from_secs(10),
        f.client.request(O::ReadConversation {
            session,
            before: None,
            limit: 100,
        }),
    )
    .await
    .unwrap();
    assert!(
        matches!(reply, Err(meerkat_client::ClientError::Failed { ref failure, .. }) if failure.code == "resource_limit"),
        "must receive an owner refusal, not a connection error after final encoding: {reply:?}"
    );
    assert!(matches!(
        f.client.request(O::ReadSettings).await.unwrap().payload,
        R::Settings(_)
    ));
}
