use super::{ProtocolError, Provider, validate_text};
use crate::v1 as pb;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntegrationAction {
    Install,
    Trust,
    Remove,
    TestForwarder,
    RepairForwarder,
}
impl TryFrom<i32> for IntegrationAction {
    type Error = ProtocolError;
    fn try_from(value: i32) -> Result<Self, Self::Error> {
        match pb::DesktopIntegrationAction::try_from(value) {
            Ok(pb::DesktopIntegrationAction::Install) => Ok(Self::Install),
            Ok(pb::DesktopIntegrationAction::Trust) => Ok(Self::Trust),
            Ok(pb::DesktopIntegrationAction::Remove) => Ok(Self::Remove),
            Ok(pb::DesktopIntegrationAction::TestForwarder) => Ok(Self::TestForwarder),
            Ok(pb::DesktopIntegrationAction::RepairForwarder) => Ok(Self::RepairForwarder),
            _ => Err(ProtocolError::InvalidField("integration_action")),
        }
    }
}
impl From<IntegrationAction> for pb::DesktopIntegrationAction {
    fn from(value: IntegrationAction) -> Self {
        match value {
            IntegrationAction::Install => Self::Install,
            IntegrationAction::Trust => Self::Trust,
            IntegrationAction::Remove => Self::Remove,
            IntegrationAction::TestForwarder => Self::TestForwarder,
            IntegrationAction::RepairForwarder => Self::RepairForwarder,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeOperation {
    Read,
    Detect,
    ReadJob { job_id: String },
}
impl RuntimeOperation {
    pub fn requires_epoch(&self) -> bool {
        matches!(self, Self::Detect)
    }
}
impl TryFrom<pb::DesktopRuntimeRequest> for RuntimeOperation {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopRuntimeRequest) -> Result<Self, Self::Error> {
        use pb::desktop_runtime_request::Operation;
        Ok(
            match value
                .operation
                .ok_or(ProtocolError::InvalidField("runtime_operation"))?
            {
                Operation::Read(_) => Self::Read,
                Operation::Detect(_) => Self::Detect,
                Operation::ReadJob(read) => {
                    validate_text(&read.job_id, "job_id", 256)?;
                    Self::ReadJob {
                        job_id: read.job_id,
                    }
                }
            },
        )
    }
}
impl From<RuntimeOperation> for pb::DesktopRuntimeRequest {
    fn from(value: RuntimeOperation) -> Self {
        use pb::desktop_runtime_request::Operation;
        Self {
            operation: Some(match value {
                RuntimeOperation::Read => Operation::Read(pb::DesktopReadRuntimes {}),
                RuntimeOperation::Detect => Operation::Detect(pb::DesktopDetectRuntimes {}),
                RuntimeOperation::ReadJob { job_id } => {
                    Operation::ReadJob(pb::DesktopReadRuntimeJob { job_id })
                }
            }),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IntegrationOperation {
    Read,
    Change {
        provider: Provider,
        expected_revision: u64,
        action: IntegrationAction,
    },
    ReadJob {
        job_id: String,
    },
}
impl IntegrationOperation {
    pub fn requires_epoch(&self) -> bool {
        matches!(self, Self::Change { .. })
    }
}
impl TryFrom<pb::DesktopIntegrationRequest> for IntegrationOperation {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopIntegrationRequest) -> Result<Self, Self::Error> {
        use pb::desktop_integration_request::Operation;
        Ok(
            match value
                .operation
                .ok_or(ProtocolError::InvalidField("integration_operation"))?
            {
                Operation::Read(_) => Self::Read,
                Operation::Change(change) => Self::Change {
                    provider: change.provider.try_into()?,
                    expected_revision: change.expected_revision,
                    action: change.action.try_into()?,
                },
                Operation::ReadJob(read) => {
                    validate_text(&read.job_id, "job_id", 256)?;
                    Self::ReadJob {
                        job_id: read.job_id,
                    }
                }
            },
        )
    }
}
impl From<IntegrationOperation> for pb::DesktopIntegrationRequest {
    fn from(value: IntegrationOperation) -> Self {
        use pb::desktop_integration_request::Operation;
        Self {
            operation: Some(match value {
                IntegrationOperation::Read => Operation::Read(pb::DesktopReadIntegrations {}),
                IntegrationOperation::Change {
                    provider,
                    expected_revision,
                    action,
                } => Operation::Change(pb::DesktopChangeIntegration {
                    provider: pb::Provider::from(provider) as i32,
                    expected_revision,
                    action: pb::DesktopIntegrationAction::from(action) as i32,
                }),
                IntegrationOperation::ReadJob { job_id } => {
                    Operation::ReadJob(pb::DesktopReadIntegrationJob { job_id })
                }
            }),
        }
    }
}
