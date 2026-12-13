//! Host network key in the same owner-only directory as the existing business key.
use meerkat_connectivity::SecretKey;
use ring::rand::{SecureRandom, SystemRandom};
use std::path::{Path, PathBuf};

pub(crate) fn network_key_path(config_dir: &Path) -> PathBuf {
    config_dir.join("remote").join("endpoint-key")
}

/// Explicit first provisioning only. Runtime startup uses the non-provisioning form.
pub fn load_network_key(path: &Path) -> Result<SecretKey, String> {
    load_network_key_with_provisioning(path, true)
}

pub fn load_network_key_with_provisioning(
    path: &Path,
    provision: bool,
) -> Result<SecretKey, String> {
    let initialized = path.with_extension("identity-initialized");
    match std::fs::read(path) {
        Ok(bytes) => {
            let bytes: [u8; 32] = bytes
                .try_into()
                .map_err(|_| "invalid stored endpoint identity".to_string())?;
            if !initialized
                .try_exists()
                .map_err(|_| "cannot inspect endpoint identity marker")?
            {
                super::super::identity::write_private(&initialized, b"endpoint-v1\n")
                    .map_err(|_| "cannot save endpoint identity marker")?;
            }
            Ok(SecretKey::from_bytes(&bytes))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if !provision
                || initialized
                    .try_exists()
                    .map_err(|_| "cannot inspect endpoint identity marker")?
            {
                return Err("stored endpoint identity is missing; explicit repair required".into());
            }
            // Mark before generation: interruption must not silently rekey next time.
            super::super::identity::write_private(&initialized, b"endpoint-v1\n")
                .map_err(|_| "cannot save endpoint identity marker")?;
            let mut bytes = [0; 32];
            SystemRandom::new()
                .fill(&mut bytes)
                .map_err(|_| "endpoint identity RNG failed")?;
            super::super::identity::write_private(path, &bytes)
                .map_err(|_| "cannot save endpoint identity")?;
            Ok(SecretKey::from_bytes(&bytes))
        }
        Err(_) => Err("cannot read endpoint identity".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_requires_an_existing_network_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("endpoint-key");
        assert!(load_network_key_with_provisioning(&path, false).is_err());
        assert!(!path.exists());
        let provisioned = load_network_key(&path).unwrap();
        let loaded = load_network_key_with_provisioning(&path, false).unwrap();
        assert_eq!(loaded.public(), provisioned.public());
    }
}
