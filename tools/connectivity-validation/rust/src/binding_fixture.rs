//! Public deterministic TEST key; never use this key or fixture as a production credential.
use p256::ecdsa::{
    Signature, SigningKey,
    signature::{Signer, Verifier},
};
fn hex(b: &[u8]) -> String {
    b.iter().map(|v| format!("{v:02x}")).collect()
}
fn main() {
    let key = SigningKey::from_bytes((&[1u8; 32]).into()).unwrap();
    let network = iroh::SecretKey::from_bytes(&[2u8; 32]).public();
    let mut message = b"meerkat-g0-capability-fixture-v1\0".to_vec();
    message.extend_from_slice(network.as_bytes());
    message.extend_from_slice(&[3u8; 32]);
    let signature: Signature = key.sign(&message);
    let verify = key.verifying_key();
    assert!(verify.verify(&message, &signature).is_ok());
    let mut wrong = message.clone();
    *wrong.last_mut().unwrap() ^= 1;
    assert!(verify.verify(&wrong, &signature).is_err());
    println!(
        "{}",
        serde_json::json!({"purpose":"public test vector; API compatibility only, not production authentication protocol","algorithm":"ECDSA-P256-SHA256","public_sec1_hex":hex(verify.to_encoded_point(false).as_bytes()),"message_hex":hex(&message),"signature_p1363_hex":hex(&signature.to_bytes()),"wrong_message_hex":hex(&wrong),"network_id":network.to_string(),"exporter_hex":hex(&[3u8;32])})
    );
}
