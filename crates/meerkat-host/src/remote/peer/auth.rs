//! Peer authentication only. Host-owned authorization is consulted again atomically
//! when installing the connection, so a concurrent device revocation wins.
use meerkat_connectivity::{
    PeerConnection, PeerStream,
    handshake::{read_control, write_control},
    identity::{IdentityBinding, verify_binding, verify_signature},
};
use meerkat_protocol::{
    connectivity::{self as wire, PeerCapabilities},
    v1::{self as pb, peer_control::Body},
    view::DeviceRole,
};
use ring::rand::{SecureRandom, SystemRandom};
use std::{future::Future, sync::Arc, time::Duration};

pub trait PeerAuthority: Send + Sync {
    fn device_key(&self, device_id: &str) -> impl Future<Output = Option<[u8; 65]>> + Send;
    /// Must recheck that device/key/role remain authorized and install the new
    /// connection in one owner turn. Only then may it close a previous connection.
    fn commit_authenticated(
        &self,
        device_id: &str,
        key: &[u8; 65],
        connection: &PeerConnection,
    ) -> impl Future<Output = Option<DeviceRole>> + Send;
    /// Called only after possession proof verification; implementation atomically
    /// consumes the invitation, persists the device and installs its connection.
    fn pair_device(
        &self,
        _invitation: &[u8; wire::INVITATION_BYTES],
        _public_key: &[u8; 65],
        _name: &str,
        _connection: &PeerConnection,
    ) -> impl Future<Output = Option<(String, DeviceRole)>> + Send {
        async { None }
    }
}
pub struct AuthenticatedPeer {
    pub device_id: String,
    pub public_key: [u8; 65],
    pub role: DeviceRole,
    pub connection_id: [u8; 32],
    pub capabilities: PeerCapabilities,
    pub connection: PeerConnection,
    pub control: Arc<PeerStream>,
}
#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("peer authentication rejected")]
    Rejected,
    #[error("incompatible peer protocol")]
    Incompatible,
    #[error("peer authentication timed out")]
    Timeout,
    #[error("peer transport closed during authentication")]
    Transport,
}
impl From<meerkat_connectivity::Error> for AuthError {
    fn from(_: meerkat_connectivity::Error) -> Self {
        Self::Transport
    }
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

pub async fn authenticate_peer(
    connection: PeerConnection,
    binding: &IdentityBinding,
    authority: &impl PeerAuthority,
) -> Result<AuthenticatedPeer, AuthError> {
    let mut guard = Guard {
        connection: connection.clone(),
        success: false,
    };
    let result = tokio::time::timeout(
        Duration::from_secs(wire::AUTH_TIMEOUT_SECS),
        authenticate(connection, binding, authority),
    )
    .await
    .map_err(|_| AuthError::Timeout)??;
    guard.success = true;
    Ok(result)
}
async fn authenticate(
    connection: PeerConnection,
    binding: &IdentityBinding,
    authority: &impl PeerAuthority,
) -> Result<AuthenticatedPeer, AuthError> {
    if binding.endpoint_id != connection.local_id() {
        return Err(AuthError::Rejected);
    }
    verify_binding(binding, &binding.host_public_key).map_err(|_| AuthError::Rejected)?;
    let stream = Arc::new(connection.accept_bi().await?);
    let result = authenticate_stream(connection, stream.clone(), binding, authority).await;
    if let Err(error) = &result {
        let code = match error {
            AuthError::Incompatible => Some(pb::PeerErrorCode::Incompatible),
            AuthError::Rejected => Some(pb::PeerErrorCode::Unauthenticated),
            _ => None,
        };
        if let Some(code) = code {
            let message = pb::PeerControl {
                body: Some(Body::Error(pb::PeerError { code: code as i32 })),
            };
            if write_control(&stream, &message).await.is_ok() {
                let _ = stream.finish().await;
            }
        }
    }
    result
}
async fn authenticate_stream(
    connection: PeerConnection,
    stream: Arc<PeerStream>,
    binding: &IdentityBinding,
    authority: &impl PeerAuthority,
) -> Result<AuthenticatedPeer, AuthError> {
    let Some(Body::Hello(hello)) = read_control(&stream).await?.body else {
        return Err(AuthError::Rejected);
    };
    if wire::validate_version(hello.version).is_err() {
        return Err(AuthError::Incompatible);
    }
    let offered = hello.capabilities.ok_or(AuthError::Rejected)?;
    let caps = wire::negotiate(
        PeerCapabilities {
            max_frame_bytes: wire::MAX_FRAME_BYTES,
            max_bulk_streams: wire::MAX_BULK_STREAMS,
        },
        PeerCapabilities {
            max_frame_bytes: offered.max_frame_bytes,
            max_bulk_streams: offered.max_bulk_streams,
        },
    )
    .map_err(|_| AuthError::Rejected)?;
    let mut nonce = [0; 32];
    let mut connection_id = [0; 32];
    let random = SystemRandom::new();
    random.fill(&mut nonce).map_err(|_| AuthError::Rejected)?;
    random
        .fill(&mut connection_id)
        .map_err(|_| AuthError::Rejected)?;
    write_control(
        &stream,
        &pb::PeerControl {
            body: Some(Body::Challenge(pb::PeerChallenge {
                nonce: nonce.to_vec(),
                connection_id: connection_id.to_vec(),
                binding: Some(binding.into()),
                capabilities: Some(pb::PeerCapabilities {
                    max_frame_bytes: caps.max_frame_bytes,
                    max_bulk_streams: caps.max_bulk_streams,
                }),
                version: wire::VERSION,
            })),
        },
    )
    .await?;
    let body = read_control(&stream)
        .await?
        .body
        .ok_or(AuthError::Rejected)?;
    let exporter = connection.exporter()?;
    let (device_id, role, public_key) = match body {
        Body::Authenticate(proof) => {
            if proof.device_id.is_empty() || proof.device_id.len() > 256 {
                return Err(AuthError::Rejected);
            }
            let key = authority
                .device_key(&proof.device_id)
                .await
                .ok_or(AuthError::Rejected)?;
            let transcript = wire::auth_transcript(
                connection.local_id().as_bytes(),
                connection.remote_id().as_bytes(),
                &nonce,
                &exporter,
                &connection_id,
                &proof.device_id,
                caps,
            );
            verify_signature(&key, &transcript, &proof.signature)
                .map_err(|_| AuthError::Rejected)?;
            let role = authority
                .commit_authenticated(&proof.device_id, &key, &connection)
                .await
                .ok_or(AuthError::Rejected)?;
            (proof.device_id, role, key)
        }
        Body::Pair(proof) => {
            if proof.device_name.is_empty() || proof.device_name.len() > 256 {
                return Err(AuthError::Rejected);
            }
            let invitation: [u8; wire::INVITATION_BYTES] = proof
                .invitation
                .try_into()
                .map_err(|_| AuthError::Rejected)?;
            let key: [u8; 65] = proof
                .device_public_key
                .try_into()
                .map_err(|_| AuthError::Rejected)?;
            let context = wire::auth_transcript(
                connection.local_id().as_bytes(),
                connection.remote_id().as_bytes(),
                &nonce,
                &exporter,
                &connection_id,
                "",
                caps,
            );
            let transcript = wire::pair_transcript(&context, &invitation, &key, &proof.device_name);
            verify_signature(&key, &transcript, &proof.signature)
                .map_err(|_| AuthError::Rejected)?;
            let (id, role) = authority
                .pair_device(&invitation, &key, &proof.device_name, &connection)
                .await
                .ok_or(AuthError::Rejected)?;
            (id, role, key)
        }
        _ => return Err(AuthError::Rejected),
    };
    write_control(
        &stream,
        &pb::PeerControl {
            body: Some(Body::Authenticated(pb::PeerAuthenticated {
                device_id: device_id.clone(),
                connection_id: connection_id.to_vec(),
            })),
        },
    )
    .await?;
    Ok(AuthenticatedPeer {
        device_id,
        public_key,
        role,
        connection_id,
        capabilities: caps,
        connection,
        control: stream,
    })
}
