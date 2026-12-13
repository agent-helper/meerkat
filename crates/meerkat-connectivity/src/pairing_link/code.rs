use super::{MAX_LINK_BYTES, PREFIX, PairingLinkError, Result};
use crate::{
    EndpointId,
    candidates::{DirectAddress, PeerCandidates},
    identity::{IdentityBinding, verify_binding},
};
use data_encoding::BASE32_NOPAD;
use meerkat_protocol::connectivity::{INVITATION_BYTES, binding_transcript};
use prost::encoding::{decode_varint, encode_varint, encoded_len_varint};
use ring::digest::{SHA256, digest};
use url::Url;

const MAX_PAYLOAD_BYTES: usize = 8192;
const ID_BYTES: usize = 32;
const DIGEST_BYTES: usize = 32;

/// The QR pins a network endpoint and the Host identity binding that it must
/// present before the client sends the single-use invitation.
#[derive(Clone)]
pub struct PairingCode {
    candidates: PeerCandidates,
    binding_digest: [u8; DIGEST_BYTES],
    invitation: [u8; INVITATION_BYTES],
}

impl std::fmt::Debug for PairingCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PairingCode(<redacted>)")
    }
}

impl PairingCode {
    pub fn new(
        binding: &IdentityBinding,
        addresses: Vec<DirectAddress>,
        relays: Vec<Url>,
        invitation: [u8; INVITATION_BYTES],
    ) -> Result<Self> {
        verify_binding(binding, &binding.host_public_key).map_err(|_| PairingLinkError)?;
        let candidates = PeerCandidates {
            endpoint_id: binding.endpoint_id,
            addresses,
            relay_urls: relays,
        };
        validate_routes(&candidates)?;
        Ok(Self {
            candidates,
            binding_digest: binding_digest(binding),
            invitation,
        })
    }

    pub fn parse(link: &str) -> Result<Self> {
        if link.len() > MAX_LINK_BYTES {
            return Err(PairingLinkError);
        }
        let fragment = link.strip_prefix(PREFIX).ok_or(PairingLinkError)?;
        let bytes = BASE32_NOPAD
            .decode(fragment.as_bytes())
            .map_err(|_| PairingLinkError)?;
        if bytes.len() > MAX_PAYLOAD_BYTES || BASE32_NOPAD.encode(&bytes) != fragment {
            return Err(PairingLinkError);
        }
        let (id, remainder) = bytes
            .split_first_chunk::<ID_BYTES>()
            .ok_or(PairingLinkError)?;
        let (binding_digest, remainder) = remainder
            .split_first_chunk::<DIGEST_BYTES>()
            .ok_or(PairingLinkError)?;
        let (invitation, mut routes) = remainder
            .split_first_chunk::<INVITATION_BYTES>()
            .ok_or(PairingLinkError)?;
        let endpoint_id = EndpointId::from_bytes(id).map_err(|_| PairingLinkError)?;
        let mut candidates = PeerCandidates {
            endpoint_id,
            addresses: Vec::new(),
            relay_urls: Vec::new(),
        };
        while !routes.is_empty() {
            let before = routes.len();
            let header = decode_varint(&mut routes).map_err(|_| PairingLinkError)?;
            if before - routes.len() != encoded_len_varint(header) {
                return Err(PairingLinkError);
            }
            let len = usize::try_from(header >> 1).map_err(|_| PairingLinkError)?;
            let (authority, remaining) = routes.split_at_checked(len).ok_or(PairingLinkError)?;
            routes = remaining;
            let authority = std::str::from_utf8(authority).map_err(|_| PairingLinkError)?;
            if header & 1 == 0 {
                let relay =
                    Url::parse(&format!("https://{authority}/")).map_err(|_| PairingLinkError)?;
                if relay_authority(&relay)? != authority {
                    return Err(PairingLinkError);
                }
                candidates.relay_urls.push(relay);
            } else {
                let direct =
                    DirectAddress::parse_authority(authority).map_err(|_| PairingLinkError)?;
                if direct.authority() != authority {
                    return Err(PairingLinkError);
                }
                candidates.addresses.push(direct);
            }
        }
        validate_routes(&candidates)?;
        Ok(Self {
            candidates,
            binding_digest: *binding_digest,
            invitation: *invitation,
        })
    }

    pub fn to_link(&self) -> Result<String> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(self.endpoint_id().as_bytes());
        bytes.extend_from_slice(&self.binding_digest);
        bytes.extend_from_slice(&self.invitation);
        for relay in self.relays() {
            push_route(&mut bytes, relay_authority(relay)?, 0);
        }
        for direct in self.addresses() {
            push_route(&mut bytes, &direct.authority(), 1);
        }
        let link = format!("{PREFIX}{}", BASE32_NOPAD.encode(&bytes));
        if bytes.len() > MAX_PAYLOAD_BYTES || link.len() > MAX_LINK_BYTES {
            return Err(PairingLinkError);
        }
        Ok(link)
    }

    pub fn endpoint_id(&self) -> EndpointId {
        self.candidates.endpoint_id
    }
    pub fn binding_digest(&self) -> &[u8; DIGEST_BYTES] {
        &self.binding_digest
    }
    pub fn invitation(&self) -> &[u8; INVITATION_BYTES] {
        &self.invitation
    }
    pub fn addresses(&self) -> &[DirectAddress] {
        &self.candidates.addresses
    }
    pub fn relays(&self) -> &[Url] {
        &self.candidates.relay_urls
    }
    pub fn candidates(&self) -> PeerCandidates {
        self.candidates.clone()
    }

    pub fn verify_binding(&self, binding: &IdentityBinding) -> Result<()> {
        if binding.endpoint_id != self.endpoint_id()
            || binding_digest(binding) != self.binding_digest
        {
            return Err(PairingLinkError);
        }
        verify_binding(binding, &binding.host_public_key).map_err(|_| PairingLinkError)
    }
}

fn validate_routes(candidates: &PeerCandidates) -> Result<()> {
    candidates.validate().map_err(|_| PairingLinkError)?;
    if candidates.addresses.is_empty() && candidates.relay_urls.is_empty() {
        return Err(PairingLinkError);
    }
    Ok(())
}

fn binding_digest(binding: &IdentityBinding) -> [u8; DIGEST_BYTES] {
    let transcript = binding_transcript(
        &binding.host_id,
        &binding.host_public_key,
        binding.endpoint_id.as_bytes(),
        binding.revision,
    );
    digest(&SHA256, &transcript)
        .as_ref()
        .try_into()
        .expect("SHA-256 length")
}

fn relay_authority(relay: &Url) -> Result<&str> {
    relay
        .as_str()
        .strip_prefix("https://")
        .and_then(|url| url.strip_suffix('/'))
        .ok_or(PairingLinkError)
}

fn push_route(bytes: &mut Vec<u8>, authority: &str, tag: u64) {
    encode_varint(((authority.len() as u64) << 1) | tag, bytes);
    bytes.extend_from_slice(authority.as_bytes());
}
