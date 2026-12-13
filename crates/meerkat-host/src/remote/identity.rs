//! The Host's stable business P-256 identity.
//! QUIC network identity is separate and bound by a signature from this key.

use std::io::Write as _;
use std::path::Path;

pub struct HostIdentity {
    key: rcgen::KeyPair,
}

impl HostIdentity {
    /// Loads the key at `path`, creating it if the file does not exist. An
    /// unreadable or malformed file is an error; it is never overwritten.
    pub fn load_or_create(path: &Path) -> Result<Self, String> {
        let key = match std::fs::read_to_string(path) {
            Ok(pem) => rcgen::KeyPair::from_pem(&pem)
                .map_err(|error| format!("invalid host key {}: {error}", path.display()))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let directory = path.parent().ok_or("missing host identity directory")?;
                // A surviving grant database proves this is not first provisioning.
                // Even an unreadable database must fence identity replacement.
                if directory
                    .join("devices.json")
                    .try_exists()
                    .map_err(|_| "cannot inspect device grants")?
                    || path
                        .with_extension("identity-initialized")
                        .try_exists()
                        .map_err(|_| "cannot inspect host identity marker")?
                {
                    return Err("stored Host identity is missing; explicit repair required".into());
                }
                write_private(&path.with_extension("identity-initialized"), b"host-v1\n")
                    .map_err(|_| "cannot save Host identity marker")?;
                create_key(path)?
            }
            Err(error) => {
                return Err(format!(
                    "couldn't read host key {}: {error}",
                    path.display()
                ));
            }
        };
        let marker = path.with_extension("identity-initialized");
        if !marker
            .try_exists()
            .map_err(|_| "cannot inspect host identity marker")?
        {
            write_private(&marker, b"host-v1\n").map_err(|_| "cannot save Host identity marker")?;
        }
        Ok(Self { key })
    }

    /// Binds the network identity using this same long-lived business key.
    pub fn peer_binding(
        &self,
        host_id: &str,
        endpoint_id: meerkat_connectivity::EndpointId,
        revision: u64,
    ) -> Result<meerkat_connectivity::identity::IdentityBinding, String> {
        if host_id.is_empty() || host_id.len() > 1024 || revision == 0 {
            return Err("invalid identity binding".into());
        }
        let host_public_key = self
            .key
            .public_key_raw()
            .try_into()
            .map_err(|_| "Host key is not P-256")?;
        let data = meerkat_protocol::connectivity::binding_transcript(
            host_id,
            &host_public_key,
            endpoint_id.as_bytes(),
            revision,
        );
        let rng = ring::rand::SystemRandom::new();
        let key = ring::signature::EcdsaKeyPair::from_pkcs8(
            &ring::signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            &self.key.serialize_der(),
            &rng,
        )
        .map_err(|_| "cannot prepare peer signer")?;
        let signature = key
            .sign(&rng, &data)
            .map_err(|_| "cannot sign peer binding")?
            .as_ref()
            .to_vec();
        Ok(meerkat_connectivity::identity::IdentityBinding {
            host_id: host_id.into(),
            host_public_key,
            endpoint_id,
            revision,
            signature,
        })
    }
}

fn create_key(path: &Path) -> Result<rcgen::KeyPair, String> {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)
        .map_err(|error| format!("couldn't generate the host key: {error}"))?;
    write_private(path, key.serialize_pem().as_bytes())
        .map_err(|error| format!("couldn't save host key {}: {error}", path.display()))?;
    Ok(key)
}

/// Atomic write with owner-only permissions; makes the directory 0700 (on Windows: a
/// protected DACL for this user alone).
pub(super) fn write_private(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(windows)]
    meerkat_service_manager::win32::restrict_to_current_user(dir)?;
    write_atomic(path, contents)
}

/// Temp file in the same directory, 0600 (Windows: this user alone) before writing,
/// `sync_all`, rename.
pub(super) fn write_atomic(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        file.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    // The rename keeps the DACL: the file is never readable by others, even inherited.
    #[cfg(windows)]
    meerkat_service_manager::win32::restrict_to_current_user(file.path())?;
    file.write_all(contents)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// The name shown to phones: the computer's friendly name, else its hostname.
// NSHost is the only API that returns the name shown in System Settings.
#[cfg_attr(target_os = "macos", allow(deprecated))]
pub fn computer_name() -> String {
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::NSHost;
        let name = NSHost::currentHost().localizedName().map(|n| n.to_string());
        if let Some(name) = name.filter(|name| !name.trim().is_empty()) {
            return name;
        }
    }
    hostname()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "Meerkat".to_string())
}

#[cfg(unix)]
fn hostname() -> Option<String> {
    let mut buffer = [0u8; 256];
    // SAFETY: the buffer is valid for its full length.
    let result = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) };
    if result != 0 {
        return None;
    }
    let end = buffer.iter().position(|&b| b == 0).unwrap_or(buffer.len());
    Some(String::from_utf8_lossy(&buffer[..end]).into_owned())
}

#[cfg(windows)]
fn hostname() -> Option<String> {
    std::env::var("COMPUTERNAME").ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key_file(dir: &tempfile::TempDir) -> std::path::PathBuf {
        crate::remote::key_path(dir.path())
    }

    #[cfg(unix)]
    #[test]
    fn creates_key_with_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = key_file(&dir);
        HostIdentity::load_or_create(&path).unwrap();
        let file_mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        let dir_mode = std::fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(file_mode, 0o600);
        assert_eq!(dir_mode, 0o700);
    }

    #[cfg(windows)]
    #[test]
    fn creates_key_that_only_this_user_can_open() {
        use meerkat_service_manager::win32::admits_current_user_alone;
        let dir = tempfile::tempdir().unwrap();
        let path = key_file(&dir);
        HostIdentity::load_or_create(&path).unwrap();
        assert!(admits_current_user_alone(&path).unwrap());
        assert!(admits_current_user_alone(path.parent().unwrap()).unwrap());
        // Still readable by its owner.
        HostIdentity::load_or_create(&path).unwrap();
    }

    #[test]
    fn reload_keeps_the_peer_public_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = key_file(&dir);
        let endpoint = meerkat_connectivity::SecretKey::generate().public();
        let first = HostIdentity::load_or_create(&path).unwrap();
        let second = HostIdentity::load_or_create(&path).unwrap();
        let first = first.peer_binding("host", endpoint, 1).unwrap();
        let second = second.peer_binding("host", endpoint, 1).unwrap();
        assert_eq!(first.host_public_key, second.host_public_key);
        meerkat_connectivity::identity::verify_binding(&second, &first.host_public_key).unwrap();
    }

    #[test]
    fn corrupt_key_is_an_error_and_left_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = key_file(&dir);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "not a key").unwrap();
        assert!(HostIdentity::load_or_create(&path).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not a key");
    }

    #[test]
    fn computer_name_is_never_empty() {
        assert!(!computer_name().is_empty());
    }
}
