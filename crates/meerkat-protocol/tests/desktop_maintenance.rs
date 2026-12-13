//! The maintenance lease a manager takes before the Host shuts itself down: owner-only,
//! bound to the run, and its token never shown in debug output.

use meerkat_protocol::{v1 as pb, view::*};

fn identity() -> HostIdentity {
    HostIdentity {
        host_id: HostId::new("host-1").unwrap(),
        epoch: Epoch::new("run-1").unwrap(),
        protocol_revision: ProtocolRevision::CURRENT,
        service_version: "0.1.0".into(),
        process_id: None,
        os_name: None,
        os_version: None,
        config_dir: None,
    }
}

fn lease_ref() -> LeaseRef {
    LeaseRef {
        token: SecretString::new("lease-token").unwrap(),
        epoch: Epoch::new("run-1").unwrap(),
        generation: 3,
    }
}

#[test]
fn maintenance_requests_are_owner_writes_bound_to_the_run() {
    for operation in [
        MaintenanceOperation::PrepareShutdown {
            cancel_running: false,
        },
        MaintenanceOperation::PrepareShutdown {
            cancel_running: true,
        },
        MaintenanceOperation::CancelMaintenance {
            token: SecretString::new("lease-token").unwrap(),
        },
        MaintenanceOperation::CommitShutdown(lease_ref()),
        MaintenanceOperation::CommitRestart(lease_ref()),
    ] {
        let request = ClientRequest {
            id: "manage-1".into(),
            epoch: Some(Epoch::new("run-1").unwrap()),
            operation: ClientOperation::Maintenance(operation),
        };
        assert_eq!(request.operation.required_role(), DeviceRole::Owner);
        assert!(request.operation.requires_epoch());
        assert_eq!(
            ClientRequest::try_from(pb::DesktopRequest::from(request.clone())).unwrap(),
            request
        );
        let mut wire = pb::DesktopRequest::from(request);
        wire.epoch = None;
        assert!(
            ClientRequest::try_from(wire).is_err(),
            "a write needs the epoch"
        );
    }
}

#[test]
fn an_unset_prepare_requires_the_host_idle() {
    // A client that leaves the field out never cancels running work by accident.
    let wire = pb::DesktopRequest {
        id: "manage-1".into(),
        epoch: Some("run-1".into()),
        operation: Some(pb::desktop_request::Operation::Maintenance(
            pb::DesktopMaintenanceRequest {
                operation: Some(pb::desktop_maintenance_request::Operation::PrepareShutdown(
                    pb::DesktopPrepareShutdown::default(),
                )),
            },
        )),
    };
    assert_eq!(
        ClientRequest::try_from(wire).unwrap().operation,
        ClientOperation::Maintenance(MaintenanceOperation::PrepareShutdown {
            cancel_running: false
        })
    );
}

#[test]
fn blank_tokens_and_missing_operations_are_refused() {
    let wire = |operation| pb::DesktopRequest {
        id: "manage-1".into(),
        epoch: Some("run-1".into()),
        operation: Some(pb::desktop_request::Operation::Maintenance(
            pb::DesktopMaintenanceRequest { operation },
        )),
    };
    use pb::desktop_maintenance_request::Operation;
    for operation in [
        None,
        Some(Operation::CancelMaintenance(pb::DesktopCancelMaintenance {
            token: " ".into(),
        })),
        Some(Operation::CommitShutdown(pb::DesktopCommitShutdown {
            token: String::new(),
            epoch: "run-1".into(),
            generation: 1,
        })),
        Some(Operation::CommitShutdown(pb::DesktopCommitShutdown {
            token: "lease-token".into(),
            epoch: String::new(),
            generation: 1,
        })),
        Some(Operation::CommitRestart(pb::DesktopCommitShutdown {
            token: "lease-token".into(),
            epoch: String::new(),
            generation: 1,
        })),
    ] {
        assert!(ClientRequest::try_from(wire(operation)).is_err());
    }
}

#[test]
fn a_granted_lease_round_trips_and_stays_with_its_run() {
    let lease = MaintenanceLeaseGrant {
        identity: identity(),
        token: SecretString::new("lease-token").unwrap(),
        generation: 3,
        expires_in_ms: 30_000,
    };
    assert_eq!(lease.lease(), lease_ref());
    let reply = ClientReply {
        id: "manage-1".into(),
        identity: identity(),
        host_now_ms: None,
        payload: ClientReplyPayload::MaintenanceLease(Box::new(lease.clone())),
    };
    assert_eq!(
        ClientReply::try_from(pb::DesktopReply::from(reply.clone())).unwrap(),
        reply
    );
    // A lease naming another run is not this reply's.
    let mut other = pb::DesktopReply::from(reply);
    if let Some(pb::desktop_reply::Result::MaintenanceLease(lease)) = &mut other.result {
        lease.identity.as_mut().unwrap().epoch = "run-2".into();
    }
    assert!(ClientReply::try_from(other).is_err());
}

#[test]
fn lease_tokens_never_show_in_debug_output() {
    let grant = MaintenanceLeaseGrant {
        identity: identity(),
        token: SecretString::new("lease-token").unwrap(),
        generation: 3,
        expires_in_ms: 30_000,
    };
    let operation = ClientOperation::Maintenance(MaintenanceOperation::CommitShutdown(lease_ref()));
    for text in [format!("{grant:?}"), format!("{operation:?}")] {
        assert!(!text.contains("lease-token"), "{text}");
    }
}
