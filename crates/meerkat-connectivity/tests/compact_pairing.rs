use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use data_encoding::BASE32_NOPAD;
use meerkat_connectivity::{identity::IdentityBinding, pairing_link::PairingCode};
use serde_json::Value;

#[test]
fn compact_pairing_codes_match_the_shared_wire_vectors() {
    let vectors: Value = serde_json::from_str(include_str!(
        "../../../proto/fixtures/connectivity/compact-pairing.json"
    ))
    .unwrap();
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../proto/fixtures/connectivity/pairing.json"
    ))
    .unwrap();
    let old_json = fixture["cases"][0]["json"].as_str().unwrap();
    let old_link = format!("meerkat://pair#{}", URL_SAFE_NO_PAD.encode(old_json));
    assert!(PairingCode::parse(&old_link).is_err());
    let invitation =
        meerkat_connectivity::pairing_link::PeerPairingLink::from_json(old_json).unwrap();
    let binding = invitation.binding();
    for vector in vectors["cases"].as_array().unwrap() {
        let link = vector["link"].as_str().unwrap();
        let code = PairingCode::parse(link).unwrap();
        assert!(code.verify_binding(binding).is_ok());
        let mut wrong = IdentityBinding {
            revision: binding.revision + 1,
            ..binding.clone()
        };
        assert!(code.verify_binding(&wrong).is_err());
        wrong = binding.clone();
        wrong.signature[0] ^= 1;
        assert!(code.verify_binding(&wrong).is_err());
        assert_eq!(
            code.invitation(),
            &std::array::from_fn::<_, 16, _>(|i| i as u8)
        );
        let candidates = code.candidates();
        let routes = serde_json::json!(
            candidates
                .addresses
                .iter()
                .map(|addr| { serde_json::json!({"host": addr.host(), "port": addr.port()}) })
                .collect::<Vec<_>>()
        );
        assert_eq!(routes, vector["addresses"]);
        assert_eq!(
            serde_json::json!(
                candidates
                    .relay_urls
                    .iter()
                    .map(url::Url::as_str)
                    .collect::<Vec<_>>()
            ),
            vector["relays"]
        );
        assert_eq!(
            PairingCode::new(
                binding,
                candidates.addresses,
                candidates.relay_urls,
                *code.invitation()
            )
            .unwrap()
            .to_link()
            .unwrap(),
            link
        );
        assert!(PairingCode::parse(&(link.to_owned() + "=")).is_err());
        assert!(PairingCode::parse(&link.to_ascii_lowercase()).is_err());
    }
}

#[test]
fn malformed_route_records_are_rejected() {
    let vectors: Value = serde_json::from_str(include_str!(
        "../../../proto/fixtures/connectivity/compact-pairing.json"
    ))
    .unwrap();
    let link = vectors["cases"][0]["link"].as_str().unwrap();
    let payload = BASE32_NOPAD
        .decode(link.strip_prefix("meerkat://pair#").unwrap().as_bytes())
        .unwrap();
    assert_eq!(payload.len(), 98);
    let fixed = &payload[..80];
    for bad_route in [
        &b""[..],
        &b"\x80\x00"[..],
        &b"\x24relay.example.com"[..],
        &b"\x1chost.example/a"[..],
        &b"\x22relay.example.com\x22relay.example.com"[..],
    ] {
        let link = format!(
            "meerkat://pair#{}",
            BASE32_NOPAD.encode(&[fixed, bad_route].concat())
        );
        assert!(PairingCode::parse(&link).is_err());
    }
}
