//! Strict peer pairing data. Parsing verifies integrity, never the trust origin.

use crate::{
    EndpointId,
    candidates::{DirectAddress, PeerCandidates},
    identity::{IdentityBinding, verify_binding},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use meerkat_protocol::view::DeviceRole;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use url::Url;

mod code;
pub use code::PairingCode;

const PREFIX: &str = "meerkat://pair#";
const MAX_JSON_BYTES: usize = 8192;
const MAX_LINK_BYTES: usize = 12 * 1024;

/// Deliberately never contains source JSON, a URL, or an invitation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("invalid peer pairing data")]
pub struct PairingLinkError;
type Result<T> = std::result::Result<T, PairingLinkError>;

/// Successful parsing proves a self-consistent signature, not who supplied it.
#[derive(Clone)]
pub struct PeerPairingLink {
    binding: IdentityBinding,
    addresses: Vec<DirectAddress>,
    relays: Vec<Url>,
    invitation: [u8; 32],
    host_name: String,
    role: DeviceRole,
    expires_unix_ms: u64,
}
impl std::fmt::Debug for PeerPairingLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PeerPairingLink")
            .field("host_id", &self.binding.host_id)
            .field("role", &self.role)
            .finish_non_exhaustive()
    }
}

/// An explicit caller assertion about how the link was obtained. Discovery, DNS,
/// self-signature validation, address edits and legacy TLS pins are not trust sources.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrustedPairingOrigin {
    Qr,
    AuthenticatedExport,
}
#[derive(Clone, Debug)]
pub struct TrustedPeerPairingLink {
    link: PeerPairingLink,
    origin: TrustedPairingOrigin,
}
impl TrustedPeerPairingLink {
    pub fn link(&self) -> &PeerPairingLink {
        &self.link
    }
    pub fn origin(&self) -> TrustedPairingOrigin {
        self.origin
    }
    pub fn public_record(&self) -> PeerHostRecord {
        PeerHostRecord {
            binding: self.link.binding.clone(),
            minimum_revision: self.link.binding.revision,
            addresses: self.link.addresses.clone(),
            relays: self.link.relays.clone(),
        }
    }
}
impl PeerPairingLink {
    /// Host-side construction uses the same strict validation as received JSON.
    pub fn new(
        binding: IdentityBinding,
        addresses: Vec<DirectAddress>,
        relays: Vec<Url>,
        invitation: [u8; 32],
        host_name: String,
        role: DeviceRole,
        expires_unix_ms: u64,
    ) -> Result<Self> {
        let candidate = Self {
            binding,
            addresses,
            relays,
            invitation,
            host_name,
            role,
            expires_unix_ms,
        };
        Self::from_json(&candidate.to_json()?)
    }
    /// Parses a synthetic invitation fixture with a complete signed binding.
    pub fn from_json(json: &str) -> Result<Self> {
        let wire: InviteWire = strict_json(json)?;
        if wire.host_name.len() > 256 {
            return Err(PairingLinkError);
        }
        let binding = wire.binding.validate()?;
        let (addresses, relays) = routes(wire.addresses, wire.relays, binding.endpoint_id)?;
        let invitation = fixed(&wire.invitation)?;
        let role = match wire.role.as_str() {
            "controller" => DeviceRole::Controller,
            "owner" => DeviceRole::Owner,
            _ => return Err(PairingLinkError),
        };
        Ok(Self {
            binding,
            addresses,
            relays,
            invitation,
            host_name: wire.host_name,
            role,
            expires_unix_ms: wire.expires_unix_ms.0,
        })
    }
    pub fn to_json(&self) -> Result<String> {
        encode_json(&InviteWire {
            binding: BindingWire::from(&self.binding),
            addresses: self.addresses.iter().map(AddressWire::from).collect(),
            relays: self.relays.iter().map(ToString::to_string).collect(),
            invitation: URL_SAFE_NO_PAD.encode(self.invitation),
            host_name: self.host_name.clone(),
            role: match self.role {
                DeviceRole::Owner => "owner",
                DeviceRole::Controller => "controller",
            }
            .into(),
            expires_unix_ms: Decimal(self.expires_unix_ms),
        })
    }
    /// The caller explicitly authorizes trusting the supplied business/network pin.
    pub fn trust(self, origin: TrustedPairingOrigin) -> TrustedPeerPairingLink {
        TrustedPeerPairingLink { link: self, origin }
    }
    pub fn binding(&self) -> &IdentityBinding {
        &self.binding
    }
    pub fn addresses(&self) -> &[DirectAddress] {
        &self.addresses
    }
    pub fn relays(&self) -> &[Url] {
        &self.relays
    }
    pub fn invitation(&self) -> &[u8; 32] {
        &self.invitation
    }
    pub fn host_name(&self) -> &str {
        &self.host_name
    }
    pub fn role(&self) -> DeviceRole {
        self.role
    }
    /// Advisory display value; the Host's single-use invitation expiry is authoritative.
    pub fn expires_unix_ms(&self) -> u64 {
        self.expires_unix_ms
    }
}

/// Reusable public data derived from an externally trusted link. No invitation or expiry.
/// `from_json` restores ONLY previously trusted local storage; importing arbitrary JSON
/// through this method cannot establish trust. Untrusted imports must use a pairing link
/// and an explicit `TrustedPairingOrigin` before replacing any stored record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerHostRecord {
    binding: IdentityBinding,
    minimum_revision: u64,
    addresses: Vec<DirectAddress>,
    relays: Vec<Url>,
}
impl PeerHostRecord {
    /// Build the saved record from the binding authenticated during pairing.
    pub fn from_verified_binding(
        binding: IdentityBinding,
        candidates: PeerCandidates,
    ) -> Result<Self> {
        if candidates.endpoint_id != binding.endpoint_id {
            return Err(PairingLinkError);
        }
        let record = Self {
            minimum_revision: binding.revision,
            binding,
            addresses: candidates.addresses,
            relays: candidates.relay_urls,
        };
        Self::from_wire(record.wire())
    }
    pub fn from_json(json: &str) -> Result<Self> {
        Self::from_wire(strict_json(json)?)
    }
    fn from_wire(wire: RecordWire) -> Result<Self> {
        let binding = wire.binding.validate()?;
        if wire.v != 2
            || wire.minimum_revision.0 == 0
            || wire.minimum_revision.0 != binding.revision
        {
            return Err(PairingLinkError);
        }
        let (addresses, relays) = routes(wire.addresses, wire.relays, binding.endpoint_id)?;
        let record = Self {
            binding,
            minimum_revision: wire.minimum_revision.0,
            addresses,
            relays,
        };
        encode_json(&record.wire())?;
        Ok(record)
    }
    pub fn to_json(&self) -> Result<String> {
        encode_json(&self.wire())
    }
    fn wire(&self) -> RecordWire {
        RecordWire {
            v: 2,
            binding: BindingWire::from(&self.binding),
            minimum_revision: Decimal(self.minimum_revision),
            addresses: self.addresses.iter().map(AddressWire::from).collect(),
            relays: self.relays.iter().map(ToString::to_string).collect(),
        }
    }
    pub fn binding(&self) -> &IdentityBinding {
        &self.binding
    }
    pub fn minimum_revision(&self) -> u64 {
        self.minimum_revision
    }
    pub fn candidates(&self) -> PeerCandidates {
        PeerCandidates {
            endpoint_id: self.binding.endpoint_id,
            addresses: self.addresses.clone(),
            relay_urls: self.relays.clone(),
        }
    }
    /// Address editing changes hints only and cannot modify any identity pin.
    pub fn set_routes(
        &mut self,
        addresses: Vec<DirectAddress>,
        relay_urls: Vec<Url>,
    ) -> Result<()> {
        let mut proposed = self.clone();
        proposed.addresses = addresses;
        proposed.relays = relay_urls;
        *self = Self::from_wire(proposed.wire())?;
        Ok(())
    }
    /// A signed revision can rotate the endpoint while retaining the pinned business
    /// identity. Equal revisions may only repeat the current endpoint. Business-key
    /// rotation requires a separate explicit authorization flow, never this method.
    pub fn update_binding(&mut self, binding: IdentityBinding) -> Result<()> {
        if binding.host_id != self.binding.host_id
            || binding.host_public_key != self.binding.host_public_key
            || binding.revision < self.minimum_revision
            || (binding.revision == self.minimum_revision
                && binding.endpoint_id != self.binding.endpoint_id)
        {
            return Err(PairingLinkError);
        }
        verify_binding(&binding, &self.binding.host_public_key).map_err(|_| PairingLinkError)?;
        if binding.signature.len() != 64 {
            return Err(PairingLinkError);
        }
        let mut proposed = self.clone();
        proposed.minimum_revision = binding.revision;
        proposed.binding = binding;
        *self = Self::from_wire(proposed.wire())?;
        Ok(())
    }
}

impl Serialize for PeerHostRecord {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        self.wire().serialize(serializer)
    }
}
impl<'de> Deserialize<'de> for PeerHostRecord {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let wire = RecordWire::deserialize(deserializer)
            .map_err(|_| serde::de::Error::custom(PairingLinkError))?;
        Self::from_wire(wire).map_err(serde::de::Error::custom)
    }
}

// Deriving Deserialize on structs (never an intermediate serde_json::Value/map)
// rejects duplicate known fields. deny_unknown_fields applies at every nesting level.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct InviteWire {
    binding: BindingWire,
    addresses: Vec<AddressWire>,
    relays: Vec<String>,
    invitation: String,
    host_name: String,
    role: String,
    expires_unix_ms: Decimal,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RecordWire {
    v: u8,
    binding: BindingWire,
    minimum_revision: Decimal,
    addresses: Vec<AddressWire>,
    relays: Vec<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct BindingWire {
    host_id: String,
    public_key: String,
    endpoint_id: String,
    revision: Decimal,
    signature: String,
}
impl BindingWire {
    fn validate(self) -> Result<IdentityBinding> {
        let public_key = fixed(&self.public_key)?;
        let endpoint_id =
            EndpointId::from_bytes(&fixed(&self.endpoint_id)?).map_err(|_| PairingLinkError)?;
        let signature: [u8; 64] = fixed(&self.signature)?;
        if public_key[0] != 4 {
            return Err(PairingLinkError);
        }
        let binding = IdentityBinding {
            host_id: self.host_id,
            host_public_key: public_key,
            endpoint_id,
            revision: self.revision.0,
            signature: signature.to_vec(),
        };
        verify_binding(&binding, &binding.host_public_key).map_err(|_| PairingLinkError)?;
        Ok(binding)
    }
}
impl From<&IdentityBinding> for BindingWire {
    fn from(b: &IdentityBinding) -> Self {
        Self {
            host_id: b.host_id.clone(),
            public_key: URL_SAFE_NO_PAD.encode(b.host_public_key),
            endpoint_id: URL_SAFE_NO_PAD.encode(b.endpoint_id.as_bytes()),
            revision: Decimal(b.revision),
            signature: URL_SAFE_NO_PAD.encode(&b.signature),
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AddressWire {
    host: String,
    port: u16,
}
impl From<&DirectAddress> for AddressWire {
    fn from(a: &DirectAddress) -> Self {
        Self {
            host: a.host().into(),
            port: a.port(),
        }
    }
}
fn routes(
    addresses: Vec<AddressWire>,
    relays: Vec<String>,
    endpoint_id: EndpointId,
) -> Result<(Vec<DirectAddress>, Vec<Url>)> {
    // Check raw byte limits before URL normalization, including discarded credentials.
    if relays.iter().any(|s| {
        s.len() > 512
            || s.bytes()
                .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
            || s.contains('@')
            || s.contains('\\')
    }) {
        return Err(PairingLinkError);
    }
    for relay in &relays {
        let (_, authority_and_path) = relay.split_once("://").ok_or(PairingLinkError)?;
        if let Some((_, path)) = authority_and_path.split_once('/')
            && !path.is_empty()
        {
            return Err(PairingLinkError);
        }
    }
    let addresses = addresses
        .into_iter()
        .map(|a| DirectAddress::new(a.host, a.port).map_err(|_| PairingLinkError))
        .collect::<Result<Vec<_>>>()?;
    let relays = relays
        .into_iter()
        .map(|r| Url::parse(&r).map_err(|_| PairingLinkError))
        .collect::<Result<Vec<_>>>()?;
    let candidates = PeerCandidates {
        endpoint_id,
        addresses,
        relay_urls: relays,
    };
    candidates.validate().map_err(|_| PairingLinkError)?;
    if candidates.relay_urls.iter().any(|r| r.port() == Some(0))
        || candidates
            .relay_urls
            .iter()
            .map(Url::as_str)
            .collect::<BTreeSet<_>>()
            .len()
            != candidates.relay_urls.len()
    {
        return Err(PairingLinkError);
    }
    Ok((candidates.addresses, candidates.relay_urls))
}
#[derive(Clone, Copy)]
struct Decimal(u64);
impl Serialize for Decimal {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(&self.0.to_string())
    }
}
impl<'de> Deserialize<'de> for Decimal {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        if text.is_empty()
            || (text.len() > 1 && text.starts_with('0'))
            || !text.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(serde::de::Error::custom("invalid canonical decimal"));
        }
        text.parse()
            .map(Self)
            .map_err(|_| serde::de::Error::custom("decimal overflow"))
    }
}
fn strict_json<T: serde::de::DeserializeOwned>(json: &str) -> Result<T> {
    if json.len() > MAX_JSON_BYTES {
        return Err(PairingLinkError);
    }
    serde_json::from_str(json).map_err(|_| PairingLinkError)
}
fn encode_json<T: Serialize>(value: &T) -> Result<String> {
    let json = serde_json::to_string(value).map_err(|_| PairingLinkError)?;
    if json.len() > MAX_JSON_BYTES {
        return Err(PairingLinkError);
    }
    Ok(json)
}
fn decode(text: &str) -> Result<Vec<u8>> {
    let bytes = URL_SAFE_NO_PAD.decode(text).map_err(|_| PairingLinkError)?;
    if URL_SAFE_NO_PAD.encode(&bytes) != text {
        return Err(PairingLinkError);
    }
    Ok(bytes)
}
fn fixed<const N: usize>(text: &str) -> Result<[u8; N]> {
    decode(text)?.try_into().map_err(|_| PairingLinkError)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> serde_json::Value {
        serde_json::from_str(include_str!(
            "../../../proto/fixtures/connectivity/pairing.json"
        ))
        .unwrap()
    }
    #[test]
    fn cross_language_pairing_vectors() {
        for case in fixture()["cases"].as_array().unwrap() {
            let parsed = PeerPairingLink::from_json(case["json"].as_str().unwrap());
            assert_eq!(
                parsed.is_ok(),
                case["accept"].as_bool().unwrap(),
                "{}: {:?}",
                case["name"],
                parsed
            );
        }
    }
    #[test]
    fn fixture_route_mutations_roundtrip_and_reject_zero_port_without_change() {
        let mut record = PeerHostRecord::from_json(&fixture()["publicRecord"].to_string()).unwrap();
        let before = record.to_json().unwrap();
        assert!(
            record
                .set_routes(
                    vec![],
                    vec![Url::parse("https://relay.example:0/").unwrap()]
                )
                .is_err()
        );
        assert_eq!(record.to_json().unwrap(), before);
        assert_eq!(serde_json::to_string(&record).unwrap(), before);
        record
            .set_routes(
                vec![DirectAddress::new("edited.example", 443).unwrap()],
                vec![Url::parse("https://relay.example/").unwrap()],
            )
            .unwrap();
        let after = record.to_json().unwrap();
        assert_eq!(
            PeerHostRecord::from_json(&after)
                .unwrap()
                .to_json()
                .unwrap(),
            after
        );
        let embedded: Vec<PeerHostRecord> = serde_json::from_str(&format!("[{after}]")).unwrap();
        assert_eq!(embedded[0].to_json().unwrap(), after);
        assert_eq!(
            record.binding().host_id,
            fixture()["publicRecord"]["binding"]["hostId"]
        );
        assert_eq!(record.minimum_revision(), 1);
    }

    #[test]
    fn public_record_mutations_enforce_canonical_byte_bound_before_commit() {
        use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
        let rng = ring::rand::SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng)
            .unwrap();
        let public_key = key.public_key().as_ref().try_into().unwrap();
        let endpoint_id = crate::SecretKey::from_bytes(&[7; 32]).public();
        // Valid UTF-8 HostId at its byte limit, with a larger JSON escaped representation.
        let host_id = "\u{1}".repeat(1024);
        let binding = |revision| {
            let transcript = meerkat_protocol::connectivity::binding_transcript(
                &host_id,
                &public_key,
                endpoint_id.as_bytes(),
                revision,
            );
            IdentityBinding {
                host_id: host_id.clone(),
                host_public_key: public_key,
                endpoint_id,
                revision,
                signature: key.sign(&rng, &transcript).unwrap().as_ref().to_vec(),
            }
        };
        let host = |index: usize, len: usize| {
            let letter = char::from(b'a' + index as u8).to_string();
            let full = format!(
                "{}.{}.{}.{}",
                letter.repeat(63),
                letter.repeat(63),
                letter.repeat(63),
                letter.repeat(61)
            );
            let mut text = full[..len].to_owned();
            if text.ends_with('.') {
                text.replace_range(len - 2.., &format!(".{letter}"));
            }
            text
        };
        let link = PeerPairingLink::new(
            binding(1),
            vec![],
            vec![],
            [0; 32],
            String::new(),
            DeviceRole::Controller,
            0,
        )
        .unwrap();
        let mut wire = link.trust(TrustedPairingOrigin::Qr).public_record().wire();
        wire.addresses = (0..7)
            .map(|i| AddressWire {
                host: host(i, 253),
                port: 443,
            })
            .collect();
        let excess = serde_json::to_string(&wire).unwrap().len() - 8192;
        assert!(excess < 252);
        wire.addresses[6].host = host(6, 253 - excess);
        let json = serde_json::to_string(&wire).unwrap();
        assert_eq!(json.len(), 8192);
        let mut record = PeerHostRecord::from_json(&json).unwrap();
        let before = record.to_json().unwrap();
        assert_eq!(before.len(), 8192);
        let mut addresses = record.candidates().addresses;
        addresses[6] = DirectAddress::new(host(6, 254 - excess), 443).unwrap();
        assert!(record.set_routes(addresses, vec![]).is_err());
        assert_eq!(record.to_json().unwrap(), before);
        assert!(record.update_binding(binding(u64::MAX)).is_err());
        assert_eq!(record.to_json().unwrap(), before);
        assert_eq!(serde_json::to_string(&record).unwrap(), before);
        assert_eq!(
            PeerHostRecord::from_json(&before)
                .unwrap()
                .to_json()
                .unwrap(),
            before
        );
        let embedded: Vec<PeerHostRecord> = serde_json::from_str(&format!("[{before}]")).unwrap();
        assert_eq!(embedded[0].to_json().unwrap(), before);
    }

    #[test]
    fn signed_binding_update_vectors_preserve_pins_and_revision_floor() {
        for case in fixture()["bindingUpdates"].as_array().unwrap() {
            let mut record = PeerHostRecord::from_json(&case["currentRecord"].to_string()).unwrap();
            let candidate: BindingWire =
                serde_json::from_value(case["candidateBinding"].clone()).unwrap();
            let before = record.to_json().unwrap();
            let result = record.update_binding(candidate.validate().unwrap());
            assert_eq!(
                result.is_ok(),
                case["accept"].as_bool().unwrap(),
                "{}",
                case["name"]
            );
            if result.is_err() {
                assert_eq!(record.to_json().unwrap(), before);
            }
        }
    }
    #[test]
    fn public_record_vectors_use_the_same_strict_embedded_deserializer() {
        for case in fixture()["recordCases"].as_array().unwrap() {
            let json = case["json"].as_str().unwrap();
            let expected = case["accept"].as_bool().unwrap();
            assert_eq!(
                PeerHostRecord::from_json(json).is_ok(),
                expected,
                "{}",
                case["name"]
            );
            assert_eq!(
                serde_json::from_str::<Vec<PeerHostRecord>>(&format!("[{json}]")).is_ok(),
                expected,
                "embedded {}",
                case["name"]
            );
        }
    }
    #[test]
    fn embedded_record_errors_never_echo_untrusted_payload_keys() {
        let mut record = fixture()["publicRecord"].clone();
        record["meerkat://pair#sensitive-invitation"] = true.into();
        let error =
            serde_json::from_str::<Vec<PeerHostRecord>>(&format!("[{record}]")).unwrap_err();
        assert!(!error.to_string().contains("sensitive-invitation"));
    }
    #[test]
    fn public_record_omits_invitation_and_retains_trust_pin_and_revision_floor() {
        let data = fixture();
        let parsed =
            PeerPairingLink::from_json(data["cases"][0]["json"].as_str().unwrap()).unwrap();
        let trusted = parsed.trust(TrustedPairingOrigin::Qr);
        let record = trusted.public_record();
        let encoded = record.to_json().unwrap();
        assert_eq!(serde_json::to_string(&record).unwrap(), encoded);
        let embedded: Vec<PeerHostRecord> = serde_json::from_str(&format!("[{encoded}]")).unwrap();
        assert_eq!(embedded[0].minimum_revision(), 1);
        let created = PeerPairingLink::new(
            trusted.link().binding().clone(),
            trusted.link().addresses().to_vec(),
            trusted.link().relays().to_vec(),
            *trusted.link().invitation(),
            trusted.link().host_name().into(),
            trusted.link().role(),
            trusted.link().expires_unix_ms(),
        )
        .unwrap();
        assert_eq!(
            created.to_json().unwrap(),
            trusted.link().to_json().unwrap()
        );
        assert!(!encoded.contains("invitation"));
        assert!(!encoded.contains("expires"));
        let mut restored = PeerHostRecord::from_json(&encoded).unwrap();
        assert_eq!(restored.minimum_revision(), 1);
        let latest =
            PeerPairingLink::from_json(data["cases"][1]["json"].as_str().unwrap()).unwrap();
        restored.update_binding(latest.binding().clone()).unwrap();
        assert_eq!(restored.minimum_revision(), u64::MAX);
        assert!(restored.update_binding(record.binding().clone()).is_err());
        let mut changed = latest.binding().clone();
        changed.host_id = "different".into();
        assert!(restored.update_binding(changed).is_err());
        let mut changed = latest.binding().clone();
        changed.host_public_key[2] ^= 1;
        assert!(restored.update_binding(changed).is_err());
        let mut obj: serde_json::Value = serde_json::from_str(&encoded).unwrap();
        obj["invitation"] = "not public".into();
        assert!(PeerHostRecord::from_json(&obj.to_string()).is_err());
        obj.as_object_mut().unwrap().remove("invitation");
        obj["minimumRevision"] = "2".into();
        assert!(PeerHostRecord::from_json(&obj.to_string()).is_err());
    }
}
