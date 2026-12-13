//! Negotiation after transport authentication, not an authentication mechanism.
//!
//! The caller derives the role from the OS peer or verified device record. Never derive it
//! from a requested profile, client-supplied name or unverified payload. Current `/v1`
//! connections do not yet use this service handshake; the service transport will adopt it.

use crate::v1 as pb;
pub use crate::view::ProtocolError as HandshakeError;
use crate::view::{ClientProfile, HostIdentity, validate_text};

/// Role established by the connection's authentication boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthenticatedRole {
    Controller,
    Owner,
}

pub fn negotiate(
    hello: &pb::ServiceHello,
    identity: &HostIdentity,
    role: AuthenticatedRole,
    mut capabilities: pb::ServiceCapabilities,
) -> Result<pb::ServiceWelcome, HandshakeError> {
    validate_text(&hello.request_id, "request_id", 256)?;
    identity.validate()?;
    if hello.protocol_revision != identity.protocol_revision.0 {
        return Err(HandshakeError::RevisionMismatch {
            requested: hello.protocol_revision,
            supported: identity.protocol_revision.0,
        });
    }
    let profile = ClientProfile::try_from(hello.profile)?;
    if profile == ClientProfile::Desktop && !capabilities.desktop {
        return Err(HandshakeError::UnsupportedProfile);
    }
    capabilities.management &= role == AuthenticatedRole::Owner;
    Ok(pb::ServiceWelcome {
        managed_connection: None,
        request_id: hello.request_id.clone(),
        identity: Some(identity.clone().into()),
        profile: hello.profile,
        role: match role {
            AuthenticatedRole::Controller => pb::DeviceRole::Controller as i32,
            AuthenticatedRole::Owner => pb::DeviceRole::Owner as i32,
        },
        capabilities: Some(capabilities),
        host_name: None,
        relay_qad: None,
    })
}
