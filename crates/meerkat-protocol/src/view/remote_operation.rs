use super::{DeviceRole, MAX_DESKTOP_PAGE_ITEMS, ProtocolError, validate_text};
use crate::v1 as pb;
use std::fmt;
#[derive(Clone, PartialEq, Eq)]
pub struct SecretString(String);
impl SecretString {
    pub fn new(value: impl Into<String>) -> Result<Self, ProtocolError> {
        let value = value.into();
        validate_text(&value, "secret", 4096)?;
        Ok(Self(value))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}
#[derive(Clone, PartialEq, Eq)]
pub enum RemoteOperation {
    ReadStatus,
    ReadDevices {
        cursor: Option<String>,
        limit: u32,
    },
    RevokeDevice {
        device_id: String,
        expected_revision: u64,
    },
    RenameDevice {
        device_id: String,
        expected_revision: u64,
        display_name: Option<String>,
    },
    SetDeviceRole {
        device_id: String,
        expected_revision: u64,
        role: DeviceRole,
    },
    StartPairing {
        role: Option<DeviceRole>,
    },
    ReadPairing {
        pairing_id: String,
    },
    CancelPairing {
        pairing_id: String,
        expected_revision: u64,
    },
}
impl fmt::Debug for RemoteOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ReadStatus => "ReadStatus",
            Self::ReadDevices { .. } => "ReadDevices",
            Self::RevokeDevice { .. } => "RevokeDevice",
            Self::RenameDevice { .. } => "RenameDevice",
            Self::SetDeviceRole { .. } => "SetDeviceRole",
            Self::StartPairing { .. } => "StartPairing",
            Self::ReadPairing { .. } => "ReadPairing",
            Self::CancelPairing { .. } => "CancelPairing",
        })
    }
}
impl RemoteOperation {
    pub fn requires_epoch(&self) -> bool {
        !matches!(
            self,
            Self::ReadStatus | Self::ReadDevices { .. } | Self::ReadPairing { .. }
        )
    }
}
impl TryFrom<pb::DesktopRemoteRequest> for RemoteOperation {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopRemoteRequest) -> Result<Self, Self::Error> {
        use pb::desktop_remote_request::Operation;
        Ok(
            match v
                .operation
                .ok_or(ProtocolError::InvalidField("remote_operation"))?
            {
                Operation::ReadStatus(_) => Self::ReadStatus,
                Operation::ReadDevices(v) => {
                    if !(1..=MAX_DESKTOP_PAGE_ITEMS).contains(&v.limit) {
                        return Err(ProtocolError::InvalidField("page_limit"));
                    }
                    if let Some(cursor) = &v.cursor {
                        validate_text(cursor, "cursor", 4096)?;
                    }
                    Self::ReadDevices {
                        cursor: v.cursor,
                        limit: v.limit,
                    }
                }
                Operation::RevokeDevice(v) => {
                    validate_text(&v.device_id, "device_id", 256)?;
                    Self::RevokeDevice {
                        device_id: v.device_id,
                        expected_revision: v.expected_revision,
                    }
                }
                Operation::RenameDevice(v) => {
                    validate_text(&v.device_id, "device_id", 256)?;
                    if let Some(name) = &v.display_name {
                        validate_text(name, "device_alias", 256)?;
                    }
                    Self::RenameDevice {
                        device_id: v.device_id,
                        expected_revision: v.expected_revision,
                        display_name: v.display_name,
                    }
                }
                Operation::SetDeviceRole(v) => {
                    validate_text(&v.device_id, "device_id", 256)?;
                    Self::SetDeviceRole {
                        device_id: v.device_id,
                        expected_revision: v.expected_revision,
                        role: v.role.try_into()?,
                    }
                }
                Operation::StartPairing(v) => Self::StartPairing {
                    role: v.role.map(DeviceRole::try_from).transpose()?,
                },
                Operation::ReadPairing(v) => {
                    validate_text(&v.pairing_id, "pairing_id", 256)?;
                    Self::ReadPairing {
                        pairing_id: v.pairing_id,
                    }
                }
                Operation::CancelPairing(v) => {
                    validate_text(&v.pairing_id, "pairing_id", 256)?;
                    Self::CancelPairing {
                        pairing_id: v.pairing_id,
                        expected_revision: v.expected_revision,
                    }
                }
            },
        )
    }
}
impl From<RemoteOperation> for pb::DesktopRemoteRequest {
    fn from(v: RemoteOperation) -> Self {
        use pb::desktop_remote_request::Operation;
        Self {
            operation: Some(match v {
                RemoteOperation::ReadStatus => {
                    Operation::ReadStatus(pb::DesktopReadRemoteStatus {})
                }
                RemoteOperation::ReadDevices { cursor, limit } => {
                    Operation::ReadDevices(pb::DesktopReadDevices { cursor, limit })
                }
                RemoteOperation::RevokeDevice {
                    device_id,
                    expected_revision,
                } => Operation::RevokeDevice(pb::DesktopRevokeDevice {
                    device_id,
                    expected_revision,
                }),
                RemoteOperation::RenameDevice {
                    device_id,
                    expected_revision,
                    display_name,
                } => Operation::RenameDevice(pb::DesktopRenameDevice {
                    device_id,
                    expected_revision,
                    display_name,
                }),
                RemoteOperation::SetDeviceRole {
                    device_id,
                    expected_revision,
                    role,
                } => Operation::SetDeviceRole(pb::DesktopSetDeviceRole {
                    device_id,
                    expected_revision,
                    role: pb::DeviceRole::from(role) as i32,
                }),
                RemoteOperation::StartPairing { role } => {
                    Operation::StartPairing(pb::DesktopStartPairing {
                        role: role.map(|role| pb::DeviceRole::from(role) as i32),
                    })
                }
                RemoteOperation::ReadPairing { pairing_id } => {
                    Operation::ReadPairing(pb::DesktopReadPairing { pairing_id })
                }
                RemoteOperation::CancelPairing {
                    pairing_id,
                    expected_revision,
                } => Operation::CancelPairing(pb::DesktopCancelPairing {
                    pairing_id,
                    expected_revision,
                }),
            }),
        }
    }
}
