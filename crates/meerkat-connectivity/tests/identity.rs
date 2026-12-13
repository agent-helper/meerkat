use meerkat_connectivity::identity::{
    IdentityBinding, verify_binding, verify_peer_binding, verify_signature,
};
use meerkat_protocol::connectivity::{PeerCapabilities, auth_transcript, binding_transcript};
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};

fn signer() -> EcdsaKeyPair {
    let rng = ring::rand::SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng).unwrap()
}
fn binding(key: &EcdsaKeyPair) -> IdentityBinding {
    let public_key = key.public_key().as_ref().try_into().unwrap();
    let endpoint_id = meerkat_connectivity::SecretKey::from_bytes(&[7; 32]).public();
    let data = binding_transcript("host", &public_key, endpoint_id.as_bytes(), 2);
    IdentityBinding {
        host_id: "host".into(),
        host_public_key: public_key,
        endpoint_id,
        revision: 2,
        signature: key
            .sign(&ring::rand::SystemRandom::new(), &data)
            .unwrap()
            .as_ref()
            .to_vec(),
    }
}
#[test]
fn bindings_require_trusted_business_key_expected_network_identity_and_revision() {
    let key = signer();
    let binding = binding(&key);
    verify_binding(&binding, &binding.host_public_key).unwrap();
    verify_peer_binding(
        &binding,
        &binding.host_public_key,
        "host",
        binding.endpoint_id,
        2,
    )
    .unwrap();
    assert!(
        verify_peer_binding(
            &binding,
            &binding.host_public_key,
            "host",
            meerkat_connectivity::SecretKey::from_bytes(&[8; 32]).public(),
            2
        )
        .is_err()
    );
    assert!(
        verify_peer_binding(
            &binding,
            &binding.host_public_key,
            "other",
            binding.endpoint_id,
            2
        )
        .is_err()
    );
    assert!(
        verify_peer_binding(
            &binding,
            &binding.host_public_key,
            "host",
            binding.endpoint_id,
            3
        )
        .is_err()
    );
    assert!(
        verify_binding(
            &binding,
            &signer().public_key().as_ref().try_into().unwrap()
        )
        .is_err()
    );
    let mut forged = binding.clone();
    forged.revision = 3;
    assert!(verify_binding(&forged, &binding.host_public_key).is_err());
}
#[test]
fn device_proof_cannot_replay_on_a_different_connection_or_capabilities() {
    let key = signer();
    let public_key = key.public_key().as_ref().try_into().unwrap();
    let caps = PeerCapabilities {
        max_frame_bytes: 1048576,
        max_bulk_streams: 2,
    };
    let data = auth_transcript(
        &[1; 32], &[2; 32], &[3; 32], &[4; 32], &[5; 32], "device", caps,
    );
    let signature = key.sign(&ring::rand::SystemRandom::new(), &data).unwrap();
    verify_signature(&public_key, &data, signature.as_ref()).unwrap();
    let replay = auth_transcript(
        &[1; 32], &[2; 32], &[3; 32], &[9; 32], &[5; 32], "device", caps,
    );
    assert!(verify_signature(&public_key, &replay, signature.as_ref()).is_err());
    let changed = auth_transcript(
        &[1; 32],
        &[2; 32],
        &[3; 32],
        &[4; 32],
        &[5; 32],
        "device",
        PeerCapabilities {
            max_bulk_streams: 1,
            ..caps
        },
    );
    assert!(verify_signature(&public_key, &changed, signature.as_ref()).is_err());
}

#[test]
fn public_signature_fixture_matches_swift_and_webcrypto() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../proto/fixtures/connectivity/signature.json"
    ))
    .unwrap();
    let hex = |name: &str| -> Vec<u8> {
        fixture[name]
            .as_str()
            .unwrap()
            .as_bytes()
            .chunks(2)
            .map(|v| u8::from_str_radix(std::str::from_utf8(v).unwrap(), 16).unwrap())
            .collect()
    };
    let key: [u8; 65] = hex("public_sec1_hex").try_into().unwrap();
    let mut message = hex("message_hex");
    let signature = hex("signature_p1363_hex");
    assert_eq!(
        message,
        include_bytes!("../../../proto/fixtures/connectivity/auth.bin")
    );
    verify_signature(&key, &message, &signature).unwrap();
    *message.last_mut().unwrap() ^= 1;
    assert!(verify_signature(&key, &message, &signature).is_err());
}
