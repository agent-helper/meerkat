#![cfg(unix)]

use meerkat_service_manager::{
    InstallRoot, InstanceGuard, InstancePaths, InstanceSpec, ServiceError, tree_name,
};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

fn spec(dir: &Path) -> InstanceSpec {
    InstanceSpec {
        config_dir: dir.to_owned(),
        is_default: false,
    }
}

fn resolve(config: &Path, runtime: &Path) -> InstancePaths {
    InstancePaths::resolve_in(&spec(config), runtime).unwrap()
}

#[test]
fn canonical_aliases_share_lock() {
    let temp = tempfile::tempdir().unwrap();
    let real = temp.path().join("config");
    std::fs::create_dir(&real).unwrap();
    let alias = temp.path().join("alias");
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    let runtime = temp.path().join("run");

    let direct = resolve(&real, &runtime);
    let aliased = resolve(&alias.join("."), &runtime);
    assert_eq!(direct.key, aliased.key);
    assert_eq!(direct.endpoint, aliased.endpoint);
    assert_eq!(direct.config_dir, aliased.config_dir);

    let _held = InstanceGuard::acquire(&direct)
        .unwrap()
        .expect("first lock");
    assert!(InstanceGuard::acquire(&aliased).unwrap().is_none());
}

#[test]
fn missing_config_dir_is_created_before_canonicalizing() {
    let temp = tempfile::tempdir().unwrap();
    let config = temp.path().join("new").join("config");
    let paths = resolve(&config, &temp.path().join("run"));
    assert!(config.is_dir());
    assert_eq!(paths.config_dir, config.canonicalize().unwrap());
}

#[test]
fn distinct_config_dirs_have_distinct_instances() {
    let temp = tempfile::tempdir().unwrap();
    let runtime = temp.path().join("run");
    let a = resolve(&temp.path().join("a"), &runtime);
    let b = resolve(&temp.path().join("b"), &runtime);
    assert_ne!(a.key, b.key);
    assert_ne!(a.endpoint, b.endpoint);
    let _a = InstanceGuard::acquire(&a).unwrap().unwrap();
    let _b = InstanceGuard::acquire(&b)
        .unwrap()
        .expect("independent instance");
}

#[test]
fn concurrent_install_is_serialized() {
    let temp = tempfile::tempdir().unwrap();
    let root = Arc::new(InstallRoot::new(temp.path().join("host")));
    let inside = Arc::new(AtomicBool::new(false));
    let entered = Arc::new(AtomicUsize::new(0));
    let threads: Vec<_> = (0..4)
        .map(|_| {
            let (root, inside, entered) = (root.clone(), inside.clone(), entered.clone());
            std::thread::spawn(move || {
                let _lock = root.lock().unwrap();
                assert!(
                    !inside.swap(true, Ordering::SeqCst),
                    "two installers overlapped"
                );
                std::thread::sleep(Duration::from_millis(20));
                entered.fetch_add(1, Ordering::SeqCst);
                inside.store(false, Ordering::SeqCst);
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
    assert_eq!(entered.load(Ordering::SeqCst), 4);
}

#[test]
fn long_config_path_has_short_endpoint() {
    let temp = tempfile::tempdir().unwrap();
    let mut config = temp.path().to_owned();
    for _ in 0..12 {
        config.push("a-very-long-directory-name-segment");
    }
    let runtime = temp.path().join("run");
    let paths = resolve(&config, &runtime);
    assert!(paths.config_dir.as_os_str().len() > 300);
    assert!(paths.endpoint.starts_with(&paths.runtime_dir));
    // Unix socket paths are limited to 104 bytes on macOS.
    let len = paths.endpoint.as_os_str().len();
    assert!(len < 104, "endpoint {len} bytes");
    let _listener = UnixListener::bind(&paths.endpoint).unwrap();
}

#[test]
fn default_runtime_dir_keeps_endpoint_short() {
    let temp = tempfile::tempdir().unwrap();
    let mut config = temp.path().to_owned();
    for _ in 0..12 {
        config.push("a-very-long-directory-name-segment");
    }
    let paths = InstancePaths::resolve(&spec(&config)).unwrap();
    assert!(paths.endpoint.as_os_str().len() < 104);
}

#[test]
fn runtime_dir_is_private() {
    let temp = tempfile::tempdir().unwrap();
    let runtime = temp.path().join("run");
    let paths = resolve(&temp.path().join("config"), &runtime);
    let mode = std::fs::metadata(&paths.runtime_dir).unwrap().mode() & 0o777;
    assert_eq!(mode, 0o700);

    // An existing directory of ours with loose permissions is tightened.
    std::fs::set_permissions(&paths.runtime_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let again = resolve(&temp.path().join("config"), &runtime);
    let mode = std::fs::metadata(&again.runtime_dir).unwrap().mode() & 0o777;
    assert_eq!(mode, 0o700);
}

#[test]
fn symlinked_runtime_dir_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let runtime = temp.path().join("run");
    let elsewhere = temp.path().join("elsewhere");
    std::fs::create_dir(&runtime).unwrap();
    std::fs::create_dir(&elsewhere).unwrap();
    let probe = resolve(&temp.path().join("config"), &runtime);
    std::fs::remove_dir(&probe.runtime_dir).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &probe.runtime_dir).unwrap();
    let error = InstancePaths::resolve_in(&spec(&temp.path().join("config")), &runtime);
    assert!(
        matches!(error, Err(ServiceError::UnsafeRuntimeDir(_))),
        "{error:?}"
    );
}

#[test]
fn stale_socket_cleanup_requires_lock() {
    let temp = tempfile::tempdir().unwrap();
    let paths = resolve(&temp.path().join("config"), &temp.path().join("run"));
    let lock_inode = || std::fs::metadata(&paths.host_lock).unwrap().ino();

    let first = InstanceGuard::acquire(&paths).unwrap().unwrap();
    first.clear_stale_endpoint().unwrap();
    let listener = UnixListener::bind(&paths.endpoint).unwrap();
    let inode = lock_inode();

    // A second process cannot obtain the guard, so it has no way to remove the socket.
    assert!(InstanceGuard::acquire(&paths).unwrap().is_none());
    assert!(paths.endpoint.exists());

    // Crash: the socket file stays behind after the holder is gone.
    drop(listener);
    drop(first);
    assert!(paths.endpoint.exists());
    let next = InstanceGuard::acquire(&paths).unwrap().unwrap();
    next.clear_stale_endpoint().unwrap();
    assert!(!paths.endpoint.exists());
    let _listener = UnixListener::bind(&paths.endpoint).unwrap();
    assert_eq!(lock_inode(), inode, "lock file must never be replaced");
}

#[test]
fn cleanup_refuses_non_socket_endpoint() {
    let temp = tempfile::tempdir().unwrap();
    let paths = resolve(&temp.path().join("config"), &temp.path().join("run"));
    std::fs::write(&paths.endpoint, b"not a socket").unwrap();
    let guard = InstanceGuard::acquire(&paths).unwrap().unwrap();
    let error = guard.clear_stale_endpoint();
    assert!(
        matches!(error, Err(ServiceError::ForeignEndpoint(_))),
        "{error:?}"
    );
    assert_eq!(std::fs::read(&paths.endpoint).unwrap(), b"not a socket");
}

#[test]
fn cleanup_does_not_touch_other_instances() {
    let temp = tempfile::tempdir().unwrap();
    let runtime = temp.path().join("run");
    let a = resolve(&temp.path().join("a"), &runtime);
    let b = resolve(&temp.path().join("b"), &runtime);
    let b_guard = InstanceGuard::acquire(&b).unwrap().unwrap();
    b_guard.clear_stale_endpoint().unwrap();
    let _b_listener = UnixListener::bind(&b.endpoint).unwrap();

    let a_guard = InstanceGuard::acquire(&a).unwrap().unwrap();
    a_guard.clear_stale_endpoint().unwrap();
    assert!(b.endpoint.exists());
}

#[test]
fn host_lock_is_separate_from_desktop_lock() {
    let temp = tempfile::tempdir().unwrap();
    let paths = resolve(&temp.path().join("config"), &temp.path().join("run"));
    assert_eq!(paths.host_lock.file_name().unwrap(), "host.lock");
    assert_ne!(paths.host_lock, paths.config_dir.join("instance.lock"));
}

#[test]
fn default_instance_keeps_existing_meerkat_directories() {
    let spec = InstanceSpec::default_instance().unwrap();
    assert!(spec.is_default);
    assert_eq!(spec.config_dir, dirs_config().join("Meerkat"));
    let root = InstallRoot::default_root().unwrap();
    assert!(root.path().ends_with(Path::new(tree_name()).join("host")));
}

#[test]
fn this_build_uses_its_own_tree_without_a_config_dir() {
    let spec = InstanceSpec::for_build().unwrap();
    assert_eq!(spec, InstanceSpec::from_config_dir(None).unwrap());
    if cfg!(debug_assertions) {
        assert_eq!(tree_name(), "Meerkat Dev");
        assert_eq!(spec.config_dir, dirs_config().join("Meerkat Dev"));
        assert!(!spec.is_default);
    } else {
        assert_eq!(spec, InstanceSpec::default_instance().unwrap());
    }
}

#[test]
fn an_explicit_default_directory_names_the_default_instance_in_every_build() {
    let spec = InstanceSpec::from_config_dir(Some(dirs_config().join("Meerkat"))).unwrap();
    assert!(spec.is_default);
}

#[test]
fn a_config_dir_names_the_default_instance_only_when_it_is_the_default_directory() {
    let temp = tempfile::tempdir().unwrap();
    let default_dir = temp.path().join("Meerkat");
    std::fs::create_dir(&default_dir).unwrap();
    let default = InstanceSpec {
        config_dir: default_dir.clone(),
        is_default: true,
    };
    assert_eq!(
        InstanceSpec::select(None, default.clone()),
        default,
        "omitted"
    );
    // The service always passes `--config-dir`, the default instance's too.
    let alias = temp.path().join("alias");
    std::os::unix::fs::symlink(&default_dir, &alias).unwrap();
    for spelled in [default_dir.clone(), alias, default_dir.join(".")] {
        assert!(
            InstanceSpec::select(Some(spelled.clone()), default.clone()).is_default,
            "{}",
            spelled.display()
        );
    }
    let other = temp.path().join("isolated");
    assert_eq!(
        InstanceSpec::select(Some(other.clone()), default),
        InstanceSpec {
            config_dir: other,
            is_default: false,
        },
        "an isolated instance, even before its directory exists"
    );
}

fn dirs_config() -> std::path::PathBuf {
    // Same lookup desktop uses for its config directory.
    #[cfg(target_os = "macos")]
    return std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .unwrap()
        .join("Library/Application Support");
    #[cfg(not(target_os = "macos"))]
    return std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).join(".config")
        });
}
