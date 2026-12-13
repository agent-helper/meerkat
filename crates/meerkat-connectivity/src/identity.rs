//! P-256 business identity binds a QUIC endpoint; addresses never grant authority.
use crate::EndpointId;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use meerkat_protocol::connectivity::binding_transcript;

/// DER prefix of a P-256 SubjectPublicKeyInfo; the 65-byte uncompressed point follows.
const P256_SPKI_PREFIX: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
    0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];

/// Encodes a peer public key in the Host's persisted device-key format.
pub fn encode_p256_spki(point: &[u8; 65]) -> String {
    let mut der = [0; P256_SPKI_PREFIX.len() + 65];
    let (prefix, public_key) = der.split_at_mut(P256_SPKI_PREFIX.len());
    prefix.copy_from_slice(&P256_SPKI_PREFIX);
    public_key.copy_from_slice(point);
    URL_SAFE_NO_PAD.encode(der)
}

/// Reads an uncompressed P-256 point from a persisted base64url SPKI.
pub fn decode_p256_spki(encoded: &str) -> Option<[u8; 65]> {
    let der = URL_SAFE_NO_PAD.decode(encoded).ok()?;
    let point: [u8; 65] = der.strip_prefix(&P256_SPKI_PREFIX)?.try_into().ok()?;
    (point[0] == 0x04).then_some(point)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityBinding {
    pub host_id: String,
    pub host_public_key: [u8; 65],
    pub endpoint_id: EndpointId,
    pub revision: u64,
    pub signature: Vec<u8>,
}
#[derive(Debug, thiserror::Error)]
#[error("peer identity proof rejected")]
pub struct IdentityError;

pub fn verify_signature(
    key: &[u8; 65],
    data: &[u8],
    signature: &[u8],
) -> Result<(), IdentityError> {
    ring::signature::UnparsedPublicKey::new(&ring::signature::ECDSA_P256_SHA256_FIXED, key)
        .verify(data, signature)
        .map_err(|_| IdentityError)
}
pub fn verify_binding(
    binding: &IdentityBinding,
    trusted_host_key: &[u8; 65],
) -> Result<(), IdentityError> {
    if binding.host_public_key != *trusted_host_key
        || binding.host_id.is_empty()
        || binding.host_id.len() > 1024
        || binding.revision == 0
    {
        return Err(IdentityError);
    }
    verify_signature(
        trusted_host_key,
        &binding_transcript(
            &binding.host_id,
            trusted_host_key,
            binding.endpoint_id.as_bytes(),
            binding.revision,
        ),
        &binding.signature,
    )
}
pub fn verify_peer_binding(
    binding: &IdentityBinding,
    trusted_host_key: &[u8; 65],
    expected_host: &str,
    expected_endpoint: EndpointId,
    minimum_revision: u64,
) -> Result<(), IdentityError> {
    if binding.host_id != expected_host
        || binding.endpoint_id != expected_endpoint
        || binding.revision < minimum_revision
    {
        return Err(IdentityError);
    }
    verify_binding(binding, trusted_host_key)
}
impl TryFrom<meerkat_protocol::v1::PeerIdentityBinding> for IdentityBinding {
    type Error = IdentityError;
    fn try_from(value: meerkat_protocol::v1::PeerIdentityBinding) -> Result<Self, Self::Error> {
        let bytes: [u8; 32] = value.endpoint_id.try_into().map_err(|_| IdentityError)?;
        Ok(Self {
            host_id: value.host_id,
            host_public_key: value
                .host_public_key
                .try_into()
                .map_err(|_| IdentityError)?,
            endpoint_id: EndpointId::from_bytes(&bytes).map_err(|_| IdentityError)?,
            revision: value.revision,
            signature: value.signature,
        })
    }
}
impl From<&IdentityBinding> for meerkat_protocol::v1::PeerIdentityBinding {
    fn from(value: &IdentityBinding) -> Self {
        Self {
            host_id: value.host_id.clone(),
            host_public_key: value.host_public_key.to_vec(),
            endpoint_id: value.endpoint_id.as_bytes().to_vec(),
            revision: value.revision,
            signature: value.signature.clone(),
        }
    }
}
