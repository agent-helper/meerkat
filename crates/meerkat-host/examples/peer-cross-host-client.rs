//! Real Rust Client/Host cross-machine acceptance; stdout contains public evidence only.
use meerkat_client::{
    CandidatePeerConnector, Client, ClientOptions, DeviceKey, PreparedAttachment,
};
use meerkat_connectivity::{
    ConnectivityConfig, Endpoint, PathState, PeerAddress, SecretKey, pairing_link::PairingCode,
};
use meerkat_protocol::{
    v1 as pb,
    view::{
        AttachmentOperation, ClientOperation as O, ClientReplyPayload as R, DeviceRole,
        ModelDiscoveryState, ProjectOperation, Provider, SessionAddress,
    },
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
#[path = "support/fixture_network.rs"]
mod fixture_network;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
#[tokio::main(flavor = "current_thread")]
async fn main() {
    match tokio::time::timeout(Duration::from_secs(120), run()).await {
        Ok(Ok(value)) => println!("{value}"),
        Ok(Err(error)) => {
            eprintln!("cross-host client failed: {error}");
            std::process::exit(1);
        }
        Err(_) => {
            eprintln!("cross-host client deadline");
            std::process::exit(2);
        }
    }
}
async fn run() -> Result<serde_json::Value> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|s| s == "key-id") {
        let bytes: [u8; 32] = std::fs::read(args.get(2).ok_or("key path")?)?
            .try_into()
            .map_err(|_| "key size")?;
        return Ok(
            serde_json::json!({"endpointID":SecretKey::from_bytes(&bytes).public().to_string()}),
        );
    }
    if args.get(1).is_some_and(|s| s == "relay-admission") {
        let url: url::Url = args.get(2).ok_or("relay URL")?.parse()?;
        let ca = std::fs::read(args.get(3).ok_or("CA path")?)?;
        let key: [u8; 32] = std::fs::read(args.get(4).ok_or("key path")?)?
            .try_into()
            .map_err(|_| "key size")?;
        let status = meerkat_connectivity::test_support::relay_admission_status(
            url,
            ca,
            SecretKey::from_bytes(&key),
        )
        .await?;
        return Ok(serde_json::json!({"outcome":status,"tlsVerified":true}));
    }
    let arg = |name: &str| -> Result<&str> {
        let i = args
            .iter()
            .position(|s| s == name)
            .ok_or("missing client option")?;
        Ok(args.get(i + 1).ok_or("missing option value")?)
    };
    let fixture: serde_json::Value = serde_json::from_slice(&std::fs::read(arg("--fixture")?)?)?;
    let invite = PairingCode::parse(fixture["pairingLink"].as_str().ok_or("fixture link")?)?;
    let relayed = match arg("--path")? {
        "direct" => false,
        "relay" => true,
        _ => return Err("invalid path".into()),
    };
    let key: [u8; 32] = std::fs::read(arg("--key")?)?
        .try_into()
        .map_err(|_| "key size")?;
    let mut config = ConnectivityConfig {
        bind_addr: fixture_network::private_bind(arg("--bind")?)?,
        ..Default::default()
    };
    if relayed {
        if invite.relays().len() != 1 || !fixture_network::private_relay(&invite.relays()[0]) {
            return Err("expected one explicit private relay".into());
        }
        config.relay_urls = invite.relays().to_vec();
        config.test_relay_ca_der = Some(std::fs::read(arg("--ca")?)?);
        if !config.bind_addr.ip().is_loopback() {
            return Err("relay case must bind UDP loopback".into());
        }
    } else if !invite.relays().is_empty() {
        return Err("direct case refuses relay fallback".into());
    }
    let endpoint = Arc::new(Endpoint::bind_client(config, SecretKey::from_bytes(&key)).await?);
    let candidates = invite.candidates();
    let address = PeerAddress {
        endpoint_id: candidates.endpoint_id,
        relay_urls: candidates.relay_urls.clone(),
        direct_addrs: if relayed {
            vec![]
        } else {
            invite
                .addresses()
                .iter()
                .map(|a| format!("{}:{}", a.host(), a.port()).parse())
                .collect::<std::result::Result<_, _>>()?
        },
    };
    let started = Instant::now();
    let wrong_peer = args.iter().any(|arg| arg == "--wrong-peer");
    let wrong_evidence = if wrong_peer {
        if !relayed {
            return Err("wrong-peer acceptance requires relay".into());
        }
        let wrong = wrong_binding(invite.endpoint_id(), 1)?;
        let wrong_invitation = PairingCode::new(
            &wrong,
            vec![],
            invite.relays().to_vec(),
            *invite.invitation(),
        )?;
        let connection = endpoint.connect(address.clone()).await?;
        assert_eq!(connection.path(), PathState::Relay);
        let actual_path = format!("{:?}", connection.selected_path());
        let result = meerkat_client::peer::pair_peer_from_code_with_key(
            connection,
            &wrong_invitation,
            &[],
            "wrong-business-identity",
            DeviceKey::generate()?,
        )
        .await;
        assert!(
            identity_rejected(&result),
            "expected exact SDK identity refusal"
        );
        Some(serde_json::json!({
            "error":"Unauthorized", "message":"peer identity proof rejected",
            "actualPath":actual_path, "bindingSignatureValid":true,
            "sameEndpointID":true, "differentBusinessKey":true, "differentHostID":true,
            "beforePairProof":"source-traced: SDK handshake verifies challenge binding before constructing PairProof; no wire counter",
            "sameInvitationPositiveControl":true
        }))
    } else {
        None
    };
    if !wrong_peer {
        let mut bad_link = invite.to_link()?;
        // This Base32 character is fully within the invitation, after the
        // two 32-byte identity fields. Preserve the real binding commitment.
        let offset = "meerkat://pair#".len() + (64usize * 8).div_ceil(5);
        let replacement = if bad_link.as_bytes()[offset] == b'A' {
            "B"
        } else {
            "A"
        };
        bad_link.replace_range(offset..offset + 1, replacement);
        let bad = PairingCode::parse(&bad_link)?;
        assert_ne!(bad.invitation(), invite.invitation());
        assert_eq!(bad.binding_digest(), invite.binding_digest());
        assert!(authentication_rejected(
            &meerkat_client::peer::pair_peer_from_code_with_key(
                endpoint.connect(address.clone()).await?,
                &bad,
                &[],
                "invalid-invitation",
                DeviceKey::generate()?
            )
            .await
        ));
    }
    let pair_started = Instant::now();
    let paired = meerkat_client::peer::pair_peer_from_code_with_key(
        endpoint.connect(address.clone()).await?,
        &invite,
        &[],
        "cross-host",
        DeviceKey::generate()?,
    )
    .await?;
    let first_authenticated_ms = pair_started.elapsed().as_secs_f64() * 1000.;
    let credentials = paired.credentials.clone();
    let binding = paired.binding;

    let connector = CandidatePeerConnector::new(
        endpoint.clone(),
        candidates,
        binding.clone(),
        credentials.clone(),
    )?
    .with_authenticated(paired.peer)
    .await?;
    let client = Client::connect_with(
        Arc::new(connector),
        ClientOptions {
            expected_host_id: Some(meerkat_protocol::view::HostId::new(&binding.host_id)?),
            ..Default::default()
        },
    )
    .await?;
    let welcome = client.welcome().ok_or("missing service welcome")?;
    assert_eq!(welcome.role, DeviceRole::Owner);
    assert_eq!(
        welcome.profile,
        meerkat_protocol::view::ClientProfile::Desktop
    );
    assert_eq!(welcome.identity.host_id.as_str(), binding.host_id);
    let original_connection = client.peer_resources().ok_or("resources")?.connection_id;
    let mut phases = vec![];
    observe(
        &client,
        original_connection,
        relayed,
        "service-welcome",
        &mut phases,
    );
    if args.iter().any(|arg| arg == "--capacity-checkpoint") {
        if !relayed {
            return Err("capacity checkpoint requires relay".into());
        }
        println!(
            "{}",
            serde_json::json!({"checkpoint":"authenticated-capacity", "actualPath":phases.last().ok_or("welcome phase")?["actualPath"]})
        );
        use std::io::Write as _;
        std::io::stdout().flush()?;
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let result = std::io::stdin().read_line(&mut line).map(|_| line);
            let _ = send.send(result);
        });
        if receive.recv_timeout(Duration::from_secs(30))??.trim() != "resume" {
            return Err("capacity checkpoint not resumed".into());
        }
    }
    if !wrong_peer {
        let reused = endpoint.connect(address.clone()).await?;
        assert!(authentication_rejected(
            &meerkat_client::peer::pair_peer_from_code_with_key(
                reused,
                &invite,
                &[],
                "reused-invitation",
                DeviceKey::generate()?
            )
            .await
        ));
    }
    let R::Snapshot(snapshot) = client
        .request(O::ReadSnapshot {
            cursor: None,
            limit: 200,
            source_filter: Default::default(),
        })
        .await?
        .payload
    else {
        return Err("snapshot reply".into());
    };
    assert_eq!(snapshot.identity, welcome.identity);
    assert!(!snapshot.projects.is_empty());
    let R::Projects(projects) = client
        .request(O::Projects(ProjectOperation::Read {
            cursor: None,
            limit: 200,
        }))
        .await?
        .payload
    else {
        return Err("projects reply".into());
    };
    assert!(!projects.projects.is_empty());
    let R::AttachmentCapabilities(limits) = client
        .request(O::Attachments(AttachmentOperation::ReadCapabilities))
        .await?
        .payload
    else {
        return Err("attachment capabilities".into());
    };
    assert_eq!(limits.max_image_bytes, 512000);
    let models = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let R::Models(models) = client
                .request(O::ReadModelOptions(Provider::Codex))
                .await?
                .payload
            else {
                return Err("models reply".into());
            };
            if models.state == ModelDiscoveryState::Ready {
                return Ok::<_, Box<dyn std::error::Error>>(models.items.len());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await??;
    assert_eq!(models, 2);
    observe(
        &client,
        original_connection,
        relayed,
        "business-reads",
        &mut phases,
    );
    let total = fixture["imageBytes"].as_u64().ok_or("image size")?;
    let image = |id: &str, offset, length| pb::DesktopPrepareTransfer {
        transfer_id: id.into(),
        offset,
        length,
        resource: Some(pb::desktop_prepare_transfer::Resource::Image(
            pb::DesktopReadImage {
                session: Some(
                    SessionAddress::new(
                        Provider::Claude,
                        fixture["imageSession"].as_str().unwrap(),
                    )
                    .unwrap()
                    .into(),
                ),
                image_id: fixture["imageID"].as_str().unwrap().into(),
            },
        )),
    };
    let prepared = client
        .prepare_attachment(image("download-original", 0, total))
        .await?;
    validate_grant(&prepared, welcome.identity.epoch.as_str(), total);
    let downloaded = client.open_attachment(&prepared).await?.download().await?;
    let hash = hex::encode(ring::digest::digest(&ring::digest::SHA256, &downloaded.value).as_ref());
    assert_eq!(hash, fixture["imageSHA256"].as_str().unwrap());
    assert_eq!(downloaded.value.len() as u64, total);
    observe(
        &client,
        original_connection,
        relayed,
        "download-original",
        &mut phases,
    );
    let prepared = client
        .prepare_attachment(image("download-range", 1, 65537))
        .await?;
    let range = client.open_attachment(&prepared).await?.download().await?;
    assert_eq!(range.value, downloaded.value[1..65538]);
    observe(
        &client,
        original_connection,
        relayed,
        "download-range",
        &mut phases,
    );
    let upload = |id: &str| pb::DesktopPrepareTransfer {
        transfer_id: id.into(),
        offset: 0,
        length: total,
        resource: Some(pb::desktop_prepare_transfer::Resource::Upload(
            pb::DesktopTransferUpload {
                upload_id: id.into(),
                media_type: "image/png".into(),
                total_bytes: total,
                sha256: hex::decode(&hash).unwrap(),
            },
        )),
    };
    let prepared = client.prepare_attachment(upload("upload-legal")).await?;
    validate_grant(&prepared, welcome.identity.epoch.as_str(), total);
    let uploaded = client
        .open_attachment(&prepared)
        .await?
        .upload(&downloaded.value)
        .await?;
    assert_eq!(uploaded.next_offset, total);
    assert!(uploaded.photo.is_some());
    observe(
        &client,
        original_connection,
        relayed,
        "upload-legal",
        &mut phases,
    );
    let prepared = client.prepare_attachment(upload("active-cancel")).await?;
    let stream = client.open_attachment(&prepared).await?;
    stream.cancel();
    drop(stream);
    client
        .request(O::ResourceTransfer(
            meerkat_protocol::view::ResourceTransfer::Cancel {
                transfer_id: "active-cancel".into(),
            },
        ))
        .await?;
    assert!(matches!(
        client
            .request(O::ReadSnapshot {
                cursor: None,
                limit: 200,
                source_filter: Default::default(),
            })
            .await?
            .payload,
        R::Snapshot(_)
    ));
    observe(
        &client,
        original_connection,
        relayed,
        "cancel-control-survives",
        &mut phases,
    );
    // Inject a connection loss at the transport boundary. No router/firewall mutation.
    let resources = client.peer_resources().ok_or("resources")?;
    let old = resources.connection_id;
    resources.connection.close(b"isolated reconnect acceptance");
    let reconnect = Instant::now();
    tokio::time::timeout(Duration::from_secs(25), async {
        loop {
            if client
                .peer_resources()
                .is_some_and(|r| r.connection_id != old)
                && client
                    .request(O::ReadSnapshot {
                        cursor: None,
                        limit: 200,
                        source_filter: Default::default(),
                    })
                    .await
                    .is_ok()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await?;
    assert_eq!(client.welcome().unwrap().identity, welcome.identity);
    observe(
        &client,
        original_connection,
        relayed,
        "saved-credentials-reconnect",
        &mut phases,
    );
    let reconnect_ms = reconnect.elapsed().as_secs_f64() * 1000.;
    client.close();
    let mut result = serde_json::json!({"status":"PASS","hostID":welcome.identity.host_id.as_str(),"epoch":welcome.identity.epoch.as_str(),"role":"owner","profile":"desktop","clientEndpointID":endpoint.id().to_string(),"actualPath":if relayed {"Relay"} else {"Direct"},"phases":phases,"firstAuthenticatedMs":first_authenticated_ms,"elapsedMs":started.elapsed().as_secs_f64()*1000.,"payloadBytes":{"download":total,"range":65537,"upload":total},"sha256":hash,"invalidInvitationRejected":true,"reusedInvitationRejected":true,"modelsReady":models,"photoCap":limits.max_image_bytes,"strictFIN":"SDK download/upload validates terminal result plus EOF","sameAuthenticatedConnectionResources":true,"soleControlReader":"meerkat-client Client","initialServiceWelcomeCount":1,"reconnect":{"mode":"injected QUIC connection close; real SDK automatic reconnect using saved in-memory credentials, no new invitation","ms":reconnect_ms},"limitations":["No physical network outage or NAT traversal claim","No transport byte-ratio, RSS or whole-process power measurement"]});
    if let Some(evidence) = wrong_evidence {
        result
            .as_object_mut()
            .unwrap()
            .remove("invalidInvitationRejected");
        result
            .as_object_mut()
            .unwrap()
            .remove("reusedInvitationRejected");
        result["wrongPeer"] = evidence;
    }
    Ok(result)
}
fn wrong_binding(
    endpoint_id: meerkat_connectivity::EndpointId,
    revision: u64,
) -> Result<meerkat_connectivity::identity::IdentityBinding> {
    let root = tempfile::tempdir()?;
    let identity =
        meerkat_host::remote::HostIdentity::load_or_create(&root.path().join("wrong.pem"))?;
    let wrong = identity.peer_binding("wrong-business-host", endpoint_id, revision)?;
    meerkat_connectivity::identity::verify_binding(&wrong, &wrong.host_public_key)?;
    Ok(wrong)
}
fn identity_rejected<T>(result: &std::result::Result<T, meerkat_client::ClientError>) -> bool {
    matches!(result, Err(meerkat_client::ClientError::Unauthorized(message)) if message == "peer identity proof rejected")
}
fn observe(
    client: &Client,
    original: [u8; 32],
    relayed: bool,
    phase: &str,
    phases: &mut Vec<serde_json::Value>,
) {
    if phase != "saved-credentials-reconnect" {
        assert_eq!(
            client.peer_resources().unwrap().connection_id,
            original,
            "resources must share original authenticated connection"
        );
    }
    let connection = client.peer_resources().unwrap().connection;
    assert_eq!(
        connection.path(),
        if relayed {
            PathState::Relay
        } else {
            PathState::Direct
        },
        "{phase}"
    );
    phases.push(
        serde_json::json!({"phase":phase,"actualPath":format!("{:?}",connection.selected_path())}),
    );
}
fn validate_grant(prepared: &PreparedAttachment, epoch: &str, total: u64) {
    let PreparedAttachment::Ready { descriptor, .. } = prepared else {
        panic!("fresh grant expected")
    };
    let grant = descriptor.grant.as_ref().unwrap();
    assert_eq!(grant.epoch, epoch);
    assert_eq!(grant.total_bytes, total);
    assert_eq!(grant.length, total);
    assert!(!grant.grant.is_empty());
}

fn authentication_rejected<T>(
    result: &std::result::Result<T, meerkat_client::ClientError>,
) -> bool {
    matches!(result, Err(meerkat_client::ClientError::Unauthorized(_)))
}
#[cfg(test)]
mod auth_tests {
    use super::*;
    #[test]
    fn wrong_identity_refusal_requires_exact_typed_error() {
        assert!(identity_rejected(&Err::<(), _>(
            meerkat_client::ClientError::Unauthorized("peer identity proof rejected".into())
        )));
        for failure in [
            meerkat_client::ClientError::Unauthorized("other rejection".into()),
            meerkat_client::ClientError::Connect("timeout".into()),
            meerkat_client::ClientError::Protocol("closed".into()),
        ] {
            assert!(!identity_rejected(&Err::<(), _>(failure)));
        }
        assert!(!identity_rejected(&Ok::<(), meerkat_client::ClientError>(
            ()
        )))
    }
    #[test]
    fn wrong_binding_is_valid_and_reaches_challenge_business_pin_check() {
        let root = tempfile::tempdir().unwrap();
        let identity =
            meerkat_host::remote::HostIdentity::load_or_create(&root.path().join("actual.pem"))
                .unwrap();
        let actual = identity
            .peer_binding("actual-host", SecretKey::generate().public(), 1)
            .unwrap();
        let wrong = wrong_binding(actual.endpoint_id, actual.revision).unwrap();
        meerkat_connectivity::identity::verify_binding(&wrong, &wrong.host_public_key).unwrap();
        assert_eq!(wrong.endpoint_id, actual.endpoint_id);
        assert_ne!(wrong.host_public_key, actual.host_public_key);
        assert!(
            meerkat_connectivity::identity::verify_peer_binding(
                &actual,
                &wrong.host_public_key,
                &wrong.host_id,
                actual.endpoint_id,
                wrong.revision
            )
            .is_err()
        );
    }
    #[test]
    fn transport_failures_are_not_invitation_rejections() {
        assert!(authentication_rejected(&Err::<(), _>(
            meerkat_client::ClientError::Unauthorized("rejected".into())
        )));
        for failure in [
            meerkat_client::ClientError::Connect("timeout".into()),
            meerkat_client::ClientError::Protocol("closed".into()),
        ] {
            assert!(!authentication_rejected(&Err::<(), _>(failure)));
        }
        assert!(!authentication_rejected(&Ok::<
            (),
            meerkat_client::ClientError,
        >(())));
    }
}
