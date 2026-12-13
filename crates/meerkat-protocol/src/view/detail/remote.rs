use super::super::{
    DeviceRole, HostIdentity, MAX_DESKTOP_PAGE_ITEMS, OperationFailure, ProtocolError,
    SecretString, validate_text,
};
use crate::v1 as pb;
use std::collections::HashSet;
display_enum!(
    ManagedDeviceKind,
    pb::DesktopManagedDeviceKind,
    [Mobile, Desktop]
);
display_enum!(
    ListenerState,
    pb::DesktopListenerState,
    [Off, Listening, Failed]
);
display_enum!(
    PairingState,
    pb::DesktopPairingState,
    [Showing, Paired, Cancelled, Expired, Failed]
);
fn identity(v: Option<pb::HostIdentity>) -> Result<HostIdentity, ProtocolError> {
    v.ok_or(ProtocolError::InvalidField("identity"))?.try_into()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManagedDevice {
    pub id: String,
    pub name: String,
    pub display_name: Option<String>,
    pub model: String,
    pub public_key: String,
    pub role: DeviceRole,
    pub kind: ManagedDeviceKind,
    pub paired_at: u64,
    pub last_connected_at: Option<u64>,
}
impl TryFrom<pb::DesktopManagedDevice> for ManagedDevice {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopManagedDevice) -> Result<Self, Self::Error> {
        validate_text(&v.id, "device_id", 256)?;
        validate_text(&v.public_key, "device_public_key", 16384)?;
        if v.name.len() > 1024 || v.model.len() > 1024 {
            return Err(ProtocolError::InvalidField("device_metadata"));
        }
        if let Some(name) = &v.display_name {
            validate_text(name, "device_alias", 256)?;
        }

        Ok(Self {
            id: v.id,
            name: v.name,
            display_name: v.display_name,
            model: v.model,
            public_key: v.public_key,
            role: v.role.try_into()?,
            kind: v.kind.into(),
            paired_at: v.paired_at,
            last_connected_at: v.last_connected_at,
        })
    }
}
impl From<ManagedDevice> for pb::DesktopManagedDevice {
    fn from(v: ManagedDevice) -> Self {
        Self {
            id: v.id,
            name: v.name,
            display_name: v.display_name,
            model: v.model,
            public_key: v.public_key,
            role: pb::DeviceRole::from(v.role) as i32,
            kind: v.kind.into(),
            paired_at: v.paired_at,
            last_connected_at: v.last_connected_at,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevicePage {
    pub identity: HostIdentity,
    pub revision: u64,
    pub devices: Vec<ManagedDevice>,
    pub next_cursor: Option<String>,
    pub error: Option<OperationFailure>,
}
impl TryFrom<pb::DesktopDevicePage> for DevicePage {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopDevicePage) -> Result<Self, Self::Error> {
        if v.devices.len() > MAX_DESKTOP_PAGE_ITEMS as usize {
            return Err(ProtocolError::InvalidField("page_limit"));
        }
        if let Some(cursor) = &v.next_cursor {
            validate_text(cursor, "cursor", 4096)?;
            if v.devices.is_empty() {
                return Err(ProtocolError::InvalidField("empty_device_continuation"));
            }
        }
        let mut seen = HashSet::new();
        let devices = v
            .devices
            .into_iter()
            .map(|d| {
                if !seen.insert(d.id.clone()) {
                    return Err(ProtocolError::InvalidField("duplicate_device_id"));
                }
                d.try_into()
            })
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Self {
            identity: identity(v.identity)?,
            revision: v.revision,
            devices,
            next_cursor: v.next_cursor,
            error: v.error.map(TryInto::try_into).transpose()?,
        })
    }
}
impl From<DevicePage> for pb::DesktopDevicePage {
    fn from(v: DevicePage) -> Self {
        Self {
            identity: Some(v.identity.into()),
            revision: v.revision,
            devices: v.devices.into_iter().map(Into::into).collect(),
            next_cursor: v.next_cursor,
            error: v.error.map(Into::into),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerStatus {
    pub state: ListenerState,
    pub bound_address: Option<String>,
    pub endpoint_id: Vec<u8>,
    pub direct_addresses: Vec<super::super::PeerDirectAddress>,
    pub relay_urls: Vec<String>,
    pub error: Option<OperationFailure>,
}
impl TryFrom<pb::DesktopPeerStatus> for PeerStatus {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopPeerStatus) -> Result<Self, Self::Error> {
        let state = ListenerState::from(v.state);
        if v.direct_addresses.len() > 8
            || v.relay_urls.len() > 4
            || v.relay_urls.iter().any(|u| u.len() > 512)
        {
            return Err(ProtocolError::InvalidField("peer_candidates"));
        }
        match state {
            ListenerState::Listening
                if v.endpoint_id.len() != 32
                    || v.error.is_some()
                    || v.bound_address.as_ref().is_none_or(|s| {
                        s.parse::<std::net::SocketAddr>()
                            .map_or(true, |a| a.port() == 0)
                    }) =>
            {
                return Err(ProtocolError::InvalidField("peer_status"));
            }
            ListenerState::Failed if v.error.is_none() => {
                return Err(ProtocolError::InvalidField("peer_status"));
            }
            ListenerState::Off if v.error.is_some() => {
                return Err(ProtocolError::InvalidField("peer_status"));
            }
            ListenerState::Off | ListenerState::Failed
                if v.bound_address.is_some() || !v.endpoint_id.is_empty() =>
            {
                return Err(ProtocolError::InvalidField("peer_status"));
            }
            _ => {}
        }
        Ok(Self {
            state,
            bound_address: v.bound_address,
            endpoint_id: v.endpoint_id,
            direct_addresses: v
                .direct_addresses
                .into_iter()
                .map(TryInto::try_into)
                .collect::<Result<_, _>>()?,
            relay_urls: v.relay_urls,
            error: v.error.map(TryInto::try_into).transpose()?,
        })
    }
}
impl From<PeerStatus> for pb::DesktopPeerStatus {
    fn from(v: PeerStatus) -> Self {
        Self {
            state: v.state.into(),
            bound_address: v.bound_address,
            endpoint_id: v.endpoint_id,
            direct_addresses: v.direct_addresses.into_iter().map(Into::into).collect(),
            relay_urls: v.relay_urls,
            error: v.error.map(Into::into),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteStatusSnapshot {
    pub identity: HostIdentity,
    pub revision: u64,
    pub enabled: bool,
    /// What the remote side last could not save, whatever the listener's state; cleared by
    /// the next remote change (see `DesktopRemoteStatus.last_error` for the codes).
    pub last_error: Option<OperationFailure>,
    pub peer: Option<PeerStatus>,
}
impl TryFrom<pb::DesktopRemoteStatus> for RemoteStatusSnapshot {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopRemoteStatus) -> Result<Self, Self::Error> {
        Ok(Self {
            identity: identity(v.identity)?,
            revision: v.revision,
            enabled: v.enabled,
            last_error: v.last_error.map(TryInto::try_into).transpose()?,
            peer: v.peer.map(TryInto::try_into).transpose()?,
        })
    }
}
impl From<RemoteStatusSnapshot> for pb::DesktopRemoteStatus {
    fn from(v: RemoteStatusSnapshot) -> Self {
        Self {
            identity: Some(v.identity.into()),
            revision: v.revision,
            enabled: v.enabled,
            last_error: v.last_error.map(Into::into),
            peer: v.peer.map(Into::into),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairingSnapshot {
    pub identity: HostIdentity,
    pub id: String,
    pub revision: u64,
    pub role: DeviceRole,
    pub state: PairingState,
    pub payload: Option<SecretString>,
    pub expires_at_ms: Option<i64>,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    pub device_model: Option<String>,
    pub error: Option<OperationFailure>,
}
impl TryFrom<pb::DesktopPairingSnapshot> for PairingSnapshot {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopPairingSnapshot) -> Result<Self, Self::Error> {
        validate_text(&v.id, "pairing_id", 256)?;
        let state = PairingState::from(v.state);
        if v.expires_at_ms.is_some_and(|t| t < 0) {
            return Err(ProtocolError::InvalidField("pairing_expiry"));
        }
        if state == PairingState::Showing {
            if v.payload.is_none() || v.expires_at_ms.is_none() {
                return Err(ProtocolError::InvalidField("pairing_payload"));
            }
        } else if v.payload.is_some() {
            return Err(ProtocolError::InvalidField("pairing_secret_state"));
        }
        if state == PairingState::Failed && v.error.is_none() {
            return Err(ProtocolError::InvalidField("pairing_failure"));
        }
        if matches!(
            state,
            PairingState::Showing
                | PairingState::Paired
                | PairingState::Cancelled
                | PairingState::Expired
        ) && v.error.is_some()
        {
            return Err(ProtocolError::InvalidField("pairing_error"));
        }
        if let Some(id) = &v.device_id {
            validate_text(id, "device_id", 256)?;
        }
        if v.device_name.as_ref().is_some_and(|s| s.len() > 1024)
            || v.device_model.as_ref().is_some_and(|s| s.len() > 1024)
        {
            return Err(ProtocolError::InvalidField("device_metadata"));
        }

        Ok(Self {
            identity: identity(v.identity)?,
            id: v.id,
            revision: v.revision,
            role: v.role.try_into()?,
            state,
            payload: v.payload.map(SecretString::new).transpose()?,
            expires_at_ms: v.expires_at_ms,
            device_id: v.device_id,
            device_name: v.device_name,
            device_model: v.device_model,
            error: v.error.map(TryInto::try_into).transpose()?,
        })
    }
}
impl From<PairingSnapshot> for pb::DesktopPairingSnapshot {
    fn from(v: PairingSnapshot) -> Self {
        Self {
            identity: Some(v.identity.into()),
            id: v.id,
            revision: v.revision,
            role: pb::DeviceRole::from(v.role) as i32,
            state: v.state.into(),
            payload: v.payload.map(|s| s.as_str().to_owned()),
            expires_at_ms: v.expires_at_ms,
            device_id: v.device_id,
            device_name: v.device_name,
            device_model: v.device_model,
            error: v.error.map(Into::into),
        }
    }
}
