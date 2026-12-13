//! Private validation metadata beside the actual compact code used by clients.
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use meerkat_connectivity::{
    candidates::{DirectAddress, PeerCandidates},
    identity::IdentityBinding,
    pairing_link::{PairingCode, PeerHostRecord},
};
use meerkat_host::remote::peer::pairing::Invitation;
use meerkat_protocol::view::DeviceRole;
use serde_json::{Value, json};

pub fn export(
    binding: &IdentityBinding,
    addresses: Vec<DirectAddress>,
    relays: Vec<url::Url>,
    invitation: &Invitation,
    role: DeviceRole,
    expiry: u64,
) -> Result<(PairingCode, Value), Box<dyn std::error::Error>> {
    let code = PairingCode::new(
        binding,
        if relays.is_empty() {
            addresses.clone()
        } else {
            vec![]
        },
        relays.clone(),
        *invitation.as_bytes(),
    )?;
    let record = serde_json::to_value(PeerHostRecord::from_verified_binding(
        binding.clone(),
        PeerCandidates {
            endpoint_id: binding.endpoint_id,
            addresses,
            relay_urls: relays,
        },
    )?)?;
    let metadata = json!({
        "binding": record["binding"],
        "addresses": record["addresses"],
        "relays": record["relays"],
        "invitation": URL_SAFE_NO_PAD.encode(invitation.as_bytes()),
        "hostName": meerkat_host::remote::computer_name(),
        "role": match role {
            DeviceRole::Controller => "controller",
            DeviceRole::Owner => "owner",
        },
        "expiresUnixMs": expiry.to_string(),
    });
    Ok((code, metadata))
}
