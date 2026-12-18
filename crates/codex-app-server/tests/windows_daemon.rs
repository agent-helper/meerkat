#![cfg(windows)]

use std::sync::Mutex;

struct Capture(Mutex<Vec<String>>);
static LOG: Capture = Capture(Mutex::new(Vec::new()));

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, record: &log::Record) {
        self.0.lock().unwrap().push(record.args().to_string());
    }
    fn flush(&self) {}
}

#[tokio::test]
async fn missing_socket_reports_connect_stage_and_winsock_code() {
    log::set_logger(&LOG).unwrap();
    log::set_max_level(log::LevelFilter::Debug);
    // Short relative path to stay within sun_path even with a long TEMP.
    let dir = tempfile::tempdir_in(".").unwrap();
    let path = std::path::Path::new(dir.path().file_name().unwrap()).join("missing.sock");
    let result = codex_app_server::monitor(&path, Default::default()).await;
    assert!(matches!(result, Err(codex_app_server::SdkError::Io)));
    let lines = LOG.0.lock().unwrap();
    assert!(
        lines.iter().any(|line| {
            line.contains("stage=socket.connect ")
                && line.split_whitespace().any(|part| {
                    part.strip_prefix("os_error=")
                        .is_some_and(|code| code.parse::<i32>().is_ok())
                })
        }),
        "{lines:?}"
    );
}
