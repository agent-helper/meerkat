use meerkat::instance::{SingleInstance, activate_running, lock_directory};
use meerkat_service_manager::InstanceSpec;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

const DELIVERY: Duration = Duration::from_secs(5);

fn serve(instance: &SingleInstance) -> mpsc::Receiver<()> {
    let (tx, rx) = mpsc::channel();
    instance
        .listen()
        .unwrap()
        .serve(move || {
            let _ = tx.send(());
        })
        .unwrap();
    rx
}

#[test]
fn duplicate_launch_activates_the_running_instance_every_time() {
    let directory = tempfile::tempdir().unwrap();
    let instance = SingleInstance::acquire(directory.path()).unwrap().unwrap();
    let activated = serve(&instance);
    for _ in 0..2 {
        activate_running(directory.path()).unwrap();
        activated
            .recv_timeout(DELIVERY)
            .expect("running instance must receive the activation");
    }
}

#[test]
fn activation_reports_an_error_when_nothing_listens() {
    let directory = tempfile::tempdir().unwrap();
    assert!(activate_running(directory.path()).is_err());
}

#[test]
fn restarted_instance_replaces_a_stale_activation_endpoint() {
    let directory = tempfile::tempdir().unwrap();
    // A crashed instance releases its lock but cannot clean up its endpoint.
    let crashed = SingleInstance::acquire(directory.path()).unwrap().unwrap();
    drop(crashed.listen().unwrap());
    drop(crashed);
    let instance = SingleInstance::acquire(directory.path()).unwrap().unwrap();
    let activated = serve(&instance);
    activate_running(directory.path()).unwrap();
    activated.recv_timeout(DELIVERY).unwrap();
}

#[cfg(unix)]
#[test]
fn ignores_malformed_activation_requests() {
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    let directory = tempfile::tempdir().unwrap();
    let instance = SingleInstance::acquire(directory.path()).unwrap().unwrap();
    let activated = serve(&instance);
    let mut stream = UnixStream::connect(directory.path().join("instance.sock")).unwrap();
    stream.write_all(b"quit\n").unwrap();
    drop(stream);
    activate_running(directory.path()).unwrap();
    activated.recv_timeout(DELIVERY).unwrap();
    // Requests are handled in order, so a second signal would already be queued.
    assert!(activated.recv_timeout(Duration::from_millis(200)).is_err());
}

#[cfg(unix)]
#[test]
fn activation_endpoint_is_private_to_the_user() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir().unwrap();
    let instance = SingleInstance::acquire(directory.path()).unwrap().unwrap();
    let _listener = instance.listen().unwrap();
    let metadata = std::fs::metadata(directory.path().join("instance.sock")).unwrap();
    assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
}

#[test]
fn rejects_duplicate_and_allows_restart_after_release() {
    let directory = tempfile::tempdir().unwrap();
    let first = SingleInstance::acquire(directory.path()).unwrap().unwrap();
    assert!(SingleInstance::acquire(directory.path()).unwrap().is_none());
    drop(first);
    assert!(SingleInstance::acquire(directory.path()).unwrap().is_some());
}

#[test]
fn reports_io_errors_instead_of_treating_them_as_duplicates() {
    let file = tempfile::NamedTempFile::new().unwrap();
    assert!(SingleInstance::acquire(file.path()).is_err());
}

#[test]
fn the_lock_follows_the_default_instance_or_this_builds_own() {
    let prod = InstanceSpec {
        config_dir: "/c/Meerkat".into(),
        is_default: true,
    };
    let dev = InstanceSpec {
        config_dir: "/c/Meerkat Dev".into(),
        is_default: false,
    };
    let other = InstanceSpec {
        config_dir: "/tmp/x".into(),
        is_default: false,
    };
    // A debug build without --config-dir, naming the release's folder, or another one.
    assert_eq!(lock_directory(&dev, &dev), PathBuf::from("/c/Meerkat Dev"));
    assert_eq!(lock_directory(&prod, &dev), PathBuf::from("/c/Meerkat"));
    assert_eq!(
        lock_directory(&other, &dev),
        PathBuf::from("/c/Meerkat Dev")
    );
    // A release build with --config-dir, and without.
    assert_eq!(lock_directory(&other, &prod), PathBuf::from("/c/Meerkat"));
    assert_eq!(lock_directory(&prod, &prod), PathBuf::from("/c/Meerkat"));
}
