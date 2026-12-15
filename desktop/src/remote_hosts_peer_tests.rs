//! Product entry points with in-memory credentials and isolated real Host owners.
use super::*;
use crate::hosts::fake::FakeRemote;
use meerkat_client::pairing_link::PairingCode;
use meerkat_connectivity::candidates::DirectAddress;
use meerkat_protocol::view::{ClientOperation, DeviceRole};
#[path = "../../crates/meerkat-host/tests/support/client.rs"]
mod fixture;

pub(crate) fn host(dir: &std::path::Path) -> meerkat_host::host::Host {
    let mut options = fixture::options(dir);
    options.updates_integrations = false;
    meerkat_host::host::prepare(options).serve().unwrap()
}
pub(crate) async fn invitation(
    host: &meerkat_host::host::Host,
    requested: DeviceRole,
    relay: bool,
) -> String {
    let info = host
        .handle()
        .enable_peer(meerkat_connectivity::ConnectivityConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        })
        .await
        .unwrap();
    let invite = host
        .handle()
        .peer_invitation(Some(requested))
        .await
        .unwrap()
        .unwrap();
    PairingCode::new(
        &info.binding,
        info.address
            .direct_addrs
            .iter()
            .map(|a| DirectAddress::new(a.ip().to_string(), a.port()).unwrap())
            .collect(),
        if relay {
            vec![url::Url::parse("https://127.0.0.1:9/").unwrap()]
        } else {
            vec![]
        },
        *invite.as_bytes(),
    )
    .unwrap()
    .to_link()
    .unwrap()
}
fn request(link: String) -> PairRequest {
    PairRequest {
        link,
        address: None,
        relay: None,
        known: Vec::new(),
    }
}
async fn read(client: &Client) {
    assert!(
        client
            .request(ClientOperation::SetClientView(None))
            .await
            .is_ok()
    );
}
#[tokio::test]
async fn desktop_pairs_two_hosts_shares_endpoint_and_reconnects_with_original_hints() {
    let a_dir = tempfile::tempdir().unwrap();
    let b_dir = tempfile::tempdir().unwrap();
    let a = host(a_dir.path());
    let b = host(b_dir.path());
    let env = FakeRemote::new(Vec::new()).env();
    let public = std::sync::Mutex::new(Vec::new());
    let first = pair(
        &env,
        request(invitation(&a, DeviceRole::Owner, false).await),
        |id| public.lock().unwrap().push(id),
    )
    .await
    .unwrap();
    let config_dir = tempfile::tempdir().unwrap();
    let path = config_dir.path().join("settings.json");
    let mut config = meerkat::config::Config::load(&path).unwrap();
    assert!(config.remote_hosts.is_empty());
    config.remote_hosts.push(first.clone());
    config.save(&path).unwrap();
    let bytes =
        std::fs::read(&path).expect("first pairing must save to the ordinary settings file");
    let saved: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(saved["remote_hosts"][0]["host_id"], first.host_id);
    let first = meerkat::config::Config::load(&path)
        .unwrap()
        .remote_hosts
        .remove(0);
    let first_client = connect(&env, prepare_endpoint(&env, &first).await.unwrap())
        .await
        .unwrap();
    let old_connection = first_client.peer_resources().unwrap().connection;
    let second = pair(
        &env,
        request(invitation(&b, DeviceRole::Owner, true).await),
        |id| public.lock().unwrap().push(id),
    )
    .await
    .unwrap();
    read(&first_client).await;
    let second_client = connect(&env, prepare_endpoint(&env, &second).await.unwrap())
        .await
        .unwrap();
    read(&second_client).await;
    assert!(
        !old_connection.is_closed(),
        "second Host/pairing must preserve the first Host"
    );
    assert_eq!(
        old_connection.local_id(),
        second_client
            .peer_resources()
            .unwrap()
            .connection
            .local_id()
    );
    assert_eq!(
        public.lock().unwrap().as_slice(),
        [
            old_connection.local_id().to_string(),
            old_connection.local_id().to_string()
        ]
    );
    assert_eq!(
        env.store
            .load(&endpoint_account(&env.account))
            .unwrap()
            .unwrap()
            .len(),
        32
    );
    first_client.close();
    read(&second_client).await;
    let reconnect = connect(&env, prepare_endpoint(&env, &first).await.unwrap())
        .await
        .unwrap();
    read(&reconnect).await;
    second_client.close();
    reconnect.close();
}

#[tokio::test]
async fn cloud_sign_out_preserves_a_live_self_hosted_connection_and_pairing() {
    let directory = tempfile::tempdir().unwrap();
    let host = host(directory.path());
    let env = FakeRemote::new(Vec::new()).env();
    let record = pair(
        &env,
        request(invitation(&host, DeviceRole::Owner, false).await),
        |_| {},
    )
    .await
    .unwrap();
    let client = connect(&env, prepare_endpoint(&env, &record).await.unwrap())
        .await
        .unwrap();
    let network_account = endpoint_account(&env.account);
    let before = (
        env.store.load(&env.account).unwrap().unwrap(),
        env.store.load(&network_account).unwrap().unwrap(),
    );
    read(&client).await;
    tokio::task::spawn_blocking(crate::cloud_account::logout_with_test_session)
        .await
        .unwrap();

    read(&client).await;
    assert!(!client.peer_resources().unwrap().connection.is_closed());
    assert_eq!(env.store.load(&env.account).unwrap(), Some(before.0));
    assert_eq!(env.store.load(&network_account).unwrap(), Some(before.1));
    client.close();

    let reconnected = connect(&env, prepare_endpoint(&env, &record).await.unwrap())
        .await
        .unwrap();
    read(&reconnected).await;
    reconnected.close();
}

#[tokio::test]
async fn desktop_pairs_using_the_authenticated_service_name() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let env = FakeRemote::new(Vec::new()).env();
    let link = invitation(&host, DeviceRole::Owner, false).await;
    let remote = pair(&env, request(link), |_| {}).await.unwrap();
    assert!(!remote.name.is_empty());
    assert_ne!(remote.name, remote.host_id);
}

#[tokio::test]
async fn invalid_peer_invitation_leaves_credentials_untouched() {
    let fake = FakeRemote::new(Vec::new());
    let env = fake.env();
    assert!(
        pair(&env, request("meerkat://pair#invalid".into()), |_| {})
            .await
            .is_err()
    );
    assert_eq!(fake.store.len(), 0);
    assert_eq!(fake.calls.lock().unwrap().attempts, 0);
}

#[tokio::test]
async fn key_failure_happens_before_invitation_is_spent_and_is_not_repaired_silently() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let link = invitation(&host, DeviceRole::Owner, false).await;
    let fake = FakeRemote::new(Vec::new());
    let env = fake.env();
    env.store
        .add(&endpoint_account(&env.account), &[1; 31])
        .unwrap();
    assert!(
        pair(&env, request(link.clone()), |_| panic!(
            "invalid key cannot have a public ID"
        ))
        .await
        .is_err()
    );
    assert_eq!(
        env.store
            .load(&endpoint_account(&env.account))
            .unwrap()
            .unwrap()
            .len(),
        31
    );
    let good = FakeRemote::new(Vec::new()).env();
    let record = pair(&good, request(link), |id| {
        assert_eq!(
            id,
            meerkat_connectivity::SecretKey::from_bytes(
                &good
                    .store
                    .load(&endpoint_account(&good.account))
                    .unwrap()
                    .unwrap()
                    .try_into()
                    .unwrap()
            )
            .public()
            .to_string()
        );
        assert!(good.store.load(&good.account).unwrap().is_some());
    })
    .await
    .unwrap();
    assert_eq!(record.peer.binding().host_id, record.host_id);
}

#[tokio::test]
async fn rejecting_invalid_peer_invitation_preserves_the_connection_and_keys() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let env = FakeRemote::new(Vec::new()).env();
    let record = pair(
        &env,
        request(invitation(&host, DeviceRole::Owner, false).await),
        |_| {},
    )
    .await
    .unwrap();
    let client = connect(&env, prepare_endpoint(&env, &record).await.unwrap())
        .await
        .unwrap();
    let business = env.store.load(&env.account).unwrap();
    let network = env.store.load(&endpoint_account(&env.account)).unwrap();
    let result = pair(&env, request("meerkat://pair#invalid".into()), |_| {
        panic!("invalid invitation cannot provision")
    })
    .await;
    assert!(matches!(result, Err(ClientError::Incompatible(_))));
    read(&client).await;
    assert_eq!(
        client.welcome().unwrap().identity.host_id.as_str(),
        record.host_id
    );
    assert_eq!(env.store.load(&env.account).unwrap(), business);
    assert_eq!(
        env.store.load(&endpoint_account(&env.account)).unwrap(),
        network
    );
    client.close();
}

#[tokio::test]
async fn reused_invitation_reports_how_to_get_a_new_one() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let env = FakeRemote::new(Vec::new()).env();
    let link = invitation(&host, DeviceRole::Owner, false).await;
    let record = pair(&env, request(link.clone()), |_| {}).await.unwrap();
    let error = pair(&env, request(link), |_| {}).await.unwrap_err();
    assert!(matches!(error, ClientError::Unauthorized(_)));
    assert!(
        error
            .to_string()
            .contains("generate a new pairing invitation")
    );
    let client = connect(&env, prepare_endpoint(&env, &record).await.unwrap())
        .await
        .unwrap();
    read(&client).await;
    client.close();
}

#[tokio::test]
async fn incompatible_peer_protocol_reports_which_apps_to_update() {
    use meerkat_connectivity::handshake::{read_control, write_control};
    use meerkat_protocol::v1::{PeerControl, PeerError, PeerErrorCode, peer_control::Body};

    let dir = tempfile::tempdir().unwrap();
    let endpoint = meerkat_connectivity::Endpoint::bind(
        meerkat_connectivity::ConnectivityConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        },
        meerkat_connectivity::SecretKey::generate(),
    )
    .await
    .unwrap();
    let binding = meerkat_host::remote::HostIdentity::load_or_create(&dir.path().join("host.pem"))
        .unwrap()
        .peer_binding("incompatible-fixture", endpoint.id(), 1)
        .unwrap();
    let address = endpoint.bound_addr();
    let link = PairingCode::new(
        &binding,
        vec![DirectAddress::new(address.ip().to_string(), address.port()).unwrap()],
        vec![],
        [1; meerkat_protocol::connectivity::INVITATION_BYTES],
    )
    .unwrap()
    .to_link()
    .unwrap();
    let reply = async {
        let connection = endpoint.accept().await.unwrap();
        let stream = connection.accept_bi().await.unwrap();
        assert!(matches!(
            read_control(&stream).await.unwrap().body,
            Some(Body::Hello(_))
        ));
        write_control(
            &stream,
            &PeerControl {
                body: Some(Body::Error(PeerError {
                    code: PeerErrorCode::Incompatible as i32,
                })),
            },
        )
        .await
        .unwrap();
        // The client closes on rejection. Keep the fixture stream alive until
        // the caller has read the error, independent of the FIN/ACK ordering.
        std::future::pending::<()>().await;
    };
    let env = FakeRemote::new(Vec::new()).env();
    let result = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::select! {
            result = pair(&env, request(link), |_| {}) => result,
            _ = reply => unreachable!(),
        }
    })
    .await
    .unwrap();
    let error = result.unwrap_err();
    assert!(error.is_incompatible());
    assert!(error.to_string().contains("update Meerkat and the Host"));
}

#[tokio::test]
async fn one_live_endpoint_is_replaced_when_relay_trust_changes() {
    let dir = tempfile::tempdir().unwrap();
    let host_dir = tempfile::tempdir().unwrap();
    let host = host(host_dir.path());
    let mut env = FakeRemote::new(Vec::new()).env();
    env.peer_owner = Arc::new(PeerEndpointOwner {
        config_dir: Some(dir.path().to_owned()),
        ..Default::default()
    });
    let remote = pair(
        &env,
        request(invitation(&host, DeviceRole::Owner, false).await),
        |_| {},
    )
    .await
    .unwrap();
    let connector = prepare_endpoint(&env, &remote).await.unwrap();
    let first = env.peer_owner.endpoint.lock().await.upgrade().unwrap();
    // Public certificate from the cross-platform static ABI test fixture.
    let bundle = serde_json::json!({"version":1,"origin":"https://127.0.0.1:8443","ca_der":"MIIBVzCB/qADAgECAgkA//JZqXdIEIkwCgYIKoZIzj0EAwIwJzElMCMGA1UEAwwcTWVlcmthdCBzdGF0aWMgQUJJIHRlc3Qgcm9vdDAeFw0yNjExMTAwODUwNDJaFw0zNjExMDcwODUwNDJaMCcxJTAjBgNVBAMMHE1lZXJrYXQgc3RhdGljIEFCSSB0ZXN0IHJvb3QwWTATBgcqhkjOPQIBBggqhkjOPQMBBwNCAATJSyNxf0T6prqRdHwS4oow+8r0eH6knRnmwHDhdQTCzCGqNzGGYR6bAqQX7VeJQ9chMj7IOfG0t5O0G85m8r2KoxMwETAPBgNVHRMBAf8EBTADAQH/MAoGCCqGSM49BAMCA0gAMEUCIQCxUJHWyM/JaQWBSkRO3qzgFq1hwBaBe3+wZpG152QT3wIgPxwTrR0ZPwu/ZK0qjzvG5LR/HxI+dZB+DpKY8f5cgqg="});
    let bytes = serde_json::to_vec(&bundle).unwrap();
    meerkat_connectivity::trust::RelayTrust::import_bundle(dir.path(), &bytes, false).unwrap();
    // Automatic reconnects dial through the existing connector. Do not prepare a
    // fresh one after import: that would miss the stale endpoint regression.
    let client = connect(&env, connector).await.unwrap();
    read(&client).await;
    let next = env.peer_owner.endpoint.lock().await.upgrade().unwrap();
    assert!(!Arc::ptr_eq(&first, &next));
    assert_eq!(
        next.relay_trust(),
        &meerkat_connectivity::trust::RelayTrust::from_bundle(&bytes).unwrap()
    );
    let secret = network_key(&env, false).await.unwrap();
    assert!(Arc::ptr_eq(
        &next,
        &env.peer_owner.endpoint(secret, &[]).await.unwrap()
    ));
    client.close();
}
