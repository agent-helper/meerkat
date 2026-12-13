//! The maintenance lease over the protocol: an owner's request reaches the same Host API
//! ([`HostCore::prepare_shutdown`] and the rest) a manager in this process uses. The
//! dispatcher has already checked the owner role and the request's epoch.

use super::{ConnectionId, MaintenanceError, MaintenanceLease, failure};
use crate::host_core::HostCore;
use meerkat_protocol::view::{
    ClientReplyPayload, LeaseRef, MaintenanceLeaseGrant, MaintenanceOperation,
    OperationAcknowledged, SecretString,
};

impl HostCore {
    pub(crate) fn maintenance_operation(
        &mut self,
        connection: ConnectionId,
        operation: MaintenanceOperation,
    ) -> ClientReplyPayload {
        let result = match operation {
            MaintenanceOperation::PrepareShutdown { cancel_running } => {
                return match self.prepare_shutdown(connection, !cancel_running) {
                    Ok(lease) => self.lease_grant(lease),
                    Err(error) => refusal(&error),
                };
            }
            MaintenanceOperation::CancelMaintenance { token } => {
                self.cancel_maintenance(connection, token.as_str())
            }
            MaintenanceOperation::CommitShutdown(lease) => {
                self.commit_shutdown(connection, &match_lease(lease))
            }
            MaintenanceOperation::CommitRestart(lease) => {
                self.commit_restart(connection, &match_lease(lease))
            }
        };
        match result {
            Ok(()) => {
                ClientReplyPayload::Acknowledged(Box::new(OperationAcknowledged { revision: None }))
            }
            Err(error) => refusal(&error),
        }
    }

    fn lease_grant(&self, lease: MaintenanceLease) -> ClientReplyPayload {
        let Ok(token) = SecretString::new(lease.token) else {
            return failure("internal_error", "The lease token cannot be sent");
        };
        ClientReplyPayload::MaintenanceLease(Box::new(MaintenanceLeaseGrant {
            identity: self.identity(),
            token,
            generation: lease.generation,
            expires_in_ms: u32::try_from(lease.expires_in.as_millis()).unwrap_or(u32::MAX),
        }))
    }
}

fn match_lease(lease: LeaseRef) -> MaintenanceLease {
    MaintenanceLease {
        token: lease.token.as_str().to_owned(),
        epoch: lease.epoch.as_str().to_owned(),
        generation: lease.generation,
        // Not part of the match: the Host checks its own expiry.
        expires_in: super::MAINTENANCE_LEASE,
    }
}

/// The failure code a client acts on, for each reason the Host refuses.
fn refusal(error: &MaintenanceError) -> ClientReplyPayload {
    match error {
        MaintenanceError::Forbidden => failure("forbidden", "Only the Host's owner may do this"),
        MaintenanceError::Busy(reasons) => {
            failure("busy", &format!("The Host is busy: {}", reasons.join(", ")))
        }
        MaintenanceError::Held => {
            failure("maintenance_held", "A maintenance lease is already held")
        }
        MaintenanceError::NoLease => failure(
            "no_lease",
            "No such lease: never granted, cancelled, expired or its holder left",
        ),
        MaintenanceError::StaleGeneration => {
            failure("stale_lease", "The lease is from an earlier grant")
        }
        MaintenanceError::WrongEpoch => failure(
            "host_restarted",
            "The lease is from another run of the Host",
        ),
        MaintenanceError::Committed => failure("shutting_down", "The Host is shutting down"),
        MaintenanceError::NotSupervised => failure(
            "not_supervised",
            "The Host runs in the foreground: nothing would start it again",
        ),
        MaintenanceError::ConnectionClosed => {
            failure("connection_closed", "This connection is closed")
        }
        MaintenanceError::HostStopped => failure("host_stopped", "The Host stopped"),
    }
}
