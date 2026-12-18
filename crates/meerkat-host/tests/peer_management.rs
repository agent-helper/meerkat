//! Persisted peer configuration uses the existing owner dispatcher, not a parallel API.
#[path = "support/client.rs"]
mod client;
#[path = "support/database.rs"]
mod database;
use meerkat_protocol::view::{
    ClientOperation as O, ClientReplyPayload as R, DeviceRole, HostSettingsPatch, ListenerState,
    PairingSnapshot, PairingState, PeerConnectivitySettings, PeerDirectAddress,
    RemoteOperation as M, RemoteStatusSnapshot,
};
use std::time::{Duration, Instant};

fn config(port: u16) -> PeerConnectivitySettings {
    PeerConnectivitySettings {
        bind_address: format!("127.0.0.1:{port}"),
        advertised_addresses: if port == 0 {
            vec![]
        } else {
            vec![PeerDirectAddress {
                host: "127.0.0.1".into(),
                port,
            }]
        },
        relay_urls: vec![],
        automatic_port_mapping: false,
        relay_qad: None,
    }
}
fn save_peer(config_dir: &std::path::Path, port: u16) {
    use meerkat_host::host_core::settings::PeerConfig;

    let mut settings = meerkat_host::HostSettings::load(config_dir).unwrap();
    settings.remote.enabled = true;
    settings.remote.peer = Some(PeerConfig::from_wire(config(port), None).unwrap());
    settings.save(config_dir).unwrap();
}

fn update(
    owner: &meerkat_host::host::ClientConnection,
    peer: Option<PeerConnectivitySettings>,
    on: bool,
) -> meerkat_protocol::view::ClientReply {
    client::ask(
        owner,
        "configure",
        O::UpdateSettings {
            expected_revision: client::settings(owner).revision,
            patch: HostSettingsPatch {
                peer_connectivity: peer,
                remote_enabled: Some(on),
                ..Default::default()
            },
        },
    )
}
fn status(owner: &meerkat_host::host::ClientConnection) -> RemoteStatusSnapshot {
    match client::ask(owner, "status", O::Remote(M::ReadStatus)).payload {
        R::Remote(v) => *v,
        v => panic!("{v:?}"),
    }
}
fn wait_peer(
    owner: &meerkat_host::host::ClientConnection,
    expected: ListenerState,
) -> RemoteStatusSnapshot {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let value = status(owner);
        if value.peer.as_ref().is_some_and(|p| p.state == expected) {
            return value;
        }
        assert!(
            Instant::now() < until,
            "waiting for {expected:?}: {value:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn assert_peer_off(owner: &meerkat_host::host::ClientConnection) {
    let status = wait_peer(owner, ListenerState::Off);
    assert!(!status.enabled);
    assert!(status.peer.unwrap().bound_address.is_none());
}
fn pairing(owner: &meerkat_host::host::ClientConnection, id: &str) -> PairingSnapshot {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let reply = client::ask(
            owner,
            "pair-read",
            O::Remote(M::ReadPairing {
                pairing_id: id.into(),
            }),
        );
        if let R::Pairing(value) = reply.payload {
            return *value;
        }
        assert!(Instant::now() < until, "pairing did not arrive");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn pairing_without_manual_routes_uses_the_hosts_current_lan_address() {
    let dir = tempfile::tempdir().unwrap();
    let host = client::host(dir.path());
    let owner = client::owner(&host);
    let automatic = PeerConnectivitySettings {
        bind_address: "0.0.0.0:0".into(),
        ..config(0)
    };
    assert!(matches!(
        update(&owner, Some(automatic), true).payload,
        R::SettingsUpdate(_)
    ));
    let running = wait_peer(&owner, ListenerState::Listening).peer.unwrap();
    let bound: std::net::SocketAddr = running.bound_address.unwrap().parse().unwrap();
    let reply = client::ask(
        &owner,
        "lan-auto",
        O::Remote(M::StartPairing { role: None }),
    );
    assert!(
        matches!(reply.payload, R::Acknowledged(_)),
        "{:?}",
        reply.payload
    );
    let invitation = pairing(&owner, "lan-auto");
    let link = meerkat_connectivity::pairing_link::PairingCode::parse(
        invitation.payload.unwrap().as_str(),
    )
    .unwrap();
    let default_relay: Vec<String> = option_env!("MEERKAT_DEFAULT_RELAY_URL")
        .filter(|url| !url.is_empty())
        .map(|url| url::Url::parse(url).unwrap().to_string())
        .into_iter()
        .collect();
    if default_relay.is_empty() {
        assert!(link.addresses().iter().any(|address| {
            address.port() == bound.port()
                && address
                    .host()
                    .parse::<std::net::Ipv4Addr>()
                    .is_ok_and(|ip| !ip.is_loopback() && !ip.is_unspecified())
        }));
    } else {
        assert!(link.addresses().is_empty());
    }
    assert_eq!(running.relay_urls, default_relay);
    assert_eq!(
        link.relays()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        default_relay
    );
    assert!(
        client::settings(&owner)
            .effective
            .peer_connectivity
            .unwrap()
            .advertised_addresses
            .is_empty()
    );
}

#[test]
fn pairing_encodes_the_current_host_relay_without_direct_hints() {
    let dir = tempfile::tempdir().unwrap();
    let host = client::host(dir.path());
    let owner = client::owner(&host);
    let mut configured = config(0);
    configured.advertised_addresses.push(PeerDirectAddress {
        host: "127.0.0.1".into(),
        port: 47615,
    });
    for (id, relay) in [
        ("first", "https://127.0.0.1:19053/"),
        ("replacement", "https://127.0.0.1:19054/"),
    ] {
        configured.relay_urls = vec![relay.into()];
        assert!(matches!(
            update(&owner, Some(configured.clone()), true).payload,
            R::SettingsUpdate(_)
        ));
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let remote = status(&owner);
            if remote.peer.as_ref().is_some_and(|peer| {
                peer.state == ListenerState::Listening && peer.relay_urls == [relay]
            }) {
                break;
            }
            assert!(Instant::now() < until, "waiting for {relay}: {remote:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(matches!(
            client::ask(
                &owner,
                id,
                O::Remote(M::StartPairing {
                    role: Some(DeviceRole::Owner)
                })
            )
            .payload,
            R::Acknowledged(_)
        ));
        let snapshot = pairing(&owner, id);
        assert_eq!(snapshot.state, PairingState::Showing);
        assert_eq!(snapshot.role, DeviceRole::Owner);
        let code = meerkat_connectivity::pairing_link::PairingCode::parse(
            snapshot.payload.as_ref().unwrap().as_str(),
        )
        .unwrap();
        assert!(code.addresses().is_empty());
        assert_eq!(code.relays(), &[url::Url::parse(relay).unwrap()]);
        assert!(matches!(
            client::ask(
                &owner,
                "cancel",
                O::Remote(M::CancelPairing {
                    pairing_id: id.into(),
                    expected_revision: snapshot.revision,
                })
            )
            .payload,
            R::Acknowledged(_)
        ));
    }
}

#[cfg(unix)]
#[test]
fn managed_pairing_keeps_direct_candidates_and_saves_authorization_offline() {
    use meerkat_connectivity::{Endpoint, SecretKey, managed};
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let remote_dir = client::options(dir.path()).config_dir.join("remote");
    std::fs::create_dir_all(&remote_dir).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let origin = format!("https://127.0.0.1:{port}");
    let secret = "fixture-private-managed-key-with-32-characters";
    std::fs::write(
        remote_dir.join("managed.json"),
        serde_json::to_vec(&serde_json::json!({
            "origin": &origin, "deployment_id": "fixture",
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::OpenOptions::new()
        .mode(0o600)
        .create_new(true)
        .write(true)
        .open(remote_dir.join("managed-key"))
        .unwrap()
        .write_all(secret.as_bytes())
        .unwrap();

    let host = client::host(dir.path());
    let owner = client::owner(&host);
    let udp_port = std::net::UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut configured = config(udp_port);
    configured.relay_urls = vec![format!("{origin}/")];
    assert!(matches!(
        update(&owner, Some(configured), true).payload,
        R::SettingsUpdate(_)
    ));
    let running = wait_peer(&owner, ListenerState::Listening).peer.unwrap();
    assert!(matches!(
        client::ask(
            &owner,
            "managed-offline",
            O::Remote(M::StartPairing { role: None })
        )
        .payload,
        R::Acknowledged(_)
    ));
    let snapshot = pairing(&owner, "managed-offline");
    let payload = snapshot.payload.unwrap();
    assert!(!payload.as_str().contains(secret));
    let (code, invitation) = managed::parse_invitation(payload.as_str()).unwrap();
    let invitation = invitation.unwrap();
    assert!(invitation.ticket.is_none());
    assert_eq!(invitation.control.origin, origin);
    assert_eq!(
        code.addresses()[0].authority(),
        format!("127.0.0.1:{udp_port}")
    );
    assert_eq!(code.relays().len(), 1);

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let endpoint_id = runtime.block_on(async {
        let endpoint = std::sync::Arc::new(
            Endpoint::bind(
                meerkat_connectivity::ConnectivityConfig {
                    bind_addr: "127.0.0.1:0".parse().unwrap(),
                    ..Default::default()
                },
                SecretKey::from_bytes(&[69; 32]),
            )
            .await
            .unwrap(),
        );
        let connection = endpoint
            .connect(meerkat_connectivity::PeerAddress {
                endpoint_id: code.endpoint_id(),
                direct_addrs: vec![running.bound_address.unwrap().parse().unwrap()],
                relay_urls: vec![],
            })
            .await
            .unwrap();
        let key = meerkat_client::DeviceKey::generate().unwrap();
        let paired = meerkat_client::peer::pair_peer_from_code_with_key(
            connection,
            &code,
            &[],
            "managed offline",
            key,
        )
        .await
        .unwrap();
        let connector = meerkat_client::CandidatePeerConnector::new(
            endpoint.clone(),
            code.candidates(),
            paired.binding,
            paired.credentials,
        )
        .unwrap()
        .with_authenticated(paired.peer)
        .await
        .unwrap();
        let client = meerkat_client::Client::connect_with(
            std::sync::Arc::new(connector),
            Default::default(),
        )
        .await
        .unwrap();
        let welcome = client.welcome().unwrap().managed_connection.unwrap();
        assert_eq!(welcome.control_origin, origin);
        assert_eq!(welcome.deployment_id, "fixture");
        assert_eq!(welcome.relay_urls, vec![format!("{origin}/")]);
        assert!(!welcome.relay_ready);
        client.close();
        managed::endpoint_hex(endpoint.id())
    });
    assert_eq!(
        pairing(&owner, "managed-offline").state,
        PairingState::Paired
    );
    let stored = std::fs::read_to_string(remote_dir.join("devices.json")).unwrap();
    assert!(!stored.contains(secret));
    let saved: serde_json::Value = serde_json::from_str(&stored).unwrap();
    assert!(saved["managed"]["authorized"][endpoint_id]["invitation_id"].is_string());
}

#[test]
fn peer_validation_and_failed_save_leave_configuration_and_listener_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let host = client::host(dir.path());
    let owner = client::owner(&host);
    let before = client::settings(&owner);
    let mut invalid = config(0);
    invalid.relay_urls = vec!["https://user:secret@relay.example/path".into()];
    assert_eq!(
        client::failure(&update(&owner, Some(invalid), true).payload),
        "invalid_settings"
    );
    let mut invalid = config(0);
    invalid.advertised_addresses = vec![PeerDirectAddress {
        host: "example.com".into(),
        port: 0,
    }];
    assert_eq!(
        client::failure(&update(&owner, Some(invalid), true).payload),
        "invalid_settings"
    );
    assert_eq!(client::settings(&owner).effective, before.effective);
    database::reject_settings_writes(&dir.path().join("config"));
    assert_eq!(
        client::failure(&update(&owner, Some(config(0)), true).payload),
        "settings_save_failed"
    );
    assert_eq!(client::settings(&owner).effective, before.effective);
    assert_eq!(client::settings(&owner).revision, before.revision);
    assert_peer_off(&owner);
}
#[test]
fn persisted_peer_startup_conflict_retry_same_port_reconfigure_and_off_preserve_ipc() {
    let dir = tempfile::tempdir().unwrap();
    let options = client::options(dir.path());
    // Previously provisioned business and endpoint identities survive a port conflict.
    meerkat_host::remote::HostIdentity::load_or_create(&meerkat_host::remote::key_path(
        &options.config_dir,
    ))
    .unwrap();
    meerkat_host::remote::peer::identity::load_network_key(
        &options.config_dir.join("remote/endpoint-key"),
    )
    .unwrap();
    let held = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = held.local_addr().unwrap().port();
    save_peer(&options.config_dir, port);
    let host = meerkat_host::host::prepare(options).serve().unwrap();
    let owner = client::owner(&host);
    let failed = wait_peer(&owner, ListenerState::Failed);
    assert!(failed.peer.unwrap().error.is_some());
    assert_eq!(
        client::settings(&owner).effective.peer_connectivity,
        Some(PeerConnectivitySettings {
            relay_qad: Some(Default::default()),
            ..config(port)
        })
    );
    struct Sink(std::sync::mpsc::Sender<meerkat_protocol::view::ResourceChanges>);
    impl meerkat_host::host::ChangeSink for Sink {
        fn deliver(&self, c: meerkat_protocol::view::ResourceChanges) {
            let _ = self.0.send(c);
        }
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (observer, _) = runtime
        .block_on(host.handle().open(
            meerkat_host::application::Principal::LocalUser,
            meerkat_protocol::view::ClientProfile::Desktop,
            Box::new(Sink(tx)),
        ))
        .unwrap();
    let key =
        meerkat_protocol::view::ResourceKey::Global(meerkat_protocol::view::GlobalResource::Remote);
    client::ask(
        &observer,
        "observe",
        O::Subscriptions(meerkat_protocol::view::SubscriptionOperation::Subscribe {
            source_filter: Default::default(),
            subscription_id: "peer-state".into(),
            resources: vec![key.clone()],
            after: None,
        }),
    );
    drop(held);
    // An explicit same-value peer patch retries the saved configuration without a revision bump.
    let revision = client::settings(&owner).revision;
    assert!(matches!(
        update(&owner, Some(config(port)), true).payload,
        R::SettingsUpdate(_)
    ));
    assert_eq!(client::settings(&owner).revision, revision);
    let first = wait_peer(&owner, ListenerState::Listening).peer.unwrap();
    let changed = rx
        .recv_timeout(Duration::from_secs(1))
        .expect("peer startup status must wake a subscribed owner");
    assert!(changed.changes.iter().any(|c| c.key == key));
    assert_eq!(
        client::settings(&owner).revision,
        revision,
        "asynchronous status does not mutate settings"
    );
    assert_eq!(first.bound_address, Some(format!("127.0.0.1:{port}")));
    let mut changed = config(port);
    changed.advertised_addresses.push(PeerDirectAddress {
        host: "localhost".into(),
        port,
    });
    let start = Instant::now();
    assert!(matches!(
        update(&owner, Some(changed), true).payload,
        R::SettingsUpdate(_)
    ));
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let p = status(&owner).peer.unwrap();
        if p.state == ListenerState::Listening && p.direct_addresses.len() == 2 {
            assert_eq!(p.endpoint_id, first.endpoint_id);
            break;
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "same-port reconfigure must release old socket within one second"
    );
    let db = database::reject_settings_writes(&dir.path().join("config"));
    let running = status(&owner).peer.unwrap();
    let current = client::settings(&owner).effective.peer_connectivity;
    assert_eq!(
        client::failure(&update(&owner, current, true).payload),
        "settings_save_failed"
    );
    assert_eq!(
        status(&owner).peer.unwrap(),
        running,
        "failed same-value retry must not close endpoint"
    );
    db.execute_batch("DROP TRIGGER reject_settings").unwrap();
    assert!(matches!(
        update(&owner, None, false).payload,
        R::SettingsUpdate(_)
    ));
    wait_peer(&owner, ListenerState::Off);
    let until = Instant::now() + Duration::from_secs(1);
    loop {
        if std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, port)).is_ok() {
            break;
        }
        assert!(Instant::now() < until, "off retained fixed UDP socket");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        !client::settings(&owner).effective.remote_enabled,
        "local protocol remains usable"
    );
}
#[test]
fn corrupt_peer_configuration_never_starts_or_overwrites_network_settings() {
    let dir = tempfile::tempdir().unwrap();
    let options = client::options(dir.path());
    let db = rusqlite::Connection::open(options.config_dir.join("host.sqlite3")).unwrap();
    let bytes = r#"{"remote":{"enabled":true,"peer":{"bind_address":"bad","relay_urls":[]}}}"#;
    db.execute("UPDATE host_settings SET settings = ?1", [bytes])
        .unwrap();
    let prepared = meerkat_host::host::prepare(options);
    assert!(prepared.settings_error().is_some());
    let host = prepared.serve().unwrap();
    let owner = client::owner(&host);
    assert!(!client::settings(&owner).effective.remote_enabled);
    assert_peer_off(&owner);
    drop(owner);
    drop(host);
    let saved: String = db
        .query_row("SELECT settings FROM host_settings", [], |row| row.get(0))
        .unwrap();
    assert_eq!(saved, bytes);
}
#[test]
fn tracked_pairing_is_owner_private_single_use_and_reports_completion() {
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
    let host = client::host(dir.path());
    let owner = client::owner(&host);
    let other = client::owner(&host);
    assert!(matches!(
        update(&owner, Some(config(0)), true).payload,
        R::SettingsUpdate(_)
    ));
    let running = wait_peer(&owner, ListenerState::Listening).peer.unwrap();
    assert_eq!(
        client::failure(
            &client::ask(
                &owner,
                "no-route",
                O::Remote(M::StartPairing {
                    role: Some(DeviceRole::Owner)
                })
            )
            .payload
        ),
        "peer_no_route"
    );
    let bound: std::net::SocketAddr = running.bound_address.as_ref().unwrap().parse().unwrap();
    let advertised = PeerConnectivitySettings {
        advertised_addresses: vec![PeerDirectAddress {
            host: "127.0.0.1".into(),
            port: bound.port(),
        }],
        ..config(0)
    };
    assert!(matches!(
        update(&owner, Some(advertised), true).payload,
        R::SettingsUpdate(_)
    ));
    let until = Instant::now() + Duration::from_secs(5);
    let running = loop {
        let p = status(&owner).peer.unwrap();
        if p.state == ListenerState::Listening && !p.direct_addresses.is_empty() {
            break p;
        }
        assert!(Instant::now() < until, "peer did not listen: {p:?}");
        std::thread::sleep(Duration::from_millis(10));
    };
    let before_issue_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let start = client::ask(
        &owner,
        "pair-1",
        O::Remote(M::StartPairing {
            role: Some(DeviceRole::Owner),
        }),
    );
    assert!(matches!(start.payload, R::Acknowledged(_)));
    assert_eq!(
        client::failure(
            &client::ask(
                &other,
                "read-other",
                O::Remote(M::ReadPairing {
                    pairing_id: "pair-1".into()
                })
            )
            .payload
        ),
        "not_found"
    );
    assert_eq!(
        client::failure(
            &client::ask(
                &other,
                "start-other",
                O::Remote(M::StartPairing { role: None })
            )
            .payload
        ),
        "pairing_busy"
    );
    let snapshot = pairing(&owner, "pair-1");
    assert_eq!(snapshot.state, PairingState::Showing);
    let link = meerkat_connectivity::pairing_link::PairingCode::parse(
        snapshot.payload.as_ref().unwrap().as_str(),
    )
    .unwrap();
    assert_eq!(snapshot.role, DeviceRole::Owner);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    // The display deadline is supplied by the Host snapshot, independently of
    // the invitation's compact code.
    let expires_at = snapshot.expires_at_ms.unwrap() as u64;
    assert!((before_issue_ms + 299_000..=now + 300_000).contains(&expires_at));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let endpoint = meerkat_connectivity::Endpoint::bind(
            meerkat_connectivity::ConnectivityConfig {
                bind_addr: "127.0.0.1:0".parse().unwrap(),
                ..Default::default()
            },
            meerkat_connectivity::SecretKey::from_bytes(&[81; 32]),
        )
        .await
        .unwrap();
        let address = meerkat_connectivity::PeerAddress {
            endpoint_id: link.endpoint_id(),
            direct_addrs: vec![running.bound_address.unwrap().parse().unwrap()],
            relay_urls: vec![],
        };
        let store = Memory(Default::default());
        let c = endpoint.connect(address.clone()).await.unwrap();
        let result = meerkat_client::peer::pair_peer_from_code(
            c,
            &link,
            &[],
            "managed-pair",
            &store,
            "test",
        )
        .await
        .unwrap();
        let complete = pairing(&owner, "pair-1");
        assert_eq!(complete.state, PairingState::Paired);
        let duplicate = endpoint.connect(address.clone()).await.unwrap();
        assert!(
            meerkat_client::peer::pair_peer_from_code(
                duplicate,
                &link,
                &[],
                "duplicate",
                &store,
                "test"
            )
            .await
            .is_err()
        );
        let active_connection = result.peer.connection.clone();
        let active_stream = active_connection.open_bi().await.unwrap();
        client::ask(
            &owner,
            "pair-2",
            O::Remote(M::StartPairing {
                role: Some(DeviceRole::Controller),
            }),
        );
        let cancelled = pairing(&owner, "pair-2");
        let cancel_link = meerkat_connectivity::pairing_link::PairingCode::parse(
            cancelled.payload.as_ref().unwrap().as_str(),
        )
        .unwrap();
        assert_eq!(
            client::failure(
                &client::ask(
                    &other,
                    "cancel-other",
                    O::Remote(M::CancelPairing {
                        pairing_id: "pair-2".into(),
                        expected_revision: cancelled.revision
                    })
                )
                .payload
            ),
            "not_found"
        );
        assert!(matches!(
            client::ask(
                &owner,
                "cancel",
                O::Remote(M::CancelPairing {
                    pairing_id: "pair-2".into(),
                    expected_revision: cancelled.revision
                })
            )
            .payload,
            R::Acknowledged(_)
        ));
        // ReadStatus acts as a bounded owner roundtrip; cancellation itself is serialized by remote owner.
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(5));
            status(&owner);
        }
        let c = endpoint.connect(address).await.unwrap();
        assert!(
            meerkat_client::peer::pair_peer_from_code(
                c,
                &cancel_link,
                &[],
                "cancelled",
                &store,
                "test"
            )
            .await
            .is_err()
        );
        match client::ask(
            &owner,
            "paired-count",
            O::Remote(M::ReadDevices {
                cursor: None,
                limit: 64,
            }),
        )
        .payload
        {
            R::Devices(page) => assert_eq!(
                page.devices.len(),
                1,
                "single-use and cancelled invitations add no extra device"
            ),
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            update(&owner, None, false).payload,
            R::SettingsUpdate(_)
        ));
        wait_peer(&owner, ListenerState::Off);
        tokio::time::timeout(Duration::from_secs(1), active_connection.closed())
            .await
            .unwrap();
        assert!(
            tokio::time::timeout(
                Duration::from_secs(1),
                active_stream.read_exact(&mut [0; 1])
            )
            .await
            .unwrap()
            .is_err(),
            "off closes every peer stream"
        );
        assert!(
            client::settings(&owner)
                .effective
                .peer_connectivity
                .is_some(),
            "off preserves saved endpoint configuration"
        );
    });
}

#[test]
fn peer_settings_keep_owner_epoch_and_revision_enforcement() {
    use meerkat_protocol::view::{ClientRequest, Epoch};
    let dir = tempfile::tempdir().unwrap();
    let host = client::host_with_controller(dir.path());
    let owner = client::owner(&host);
    let phone = client::controller(&host, "phone-1");
    let before = client::settings(&owner);
    let operation = |expected_revision| O::UpdateSettings {
        expected_revision,
        patch: HostSettingsPatch {
            peer_connectivity: Some(config(0)),
            remote_enabled: Some(true),
            ..Default::default()
        },
    };
    assert_eq!(
        client::failure(&client::ask(&phone, "controller", operation(before.revision)).payload),
        "forbidden"
    );
    let reply = client::wait(owner.request(ClientRequest {
        id: "wrong-epoch".into(),
        epoch: Some(Epoch::new("other-run").unwrap()),
        operation: operation(before.revision),
    }));
    assert!(
        matches!(reply.payload, R::Failure(_)),
        "wrong epoch must fail"
    );
    let reply = client::ask(&owner, "stale", operation(before.revision + 1));
    assert_eq!(client::failure(&reply.payload), "revision_conflict");
    assert_eq!(client::settings(&owner).effective, before.effective);
    assert_peer_off(&owner);
}

#[test]
fn managed_peer_device_save_failure_ends_the_flow_and_spends_the_invitation() {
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
    let host = client::host(dir.path());
    let owner = client::owner(&host);
    let available = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = available.local_addr().unwrap().port();
    drop(available);
    assert!(matches!(
        update(&owner, Some(config(port)), true).payload,
        R::SettingsUpdate(_)
    ));
    let running = wait_peer(&owner, ListenerState::Listening).peer.unwrap();
    assert!(matches!(
        client::ask(
            &owner,
            "save-failure-pair",
            O::Remote(M::StartPairing {
                role: Some(DeviceRole::Controller)
            })
        )
        .payload,
        R::Acknowledged(_)
    ));
    let showing = pairing(&owner, "save-failure-pair");
    assert_eq!(showing.state, PairingState::Showing);
    let link = meerkat_connectivity::pairing_link::PairingCode::parse(
        showing.payload.as_ref().unwrap().as_str(),
    )
    .unwrap();

    // The owner has already loaded its empty DeviceStore. Fail the actual atomic
    // device write, rather than injecting the events that the server should emit.
    let path = meerkat_host::remote::devices_path(&dir.path().join("config"));
    assert!(!path.exists());
    std::fs::create_dir(&path).unwrap();
    std::fs::write(path.join("keep"), "preserved").unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let endpoint = meerkat_connectivity::Endpoint::bind(
            meerkat_connectivity::ConnectivityConfig {
                bind_addr: "127.0.0.1:0".parse().unwrap(),
                ..Default::default()
            },
            meerkat_connectivity::SecretKey::from_bytes(&[82; 32]),
        )
        .await
        .unwrap();
        let address = meerkat_connectivity::PeerAddress {
            endpoint_id: link.endpoint_id(),
            direct_addrs: vec![running.bound_address.unwrap().parse().unwrap()],
            relay_urls: vec![],
        };
        let store = Memory(Default::default());
        let connection = endpoint.connect(address.clone()).await.unwrap();
        assert!(
            meerkat_client::peer::pair_peer_from_code(
                connection,
                &link,
                &[],
                "save-fails",
                &store,
                "test"
            )
            .await
            .is_err()
        );
        let failed = client::until(
            "terminal peer device-save failure",
            Duration::from_secs(5),
            || {
                let value = pairing(&owner, "save-failure-pair");
                if value.state == PairingState::Failed {
                    Ok(value)
                } else {
                    Err((value.state, value.revision, value.payload.is_some()))
                }
            },
        );
        assert!(failed.payload.is_none());
        assert!(failed.revision > showing.revision);
        assert_eq!(failed.error.as_ref().unwrap().code, "pairing_failed");
        assert_eq!(status(&owner).last_error.unwrap().code, "pairing_not_saved");
        let devices = || match client::ask(
            &owner,
            "devices-after-failure",
            O::Remote(M::ReadDevices {
                cursor: None,
                limit: 64,
            }),
        )
        .payload
        {
            R::Devices(page) => page.devices,
            other => panic!("{other:?}"),
        };
        assert!(
            devices().is_empty(),
            "failed save must roll back the in-memory device"
        );
        assert_eq!(
            std::fs::read_to_string(path.join("keep")).unwrap(),
            "preserved"
        );

        // Restore a writable target before retrying: another save error cannot
        // masquerade as proof that the invitation was consumed by the first try.
        std::fs::remove_file(path.join("keep")).unwrap();
        std::fs::remove_dir(&path).unwrap();
        let retry = endpoint.connect(address).await.unwrap();
        assert!(
            meerkat_client::peer::pair_peer_from_code(
                retry,
                &link,
                &[],
                "spent-invitation",
                &store,
                "test"
            )
            .await
            .is_err()
        );
        assert!(
            !path.exists(),
            "reusing a spent invitation must not save a device"
        );
        assert!(devices().is_empty());
        let still_failed = pairing(&owner, "save-failure-pair");
        assert_eq!(still_failed.state, PairingState::Failed);
        assert!(still_failed.payload.is_none());
        assert_eq!(still_failed.revision, failed.revision);
    });
}

#[test]
fn default_remote_enable_provisions_peer_only_on_explicit_edit_and_pairing_requires_peer() {
    let dir = tempfile::tempdir().unwrap();
    let options = client::options(dir.path());
    let config_dir = options.config_dir.clone();
    let mut settings = meerkat_host::HostSettings::load(&config_dir).unwrap();
    settings.remote.enabled = true;
    settings.save(&config_dir).unwrap();
    let host = meerkat_host::host::prepare(options).serve().unwrap();
    let owner = client::owner(&host);
    // Existing legacy enablement never provisions a replacement identity at startup.
    let failure = wait_peer(&owner, ListenerState::Failed);
    assert_eq!(
        failure.peer.unwrap().error.unwrap().code,
        "peer_setup_required"
    );
    assert!(!dir.path().join("config/remote/endpoint-key").exists());
    assert_eq!(
        meerkat_host::HostSettings::load(&config_dir)
            .unwrap()
            .remote,
        settings.remote
    );
    let start = client::ask(
        &owner,
        "legacy-start",
        O::Remote(M::StartPairing { role: None }),
    );
    assert_eq!(client::failure(&start.payload), "peer_setup_required");
    // An explicit settings edit supplies the first network configuration/provisioning.
    assert!(matches!(
        update(&owner, Some(config(0)), true).payload,
        R::SettingsUpdate(_)
    ));
    wait_peer(&owner, ListenerState::Listening);
    let saved = meerkat_host::HostSettings::load(&dir.path().join("config")).unwrap();
    assert!(saved.remote.peer.is_some());
    assert!(dir.path().join("config/remote/endpoint-key").exists());
}

#[test]
fn configured_startup_with_lost_business_key_never_creates_an_identity_even_without_grants() {
    let dir = tempfile::tempdir().unwrap();
    let options = client::options(dir.path());
    let key = meerkat_host::remote::key_path(&options.config_dir);
    meerkat_host::remote::peer::identity::load_network_key(
        &options.config_dir.join("remote/endpoint-key"),
    )
    .unwrap();
    save_peer(&options.config_dir, 0);
    let host = meerkat_host::host::prepare(options).serve().unwrap();
    let owner = client::owner(&host);
    wait_peer(&owner, ListenerState::Failed);
    assert!(!key.exists());
    assert!(matches!(
        update(&owner, Some(config(0)), true).payload,
        R::SettingsUpdate(_)
    ));
    wait_peer(&owner, ListenerState::Failed);
    assert!(
        !key.exists(),
        "retry of an initialized configuration is not provisioning"
    );
}

#[test]
fn legacy_peer_settings_retain_qad_for_surviving_relays_and_explicit_empty_clears() {
    use std::{collections::BTreeMap, num::NonZeroU16};

    let dir = tempfile::tempdir().unwrap();
    let host = client::host(dir.path());
    let owner = client::owner(&host);
    let retained = "https://retained.example/";
    let removed = "https://removed.example/";
    let port = NonZeroU16::new(50555).unwrap();
    let save = |peer| {
        let reply = update(&owner, Some(peer), false);
        assert!(matches!(reply.payload, R::SettingsUpdate(_)), "{reply:?}");
        client::settings(&owner)
            .effective
            .peer_connectivity
            .unwrap()
    };
    save(PeerConnectivitySettings {
        relay_urls: vec![retained.into(), removed.into()],
        relay_qad: Some(BTreeMap::from([
            (retained.into(), port),
            (removed.into(), port),
        ])),
        ..config(0)
    });
    let after_legacy = save(PeerConnectivitySettings {
        relay_urls: vec!["https://retained.example".into()],
        ..config(0)
    });
    assert_eq!(
        after_legacy.relay_qad,
        Some(BTreeMap::from([(retained.into(), port)]))
    );
    assert_eq!(
        meerkat_host::host_core::settings::HostSettings::load(&dir.path().join("config"))
            .unwrap()
            .remote
            .peer
            .unwrap()
            .project()
            .relay_qad,
        after_legacy.relay_qad
    );
    let after_clear = save(PeerConnectivitySettings {
        relay_qad: Some(BTreeMap::new()),
        ..after_legacy
    });
    assert_eq!(after_clear.relay_qad, Some(BTreeMap::new()));
}

#[test]
fn peer_settings_reject_qad_for_unconfigured_relay() {
    let dir = tempfile::tempdir().unwrap();
    let host = client::host(dir.path());
    let owner = client::owner(&host);
    let before = client::settings(&owner);
    let reply = update(
        &owner,
        Some(PeerConnectivitySettings {
            relay_urls: vec!["https://configured.example/".into()],
            relay_qad: Some(std::collections::BTreeMap::from([(
                "https://unconfigured.example/".into(),
                std::num::NonZeroU16::new(50555).unwrap(),
            )])),
            ..config(0)
        }),
        false,
    );
    assert!(matches!(reply.payload, R::Failure(_)), "{reply:?}");
    assert_eq!(client::settings(&owner), before);
}
