//! Shared application messages and reply helpers.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

pub use meerkat_protocol::v1::{ClientMessage, HostMessage};
pub use meerkat_protocol::{FrameError, decode_frame, encode_frame, v1 as pb};

/// Largest encoded application message.
pub const MAX_MESSAGE: usize = 128 * 1024 * 1024;
/// Serialized content/page budget, reserving room for request/reply envelopes.
pub const MAX_CONTENT_BYTES: usize = MAX_MESSAGE - 64 * 1024;
pub const BYE_REMOTE_DISABLED: &str = "remote_disabled";

/// This Mac's clock now, in unix milliseconds: the phone measures the clocks' difference
/// with each reply's, to show how long a turn has run.
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// The reply to the phone's request `id`, stamped with this Mac's clock now.
pub fn reply(id: String, result: pb::reply::Result) -> HostMessage {
    host(pb::host_message::Kind::Reply(pb::Reply {
        id,
        host_now_ms: now_ms(),
        result: Some(result),
    }))
}

/// A reply refusing the request `id` with the business error `code`.
pub fn refused(id: String, code: &str) -> HostMessage {
    reply(id, pb::reply::Result::Error(code.into()))
}

/// Wraps one branch of `HostMessage`.
pub fn host(kind: pb::host_message::Kind) -> HostMessage {
    HostMessage { kind: Some(kind) }
}

/// The connection-level error `code`.
pub fn connection_error(code: ErrorCode) -> HostMessage {
    host(pb::host_message::Kind::Error(pb::ConnectionError {
        code: code.as_str().into(),
        identity: None,
    }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorCode {
    PairingRejected,
    DeviceRevoked,
    AuthFailed,
    Unsupported,
    Internal,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PairingRejected => "pairing_rejected",
            Self::DeviceRevoked => "device_revoked",
            Self::AuthFailed => "auth_failed",
            Self::Unsupported => "unsupported",
            Self::Internal => "internal",
        }
    }
}

/// `bytes` random bytes from the system RNG.
pub fn random_bytes(bytes: usize) -> Vec<u8> {
    use ring::rand::SecureRandom as _;
    let mut buffer = vec![0u8; bytes];
    ring::rand::SystemRandom::new()
        .fill(&mut buffer)
        .expect("system random source unavailable");
    buffer
}

/// `bytes` random bytes from the system RNG, base64url without padding.
pub fn random_token(bytes: usize) -> String {
    URL_SAFE_NO_PAD.encode(random_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_carry_host_clock() {
        let now_ms = || {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as i64
        };
        let before = now_ms();
        let Some(pb::host_message::Kind::Reply(reply)) = refused("r".into(), "busy").kind else {
            panic!("not a reply")
        };
        assert_eq!(reply.id, "r");
        assert_eq!(reply.result, Some(pb::reply::Result::Error("busy".into())));
        assert!(before <= reply.host_now_ms && reply.host_now_ms <= now_ms());
    }

    #[test]
    fn error_codes_keep_their_wire_names() {
        assert_eq!(
            connection_error(ErrorCode::PairingRejected),
            host(pb::host_message::Kind::Error(pb::ConnectionError {
                code: "pairing_rejected".into(),
                identity: None,
            }))
        );
        for (code, wire) in [
            (ErrorCode::DeviceRevoked, "device_revoked"),
            (ErrorCode::AuthFailed, "auth_failed"),
            (ErrorCode::Unsupported, "unsupported"),
            (ErrorCode::Internal, "internal"),
        ] {
            assert_eq!(code.as_str(), wire);
        }
    }

    #[test]
    fn random_tokens_have_the_right_length() {
        assert_eq!(random_token(16).len(), 22);
        assert_eq!(random_token(32).len(), 43);
        assert_ne!(random_token(16), random_token(16));
    }
}
