use super::{HostIdentity, ProtocolError, validate_text};
use crate::v1 as pb;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientProfile {
    Mobile,
    Desktop,
}

impl TryFrom<i32> for ClientProfile {
    type Error = ProtocolError;

    fn try_from(value: i32) -> Result<Self, Self::Error> {
        match pb::ClientProfile::try_from(value) {
            Ok(pb::ClientProfile::Mobile) => Ok(Self::Mobile),
            Ok(pb::ClientProfile::Desktop) => Ok(Self::Desktop),
            _ => Err(ProtocolError::UnsupportedProfile),
        }
    }
}

impl From<ClientProfile> for pb::ClientProfile {
    fn from(value: ClientProfile) -> Self {
        match value {
            ClientProfile::Mobile => Self::Mobile,
            ClientProfile::Desktop => Self::Desktop,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceRole {
    Controller,
    Owner,
}

impl TryFrom<i32> for DeviceRole {
    type Error = ProtocolError;

    fn try_from(value: i32) -> Result<Self, Self::Error> {
        match pb::DeviceRole::try_from(value) {
            Ok(pb::DeviceRole::Controller) => Ok(Self::Controller),
            Ok(pb::DeviceRole::Owner) => Ok(Self::Owner),
            _ => Err(ProtocolError::InvalidField("role")),
        }
    }
}

impl From<DeviceRole> for pb::DeviceRole {
    fn from(value: DeviceRole) -> Self {
        match value {
            DeviceRole::Controller => Self::Controller,
            DeviceRole::Owner => Self::Owner,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServiceCapabilities {
    pub desktop: bool,
    pub management: bool,
    pub github: bool,
    pub github_icon_refresh: bool,
    pub host_metrics: bool,
}

impl From<pb::ServiceCapabilities> for ServiceCapabilities {
    fn from(value: pb::ServiceCapabilities) -> Self {
        Self {
            desktop: value.desktop,
            github: value.github,
            github_icon_refresh: value.github_icon_refresh,
            host_metrics: value.host_metrics,
            management: value.management,
        }
    }
}

impl From<ServiceCapabilities> for pb::ServiceCapabilities {
    fn from(value: ServiceCapabilities) -> Self {
        Self {
            desktop: value.desktop,
            github: value.github,
            github_icon_refresh: value.github_icon_refresh,
            host_metrics: value.host_metrics,
            management: value.management,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceWelcome {
    pub managed_connection: Option<pb::ManagedConnection>,
    pub host_name: Option<String>,
    pub request_id: String,
    pub identity: HostIdentity,
    pub profile: ClientProfile,
    pub role: DeviceRole,
    pub capabilities: ServiceCapabilities,
}

impl TryFrom<pb::ServiceWelcome> for ServiceWelcome {
    type Error = ProtocolError;

    fn try_from(value: pb::ServiceWelcome) -> Result<Self, Self::Error> {
        validate_text(&value.request_id, "request_id", 256)?;
        let profile = ClientProfile::try_from(value.profile)?;
        let role = DeviceRole::try_from(value.role)?;
        let capabilities = ServiceCapabilities::from(
            value
                .capabilities
                .ok_or(ProtocolError::InvalidField("capabilities"))?,
        );
        if (profile == ClientProfile::Desktop && !capabilities.desktop)
            || (role == DeviceRole::Controller && capabilities.management)
        {
            return Err(ProtocolError::InvalidField("capabilities"));
        }
        Ok(Self {
            request_id: value.request_id,
            managed_connection: value.managed_connection,
            host_name: value.host_name,
            identity: value
                .identity
                .ok_or(ProtocolError::InvalidField("identity"))?
                .try_into()?,
            profile,
            role,
            capabilities,
        })
    }
}

impl From<ServiceWelcome> for pb::ServiceWelcome {
    fn from(value: ServiceWelcome) -> Self {
        Self {
            request_id: value.request_id,
            identity: Some(value.identity.into()),
            profile: pb::ClientProfile::from(value.profile) as i32,
            role: pb::DeviceRole::from(value.role) as i32,
            capabilities: Some(value.capabilities.into()),
            host_name: value.host_name,
            relay_qad: None,
            managed_connection: value.managed_connection,
        }
    }
}
