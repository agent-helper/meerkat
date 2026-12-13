//! Peer pairing/authentication. `trusted` must come from QR or a previously trusted
//! management connection, never a directory/discovery response alone.
use crate::{ClientError, CredentialStore, DeviceKey, RemoteCredentials};
use meerkat_connectivity::{
    EndpointId, PeerConnection, PeerStream,
    handshake::{read_control, write_control},
    identity::{IdentityBinding, verify_binding, verify_peer_binding},
    pairing_link::{PairingCode, PeerHostRecord},
};
use meerkat_protocol::{
    connectivity::{self as wire, INVITATION_BYTES, PeerCapabilities},
    v1::{self as pb, peer_control::Body},
};
use std::{sync::Arc, time::Duration};

pub struct AuthenticatedPeer {
    pub device_id: String,
    pub connection_id: [u8; 32],
    pub capabilities: PeerCapabilities,
    pub connection: PeerConnection,
    pub control: Arc<PeerStream>,
}
pub struct PairedPeer {
    pub peer: AuthenticatedPeer,
    pub credentials: RemoteCredentials,
    pub binding: IdentityBinding,
}
struct Guard {
    connection: PeerConnection,
    success: bool,
}
impl Drop for Guard {
    fn drop(&mut self) {
        if !self.success {
            self.connection.close(b"authentication failed");
        }
    }
}
fn rejected() -> ClientError {
    ClientError::Unauthorized("peer identity proof rejected".into())
}
fn incompatible_version() -> ClientError {
    ClientError::Incompatible(
        "peer wire version; update Meerkat and the Host, then try again".into(),
    )
}
fn transport(_: meerkat_connectivity::Error) -> ClientError {
    ClientError::Connect("peer transport closed during authentication".into())
}
fn native_caps() -> PeerCapabilities {
    PeerCapabilities {
        max_frame_bytes: wire::MAX_FRAME_BYTES,
        max_bulk_streams: wire::MAX_BULK_STREAMS,
    }
}

pub async fn authenticate_peer(
    connection: PeerConnection,
    trusted: &IdentityBinding,
    credentials: &RemoteCredentials,
    caps: PeerCapabilities,
) -> Result<AuthenticatedPeer, ClientError> {
    run(
        connection,
        Trust::Binding(trusted),
        Proof::Authenticate(credentials),
        caps,
    )
    .await
    .map(|(peer, _)| peer)
}
pub async fn pair_peer(
    connection: PeerConnection,
    trusted: &IdentityBinding,
    invitation: &[u8; INVITATION_BYTES],
    name: &str,
    store: &dyn CredentialStore,
    account: &str,
) -> Result<PairedPeer, ClientError> {
    pair_with_store(
        connection,
        Trust::Binding(trusted),
        invitation,
        name,
        store,
        account,
    )
    .await
}

pub async fn pair_peer_from_code(
    connection: PeerConnection,
    code: &PairingCode,
    known: &[PeerHostRecord],
    name: &str,
    store: &dyn CredentialStore,
    account: &str,
) -> Result<PairedPeer, ClientError> {
    pair_with_store(
        connection,
        Trust::Code { code, known },
        code.invitation(),
        name,
        store,
        account,
    )
    .await
}

async fn pair_with_store(
    connection: PeerConnection,
    trust: Trust<'_>,
    invitation: &[u8; INVITATION_BYTES],
    name: &str,
    store: &dyn CredentialStore,
    account: &str,
) -> Result<PairedPeer, ClientError> {
    let mut guard = Guard {
        connection: connection.clone(),
        success: false,
    };
    validate_name(name)?;
    let key = DeviceKey::load_or_create(store, account)?;
    let paired = pair_with_key(connection, trust, invitation, name, key).await?;
    guard.success = true;
    Ok(paired)
}

/// Pair with a key already persisted by the caller on its blocking credential pool.
pub async fn pair_peer_with_key(
    connection: PeerConnection,
    trusted: &IdentityBinding,
    invitation: &[u8; INVITATION_BYTES],
    name: &str,
    key: DeviceKey,
) -> Result<PairedPeer, ClientError> {
    pair_with_key(connection, Trust::Binding(trusted), invitation, name, key).await
}

pub async fn pair_peer_from_code_with_key(
    connection: PeerConnection,
    code: &PairingCode,
    known: &[PeerHostRecord],
    name: &str,
    key: DeviceKey,
) -> Result<PairedPeer, ClientError> {
    pair_with_key(
        connection,
        Trust::Code { code, known },
        code.invitation(),
        name,
        key,
    )
    .await
}

fn validate_name(name: &str) -> Result<(), ClientError> {
    if name.is_empty() || name.len() > 256 {
        return Err(ClientError::Protocol("invalid device name".into()));
    }
    Ok(())
}

async fn pair_with_key(
    connection: PeerConnection,
    trust: Trust<'_>,
    invitation: &[u8; INVITATION_BYTES],
    name: &str,
    key: DeviceKey,
) -> Result<PairedPeer, ClientError> {
    let mut guard = Guard {
        connection: connection.clone(),
        success: false,
    };
    validate_name(name)?;
    let (peer, binding) = run(
        connection,
        trust,
        Proof::Pair {
            key: &key,
            name,
            invitation,
        },
        native_caps(),
    )
    .await?;
    let credentials = RemoteCredentials {
        device_id: peer.device_id.clone(),
        key,
        name: name.into(),
    };
    guard.success = true;
    Ok(PairedPeer {
        peer,
        credentials,
        binding,
    })
}
enum Trust<'a> {
    Binding(&'a IdentityBinding),
    Code {
        code: &'a PairingCode,
        known: &'a [PeerHostRecord],
    },
}

impl Trust<'_> {
    fn endpoint(&self) -> Result<EndpointId, ClientError> {
        match self {
            Self::Binding(binding) => {
                verify_binding(binding, &binding.host_public_key).map_err(|_| rejected())?;
                Ok(binding.endpoint_id)
            }
            Self::Code { code, .. } => Ok(code.endpoint_id()),
        }
    }

    fn verify(&self, binding: &IdentityBinding) -> Result<(), ClientError> {
        match self {
            Self::Binding(trusted) => verify_peer_binding(
                binding,
                &trusted.host_public_key,
                &trusted.host_id,
                trusted.endpoint_id,
                trusted.revision,
            )
            .map_err(|_| rejected()),
            Self::Code { code, known } => {
                code.verify_binding(binding).map_err(|_| rejected())?;
                for record in known.iter().filter(|record| {
                    record.binding().host_id == binding.host_id
                        || record.binding().endpoint_id == binding.endpoint_id
                }) {
                    record
                        .clone()
                        .update_binding(binding.clone())
                        .map_err(|_| rejected())?;
                }
                Ok(())
            }
        }
    }
}

enum Proof<'a> {
    Authenticate(&'a RemoteCredentials),
    Pair {
        key: &'a DeviceKey,
        name: &'a str,
        invitation: &'a [u8; INVITATION_BYTES],
    },
}
async fn run(
    connection: PeerConnection,
    trust: Trust<'_>,
    proof: Proof<'_>,
    caps: PeerCapabilities,
) -> Result<(AuthenticatedPeer, IdentityBinding), ClientError> {
    let mut guard = Guard {
        connection: connection.clone(),
        success: false,
    };
    let result = tokio::time::timeout(
        Duration::from_secs(wire::AUTH_TIMEOUT_SECS),
        handshake(connection, trust, proof, caps),
    )
    .await
    .map_err(|_| ClientError::Connect("peer authentication timed out".into()))??;
    guard.success = true;
    Ok(result)
}
async fn handshake(
    connection: PeerConnection,
    trust: Trust<'_>,
    proof: Proof<'_>,
    caps: PeerCapabilities,
) -> Result<(AuthenticatedPeer, IdentityBinding), ClientError> {
    if connection.remote_id() != trust.endpoint()? {
        return Err(rejected());
    }
    wire::negotiate(caps, caps)
        .map_err(|_| ClientError::Protocol("invalid peer capabilities".into()))?;
    let stream = connection.open_bi().await.map_err(transport)?;
    write_control(
        &stream,
        &pb::PeerControl {
            body: Some(Body::Hello(pb::PeerHello {
                version: wire::VERSION,
                capabilities: Some(pb::PeerCapabilities {
                    max_frame_bytes: caps.max_frame_bytes,
                    max_bulk_streams: caps.max_bulk_streams,
                }),
            })),
        },
    )
    .await
    .map_err(transport)?;
    let challenge = match read_control(&stream).await.map_err(transport)?.body {
        Some(Body::Challenge(c)) => c,
        Some(Body::Error(e)) if e.code == pb::PeerErrorCode::Incompatible as i32 => {
            return Err(incompatible_version());
        }
        _ => return Err(rejected()),
    };
    wire::validate_version(challenge.version).map_err(|_| incompatible_version())?;
    let binding: IdentityBinding = challenge
        .binding
        .ok_or_else(rejected)?
        .try_into()
        .map_err(|_| rejected())?;
    trust.verify(&binding)?;
    let negotiated = challenge.capabilities.ok_or_else(rejected)?;
    let selected = PeerCapabilities {
        max_frame_bytes: negotiated.max_frame_bytes,
        max_bulk_streams: negotiated.max_bulk_streams,
    };
    let negotiated = wire::negotiate(caps, selected).map_err(|_| rejected())?;
    if selected != negotiated {
        return Err(rejected());
    }
    let nonce: [u8; 32] = challenge.nonce.try_into().map_err(|_| rejected())?;
    let connection_id: [u8; 32] = challenge.connection_id.try_into().map_err(|_| rejected())?;
    let exporter = connection.exporter().map_err(transport)?;
    let expected_id = match &proof {
        Proof::Authenticate(c) => Some(c.device_id.clone()),
        Proof::Pair { .. } => None,
    };
    let body = match proof {
        Proof::Authenticate(credentials) => {
            if credentials.device_id.is_empty() || credentials.device_id.len() > 256 {
                return Err(rejected());
            }
            let data = wire::auth_transcript(
                connection.remote_id().as_bytes(),
                connection.local_id().as_bytes(),
                &nonce,
                &exporter,
                &connection_id,
                &credentials.device_id,
                negotiated,
            );
            Body::Authenticate(pb::PeerAuthenticate {
                device_id: credentials.device_id.clone(),
                signature: credentials.key.sign_peer(&data)?,
            })
        }
        Proof::Pair {
            key,
            name,
            invitation,
        } => {
            let public_key: [u8; 65] = key.public_key_der()[26..]
                .try_into()
                .map_err(|_| rejected())?;
            let context = wire::auth_transcript(
                connection.remote_id().as_bytes(),
                connection.local_id().as_bytes(),
                &nonce,
                &exporter,
                &connection_id,
                "",
                negotiated,
            );
            let data = wire::pair_transcript(&context, invitation, &public_key, name);
            Body::Pair(pb::PeerPair {
                invitation: invitation.to_vec(),
                device_public_key: public_key.to_vec(),
                device_name: name.into(),
                signature: key.sign_peer(&data)?,
            })
        }
    };
    write_control(&stream, &pb::PeerControl { body: Some(body) })
        .await
        .map_err(transport)?;
    let reply = match read_control(&stream).await.map_err(transport)?.body {
        Some(Body::Authenticated(reply)) => reply,
        Some(Body::Error(error))
            if expected_id.is_none()
                && matches!(
                    pb::PeerErrorCode::try_from(error.code),
                    Ok(pb::PeerErrorCode::Unauthenticated | pb::PeerErrorCode::Forbidden)
                ) =>
        {
            return Err(ClientError::Unauthorized(
                "pairing was rejected; generate a new pairing invitation on the Host and try again"
                    .into(),
            ));
        }
        Some(Body::Error(_)) => return Err(rejected()),
        _ => return Err(rejected()),
    };
    if reply.connection_id != connection_id
        || reply.device_id.is_empty()
        || reply.device_id.len() > 256
        || expected_id
            .as_ref()
            .is_some_and(|id| id != &reply.device_id)
    {
        return Err(rejected());
    }
    Ok((
        AuthenticatedPeer {
            device_id: reply.device_id,
            connection_id,
            capabilities: negotiated,
            connection,
            control: Arc::new(stream),
        },
        binding,
    ))
}

/// Uses a dedicated CredentialStore account; never reuse the P-256 account or put
/// these bytes in app config. Concurrent creators load the winning stored key.
pub fn load_network_key(
    store: &dyn CredentialStore,
    account: &str,
) -> Result<meerkat_connectivity::SecretKey, ClientError> {
    let decode = |bytes: Vec<u8>| {
        let bytes: [u8; 32] = bytes
            .try_into()
            .map_err(|_| ClientError::Connect("invalid stored endpoint identity".into()))?;
        Ok(meerkat_connectivity::SecretKey::from_bytes(&bytes))
    };
    if let Some(bytes) = store.load(account)? {
        return decode(bytes);
    }
    use ring::rand::SecureRandom as _;
    let mut bytes = [0; 32];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| ClientError::Connect("endpoint identity RNG failed".into()))?;
    if store.add(account, &bytes)? {
        return Ok(meerkat_connectivity::SecretKey::from_bytes(&bytes));
    }
    decode(
        store
            .load(account)?
            .ok_or_else(|| ClientError::Connect("endpoint identity disappeared".into()))?,
    )
}
