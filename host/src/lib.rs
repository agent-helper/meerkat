//! Meerkat Host's server executable and management CLI (`meerkat-host`).
//!
//! [`serve`] runs one Host instance in the foreground: the OS service runs exactly this, and
//! a developer can too. The management commands ([`commands`]) reach a running Host through
//! the standard client over local IPC and the OS service through the shared service manager;
//! desktop calls the same libraries, never this CLI.

pub mod commands;
#[cfg(windows)]
mod console;
mod logging;
pub mod serve;
#[cfg(unix)]
mod signals;
pub mod update;

/// This program's version as install manifests and service registrations record it: the
/// package version, plus `+<build id>` when the build sets `MEERKAT_HOST_BUILD_ID`.
pub fn version() -> &'static str {
    static VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VERSION.get_or_init(|| match option_env!("MEERKAT_HOST_BUILD_ID") {
        Some(build) if !build.is_empty() => format!("{}+{build}", env!("CARGO_PKG_VERSION")),
        _ => env!("CARGO_PKG_VERSION").to_owned(),
    })
}
