use meerkat_client::{Connector, DeviceKey, PeerConnector, RemoteCredentials};
use meerkat_connectivity::{ConnectivityConfig, Endpoint, SecretKey};
use meerkat_host::remote::{
    self,
    devices::{Device, DeviceStore},
};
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

struct Fixture {
    _dir: tempfile::TempDir,
    _host: meerkat_host::host::Host,
    path: std::path::PathBuf,
    connector: PeerConnector,
    original: Device,
}
async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let options = client::options(dir.path());
    remote::HostIdentity::load_or_create(&remote::key_path(&options.config_dir)).unwrap();
    let path = remote::devices_path(&options.config_dir);
    let key = DeviceKey::generate().unwrap();
    let mut store = DeviceStore::load(&path).unwrap();
    let device = store
        .upsert_as(
            &key.public_key(),
            "unclassified client",
            "known model",
            1,
            DeviceRole::Owner,
            ManagedDeviceKind::Desktop,
        )
        .unwrap();
    store.rename(&device.id, "my alias").unwrap();
    let original = store.find(&device.id).unwrap().clone();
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
            device_id: device.id,
            key,
            name: "ignored reconnect name".into(),
        },
        capabilities: meerkat_protocol::connectivity::PeerCapabilities {
            max_frame_bytes: 1048576,
            max_bulk_streams: 0,
        },
    };
    Fixture {
        _dir: dir,
        _host: host,
        path,
        connector,
        original,
    }
}
fn saved(f: &Fixture) -> Device {
    DeviceStore::load(&f.path)
        .unwrap()
        .find(&f.original.id)
        .unwrap()
        .clone()
}
async fn service(c: &mut meerkat_client::Opened, profile: i32) -> pb::host_message::Kind {
    write_frame(
        &mut c.stream,
        &encode_frame(&pb::ClientMessage {
            kind: Some(pb::client_message::Kind::ServiceHello(pb::ServiceHello {
                request_id: "metadata".into(),
                profile,
                protocol_revision: ProtocolRevision::CURRENT.0,
            })),
        }),
    )
    .await
    .unwrap();
    let bytes = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        read_frame(&mut c.stream),
    )
    .await
    .unwrap()
    .unwrap();
    pb::HostMessage::decode(decode_frame_ref(&bytes).unwrap())
        .unwrap()
        .kind
        .unwrap()
}

#[tokio::test]
async fn saved_credential_reconnect_persists_time_before_replacing_connection() {
    let f = fixture().await;
    let _opened = f.connector.connect().await.unwrap();
    let mut expected = f.original.clone();
    let actual = saved(&f);
    assert!(
        actual.last_connected_at.unwrap() > 1,
        "successful proof must persist a fresh connection time"
    );
    expected.last_connected_at = actual.last_connected_at;
    assert_eq!(
        actual, expected,
        "identity, role, alias, model and pairing time must survive"
    );
}

#[tokio::test]
async fn mobile_service_corrects_legacy_kind_and_desktop_service_stays_desktop() {
    for (profile, kind) in [
        (pb::ClientProfile::Mobile, ManagedDeviceKind::Mobile),
        (pb::ClientProfile::Desktop, ManagedDeviceKind::Desktop),
    ] {
        let f = fixture().await;
        let mut c = f.connector.connect().await.unwrap();
        assert!(matches!(
            service(&mut c, profile as i32).await,
            pb::host_message::Kind::ServiceWelcome(_)
        ));
        let mut expected = f.original.clone();
        let actual = saved(&f);
        expected.last_connected_at = actual.last_connected_at;
        expected.kind = kind;
        assert_eq!(actual, expected);
    }
}

#[tokio::test]
async fn failed_reconnect_save_keeps_good_connection_and_persisted_metadata() {
    let f = fixture().await;
    let mut first = f.connector.connect().await.unwrap();
    assert!(matches!(
        service(&mut first, pb::ClientProfile::Desktop as i32).await,
        pb::host_message::Kind::ServiceWelcome(_)
    ));
    let before = saved(&f);
    let backup = f.path.with_extension("backup");
    std::fs::rename(&f.path, &backup).unwrap();
    std::fs::create_dir(&f.path).unwrap();
    assert!(
        f.connector.connect().await.is_err(),
        "authentication must fail if timestamp cannot be saved"
    );
    assert!(
        !first.resources.as_ref().unwrap().connection.is_closed(),
        "failed save must not close good connection"
    );
    std::fs::remove_dir(&f.path).unwrap();
    std::fs::rename(backup, &f.path).unwrap();
    assert_eq!(saved(&f), before);
}

#[tokio::test]
async fn invalid_proof_cannot_update_metadata_or_close_good_connection() {
    let f = fixture().await;
    let first = f.connector.connect().await.unwrap();
    let before = saved(&f);
    let mut wrong = f.connector.clone();
    wrong.credentials.key = DeviceKey::generate().unwrap();
    assert!(wrong.connect().await.is_err());
    assert_eq!(saved(&f), before);
    assert!(!first.resources.as_ref().unwrap().connection.is_closed());
}

#[tokio::test]
async fn newly_paired_mobile_service_is_classified_without_guessing_name_or_model() {
    struct Memory(std::sync::Mutex<Option<Vec<u8>>>);
    impl meerkat_client::CredentialStore for Memory {
        fn load(&self, _: &str) -> Result<Option<Vec<u8>>, meerkat_client::ClientError> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn add(&self, _: &str, bytes: &[u8]) -> Result<bool, meerkat_client::ClientError> {
            *self.0.lock().unwrap() = Some(bytes.to_vec());
            Ok(true)
        }
    }
    let f = fixture().await;
    let invitation = f
        ._host
        .handle()
        .peer_invitation(Some(DeviceRole::Controller))
        .await
        .unwrap()
        .unwrap();
    let network = f
        .connector
        .endpoint
        .connect(f.connector.address.clone())
        .await
        .unwrap();
    let paired = meerkat_client::peer::pair_peer(
        network,
        &f.connector.binding,
        invitation.as_bytes(),
        "Workstation",
        &Memory(Default::default()),
        "metadata",
    )
    .await
    .unwrap();
    let stream = meerkat_connectivity::control::into_stream(
        paired.peer.connection,
        paired.peer.control,
        paired.peer.capabilities.max_frame_bytes,
    )
    .unwrap();
    let mut opened = meerkat_client::Opened::from(Box::new(stream) as meerkat_client::BoxTransport);
    assert!(matches!(
        service(&mut opened, pb::ClientProfile::Mobile as i32).await,
        pb::host_message::Kind::ServiceWelcome(_)
    ));
    let store = DeviceStore::load(&f.path).unwrap();
    let actual = store.find(&paired.credentials.device_id).unwrap();
    assert_eq!(actual.kind, ManagedDeviceKind::Mobile);
    assert_eq!(actual.name, "Workstation");
    assert_eq!(actual.model, "", "the protocol provides no physical model");
    assert_eq!(actual.role, DeviceRole::Controller);
}

#[tokio::test]
async fn profile_save_failure_refuses_welcome_and_keeps_previous_kind() {
    let f = fixture().await;
    let mut c = f.connector.connect().await.unwrap();
    let before = saved(&f);
    let backup = f.path.with_extension("backup");
    std::fs::rename(&f.path, &backup).unwrap();
    std::fs::create_dir(&f.path).unwrap();
    assert!(
        matches!(service(&mut c, pb::ClientProfile::Mobile as i32).await,
        pb::host_message::Kind::Error(pb::ConnectionError {code, ..}) if code == "reconnect_not_saved")
    );
    std::fs::remove_dir(&f.path).unwrap();
    std::fs::rename(backup, &f.path).unwrap();
    assert_eq!(saved(&f), before);
}
