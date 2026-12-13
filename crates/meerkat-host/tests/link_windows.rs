#![cfg(windows)]
//! The named pipe that stands for `link.sock` on Windows, with the client the forwarder
//! (`meerkat-hook.exe`) uses.
use meerkat_host::link::{self, LinkRequest};
use meerkat_host::runtime::Provider;
use std::io::{Read, Write};
use std::sync::mpsc;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(2);

fn start(
    dir: &tempfile::TempDir,
) -> (
    link::LinkServer,
    std::path::PathBuf,
    mpsc::Receiver<LinkRequest>,
) {
    let socket = link::socket_path(dir.path());
    let (tx, rx) = mpsc::channel();
    let tx = std::sync::Mutex::new(tx);
    let server = link::serve(&socket, move |request| {
        let _ = tx.lock().unwrap().send(request);
    })
    .unwrap();
    (server, socket, rx)
}

#[test]
fn forwarded_reports_arrive_in_order_with_the_forwarders_parent() {
    let dir = tempfile::tempdir().unwrap();
    let (_server, socket, rx) = start(&dir);
    let claude =
        br#"{"hook":{"hook_event_name":"Stop","session_id":"s1"},"pane":"3","interactive":true}"#;
    link::forward(&socket, Provider::Claude, claude, &[]).unwrap();
    let codex = br#"{"hook_event_name":"PermissionRequest","session_id":"c1"}"#;
    let headers = [
        ("X-Meerkat-Pane", "7"),
        ("X-Meerkat-Term", "WezTerm"),
        ("X-Meerkat-Parent", "1"),
    ];
    link::forward(&socket, Provider::Codex, codex, &headers).unwrap();

    let first = rx.recv_timeout(WAIT).unwrap();
    assert_eq!(first.provider, Provider::Claude);
    assert_eq!(first.hook["session_id"], "s1");
    assert_eq!(first.parent_pid, None);
    let second = rx.recv_timeout(WAIT).unwrap();
    assert_eq!(second.provider, Provider::Codex);
    // The kernel's client is this test process: its parent, not what the header claims.
    assert_ne!(second.parent_pid, Some(1));
    assert!(second.parent_pid.is_some());
}

#[test]
fn bad_reports_are_refused_and_never_handled() {
    let dir = tempfile::tempdir().unwrap();
    let (_server, socket, rx) = start(&dir);
    let refused = link::forward(&socket, Provider::Codex, b"not json", &[]).unwrap_err();
    assert!(refused.to_string().contains("400"), "{refused}");
    let mut raw = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(link::pipe_name(&socket))
        .unwrap();
    raw.write_all(b"POST /v1/nope HTTP/1.1\r\nContent-Length: 2\r\n\r\n{}")
        .unwrap();
    let mut reply = String::new();
    let _ = raw.read_to_string(&mut reply);
    assert!(reply.starts_with("HTTP/1.1 404"), "{reply}");
    assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
}

#[test]
fn a_stalled_client_holds_up_no_other() {
    let dir = tempfile::tempdir().unwrap();
    let (_server, socket, rx) = start(&dir);
    let mut stalled = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(link::pipe_name(&socket))
        .unwrap();
    stalled
        .write_all(b"POST /v1/codex HTTP/1.1\r\nContent-Len")
        .unwrap();
    let body = br#"{"hook_event_name":"Stop","session_id":"c2"}"#;
    link::forward(&socket, Provider::Codex, body, &[]).unwrap();
    assert_eq!(rx.recv_timeout(WAIT).unwrap().hook["session_id"], "c2");
}

#[test]
fn one_receiver_per_folder_and_the_name_is_free_again_once_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let socket = link::socket_path(dir.path());
    let first = link::serve(&socket, |_| {}).unwrap();
    assert!(link::serve(&socket, |_| {}).is_err());
    drop(first);
    let (tx, rx) = mpsc::channel();
    let tx = std::sync::Mutex::new(tx);
    let _second = link::serve(&socket, move |request| {
        let _ = tx.lock().unwrap().send(request);
    })
    .unwrap();
    let body = br#"{"hook_event_name":"Stop","session_id":"c3"}"#;
    link::forward(&socket, Provider::Codex, body, &[]).unwrap();
    assert_eq!(rx.recv_timeout(WAIT).unwrap().hook["session_id"], "c3");
}
