use meerkat_protocol::view::HostId;
use std::io::Write;
use std::path::Path;

const FILE: &str = "host-id";

/// The persistent Host ID in `config_dir`, created on first run. It names the business
/// host across addresses and restarts; it is not the per-run epoch.
pub(crate) fn load_host_id(config_dir: &Path) -> Result<HostId, String> {
    let path = config_dir.join(FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            return HostId::new(text.trim()).map_err(|e| format!("{}: {e}", path.display()));
        }
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            return Err(format!("Cannot read {}: {error}", path.display()));
        }
        Err(_) => {}
    }
    std::fs::create_dir_all(config_dir)
        .map_err(|e| format!("Cannot create {}: {e}", config_dir.display()))?;
    let id = crate::remote::protocol::random_token(16);
    let mut temp = tempfile::NamedTempFile::new_in(config_dir)
        .map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    temp.write_all(id.as_bytes())
        .and_then(|()| temp.as_file().sync_all())
        .map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    // Two first runs racing: whichever lands first is the Host's ID.
    match temp.persist_noclobber(&path) {
        Ok(_) => HostId::new(id).map_err(|e| e.to_string()),
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
            load_host_id(config_dir)
        }
        Err(error) => Err(format!("Cannot save {}: {}", path.display(), error.error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_id_is_created_once_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let first = load_host_id(dir.path()).unwrap();
        assert_eq!(load_host_id(dir.path()).unwrap(), first);
    }

    #[test]
    fn unreadable_host_id_is_reported_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), "\n").unwrap();
        assert!(load_host_id(dir.path()).is_err());
        assert_eq!(std::fs::read(dir.path().join(FILE)).unwrap(), b"\n");
    }
}
