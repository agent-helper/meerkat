//! The Windows primitives against the real system: the user's SID, owner-only files and the
//! instance's stop event. Runs only on Windows (CI or a Windows machine); nothing here
//! touches Task Scheduler.

#![cfg(windows)]

use meerkat_service_manager::ServiceManager;
use meerkat_service_manager::win32::{
    Sid, StopListener, admits_current_user_alone, directory_owned_by_current_user, request_stop,
    restrict_to_current_user,
};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::Duration;

/// A key no other test (or Host) uses.
fn unique_key() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!(
        "{:08x}{:08x}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    )
}

#[test]
fn the_current_user_has_a_sid_that_round_trips() {
    let sid = Sid::current_user().unwrap();
    let text = sid.to_string_sid().unwrap();
    assert!(text.starts_with("S-1-"), "{text}");
    assert_eq!(Sid::parse(&text).unwrap(), sid);
    assert_eq!(Sid::of_process(std::process::id()).unwrap(), sid);
    assert_ne!(Sid::parse("S-1-5-18").unwrap(), sid, "not LocalSystem");
}

#[test]
fn session_source_must_be_an_owned_directory() {
    let dir = tempfile::tempdir().unwrap();
    assert!(directory_owned_by_current_user(dir.path()).unwrap());
    let file = dir.path().join("file");
    assert!(directory_owned_by_current_user(&file).is_err());
    std::fs::write(&file, b"").unwrap();
    assert!(!directory_owned_by_current_user(&file).unwrap());
}

#[test]
fn restricted_files_and_folders_admit_this_user_alone() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("host-key.pem");
    std::fs::write(&file, "secret").unwrap();
    assert!(
        !admits_current_user_alone(&file).unwrap(),
        "an inherited DACL is not owner-only"
    );
    restrict_to_current_user(&file).unwrap();
    assert!(admits_current_user_alone(&file).unwrap());
    assert_eq!(std::fs::read(&file).unwrap(), b"secret", "still readable");

    let folder = dir.path().join("remote");
    std::fs::create_dir(&folder).unwrap();
    restrict_to_current_user(&folder).unwrap();
    assert!(admits_current_user_alone(&folder).unwrap());
}

#[test]
fn a_stop_request_reaches_the_host_waiting_for_it() {
    let key = unique_key();
    assert!(!request_stop(&key).unwrap(), "nobody waits yet");
    let (stopped, heard) = mpsc::channel();
    let listener = StopListener::spawn(&key, move || {
        let _ = stopped.send(());
    })
    .unwrap();
    assert!(request_stop(&key).unwrap());
    heard.recv_timeout(Duration::from_secs(5)).unwrap();
    drop(listener);
    assert!(!request_stop(&key).unwrap(), "gone with the listener");
}

#[test]
fn a_dropped_listener_stops_waiting_without_calling_back() {
    let key = unique_key();
    let (stopped, heard) = mpsc::channel();
    let listener = StopListener::spawn(&key, move || {
        let _ = stopped.send(());
    })
    .unwrap();
    drop(listener);
    assert!(heard.recv_timeout(Duration::from_millis(200)).is_err());
}

#[test]
fn another_instance_is_not_stopped() {
    let (mine, other) = (unique_key(), unique_key());
    let (stopped, heard) = mpsc::channel();
    let _listener = StopListener::spawn(&mine, move || {
        let _ = stopped.send(());
    })
    .unwrap();
    assert!(!request_stop(&other).unwrap());
    assert!(heard.recv_timeout(Duration::from_millis(200)).is_err());
}

#[test]
fn windows_has_a_user_service_backend() {
    // Builds the Task Scheduler backend only; no schtasks call is made.
    assert!(ServiceManager::for_current_user().is_ok());
}
