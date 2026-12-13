use meerkat_client::{Connector, DeviceKey, PeerConnector, RemoteCredentials};
use meerkat_connectivity::{ConnectivityConfig, Endpoint, SecretKey};
use meerkat_host::remote::{self, devices::DeviceStore};
use meerkat_protocol::{
    decode_frame_ref, encode_frame,
    ipc::{read_frame, write_frame},
    v1 as pb,
    view::{DeviceRole, ManagedDeviceKind, ProtocolRevision},
};
use prost::Message;
use std::sync::Arc;
#[path = "support/client.rs"]
mod client;

#[tokio::test]
async fn mobile_profile_serves_existing_attention_and_control_instead_of_desktop_requests() {
    let f = fixture(false).await;
    let connector = &f.connector;
    let mut connected = connector.connect().await.unwrap();
    write_frame(
        &mut connected.stream,
        &encode_frame(&pb::ClientMessage {
            kind: Some(pb::client_message::Kind::ServiceHello(pb::ServiceHello {
                request_id: "mobile-hello".into(),
                profile: pb::ClientProfile::Mobile as i32,
                protocol_revision: ProtocolRevision::CURRENT.0,
            })),
        }),
    )
    .await
    .unwrap();
    let welcome = next(&mut connected.stream).await;
    assert!(
        matches!(welcome, pb::host_message::Kind::ServiceWelcome(w) if w.profile == pb::ClientProfile::Mobile as i32 && w.role == pb::DeviceRole::Controller as i32)
    );
    write_frame(
        &mut connected.stream,
        &encode_frame(&pb::ClientMessage {
            kind: Some(pb::client_message::Kind::Request(pb::Request {
                id: "attention".into(),
                kind: Some(pb::request::Kind::Attention(pb::AttentionRequest {
                    source_filter: None,
                })),
            })),
        }),
    )
    .await
    .unwrap();
    assert!(
        matches!(next(&mut connected.stream).await, pb::host_message::Kind::Reply(pb::Reply { id, result: Some(pb::reply::Result::Attention(_)), .. }) if id == "attention")
    );
}
async fn next(stream: &mut (impl tokio::io::AsyncRead + Unpin)) -> pb::host_message::Kind {
    let bytes = tokio::time::timeout(std::time::Duration::from_secs(10), read_frame(stream))
        .await
        .unwrap()
        .unwrap();
    pb::HostMessage::decode(decode_frame_ref(&bytes).unwrap())
        .unwrap()
        .kind
        .unwrap()
}

struct Fixture {
    _dir: tempfile::TempDir,
    host: meerkat_host::host::Host,
    connector: PeerConnector,
    #[cfg(unix)]
    project: String,
}
async fn fixture(runtime: bool) -> Fixture {
    #[cfg(not(unix))]
    assert!(!runtime, "the fake CLI uses a Unix executable script");
    let dir = tempfile::tempdir().unwrap();
    let options = client::options(dir.path());
    remote::HostIdentity::load_or_create(&remote::key_path(&options.config_dir)).unwrap();
    let key = DeviceKey::generate().unwrap();
    let device = DeviceStore::load(&remote::devices_path(&options.config_dir))
        .unwrap()
        .upsert_as(
            &key.public_key(),
            "mobile",
            "test",
            1,
            DeviceRole::Controller,
            ManagedDeviceKind::Mobile,
        )
        .unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    #[cfg(unix)]
    if runtime {
        let executable = runtime::fake_codex(dir.path());
        std::fs::write(project.join("mode"), "approval").unwrap();
        client::fixture_settings(executable)
            .save(&options.config_dir)
            .unwrap();
    }
    let host = meerkat_host::host::prepare(options).serve().unwrap();
    #[cfg(unix)]
    if runtime {
        let handle = host.handle();
        let project = project.to_string_lossy().into_owned();
        tokio::task::spawn_blocking(move || {
            let owner = handle
                .connect(
                    meerkat_host::application::Principal::LocalUser,
                    meerkat_protocol::view::ClientProfile::Desktop,
                )
                .unwrap();
            client::add_project(&owner, &project);
        })
        .await
        .unwrap();
    }
    let config = || ConnectivityConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        ..Default::default()
    };
    let info = host.handle().enable_peer(config()).await.unwrap();
    let endpoint = Endpoint::bind(config(), SecretKey::from_bytes(&[87; 32]))
        .await
        .unwrap();
    let connector = PeerConnector {
        endpoint: Arc::new(endpoint),
        address: info.address,
        binding: info.binding,
        credentials: RemoteCredentials {
            device_id: device.id,
            key,
            name: "mobile".into(),
        },
        capabilities: meerkat_protocol::connectivity::PeerCapabilities {
            max_frame_bytes: 1024 * 1024,
            max_bulk_streams: 2,
        },
    };
    Fixture {
        _dir: dir,
        host,
        connector,
        #[cfg(unix)]
        project: project.to_string_lossy().into_owned(),
    }
}
async fn established(f: &Fixture) -> (meerkat_client::Opened, pb::ServiceWelcome) {
    let mut c = f.connector.connect().await.unwrap();
    send(
        &mut c.stream,
        pb::client_message::Kind::ServiceHello(pb::ServiceHello {
            request_id: "hello".into(),
            profile: pb::ClientProfile::Mobile as i32,
            protocol_revision: ProtocolRevision::CURRENT.0,
        }),
    )
    .await;
    let pb::host_message::Kind::ServiceWelcome(welcome) = next(&mut c.stream).await else {
        panic!("welcome")
    };
    assert_eq!(
        welcome.identity.as_ref().unwrap().host_id,
        f.connector.binding.host_id
    );
    assert!(welcome.host_name.as_ref().is_some_and(|s| !s.is_empty()));
    (c, welcome)
}
async fn send(s: &mut (impl tokio::io::AsyncWrite + Unpin), kind: pb::client_message::Kind) {
    write_frame(s, &encode_frame(&pb::ClientMessage { kind: Some(kind) }))
        .await
        .unwrap();
}
async fn mobile(
    s: &mut meerkat_client::BoxTransport,
    id: &str,
    kind: pb::request::Kind,
) -> pb::reply::Result {
    send(
        s,
        pb::client_message::Kind::Request(pb::Request {
            id: id.into(),
            kind: Some(kind),
        }),
    )
    .await;
    loop {
        match next(s).await {
            pb::host_message::Kind::Reply(r) if r.id == id => return r.result.unwrap(),
            pb::host_message::Kind::Updates(_) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
}
#[cfg(unix)]
async fn control(
    s: &mut meerkat_client::BoxTransport,
    id: &str,
    kind: pb::control_request::Kind,
) -> pb::control_reply::Kind {
    let pb::reply::Result::Control(r) = mobile(
        s,
        id,
        pb::request::Kind::Control(pb::ControlRequest { kind: Some(kind) }),
    )
    .await
    else {
        panic!("control reply")
    };
    r.kind.unwrap()
}
#[cfg(unix)]
async fn snapshot(s: &mut meerkat_client::BoxTransport, session: &str) -> pb::Snapshot {
    let pb::control_reply::Kind::Conversation(r) = control(
        s,
        "read",
        pb::control_request::Kind::Conversation(pb::Conversation {
            provider: pb::Provider::Codex as i32,
            session_id: session.into(),
            since: None,
        }),
    )
    .await
    else {
        panic!("snapshot")
    };
    r
}
#[cfg(unix)]
async fn until(
    s: &mut meerkat_client::BoxTransport,
    session: &str,
    done: impl Fn(&pb::Snapshot) -> bool,
) -> pb::Snapshot {
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            let r = snapshot(s, session).await;
            if done(&r) {
                return r;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap()
}
#[cfg(unix)]
#[path = "support/peer_mobile_runtime.rs"]
mod runtime;
#[cfg(unix)]
#[tokio::test]
async fn mobile_creates_reads_approves_and_interrupts_the_real_owner_session() {
    use meerkat_host::remote::control::Change;
    let f = fixture(true).await;
    let (mut c, welcome) = established(&f).await;
    let pb::control_reply::Kind::Options(options) = control(
        &mut c.stream,
        "options",
        pb::control_request::Kind::Options(pb::Options {}),
    )
    .await
    else {
        panic!("options")
    };
    assert_eq!(options.epoch, welcome.identity.unwrap().epoch);
    let changed = Change::Create {
        id: "create".into(),
        epoch: options.epoch.clone(),
        project: f.project.clone(),
        provider: "codex".into(),
        text: "first".into(),
        permission: None,
        model: None,
        effort: None,
        attachments: Vec::new(),
        worktree: false,
        place: Default::default(),
    };
    let pb::reply::Result::Control(created) = mobile(
        &mut c.stream,
        "create",
        pb::request::Kind::Control(changed.to_pb()),
    )
    .await
    else {
        panic!("created")
    };
    let Some(pb::control_reply::Kind::Receipt(receipt)) = created.kind else {
        panic!("{created:?}")
    };
    let session = receipt.snapshot.unwrap().session.unwrap().session_id;
    let pending = until(&mut c.stream, &session, |r| !r.pending.is_empty())
        .await
        .pending[0]
        .id
        .clone();
    let r = control(
        &mut c.stream,
        "approve",
        pb::control_request::Kind::Respond(pb::Respond {
            id: "approve".into(),
            epoch: options.epoch.clone(),
            provider: pb::Provider::Codex as i32,
            session_id: session.clone(),
            pending_id: pending,
            operation: pb::Operation::Approve as i32,
            review_token: None,
            feedback: None,
            answers: Vec::new(),
        }),
    )
    .await;
    assert!(matches!(r, pb::control_reply::Kind::Receipt(_)), "{r:?}");
    until(&mut c.stream, &session, |r| {
        r.pending.is_empty() && r.running
    })
    .await;
    let r = control(
        &mut c.stream,
        "interrupt",
        pb::control_request::Kind::Interrupt(pb::Interrupt {
            id: "interrupt".into(),
            epoch: options.epoch,
            provider: pb::Provider::Codex as i32,
            session_id: session.clone(),
        }),
    )
    .await;
    assert!(matches!(r, pb::control_reply::Kind::Receipt(_)), "{r:?}");
    let stopped = until(&mut c.stream, &session, |r| !r.running).await;
    assert!(stopped.pending.is_empty());
    assert!(matches!(
        mobile(
            &mut c.stream,
            "list",
            pb::request::Kind::Catalog(pb::CatalogRequest {
                source_filter: None,
                kind: Some(pb::catalog_request::Kind::Sessions(pb::SessionsRequest {
                    offset: 0,
                    limit: Some(50)
                }))
            })
        )
        .await,
        pb::reply::Result::Catalog(_)
    ));
}
#[tokio::test]
async fn mobile_rejects_desktop_and_retired_handshakes_without_losing_control() {
    use meerkat_protocol::view::{ClientOperation, ClientRequest};
    let f = fixture(false).await;
    let (mut c, welcome) = established(&f).await;
    send(
        &mut c.stream,
        pb::client_message::Kind::DesktopRequest(
            ClientRequest {
                id: "settings".into(),
                epoch: None,
                operation: ClientOperation::ReadSettings,
            }
            .into(),
        ),
    )
    .await;
    assert!(
        matches!(next(&mut c.stream).await, pb::host_message::Kind::DesktopReply(pb::DesktopReply { result: Some(pb::desktop_reply::Result::Failure(pb::Failure { code, .. })), .. }) if code == "unsupported")
    );
    send(
        &mut c.stream,
        pb::client_message::Kind::ServiceHello(pb::ServiceHello {
            request_id: "again".into(),
            protocol_revision: ProtocolRevision::CURRENT.0,
            profile: pb::ClientProfile::Desktop as i32,
        }),
    )
    .await;
    assert!(
        matches!(next(&mut c.stream).await, pb::host_message::Kind::Error(pb::ConnectionError { code, .. }) if code == "unsupported")
    );
    // The retired ClientMessage tags 2 and 3 used to hold Hello and Auth.
    for body in [vec![0x12, 0], vec![0x1a, 0]] {
        write_frame(
            &mut c.stream,
            &pb::Frame {
                compression: 0,
                body,
            }
            .encode_to_vec(),
        )
        .await
        .unwrap();
        assert!(
            matches!(next(&mut c.stream).await, pb::host_message::Kind::Error(pb::ConnectionError { code, .. }) if code == "unsupported")
        );
    }
    let r = mobile(
        &mut c.stream,
        "wrong-epoch",
        pb::request::Kind::Control(pb::ControlRequest {
            kind: Some(pb::control_request::Kind::Interrupt(pb::Interrupt {
                id: "wrong-epoch".into(),
                epoch: "stale".into(),
                provider: pb::Provider::Codex as i32,
                session_id: "missing".into(),
            })),
        }),
    )
    .await;
    // Request-level epoch refusal, followed by a normal read on the same control stream.
    assert!(matches!(r, pb::reply::Result::Error(code) if code == "host_restarted"));
    let _ = welcome;
    assert!(matches!(
        mobile(
            &mut c.stream,
            "attention",
            pb::request::Kind::Attention(pb::AttentionRequest {
                source_filter: None,
            })
        )
        .await,
        pb::reply::Result::Attention(_)
    ));
}

#[tokio::test]
async fn mobile_resource_grant_uses_registered_arc_and_control_survives_stream_cancel() {
    use meerkat_connectivity::{
        attachment,
        budget::{ConnectionBudget, GlobalControlBudget},
    };
    use meerkat_protocol::view::{ClientOperation, ClientRequest, Epoch, ResourceTransfer};
    let f = fixture(false).await;
    let (mut c, welcome) = established(&f).await;
    let epoch = welcome.identity.unwrap().epoch;
    let request = |id: &str, epoch: &str| ClientRequest {
        id: id.into(),
        epoch: Some(Epoch::new(epoch).unwrap()),
        operation: ClientOperation::ResourceTransfer(ResourceTransfer::Prepare(Box::new(
            pb::DesktopPrepareTransfer {
                transfer_id: id.into(),
                offset: 0,
                length: 8,
                resource: Some(pb::desktop_prepare_transfer::Resource::Upload(
                    pb::DesktopTransferUpload {
                        upload_id: id.into(),
                        media_type: "image/png".into(),
                        total_bytes: 8,
                        sha256: vec![42; 32],
                    },
                )),
            },
        ))),
    };
    send(
        &mut c.stream,
        pb::client_message::Kind::DesktopRequest(request("stale", "stale").into()),
    )
    .await;
    assert!(
        matches!(next(&mut c.stream).await, pb::host_message::Kind::DesktopReply(pb::DesktopReply { result: Some(pb::desktop_reply::Result::Failure(pb::Failure { code, .. })), .. }) if code == "host_restarted")
    );
    send(
        &mut c.stream,
        pb::client_message::Kind::DesktopRequest(request("mobile-upload", &epoch).into()),
    )
    .await;
    let pb::host_message::Kind::DesktopReply(pb::DesktopReply {
        result: Some(pb::desktop_reply::Result::ResourcePrepared(prepared)),
        ..
    }) = next(&mut c.stream).await
    else {
        panic!("grant")
    };
    let grant = prepared.grant.unwrap();
    assert_eq!(grant.epoch, epoch);
    let resource = c.resources.as_ref().unwrap();
    let budget = ConnectionBudget::new(
        GlobalControlBudget::isolated_for_test(),
        resource.capabilities,
    )
    .unwrap();
    let stream = resource.connection.open_bi().await.unwrap();
    attachment::write(&stream, &budget, &attachment::preface(&grant))
        .await
        .unwrap();
    attachment::write(
        &stream,
        &budget,
        &pb::PeerAttachmentFrame {
            body: Some(pb::peer_attachment_frame::Body::Chunk(
                pb::PeerAttachmentChunk {
                    offset: 0,
                    data: vec![1, 2, 3, 4],
                },
            )),
        },
    )
    .await
    .unwrap();
    let ack: meerkat_connectivity::budget::Accounted<pb::PeerAttachmentFrame> =
        attachment::read(&stream, &budget).await.unwrap();
    assert!(
        matches!(
            ack.value.body,
            Some(pb::peer_attachment_frame::Body::Ack(
                pb::PeerAttachmentAck { next_offset: 4, .. }
            ))
        ),
        "same registered resource context must claim grant"
    );
    stream.cancel();
    assert!(matches!(
        mobile(
            &mut c.stream,
            "after-cancel",
            pb::request::Kind::Attention(pb::AttentionRequest {
                source_filter: None,
            })
        )
        .await,
        pb::reply::Result::Attention(_)
    ));
    let connection = resource.connection.clone();
    drop(c);
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !connection.is_closed() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn mobile_replacement_revocation_and_wrong_profile_preserve_other_connections() {
    let f = fixture(false).await;
    let (first, _) = established(&f).await;
    let old = first.resources.as_ref().unwrap().connection.clone();
    let (mut second, _) = established(&f).await;
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !old.is_closed() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(matches!(
        mobile(
            &mut second.stream,
            "still-here",
            pb::request::Kind::Attention(pb::AttentionRequest {
                source_filter: None,
            })
        )
        .await,
        pb::reply::Result::Attention(_)
    ));
    let handle = f.host.handle();
    let device = f.connector.credentials.device_id.clone();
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
        let R::Devices(devices) = client::ask(
            &owner,
            "devices",
            O::Remote(RemoteOperation::ReadDevices {
                cursor: None,
                limit: 50,
            }),
        )
        .payload
        else {
            panic!("devices")
        };
        let r = client::ask(
            &owner,
            "revoke",
            O::Remote(RemoteOperation::RevokeDevice {
                device_id: device,
                expected_revision: devices.revision,
            }),
        );
        assert!(!matches!(r.payload, R::Failure(_)));
    })
    .await
    .unwrap();
    let revoked = second.resources.as_ref().unwrap().connection.clone();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !revoked.is_closed() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(f.connector.connect().await.is_err());
    let g = fixture(false).await;
    let mut wrong = g.connector.connect().await.unwrap();
    send(
        &mut wrong.stream,
        pb::client_message::Kind::ServiceHello(pb::ServiceHello {
            request_id: "wrong".into(),
            protocol_revision: ProtocolRevision::CURRENT.0,
            profile: pb::ClientProfile::Unspecified as i32,
        }),
    )
    .await;
    assert!(
        matches!(next(&mut wrong.stream).await, pb::host_message::Kind::Error(pb::ConnectionError { code, .. }) if code == "unsupported_profile")
    );
}

#[tokio::test]
async fn mobile_unknown_and_unreadable_requests_keep_their_ids_and_control_remains_usable() {
    let f = fixture(false).await;
    let (mut c, _) = established(&f).await;
    // A Request with id "old-relay" and the retired tag 11 (RelayInfo).
    write_frame(
        &mut c.stream,
        &pb::Frame {
            compression: 0,
            body: b"\x22\x0d\x0a\x09old-relay\x5a\x00".to_vec(),
        }
        .encode_to_vec(),
    )
    .await
    .unwrap();
    assert!(
        matches!(next(&mut c.stream).await, pb::host_message::Kind::Reply(pb::Reply { id, result: Some(pb::reply::Result::Error(code)), .. }) if id == "old-relay" && code == "unsupported")
    );
    for (id, kind) in [
        ("unknown", None),
        (
            "unreadable-control",
            Some(pb::request::Kind::Control(pb::ControlRequest {
                kind: None,
            })),
        ),
        (
            "unreadable-catalog",
            Some(pb::request::Kind::Catalog(pb::CatalogRequest {
                source_filter: None,
                kind: None,
            })),
        ),
    ] {
        send(
            &mut c.stream,
            pb::client_message::Kind::Request(pb::Request {
                id: id.into(),
                kind,
            }),
        )
        .await;
        assert!(
            matches!(next(&mut c.stream).await, pb::host_message::Kind::Reply(pb::Reply { id: reply, result: Some(pb::reply::Result::Error(code)), .. }) if reply == id && code == "unsupported")
        );
    }
    assert!(matches!(
        mobile(
            &mut c.stream,
            "still-control",
            pb::request::Kind::Attention(pb::AttentionRequest {
                source_filter: None,
            })
        )
        .await,
        pb::reply::Result::Attention(_)
    ));
}
