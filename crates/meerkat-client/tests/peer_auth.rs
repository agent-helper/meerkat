use meerkat_client::{
    ClientError, CredentialStore,
    peer::{authenticate_peer, pair_peer, pair_peer_from_code},
};
use meerkat_connectivity::{
    ConnectivityConfig, Endpoint, PeerConnection, SecretKey,
    identity::{decode_p256_spki, encode_p256_spki},
    pairing_link::{PairingCode, PeerHostRecord},
};
use meerkat_host::remote::{
    HostIdentity,
    devices::DeviceStore,
    peer::{auth::PeerAuthority, pairing::InvitationBook},
};
use meerkat_protocol::{connectivity::PeerCapabilities, view::DeviceRole};
use std::{sync::Mutex, time::Instant};

struct Authority {
    store: Mutex<DeviceStore>,
    invites: InvitationBook,
}
impl PeerAuthority for Authority {
    async fn device_key(&self, id: &str) -> Option<[u8; 65]> {
        let store = self.store.lock().unwrap();
        decode_p256_spki(&store.find(id)?.public_key)
    }
    async fn commit_authenticated(
        &self,
        id: &str,
        key: &[u8; 65],
        _connection: &PeerConnection,
    ) -> Option<DeviceRole> {
        let store = self.store.lock().unwrap();
        let device = store.find(id)?;
        (decode_p256_spki(&device.public_key) == Some(*key)).then_some(device.role)
    }
    async fn pair_device(
        &self,
        invitation: &[u8; meerkat_protocol::connectivity::INVITATION_BYTES],
        key: &[u8; 65],
        name: &str,
        _connection: &PeerConnection,
    ) -> Option<(String, DeviceRole)> {
        let role = self.invites.consume(invitation, Instant::now())?;
        let public = encode_p256_spki(key);
        let device = self
            .store
            .lock()
            .unwrap()
            .upsert_as(
                &public,
                name,
                "test",
                1,
                role,
                meerkat_protocol::view::ManagedDeviceKind::Desktop,
            )
            .ok()?;
        Some((device.id, device.role))
    }
}
#[derive(Default)]
struct Store(Mutex<Option<Vec<u8>>>);
impl CredentialStore for Store {
    fn load(&self, _: &str) -> Result<Option<Vec<u8>>, ClientError> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn add(&self, _: &str, key: &[u8]) -> Result<bool, ClientError> {
        let mut slot = self.0.lock().unwrap();
        if slot.is_some() {
            return Ok(false);
        }
        *slot = Some(key.to_vec());
        Ok(true)
    }
}
async fn endpoints() -> (Endpoint, Endpoint) {
    let cfg = || ConnectivityConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        ..Default::default()
    };
    (
        Endpoint::bind(cfg(), SecretKey::from_bytes(&[41; 32]))
            .await
            .unwrap(),
        Endpoint::bind(cfg(), SecretKey::from_bytes(&[42; 32]))
            .await
            .unwrap(),
    )
}
#[tokio::test]
async fn pair_then_authenticate_and_revoke_with_the_same_device_store() {
    let (host, client) = endpoints().await;
    let dir = tempfile::tempdir().unwrap();
    let identity = HostIdentity::load_or_create(&dir.path().join("key.pem")).unwrap();
    let binding = identity.peer_binding("host", host.id(), 1).unwrap();
    let devices_path = dir.path().join("devices.json");
    let authority = Authority {
        store: Mutex::new(DeviceStore::load(&devices_path).unwrap()),
        invites: Default::default(),
    };
    let invitation = authority
        .invites
        .issue(DeviceRole::Controller, Instant::now())
        .unwrap();
    let keys = Store::default();
    let (a, b) = tokio::join!(client.connect(host.address()), host.accept());
    let (server, paired) = tokio::join!(
        meerkat_host::remote::peer::auth::authenticate_peer(b.unwrap(), &binding, &authority),
        pair_peer(
            a.unwrap(),
            &binding,
            invitation.as_bytes(),
            "desktop",
            &keys,
            "peer-key"
        )
    );
    let paired = paired.unwrap();
    assert!(
        !paired.peer.connection.is_closed(),
        "successful pairing closed its connection"
    );
    let server = server.unwrap();
    assert_eq!(paired.credentials.device_id, server.device_id);
    assert!(keys.load("peer-key").unwrap().is_some());
    let credentials = paired.credentials;
    drop((paired.peer, server));
    *authority.store.lock().unwrap() = DeviceStore::load(&devices_path).unwrap();
    for revoked in [false, true] {
        if revoked {
            authority
                .store
                .lock()
                .unwrap()
                .remove(&credentials.device_id)
                .unwrap();
        }
        let (a, b) = tokio::join!(client.connect(host.address()), host.accept());
        let (server, client) = tokio::join!(
            meerkat_host::remote::peer::auth::authenticate_peer(b.unwrap(), &binding, &authority),
            authenticate_peer(
                a.unwrap(),
                &binding,
                &credentials,
                PeerCapabilities {
                    max_frame_bytes: 1048576,
                    max_bulk_streams: 2
                }
            )
        );
        assert_eq!(server.is_ok(), !revoked);
        assert_eq!(client.is_ok(), !revoked);
        if revoked {
            assert!(matches!(client, Err(ClientError::Unauthorized(_))));
        }
    }
}
#[tokio::test]
async fn compact_pairing_rejects_wrong_binding_before_spending_invitation() {
    let (host, client) = endpoints().await;
    let dir = tempfile::tempdir().unwrap();
    let identity = HostIdentity::load_or_create(&dir.path().join("key.pem")).unwrap();
    let binding = identity.peer_binding("host", host.id(), 2).unwrap();
    let old = identity.peer_binding("host", host.id(), 1).unwrap();
    let different = HostIdentity::load_or_create(&dir.path().join("different.pem"))
        .unwrap()
        .peer_binding("host", host.id(), 1)
        .unwrap();
    let authority = Authority {
        store: Mutex::new(DeviceStore::load(&dir.path().join("devices.json")).unwrap()),
        invites: Default::default(),
    };
    let invitation = authority
        .invites
        .issue(DeviceRole::Controller, Instant::now())
        .unwrap();
    let code = |binding| {
        PairingCode::new(
            binding,
            vec![],
            vec!["https://relay.example/".parse().unwrap()],
            *invitation.as_bytes(),
        )
        .unwrap()
    };
    let expected = code(&binding);
    let saved = PeerHostRecord::from_verified_binding(different, expected.candidates()).unwrap();
    let keys = Store::default();
    for (code, known) in [(code(&old), &[][..]), (expected.clone(), &[saved][..])] {
        let (a, b) = tokio::join!(client.connect(host.address()), host.accept());
        let (server, paired) = tokio::join!(
            meerkat_host::remote::peer::auth::authenticate_peer(b.unwrap(), &binding, &authority),
            pair_peer_from_code(a.unwrap(), &code, known, "desktop", &keys, "peer-key"),
        );
        assert!(server.is_err());
        assert!(matches!(paired, Err(ClientError::Unauthorized(_))));
    }
    let (a, b) = tokio::join!(client.connect(host.address()), host.accept());
    let (server, paired) = tokio::join!(
        meerkat_host::remote::peer::auth::authenticate_peer(b.unwrap(), &binding, &authority),
        pair_peer_from_code(a.unwrap(), &expected, &[], "desktop", &keys, "peer-key"),
    );
    assert!(
        server.is_ok(),
        "both rejections must leave the invitation available"
    );
    assert_eq!(paired.unwrap().binding, binding);
}

#[tokio::test]
async fn secret_store_failure_sends_no_pairing_message() {
    struct Failing;
    impl CredentialStore for Failing {
        fn load(&self, _: &str) -> Result<Option<Vec<u8>>, ClientError> {
            Ok(None)
        }
        fn add(&self, _: &str, _: &[u8]) -> Result<bool, ClientError> {
            Err(ClientError::Connect("store unavailable".into()))
        }
    }
    let (host, client) = endpoints().await;
    let dir = tempfile::tempdir().unwrap();
    let binding = HostIdentity::load_or_create(&dir.path().join("key.pem"))
        .unwrap()
        .peer_binding("host", host.id(), 1)
        .unwrap();
    let (a, b) = tokio::join!(client.connect(host.address()), host.accept());
    let retained = a.unwrap();
    assert!(
        pair_peer(
            retained.clone(),
            &binding,
            &[1; 16],
            "desktop",
            &Failing,
            "peer-key"
        )
        .await
        .is_err()
    );
    assert!(
        retained.is_closed(),
        "store failure retained a live connection"
    );
    let result = tokio::time::timeout(std::time::Duration::from_secs(1), b.unwrap().accept_bi())
        .await
        .expect("Host must observe early pairing connection close");
    assert!(result.is_err(), "credential failure sent a pairing stream");
}

#[tokio::test]
async fn invalid_pairing_name_closes_retained_connection_without_sending_a_message() {
    let (host, client) = endpoints().await;
    let dir = tempfile::tempdir().unwrap();
    let binding = HostIdentity::load_or_create(&dir.path().join("key.pem"))
        .unwrap()
        .peer_binding("host", host.id(), 1)
        .unwrap();
    for name in [String::new(), "a".repeat(257), "界".repeat(86)] {
        let (a, b) = tokio::join!(client.connect(host.address()), host.accept());
        let retained = a.unwrap();
        let store = Store::default();
        let result = pair_peer(
            retained.clone(),
            &binding,
            &[1; 16],
            &name,
            &store,
            "peer-key",
        )
        .await;
        assert!(matches!(result, Err(ClientError::Protocol(_))));
        assert!(
            retained.is_closed(),
            "invalid name retained a live connection"
        );
        assert!(
            store.load("peer-key").unwrap().is_none(),
            "invalid name created credentials"
        );
        let result =
            tokio::time::timeout(std::time::Duration::from_secs(1), b.unwrap().accept_bi())
                .await
                .expect("Host must observe early pairing connection close");
        assert!(result.is_err(), "invalid name sent a pairing stream");
    }
}

#[tokio::test]
async fn replaced_business_binding_and_old_revision_receive_no_device_proof() {
    use meerkat_connectivity::handshake::{read_control, write_control};
    use meerkat_protocol::v1::{self as pb, peer_control::Body};
    let (host, client) = endpoints().await;
    let dir = tempfile::tempdir().unwrap();
    let identity = HostIdentity::load_or_create(&dir.path().join("key.pem")).unwrap();
    let trusted = identity.peer_binding("host", host.id(), 2).unwrap();
    let other = HostIdentity::load_or_create(&dir.path().join("other.pem")).unwrap();
    let credentials = meerkat_client::RemoteCredentials {
        device_id: "device".into(),
        key: meerkat_client::DeviceKey::generate().unwrap(),
        name: "desktop".into(),
    };
    for fake in [
        identity.peer_binding("host", host.id(), 1).unwrap(),
        other.peer_binding("host", host.id(), 2).unwrap(),
    ] {
        let (a, b) = tokio::join!(client.connect(host.address()), host.accept());
        let b = b.unwrap();
        let server = async {
            let stream = b.accept_bi().await.unwrap();
            assert!(matches!(
                read_control(&stream).await.unwrap().body,
                Some(Body::Hello(_))
            ));
            write_control(
                &stream,
                &pb::PeerControl {
                    body: Some(Body::Challenge(pb::PeerChallenge {
                        nonce: vec![1; 32],
                        connection_id: vec![2; 32],
                        binding: Some((&fake).into()),
                        capabilities: Some(pb::PeerCapabilities {
                            max_frame_bytes: 1048576,
                            max_bulk_streams: 2,
                        }),
                        version: 1,
                    })),
                },
            )
            .await
            .unwrap();
            assert!(
                read_control(&stream).await.is_err(),
                "untrusted Host received a device proof"
            );
        };
        let ((), client) = tokio::join!(
            server,
            authenticate_peer(
                a.unwrap(),
                &trusted,
                &credentials,
                PeerCapabilities {
                    max_frame_bytes: 1048576,
                    max_bulk_streams: 2
                }
            )
        );
        assert!(matches!(client, Err(ClientError::Unauthorized(_))));
    }
}

#[test]
fn network_identity_is_persistent_and_malformed_secrets_are_not_replaced() {
    let store = Store::default();
    let first = meerkat_client::peer::load_network_key(&store, "endpoint").unwrap();
    let second = meerkat_client::peer::load_network_key(&store, "endpoint").unwrap();
    assert_eq!(first.public(), second.public());
    *store.0.lock().unwrap() = Some(vec![1; 31]);
    assert!(meerkat_client::peer::load_network_key(&store, "endpoint").is_err());
    assert_eq!(store.load("endpoint").unwrap().unwrap().len(), 31);
}
