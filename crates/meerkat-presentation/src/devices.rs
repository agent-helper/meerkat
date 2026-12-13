//! What a client shows of a paired device.

/// Six uppercase hex digits of SHA-256 over a device's public key (SPKI DER, base64url):
/// a hint to tell devices apart by. Authentication always checks the full key.
pub fn short_fingerprint(public_key: &str) -> Option<String> {
    use base64::Engine as _;
    let der = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(public_key)
        .ok()?;
    let hash = ring::digest::digest(&ring::digest::SHA256, &der);
    Some(
        hash.as_ref()[..3]
            .iter()
            .map(|byte| format!("{byte:02X}"))
            .collect(),
    )
}
