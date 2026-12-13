#![cfg(feature = "test-support")]
use meerkat_client::{ClientError, CredentialStore, pairing_link::PairingCode};
use meerkat_connectivity::{ConnectivityConfig, Endpoint, PeerAddress, SecretKey};
use meerkat_protocol::{
    decode_frame_ref, encode_frame,
    ipc::{read_frame, write_frame},
    v1 as pb,
};
use prost::Message;
use std::{
    io::{BufRead, Write},
    process::{Command, Stdio},
    sync::Mutex,
    time::Duration,
};

struct Memory(Mutex<Option<Vec<u8>>>);
impl CredentialStore for Memory {
    fn load(&self, _: &str) -> Result<Option<Vec<u8>>, ClientError> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn add(&self, _: &str, bytes: &[u8]) -> Result<bool, ClientError> {
        *self.0.lock().unwrap() = Some(bytes.to_vec());
        Ok(true)
    }
}
#[tokio::test]
#[ignore = "build --example peer-mobile-harness --features test-support first"]
async fn private_harness_exports_0600_invitation_and_pairs_real_host_direct_and_private_tls_relay()
{
    for relayed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("invitation.json");
        let binary = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("examples/peer-mobile-harness");
        let mut command = Command::new(binary);
        command.args([
            "--private-output",
            output.to_str().unwrap(),
            "--lifetime-seconds",
            "60",
        ]);
        let relay = if relayed {
            let (relay, cert) = meerkat_connectivity::test_support::relay().await;
            let url: url::Url = format!("https://{}/", relay.https_addr().unwrap())
                .parse()
                .unwrap();
            let ca = dir.path().join("ca.der");
            std::fs::write(&ca, &cert).unwrap();
            command.args([
                "--relay",
                url.as_str(),
                "--relay-ca-der",
                ca.to_str().unwrap(),
            ]);
            Some((relay, cert, url))
        } else {
            None
        };
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let line = tokio::task::spawn_blocking(move || {
            let mut line = String::new();
            std::io::BufReader::new(stdout)
                .read_line(&mut line)
                .unwrap();
            line
        })
        .await
        .unwrap();
        assert_eq!(
            line.trim(),
            "Host mobile fixture ready; invitation is in the private output file."
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&output).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let data: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&output).unwrap()).unwrap();
        let config_dir = std::path::PathBuf::from(data["configDir"].as_str().unwrap());
        assert!(config_dir.is_dir());
        assert_eq!(data["serviceProfile"], "mobile");
        let invite = PairingCode::parse(data["pairingLink"].as_str().unwrap()).unwrap();
        let endpoint = if let Some((_, cert, url)) = &relay {
            meerkat_connectivity::test_support::relay_endpoint(url.clone(), cert.clone(), 93).await
        } else {
            Endpoint::bind(
                ConnectivityConfig {
                    bind_addr: "127.0.0.1:0".parse().unwrap(),
                    ..Default::default()
                },
                SecretKey::generate(),
            )
            .await
            .unwrap()
        };
        let address = PeerAddress {
            endpoint_id: invite.endpoint_id(),
            relay_urls: invite.relays().to_vec(),
            direct_addrs: if relayed {
                vec![]
            } else {
                invite
                    .addresses()
                    .iter()
                    .map(|a| format!("{}:{}", a.host(), a.port()).parse().unwrap())
                    .collect()
            },
        };
        let connection = endpoint.connect(address).await.unwrap();
        let established = meerkat_client::peer::pair_peer_from_code(
            connection,
            &invite,
            &[],
            "fixture-phone",
            &Memory(Mutex::new(None)),
            "fixture-device-key",
        )
        .await
        .unwrap();
        if relayed {
            assert!(matches!(
                established.peer.connection.path(),
                meerkat_connectivity::PathState::Relay
            ));
        }
        let mut transport = meerkat_connectivity::control::into_stream(
            established.peer.connection,
            established.peer.control,
            1024 * 1024,
        )
        .unwrap();
        write_frame(
            &mut transport,
            &encode_frame(&pb::ClientMessage {
                kind: Some(pb::client_message::Kind::ServiceHello(pb::ServiceHello {
                    request_id: "fixture-hello".into(),
                    profile: pb::ClientProfile::Mobile as i32,
                    protocol_revision: meerkat_protocol::view::ProtocolRevision::CURRENT.0,
                })),
            }),
        )
        .await
        .unwrap();
        let bytes = read_frame(&mut transport).await.unwrap();
        let pb::host_message::Kind::ServiceWelcome(welcome) =
            pb::HostMessage::decode(decode_frame_ref(&bytes).unwrap())
                .unwrap()
                .kind
                .unwrap()
        else {
            panic!("mobile welcome")
        };
        assert_eq!(
            welcome.identity.unwrap().host_id,
            established.binding.host_id
        );
        assert_eq!(welcome.role, pb::DeviceRole::Controller as i32);
        drop(transport);
        child.stdin.as_mut().unwrap().write_all(b"stop\n").unwrap();
        let status = tokio::time::timeout(
            Duration::from_secs(20),
            tokio::task::spawn_blocking(move || child.wait().unwrap()),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(status.success());
        assert!(!output.exists());
        assert!(!config_dir.exists());
        drop(endpoint);
        if let Some((relay, _, _)) = relay {
            relay.shutdown().await.unwrap();
        }
    }
}
