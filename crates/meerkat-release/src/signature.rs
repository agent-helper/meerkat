use ring::rand::SystemRandom;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};

use crate::{HostManifest, ReleaseError};

/// Trusted Ed25519 public keys for Desktop, Host and Relay releases.
pub const TRUSTED_KEYS: &[[u8; 32]] = &[[
    0x9f, 0x31, 0x4f, 0x51, 0x4f, 0x6c, 0xec, 0x53, 0x5a, 0xb8, 0x98, 0xa5, 0x27, 0x7a, 0xab, 0x91,
    0x2b, 0x72, 0x0d, 0x9f, 0xd1, 0xfc, 0xcf, 0x16, 0xf4, 0x34, 0xc6, 0xc3, 0xd8, 0x98, 0xe7, 0x46,
]];

/// Checks `signature` over the exact `bytes` of the manifest against `keys`, and only then
/// parses it. A parse success is never a verification success: nothing is parsed before a key
/// has verified the bytes.
pub fn verify_manifest(
    bytes: &[u8],
    signature: &[u8],
    keys: &[[u8; 32]],
) -> Result<HostManifest, ReleaseError> {
    verify_signature(bytes, signature, keys)?;
    serde_json::from_slice(bytes).map_err(|e| ReleaseError::Malformed(e.to_string()))
}

pub(crate) fn verify_signature(
    bytes: &[u8],
    signature: &[u8],
    keys: &[[u8; 32]],
) -> Result<(), ReleaseError> {
    if keys.is_empty() {
        return Err(ReleaseError::UnknownKey);
    }
    let verified = keys.iter().any(|key| {
        UnparsedPublicKey::new(&ED25519, key)
            .verify(bytes, signature)
            .is_ok()
    });
    if !verified {
        return Err(ReleaseError::BadSignature);
    }
    Ok(())
}

/// A fresh keypair: (PKCS#8 bytes, raw 32-byte public key).
pub fn generate_keypair() -> Result<(Vec<u8>, [u8; 32]), ReleaseError> {
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
        .map_err(|_| ReleaseError::Io("key generation failed".into()))?;
    let public = public_key(pkcs8.as_ref())?;
    Ok((pkcs8.as_ref().to_vec(), public))
}

pub fn public_key(pkcs8: &[u8]) -> Result<[u8; 32], ReleaseError> {
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8)
        .map_err(|_| ReleaseError::Malformed("invalid PKCS#8 ed25519 key".into()))?;
    pair.public_key()
        .as_ref()
        .try_into()
        .map_err(|_| ReleaseError::Malformed("unexpected public key length".into()))
}

/// Raw 64-byte signature over `bytes`.
pub fn sign(pkcs8: &[u8], bytes: &[u8]) -> Result<Vec<u8>, ReleaseError> {
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8)
        .map_err(|_| ReleaseError::Malformed("invalid PKCS#8 ed25519 key".into()))?;
    Ok(pair.sign(bytes).as_ref().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest_bytes() -> Vec<u8> {
        br#"{"version":"0.2.0","protocol_revision":3,"assets":[]}"#.to_vec()
    }

    #[test]
    fn signed_manifest_verifies_and_tampered_does_not() {
        let (pkcs8, public) = generate_keypair().unwrap();
        let bytes = manifest_bytes();
        let sig = sign(&pkcs8, &bytes).unwrap();
        assert_eq!(sig.len(), 64);
        let m = verify_manifest(&bytes, &sig, &[public]).unwrap();
        assert_eq!(m.version, "0.2.0");

        let mut tampered = bytes.clone();
        tampered[12] = b'9';
        assert!(matches!(
            verify_manifest(&tampered, &sig, &[public]),
            Err(ReleaseError::BadSignature)
        ));
        let mut bad_sig = sig.clone();
        bad_sig[0] ^= 1;
        assert!(matches!(
            verify_manifest(&bytes, &bad_sig, &[public]),
            Err(ReleaseError::BadSignature)
        ));
        assert!(matches!(
            verify_manifest(&bytes, &sig[..63], &[public]),
            Err(ReleaseError::BadSignature)
        ));
    }

    #[test]
    fn unknown_key_is_rejected() {
        let (pkcs8, _) = generate_keypair().unwrap();
        let (_, other) = generate_keypair().unwrap();
        let bytes = manifest_bytes();
        let sig = sign(&pkcs8, &bytes).unwrap();
        assert!(matches!(
            verify_manifest(&bytes, &sig, &[other]),
            Err(ReleaseError::BadSignature)
        ));
        assert!(matches!(
            verify_manifest(&bytes, &sig, &[]),
            Err(ReleaseError::UnknownKey)
        ));
    }

    #[test]
    fn any_listed_key_may_verify() {
        let (pkcs8, public) = generate_keypair().unwrap();
        let (_, other) = generate_keypair().unwrap();
        let bytes = manifest_bytes();
        let sig = sign(&pkcs8, &bytes).unwrap();
        assert!(verify_manifest(&bytes, &sig, &[other, public]).is_ok());
    }

    #[test]
    fn signed_garbage_is_malformed_not_ok() {
        let (pkcs8, public) = generate_keypair().unwrap();
        let sig = sign(&pkcs8, b"not json").unwrap();
        assert!(matches!(
            verify_manifest(b"not json", &sig, &[public]),
            Err(ReleaseError::Malformed(_))
        ));
    }

    #[test]
    fn release_keys_reject_an_unrelated_signer() {
        assert!(!TRUSTED_KEYS.is_empty());
        let (pkcs8, _) = generate_keypair().unwrap();
        let bytes = manifest_bytes();
        let sig = sign(&pkcs8, &bytes).unwrap();
        assert!(matches!(
            verify_manifest(&bytes, &sig, TRUSTED_KEYS),
            Err(ReleaseError::BadSignature)
        ));
    }
}
