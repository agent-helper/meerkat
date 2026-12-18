//! Real TLS relay clients: replacing admission with AllowAll or omitting disconnect
//! must fail these tests, even if the access callback itself looks correct.
use futures_util::{SinkExt, StreamExt};
use iroh_base::SecretKey;
use iroh_relay::{
    client::{Client, ClientBuilder},
    protos::relay::{ClientToRelayMsg, RelayToClientMsg},
};
use meerkat_connectivity_server::{Config, PrivateRelay};
use serde_json::{Value, json};
use std::{net::SocketAddr, path::Path, sync::Arc, time::Duration};
use tempfile::TempDir;

struct Fixture {
    _dir: TempDir,
    config: Config,
    roots: rustls::ClientConfig,
    tls: Arc<rustls::ServerConfig>,
}
impl Fixture {
    fn new(ids: &[SecretKey]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()])
            .unwrap();
        std::fs::write(dir.path().join("cert.pem"), cert.cert.pem()).unwrap();
        std::fs::write(dir.path().join("key.pem"), cert.signing_key.serialize_pem()).unwrap();
        write_ids(&dir.path().join("admission.toml"), ids);
        let config_path = dir.path().join("relay.toml");
        std::fs::write(
            &config_path,
            format!(
                r#"
https_bind_addr = "127.0.0.1:0"
certificate = "{}"
private_key = "{}"
admission_file = "{}"
browser_origins = ["https://client.example"]
max_connections = 2
reload_interval_ms = 50
client_rx_bytes_per_second = 1048576
"#,
                dir.path().join("cert.pem").display(),
                dir.path().join("key.pem").display(),
                dir.path().join("admission.toml").display()
            ),
        )
        .unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(cert.cert.der().clone()).unwrap();
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let roots = rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let tls = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.cert.der().clone()],
                rustls::pki_types::PrivateKeyDer::Pkcs8(cert.signing_key.serialize_der().into()),
            )
            .unwrap();
        Self {
            config: Config::load(&config_path).unwrap(),
            roots,
            tls: Arc::new(tls),
            _dir: dir,
        }
    }
    async fn connect(
        &self,
        relay: &PrivateRelay,
        key: &SecretKey,
    ) -> Result<Client, iroh_relay::client::ConnectError> {
        self.connect_at(relay.https_addr(), key).await
    }
    async fn connect_at(
        &self,
        addr: SocketAddr,
        key: &SecretKey,
    ) -> Result<Client, iroh_relay::client::ConnectError> {
        tokio::time::timeout(
            Duration::from_secs(3),
            ClientBuilder::new(
                format!("https://{}", addr)
                    .parse::<iroh_base::RelayUrl>()
                    .unwrap(),
                key.clone(),
                iroh_dns::dns::DnsResolver::new(),
            )
            .tls_client_config(self.roots.clone())
            .connect(),
        )
        .await
        .expect("bounded local TLS handshake")
    }
}
fn write_ids(path: &Path, keys: &[SecretKey]) {
    std::fs::write(
        path,
        format!(
            "endpoint_ids = [{}]\n",
            keys.iter()
                .map(|k| format!("\"{}\"", k.public()))
                .collect::<Vec<_>>()
                .join(",")
        ),
    )
    .unwrap();
}
fn key(byte: u8) -> SecretKey {
    SecretKey::from_bytes(&[byte; 32])
}
async fn assert_closed(client: &mut Client) {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match client.next().await {
                None | Some(Err(_)) => break,
                Some(Ok(_)) => {}
            }
        }
    })
    .await
    .expect("active TLS relay socket must close after infrastructure revocation");
}

#[tokio::test]
async fn tls_relay_denies_unlisted_and_forwards_for_allowed_endpoints() {
    let a = key(1);
    let b = key(2);
    let f = Fixture::new(&[a.clone(), b.clone()]);
    let relay = PrivateRelay::spawn(f.config.clone()).await.unwrap();
    assert!(
        f.connect(&relay, &key(3)).await.is_err(),
        "unlisted identity was admitted"
    );
    let mut ca = f.connect(&relay, &a).await.unwrap();
    let mut cb = f.connect(&relay, &b).await.unwrap();
    ca.send(ClientToRelayMsg::Datagrams {
        dst_endpoint_id: b.public(),
        datagrams: b"private relay only".as_slice().into(),
    })
    .await
    .unwrap();
    let msg = tokio::time::timeout(Duration::from_secs(3), cb.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(
        matches!(msg, RelayToClientMsg::Datagrams { remote_endpoint_id, datagrams } if remote_endpoint_id == a.public() && datagrams.contents.as_ref() == b"private relay only")
    );
    relay.shutdown().await.unwrap();
}

#[tokio::test]
async fn reloading_revocation_disconnects_an_active_tls_relay_connection() {
    let a = key(4);
    let b = key(5);
    let f = Fixture::new(&[a.clone(), b.clone()]);
    let relay = PrivateRelay::spawn(f.config.clone()).await.unwrap();
    let mut ca = f.connect(&relay, &a).await.unwrap();
    let mut cb = f.connect(&relay, &b).await.unwrap();
    write_ids(&f.config.admission_file, std::slice::from_ref(&b));
    assert_closed(&mut ca).await; // background refresh, not a direct callback invocation
    assert!(f.connect(&relay, &a).await.is_err());
    cb.send(ClientToRelayMsg::Ping([9; 8])).await.unwrap();
    let pong = tokio::time::timeout(Duration::from_secs(3), cb.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(matches!(
        pong,
        RelayToClientMsg::Pong([9, 9, 9, 9, 9, 9, 9, 9])
    ));
    relay.shutdown().await.unwrap();
}

#[tokio::test]
async fn missing_or_corrupt_source_denies_new_and_disconnects_active_connections() {
    for corrupt in [false, true] {
        let a = key(6);
        let f = Fixture::new(std::slice::from_ref(&a));
        let relay = PrivateRelay::spawn(f.config.clone()).await.unwrap();
        let mut client = f.connect(&relay, &a).await.unwrap();
        if corrupt {
            std::fs::write(&f.config.admission_file, "endpoint_ids = [invalid").unwrap();
        } else {
            std::fs::remove_file(&f.config.admission_file).unwrap();
        }
        assert_closed(&mut client).await;
        assert!(f.connect(&relay, &a).await.is_err());
        relay.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn capacity_denies_extra_connections_without_evicting_existing_clients() {
    let a = key(7);
    let b = key(8);
    let c = key(9);
    let f = Fixture::new(&[a.clone(), b.clone(), c.clone()]);
    let relay = PrivateRelay::spawn(f.config.clone()).await.unwrap();
    let mut ca = f.connect(&relay, &a).await.unwrap();
    let _cb = f.connect(&relay, &b).await.unwrap();
    assert!(f.connect(&relay, &c).await.is_err());
    ca.send(ClientToRelayMsg::Ping([1; 8])).await.unwrap();
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(3), ca.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
        RelayToClientMsg::Pong(_)
    ));
    relay.shutdown().await.unwrap();
}

#[test]
fn malformed_config_and_admission_are_errors_before_binding() {
    let f = Fixture::new(&[key(10)]);
    assert!(f.config.validate().is_ok());
    let mut config = f.config.clone();
    config.max_connections = 0;
    assert!(config.validate().is_err());
    config = f.config.clone();
    config.browser_origins = vec!["https://client.example/path".into()];
    assert!(config.validate().is_err());
    config = f.config.clone();
    config.metrics_addr = Some("0.0.0.0:9090".parse::<SocketAddr>().unwrap());
    assert!(config.validate().is_err());
}

// Isolated TLS reverse proxy injects real WebSocket Origin headers. Removing the
// TLS-exporter auth header selects upstream's signed challenge path, as browsers
// do; no custom auth protocol or test-only production entry point is involved.
async fn origin_proxy(
    f: &Fixture,
    relay: &PrivateRelay,
    origins: &[&str],
) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let upstream_addr = relay.https_addr();
    let acceptor = tokio_rustls::TlsAcceptor::from(f.tls.clone());
    let connector = tokio_rustls::TlsConnector::from(Arc::new(f.roots.clone()));
    let origins: Vec<String> = origins.iter().map(|s| (*s).into()).collect();
    let task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut incoming = acceptor.accept(stream).await.unwrap();
        let upstream = tokio::net::TcpStream::connect(upstream_addr).await.unwrap();
        let mut outgoing = connector
            .connect(
                rustls::pki_types::ServerName::try_from("localhost").unwrap(),
                upstream,
            )
            .await
            .unwrap();
        let mut header = Vec::new();
        while !header.ends_with(b"\r\n\r\n") {
            assert!(header.len() < 8192);
            header.push(incoming.read_u8().await.unwrap());
        }
        let header = String::from_utf8(header).unwrap();
        for line in header.split("\r\n").filter(|line| !line.is_empty()) {
            if line
                .to_ascii_lowercase()
                .starts_with("x-iroh-relay-client-auth-v1:")
            {
                continue;
            }
            outgoing.write_all(line.as_bytes()).await.unwrap();
            outgoing.write_all(b"\r\n").await.unwrap();
        }
        for origin in origins {
            outgoing
                .write_all(format!("Origin: {origin}\r\n").as_bytes())
                .await
                .unwrap();
        }
        outgoing.write_all(b"\r\n").await.unwrap();
        outgoing.flush().await.unwrap();
        let _ = tokio::io::copy_bidirectional(&mut incoming, &mut outgoing).await;
    });
    (addr, task)
}

#[tokio::test]
async fn websocket_origin_policy_applies_to_real_tls_challenge_authenticated_connections() {
    let a = key(11);
    let f = Fixture::new(std::slice::from_ref(&a));
    let relay = PrivateRelay::spawn(f.config.clone()).await.unwrap();
    for (origins, allowed) in [
        (vec!["https://client.example"], true),
        (vec!["https://evil.example"], false),
        (vec!["null"], false),
        (
            vec!["https://client.example", "https://client.example"],
            false,
        ),
    ] {
        let (addr, task) = origin_proxy(&f, &relay, &origins).await;
        let result = f.connect_at(addr, &a).await;
        assert_eq!(result.is_ok(), allowed, "origin headers={origins:?}");
        drop(result);
        task.abort();
    }
    relay.shutdown().await.unwrap();
}

#[tokio::test]
async fn invalid_or_oversized_admission_prevents_startup_and_valid_replacement_recovers() {
    let a = key(12);
    let f = Fixture::new(std::slice::from_ref(&a));
    std::fs::remove_file(&f.config.admission_file).unwrap();
    assert!(PrivateRelay::spawn(f.config.clone()).await.is_err());
    for contents in [
        "not valid toml".to_string(),
        "endpoint_ids = [\"invalid\"]".into(),
        format!("endpoint_ids = [\"{}\", \"{}\"]", a.public(), a.public()),
        "#".repeat(256 * 1024 + 1),
    ] {
        std::fs::write(&f.config.admission_file, contents).unwrap();
        assert!(PrivateRelay::spawn(f.config.clone()).await.is_err());
    }
    write_ids(&f.config.admission_file, std::slice::from_ref(&a));
    let relay = PrivateRelay::spawn(f.config.clone()).await.unwrap();
    let mut client = f.connect(&relay, &a).await.unwrap();
    std::fs::remove_file(&f.config.admission_file).unwrap();
    assert_closed(&mut client).await;
    write_ids(&f.config.admission_file, std::slice::from_ref(&a));
    assert!(
        f.connect(&relay, &a).await.is_ok(),
        "valid admission replacement should restore service"
    );
    relay.shutdown().await.unwrap();
}

#[tokio::test]
async fn explicit_udp_observation_port_conflict_is_reported_without_silent_fallback() {
    let f = Fixture::new(&[key(13)]);
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let path = f._dir.path().join("relay.toml");
    let mut contents = std::fs::read_to_string(&path).unwrap();
    contents.push_str(&format!(
        "\nquic_bind_addr = \"{}\"\n",
        socket.local_addr().unwrap()
    ));
    std::fs::write(&path, contents).unwrap();
    let config = Config::load(&path).expect("explicit private QAD address must be supported");
    assert!(
        PrivateRelay::spawn(config.clone()).await.is_err(),
        "must not ignore an occupied QAD port"
    );
    drop(socket);
    let relay = PrivateRelay::spawn(config)
        .await
        .expect("free explicit QAD port must start with the configured TLS identity");
    relay.shutdown().await.unwrap();
}

#[tokio::test]
async fn managed_admission_survives_restart_and_revoke_disconnects_device() {
    let f = Fixture::new(&[]);
    let host = key(30);
    let device = key(31);
    let config = managed_config(&f);
    let secret = DEPLOYMENT_SECRET;
    let relay = PrivateRelay::spawn(config.clone()).await.unwrap();
    assert!(f.connect(&relay, &host).await.is_err());
    assert_eq!(
        managed_request(
            &f,
            &relay,
            &host,
            "issue",
            json!({"invitation_id": "missing-host"}),
            Some(secret),
        )
        .await
        .0,
        410,
    );
    assert_eq!(
        managed_request(&f, &relay, &host, "register", json!({}), Some("wrong"))
            .await
            .0,
        403
    );
    assert_eq!(
        managed_request(&f, &relay, &host, "register", json!({}), Some(secret))
            .await
            .0,
        200
    );
    assert!(f.connect(&relay, &host).await.is_ok());
    let authorization = json!({"device_endpoint_id": device.public().to_string(), "revision": 1});
    assert_eq!(
        managed_request(
            &f,
            &relay,
            &host,
            "confirm",
            authorization.clone(),
            Some(secret)
        )
        .await
        .0,
        200
    );
    relay.shutdown().await.unwrap();

    let relay = PrivateRelay::spawn(config).await.unwrap();
    let mut client = f.connect(&relay, &device).await.unwrap();
    assert_eq!(
        managed_request(
            &f,
            &relay,
            &host,
            "revoke",
            authorization.clone(),
            Some(secret)
        )
        .await
        .0,
        200
    );
    assert_closed(&mut client).await;
    assert_eq!(
        managed_request(&f, &relay, &host, "confirm", authorization, Some(secret))
            .await
            .0,
        409
    );
    assert!(f.connect(&relay, &device).await.is_err());
    relay.shutdown().await.unwrap();
}

async fn managed_request(
    fixture: &Fixture,
    relay: &PrivateRelay,
    key: &SecretKey,
    operation: &str,
    data: Value,
    secret: Option<&str>,
) -> (u16, Value) {
    let challenge = managed_challenge(fixture, relay, key).await;
    let envelope = managed_proof(
        key,
        operation,
        &challenge,
        challenge["deployment_id"].as_str().unwrap(),
        data,
    );
    managed_post(fixture, relay, operation, envelope, secret).await
}

const DEPLOYMENT_SECRET: &str = "6b31058b-21be-44d9-8739-4ee68101311c";

fn managed_config(fixture: &Fixture) -> Config {
    let path = fixture._dir.path().join("relay.toml");
    let mut config = std::fs::read_to_string(&path).unwrap();
    config.push_str(
        r#"
[managed]
bind_addr = "127.0.0.1:0"
public_origin = "https://control.example"
deployment_id = "test-deployment"
secret_file = "deployment-secret"
state_file = "managed.json"
"#,
    );
    std::fs::write(&path, config).unwrap();
    let mut secret = tempfile::NamedTempFile::new_in(fixture._dir.path()).unwrap();
    use std::io::Write;
    secret.write_all(DEPLOYMENT_SECRET.as_bytes()).unwrap();
    secret
        .persist(fixture._dir.path().join("deployment-secret"))
        .unwrap();
    Config::load(&path).unwrap()
}

async fn managed_challenge(fixture: &Fixture, relay: &PrivateRelay, key: &SecretKey) -> Value {
    let (status, challenge) = managed_post(
        fixture,
        relay,
        "challenge",
        json!({ "endpoint_id": key.public().to_string() }),
        None,
    )
    .await;
    assert_eq!(status, 200);
    challenge
}

fn managed_proof(
    key: &SecretKey,
    operation: &str,
    challenge: &Value,
    deployment: &str,
    data: Value,
) -> Value {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    let endpoint_id = key.public().to_string();
    let nonce = challenge["nonce"].as_str().unwrap();
    let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&data).unwrap());
    let transcript = [
        "meerkat-managed-v1",
        "https://control.example",
        deployment,
        operation,
        &endpoint_id,
        nonce,
        &payload,
    ]
    .join("\n");
    let signature = URL_SAFE_NO_PAD.encode(key.sign(transcript.as_bytes()).to_bytes());
    json!({ "endpoint_id": endpoint_id, "nonce": nonce, "payload": payload, "signature": signature })
}

async fn managed_post(
    fixture: &Fixture,
    relay: &PrivateRelay,
    operation: &str,
    value: Value,
    secret: Option<&str>,
) -> (u16, Value) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let addr = relay.control_addr().unwrap();
    let stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let mut stream = tokio_rustls::TlsConnector::from(Arc::new(fixture.roots.clone()))
        .connect("localhost".try_into().unwrap(), stream)
        .await
        .unwrap();
    let body = value.to_string();
    let authorization = secret
        .map(|secret| format!("Authorization: Bearer {secret}\r\n"))
        .unwrap_or_default();
    stream.write_all(format!("POST /v1/managed/{operation} HTTP/1.1\r\nHost: control.example\r\nConnection: close\r\nContent-Type: application/json\r\n{authorization}Content-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut bytes))
        .await
        .unwrap()
        .unwrap();
    let response = String::from_utf8(bytes).unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    (
        head.split_whitespace().nth(1).unwrap().parse().unwrap(),
        serde_json::from_str(body).unwrap(),
    )
}

#[tokio::test]
async fn managed_proof_binds_deployment_operation_endpoint_and_nonce() {
    let f = Fixture::new(&[]);
    let host = key(32);
    let other = key(33);
    let relay = PrivateRelay::spawn(managed_config(&f)).await.unwrap();
    assert_eq!(
        managed_post(
            &f,
            &relay,
            "challenge",
            json!({"endpoint_id": "a".repeat(17_000)}),
            None
        )
        .await
        .0,
        413,
    );
    let challenge = managed_challenge(&f, &relay, &host).await;
    let cross_deployment = managed_proof(
        &host,
        "register",
        &challenge,
        "another-deployment",
        json!({}),
    );
    let cross_endpoint =
        managed_proof(&other, "register", &challenge, "test-deployment", json!({}));
    let valid = managed_proof(&host, "register", &challenge, "test-deployment", json!({}));
    for (operation, envelope) in [
        ("register", cross_deployment),
        ("register", cross_endpoint),
        ("issue", valid.clone()),
    ] {
        assert_eq!(
            managed_post(&f, &relay, operation, envelope, Some(DEPLOYMENT_SECRET))
                .await
                .0,
            403
        );
    }
    assert_eq!(
        managed_post(
            &f,
            &relay,
            "register",
            valid.clone(),
            Some(DEPLOYMENT_SECRET)
        )
        .await
        .0,
        200
    );
    assert_eq!(
        managed_post(&f, &relay, "register", valid, Some(DEPLOYMENT_SECRET))
            .await
            .0,
        403
    );
    relay.shutdown().await.unwrap();
}

#[tokio::test]
async fn managed_ticket_has_one_winner_and_confirm_cancels_the_temporary_grant() {
    let f = Fixture::new(&[]);
    let host = key(34);
    let other_host = key(35);
    let first = key(36);
    let second = key(37);
    let relay = PrivateRelay::spawn(managed_config(&f)).await.unwrap();
    for host in [&host, &other_host] {
        assert_eq!(
            managed_request(
                &f,
                &relay,
                host,
                "register",
                json!({}),
                Some(DEPLOYMENT_SECRET)
            )
            .await
            .0,
            200
        );
    }
    let invitation = json!({"invitation_id": "first-invitation"});
    let (status, issued) = managed_request(
        &f,
        &relay,
        &host,
        "issue",
        invitation.clone(),
        Some(DEPLOYMENT_SECRET),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(
        managed_request(
            &f,
            &relay,
            &host,
            "issue",
            invitation,
            Some(DEPLOYMENT_SECRET)
        )
        .await
        .1,
        issued
    );
    let wrong_target =
        json!({"ticket": issued["ticket"], "host_endpoint_id": other_host.public().to_string()});
    assert_eq!(
        managed_request(&f, &relay, &first, "redeem", wrong_target, None)
            .await
            .0,
        403
    );
    let target = json!({"ticket": issued["ticket"], "host_endpoint_id": host.public().to_string()});
    let (a, b) = tokio::join!(
        managed_request(&f, &relay, &first, "redeem", target.clone(), None),
        managed_request(&f, &relay, &second, "redeem", target.clone(), None),
    );
    let (winner, other) = match (a.0, b.0) {
        (200, 409) => (&first, &second),
        (409, 200) => (&second, &first),
        statuses => panic!("expected exactly one successful redemption, got {statuses:?}"),
    };
    assert_eq!(
        managed_request(&f, &relay, winner, "redeem", target.clone(), None)
            .await
            .0,
        200
    );
    let mut temporary = f.connect(&relay, winner).await.unwrap();
    assert!(f.connect(&relay, other).await.is_err());
    let route_target = json!({"host_endpoint_id": host.public().to_string()});
    assert_eq!(
        managed_request(&f, &relay, winner, "lookup", route_target, None)
            .await
            .0,
        403
    );
    let authorization = json!({
        "device_endpoint_id": other.public().to_string(),
        "revision": 1,
        "invitation_id": "first-invitation",
    });
    assert_eq!(
        managed_request(
            &f,
            &relay,
            &host,
            "confirm",
            authorization,
            Some(DEPLOYMENT_SECRET)
        )
        .await
        .0,
        200
    );
    assert_closed(&mut temporary).await;
    assert_eq!(
        managed_request(&f, &relay, winner, "redeem", target, None)
            .await
            .0,
        403
    );
    assert!(f.connect(&relay, other).await.is_ok());
    relay.shutdown().await.unwrap();
}

#[tokio::test]
async fn managed_route_lookup_requires_the_targets_device_grant() {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    let host = key(38);
    let other_host = key(39);
    let device = key(40);
    let f = Fixture::new(&[]);
    let config = managed_config(&f);
    let relay = PrivateRelay::spawn(config.clone()).await.unwrap();
    assert!(matches!(
        PrivateRelay::spawn(config.clone()).await,
        Err(meerkat_connectivity_server::Error::Managed),
    ));
    for host in [&host, &other_host] {
        assert_eq!(
            managed_request(
                &f,
                &relay,
                host,
                "register",
                json!({}),
                Some(DEPLOYMENT_SECRET)
            )
            .await
            .0,
            200
        );
    }
    let signed_route = |revision: u64, signer: &SecretKey, ttl_ms: u64| {
        let record = URL_SAFE_NO_PAD.encode(
            json!({
                "endpoint_id": host.public().to_string(),
                "revision": revision,
                "expires_unix_ms": meerkat_connectivity::managed::unix_ms().unwrap() + ttl_ms,
                "direct": ["192.168.1.2:4000"],
                "relays": ["https://new-relay.example/"],
            })
            .to_string(),
        );
        let transcript = [
            "meerkat-managed-route-v1",
            "https://control.example",
            "test-deployment",
            &record,
        ]
        .join("\n");
        let signature = URL_SAFE_NO_PAD.encode(signer.sign(transcript.as_bytes()).to_bytes());
        json!({"record": record, "signature": signature})
    };
    assert_eq!(
        managed_request(
            &f,
            &relay,
            &host,
            "publish",
            signed_route(2, &other_host, 90_000),
            Some(DEPLOYMENT_SECRET)
        )
        .await
        .0,
        400
    );
    assert_eq!(
        managed_request(
            &f,
            &relay,
            &host,
            "publish",
            signed_route(2, &host, 140_000),
            Some(DEPLOYMENT_SECRET),
        )
        .await
        .0,
        400,
    );
    let route = signed_route(2, &host, 90_000);
    assert_eq!(
        managed_request(
            &f,
            &relay,
            &host,
            "publish",
            route.clone(),
            Some(DEPLOYMENT_SECRET)
        )
        .await
        .0,
        200
    );
    assert_eq!(
        managed_request(
            &f,
            &relay,
            &host,
            "publish",
            signed_route(1, &host, 90_000),
            Some(DEPLOYMENT_SECRET)
        )
        .await
        .0,
        409
    );
    let authorization = json!({"device_endpoint_id": device.public().to_string(), "revision": 1});
    let lookup = json!({"host_endpoint_id": host.public().to_string()});
    assert_eq!(
        managed_request(
            &f,
            &relay,
            &other_host,
            "confirm",
            authorization.clone(),
            Some(DEPLOYMENT_SECRET)
        )
        .await
        .0,
        200
    );
    assert_eq!(
        managed_request(&f, &relay, &device, "lookup", lookup.clone(), None)
            .await
            .0,
        403
    );
    assert_eq!(
        managed_request(
            &f,
            &relay,
            &host,
            "confirm",
            authorization.clone(),
            Some(DEPLOYMENT_SECRET)
        )
        .await
        .0,
        200
    );
    relay.shutdown().await.unwrap();

    let mut paused = config.clone();
    paused
        .managed
        .as_mut()
        .unwrap()
        .disabled_host_endpoint_ids
        .push(host.public());
    let relay = PrivateRelay::spawn(paused).await.unwrap();
    assert!(f.connect(&relay, &host).await.is_err());
    assert!(
        f.connect(&relay, &device).await.is_ok(),
        "the other Host still grants WSS"
    );
    assert_eq!(
        managed_request(&f, &relay, &device, "lookup", lookup.clone(), None)
            .await
            .0,
        403
    );
    relay.shutdown().await.unwrap();

    let relay = PrivateRelay::spawn(config).await.unwrap();
    assert_eq!(
        managed_request(&f, &relay, &device, "lookup", lookup.clone(), None).await,
        (200, route)
    );
    assert_eq!(
        managed_request(
            &f,
            &relay,
            &host,
            "revoke",
            authorization.clone(),
            Some(DEPLOYMENT_SECRET)
        )
        .await
        .0,
        200
    );
    assert_eq!(
        managed_request(&f, &relay, &device, "lookup", lookup, None)
            .await
            .0,
        403
    );
    assert!(
        f.connect(&relay, &device).await.is_ok(),
        "revoking one grant leaves the other Host's grant"
    );
    assert_eq!(
        managed_request(
            &f,
            &relay,
            &other_host,
            "revoke",
            authorization,
            Some(DEPLOYMENT_SECRET)
        )
        .await
        .0,
        200
    );
    assert!(f.connect(&relay, &device).await.is_err());
    write_ids(&f.config.admission_file, std::slice::from_ref(&device));
    assert!(
        f.connect(&relay, &device).await.is_ok(),
        "static allowlist must still grant WSS"
    );
    relay.shutdown().await.unwrap();
}

#[tokio::test]
async fn managed_cancel_wins_when_issuance_arrives_late() {
    let f = Fixture::new(&[]);
    let host = key(41);
    let relay = PrivateRelay::spawn(managed_config(&f)).await.unwrap();
    let secret = Some(DEPLOYMENT_SECRET);
    assert_eq!(
        managed_request(&f, &relay, &host, "register", json!({}), secret)
            .await
            .0,
        200
    );
    let invitation = json!({"invitation_id": "canceled-before-issue"});
    assert_eq!(
        managed_request(&f, &relay, &host, "cancel", invitation.clone(), secret)
            .await
            .0,
        200
    );
    assert_eq!(
        managed_request(&f, &relay, &host, "issue", invitation, secret)
            .await
            .0,
        409
    );
    relay.shutdown().await.unwrap();
}

#[tokio::test]
async fn losing_managed_state_closes_managed_connections_and_preserves_static_admission() {
    let host = key(42);
    let static_device = key(43);
    let f = Fixture::new(std::slice::from_ref(&static_device));
    let config = managed_config(&f);
    let relay = PrivateRelay::spawn(config.clone()).await.unwrap();
    assert_eq!(
        managed_request(
            &f,
            &relay,
            &host,
            "register",
            json!({}),
            Some(DEPLOYMENT_SECRET)
        )
        .await
        .0,
        200
    );
    let mut client = f.connect(&relay, &host).await.unwrap();
    std::fs::write(&config.managed.unwrap().state_file, "unreadable state").unwrap();
    assert_closed(&mut client).await;
    assert!(f.connect(&relay, &host).await.is_err());
    assert!(f.connect(&relay, &static_device).await.is_ok());
    relay.shutdown().await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn managed_startup_rejects_a_secret_readable_by_other_users() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new(&[]);
    let config = managed_config(&f);
    let secret_path = &config.managed.as_ref().unwrap().secret_file;
    std::fs::set_permissions(secret_path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(matches!(
        PrivateRelay::spawn(config).await,
        Err(meerkat_connectivity_server::Error::Managed),
    ));
}
