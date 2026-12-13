use meerkat_connectivity::{SecretKey, managed::*};

#[test]
fn signed_route_requires_the_expected_endpoint_deployment_and_freshness() {
    let key = SecretKey::generate();
    let config = ControlConfig {
        origin: "https://control.example".into(),
        deployment_id: "home".into(),
    };
    let client = ControlClient::new(config.clone(), key.clone()).unwrap();
    let now = unix_ms().unwrap();
    let record = RouteRecord {
        endpoint_id: endpoint_hex(key.public()),
        revision: 7,
        expires_unix_ms: now + 60_000,
        direct: vec!["192.0.2.10:47615".into()],
        relays: vec!["https://relay.example/".into()],
    };
    let signed = client.sign_route(&record).unwrap();
    assert_eq!(signed.verify(&config, key.public(), now).unwrap(), record);
    assert!(signed.verify(&config, key.public(), now + 60_000).is_err());
    assert!(
        signed
            .verify(&config, SecretKey::generate().public(), now)
            .is_err()
    );
    let another_deployment = ControlConfig {
        deployment_id: "office".into(),
        ..config
    };
    assert!(
        signed
            .verify(&another_deployment, key.public(), now)
            .is_err()
    );
}

#[test]
fn managed_invitation_preserves_the_host_code_and_accepts_legacy_codes() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../proto/fixtures/connectivity/compact-pairing.json"
    ))
    .unwrap();
    let legacy = fixture["cases"][0]["link"].as_str().unwrap();
    let (original, extension) = parse_invitation(legacy).unwrap();
    assert!(extension.is_none());
    let config = ControlConfig {
        origin: "https://relay.example:9443".into(),
        deployment_id: "home".into(),
    };
    let link = encode_invitation(legacy, &config, Some("ticket_1")).unwrap();
    let (code, managed) = parse_invitation(&link).unwrap();
    assert_eq!(code.to_link().unwrap(), original.to_link().unwrap());
    let managed = managed.unwrap();
    assert_eq!(managed.control, config);
    assert_eq!(managed.ticket.as_deref(), Some("ticket_1"));
    assert!(encode_invitation(legacy, &config, Some("not a token")).is_err());
}
