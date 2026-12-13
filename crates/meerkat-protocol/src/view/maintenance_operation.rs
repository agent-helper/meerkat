//! The maintenance lease a manager takes before the Host shuts itself down for an upgrade or
//! restart. Owner-only writes bound to the run; tokens are [`SecretString`]s, redacted from
//! debug output.

use super::{Epoch, HostIdentity, ProtocolError, SecretString};
use crate::v1 as pb;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MaintenanceOperation {
    /// Closes admission and, the Host idle (or `cancel_running`), grants a lease.
    PrepareShutdown { cancel_running: bool },
    /// Withdraws an uncommitted lease: admission reopens.
    CancelMaintenance { token: SecretString },
    /// The Host shuts itself down; irreversible once acknowledged.
    CommitShutdown(LeaseRef),
    /// Like [`Self::CommitShutdown`], but the service manager starts the Host again; only a
    /// supervised Host accepts it.
    CommitRestart(LeaseRef),
}

/// What names a granted lease when committing it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeaseRef {
    pub token: SecretString,
    pub epoch: Epoch,
    pub generation: u64,
}

/// A lease the Host granted to the connection that asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaintenanceLeaseGrant {
    /// `identity.epoch` is the run the lease is bound to.
    pub identity: HostIdentity,
    pub token: SecretString,
    pub generation: u64,
    pub expires_in_ms: u32,
}

impl MaintenanceLeaseGrant {
    pub fn lease(&self) -> LeaseRef {
        LeaseRef {
            token: self.token.clone(),
            epoch: self.identity.epoch.clone(),
            generation: self.generation,
        }
    }
}

impl TryFrom<pb::DesktopMaintenanceRequest> for MaintenanceOperation {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopMaintenanceRequest) -> Result<Self, Self::Error> {
        use pb::desktop_maintenance_request::Operation;
        Ok(
            match value
                .operation
                .ok_or(ProtocolError::InvalidField("maintenance_operation"))?
            {
                Operation::PrepareShutdown(prepare) => Self::PrepareShutdown {
                    cancel_running: prepare.cancel_running,
                },
                Operation::CancelMaintenance(cancel) => Self::CancelMaintenance {
                    token: lease_token(cancel.token)?,
                },
                Operation::CommitShutdown(commit) => Self::CommitShutdown(LeaseRef {
                    token: lease_token(commit.token)?,
                    epoch: Epoch::new(commit.epoch)?,
                    generation: commit.generation,
                }),
                Operation::CommitRestart(commit) => Self::CommitRestart(LeaseRef {
                    token: lease_token(commit.token)?,
                    epoch: Epoch::new(commit.epoch)?,
                    generation: commit.generation,
                }),
            },
        )
    }
}

impl From<MaintenanceOperation> for pb::DesktopMaintenanceRequest {
    fn from(value: MaintenanceOperation) -> Self {
        use pb::desktop_maintenance_request::Operation;
        Self {
            operation: Some(match value {
                MaintenanceOperation::PrepareShutdown { cancel_running } => {
                    Operation::PrepareShutdown(pb::DesktopPrepareShutdown { cancel_running })
                }
                MaintenanceOperation::CancelMaintenance { token } => {
                    Operation::CancelMaintenance(pb::DesktopCancelMaintenance {
                        token: token.as_str().to_owned(),
                    })
                }
                MaintenanceOperation::CommitShutdown(lease) => {
                    Operation::CommitShutdown(commit_message(lease))
                }
                MaintenanceOperation::CommitRestart(lease) => {
                    Operation::CommitRestart(commit_message(lease))
                }
            }),
        }
    }
}

impl TryFrom<pb::DesktopMaintenanceLease> for MaintenanceLeaseGrant {
    type Error = ProtocolError;
    fn try_from(value: pb::DesktopMaintenanceLease) -> Result<Self, Self::Error> {
        Ok(Self {
            identity: value
                .identity
                .ok_or(ProtocolError::InvalidField("identity"))?
                .try_into()?,
            token: lease_token(value.token)?,
            generation: value.generation,
            expires_in_ms: value.expires_in_ms,
        })
    }
}

impl From<MaintenanceLeaseGrant> for pb::DesktopMaintenanceLease {
    fn from(value: MaintenanceLeaseGrant) -> Self {
        Self {
            identity: Some(value.identity.into()),
            token: value.token.as_str().to_owned(),
            generation: value.generation,
            expires_in_ms: value.expires_in_ms,
        }
    }
}

fn commit_message(lease: LeaseRef) -> pb::DesktopCommitShutdown {
    pb::DesktopCommitShutdown {
        token: lease.token.as_str().to_owned(),
        epoch: lease.epoch.as_str().to_owned(),
        generation: lease.generation,
    }
}

fn lease_token(token: String) -> Result<SecretString, ProtocolError> {
    SecretString::new(token).map_err(|_| ProtocolError::InvalidField("lease_token"))
}
