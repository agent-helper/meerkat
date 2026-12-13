use super::{HostId, ProtocolError, validate_text};
use crate::v1 as pb;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Provider {
    Claude,
    Codex,
    Antigravity,
}

impl TryFrom<i32> for Provider {
    type Error = ProtocolError;

    fn try_from(value: i32) -> Result<Self, Self::Error> {
        match pb::Provider::try_from(value) {
            Ok(pb::Provider::Claude) => Ok(Self::Claude),
            Ok(pb::Provider::Codex) => Ok(Self::Codex),
            Ok(pb::Provider::Antigravity) => Ok(Self::Antigravity),
            _ => Err(ProtocolError::InvalidField("provider")),
        }
    }
}

impl From<Provider> for pb::Provider {
    fn from(value: Provider) -> Self {
        match value {
            Provider::Claude => Self::Claude,
            Provider::Codex => Self::Codex,
            Provider::Antigravity => Self::Antigravity,
        }
    }
}

/// Client cache/draft key, using the service-assigned stable address.
/// Binding a native Harness ID must not change this key. Unsubmitted drafts use client IDs.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SessionKey {
    pub host_id: HostId,
    pub provider: Provider,
    pub session_id: String,
}

impl SessionKey {
    pub fn new(
        host_id: HostId,
        provider: Provider,
        session_id: impl Into<String>,
    ) -> Result<Self, ProtocolError> {
        let session_id = session_id.into();
        validate_text(&session_id, "session_id", 256)?;
        Ok(Self {
            host_id,
            provider,
            session_id,
        })
    }
}

/// Address exposed by Host. Unlike a native Harness ID, it can identify a submitted
/// session before the Harness has assigned its native ID. Host preserves this address.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SessionAddress {
    pub provider: Provider,
    pub session_id: String,
}

impl SessionAddress {
    pub fn new(provider: Provider, session_id: impl Into<String>) -> Result<Self, ProtocolError> {
        let session_id = session_id.into();
        validate_text(&session_id, "session_id", 256)?;
        Ok(Self {
            provider,
            session_id,
        })
    }
}

impl TryFrom<pb::SessionAddress> for SessionAddress {
    type Error = ProtocolError;

    fn try_from(value: pb::SessionAddress) -> Result<Self, Self::Error> {
        Self::new(Provider::try_from(value.provider)?, value.session_id)
    }
}

impl From<SessionAddress> for pb::SessionAddress {
    fn from(value: SessionAddress) -> Self {
        Self {
            provider: pb::Provider::from(value.provider) as i32,
            session_id: value.session_id,
        }
    }
}
