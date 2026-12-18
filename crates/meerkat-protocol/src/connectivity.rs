//! Remote QUIC contract. Validate prefixes and acquire memory permits before allocation.
//! IPC retains its existing framing and authentication.
pub const ALPN: &[u8] = b"meerkat/1";
pub const VERSION: u32 = 1;
pub const MAX_FRAME_BYTES: u32 = 128 * 1024 * 1024;
pub const WEB_FRAME_BYTES: u32 = 1024 * 1024;
pub const MAX_HANDSHAKE_BYTES: u32 = 64 * 1024;
pub const BULK_CHUNK_BYTES: u32 = 64 * 1024;
pub const MAX_BULK_STREAMS: u32 = 4;
pub const MAX_PORT_FORWARD_STREAMS: u32 = 32;
pub const SEND_QUEUE_BYTES: u32 = 8 * 1024 * 1024;
pub const CONTROL_RESERVED_BYTES: u32 = 1024 * 1024;
pub const BULK_RECEIVE_BYTES: u32 = 8 * 1024 * 1024;
pub const GLOBAL_CONTROL_BYTES: u32 = 256 * 1024 * 1024;
pub const INVITATION_BYTES: usize = 16;
pub const INVITATION_TTL_SECS: u64 = 300;
pub const DIAL_TIMEOUT_SECS: u64 = 20;
pub const AUTH_TIMEOUT_SECS: u64 = 10;
pub const CANCEL_TIMEOUT_SECS: u64 = 1;
pub const EXPORTER_LABEL: &[u8] = b"EXPORTER-Meerkat-peer-v1";
pub const BINDING_DOMAIN: &[u8] = b"meerkat/1/identity-binding\0";
pub const AUTH_DOMAIN: &[u8] = b"meerkat/1/device-auth\0";

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    #[error("invalid frame length {0}")]
    InvalidLength(u32),
    #[error("length prefix must contain exactly four bytes")]
    TruncatedPrefix,
    #[error("incompatible peer protocol version {0}")]
    IncompatibleVersion(u32),
    #[error("unknown stream kind {0}")]
    UnknownStreamKind(u32),
    #[error("invalid peer capabilities")]
    InvalidCapabilities,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerCapabilities {
    pub max_frame_bytes: u32,
    pub max_bulk_streams: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum StreamKind {
    Control = 1,
    Attachment = 2,
    PortForward = 3,
}

impl TryFrom<u32> for StreamKind {
    type Error = FrameError;
    fn try_from(value: u32) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::Control),
            2 => Ok(Self::Attachment),
            3 => Ok(Self::PortForward),
            _ => Err(FrameError::UnknownStreamKind(value)),
        }
    }
}

pub fn validate_version(version: u32) -> Result<(), FrameError> {
    if version != VERSION {
        return Err(FrameError::IncompatibleVersion(version));
    }
    Ok(())
}

pub fn validate_frame_length(length: u32, limit: u32) -> Result<(), FrameError> {
    if length == 0 || length > limit || length > MAX_FRAME_BYTES {
        return Err(FrameError::InvalidLength(length));
    }
    Ok(())
}

pub fn decode_length_prefix(prefix: &[u8], limit: u32) -> Result<u32, FrameError> {
    let bytes = prefix.try_into().map_err(|_| FrameError::TruncatedPrefix)?;
    let length = u32::from_be_bytes(bytes);
    validate_frame_length(length, limit)?;
    Ok(length)
}

pub fn negotiate(a: PeerCapabilities, b: PeerCapabilities) -> Result<PeerCapabilities, FrameError> {
    for caps in [a, b] {
        if caps.max_frame_bytes == 0
            || caps.max_frame_bytes > MAX_FRAME_BYTES
            || caps.max_bulk_streams > MAX_BULK_STREAMS
        {
            return Err(FrameError::InvalidCapabilities);
        }
    }
    Ok(PeerCapabilities {
        max_frame_bytes: a.max_frame_bytes.min(b.max_frame_bytes),
        max_bulk_streams: a.max_bulk_streams.min(b.max_bulk_streams),
    })
}

/// Canonical signature input: domain, length-prefixed UTF-8 HostId and SEC1 public
/// key, fixed 32-byte EndpointId, big-endian revision. Never sign protobuf bytes.
pub fn binding_transcript(
    host_id: &str,
    public_key: &[u8; 65],
    endpoint: &[u8; 32],
    revision: u64,
) -> Vec<u8> {
    let mut out = BINDING_DOMAIN.to_vec();
    append_field(&mut out, host_id.as_bytes());
    append_field(&mut out, public_key);
    out.extend_from_slice(endpoint);
    out.extend_from_slice(&revision.to_be_bytes());
    out
}

/// Both sides derive exporter with EXPORTER_LABEL and empty context. The signed
/// transcript includes server nonce, server connection ID, device and negotiated
/// caps, in addition to the ordered endpoint IDs and exporter.
pub fn auth_transcript(
    host_endpoint: &[u8; 32],
    client_endpoint: &[u8; 32],
    nonce: &[u8; 32],
    exporter: &[u8; 32],
    connection_id: &[u8; 32],
    device_id: &str,
    caps: PeerCapabilities,
) -> Vec<u8> {
    let mut out = AUTH_DOMAIN.to_vec();
    out.extend_from_slice(&VERSION.to_be_bytes());
    for field in [
        host_endpoint,
        client_endpoint,
        nonce,
        exporter,
        connection_id,
    ] {
        out.extend_from_slice(field);
    }
    append_field(&mut out, device_id.as_bytes());
    out.extend_from_slice(&caps.max_frame_bytes.to_be_bytes());
    out.extend_from_slice(&caps.max_bulk_streams.to_be_bytes());
    out
}

fn append_field(out: &mut Vec<u8>, field: &[u8]) {
    // Inputs originate from <=64 KiB handshakes, not arbitrary application data.
    out.extend_from_slice(
        &u32::try_from(field.len())
            .expect("handshake field exceeds u32")
            .to_be_bytes(),
    );
    out.extend_from_slice(field);
}

/// Pair proof has its own domain, then the complete auth transcript with empty
/// device ID, the one-time invitation, new SEC1 key and length-prefixed name.
pub fn pair_transcript(
    context: &[u8],
    invitation: &[u8; INVITATION_BYTES],
    public_key: &[u8; 65],
    name: &str,
) -> Vec<u8> {
    let mut out = b"meerkat/1/device-pair\0".to_vec();
    append_field(&mut out, context);
    out.extend_from_slice(invitation);
    out.extend_from_slice(public_key);
    append_field(&mut out, name.as_bytes());
    out
}
