//! Host release manifest: what a signed `meerkat-host-manifest.json` contains, how the desktop
//! verifies it, and which assets belong to this machine. The only network code is the minimal HTTPS client in `http` and the GitHub discovery in `github`.

pub mod github;
pub mod http;
pub mod manifest;
pub mod select;
pub mod signature;
pub mod tool;
pub mod version;

pub use github::{
    AvailableHost, FetchError, GithubSource, ReleaseSource, discover, find_by_sha256,
};
pub use http::FetchLimits;
pub use manifest::{AssetRole, HostManifest, ManifestAsset};
pub use select::assets_for;
pub use signature::{TRUSTED_KEYS, verify_manifest};
pub use version::HostVersion;

/// GitHub repository that publishes Host releases (tags `host-v<version>`).
pub const RELEASE_REPO: &str = "agent-helper/meerkat";
pub const MANIFEST_NAME: &str = "meerkat-host-manifest.json";
pub const SIGNATURE_NAME: &str = "meerkat-host-manifest.json.sig";
pub const TARGETS: [&str; 3] = [
    "aarch64-apple-darwin",
    "x86_64-unknown-linux-gnu",
    "x86_64-pc-windows-msvc",
];

/// The release target this binary runs on, `None` on unsupported platforms.
pub const CURRENT_TARGET: Option<&str> = if cfg!(all(target_os = "macos", target_arch = "aarch64"))
{
    Some("aarch64-apple-darwin")
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some("x86_64-unknown-linux-gnu")
} else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
    Some("x86_64-pc-windows-msvc")
} else {
    None
};

#[derive(Debug, thiserror::Error)]
pub enum ReleaseError {
    #[error("manifest signature does not verify")]
    BadSignature,
    #[error("no trusted release key is configured")]
    UnknownKey,
    #[error("malformed release data: {0}")]
    Malformed(String),
    #[error("{0}")]
    Io(String),
}
