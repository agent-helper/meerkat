use meerkat_host::remote::peer::pairing::InvitationBook;
use meerkat_protocol::view::DeviceRole;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[test]
fn invitations_are_expiring_single_use_and_host_chooses_role() {
    let book = InvitationBook::default();
    let now = Instant::now();
    let secret = book.issue(DeviceRole::Controller, now).unwrap();
    assert_eq!(
        book.consume(secret.as_bytes(), now),
        Some(DeviceRole::Controller)
    );
    assert_eq!(book.consume(secret.as_bytes(), now), None);
    let expired = book.issue(DeviceRole::Owner, now).unwrap();
    assert_eq!(
        book.consume(expired.as_bytes(), now + Duration::from_secs(300)),
        None
    );
    let old = book.issue(DeviceRole::Owner, now).unwrap();
    let current = book.issue(DeviceRole::Controller, now).unwrap();
    assert_eq!(book.consume(old.as_bytes(), now), None);
    assert_eq!(
        book.consume(current.as_bytes(), now),
        Some(DeviceRole::Controller)
    );
}

#[test]
fn simultaneous_invitation_consumers_cannot_pair_twice() {
    let book = Arc::new(InvitationBook::default());
    let now = Instant::now();
    let secret = *book.issue(DeviceRole::Controller, now).unwrap().as_bytes();
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let book = book.clone();
            std::thread::spawn(move || book.consume(&secret, now).is_some())
        })
        .collect();
    assert_eq!(
        threads
            .into_iter()
            .map(|t| usize::from(t.join().unwrap()))
            .sum::<usize>(),
        1
    );
}

#[test]
fn network_binding_uses_the_existing_host_business_identity() {
    use meerkat_connectivity::{SecretKey, identity::verify_peer_binding};
    use meerkat_host::remote::HostIdentity;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("key.pem");
    let identity = HostIdentity::load_or_create(&path).unwrap();
    let endpoint = SecretKey::from_bytes(&[21; 32]).public();
    let binding = identity.peer_binding("host-stable", endpoint, 1).unwrap();
    verify_peer_binding(
        &binding,
        &binding.host_public_key,
        "host-stable",
        endpoint,
        1,
    )
    .unwrap();
    let pem = std::fs::read_to_string(path).unwrap();
    let saved = rcgen::KeyPair::from_pem(&pem).unwrap();
    assert_eq!(saved.public_key_raw(), binding.host_public_key);
}

#[tokio::test]
async fn invalid_proof_never_replaces_an_authenticated_connection() {
    use meerkat_connectivity::{
        ConnectivityConfig, Endpoint, PeerConnection, SecretKey,
        handshake::{read_control, write_control},
    };
    use meerkat_host::remote::{
        HostIdentity,
        peer::auth::{PeerAuthority, authenticate_peer},
    };
    use meerkat_protocol::v1::{self as pb, peer_control::Body};
    use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
    use std::sync::Mutex;
    struct Authority {
        key: [u8; 65],
        active: Mutex<Option<PeerConnection>>,
    }
    impl PeerAuthority for Authority {
        async fn device_key(&self, id: &str) -> Option<[u8; 65]> {
            (id == "device").then_some(self.key)
        }
        async fn commit_authenticated(
            &self,
            id: &str,
            key: &[u8; 65],
            connection: &PeerConnection,
        ) -> Option<DeviceRole> {
            if id != "device" || *key != self.key {
                return None;
            }
            if let Some(old) = self.active.lock().unwrap().replace(connection.clone()) {
                old.close(b"replaced");
            }
            Some(DeviceRole::Controller)
        }
    }
    let rng = ring::rand::SystemRandom::new();
    let der = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    let key =
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, der.as_ref(), &rng).unwrap();
    let authority = Authority {
        key: key.public_key().as_ref().try_into().unwrap(),
        active: Mutex::new(None),
    };
    let cfg = || ConnectivityConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        ..Default::default()
    };
    let host = Endpoint::bind(cfg(), SecretKey::from_bytes(&[31; 32]))
        .await
        .unwrap();
    let client = Endpoint::bind(cfg(), SecretKey::from_bytes(&[32; 32]))
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let identity = HostIdentity::load_or_create(&dir.path().join("key.pem")).unwrap();
    let binding = identity.peer_binding("host", host.id(), 1).unwrap();
    let mut old = None;
    for valid in [true, false] {
        let (a, b) = tokio::join!(client.connect(host.address()), host.accept());
        let (a, b) = (a.unwrap(), b.unwrap());
        let client_side = async {
            let stream = a.open_bi().await.unwrap();
            write_control(
                &stream,
                &pb::PeerControl {
                    body: Some(Body::Hello(pb::PeerHello {
                        version: 1,
                        capabilities: Some(pb::PeerCapabilities {
                            max_frame_bytes: 1048576,
                            max_bulk_streams: 2,
                        }),
                    })),
                },
            )
            .await
            .unwrap();
            let Some(Body::Challenge(challenge)) = read_control(&stream).await.unwrap().body else {
                panic!("challenge expected");
            };
            let data = meerkat_protocol::connectivity::auth_transcript(
                host.id().as_bytes(),
                client.id().as_bytes(),
                &challenge.nonce.try_into().unwrap(),
                &a.exporter().unwrap(),
                &challenge.connection_id.try_into().unwrap(),
                "device",
                meerkat_protocol::connectivity::PeerCapabilities {
                    max_frame_bytes: 1048576,
                    max_bulk_streams: 2,
                },
            );
            let signature = if valid {
                key.sign(&rng, &data).unwrap().as_ref().to_vec()
            } else {
                vec![0; 64]
            };
            write_control(
                &stream,
                &pb::PeerControl {
                    body: Some(Body::Authenticate(pb::PeerAuthenticate {
                        device_id: "device".into(),
                        signature,
                    })),
                },
            )
            .await
            .unwrap();
            let reply = read_control(&stream).await;
            if valid {
                assert!(matches!(reply.unwrap().body, Some(Body::Authenticated(_))));
            }
            (a, stream)
        };
        let (server, client_side) =
            tokio::join!(authenticate_peer(b, &binding, &authority), client_side);
        if valid {
            assert!(server.is_ok());
            old = Some((server.unwrap(), client_side));
        } else {
            assert!(server.is_err());
            assert!(
                !authority
                    .active
                    .lock()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .is_closed()
            );
        }
    }
    drop(old);
}

#[test]
fn host_network_key_survives_restart_and_corrupt_file_is_preserved() {
    use meerkat_host::remote::peer::identity::load_network_key;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("remote/endpoint.key");
    let first = load_network_key(&path).unwrap();
    assert_eq!(load_network_key(&path).unwrap().public(), first.public());
    std::fs::write(&path, b"corrupt").unwrap();
    assert!(load_network_key(&path).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"corrupt");
}

#[test]
fn lost_host_network_identity_requires_explicit_repair_and_never_rekeys() {
    use meerkat_host::remote::peer::identity::load_network_key;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("endpoint-key");
    load_network_key(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert!(load_network_key(&path).is_err());
    assert!(!path.exists());
}

#[test]
fn missing_host_business_key_with_existing_grants_is_not_replaced() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("devices.json"),
        br#"{"version":1,"devices":[{"id":"keep"}]}"#,
    )
    .unwrap();
    let path = dir.path().join("host-key.pem");
    assert!(meerkat_host::remote::HostIdentity::load_or_create(&path).is_err());
    assert!(!path.exists());
}
