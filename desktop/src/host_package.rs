//! Obtaining the independent Host executable delivered with desktop, into a staging
//! directory the service manager installs from later. Development file acquisition shares
//! the same staging and probe validation.
//!
//! This is the trust boundary. A file the user chose is [`Verification::Signed`] only
//! when its SHA-256 appears in a release manifest signed by a trusted key; any other file,
//! including one whose lookup failed offline, is [`Verification::Unverified`] and is never
//! executed ([`probe`]) before the user confirms it.

use meerkat_protocol::view::ProtocolRevision;
use meerkat_release::{AssetRole, CURRENT_TARGET, ReleaseSource, find_by_sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The HTTP layer only bounds single reads, so a lookup has its own limit.
pub const CHECK_DEADLINE: Duration = Duration::from_secs(120);
/// How long `version --json` may run.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

const HOST_NAME: &str = "meerkat-host";
const HOOK_NAME: &str = "meerkat-hook.exe";
/// The largest file taken from the user; a Host program is a few tens of MiB.
pub const MAX_CHOSEN_FILE: u64 = 512 * 1024 * 1024;
const PROBE_OUTPUT_LIMIT: u64 = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verification {
    /// Delivered inside the desktop installation, trusted through that installation.
    Bundled,
    /// A release manifest signed by a trusted key lists this file; what it says is kept to
    /// compare with what the program reports.
    Signed {
        tag: String,
        version: String,
        protocol_revision: u32,
    },
    Unverified,
}

/// A Host executable in its staging directory, named as the service manager expects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedFile {
    pub dir: PathBuf,
    pub executable: PathBuf,
    /// The Windows Hook companion, beside the executable.
    pub hook: Option<PathBuf>,
    pub sha256: String,
    pub verification: Verification,
}

/// A staged Host that ran and reported a version for this protocol revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostPackage {
    pub staged: StagedFile,
    pub version: String,
    pub protocol_revision: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PackageError {
    #[error("timed out")]
    Timeout,
    #[error("{0}")]
    Io(String),
    #[error("{0}")]
    Rejected(String),
    #[error("the Host file does not match the signed release")]
    Mismatch,
    #[error("the Host program could not be run: {0}")]
    Probe(String),
    #[error("the Host speaks protocol revision {found}, this desktop needs {expected}")]
    Revision { found: u32, expected: u32 },
}

impl From<std::io::Error> for PackageError {
    fn from(error: std::io::Error) -> Self {
        PackageError::Io(error.to_string())
    }
}

/// What the user asked to get. The Host page builds these.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Acquire {
    /// The Host delivered with this desktop; its path is resolved by the worker.
    Bundled,
    File(PathBuf),
    /// The user confirmed running an unverified staged file.
    ConfirmUnverified(StagedFile),
    /// The user declined a staged file, or a package that will not be used: its staging
    /// directory goes.
    Discard(StagedFile),
}

/// Why a bundled Host check has no answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckFailure {
    /// The check failed, in its own words.
    Other(String),
}

impl From<PackageError> for CheckFailure {
    fn from(error: PackageError) -> Self {
        CheckFailure::Other(error.to_string())
    }
}

/// How a release check or acquisition ended, from the Host worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReleaseEvent {
    /// A locally bundled update, staged without contacting a release server.
    BundleChecked(Result<Option<HostPackage>, CheckFailure>),
    NeedsConfirmation(StagedFile),
    Ready(HostPackage),
    Failed(String),
    /// A staging directory was removed on request.
    Discarded,
}

/// Compare the bundle with the installed service. Equal versions may be different
/// builds, but an older bundle never replaces a newer installed Host.
pub(crate) fn bundle_update_needed(
    installed: Option<&str>,
    offered: &str,
    identical: bool,
) -> Result<bool, PackageError> {
    use meerkat_release::HostVersion;
    let offered = HostVersion::parse(offered)
        .ok_or_else(|| PackageError::Rejected("invalid bundled Host version".into()))?;
    let installed = installed
        .map(|v| {
            HostVersion::parse(v).ok_or_else(|| {
                PackageError::Rejected(
                    "cannot compare the installed Host version; it was left unchanged".into(),
                )
            })
        })
        .transpose()?;
    Ok(installed.is_none_or(|v| offered >= v) && !identical)
}

/// Stage the trusted bundled executable and, on Windows, its mandatory hook.
/// No network lookup and no unverified-file confirmation is involved.
pub(crate) async fn bundled_package(
    source: &Path,
    root: &Path,
    require_hook: bool,
) -> Result<HostPackage, PackageError> {
    let (source, root) = (source.to_owned(), root.to_owned());
    blocking(move || {
        let dir = fresh_dir(&root)?;
        let result = (|| {
            let (executable, sha256) = copy_in(&source, &dir)?;
            let hook = if require_hook {
                let path = dir.join(HOOK_NAME);
                std::fs::copy(
                    source
                        .parent()
                        .ok_or_else(|| PackageError::Io("missing bundle directory".into()))?
                        .join(HOOK_NAME),
                    &path,
                )?;
                Some(path)
            } else {
                None
            };
            let staged = StagedFile {
                dir: dir.clone(),
                executable,
                hook,
                sha256,
                verification: Verification::Bundled,
            };
            for path in std::iter::once(&staged.executable).chain(&staged.hook) {
                clear_quarantine(path)?;
            }
            probe(staged, PROBE_TIMEOUT)
        })();
        if result.is_err() {
            let _ = std::fs::remove_dir_all(&dir);
        }
        result
    })
    .await
    .map_err(|error| {
        PackageError::Io(format!(
            "Cannot use the Host included with Meerkat; reinstall Meerkat. {error}"
        ))
    })
}

/// Compare a staged bundle to the service's installed files (including its companion).
pub(crate) fn bundle_matches(
    package: &HostPackage,
    installed: &Path,
) -> Result<bool, PackageError> {
    if !installed.is_file() {
        return Ok(false);
    }
    if sha256_of_file(installed)? != package.staged.sha256 {
        return Ok(false);
    }
    if let Some(hook) = &package.staged.hook {
        let Some(parent) = installed.parent() else {
            return Ok(false);
        };
        let other = parent.join(HOOK_NAME);
        if !other.is_file() || sha256_of_file(&other)? != sha256_of_file(hook)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// A new empty directory under `root`, after removing what earlier acquisitions left there.
fn fresh_dir(root: &Path) -> Result<PathBuf, PackageError> {
    match std::fs::remove_dir_all(root) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    std::fs::create_dir_all(root)?;
    Ok(tempfile::Builder::new()
        .prefix("host-")
        .tempdir_in(root)?
        .keep())
}

#[cfg(unix)]
fn make_executable(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn make_executable(_: &Path) -> std::io::Result<()> {
    Ok(())
}

pub(crate) fn sha256_of_file(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut context = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        context.update(&buffer[..n]);
    }
    Ok(meerkat_release::manifest::hex(context.finish().as_ref()))
}

/// Copies the user's file into a fresh staging directory and decides whether a signed
/// manifest lists it. Offline, no trusted key, no release that verifies, or a file no
/// manifest knows is [`Verification::Unverified`] and never an error: the user may still
/// confirm it.
pub async fn stage_file(
    path: &Path,
    source: &dyn ReleaseSource,
    keys: &[[u8; 32]],
    staging_root: &Path,
) -> Result<StagedFile, PackageError> {
    // File work stays off the worker's single thread, which also serves every Host client.
    let (path, root) = (path.to_path_buf(), staging_root.to_path_buf());
    let (dir, executable, sha256) = blocking(move || {
        let metadata = std::fs::metadata(&path)?;
        if !metadata.is_file() {
            return Err(PackageError::Rejected("not a regular file".into()));
        }
        if metadata.len() > MAX_CHOSEN_FILE {
            return Err(PackageError::Rejected("the file is too large".into()));
        }
        let dir = fresh_dir(&root)?;
        match copy_in(&path, &dir) {
            Ok((executable, sha256)) => Ok((dir, executable, sha256)),
            Err(error) => {
                let _ = std::fs::remove_dir_all(&dir);
                Err(error)
            }
        }
    })
    .await?;
    let verification =
        match tokio::time::timeout(CHECK_DEADLINE, find_by_sha256(source, keys, &sha256)).await {
            Ok(Ok(Some((tag, manifest)))) => {
                let listed = manifest.assets.iter().any(|asset| {
                    asset.sha256 == sha256
                        && asset.role == AssetRole::Host
                        && Some(asset.target.as_str()) == CURRENT_TARGET
                });
                if listed {
                    Verification::Signed {
                        tag,
                        version: manifest.version,
                        protocol_revision: manifest.protocol_revision,
                    }
                } else {
                    Verification::Unverified
                }
            }
            _ => Verification::Unverified,
        };
    Ok(StagedFile {
        dir,
        executable,
        hook: None,
        sha256,
        verification,
    })
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, PackageError> + Send + 'static,
) -> Result<T, PackageError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| PackageError::Io(error.to_string()))?
}

/// A staged file the request names must be what this worker staged: inside a direct
/// subdirectory of the staging root and with the hash it was staged with.
pub(crate) fn check_staged(staged: &StagedFile, staging_root: &Path) -> Result<(), PackageError> {
    check_inside(staged, staging_root)?;
    if sha256_of_file(&staged.executable)? != staged.sha256 {
        return Err(PackageError::Rejected(
            "the staged file changed after it was staged".into(),
        ));
    }
    Ok(())
}

/// The staged file lives in a direct subdirectory of the staging root.
fn check_inside(staged: &StagedFile, staging_root: &Path) -> Result<(), PackageError> {
    let inside = staged.dir.parent() == Some(staging_root)
        && staged.executable.starts_with(&staged.dir)
        && staged.hook.iter().all(|hook| hook.starts_with(&staged.dir));
    if inside {
        Ok(())
    } else {
        Err(PackageError::Rejected(
            "the file is not in the staging directory".into(),
        ))
    }
}

/// Removes a staged file's directory: only a direct subdirectory of the staging root, and
/// only what this worker could have staged there. Already gone is fine.
pub(crate) fn discard(staged: &StagedFile, staging_root: &Path) -> Result<(), PackageError> {
    check_inside(staged, staging_root)?;
    match std::fs::remove_dir_all(&staged.dir) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn copy_in(path: &Path, dir: &Path) -> Result<(PathBuf, String), PackageError> {
    let name = if CURRENT_TARGET.is_some_and(|target| target.contains("windows")) {
        format!("{HOST_NAME}.exe")
    } else {
        HOST_NAME.to_string()
    };
    let executable = dir.join(name);
    std::fs::copy(path, &executable)?;
    make_executable(&executable)?;
    let sha256 = sha256_of_file(&executable)?;
    Ok((executable, sha256))
}

#[derive(serde::Deserialize)]
struct VersionReport {
    version: String,
    protocol_revision: u32,
}

/// Runs `<executable> version --json` (killed after `timeout`) and checks the protocol
/// revision. Call it only for a signed file or one the user confirmed.
pub fn probe(staged: StagedFile, timeout: Duration) -> Result<HostPackage, PackageError> {
    let mut child = Command::new(&staged.executable)
        .args(["version", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| PackageError::Probe(error.to_string()))?;
    let stdout = child.stdout.take();
    let (sender, output) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(stdout) = stdout {
            let _ = stdout.take(PROBE_OUTPUT_LIMIT).read_to_end(&mut bytes);
        }
        let _ = sender.send(bytes);
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(PackageError::Timeout);
            }
            Err(error) => return Err(PackageError::Probe(error.to_string())),
        }
    };
    if !status.success() {
        return Err(PackageError::Probe(format!("exited with {status}")));
    }
    let bytes = output
        .recv_timeout(Duration::from_secs(1))
        .map_err(|_| PackageError::Probe("no output".into()))?;
    let report: VersionReport = serde_json::from_slice(&bytes)
        .map_err(|error| PackageError::Probe(format!("unreadable version report: {error}")))?;
    let expected = ProtocolRevision::CURRENT.0;
    if report.protocol_revision != expected {
        return Err(PackageError::Revision {
            found: report.protocol_revision,
            expected,
        });
    }
    if let Verification::Signed {
        version,
        protocol_revision,
        ..
    } = &staged.verification
        && (*version != report.version || *protocol_revision != report.protocol_revision)
    {
        return Err(PackageError::Mismatch);
    }
    Ok(HostPackage {
        version: report.version,
        protocol_revision: report.protocol_revision,
        staged,
    })
}

/// Removes macOS's download quarantine mark; other platforms have none.
#[cfg(target_os = "macos")]
pub fn clear_quarantine(path: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    // SAFETY: both strings are NUL-terminated and outlive the call.
    let result = unsafe { libc::removexattr(path.as_ptr(), c"com.apple.quarantine".as_ptr(), 0) };
    if result == 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ENOATTR) {
        Ok(())
    } else {
        Err(error)
    }
}

#[cfg(not(target_os = "macos"))]
pub fn clear_quarantine(_: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Runs one acquisition to its outcome. A file is probed only when signed or confirmed;
/// anything else waits for the user.
pub async fn acquire(
    request: Acquire,
    source: &dyn ReleaseSource,
    keys: &[[u8; 32]],
    staging_root: &Path,
) -> ReleaseEvent {
    if let Acquire::Discard(staged) = &request {
        let (staged, root) = (staged.clone(), staging_root.to_path_buf());
        return match blocking(move || discard(&staged, &root)).await {
            Ok(()) => ReleaseEvent::Discarded,
            Err(error) => ReleaseEvent::Failed(error.to_string()),
        };
    }
    let user_confirmed = matches!(request, Acquire::ConfirmUnverified(_));
    let staged = match request {
        Acquire::Bundled => {
            return ReleaseEvent::Failed("The bundled Host path is unavailable".into());
        }
        Acquire::File(path) => stage_file(&path, source, keys, staging_root).await,
        Acquire::ConfirmUnverified(staged) => Ok(staged),
        Acquire::Discard(_) => unreachable!("handled above"),
    };
    let staged = match staged {
        Ok(staged) => staged,
        Err(error) => return ReleaseEvent::Failed(error.to_string()),
    };
    // The user's confirmation is the only way an unverified file gets run.
    if staged.verification == Verification::Unverified && !user_confirmed {
        return ReleaseEvent::NeedsConfirmation(staged);
    }
    let dir = staged.dir.clone();
    let root = staging_root.to_path_buf();
    let probed = blocking(move || {
        if user_confirmed {
            // Nothing outside staging is run or removed on the strength of a request.
            check_staged(&staged, &root)?;
        }
        // Signed or confirmed: only now is the download quarantine mark removed, so the
        // program can run at all.
        for path in std::iter::once(&staged.executable).chain(&staged.hook) {
            if let Err(error) = clear_quarantine(path) {
                log::warn!(
                    "Cannot clear the quarantine mark of {}: {error}",
                    path.display()
                );
            }
        }
        probe(staged, PROBE_TIMEOUT)
    })
    .await;
    match probed {
        Ok(package) => ReleaseEvent::Ready(package),
        Err(error) => {
            if !matches!(error, PackageError::Rejected(_)) {
                let _ = std::fs::remove_dir_all(&dir);
            }
            ReleaseEvent::Failed(error.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_release::FetchError;
    use meerkat_release::github::{BoxFuture, GithubAsset, GithubRelease};
    use meerkat_release::manifest::sha256_hex;
    use meerkat_release::signature::{generate_keypair, sign};
    use meerkat_release::{HostManifest, MANIFEST_NAME, ManifestAsset, SIGNATURE_NAME};
    use std::collections::HashMap;

    const TARGET: &str = match CURRENT_TARGET {
        Some(target) => target,
        None => "x86_64-unknown-linux-gnu",
    };
    const WINDOWS: &str = "x86_64-pc-windows-msvc";

    /// Release data served from memory for offline manifest lookup tests.
    #[derive(Default)]
    struct Fake {
        releases: Option<Vec<GithubRelease>>,
        files: HashMap<String, Vec<u8>>,
    }

    impl ReleaseSource for Fake {
        fn list(&self) -> BoxFuture<'_, Result<Vec<GithubRelease>, FetchError>> {
            Box::pin(async move {
                self.releases
                    .clone()
                    .ok_or(FetchError::Io("offline".into()))
            })
        }
        fn get<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Vec<u8>, FetchError>> {
            Box::pin(async move { self.files.get(url).cloned().ok_or(FetchError::Status(404)) })
        }
        fn download<'a>(
            &'a self,
            _: &'a str,
            _: &'a Path,
            _: u64,
        ) -> BoxFuture<'a, Result<String, FetchError>> {
            Box::pin(async { Err(FetchError::Io("unused".into())) })
        }
    }

    fn url(tag: &str, name: &str) -> String {
        format!("https://example.test/{tag}/{name}")
    }

    fn asset(version: &str, target: &str, role: AssetRole, bytes: &[u8]) -> ManifestAsset {
        let name = match (role, target.contains("windows")) {
            (AssetRole::Host, true) => format!("meerkat-host-{version}-{target}.exe"),
            (AssetRole::Host, false) => format!("meerkat-host-{version}-{target}"),
            (AssetRole::Hook, _) => format!("meerkat-hook-{version}-{target}.exe"),
        };
        ManifestAsset {
            target: target.into(),
            role,
            name,
            size: bytes.len() as u64,
            sha256: sha256_hex(bytes),
        }
    }

    fn manifest(version: &str, assets: Vec<ManifestAsset>) -> HostManifest {
        HostManifest {
            version: version.into(),
            build_id: None,
            protocol_revision: ProtocolRevision::CURRENT.0,
            assets,
        }
    }

    /// Adds a signed release carrying `manifest` and `contents` (asset name to bytes).
    fn publish(
        fake: &mut Fake,
        pkcs8: &[u8],
        tag: &str,
        manifest: &HostManifest,
        contents: &[(&ManifestAsset, &[u8])],
    ) {
        let bytes = serde_json::to_vec(manifest).unwrap();
        fake.files.insert(url(tag, MANIFEST_NAME), bytes.clone());
        fake.files
            .insert(url(tag, SIGNATURE_NAME), sign(pkcs8, &bytes).unwrap());
        let mut names: Vec<String> = vec![MANIFEST_NAME.into(), SIGNATURE_NAME.into()];
        for (asset, content) in contents {
            fake.files.insert(url(tag, &asset.name), content.to_vec());
            names.push(asset.name.clone());
        }
        fake.releases
            .get_or_insert_with(Vec::new)
            .push(GithubRelease {
                tag_name: tag.into(),
                draft: false,
                prerelease: false,
                assets: names
                    .into_iter()
                    .map(|name| GithubAsset {
                        browser_download_url: url(tag, &name),
                        name,
                        size: 1,
                    })
                    .collect(),
            });
    }

    #[cfg(unix)]
    fn only_empty(root: &Path) -> bool {
        !root.exists() || std::fs::read_dir(root).unwrap().next().is_none()
    }

    fn write_file(dir: &Path, name: &str, content: &[u8]) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, content).unwrap();
        path
    }

    #[tokio::test]
    async fn file_matching_a_signed_manifest_is_signed() {
        let (pkcs8, key) = generate_keypair().unwrap();
        let mut fake = Fake::default();
        let host = asset("0.2.0", TARGET, AssetRole::Host, b"host-bytes");
        let m = manifest("0.2.0", vec![host.clone()]);
        publish(
            &mut fake,
            &pkcs8,
            "host-v0.2.0",
            &m,
            &[(&host, b"host-bytes")],
        );
        let root = tempfile::tempdir().unwrap();
        let chosen = write_file(root.path(), "whatever-name", b"host-bytes");
        let staged = stage_file(&chosen, &fake, &[key], &root.path().join("downloads"))
            .await
            .unwrap();
        assert!(matches!(
            staged.verification,
            Verification::Signed { ref tag, ref version, .. }
                if tag == "host-v0.2.0" && version == "0.2.0"
        ));
        assert_eq!(staged.sha256, host.sha256);
        assert!(staged.executable.starts_with(&staged.dir));
        assert!(chosen.exists(), "the user's file is copied, not moved");
        // The same bytes under an untrusted key are not signed.
        let untrusted = stage_file(&chosen, &fake, &[], &root.path().join("downloads"))
            .await
            .unwrap();
        assert_eq!(untrusted.verification, Verification::Unverified);
    }

    #[tokio::test]
    async fn file_unknown_or_offline_is_unverified() {
        let (pkcs8, key) = generate_keypair().unwrap();
        let root = tempfile::tempdir().unwrap();
        let chosen = write_file(root.path(), "host", b"mystery");
        let staging = root.path().join("downloads");

        // Offline: the lookup fails, the file is still offered for confirmation.
        let offline = Fake::default();
        let staged = stage_file(&chosen, &offline, &[key], &staging)
            .await
            .unwrap();
        assert_eq!(staged.verification, Verification::Unverified);

        // Online, but no signed manifest lists it.
        let mut fake = Fake::default();
        let host = asset("0.2.0", TARGET, AssetRole::Host, b"host-bytes");
        let m = manifest("0.2.0", vec![host.clone()]);
        publish(
            &mut fake,
            &pkcs8,
            "host-v0.2.0",
            &m,
            &[(&host, b"host-bytes")],
        );
        let staged = stage_file(&chosen, &fake, &[key], &staging).await.unwrap();
        assert_eq!(staged.verification, Verification::Unverified);
    }

    #[tokio::test]
    async fn a_signed_file_for_another_target_is_not_signed_for_this_one() {
        let (pkcs8, key) = generate_keypair().unwrap();
        let other = if TARGET == WINDOWS {
            "x86_64-unknown-linux-gnu"
        } else {
            WINDOWS
        };
        let mut fake = Fake::default();
        let host = asset("0.2.0", other, AssetRole::Host, b"other-bytes");
        let m = manifest("0.2.0", vec![host.clone()]);
        publish(
            &mut fake,
            &pkcs8,
            "host-v0.2.0",
            &m,
            &[(&host, b"other-bytes")],
        );
        let root = tempfile::tempdir().unwrap();
        let chosen = write_file(root.path(), "host", b"other-bytes");
        let staged = stage_file(&chosen, &fake, &[key], &root.path().join("downloads"))
            .await
            .unwrap();
        assert_eq!(staged.verification, Verification::Unverified);
    }

    #[cfg(unix)]
    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = write_file(dir, name, format!("#!/bin/sh\n{body}\n").as_bytes());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn staged_at(executable: PathBuf, verification: Verification) -> StagedFile {
        StagedFile {
            dir: executable.parent().unwrap().to_path_buf(),
            executable,
            hook: None,
            sha256: "0".repeat(64),
            verification,
        }
    }

    #[cfg(unix)]
    fn version_script(dir: &Path, name: &str, version: &str, revision: u32) -> PathBuf {
        script(
            dir,
            name,
            &format!(
                "echo '{{\"version\":\"{version}\",\"build_id\":null,\"protocol_revision\":{revision}}}'"
            ),
        )
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn bundled_host_is_staged_offline_with_its_companion() {
        let root = tempfile::tempdir().unwrap();
        let source = version_script(
            root.path(),
            "bundle-host",
            "1.2.3",
            ProtocolRevision::CURRENT.0,
        );
        std::fs::write(root.path().join(HOOK_NAME), b"hook").unwrap();
        let package = bundled_package(&source, &root.path().join("downloads"), true)
            .await
            .unwrap();
        assert_eq!(package.version, "1.2.3");
        assert_eq!(package.staged.verification, Verification::Bundled);
        assert_ne!(package.staged.executable, source);
        assert_eq!(
            std::fs::read(package.staged.hook.unwrap()).unwrap(),
            b"hook"
        );
        assert!(source.exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn missing_bundled_hook_fails_without_leaving_staging() {
        let root = tempfile::tempdir().unwrap();
        let source = version_script(
            root.path(),
            "bundle-host",
            "1.2.3",
            ProtocolRevision::CURRENT.0,
        );
        let staging = root.path().join("downloads");
        assert!(bundled_package(&source, &staging, true).await.is_err());
        assert_eq!(std::fs::read_dir(staging).unwrap().count(), 0);
    }

    #[test]
    fn bundle_updates_changed_builds_but_never_downgrades() {
        assert!(bundle_update_needed(Some("1.0.0"), "1.1.0", false).unwrap());
        assert!(bundle_update_needed(Some("1.0.0"), "1.0.0", false).unwrap());
        assert!(!bundle_update_needed(Some("1.0.0"), "1.0.0", true).unwrap());
        assert!(!bundle_update_needed(Some("2.0.0"), "1.0.0", false).unwrap());
        assert!(bundle_update_needed(None, "1.0.0", false).unwrap());
        assert!(bundle_update_needed(Some("unknown"), "1.0.0", false).is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unverified_file_is_not_run_before_confirmation() {
        let root = tempfile::tempdir().unwrap();
        let revision = ProtocolRevision::CURRENT.0;
        let source = script(
            root.path(),
            "chosen",
            &format!(
                "touch \"$0.ran\"\necho '{{\"version\":\"0.2.0\",\"protocol_revision\":{revision}}}'"
            ),
        );
        let staging = root.path().join("downloads");
        let offline = Fake::default();
        let event = acquire(Acquire::File(source.clone()), &offline, &[], &staging).await;
        let ReleaseEvent::NeedsConfirmation(staged) = event else {
            panic!("expected confirmation, got {event:?}");
        };
        assert_eq!(staged.verification, Verification::Unverified);
        let marker = |p: &Path| PathBuf::from(format!("{}.ran", p.display()));
        assert!(
            !marker(&staged.executable).exists(),
            "ran before confirmation"
        );
        assert!(!marker(&source).exists());

        let event = acquire(
            Acquire::ConfirmUnverified(staged.clone()),
            &offline,
            &[],
            &staging,
        )
        .await;
        let ReleaseEvent::Ready(package) = event else {
            panic!("expected ready, got {event:?}");
        };
        assert_eq!(package.version, "0.2.0");
        assert!(marker(&staged.executable).exists());
    }

    #[cfg(unix)]
    #[test]
    fn probe_times_out_on_a_program_that_does_not_exit() {
        let dir = tempfile::tempdir().unwrap();
        let path = script(dir.path(), "slow", "exec sleep 60");
        let started = Instant::now();
        let error = probe(
            staged_at(path, Verification::Unverified),
            Duration::from_millis(300),
        )
        .unwrap_err();
        assert_eq!(error, PackageError::Timeout);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[cfg(unix)]
    #[test]
    fn probe_refuses_another_revision() {
        let dir = tempfile::tempdir().unwrap();
        let expected = ProtocolRevision::CURRENT.0;
        let path = version_script(dir.path(), "old", "0.1.0", expected + 1);
        let error = probe(staged_at(path, Verification::Unverified), PROBE_TIMEOUT).unwrap_err();
        assert_eq!(
            error,
            PackageError::Revision {
                found: expected + 1,
                expected
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn probe_reports_the_version_and_rejects_a_signed_disagreement() {
        let dir = tempfile::tempdir().unwrap();
        let revision = ProtocolRevision::CURRENT.0;
        let path = version_script(dir.path(), "host", "0.2.0", revision);
        let signed = |version: &str| Verification::Signed {
            tag: "host-v0.2.0".into(),
            version: version.into(),
            protocol_revision: revision,
        };
        let package = probe(staged_at(path.clone(), signed("0.2.0")), PROBE_TIMEOUT).unwrap();
        assert_eq!(package.version, "0.2.0");
        assert_eq!(package.protocol_revision, revision);
        // The signed manifest says 0.3.0 but the program claims 0.2.0.
        let error = probe(staged_at(path, signed("0.3.0")), PROBE_TIMEOUT).unwrap_err();
        assert_eq!(error, PackageError::Mismatch);
    }

    #[cfg(unix)]
    #[test]
    fn probe_rejects_failing_and_garbled_programs() {
        let dir = tempfile::tempdir().unwrap();
        let failing = script(dir.path(), "failing", "exit 3");
        let garbled = script(dir.path(), "garbled", "echo not json");
        for path in [failing, garbled] {
            let error =
                probe(staged_at(path, Verification::Unverified), PROBE_TIMEOUT).unwrap_err();
            assert!(matches!(error, PackageError::Probe(_)), "{error:?}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn confirmation_refuses_paths_outside_staging_and_changed_files() {
        let root = tempfile::tempdir().unwrap();
        let revision = ProtocolRevision::CURRENT.0;
        let staging = root.path().join("downloads");
        let offline = Fake::default();
        let outside = version_script(root.path(), "outside", "0.2.0", revision);
        let sha = sha256_of_file(&outside).unwrap();
        let forged = |dir: PathBuf, executable: PathBuf, sha256: String| {
            Acquire::ConfirmUnverified(StagedFile {
                dir,
                executable,
                hook: None,
                sha256,
                verification: Verification::Unverified,
            })
        };
        // A directory that is not a child of the staging root: nothing is run or removed.
        let event = acquire(
            forged(root.path().to_path_buf(), outside.clone(), sha.clone()),
            &offline,
            &[],
            &staging,
        )
        .await;
        assert!(matches!(event, ReleaseEvent::Failed(_)), "{event:?}");
        assert!(outside.exists());
        // An executable outside the named directory.
        std::fs::create_dir_all(staging.join("host-x")).unwrap();
        let event = acquire(
            forged(staging.join("host-x"), outside.clone(), sha),
            &offline,
            &[],
            &staging,
        )
        .await;
        assert!(matches!(event, ReleaseEvent::Failed(_)), "{event:?}");
        assert!(outside.exists() && staging.join("host-x").exists());
        // Staged properly, then changed on disk before the user confirmed.
        let event = acquire(Acquire::File(outside), &offline, &[], &staging).await;
        let ReleaseEvent::NeedsConfirmation(staged) = event else {
            panic!("expected confirmation");
        };
        std::fs::write(&staged.executable, b"#!/bin/sh\ntouch \"$0.ran\"\n").unwrap();
        let ran = PathBuf::from(format!("{}.ran", staged.executable.display()));
        let event = acquire(Acquire::ConfirmUnverified(staged), &offline, &[], &staging).await;
        assert!(matches!(event, ReleaseEvent::Failed(_)), "{event:?}");
        assert!(!ran.exists(), "a changed file was run");
    }

    #[tokio::test]
    async fn discard_removes_only_a_staging_subdirectory() {
        let root = tempfile::tempdir().unwrap();
        let staging = root.path().join("downloads");
        let dir = staging.join("host-1");
        std::fs::create_dir_all(&dir).unwrap();
        let executable = write_file(&dir, "meerkat-host", b"x");
        let staged = staged_at(executable, Verification::Unverified);
        let offline = Fake::default();
        // Outside the staging root, or the root itself: nothing is removed.
        let outside = write_file(root.path(), "meerkat-host", b"x");
        let forged = staged_at(outside.clone(), Verification::Unverified);
        let event = acquire(Acquire::Discard(forged), &offline, &[], &staging).await;
        assert!(matches!(event, ReleaseEvent::Failed(_)), "{event:?}");
        assert!(outside.exists());
        let mut at_root = staged.clone();
        at_root.dir = staging.clone();
        let event = acquire(Acquire::Discard(at_root), &offline, &[], &staging).await;
        assert!(matches!(event, ReleaseEvent::Failed(_)), "{event:?}");
        assert!(dir.exists());
        // The real one goes, and asking again is fine.
        let event = acquire(Acquire::Discard(staged.clone()), &offline, &[], &staging).await;
        assert_eq!(event, ReleaseEvent::Discarded);
        assert!(!dir.exists() && staging.exists());
        let event = acquire(Acquire::Discard(staged), &offline, &[], &staging).await;
        assert_eq!(event, ReleaseEvent::Discarded);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_chosen_directory_fifo_or_oversized_file_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let staging = root.path().join("downloads");
        let offline = Fake::default();
        let error = stage_file(root.path(), &offline, &[], &staging)
            .await
            .unwrap_err();
        assert!(matches!(error, PackageError::Rejected(_)), "{error:?}");
        let fifo = root.path().join("fifo");
        let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let error = stage_file(&fifo, &offline, &[], &staging)
            .await
            .unwrap_err();
        assert!(matches!(error, PackageError::Rejected(_)), "{error:?}");
        // Sparse file just over the limit.
        let big = root.path().join("big");
        let file = std::fs::File::create(&big).unwrap();
        file.set_len(MAX_CHOSEN_FILE + 1).unwrap();
        let error = stage_file(&big, &offline, &[], &staging).await.unwrap_err();
        assert!(matches!(error, PackageError::Rejected(_)), "{error:?}");
        assert!(only_empty(&staging));
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn quarantine_is_cleared_for_a_confirmed_file_before_it_runs() {
        use std::os::unix::ffi::OsStrExt;
        let root = tempfile::tempdir().unwrap();
        let revision = ProtocolRevision::CURRENT.0;
        let staging = root.path().join("downloads");
        let offline = Fake::default();
        let chosen = version_script(root.path(), "chosen", "0.2.0", revision);
        let set = |path: &Path| {
            let c = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
            let v = b"0081;00000000;Test;";
            unsafe {
                libc::setxattr(
                    c.as_ptr(),
                    c"com.apple.quarantine".as_ptr(),
                    v.as_ptr().cast(),
                    v.len(),
                    0,
                    0,
                )
            }
        };
        assert_eq!(set(&chosen), 0);
        let ReleaseEvent::NeedsConfirmation(staged) =
            acquire(Acquire::File(chosen), &offline, &[], &staging).await
        else {
            panic!("expected confirmation");
        };
        let has = |path: &Path| {
            let c = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
            unsafe {
                libc::getxattr(
                    c.as_ptr(),
                    c"com.apple.quarantine".as_ptr(),
                    std::ptr::null_mut(),
                    0,
                    0,
                    0,
                ) >= 0
            }
        };
        assert!(
            has(&staged.executable),
            "the copy keeps the mark until confirmed"
        );
        let executable = staged.executable.clone();
        let event = acquire(Acquire::ConfirmUnverified(staged), &offline, &[], &staging).await;
        assert!(matches!(event, ReleaseEvent::Ready(_)), "{event:?}");
        assert!(!has(&executable));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn clear_quarantine_removes_the_mark_and_tolerates_its_absence() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let path = write_file(dir.path(), "host", b"x");
        clear_quarantine(&path).unwrap(); // nothing to remove
        let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        let value = b"0081;00000000;Test;";
        let set = unsafe {
            libc::setxattr(
                c_path.as_ptr(),
                c"com.apple.quarantine".as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
                0,
            )
        };
        assert_eq!(set, 0, "setting the quarantine mark failed");
        clear_quarantine(&path).unwrap();
        let got = unsafe {
            libc::getxattr(
                c_path.as_ptr(),
                c"com.apple.quarantine".as_ptr(),
                std::ptr::null_mut(),
                0,
                0,
                0,
            )
        };
        assert_eq!(got, -1);
    }
}
