//! Real SDK fault oracles. Stdout barriers contain public evidence only.
use meerkat_client::{
    Client, ClientError, ClientOptions, DeviceKey, PeerConnector, PreparedAttachment,
    RemoteCredentials,
};
use meerkat_connectivity::{
    ConnectivityConfig, Endpoint, PathState, PeerAddress, SecretKey, attachment,
    identity::IdentityBinding, pairing_link::PairingCode,
};
use meerkat_protocol::{
    v1 as pb,
    view::{
        ClientOperation as O, ClientReplyPayload as R, DeviceRole, RemoteOperation, SessionAddress,
    },
};
use std::{io::Write, sync::Arc, time::Duration};
#[path = "support/fixture_network.rs"]
mod fixture_network;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn forbidden(
    result: &std::result::Result<meerkat_protocol::view::ClientReply, ClientError>,
) -> bool {
    matches!(result,Err(ClientError::Failed { failure,.. }) if failure.code=="forbidden")
}
fn emit(value: serde_json::Value) {
    println!("{value}");
    std::io::stdout().flush().unwrap();
}
async fn barrier(phase: &str, evidence: serde_json::Value) -> Result<()> {
    emit(serde_json::json!({"phase":phase,"evidence":evidence}));
    let line = tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).map(|_| line)
    })
    .await??;
    if line.trim() != "continue" {
        return Err("invalid orchestration acknowledgement".into());
    }
    Ok(())
}
struct Target {
    fixture: serde_json::Value,
    link: PairingCode,
    address: PeerAddress,
}
impl Target {
    fn load(path: &str, relay: bool) -> Result<Self> {
        let fixture: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
        let link = PairingCode::parse(fixture["pairingLink"].as_str().ok_or("fixture link")?)?;
        if relay {
            if link.relays().len() != 1 || !fixture_network::private_relay(&link.relays()[0]) {
                return Err("private relay required".into());
            }
        } else if !link.relays().is_empty() {
            return Err("LAN fixture cannot relay".into());
        }
        let address = PeerAddress {
            endpoint_id: link.endpoint_id(),
            relay_urls: link.relays().to_vec(),
            direct_addrs: if relay {
                vec![]
            } else {
                link.addresses()
                    .iter()
                    .map(|a| format!("{}:{}", a.host(), a.port()).parse())
                    .collect::<std::result::Result<_, _>>()?
            },
        };
        Ok(Self {
            fixture,
            link,
            address,
        })
    }
    fn image(&self, id: &str) -> pb::DesktopPrepareTransfer {
        pb::DesktopPrepareTransfer {
            transfer_id: id.into(),
            offset: 0,
            length: self.fixture["imageBytes"].as_u64().unwrap(),
            resource: Some(pb::desktop_prepare_transfer::Resource::Image(
                pb::DesktopReadImage {
                    session: Some(
                        SessionAddress::new(
                            meerkat_protocol::view::Provider::Claude,
                            self.fixture["imageSession"].as_str().unwrap(),
                        )
                        .unwrap()
                        .into(),
                    ),
                    image_id: self.fixture["imageID"].as_str().unwrap().into(),
                },
            )),
        }
    }
}
async fn paired(
    endpoint: Arc<Endpoint>,
    target: &Target,
    name: &str,
) -> Result<(Client, RemoteCredentials, IdentityBinding)> {
    let paired = meerkat_client::peer::pair_peer_from_code_with_key(
        endpoint.connect(target.address.clone()).await?,
        &target.link,
        &[],
        name,
        DeviceKey::generate()?,
    )
    .await?;
    let credentials = paired.credentials.clone();
    let binding = paired.binding;
    // Initial service and every later reconnect use the same saved credentials.
    let connector = PeerConnector {
        endpoint,
        address: target.address.clone(),
        binding: binding.clone(),
        credentials: credentials.clone(),
        capabilities: meerkat_protocol::connectivity::PeerCapabilities {
            max_frame_bytes: 1024 * 1024,
            max_bulk_streams: 4,
        },
    };
    let client = Client::connect_with(
        Arc::new(connector),
        ClientOptions {
            expected_host_id: Some(meerkat_protocol::view::HostId::new(&binding.host_id)?),
            ..Default::default()
        },
    )
    .await?;
    Ok((client, credentials, binding))
}
async fn read(client: &Client) -> Result<()> {
    if !matches!(
        client
            .request(O::ReadSnapshot {
                cursor: None,
                limit: 200,
                source_filter: Default::default(),
            })
            .await?
            .payload,
        R::Snapshot(_)
    ) {
        return Err("snapshot payload".into());
    }
    Ok(())
}
async fn resource(client: &Client, target: &Target, id: &str, relay: bool) -> Result<Vec<u8>> {
    read(client).await?;
    let prepared = client.prepare_attachment(target.image(id)).await?;
    let bytes = client.open_attachment(&prepared).await?.download().await?;
    assert_eq!(
        hex::encode(ring::digest::digest(&ring::digest::SHA256, &bytes.value).as_ref()),
        target.fixture["imageSHA256"].as_str().unwrap()
    );
    assert_eq!(
        client
            .peer_resources()
            .ok_or("resource connection")?
            .connection
            .path(),
        if relay {
            PathState::Relay
        } else {
            PathState::Direct
        }
    );
    Ok(bytes.value.clone())
}
fn connection(client: &Client) -> Result<[u8; 32]> {
    Ok(client
        .peer_resources()
        .ok_or("live connection required")?
        .connection_id)
}
async fn recovered(client: &Client, old: [u8; 32]) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(45), async {
        loop {
            if client
                .peer_resources()
                .is_some_and(|r| r.connection_id != old)
                && read(client).await.is_ok()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await?;
    Ok(())
}
async fn revision(owner: &Client) -> Result<u64> {
    let R::Devices(page) = owner
        .request(O::Remote(RemoteOperation::ReadDevices {
            cursor: None,
            limit: 200,
        }))
        .await?
        .payload
    else {
        return Err("devices payload".into());
    };
    Ok(page.revision)
}
fn descriptor(prepared: &PreparedAttachment) -> pb::DesktopResourcePrepared {
    let PreparedAttachment::Ready { descriptor, .. } = prepared else {
        panic!("fresh grant")
    };
    *descriptor.clone()
}
#[tokio::main(flavor = "current_thread")]
async fn main() {
    match tokio::time::timeout(Duration::from_secs(270), run()).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            eprintln!("fault client failed: {error}");
            std::process::exit(1)
        }
        Err(_) => {
            eprintln!("fault client work deadline");
            std::process::exit(2)
        }
    }
}
async fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let arg = |key: &str| -> Result<&str> {
        let i = args.iter().position(|a| a == key).ok_or("missing option")?;
        Ok(args.get(i + 1).ok_or("missing option value")?)
    };
    let relay = arg("--path")? == "relay";
    let target = Target::load(arg("--target")?, relay)?;
    let sibling = Target::load(arg("--sibling")?, false)?;
    let key: [u8; 32] = std::fs::read(arg("--key")?)?
        .try_into()
        .map_err(|_| "key size")?;
    let mut config = ConnectivityConfig {
        bind_addr: fixture_network::private_bind(arg("--bind")?)?,
        ..Default::default()
    };
    if relay {
        assert!(config.bind_addr.ip().is_loopback());
        config.relay_urls = target.link.relays().to_vec();
        config.test_relay_ca_der = Some(std::fs::read(arg("--ca")?)?);
    }
    let endpoint = Arc::new(Endpoint::bind_client(config, SecretKey::from_bytes(&key)).await?);
    let (owner, owner_credentials, owner_binding) =
        paired(endpoint.clone(), &target, "fault-authorized-owner").await?;
    let (sibling_client, _, sibling_binding) =
        paired(endpoint.clone(), &sibling, "fault-sibling-owner").await?;
    assert_ne!(owner_binding.host_id, sibling_binding.host_id);
    let sibling_original = connection(&sibling_client)?;
    let bytes = resource(&owner, &target, "baseline-target", relay).await?;
    resource(&sibling_client, &sibling, "baseline-sibling", false).await?;
    barrier("provision-victim",serde_json::json!({"targetHostID":owner_binding.host_id,"siblingHostID":sibling_binding.host_id,"clientEndpointID":endpoint.id().to_string(),"legalPNGBytes":target.fixture["imageBytes"],"imageSHA256":target.fixture["imageSHA256"],"targetConnection":hex::encode(connection(&owner)?),"siblingConnection":hex::encode(sibling_original)})).await?;
    let victim_target = Target::load(arg("--victim")?, relay)?;
    let (victim, victim_credentials, _) =
        paired(endpoint.clone(), &victim_target, "fault-victim").await?;
    assert_eq!(victim.welcome().unwrap().role, DeviceRole::Owner);
    let victim_old = connection(&victim)?;
    let victim_old_peer = victim
        .peer_resources()
        .ok_or("victim resources")?
        .connection;
    owner
        .request(O::Remote(RemoteOperation::SetDeviceRole {
            device_id: victim_credentials.device_id.clone(),
            expected_revision: revision(&owner).await?,
            role: DeviceRole::Controller,
        }))
        .await?;
    recovered(&victim, victim_old).await?;
    assert_eq!(victim.welcome().unwrap().role, DeviceRole::Controller);
    assert!(victim_old_peer.is_closed());
    let denial = victim
        .request(O::Remote(RemoteOperation::ReadDevices {
            cursor: None,
            limit: 200,
        }))
        .await;
    assert!(forbidden(&denial), "typed forbidden required: {denial:?}");
    resource(&sibling_client, &sibling, "role-sibling", false).await?;
    assert_eq!(connection(&sibling_client)?, sibling_original);
    emit(
        serde_json::json!({"phase":"role-change","evidence":{"newRole":"controller","forbiddenCode":"forbidden","oldConnection":hex::encode(victim_old),"newConnection":hex::encode(connection(&victim)?),"savedCredentials":true,"oldConnectionClosed":true,"siblingSameConnection":true}}),
    );
    let total = bytes.len() as u64;
    let prepared = victim
        .prepare_attachment(pb::DesktopPrepareTransfer {
            transfer_id: "active-revocation".into(),
            offset: 0,
            length: total,
            resource: Some(pb::desktop_prepare_transfer::Resource::Upload(
                pb::DesktopTransferUpload {
                    upload_id: "active-revocation".into(),
                    media_type: "image/png".into(),
                    total_bytes: total,
                    sha256: ring::digest::digest(&ring::digest::SHA256, &bytes)
                        .as_ref()
                        .to_vec(),
                },
            )),
        })
        .await?;
    let resources = victim.peer_resources().ok_or("victim resource")?;
    assert_eq!(
        resources.connection.path(),
        if relay {
            PathState::Relay
        } else {
            PathState::Direct
        }
    );
    let stream = resources.connection.open_bi().await?;
    attachment::write(
        &stream,
        &resources.budget,
        &attachment::preface(&descriptor(&prepared).grant.unwrap()),
    )
    .await?;
    attachment::write(
        &stream,
        &resources.budget,
        &pb::PeerAttachmentFrame {
            body: Some(pb::peer_attachment_frame::Body::Chunk(
                pb::PeerAttachmentChunk {
                    offset: 0,
                    data: bytes[..65536].to_vec(),
                },
            )),
        },
    )
    .await?;
    let ack = attachment::read::<pb::PeerAttachmentFrame>(&stream, &resources.budget).await?;
    assert!(
        matches!(ack.value.body,Some(pb::peer_attachment_frame::Body::Ack(ref ack)) if ack.next_offset==65536)
    );
    assert!(!resources.connection.is_closed());
    read(&victim).await?;
    owner
        .request(O::Remote(RemoteOperation::RevokeDevice {
            device_id: victim_credentials.device_id.clone(),
            expected_revision: revision(&owner).await?,
        }))
        .await?;
    tokio::time::timeout(Duration::from_secs(10), resources.connection.closed()).await?;
    let stream_failure =
        tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut [0; 1])).await?;
    assert!(
        stream_failure.is_err(),
        "revoked unfinished stream must fail"
    );
    let denied = meerkat_client::peer::authenticate_peer(
        endpoint.connect(target.address.clone()).await?,
        &owner_binding,
        &victim_credentials,
        resources.capabilities,
    )
    .await;
    assert!(
        matches!(denied, Err(ClientError::Unauthorized(_))),
        "future auth must be typed Unauthorized"
    );
    let control_failure = victim
        .request(O::ReadSnapshot {
            cursor: None,
            limit: 200,
            source_filter: Default::default(),
        })
        .await;
    assert!(control_failure.is_err(), "revoked control must fail");
    victim.close();
    resource(&owner, &target, "revoke-owner", relay).await?;
    resource(&sibling_client, &sibling, "revoke-sibling", false).await?;
    assert_eq!(connection(&sibling_client)?, sibling_original);
    emit(
        serde_json::json!({"phase":"revoke-active-bulk","evidence":{"hostAckBytes":65536,"legalPNGBytes":total,"sentFIN":false,"streamFailed":true,"connectionClosed":true,"futureAuthError":"Unauthorized","controlTerminated":true,"ownerSurvived":true,"siblingSameConnection":true}}),
    );
    if relay {
        let old = connection(&owner)?;
        let sibling_old = connection(&sibling_client)?;
        let old_peer = owner
            .peer_resources()
            .ok_or("owner resource before relay loss")?
            .connection;
        barrier(
            "stop-relay",
            serde_json::json!({"oldConnection":hex::encode(old)}),
        )
        .await?;
        // Relay process is stopped and confirmed absent by runner. Send and observe
        // failure/closed before permitting restart; no timeout counts as evidence.
        let failed = owner
            .request(O::ReadSnapshot {
                cursor: None,
                limit: 200,
                source_filter: Default::default(),
            })
            .await;
        if failed.is_ok() && !old_peer.is_closed() {
            return Err("relay outage did not interrupt control".into());
        }
        tokio::time::timeout(Duration::from_secs(45), old_peer.closed()).await?;
        resource(&sibling_client, &sibling, "relay-offline-sibling", false).await?;
        assert_eq!(connection(&sibling_client)?, sibling_old);
        barrier("relay-interrupted",serde_json::json!({"controlError":failed.err().map(|e|format!("{e:?}")),"oldConnectionClosed":old_peer.is_closed(),"udpCandidates":0,"directSiblingHashVerifiedWhileRelayOffline":true})).await?;
        recovered(&owner, old).await?;
        assert_eq!(connection(&sibling_client)?, sibling_old);
        resource(&owner, &target, "relay-recovered", relay).await?;
        resource(&sibling_client, &sibling, "relay-sibling-recovered", false).await?;
        emit(
            serde_json::json!({"phase":"relay-recovered","evidence":{"samePinnedIdentity":owner.welcome().unwrap().identity.host_id.as_str()==owner_binding.host_id,"newConnection":hex::encode(connection(&owner)?),"localDirectSiblingSameConnection":true}}),
        );
    }
    let old = connection(&owner)?;
    let old_welcome = owner.welcome().unwrap();
    let old_grant = owner
        .prepare_attachment(target.image("pre-restart-grant"))
        .await?;
    let sibling_old = connection(&sibling_client)?;
    barrier("restart-host",serde_json::json!({"oldEpoch":old_welcome.identity.epoch.as_str(),"oldConnection":hex::encode(old)})).await?;
    // Runner has stopped the target Host and holds it offline while sibling does
    // real control + hash checked legal resource work through this same Endpoint.
    resource(&sibling_client, &sibling, "offline-sibling", false).await?;
    assert_eq!(connection(&sibling_client)?, sibling_old);
    barrier(
        "host-offline-sibling-alive",
        serde_json::json!({"siblingSameConnection":true,"siblingHashVerified":true}),
    )
    .await?;
    recovered(&owner, old).await?;
    let welcome = owner.welcome().unwrap();
    assert_ne!(welcome.identity.epoch, old_welcome.identity.epoch);
    assert_eq!(welcome.identity.host_id, old_welcome.identity.host_id);
    assert_eq!(welcome.role, DeviceRole::Owner);
    let stale = owner.open_attachment(&old_grant).await;
    assert!(matches!(stale,Err(ClientError::Protocol(ref text)) if text=="stale resource grant"));
    // Also deliver the original descriptor to the new peer context: epoch check.
    let stale = owner
        .peer_resources()
        .unwrap()
        .open_attachment(descriptor(&old_grant))
        .await;
    assert!(matches!(stale,Err(ClientError::Protocol(ref text)) if text=="stale resource grant"));
    // Bypass the SDK's local stale-grant guard only for this negative probe:
    // the replacement production Host must reject the original grant on wire.
    let current = owner.peer_resources().ok_or("recovered resources")?;
    let stale_stream = current.connection.open_bi().await?;
    attachment::write(
        &stale_stream,
        &current.budget,
        &attachment::preface(&descriptor(&old_grant).grant.unwrap()),
    )
    .await?;
    let _ = stale_stream.finish().await;
    let rejected = tokio::time::timeout(
        Duration::from_secs(5),
        attachment::read::<pb::PeerAttachmentFrame>(&stale_stream, &current.budget),
    )
    .await?;
    assert!(rejected.is_err(), "replacement Host accepted stale grant");
    resource(&owner, &target, "host-recovered", relay).await?;
    resource(&sibling_client, &sibling, "final-sibling", false).await?;
    assert_eq!(connection(&sibling_client)?, sibling_old);
    emit(
        serde_json::json!({"phase":"host-recovered","evidence":{"oldEpoch":old_welcome.identity.epoch.as_str(),"newEpoch":welcome.identity.epoch.as_str(),"samePinnedIdentity":true,"savedOwnerDeviceID":owner_credentials.device_id,"staleGrantError":"stale resource grant","staleGrantRejectedByHostStream":true,"siblingSameConnection":true,"actualPath":format!("{:?}",owner.peer_resources().unwrap().connection.selected_path())}}),
    );
    owner.close();
    sibling_client.close();
    drop(endpoint);
    emit(serde_json::json!({"phase":"complete","status":"PASS"}));
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_typed_forbidden_is_a_role_denial() {
        let failure = meerkat_protocol::view::OperationFailure {
            code: "forbidden".into(),
            message: "owner required".into(),
        };
        assert!(forbidden(&Err(ClientError::Failed {
            request_id: "test".into(),
            failure
        })));
        assert!(!forbidden(&Err(ClientError::Connect("timeout".into()))));
        assert!(!forbidden(&Err(ClientError::Unauthorized(
            "revoked".into()
        ))));
    }
}
