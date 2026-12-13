#![cfg(unix)]
use meerkat_host::link::{self, LinkRequest};
use meerkat_host::runtime::Provider;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

// macOS limits socket paths to 104 bytes, so keep the directory short.
fn short_dir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("mk")
        .tempdir_in("/tmp")
        .unwrap()
}

fn start(dir: &tempfile::TempDir) -> (link::LinkServer, PathBuf, mpsc::Receiver<LinkRequest>) {
    let path = link::socket_path(dir.path());
    let (tx, rx) = mpsc::channel();
    let tx = std::sync::Mutex::new(tx);
    let server = link::serve(&path, move |req| {
        let _ = tx.lock().unwrap().send(req);
    })
    .unwrap();
    (server, path, rx)
}

fn request(path: &PathBuf, head: &str, body: &[u8]) -> String {
    let mut s = UnixStream::connect(path).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let _ = s.write_all(head.as_bytes());
    let _ = s.write_all(body);
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out
}

fn post(path: &PathBuf, url: &str, extra: &str, body: &str) -> String {
    let head = format!(
        "POST {url} HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\n\r\n",
        body.len()
    );
    request(path, &head, body.as_bytes())
}

const WAIT: Duration = Duration::from_secs(1);

#[test]
fn claude_and_codex_posts_become_requests() {
    let dir = short_dir();
    let (_server, path, rx) = start(&dir);

    let body = r#"{"hook":{"hook_event_name":"Stop","session_id":"s1"},"pane":"11","term":"WezTerm","interactive":true}"#;
    let reply = post(&path, "/v1/claude", "", body);
    assert!(reply.starts_with("HTTP/1.1 204"), "{reply}");
    assert!(reply.contains("Connection: close"), "{reply}");
    let req = rx.recv_timeout(WAIT).unwrap();
    assert_eq!(req.provider, Provider::Claude);
    assert_eq!(req.hook["session_id"], "s1");
    assert_eq!(req.parent_pid, None);
    assert_eq!(req.interactive, Some(true));

    let body = r#"{"hook_event_name":"PermissionRequest","session_id":"c1"}"#;
    let extra = "X-Meerkat-Pane: 7\r\nX-Meerkat-Term: \r\nX-Meerkat-Parent: 4242\r\n";
    let reply = post(&path, "/v1/codex", extra, body);
    assert!(reply.starts_with("HTTP/1.1 204"), "{reply}");
    let req = rx.recv_timeout(WAIT).unwrap();
    assert_eq!(req.provider, Provider::Codex);
    assert_eq!(req.hook["hook_event_name"], "PermissionRequest");
    assert_eq!(req.parent_pid, Some(4242));
    assert_eq!(req.interactive, None);
}

#[test]
fn bad_requests_get_status_codes_and_no_callback() {
    let dir = short_dir();
    let (_server, path, rx) = start(&dir);

    let ok_hook = r#"{"hook_event_name":"Stop"}"#;
    assert!(post(&path, "/v1/codex", "", "not json").starts_with("HTTP/1.1 400"));
    assert!(post(&path, "/v1/codex", "", r#"{"session_id":"x"}"#).starts_with("HTTP/1.1 400"));
    assert!(post(&path, "/v1/claude", "", r#"{"pane":"1"}"#).starts_with("HTTP/1.1 400"));
    assert!(post(&path, "/v1/nope", "", ok_hook).starts_with("HTTP/1.1 404"));
    assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());

    // Over 1 MiB: rejected from the header, body never buffered.
    let big = vec![b' '; 1024 * 1024 + 1];
    let head = format!(
        "POST /v1/codex HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
        big.len()
    );
    let reply = request(&path, &head, &big);
    assert!(reply.starts_with("HTTP/1.1 413"), "{reply}");
    assert!(reply.contains("Connection: close"));
    assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
}

#[test]
fn stalled_and_malformed_clients_do_not_block_others() {
    let dir = short_dir();
    let (_server, path, rx) = start(&dir);

    let _silent = UnixStream::connect(&path).unwrap();
    let mut half = UnixStream::connect(&path).unwrap();
    half.write_all(b"POST /v1/codex HTTP/1.1\r\nContent-Len")
        .unwrap();
    let mut body_short = UnixStream::connect(&path).unwrap();
    body_short
        .write_all(b"POST /v1/codex HTTP/1.1\r\nContent-Length: 50\r\n\r\n{\"hook")
        .unwrap();

    let reply = post(&path, "/v1/codex", "", r#"{"hook_event_name":"Stop"}"#);
    assert!(reply.starts_with("HTTP/1.1 204"), "{reply}");
    rx.recv_timeout(WAIT).unwrap();
    assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
}

#[test]
fn socket_is_private_and_removed_on_drop() {
    let dir = short_dir();
    let path = link::socket_path(dir.path());
    std::fs::write(&path, b"stale").unwrap();

    let server = link::serve(&path, |_| {}).unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    drop(server);
    assert!(!path.exists());
    assert!(UnixStream::connect(&path).is_err());
}

#[test]
fn curl_with_large_body_is_not_stalled_by_expect_continue() {
    let dir = short_dir();
    let (_server, path, rx) = start(&dir);
    let filler = "a".repeat(900 * 1024);
    let body = format!(r#"{{"hook_event_name":"Stop","pad":"{filler}"}}"#);
    let file = dir.path().join("b.json");
    std::fs::write(&file, &body).unwrap();

    let started = std::time::Instant::now();
    let out = std::process::Command::new("curl")
        .args(["-sS", "--max-time", "5", "--unix-socket"])
        .arg(&path)
        .args([
            "-H",
            "Expect: 100-continue",
            "-H",
            "Content-Type: application/json",
        ])
        .args(["-X", "POST", "-o", "/dev/null", "-w", "%{http_code}"])
        .arg("--data-binary")
        .arg(format!("@{}", file.display()))
        .arg("http://localhost/v1/codex")
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "204");
    assert!(started.elapsed() < Duration::from_secs(1), "stalled");
    let req = rx.recv_timeout(WAIT).unwrap();
    assert_eq!(req.hook["pad"].as_str().unwrap().len(), filler.len());
}

#[test]
fn dropping_after_the_socket_was_replaced_returns_and_keeps_the_new_socket() {
    let dir = short_dir();
    let path = link::socket_path(dir.path());
    let first = link::serve(&path, |_| {}).unwrap();
    let (tx, rx) = mpsc::channel();
    let second = link::serve(&path, move |req| {
        let _ = tx.send(req);
    })
    .unwrap();

    let started = std::time::Instant::now();
    drop(first);
    assert!(started.elapsed() < WAIT, "drop hung");
    assert!(path.exists(), "other instance's socket was removed");
    let reply = post(&path, "/v1/codex", "", r#"{"hook_event_name":"Stop"}"#);
    assert!(reply.starts_with("HTTP/1.1 204"), "{reply}");
    rx.recv_timeout(WAIT).unwrap();

    // Also when the file is simply gone.
    std::fs::remove_file(&path).unwrap();
    let started = std::time::Instant::now();
    drop(second);
    assert!(started.elapsed() < WAIT, "drop hung");
}

#[test]
fn reports_are_handled_in_the_order_they_arrived() {
    let dir = short_dir();
    let path = link::socket_path(dir.path());
    let (tx, rx) = mpsc::channel();
    let _server = link::serve(&path, move |req: LinkRequest| {
        // Finding where a session runs (a process query) may take a while, and only a
        // report that may list something needs it: the turn's end here, not the prompt.
        let name = req.hook["hook_event_name"].as_str().unwrap().to_owned();
        if name == "Stop" {
            std::thread::sleep(Duration::from_millis(300));
        }
        let _ = tx.send(name);
    })
    .unwrap();

    // A prompt queued during the turn goes in right after it ends.
    for name in ["Stop", "UserPromptSubmit"] {
        let body = format!(r#"{{"hook":{{"hook_event_name":"{name}","session_id":"s1"}}}}"#);
        let reply = post(&path, "/v1/claude", "", &body);
        assert!(reply.starts_with("HTTP/1.1 204"), "{reply}");
    }
    let handled: Vec<String> = (0..2).map(|_| rx.recv_timeout(WAIT).unwrap()).collect();
    assert_eq!(handled, ["Stop", "UserPromptSubmit"]);
}

#[test]
fn the_client_is_answered_before_its_report_is_handled() {
    let dir = short_dir();
    let path = link::socket_path(dir.path());
    let (release, gate) = mpsc::channel::<()>();
    let gate = std::sync::Mutex::new(gate);
    let (tx, rx) = mpsc::channel();
    let _server = link::serve(&path, move |req| {
        // Handling may take a while (finding where the session runs).
        let _ = gate.lock().unwrap().recv_timeout(Duration::from_secs(10));
        let _ = tx.send(req);
    })
    .unwrap();

    let started = std::time::Instant::now();
    let reply = post(&path, "/v1/codex", "", r#"{"hook_event_name":"Stop"}"#);
    assert!(reply.starts_with("HTTP/1.1 204"), "{reply}");
    assert!(
        started.elapsed() < WAIT,
        "the client waited for the handler"
    );
    assert!(rx.try_recv().is_err(), "still being handled");
    release.send(()).unwrap();
    rx.recv_timeout(WAIT).unwrap();
}
