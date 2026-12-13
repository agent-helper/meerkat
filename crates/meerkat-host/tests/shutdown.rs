//! Explicit shutdown: the Host stops taking work, cleans up within its budget and says how it
//! went, a committed maintenance lease makes it stop by itself, and a failure to save is an
//! error rather than a quiet exit.

#[path = "support/client.rs"]
mod client;

use meerkat_host::host::{SHUTDOWN_BUDGET, ShutdownError, StopCause, prepare};
use meerkat_protocol::view::{ClientOperation, ClientReplyPayload, MaintenanceOperation};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[test]
fn the_budget_is_fifteen_seconds() {
    assert_eq!(SHUTDOWN_BUDGET, Duration::from_secs(15));
}

#[cfg(unix)]
#[test]
fn shutdown_reports_a_clean_stop_and_removes_the_link_socket() {
    let dir = tempfile::tempdir().unwrap();
    // macOS limits socket paths to 104 bytes, so the socket's directory is short.
    let user_dir = tempfile::Builder::new()
        .prefix("mk")
        .tempdir_in("/tmp")
        .unwrap();
    let mut options = client::options(dir.path());
    options.user_dir = user_dir.path().to_owned();
    let host = prepare(options).serve().unwrap();
    let socket = user_dir.path().join("link.sock");
    let deadline = Instant::now() + Duration::from_secs(3);
    while !socket.exists() {
        assert!(Instant::now() < deadline, "the Host listens on link.sock");
        std::thread::sleep(Duration::from_millis(10));
    }
    let report = host.shutdown(SHUTDOWN_BUDGET).unwrap();
    assert_eq!(report.cause, StopCause::Requested);
    assert!(report.elapsed < SHUTDOWN_BUDGET, "{:?}", report.elapsed);
    assert!(!report.settings_saved, "nothing waited to be saved");
    assert!(!socket.exists(), "the link socket is gone");
}

#[test]
fn shutdown_keeps_peer_settings_already_saved_before_listening() {
    let dir = tempfile::tempdir().unwrap();
    let host = client::host(dir.path());
    // Unified peer settings are persisted atomically by the owner operation.
    let port = client::enable_remote(&client::owner(&host));
    let report = host.shutdown(SHUTDOWN_BUDGET).unwrap();
    assert!(
        !report.settings_saved,
        "explicit peer settings have no pending autosave"
    );
    let saved = meerkat_host::HostSettings::load(&dir.path().join("config")).unwrap();
    assert_eq!(saved.remote.peer.unwrap().bind_address.port(), port);
}

// Pending autosave success/failure coverage now uses a real RuntimeDetected input
// in host_core::tests::runtime; peer listener metadata no longer schedules autosave.

#[test]
fn cleanup_beyond_the_budget_is_reported_unfinished() {
    let dir = tempfile::tempdir().unwrap();
    let host = client::host(dir.path());
    let started = Instant::now();
    match host.shutdown(Duration::ZERO) {
        Err(ShutdownError::Timeout(budget)) => assert_eq!(budget, Duration::ZERO),
        other => panic!("no time to clean up: {other:?}"),
    }
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "a timeout does not wait for the cleanup"
    );
}

#[test]
fn a_committed_lease_stops_the_host_by_itself() {
    let dir = tempfile::tempdir().unwrap();
    let (stopping, stopped) = mpsc::channel();
    let host = prepare(client::options(dir.path()))
        .on_stopping(move |cause| {
            let _ = stopping.send(cause);
        })
        .serve()
        .unwrap();
    let owner = client::owner(&host);
    let prepare_op = ClientOperation::Maintenance(MaintenanceOperation::PrepareShutdown {
        cancel_running: false,
    });
    let grant = match client::ask(&owner, "prepare", prepare_op).payload {
        ClientReplyPayload::MaintenanceLease(grant) => grant,
        other => panic!("no lease: {other:?}"),
    };
    let commit = ClientOperation::Maintenance(MaintenanceOperation::CommitShutdown(grant.lease()));
    let reply = client::ask(&owner, "commit", commit);
    assert!(
        matches!(reply.payload, ClientReplyPayload::Acknowledged(_)),
        "the commit is answered before the Host goes: {:?}",
        reply.payload
    );
    assert_eq!(
        stopped.recv_timeout(Duration::from_secs(5)).unwrap(),
        StopCause::Committed
    );
    // Nothing new is taken in once the Host left its loop.
    assert!(
        host.handle()
            .connect(
                meerkat_host::application::Principal::LocalUser,
                meerkat_protocol::view::ClientProfile::Desktop,
            )
            .is_none()
    );
    let report = host.shutdown(SHUTDOWN_BUDGET).unwrap();
    assert_eq!(report.cause, StopCause::Committed);
}
