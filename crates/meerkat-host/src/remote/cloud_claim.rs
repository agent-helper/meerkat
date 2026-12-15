//! Signing for the Meerkat Cloud Host ownership claim protocol.

use super::peer::identity::network_key_path;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use meerkat_connectivity::{SecretKey, managed::endpoint_hex};
use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

const PURPOSE: &str = "meerkat.host-claim.v1";
const MAX_LIFETIME_SECS: u64 = 300;
const MAX_ENCODED_BYTES: usize = 1024;

/// The trusted destination and the specific claim authorized by the local caller.
#[derive(Clone, Copy)]
pub struct Approval<'a> {
    pub origin: &'a str,
    pub account_id: &'a str,
    pub challenge_id: &'a str,
}

/// Sign using an existing endpoint identity. The caller must obtain local authorization.
pub fn sign_for_instance(
    config_dir: &Path,
    encoded: &str,
    approval: Approval<'_>,
) -> Result<String, &'static str> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "Host clock is before the Unix epoch")?
        .as_secs();
    sign(encoded, approval, &load_key(config_dir)?, now)
}

/// Read the public endpoint ID of an existing Host instance.
pub fn endpoint_for_instance(config_dir: &Path) -> Result<String, &'static str> {
    Ok(endpoint_hex(load_key(config_dir)?.public()))
}

fn load_key(config_dir: &Path) -> Result<SecretKey, &'static str> {
    let key = std::fs::read(network_key_path(config_dir))
        .map_err(|_| "cannot read stored Host endpoint identity")?;
    let seed = key
        .try_into()
        .map_err(|_| "invalid stored Host endpoint identity")?;
    Ok(SecretKey::from_bytes(&seed))
}

fn canonical_uuid(value: &str) -> Option<Uuid> {
    let id = Uuid::parse_str(value).ok()?;
    (id.hyphenated().to_string() == value).then_some(id)
}

fn sign(
    encoded: &str,
    approval: Approval<'_>,
    key: &SecretKey,
    now: u64,
) -> Result<String, &'static str> {
    let Approval {
        origin,
        account_id,
        challenge_id,
    } = approval;
    let url = url::Url::parse(origin).map_err(|_| "expected a canonical HTTPS origin")?;
    if url.scheme() != "https" || url.origin().ascii_serialization() != origin {
        return Err("expected a canonical HTTPS origin");
    }
    if canonical_uuid(account_id).is_none() {
        return Err("expected a canonical UUID for the approved account");
    }
    if !canonical_uuid(challenge_id).is_some_and(|id| {
        id.get_version() == Some(uuid::Version::Random)
            && id.get_variant() == uuid::Variant::RFC4122
    }) {
        return Err("expected a canonical v4 UUID for the approved challenge");
    }
    if encoded.len() > MAX_ENCODED_BYTES {
        return Err("claim challenge is too large");
    }
    let bytes = B64.decode(encoded).map_err(|_| "invalid claim encoding")?;
    let payload = std::str::from_utf8(&bytes).map_err(|_| "invalid claim payload")?;
    let expires = payload
        .split_terminator('\n')
        .nth(5)
        .and_then(|field| field.parse::<u64>().ok())
        .ok_or("invalid claim expiry")?;
    let endpoint = endpoint_hex(key.public());
    let expected =
        format!("{PURPOSE}\n{origin}\n{account_id}\n{endpoint}\n{challenge_id}\n{expires}\n");
    if payload != expected {
        return Err("claim does not match the approved context or local endpoint");
    }
    if expires <= now || expires - now > MAX_LIFETIME_SECS {
        return Err("claim expiry is outside the allowed 300-second window");
    }
    Ok(B64.encode(key.sign(&bytes).to_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_799_999_800;

    #[test]
    fn matches_the_cloud_interoperability_vector() {
        let vector: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/cloud-claim-v1.json")).unwrap();
        let field = |name: &str| vector[name].as_str().unwrap();
        let key = SecretKey::from_bytes(&std::array::from_fn(|i| i as u8));
        let approval = Approval {
            origin: field("origin"),
            account_id: field("account_id"),
            challenge_id: field("id"),
        };
        let encoded = field("signing_bytes");
        assert_eq!(
            sign(encoded, approval, &key, NOW).unwrap(),
            field("signature")
        );
        assert!(sign(encoded, approval, &key, NOW - 101).is_err());
        assert!(sign(encoded, approval, &key, NOW + 200).is_err());
        assert!(sign(encoded, approval, &SecretKey::from_bytes(&[42; 32]), NOW).is_err());

        let original = B64.decode(encoded).unwrap();
        let original = std::str::from_utf8(&original).unwrap();
        for (from, to) in [
            ("meerkat.host-claim.v1", "meerkat.host-claim.v2"),
            ("https://cloud.example.com", "https://other.example.com"),
            (field("account_id"), "10000000-0000-4000-8000-000000000001"),
            (field("id"), "10000000-0000-4000-8000-000000000002"),
            ("1800000000", "01800000000"),
            ("\n", "\r\n"),
        ] {
            assert!(sign(&B64.encode(original.replace(from, to)), approval, &key, NOW).is_err());
        }
        assert!(sign(&B64.encode(original.trim_end()), approval, &key, NOW).is_err());
    }
}
