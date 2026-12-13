use crate::{ServiceError, io};
use std::path::{Path, PathBuf};

/// Which Host instance: the OS user plus the canonical config directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstanceSpec {
    pub config_dir: PathBuf,
    /// The default instance keeps the existing `Meerkat` config and owns `meerkat-link`.
    pub is_default: bool,
}

/// The top folder of this build's Meerkat files, under the user's config and data folders:
/// `Meerkat`, or `Meerkat Dev` for a debug build, whose instance and installed Host never mix
/// with the release's, so both run side by side.
pub fn tree_name() -> &'static str {
    if cfg!(debug_assertions) {
        "Meerkat Dev"
    } else {
        "Meerkat"
    }
}

impl InstanceSpec {
    /// The user's default instance, the release's: what a `--config-dir` naming its folder
    /// selects in every build.
    pub fn default_instance() -> Result<Self, ServiceError> {
        let config = dirs::config_dir().ok_or(ServiceError::NoUserDirectory("config"))?;
        Ok(Self {
            config_dir: config.join("Meerkat"),
            is_default: true,
        })
    }

    /// The instance of this build when no `--config-dir` is given: the default instance, or
    /// in a debug build the isolated `Meerkat Dev` instance, which never takes the default
    /// one's link, service label or device key.
    pub fn for_build() -> Result<Self, ServiceError> {
        if !cfg!(debug_assertions) {
            return Self::default_instance();
        }
        let config = dirs::config_dir().ok_or(ServiceError::NoUserDirectory("config"))?;
        Ok(Self {
            config_dir: config.join(tree_name()),
            is_default: false,
        })
    }

    /// The instance a `--config-dir` names (see [`InstanceSpec::select`]); this build's own
    /// ([`InstanceSpec::for_build`]) when it is omitted.
    pub fn from_config_dir(config_dir: Option<PathBuf>) -> Result<Self, ServiceError> {
        match config_dir {
            None => Self::for_build(),
            Some(dir) => Ok(Self::select(Some(dir), Self::default_instance()?)),
        }
    }

    /// `default` when `config_dir` is omitted or is the default directory however spelled
    /// (the OS service passes `--config-dir` for the default instance too); otherwise an
    /// isolated instance, which never takes the default one's link or service label.
    pub fn select(config_dir: Option<PathBuf>, default: Self) -> Self {
        let Some(config_dir) = config_dir else {
            return default;
        };
        let same = match (config_dir.canonicalize(), default.config_dir.canonicalize()) {
            (Ok(a), Ok(b)) => a == b,
            _ => config_dir == default.config_dir,
        };
        if same {
            default
        } else {
            Self {
                config_dir,
                is_default: false,
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstancePaths {
    /// Stable per user + canonical config directory; names endpoints and service labels.
    pub key: String,
    pub config_dir: PathBuf,
    pub is_default: bool,
    /// Private per-user directory for endpoints, short enough for socket path limits.
    pub runtime_dir: PathBuf,
    pub endpoint: PathBuf,
    /// Held by the running Host; desktop's `instance.lock` stays separate.
    pub host_lock: PathBuf,
}

impl InstancePaths {
    pub fn resolve(spec: &InstanceSpec) -> Result<Self, ServiceError> {
        Self::resolve_in(spec, &default_runtime_base())
    }

    /// `runtime_base` holds the per-user runtime directory; tests pass a temporary one.
    pub fn resolve_in(spec: &InstanceSpec, runtime_base: &Path) -> Result<Self, ServiceError> {
        std::fs::create_dir_all(&spec.config_dir).map_err(io(format!(
            "Cannot create config directory {}",
            spec.config_dir.display()
        )))?;
        // Symlinked or relative aliases must name the same instance.
        let config_dir = spec.config_dir.canonicalize().map_err(io(format!(
            "Cannot resolve config directory {}",
            spec.config_dir.display()
        )))?;
        let user = user_id();
        let key = instance_key(&user, &config_dir);
        let (runtime_dir, endpoint) = endpoint(runtime_base, &user, &key, &config_dir)?;
        Ok(Self {
            key,
            host_lock: config_dir.join("host.lock"),
            config_dir,
            is_default: spec.is_default,
            runtime_dir,
            endpoint,
        })
    }
}

/// FNV-1a over the user and path bytes: stable across launches and releases.
fn instance_key(user: &str, config_dir: &Path) -> String {
    let bytes = user
        .as_bytes()
        .iter()
        .chain([0u8].iter())
        .chain(config_dir.as_os_str().as_encoded_bytes());
    let hash = bytes.fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}

fn default_runtime_base() -> PathBuf {
    #[cfg(target_os = "linux")]
    if let Some(dir) = xdg_runtime_dir(std::env::var_os("XDG_RUNTIME_DIR")) {
        return dir;
    }
    // macOS: the per-user `/var/folders/…/T`, already private and short. Linux without
    // `XDG_RUNTIME_DIR`: `/tmp`, where `endpoint` keeps a private per-user directory.
    std::env::temp_dir()
}

/// Linux: `$XDG_RUNTIME_DIR` (`/run/user/<uid>`), which the systemd user manager gives the
/// service and a login session gives the CLI, when absolute; the XDG spec ignores others.
#[cfg(any(target_os = "linux", all(unix, test)))]
fn xdg_runtime_dir(value: Option<std::ffi::OsString>) -> Option<PathBuf> {
    value.map(PathBuf::from).filter(|dir| dir.is_absolute())
}

#[cfg(unix)]
fn user_id() -> String {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }.to_string()
}

#[cfg(unix)]
fn endpoint(
    runtime_base: &Path,
    user: &str,
    key: &str,
    _config_dir: &Path,
) -> Result<(PathBuf, PathBuf), ServiceError> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    std::fs::create_dir_all(runtime_base).map_err(io(format!(
        "Cannot create runtime directory {}",
        runtime_base.display()
    )))?;
    let dir = runtime_base.join(format!("meerkat-host-{user}"));
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => {
            return Err(io(format!("Cannot create {}", dir.display()))(error));
        }
        _ => {}
    }
    // Never follow a planted link or adopt another user's directory.
    let meta =
        std::fs::symlink_metadata(&dir).map_err(io(format!("Cannot inspect {}", dir.display())))?;
    if !meta.is_dir() || meta.uid().to_string() != user {
        return Err(ServiceError::UnsafeRuntimeDir(dir));
    }
    if meta.mode() & 0o077 != 0 {
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
            .map_err(io(format!("Cannot restrict {}", dir.display())))?;
    }
    let endpoint = dir.join(format!("{key}.sock"));
    Ok((dir, endpoint))
}

#[cfg(windows)]
fn user_id() -> String {
    // The SID: user names repeat across domains and come from the environment. The pipe's
    // DACL is what keeps other users out; the key only keeps instances apart.
    crate::win32::Sid::current_user()
        .and_then(|sid| sid.to_string_sid())
        .unwrap_or_else(|_| std::env::var("USERNAME").unwrap_or_default())
}

#[cfg(windows)]
fn endpoint(
    _runtime_base: &Path,
    _user: &str,
    key: &str,
    config_dir: &Path,
) -> Result<(PathBuf, PathBuf), ServiceError> {
    // Named pipes are machine-wide and need no runtime directory.
    Ok((
        config_dir.to_owned(),
        PathBuf::from(format!(r"\\.\pipe\meerkat-host-{key}")),
    ))
}

#[cfg(all(unix, test))]
mod tests {
    use super::*;

    #[test]
    fn only_an_absolute_xdg_runtime_dir_counts() {
        assert_eq!(
            xdg_runtime_dir(Some("/run/user/1000".into())),
            Some(PathBuf::from("/run/user/1000"))
        );
        // The XDG spec ignores relative values; unset or empty falls back to temp.
        assert_eq!(xdg_runtime_dir(Some("run/user/1000".into())), None);
        assert_eq!(xdg_runtime_dir(Some("".into())), None);
        assert_eq!(xdg_runtime_dir(None), None);
    }
}
