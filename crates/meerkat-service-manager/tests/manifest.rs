#![cfg(unix)]

use meerkat_service_manager::{InstallManifest, InstallRoot, InstallSource, ServiceError};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

fn fake_host(dir: &Path, output: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join("meerkat-host");
    std::fs::write(&path, format!("#!/bin/sh\necho {output}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn manifest() -> InstallManifest {
    InstallManifest {
        instance_key: "0123456789abcdef".into(),
        config_dir: "/config".into(),
        is_default: false,
        auto_start: false,
    }
}

/// Stages and commits `source` as `version`, as an install does.
fn install(root: &InstallRoot, source: &Path, version: &str) -> PathBuf {
    let lock = root.lock().unwrap();
    let staged = root
        .stage_program(&lock, source, version, InstallSource::Cli)
        .unwrap();
    staged.commit(&lock).unwrap().finish();
    root.executable()
}

fn installed_output(root: &InstallRoot) -> String {
    std::fs::read_to_string(root.executable()).unwrap()
}

fn entries(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn the_program_lands_in_one_fixed_directory() {
    let temp = tempfile::tempdir().unwrap();
    let root = InstallRoot::new(temp.path().join("host"));
    let source = fake_host(&temp.path().join("bundle"), "v1");
    let installed = install(&root, &source, "1.0.0");
    assert_eq!(installed, root.path().join("bin").join("meerkat-host"));
    let mode = std::fs::metadata(&installed).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o755);
    let program = root.load_program().unwrap().unwrap();
    assert_eq!(program.executable, installed);
    assert_eq!(program.version, "1.0.0");
    assert_eq!(program.source, InstallSource::Cli);
    assert_eq!(
        entries(root.path()),
        ["bin", "install.lock"],
        "no staging leftovers"
    );
}

#[test]
fn nothing_is_installed_before_the_first_install() {
    let temp = tempfile::tempdir().unwrap();
    let root = InstallRoot::new(temp.path().join("host"));
    assert_eq!(root.load_program().unwrap(), None);
    let source = fake_host(&temp.path().join("bundle"), "v1");
    assert!(!root.holds(&source).unwrap());
}

#[test]
fn the_installed_program_is_known_by_its_contents_not_its_version() {
    let temp = tempfile::tempdir().unwrap();
    let root = InstallRoot::new(temp.path().join("host"));
    let first = fake_host(&temp.path().join("a"), "v1");
    install(&root, &first, "1.0.0");
    assert!(root.holds(&first).unwrap());
    assert!(
        root.holds(&fake_host(&temp.path().join("copy"), "v1"))
            .unwrap()
    );
    let rebuilt = fake_host(&temp.path().join("b"), "rebuilt");
    assert!(!root.holds(&rebuilt).unwrap(), "same version, other build");

    install(&root, &rebuilt, "1.0.0");
    assert!(installed_output(&root).contains("rebuilt"));
    assert_eq!(
        entries(root.path()),
        ["bin", "install.lock"],
        "no copy kept"
    );
}

#[test]
fn a_restored_switch_puts_the_replaced_program_back() {
    let temp = tempfile::tempdir().unwrap();
    let root = InstallRoot::new(temp.path().join("host"));
    install(&root, &fake_host(&temp.path().join("a"), "v1"), "1.0.0");
    let lock = root.lock().unwrap();
    let staged = root
        .stage_program(
            &lock,
            &fake_host(&temp.path().join("b"), "v2"),
            "2.0.0",
            InstallSource::Desktop,
        )
        .unwrap();
    let replaced = staged.commit(&lock).unwrap();
    assert!(installed_output(&root).contains("v2"));
    assert!(root.path().join("bin.previous").is_dir());

    replaced.restore().unwrap();
    assert!(installed_output(&root).contains("v1"));
    assert_eq!(root.load_program().unwrap().unwrap().version, "1.0.0");
    assert!(!root.path().join("bin.previous").exists());
}

#[test]
fn a_restored_first_install_leaves_nothing_installed() {
    let temp = tempfile::tempdir().unwrap();
    let root = InstallRoot::new(temp.path().join("host"));
    let lock = root.lock().unwrap();
    let staged = root
        .stage_program(
            &lock,
            &fake_host(&temp.path().join("a"), "v1"),
            "1.0.0",
            InstallSource::Desktop,
        )
        .unwrap();
    staged.commit(&lock).unwrap().restore().unwrap();
    assert_eq!(root.load_program().unwrap(), None);
    assert!(!root.path().join("bin").exists());
}

#[test]
fn a_dropped_staging_installs_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let root = InstallRoot::new(temp.path().join("host"));
    install(&root, &fake_host(&temp.path().join("a"), "v1"), "1.0.0");
    let lock = root.lock().unwrap();
    let staged = root
        .stage_program(
            &lock,
            &fake_host(&temp.path().join("b"), "v2"),
            "2.0.0",
            InstallSource::Desktop,
        )
        .unwrap();
    drop(staged);
    assert!(installed_output(&root).contains("v1"));
    assert_eq!(entries(root.path()), ["bin", "install.lock"]);
}

#[test]
fn the_next_lock_undoes_a_switch_interrupted_between_its_renames() {
    let temp = tempfile::tempdir().unwrap();
    let root = InstallRoot::new(temp.path().join("host"));
    install(&root, &fake_host(&temp.path().join("a"), "v1"), "1.0.0");
    // `bin/` was moved aside, then the installer stopped.
    std::fs::rename(root.path().join("bin"), root.path().join("bin.previous")).unwrap();
    std::fs::create_dir(root.path().join(".staging-abandoned")).unwrap();

    drop(root.lock().unwrap());
    assert!(installed_output(&root).contains("v1"));
    assert_eq!(entries(root.path()), ["bin", "install.lock"]);
}

#[test]
fn the_next_lock_keeps_a_new_program_left_before_cleanup() {
    let temp = tempfile::tempdir().unwrap();
    let root = InstallRoot::new(temp.path().join("host"));
    install(&root, &fake_host(&temp.path().join("a"), "v1"), "1.0.0");
    let lock = root.lock().unwrap();
    let staged = root
        .stage_program(
            &lock,
            &fake_host(&temp.path().join("b"), "v2"),
            "2.0.0",
            InstallSource::Desktop,
        )
        .unwrap();
    // The installer stopped before finishing or restoring.
    std::mem::forget(staged.commit(&lock).unwrap());
    drop(lock);

    drop(root.lock().unwrap());
    assert!(installed_output(&root).contains("v2"));
    assert_eq!(entries(root.path()), ["bin", "install.lock"]);
}

#[test]
fn unsafe_version_names_are_refused() {
    let temp = tempfile::tempdir().unwrap();
    let root = InstallRoot::new(temp.path().join("host"));
    let source = fake_host(&temp.path().join("bundle"), "v1");
    let lock = root.lock().unwrap();
    for version in ["", "..", "../escape", "a/b", ".hidden", "1.0 beta"] {
        let error = root.stage_program(&lock, &source, version, InstallSource::Cli);
        assert!(
            matches!(error, Err(ServiceError::InvalidVersion(_))),
            "{version:?}"
        );
    }
}

#[test]
fn manifest_round_trips() {
    let temp = tempfile::tempdir().unwrap();
    let root = InstallRoot::new(temp.path().join("host"));
    let lock = root.lock().unwrap();
    assert_eq!(root.load_manifest("0123456789abcdef").unwrap(), None);
    assert!(root.manifests().unwrap().is_empty());
    let saved = manifest();
    root.save_manifest(&lock, &saved).unwrap();
    assert_eq!(
        root.load_manifest("0123456789abcdef").unwrap(),
        Some(saved.clone())
    );
    assert_eq!(root.manifests().unwrap(), [saved]);
}

#[test]
fn failed_manifest_save_keeps_previous() {
    let temp = tempfile::tempdir().unwrap();
    let root = InstallRoot::new(temp.path().join("host"));
    let lock = root.lock().unwrap();
    let previous = manifest();
    root.save_manifest(&lock, &previous).unwrap();

    let instances = root.path().join("instances");
    std::fs::set_permissions(&instances, std::fs::Permissions::from_mode(0o500)).unwrap();
    let changed = InstallManifest {
        auto_start: true,
        ..manifest()
    };
    let result = root.save_manifest(&lock, &changed);
    std::fs::set_permissions(&instances, std::fs::Permissions::from_mode(0o700)).unwrap();

    assert!(result.is_err());
    assert_eq!(
        root.load_manifest("0123456789abcdef").unwrap(),
        Some(previous)
    );
}

#[test]
fn corrupt_manifest_is_reported_not_replaced() {
    let temp = tempfile::tempdir().unwrap();
    let root = InstallRoot::new(temp.path().join("host"));
    let instances = root.path().join("instances");
    std::fs::create_dir_all(&instances).unwrap();
    let path = instances.join("0123456789abcdef.json");
    std::fs::write(&path, b"{ broken").unwrap();
    let error = root.load_manifest("0123456789abcdef");
    assert!(
        matches!(error, Err(ServiceError::InvalidManifest { .. })),
        "{error:?}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"{ broken");
}

#[test]
fn moving_app_does_not_break_registered_binary() {
    let temp = tempfile::tempdir().unwrap();
    let root = InstallRoot::new(temp.path().join("host"));
    let bundle = temp.path().join("Meerkat.app/Contents/Resources");
    let source = fake_host(&bundle, "installed-host");
    install(&root, &source, "1.0.0");

    std::fs::rename(
        temp.path().join("Meerkat.app"),
        temp.path().join("Moved.app"),
    )
    .unwrap();
    std::fs::remove_dir_all(temp.path().join("Moved.app")).unwrap();

    let output = std::process::Command::new(root.executable())
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "installed-host"
    );
}

#[test]
fn uninstall_preserves_host_data_and_the_program() {
    let temp = tempfile::tempdir().unwrap();
    let config = temp.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    for name in ["host.sqlite3", "host.json", "projects.json", "devices.json"] {
        std::fs::write(config.join(name), name).unwrap();
    }
    let root = InstallRoot::new(temp.path().join("host"));
    install(
        &root,
        &fake_host(&temp.path().join("bundle"), "v1"),
        "1.0.0",
    );
    let lock = root.lock().unwrap();
    let installed = InstallManifest {
        config_dir: config.clone(),
        ..manifest()
    };
    root.save_manifest(&lock, &installed).unwrap();

    root.uninstall(&lock, "0123456789abcdef").unwrap();
    assert_eq!(root.load_manifest("0123456789abcdef").unwrap(), None);
    for name in ["host.sqlite3", "host.json", "projects.json", "devices.json"] {
        assert_eq!(std::fs::read_to_string(config.join(name)).unwrap(), name);
    }
    assert!(root.executable().is_file(), "the program stays");
    // Uninstalling an absent instance is not an error.
    root.uninstall(&lock, "0123456789abcdef").unwrap();
}
