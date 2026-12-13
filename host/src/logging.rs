//! The Host process's log: started once by `serve`, after it holds the instance lock.
//! Debug builds log to stderr; others to `<config>/logs/host*.log` (beside the desktop's
//! `meerkat*.log` in the default instance), with warnings also on stderr, which the OS
//! service keeps in `host-stderr.log`.

use flexi_logger::{
    Cleanup, Criterion, Duplicate, FileSpec, FlexiLoggerError, Logger, LoggerHandle, Naming,
    WriteMode,
};
use std::path::Path;

/// tungstenite traces raw frames, including credentials: never logged, whatever `RUST_LOG`
/// asks for.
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

/// Keep the handle for the process's lifetime.
pub fn init(config_dir: &Path) -> Result<LoggerHandle, FlexiLoggerError> {
    let console = cfg!(debug_assertions);
    let level = if console { "debug" } else { "info" };
    let filter = format!(
        "warn,meerkat_host={level},meerkat_host_cli={level},meerkat_client={level},\
         meerkat_service_manager={level},claude_code_sdk={level},codex_app_server={level}"
    );
    let logger = Logger::try_with_env_or_str(filter)?
        .filter(Box::new(TransportPrivacy))
        .format(flexi_logger::detailed_format)
        // Direct writes and synchronous cleanup need no timer or worker thread.
        .write_mode(WriteMode::Direct);
    let logger = if console {
        logger.log_to_stderr()
    } else {
        logger
            .log_to_file(
                FileSpec::default()
                    .directory(config_dir.join("logs"))
                    .basename("host"),
            )
            .append()
            .rotate(
                Criterion::Size(5 * 1024 * 1024),
                Naming::Numbers,
                Cleanup::KeepLogFiles(3),
            )
            .cleanup_in_background_thread(false)
            .duplicate_to_stderr(Duplicate::Warn)
    };
    let handle = logger.start()?;
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!(target: "meerkat_host_cli::panic", "{info}");
        log::logger().flush();
        previous(info);
    }));
    Ok(handle)
}
