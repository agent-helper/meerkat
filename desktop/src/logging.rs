//! Process-wide logging. Initialize once, after acquiring the single-instance lock.
use flexi_logger::{
    Cleanup, Criterion, FileSpec, FlexiLoggerError, Logger, LoggerHandle, Naming, WriteMode,
};
use std::path::{Path, PathBuf};

// tungstenite traces raw frames, including credentials. Suppress transport
// records even if RUST_LOG requests trace for an individual submodule.
struct TransportPrivacy;
impl flexi_logger::filter::LogLineFilter for TransportPrivacy {
    fn write(
        &self,
        now: &mut flexi_logger::DeferredNow,
        record: &log::Record<'_>,
        writer: &dyn flexi_logger::filter::LogLineWriter,
    ) -> std::io::Result<()> {
        if !["tungstenite", "tokio_tungstenite"]
            .iter()
            .any(|prefix| record.target().starts_with(prefix))
        {
            writer.write(now, record)?;
        }
        Ok(())
    }
}

/// Debug builds log to stderr; release builds log beneath the config directory.
/// Keep the returned handle alive for the lifetime of the application.
pub fn init(config_directory: &Path) -> Result<LoggerHandle, FlexiLoggerError> {
    init_with_mode(config_directory, cfg!(debug_assertions))
}

/// Where this build writes log files; `None` when it logs to the console.
pub fn directory(config_directory: &Path) -> Option<PathBuf> {
    directory_for(config_directory, cfg!(debug_assertions))
}

fn directory_for(config_directory: &Path, console: bool) -> Option<PathBuf> {
    (!console).then(|| config_directory.join("logs"))
}

fn init_with_mode(
    config_directory: &Path,
    console: bool,
) -> Result<LoggerHandle, FlexiLoggerError> {
    // The desktop and the Meerkat crates it links (`meerkat_client`, ...); the Host and the
    // Agent SDKs log in the Host's own process.
    let default_filter = if console {
        "warn,meerkat=debug"
    } else {
        "warn,meerkat=info"
    };
    let logger = Logger::try_with_env_or_str(default_filter)?
        .filter(Box::new(TransportPrivacy))
        .format(flexi_logger::detailed_format)
        // Direct writes and synchronous cleanup need no timer or worker thread.
        .write_mode(WriteMode::Direct);
    let logger = match directory_for(config_directory, console) {
        None => logger.log_to_stderr(),
        Some(directory) => logger
            .log_to_file(FileSpec::default().directory(directory).basename("meerkat"))
            .append()
            .rotate(
                Criterion::Size(5 * 1024 * 1024),
                Naming::Numbers,
                Cleanup::KeepLogFiles(3),
            )
            .cleanup_in_background_thread(false),
    };
    let handle = logger.start()?;
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // Capture even when launched without RUST_BACKTRACE (including packaged apps).
        // Do this only on panic, never on the render/event hot path.
        let backtrace = std::backtrace::Backtrace::force_capture();
        let thread = std::thread::current();
        log::error!(target: "meerkat::panic",
            "{info}\nthread={:?} name={:?} version={}\nbacktrace:\n{backtrace}",
            thread.id(), thread.name(), env!("CARGO_PKG_VERSION"));
        log::logger().flush();
        if console {
            previous_hook(info);
        }
    }));
    Ok(handle)
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::{Command, Output};

    fn child(directory: &Path, mode: &str, filter: Option<&str>) -> Output {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "logging::tests::logging_child", "--nocapture"])
            .env("MEERKAT_TEST_LOG_DIR", directory)
            .env("MEERKAT_TEST_LOG_MODE", mode)
            .env_remove("RUST_LOG")
            .env_remove("RUST_BACKTRACE")
            .env_remove("RUST_LIB_BACKTRACE");
        if let Some(filter) = filter {
            command.env("RUST_LOG", filter);
        }
        command.output().unwrap()
    }

    fn logs(directory: &Path) -> String {
        std::fs::read_dir(directory.join("logs"))
            .unwrap()
            .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn logging_child() {
        let Some(directory) = std::env::var_os("MEERKAT_TEST_LOG_DIR") else {
            return;
        };
        let mode = std::env::var("MEERKAT_TEST_LOG_MODE").unwrap();
        let _handle = if mode == "native" {
            super::init(Path::new(&directory))
        } else {
            super::init_with_mode(Path::new(&directory), mode == "console")
        }
        .unwrap();
        log::trace!(target: "tungstenite::protocol", "secret-relay-token");
        log::trace!(target: "tokio_tungstenite", "secret-relay-frame");
        log::debug!("debug-marker");
        log::info!("info-marker");
        log::debug!(target: "wgpu_core", "vendor-debug-only");
        log::info!(target: "gpui", "vendor-info-only");
        log::debug!(target: "meerkat_client", "client-debug-marker");
        log::warn!(target: "dependency", "dependency-marker");
        if mode == "panic" {
            panic!("panic-marker");
        }
        if mode == "rotate" {
            let payload = "x".repeat(200_000);
            for index in 0..135 {
                log::info!("rotation-{index} {payload}");
            }
            log::info!("last-marker");
        }
    }

    #[test]
    fn build_profile_selects_output_destination() {
        let directory = tempfile::tempdir().unwrap();
        let output = child(directory.path(), "native", None);
        assert!(output.status.success(), "{output:?}");
        if cfg!(debug_assertions) {
            assert!(String::from_utf8_lossy(&output.stderr).contains("debug-marker"));
            assert!(!directory.path().join("logs").exists());
        } else {
            assert!(logs(directory.path()).contains("info-marker"));
            assert!(!String::from_utf8_lossy(&output.stderr).contains("info-marker"));
        }
    }

    #[test]
    fn advertised_directory_is_where_file_logs_are_written() {
        let directory = tempfile::tempdir().unwrap();
        assert_eq!(super::directory_for(directory.path(), true), None);
        let output = child(directory.path(), "file", None);
        assert!(output.status.success(), "{output:?}");
        let logs = super::directory_for(directory.path(), false).unwrap();
        assert!(std::fs::read_dir(logs).unwrap().next().is_some());
        assert_eq!(
            super::directory(directory.path()),
            super::directory_for(directory.path(), cfg!(debug_assertions))
        );
    }

    #[test]
    fn debug_goes_to_console_without_creating_files() {
        let directory = tempfile::tempdir().unwrap();
        let output = child(directory.path(), "console", None);
        assert!(output.status.success(), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("debug-marker"), "{stderr}");
        assert!(stderr.contains("info-marker"));
        assert!(stderr.contains("client-debug-marker"));
        assert!(stderr.contains("dependency-marker"));
        assert!(!stderr.contains("vendor-debug-only"));
        assert!(!stderr.contains("vendor-info-only"));
        assert!(!directory.path().join("logs").exists());
    }

    #[test]
    fn release_writes_files_and_appends_across_restarts() {
        let directory = tempfile::tempdir().unwrap();
        for _ in 0..2 {
            let output = child(directory.path(), "file", None);
            assert!(output.status.success(), "{output:?}");
            assert!(!String::from_utf8_lossy(&output.stderr).contains("info-marker"));
        }
        let contents = logs(directory.path());
        assert_eq!(contents.matches("info-marker").count(), 2);
        assert!(!contents.contains("debug-marker"));
        assert!(!contents.contains("vendor-info-only"));
        assert!(contents.contains("dependency-marker"));
        assert!(contents.contains("INFO"));
    }

    #[test]
    fn rust_log_filters_modules_and_overrides_default_level() {
        let directory = tempfile::tempdir().unwrap();
        let output = child(directory.path(), "file", Some("off,meerkat::logging=debug"));
        assert!(output.status.success(), "{output:?}");
        let contents = logs(directory.path());
        assert!(contents.contains("debug-marker"));
        assert!(!contents.contains("dependency-marker"));
    }

    #[test]
    fn panic_is_written_before_process_exits() {
        let directory = tempfile::tempdir().unwrap();
        assert!(!child(directory.path(), "panic", None).status.success());
        let contents = logs(directory.path());
        assert!(contents.contains("panic-marker"));
        assert!(contents.contains("backtrace:"), "{contents}");
        assert!(contents.contains("logging_child"), "{contents}");
        assert!(!contents.contains("disabled backtrace"), "{contents}");
        assert!(contents.contains("ERROR"));
    }

    #[test]
    fn file_logs_rotate_and_remove_old_files() {
        let directory = tempfile::tempdir().unwrap();
        let output = child(directory.path(), "rotate", None);
        assert!(output.status.success(), "{output:?}");
        let count = std::fs::read_dir(directory.path().join("logs"))
            .unwrap()
            .count();
        assert_eq!(count, 4, "one active file and three backups");
        let contents = logs(directory.path());
        assert!(contents.contains("last-marker"));
        assert!(!contents.contains("rotation-0 "));
    }

    #[test]
    fn transport_secrets_are_suppressed_even_with_trace_logging() {
        let directory = tempfile::tempdir().unwrap();
        let output = child(directory.path(), "file", Some("trace"));
        assert!(output.status.success());
        let contents = logs(directory.path());
        assert!(contents.contains("debug-marker"));
        assert!(!contents.contains("secret-relay-"));
    }

    #[test]
    fn unwritable_log_directory_fails_explicitly() {
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(!child(file.path(), "file", None).status.success());
    }
}
