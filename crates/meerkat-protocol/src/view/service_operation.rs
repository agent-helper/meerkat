//! The Host's own OS service registration, which a supervised Host reads and changes over the
//! protocol. Owner-only; reading takes no epoch, setting is bound to the run.

use super::ProtocolError;
use crate::v1 as pb;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceOperation {
    /// Whether the service manager starts the Host at login.
    ReadAutoStart,
    /// Changes it; both answer with the value now in force.
    SetAutoStart(bool),
}

impl ServiceOperation {
    pub fn requires_epoch(&self) -> bool {
        matches!(self, Self::SetAutoStart(_))
    }
}

impl TryFrom<pb::DesktopServiceRequest> for ServiceOperation {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopServiceRequest) -> Result<Self, Self::Error> {
        use pb::desktop_service_request::Operation;
        Ok(
            match value
                .operation
                .ok_or(ProtocolError::InvalidField("service_operation"))?
            {
                Operation::ReadAutoStart(_) => Self::ReadAutoStart,
                Operation::SetAutoStart(set) => Self::SetAutoStart(set.enabled),
            },
        )
    }
}

impl From<ServiceOperation> for pb::DesktopServiceRequest {
    fn from(value: ServiceOperation) -> Self {
        use pb::desktop_service_request::Operation;
        Self {
            operation: Some(match value {
                ServiceOperation::ReadAutoStart => {
                    Operation::ReadAutoStart(pb::DesktopReadAutoStart {})
                }
                ServiceOperation::SetAutoStart(enabled) => {
                    Operation::SetAutoStart(pb::DesktopSetAutoStart { enabled })
                }
            }),
        }
    }
}
