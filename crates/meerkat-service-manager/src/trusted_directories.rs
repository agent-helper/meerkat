//! Per-instance directories explicitly trusted by the local user for remote Git access.
//! Readers see either the old or new catalog. Writers serialize on a separate, stable inode.
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

const CATALOG: &str = "trusted-directories.json";

pub fn list(config_dir: &Path) -> io::Result<Vec<PathBuf>> {
    let file = match File::open(config_dir.join(CATALOG)) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let roots: BTreeSet<PathBuf> = serde_json::from_reader(file)?;
    if roots.iter().any(|root| {
        !root.is_absolute()
            || root
                .components()
                .any(|part| part == std::path::Component::ParentDir)
    }) {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "invalid trusted directory in catalog",
        ));
    }
    Ok(roots.into_iter().collect())
}

fn directory(path: &Path) -> io::Result<PathBuf> {
    let path = path.canonicalize()?;
    if !fs::metadata(&path)?.is_dir() {
        return Err(io::Error::new(
            ErrorKind::NotADirectory,
            path.display().to_string(),
        ));
    }
    Ok(path)
}

/// Resolve symlinks before checking containment. The catalog is reread for every request.
pub fn authorize(config_dir: &Path, path: &Path) -> io::Result<PathBuf> {
    let path = directory(path)?;
    if list(config_dir)?.iter().any(|root| path.starts_with(root)) {
        Ok(path)
    } else {
        Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "directory is outside the trusted roots",
        ))
    }
}

pub fn add(config_dir: &Path, path: &Path) -> io::Result<PathBuf> {
    let path = directory(path)?;
    update(config_dir, |roots| roots.insert(path.clone()))?;
    Ok(path)
}

/// A missing or replaced directory can still be revoked using its catalog entry.
pub fn remove(config_dir: &Path, path: &Path) -> io::Result<bool> {
    let absolute = std::path::absolute(path)?;
    let resolved = path.canonicalize().ok();
    update(config_dir, |roots| {
        roots.remove(&absolute) || resolved.is_some_and(|path| roots.remove(&path))
    })
}

fn update(
    config_dir: &Path,
    change: impl FnOnce(&mut BTreeSet<PathBuf>) -> bool,
) -> io::Result<bool> {
    fs::create_dir_all(config_dir)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(config_dir.join("trusted-directories.lock"))?;
    lock.lock()?;
    let mut roots = list(config_dir)?.into_iter().collect();
    let changed = change(&mut roots);
    if changed {
        let mut file = tempfile::NamedTempFile::new_in(config_dir)?;
        serde_json::to_writer_pretty(&mut file, &roots)?;
        file.as_file().sync_all()?;
        file.persist(config_dir.join(CATALOG))?;
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn concurrent_grants_and_stale_revocation_are_per_instance() {
        let temp = tempdir().unwrap();
        let config = temp.path().join("host");
        let dirs: Vec<_> = (0..8)
            .map(|i| {
                let path = temp.path().join(i.to_string());
                fs::create_dir(&path).unwrap();
                path
            })
            .collect();
        std::thread::scope(|scope| {
            for dir in &dirs {
                let config = &config;
                scope.spawn(move || add(config, dir).unwrap());
            }
        });
        assert_eq!(list(&config).unwrap().len(), dirs.len());
        let child = dirs[0].join("child");
        fs::create_dir(&child).unwrap();
        assert_eq!(
            authorize(&config, &child).unwrap(),
            child.canonicalize().unwrap()
        );
        assert!(authorize(&temp.path().join("other-host"), &child).is_err());
        let canonical = dirs[0].canonicalize().unwrap();
        fs::remove_dir_all(&dirs[0]).unwrap();
        assert!(remove(&config, &canonical).unwrap());
        fs::create_dir(&dirs[0]).unwrap();
        assert!(authorize(&config, &dirs[0]).is_err());
    }

    #[test]
    fn malformed_catalog_cannot_grant_or_be_overwritten() {
        let temp = tempdir().unwrap();
        fs::write(temp.path().join(CATALOG), "[\"..\"]").unwrap();
        assert!(authorize(temp.path(), temp.path()).is_err());
        assert!(add(temp.path(), temp.path()).is_err());
        assert_eq!(
            fs::read_to_string(temp.path().join(CATALOG)).unwrap(),
            "[\"..\"]"
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlink_to_an_outside_directory_is_denied() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("root");
        fs::create_dir(&root).unwrap();
        add(temp.path(), &root).unwrap();
        std::os::unix::fs::symlink(temp.path(), root.join("outside")).unwrap();
        assert!(authorize(temp.path(), &root.join("outside")).is_err());
    }
}
