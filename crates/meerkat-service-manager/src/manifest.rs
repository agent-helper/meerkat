use crate::{ServiceError, io};
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};

/// Shared install area `<data>/Meerkat/host`: the one Host program every instance runs in
/// `bin/`, each instance's record in `instances/`, and `install.lock`.
#[derive(Clone, Debug)]
pub struct InstallRoot {
    root: PathBuf,
}

/// Serializes installers (desktop and CLI) across processes until dropped.
pub struct InstallLock {
    _file: File,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallSource {
    Desktop,
    Cli,
}

/// One instance's install record: the config directory its service runs and whether it
/// starts at login. The program is not part of it: every instance runs the one in `bin/`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct InstallManifest {
    pub instance_key: String,
    pub config_dir: PathBuf,
    /// Names the service: the default instance's label carries no key.
    pub is_default: bool,
    pub auto_start: bool,
}

/// The installed Host program, shared by every instance. Its version and origin only
/// describe it; whether a program is the installed one is decided by its contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledProgram {
    pub executable: PathBuf,
    pub version: String,
    pub source: InstallSource,
}

/// `bin/program.json`.
#[derive(serde::Serialize, serde::Deserialize)]
struct ProgramRecord {
    version: String,
    source: InstallSource,
}

/// A complete copy of a program beside `bin/`, not yet in effect; dropped, it is removed.
pub struct StagedProgram {
    dir: tempfile::TempDir,
    root: PathBuf,
    program: InstalledProgram,
}

/// The staged program is in `bin/`; the one it replaced stays as `bin.previous` until the
/// switch is finished or undone.
#[must_use = "finish or restore the replaced program"]
pub struct ReplacedProgram {
    bin: PathBuf,
    previous: Option<PathBuf>,
}

const BIN: &str = "bin";
const PREVIOUS: &str = "bin.previous";
const RECORD: &str = "program.json";
const STAGING: &str = ".staging-";

impl InstallRoot {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn path(&self) -> &Path {
        &self.root
    }

    /// Blocks until no other installer holds the lock, then finishes or undoes a program
    /// switch an earlier holder left half done.
    pub fn lock(&self) -> Result<InstallLock, ServiceError> {
        std::fs::create_dir_all(&self.root)
            .map_err(io(format!("Cannot create {}", self.root.display())))?;
        let path = self.root.join("install.lock");
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(io(format!("Cannot open {}", path.display())))?;
        file.lock()
            .map_err(io(format!("Cannot lock {}", path.display())))?;
        let lock = InstallLock { _file: file };
        self.recover(&lock)?;
        Ok(lock)
    }

    /// With `bin/` gone the switch stopped between its two renames: the replaced program
    /// goes back. With both there it stopped before cleaning up: the new program stays.
    /// Abandoned stagings are removed.
    fn recover(&self, _lock: &InstallLock) -> Result<(), ServiceError> {
        let (bin, previous) = (self.root.join(BIN), self.root.join(PREVIOUS));
        if previous.exists() {
            if bin.exists() {
                remove_dir(&previous)?;
            } else {
                rename(&previous, &bin)?;
            }
        }
        let entries = std::fs::read_dir(&self.root)
            .map_err(io(format!("Cannot read {}", self.root.display())))?;
        for entry in entries {
            let entry = entry.map_err(io(format!("Cannot read {}", self.root.display())))?;
            if entry.file_name().to_string_lossy().starts_with(STAGING) {
                remove_dir(&entry.path())?;
            }
        }
        Ok(())
    }
}

const EXECUTABLE: &str = if cfg!(windows) {
    "meerkat-host.exe"
} else {
    "meerkat-host"
};

/// Installed beside the Host when found beside its source: on Windows the Agents' hook
/// forwarder, which the Host copies from beside its own program.
const COMPANIONS: &[&str] = if cfg!(windows) {
    &["meerkat-hook.exe"]
} else {
    &[]
};

impl InstallRoot {
    /// `<user data>/Meerkat/host`, beside the default instance's existing files; in a debug
    /// build `<user data>/Meerkat Dev/host` ([`crate::tree_name`]), so a development Host is
    /// never installed over the release's. On Windows the local (not roaming) application
    /// data: programs do not roam.
    pub fn default_root() -> Result<Self, ServiceError> {
        #[cfg(windows)]
        let data = dirs::data_local_dir();
        #[cfg(not(windows))]
        let data = dirs::data_dir();
        let data = data.ok_or(ServiceError::NoUserDirectory("data"))?;
        Ok(Self::new(data.join(crate::tree_name()).join("host")))
    }

    /// Where the installed program is, whether or not one is: the path every service
    /// registration names, the same across upgrades.
    pub fn executable(&self) -> PathBuf {
        self.root.join(BIN).join(EXECUTABLE)
    }

    /// The installed program, or `None` before the first install.
    pub fn load_program(&self) -> Result<Option<InstalledProgram>, ServiceError> {
        let path = self.root.join(BIN).join(RECORD);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io(format!("Cannot read {}", path.display()))(error)),
        };
        let record: ProgramRecord =
            serde_json::from_slice(&bytes).map_err(|error| ServiceError::InvalidManifest {
                path,
                message: error.to_string(),
            })?;
        Ok(Some(InstalledProgram {
            executable: self.executable(),
            version: record.version,
            source: record.source,
        }))
    }

    /// Whether `source`, with the companions beside it, is byte for byte the installed
    /// program: a rebuild under the same version is not.
    pub fn holds(&self, source: &Path) -> Result<bool, ServiceError> {
        self.holds_with(source, COMPANIONS)
    }

    fn holds_with(&self, source: &Path, companions: &[&str]) -> Result<bool, ServiceError> {
        let bin = self.root.join(BIN);
        if !bin.join(RECORD).is_file() {
            return Ok(false);
        }
        let files = std::iter::once((source.to_owned(), bin.join(EXECUTABLE))).chain(
            companions
                .iter()
                .map(|name| (source.with_file_name(name), bin.join(name))),
        );
        for (offered, installed) in files {
            if !same_contents(&offered, &installed)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Copies `source` (from an app bundle or CLI download) and the companions beside it
    /// into a staging directory next to `bin/`, with the record of `version` and `origin`,
    /// so the registered service never points at a movable bundle.
    pub fn stage_program(
        &self,
        lock: &InstallLock,
        source: &Path,
        version: &str,
        origin: InstallSource,
    ) -> Result<StagedProgram, ServiceError> {
        self.stage_with(lock, source, version, origin, COMPANIONS)
    }

    fn stage_with(
        &self,
        _lock: &InstallLock,
        source: &Path,
        version: &str,
        origin: InstallSource,
        companions: &[&str],
    ) -> Result<StagedProgram, ServiceError> {
        use std::io::Write;
        validate_version(version)?;
        std::fs::create_dir_all(&self.root)
            .map_err(io(format!("Cannot create {}", self.root.display())))?;
        let staging = tempfile::Builder::new()
            .prefix(STAGING)
            .tempdir_in(&self.root)
            .map_err(io(format!("Cannot stage in {}", self.root.display())))?;
        let companions = companions
            .iter()
            .map(|name| (source.with_file_name(name), staging.path().join(name)))
            .filter(|(from, _)| from.is_file());
        for (from, staged) in
            std::iter::once((source.to_owned(), staging.path().join(EXECUTABLE))).chain(companions)
        {
            std::fs::copy(&from, &staged).map_err(io(format!("Cannot copy {}", from.display())))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))
                    .map_err(io(format!("Cannot mark {} executable", staged.display())))?;
            }
            #[cfg(windows)]
            #[allow(
                clippy::permissions_set_readonly_false,
                reason = "On Windows this clears only the staged file's read-only attribute"
            )]
            {
                let mut permissions = std::fs::metadata(&staged)
                    .map_err(io(format!("Cannot inspect {}", staged.display())))?
                    .permissions();
                if permissions.readonly() {
                    permissions.set_readonly(false);
                    std::fs::set_permissions(&staged, permissions)
                        .map_err(io(format!("Cannot make {} writable", staged.display())))?;
                }
            }
            // FlushFileBuffers requires a handle opened for writing on Windows.
            OpenOptions::new()
                .read(true)
                .write(cfg!(windows))
                .open(&staged)
                .and_then(|file| file.sync_all())
                .map_err(io(format!("Cannot sync {}", staged.display())))?;
        }
        let record = ProgramRecord {
            version: version.to_owned(),
            source: origin,
        };
        let path = staging.path().join(RECORD);
        let mut bytes =
            serde_json::to_vec_pretty(&record).map_err(|error| ServiceError::InvalidManifest {
                path: path.clone(),
                message: error.to_string(),
            })?;
        bytes.push(b'\n');
        File::create(&path)
            .and_then(|mut file| file.write_all(&bytes).and_then(|()| file.sync_all()))
            .map_err(io(format!("Cannot write {}", path.display())))?;
        Ok(StagedProgram {
            dir: staging,
            root: self.root.clone(),
            program: InstalledProgram {
                executable: self.executable(),
                version: version.to_owned(),
                source: origin,
            },
        })
    }

    pub fn load_manifest(
        &self,
        instance_key: &str,
    ) -> Result<Option<InstallManifest>, ServiceError> {
        let path = self.manifest_path(instance_key)?;
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io(format!("Cannot read {}", path.display()))(error)),
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| ServiceError::InvalidManifest {
                path,
                message: error.to_string(),
            })
    }

    /// Every installed instance's record.
    pub fn manifests(&self) -> Result<Vec<InstallManifest>, ServiceError> {
        let dir = self.root.join("instances");
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(io(format!("Cannot read {}", dir.display()))(error)),
        };
        let mut manifests = Vec::new();
        for entry in entries {
            let name = entry
                .map_err(io(format!("Cannot read {}", dir.display())))?
                .file_name();
            let Some(key) = name.to_str().and_then(|name| name.strip_suffix(".json")) else {
                continue;
            };
            if valid_key(key)
                && let Some(manifest) = self.load_manifest(key)?
            {
                manifests.push(manifest);
            }
        }
        Ok(manifests)
    }

    /// Atomically replaces the manifest; on failure the previous one stays in effect.
    pub fn save_manifest(
        &self,
        _lock: &InstallLock,
        manifest: &InstallManifest,
    ) -> Result<(), ServiceError> {
        use std::io::Write;
        let path = self.manifest_path(&manifest.instance_key)?;
        let dir = self.root.join("instances");
        std::fs::create_dir_all(&dir).map_err(io(format!("Cannot create {}", dir.display())))?;
        let mut temp = tempfile::NamedTempFile::new_in(&dir)
            .map_err(io(format!("Cannot write in {}", dir.display())))?;
        serde_json::to_writer_pretty(&mut temp, manifest).map_err(|error| {
            ServiceError::InvalidManifest {
                path: path.clone(),
                message: error.to_string(),
            }
        })?;
        temp.write_all(b"\n")
            .and_then(|()| temp.as_file().sync_all())
            .map_err(io(format!("Cannot write {}", path.display())))?;
        temp.persist(&path)
            .map_err(|error| io(format!("Cannot replace {}", path.display()))(error.error))?;
        Ok(())
    }

    /// Forgets the instance's install record. Host data in its config directory and the
    /// installed program are left untouched.
    pub fn uninstall(&self, _lock: &InstallLock, instance_key: &str) -> Result<(), ServiceError> {
        let path = self.manifest_path(instance_key)?;
        match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(io(format!("Cannot remove {}", path.display()))(error))
            }
            _ => Ok(()),
        }
    }

    fn manifest_path(&self, instance_key: &str) -> Result<PathBuf, ServiceError> {
        if !valid_key(instance_key) {
            return Err(ServiceError::InvalidManifest {
                path: self.root.join("instances"),
                message: format!("invalid instance key {instance_key:?}"),
            });
        }
        Ok(self
            .root
            .join("instances")
            .join(format!("{instance_key}.json")))
    }
}

impl StagedProgram {
    pub fn program(&self) -> &InstalledProgram {
        &self.program
    }

    /// Puts the staged program in `bin/`, keeping the one it replaces as `bin.previous`.
    /// The caller makes sure no Host runs the replaced program.
    pub fn commit(self, _lock: &InstallLock) -> Result<ReplacedProgram, ServiceError> {
        let bin = self.root.join(BIN);
        let previous = if bin.exists() {
            let previous = self.root.join(PREVIOUS);
            rename(&bin, &previous)?;
            Some(previous)
        } else {
            None
        };
        if let Err(error) = rename(self.dir.path(), &bin) {
            // Should this fail as well, the next lock puts it back.
            if let Some(previous) = &previous {
                let _ = rename(previous, &bin);
            }
            return Err(error);
        }
        let _ = self.dir.keep();
        Ok(ReplacedProgram { bin, previous })
    }
}

impl ReplacedProgram {
    /// Puts the replaced program back; without one, nothing stays installed.
    pub fn restore(self) -> Result<(), ServiceError> {
        remove_dir(&self.bin)?;
        match &self.previous {
            Some(previous) => rename(previous, &self.bin),
            None => Ok(()),
        }
    }

    /// Keeps the new program and removes the replaced one; what cannot be removed now is
    /// removed by the next lock.
    pub fn finish(self) {
        if let Some(previous) = &self.previous {
            let _ = std::fs::remove_dir_all(previous);
        }
    }
}

fn valid_key(key: &str) -> bool {
    key.len() == 16 && key.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A version only describes the program, but stays a short, printable name: no
/// separators, no leading dot, no whitespace.
fn validate_version(version: &str) -> Result<(), ServiceError> {
    let valid = version.len() <= 64
        && version
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+' | '_'));
    if valid {
        Ok(())
    } else {
        Err(ServiceError::InvalidVersion(version.to_owned()))
    }
}

/// Equal when both are missing; a file against a missing one differs.
fn same_contents(a: &Path, b: &Path) -> Result<bool, ServiceError> {
    let read = |path: &Path| match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io(format!("Cannot read {}", path.display()))(error)),
    };
    let size = |path: &Path| std::fs::metadata(path).map(|meta| meta.len()).ok();
    if size(a) != size(b) {
        return Ok(false);
    }
    Ok(read(a)? == read(b)?)
}

fn rename(from: &Path, to: &Path) -> Result<(), ServiceError> {
    std::fs::rename(from, to).map_err(io(format!(
        "Cannot move {} to {}",
        from.display(),
        to.display()
    )))
}

fn remove_dir(path: &Path) -> Result<(), ServiceError> {
    match std::fs::remove_dir_all(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(io(format!("Cannot remove {}", path.display()))(error))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle(dir: &Path, companion: bool) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let source = dir.join(EXECUTABLE);
        std::fs::write(&source, "host").unwrap();
        if companion {
            std::fs::write(dir.join("helper"), "helper").unwrap();
        }
        source
    }

    fn install(root: &InstallRoot, source: &Path, companions: &[&str]) -> PathBuf {
        let lock = root.lock().unwrap();
        let staged = root
            .stage_with(&lock, source, "1.0.0", InstallSource::Cli, companions)
            .unwrap();
        staged.commit(&lock).unwrap().finish();
        root.path().join(BIN)
    }

    #[test]
    fn companions_beside_the_source_are_installed_with_it() {
        let temp = tempfile::tempdir().unwrap();
        let root = InstallRoot::new(temp.path().join("host"));
        let source = bundle(&temp.path().join("bundle"), true);
        let dir = install(&root, &source, &["helper"]);
        assert_eq!(std::fs::read(dir.join("helper")).unwrap(), b"helper");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("helper"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o755);
        }
        assert!(root.holds_with(&source, &["helper"]).unwrap());
    }

    #[test]
    fn a_missing_companion_is_not_required() {
        let temp = tempfile::tempdir().unwrap();
        let root = InstallRoot::new(temp.path().join("host"));
        let source = bundle(&temp.path().join("bundle"), false);
        let dir = install(&root, &source, &["helper"]);
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        entries.sort();
        assert_eq!(entries, [EXECUTABLE, RECORD]);
        assert!(root.holds_with(&source, &["helper"]).unwrap());
    }

    #[test]
    fn a_changed_companion_is_another_program() {
        let temp = tempfile::tempdir().unwrap();
        let root = InstallRoot::new(temp.path().join("host"));
        let source = bundle(&temp.path().join("bundle"), true);
        install(&root, &source, &["helper"]);
        std::fs::write(source.with_file_name("helper"), "rebuilt").unwrap();
        assert!(!root.holds_with(&source, &["helper"]).unwrap());
    }

    #[test]
    fn windows_installs_the_hook_forwarder_beside_the_host() {
        let expected: &[&str] = if cfg!(windows) {
            &["meerkat-hook.exe"]
        } else {
            &[]
        };
        assert_eq!(COMPANIONS, expected);
    }
}
