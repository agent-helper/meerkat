//! The maintenance lease: the Host closes admission to new execution on its own thread,
//! grants a 30-second lease when idle, reopens when the lease is cancelled, expires or its
//! holder goes, and after a commit never reopens. Time is the core's own clock, moved by hand.

use super::fixtures::{acknowledged, connect, failure, request};
use super::*;
use crate::application::{MAINTENANCE_LEASE, MaintenanceError, Principal};
use meerkat_protocol::view::{
    ClientOperation, ClientProfile, ClientReplyPayload, Epoch, LeaseRef, MaintenanceLeaseGrant,
    MaintenanceOperation, Provider as WireProvider, SessionAddress, SubmitMode,
};
use std::time::Instant;

fn idle(dir: &Path) -> HostCore {
    let mut core = fixtures::core(dir);
    core.clock = Some(Instant::now());
    core
}

fn advance(core: &mut HostCore, by: Duration) {
    core.clock = core.clock.map(|now| now + by);
}

fn address(core: &HostCore, index: usize) -> SessionAddress {
    let id = &core.agent_chat.sessions[index].session.id;
    let id = format!("remote:{}:{id}", core.remote_control_epoch);
    SessionAddress::new(WireProvider::Claude, id).unwrap()
}

fn enqueue(session: SessionAddress) -> ClientOperation {
    ClientOperation::SubmitInput {
        session,
        text: "later".into(),
        attachments: Vec::new(),
        mode: SubmitMode::Enqueue,
    }
}

#[test]
fn busy_host_refuses_lease_and_reopens_admission() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, _job) = fixtures::running(dir.path(), crate::runtime::Provider::Claude);
    core.clock = Some(Instant::now());
    let client = connect(&mut core);
    match core.prepare_shutdown(client, true) {
        Err(MaintenanceError::Busy(reasons)) => assert!(!reasons.is_empty()),
        other => panic!("a running turn grants no lease: {other:?}"),
    }
    assert!(core.admitting(), "refused, admission reopens at once");
    let session = address(&core, index);
    assert!(acknowledged(&request(
        &mut core,
        client,
        "q",
        enqueue(session)
    )));
}

#[test]
fn draining_refuses_new_execution_until_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, _job) = fixtures::running(dir.path(), crate::runtime::Provider::Claude);
    core.clock = Some(Instant::now());
    let client = connect(&mut core);
    // The caller explicitly accepts running work: the lease is granted anyway.
    let lease = core.prepare_shutdown(client, false).unwrap();
    assert!(!core.admitting());
    let session = address(&core, index);
    let reply = request(&mut core, client, "q", enqueue(session.clone()));
    assert_eq!(failure(&reply), "host_draining");
    core.cancel_maintenance(client, &lease.token).unwrap();
    assert!(core.admitting());
    assert!(acknowledged(&request(
        &mut core,
        client,
        "q2",
        enqueue(session)
    )));
}

#[test]
fn lease_expires_after_thirty_seconds_and_reopens_admission() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = idle(dir.path());
    let client = connect(&mut core);
    let lease = core.prepare_shutdown(client, true).unwrap();
    assert_eq!(lease.expires_in, MAINTENANCE_LEASE);
    assert!(
        !format!("{lease:?}").contains(&lease.token),
        "the token is never logged"
    );
    assert_eq!(MAINTENANCE_LEASE, Duration::from_secs(30));
    assert_eq!(core.maintenance_delay(), Some(MAINTENANCE_LEASE));
    advance(&mut core, Duration::from_secs(29));
    assert!(!core.admitting());
    advance(&mut core, Duration::from_secs(2));
    assert!(core.expire_maintenance(), "the lease ran out");
    assert!(core.admitting());
    assert_eq!(core.maintenance_delay(), None);
    assert_eq!(
        core.commit_shutdown(client, &lease),
        Err(MaintenanceError::NoLease)
    );
    assert!(!core.shutdown_committed());
}

#[test]
fn expired_lease_is_refused_before_the_loop_notices() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = idle(dir.path());
    let client = connect(&mut core);
    let lease = core.prepare_shutdown(client, true).unwrap();
    advance(&mut core, MAINTENANCE_LEASE + Duration::from_millis(1));
    assert_eq!(
        core.commit_shutdown(client, &lease),
        Err(MaintenanceError::NoLease)
    );
    assert!(core.admitting());
}

#[test]
fn disconnect_of_holder_reopens_admission() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = idle(dir.path());
    let holder = connect(&mut core);
    let other = connect(&mut core);
    let lease = core.prepare_shutdown(holder, true).unwrap();
    assert_eq!(
        core.prepare_shutdown(other, true),
        Err(MaintenanceError::Held)
    );
    core.disconnect(other);
    assert!(!core.admitting(), "another client leaving keeps the lease");
    core.disconnect(holder);
    assert!(core.admitting());
    let again = connect(&mut core);
    assert_eq!(
        core.commit_shutdown(again, &lease),
        Err(MaintenanceError::NoLease)
    );
}

#[test]
fn old_epoch_or_generation_commit_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = idle(dir.path());
    let client = connect(&mut core);
    let first = core.prepare_shutdown(client, true).unwrap();
    core.cancel_maintenance(client, &first.token).unwrap();
    let second = core.prepare_shutdown(client, true).unwrap();
    assert!(second.generation > first.generation);
    assert_eq!(
        core.commit_shutdown(client, &first),
        Err(MaintenanceError::StaleGeneration)
    );
    let mut other_run = second.clone();
    other_run.epoch = "an-earlier-run".into();
    assert_eq!(
        core.commit_shutdown(client, &other_run),
        Err(MaintenanceError::WrongEpoch)
    );
    assert!(!core.shutdown_committed());
    assert!(
        !core.admitting(),
        "refused commits leave the lease as it was"
    );
}

#[test]
fn committed_shutdown_never_reopens_admission() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = idle(dir.path());
    let client = connect(&mut core);
    let lease = core.prepare_shutdown(client, true).unwrap();
    core.commit_shutdown(client, &lease).unwrap();
    assert!(core.shutdown_committed());
    advance(&mut core, Duration::from_secs(3600));
    assert!(!core.expire_maintenance());
    core.disconnect(client);
    assert!(!core.admitting(), "a commit is irreversible");
    let later = connect(&mut core);
    assert_eq!(
        core.cancel_maintenance(later, &lease.token),
        Err(MaintenanceError::Committed)
    );
    assert_eq!(
        core.prepare_shutdown(later, true),
        Err(MaintenanceError::Committed)
    );
}

#[test]
fn controller_cannot_take_a_lease() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = idle(dir.path());
    let phone = core.connect(
        Principal::Device {
            id: "phone-1".into(),
            role: meerkat_protocol::view::DeviceRole::Controller,
        },
        ClientProfile::Mobile,
    );
    assert_eq!(
        core.prepare_shutdown(phone, true),
        Err(MaintenanceError::Forbidden)
    );
    assert!(core.admitting());
}

#[test]
fn draining_holds_queued_messages_back() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, index, mut job) =
        fixtures::running(dir.path(), crate::runtime::Provider::Claude);
    core.clock = Some(Instant::now());
    let client = connect(&mut core);
    let session = address(&core, index);
    assert!(acknowledged(&request(
        &mut core,
        client,
        "q",
        enqueue(session)
    )));
    let lease = core.prepare_shutdown(client, false).unwrap();
    core.input(super::queue::ended(
        &job,
        crate::runtime::Provider::Claude,
        "completed",
    ));
    core.advance_queues();
    assert_eq!(
        core.agent_chat.sessions[index].queue.len(),
        1,
        "nothing goes"
    );
    core.cancel_maintenance(client, &lease.token).unwrap();
    core.advance_queues();
    assert!(core.agent_chat.sessions[index].queue.is_empty());
    let _ = &mut job;
}

fn prepare(cancel_running: bool) -> ClientOperation {
    ClientOperation::Maintenance(MaintenanceOperation::PrepareShutdown { cancel_running })
}

fn commit(lease: LeaseRef) -> ClientOperation {
    ClientOperation::Maintenance(MaintenanceOperation::CommitShutdown(lease))
}

fn commit_restart(lease: LeaseRef) -> ClientOperation {
    ClientOperation::Maintenance(MaintenanceOperation::CommitRestart(lease))
}

fn granted(payload: ClientReplyPayload) -> MaintenanceLeaseGrant {
    match payload {
        ClientReplyPayload::MaintenanceLease(grant) => *grant,
        other => panic!("no lease: {other:?}"),
    }
}

#[test]
fn the_lease_over_the_protocol_is_the_hosts_lease() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = idle(dir.path());
    let client = connect(&mut core);
    let grant = granted(request(&mut core, client, "p", prepare(false)));
    assert_eq!(grant.identity, core.identity(), "bound to this run");
    assert_eq!(
        u128::from(grant.expires_in_ms),
        MAINTENANCE_LEASE.as_millis()
    );
    assert!(!core.admitting(), "admission closed while the lease holds");
    // One lease at a time.
    assert_eq!(
        failure(&request(&mut core, client, "p2", prepare(false))),
        "maintenance_held"
    );
    let cancel = ClientOperation::Maintenance(MaintenanceOperation::CancelMaintenance {
        token: grant.token.clone(),
    });
    assert!(acknowledged(&request(&mut core, client, "c", cancel)));
    assert!(core.admitting());
    assert_eq!(
        failure(&request(&mut core, client, "k", commit(grant.lease()))),
        "no_lease",
        "a cancelled lease stops nothing"
    );
    assert!(!core.shutdown_committed());
}

#[test]
fn only_a_current_lease_commits_the_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = idle(dir.path());
    let client = connect(&mut core);
    let grant = granted(request(&mut core, client, "p", prepare(false)));
    let mut stale = grant.lease();
    stale.generation -= 1;
    assert_eq!(
        failure(&request(&mut core, client, "k1", commit(stale))),
        "stale_lease"
    );
    let mut other_run = grant.lease();
    other_run.epoch = Epoch::new("another-run").unwrap();
    assert_eq!(
        failure(&request(&mut core, client, "k2", commit(other_run))),
        "host_restarted"
    );
    assert!(!core.shutdown_committed());
    assert!(acknowledged(&request(
        &mut core,
        client,
        "k3",
        commit(grant.lease())
    )));
    assert!(core.shutdown_committed());
    assert_eq!(
        failure(&request(&mut core, client, "p3", prepare(false))),
        "shutting_down"
    );
}

#[test]
fn a_busy_host_refuses_the_protocol_lease_with_its_reasons() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, _index, _job) = fixtures::running(dir.path(), crate::runtime::Provider::Claude);
    core.clock = Some(Instant::now());
    let client = connect(&mut core);
    match request(&mut core, client, "p", prepare(false)) {
        ClientReplyPayload::Failure(failure) => {
            assert_eq!(failure.code, "busy");
            assert!(
                failure.message.contains("turn_running"),
                "{}",
                failure.message
            );
        }
        other => panic!("a running turn grants no lease: {other:?}"),
    }
    assert!(core.admitting());
    // Cancelling running work is the caller's explicit choice.
    granted(request(&mut core, client, "p2", prepare(true)));
}

#[test]
fn a_controller_cannot_take_the_lease() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = idle(dir.path());
    let phone = core.connect(
        Principal::Device {
            id: "phone".into(),
            role: meerkat_protocol::view::DeviceRole::Controller,
        },
        ClientProfile::Mobile,
    );
    assert_eq!(
        failure(&request(&mut core, phone, "p", prepare(false))),
        "forbidden"
    );
    assert!(core.admitting());
}

#[test]
fn an_unsupervised_host_refuses_restart_and_keeps_the_lease() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = idle(dir.path());
    let client = connect(&mut core);
    let grant = granted(request(&mut core, client, "p", prepare(false)));
    assert_eq!(
        failure(&request(
            &mut core,
            client,
            "r",
            commit_restart(grant.lease())
        )),
        "not_supervised"
    );
    assert!(!core.shutdown_committed());
    assert!(!core.admitting(), "the lease still holds admission closed");
    assert!(
        acknowledged(&request(&mut core, client, "k", commit(grant.lease()))),
        "the same lease still commits a plain shutdown"
    );
    assert!(core.shutdown_committed());
    assert!(!core.restart_committed());
}

#[test]
fn a_supervised_host_commits_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = idle(dir.path());
    core.supervised = true;
    let client = connect(&mut core);
    let grant = granted(request(&mut core, client, "p", prepare(false)));
    let mut stale = grant.lease();
    stale.generation -= 1;
    assert_eq!(
        failure(&request(&mut core, client, "r1", commit_restart(stale))),
        "stale_lease",
        "the lease rules are the shutdown's"
    );
    assert!(!core.shutdown_committed());
    assert!(acknowledged(&request(
        &mut core,
        client,
        "r2",
        commit_restart(grant.lease())
    )));
    assert!(core.shutdown_committed());
    assert!(core.restart_committed());
}
