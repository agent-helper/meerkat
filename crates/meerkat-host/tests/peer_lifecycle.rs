//! Admission/cancellation/replacement regressions ported from the old remote runtime.
#[path = "support/client.rs"]
mod client;
use meerkat_client::{Connector, DeviceKey, PeerConnector, RemoteCredentials};
use meerkat_connectivity::{ConnectivityConfig, Endpoint, SecretKey};
use meerkat_host::remote::{self, devices::DeviceStore};
use meerkat_protocol::view::{DeviceRole, ManagedDeviceKind};
use std::{sync::Arc, time::Duration};

struct Fixture {
    remote: remote::RemoteHandle,
    _host: meerkat_host::host::Host,
    _dir: tempfile::TempDir,
    connector: PeerConnector,
    other: RemoteCredentials,
}
async fn fixture() -> Fixture {
    fixture_with_control(None).await
}
async fn fixture_with_control(control: Option<remote::control::Handler>) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let options = client::options(dir.path());
    remote::HostIdentity::load_or_create(&remote::key_path(&options.config_dir)).unwrap();
    let mut store = DeviceStore::load(&remote::devices_path(&options.config_dir)).unwrap();
    let mut credentials = Vec::new();
    for name in ["original", "other"] {
        let key = DeviceKey::generate().unwrap();
        let device = store
            .upsert_as(
                &key.public_key(),
                name,
                "test",
                1,
                DeviceRole::Owner,
                ManagedDeviceKind::Desktop,
            )
            .unwrap();
        credentials.push(RemoteCredentials {
            device_id: device.id,
            key,
            name: name.into(),
        });
    }
    let config_dir = options.config_dir.clone();
    let host = meerkat_host::host::prepare(options).serve().unwrap();
    let mut remote_options = remote::RemoteOptions::new(config_dir, "Lifecycle".into());
    remote_options.dispatcher = Some(host.handle());
    remote_options.max_connections = 1;
    remote_options.control = control;
    let remote = remote::spawn(remote_options, |_| {}).unwrap();
    let info = remote.enable_peer(config()).await.unwrap();
    let endpoint = Arc::new(
        Endpoint::bind(config(), SecretKey::generate())
            .await
            .unwrap(),
    );
    let connector = PeerConnector {
        endpoint,
        address: info.address,
        binding: info.binding,
        credentials: credentials.remove(0),
        capabilities: meerkat_protocol::connectivity::PeerCapabilities {
            max_frame_bytes: meerkat_protocol::connectivity::MAX_FRAME_BYTES,
            max_bulk_streams: 0,
        },
    };
    Fixture {
        remote,
        _host: host,
        _dir: dir,
        connector,
        other: credentials.remove(0),
    }
}
fn config() -> ConnectivityConfig {
    ConnectivityConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        ..Default::default()
    }
}
#[tokio::test]
async fn capacity_allows_only_authenticated_same_device_replacement_and_bounds_pending_peers() {
    let f = fixture().await;
    let first = f.connector.connect().await.unwrap();
    let good = first.resources.as_ref().unwrap().connection.clone();
    let mut wrong = f.connector.clone();
    wrong.credentials.key = DeviceKey::generate().unwrap();
    assert!(wrong.connect().await.is_err());
    assert!(
        !good.is_closed(),
        "wrong proof cannot displace a good session at capacity"
    );
    let replacement = f
        .connector
        .connect()
        .await
        .expect("valid replacement must authenticate at capacity");
    tokio::time::timeout(Duration::from_secs(2), async {
        while !good.is_closed() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let current = replacement.resources.as_ref().unwrap().connection.clone();
    let mut other = f.connector.clone();
    other.credentials = f.other.clone();
    assert!(
        other.connect().await.is_err(),
        "another device must not exceed active capacity"
    );
    assert!(!current.is_closed());
    let silent = f
        .connector
        .endpoint
        .connect(f.connector.address.clone())
        .await
        .unwrap();
    let stream = silent.open_bi().await.unwrap();
    use meerkat_protocol::v1 as pb;
    meerkat_connectivity::handshake::write_control(
        &stream,
        &pb::PeerControl {
            body: Some(pb::peer_control::Body::Hello(pb::PeerHello {
                version: 1,
                capabilities: Some(pb::PeerCapabilities {
                    max_frame_bytes: meerkat_protocol::connectivity::MAX_FRAME_BYTES,
                    max_bulk_streams: 0,
                }),
            })),
        },
    )
    .await
    .unwrap();
    let challenge = meerkat_connectivity::handshake::read_control(&stream)
        .await
        .unwrap();
    assert!(matches!(
        challenge.body,
        Some(pb::peer_control::Body::Challenge(_))
    ));
    // The server has granted this pending slot, but it has no device proof.
    assert!(
        f.connector.connect().await.is_err(),
        "pending admission must be bounded"
    );
    assert!(!current.is_closed());
    silent.close(b"cancel pending handshake");
    let recovered = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Ok(opened) = f.connector.connect().await {
                break opened;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("cancel must return pending admission");
    assert!(!recovered.resources.as_ref().unwrap().connection.is_closed());
    drop(replacement);
}

#[tokio::test]
async fn disable_cancels_pairing_and_all_peer_streams_without_replacing_saved_identity() {
    let f = fixture().await;
    let first = f.connector.connect().await.unwrap();
    let good = first.resources.as_ref().unwrap().connection.clone();
    let endpoint = f.connector.binding.endpoint_id;
    f.remote.send(remote::RemoteCommand::StartPairing);
    f.remote.send(remote::RemoteCommand::CancelPairing);
    f.remote.send(remote::RemoteCommand::Disable);
    tokio::time::timeout(Duration::from_secs(2), async {
        while !good.is_closed() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let info = f.remote.enable_peer(config()).await.unwrap();
    assert_eq!(info.binding.endpoint_id, endpoint);
    assert_eq!(
        info.binding.host_public_key,
        f.connector.binding.host_public_key
    );
    let mut again = f.connector.clone();
    again.address = info.address;
    again.binding = info.binding;
    assert!(
        again.connect().await.is_ok(),
        "disable retains original grant"
    );
}

#[tokio::test]
async fn pending_authentication_deadline_returns_its_admission_without_evicting_good_connection() {
    let f = fixture().await;
    let opened = f.connector.connect().await.unwrap();
    let good = opened.resources.as_ref().unwrap().connection.clone();
    let mut opened = opened;
    phone::send(
        &mut opened.stream,
        &phone::client(phone::pb::client_message::Kind::ServiceHello(
            phone::pb::ServiceHello {
                request_id: "live-service".into(),
                profile: phone::pb::ClientProfile::Desktop as i32,
                protocol_revision: meerkat_protocol::view::ProtocolRevision::CURRENT.0,
            },
        )),
    )
    .await;
    assert!(matches!(
        phone::kind(&phone::recv(&mut opened.stream).await),
        Some(phone::Host::ServiceWelcome(_))
    ));

    let silent = f
        .connector
        .endpoint
        .connect(f.connector.address.clone())
        .await
        .unwrap();
    tokio::time::timeout(
        Duration::from_secs(meerkat_protocol::connectivity::AUTH_TIMEOUT_SECS + 3),
        async {
            while !silent.is_closed() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        },
    )
    .await
    .expect("pre-auth deadline must close silent peer");
    assert!(!good.is_closed());
    assert!(
        f.connector.connect().await.is_ok(),
        "timeout must release admission for same-device replacement"
    );
}

#[path = "support/phone.rs"]
mod phone;
#[tokio::test]
async fn large_unicode_control_message_roundtrips_over_authenticated_peer_mobile_service() {
    use remote::control::{Change, Handler, Request};
    let f = fixture_with_control(Some(Handler::new(|job| {
        let Request::Change(Change::Send { text, .. }) = &job.request else {
            panic!("send request")
        };
        let text = text.clone();
        job.finish(phone::pb::control_reply::Kind::Receipt(
            phone::pb::Receipt {
                snapshot: Some(phone::pb::Snapshot {
                    notice: Some(text),
                    ..Default::default()
                }),
                result: phone::pb::ReceiptResult::Accepted as i32,
                ..Default::default()
            },
        ));
    })))
    .await;
    let mut c = f.connector.connect().await.unwrap();
    phone::send(
        &mut c.stream,
        &phone::client(phone::pb::client_message::Kind::ServiceHello(
            phone::pb::ServiceHello {
                request_id: "hello".into(),
                profile: phone::pb::ClientProfile::Mobile as i32,
                protocol_revision: meerkat_protocol::view::ProtocolRevision::CURRENT.0,
            },
        )),
    )
    .await;
    assert!(matches!(
        phone::kind(&phone::recv(&mut c.stream).await),
        Some(phone::Host::ServiceWelcome(_))
    ));
    let text = "中文🙂\\\"".repeat(100000);
    phone::send(
        &mut c.stream,
        &phone::control(
            "large",
            &Change::Send {
                id: "prompt".into(),
                epoch: "epoch".into(),
                provider: "codex".into(),
                session_id: "thread".into(),
                text: text.clone(),
                attachments: vec![],
            },
        ),
    )
    .await;
    let Some(phone::Host::Reply(reply)) = phone::kind(&phone::recv(&mut c.stream).await).cloned()
    else {
        panic!("reply")
    };
    assert_eq!(phone::receipt(&reply).snapshot.unwrap().notice, Some(text));
}
