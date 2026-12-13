//! Distribution uses the same manager for desktop and CLI, with a real isolated Host.
//! ProcessBackend replaces only launchd; no test here touches the user's services.
#![cfg(unix)]

mod support;

use meerkat_host_cli::commands;
use meerkat_service_manager::{InstallRequest, InstallSource, ProcessState};
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use support::{ProcessBackend, Sandbox, WAIT};

fn bundle(sandbox: &Sandbox) -> std::path::PathBuf {
    let directory = sandbox
        .root
        .join("Applications 空格/Meerkat.app/Contents/MacOS");
    std::fs::create_dir_all(&directory).unwrap();
    let executable = directory.join("meerkat-host");
    let source = std::env::var_os("MEERKAT_TEST_HOST")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| support::EXE.into());
    std::fs::copy(source, &executable).unwrap();
    assert!(std::fs::metadata(&executable).unwrap().permissions().mode() & 0o111 != 0);
    executable
}

fn desktop_install(
    manager: &meerkat_service_manager::ServiceManager,
    sandbox: &Sandbox,
    source: &std::path::Path,
) {
    manager
        .install(
            &sandbox.spec(),
            &InstallRequest {
                source: source.to_owned(),
                version: "test-build".into(),
                origin: InstallSource::Desktop,
                auto_start: None,
            },
        )
        .unwrap();
}

#[test]
fn moving_the_app_after_install_does_not_break_the_service_or_erase_old_data() {
    let sandbox = Sandbox::new();
    let source = bundle(&sandbox);
    let manager = support::manager(&sandbox, ProcessBackend::new(&sandbox));
    // Existing files belong to the Host. Installing does not migrate them to another
    // authority, touch their bytes, or regenerate identity material.
    let files = [
        (
            "projects.json",
            r#"{"version":1,"projects":["/demo/existing-project"]}"#,
        ),
        ("host-id", "existing-host-id"),
        (
            "remote/devices.json",
            r#"{"version":1,"devices":[{"id":"existing-phone","name":"Fixture phone","model":"Fixture","public_key":"existing-device-key","paired_at":1,"role":"controller","kind":"mobile"}]}"#,
        ),
    ];
    std::fs::create_dir_all(sandbox.config.join("remote")).unwrap();
    let key_path = meerkat_host::remote::key_path(&sandbox.config);
    meerkat_host::remote::identity::HostIdentity::load_or_create(&key_path).unwrap();
    let key_bytes = std::fs::read(&key_path).unwrap();
    for (name, data) in files {
        std::fs::write(sandbox.config.join(name), data).unwrap();
    }
    desktop_install(&manager, &sandbox, &source);
    let installed = manager
        .inspect(&sandbox.spec())
        .unwrap()
        .program
        .unwrap()
        .executable;
    assert_ne!(installed, source);
    std::fs::remove_dir_all(sandbox.root.join("Applications 空格")).unwrap();
    let first = commands::start(&manager, &sandbox.spec(), WAIT)
        .unwrap()
        .ready;
    let rt = support::runtime();
    let client = support::client(&rt, &sandbox.paths());
    assert_eq!(
        client.welcome().unwrap().identity.host_id.as_str(),
        "existing-host-id"
    );
    drop(client);
    assert_eq!(
        commands::status(&manager, &sandbox.spec())
            .unwrap()
            .host
            .unwrap()
            .identity
            .epoch
            .as_str(),
        first.epoch
    );
    commands::stop(&manager, &sandbox.spec(), &Default::default()).unwrap();
    manager.uninstall(&sandbox.spec()).unwrap();
    assert!(installed.exists(), "uninstall keeps version directories");
    assert_eq!(std::fs::read(&key_path).unwrap(), key_bytes);
    let devices = meerkat_host::remote::devices::DeviceStore::load(
        &meerkat_host::remote::devices_path(&sandbox.config),
    )
    .unwrap();
    assert_eq!(
        devices.find("existing-phone").unwrap().public_key,
        "existing-device-key"
    );
    for (name, data) in files {
        assert_eq!(
            std::fs::read_to_string(sandbox.config.join(name)).unwrap(),
            data,
            "{name}"
        );
    }
}

#[test]
fn concurrent_desktop_and_cli_initialization_share_one_process_and_identity() {
    let sandbox = Arc::new(Sandbox::new());
    let source = bundle(&sandbox);
    let backend = ProcessBackend::new(&sandbox);
    let manager = Arc::new(support::manager(&sandbox, backend.clone()));
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let runs: Vec<_> = (0..2)
        .map(|which| {
            let (manager, sandbox, source, barrier) = (
                manager.clone(),
                sandbox.clone(),
                source.clone(),
                barrier.clone(),
            );
            std::thread::spawn(move || {
                barrier.wait();
                if which == 0 {
                    desktop_install(&manager, &sandbox, &source);
                } else {
                    commands::install_service(
                        &manager,
                        &sandbox.spec(),
                        &source,
                        "test-build",
                        None,
                    )
                    .unwrap();
                }
                let ready = commands::start(&manager, &sandbox.spec(), WAIT)
                    .unwrap()
                    .ready;
                let rt = support::runtime();
                let client = support::client(&rt, &sandbox.paths());
                (ready, client.welcome().unwrap().identity.host_id)
            })
        })
        .collect();
    let identities: Vec<_> = runs.into_iter().map(|run| run.join().unwrap()).collect();
    assert_eq!(identities[0].1, identities[1].1);
    assert_eq!(identities[0].0.epoch, identities[1].0.epoch);
    assert_eq!(backend.starts(), 1);
    assert!(matches!(
        manager.inspect(&sandbox.spec()).unwrap().service.process,
        ProcessState::Running { pid: Some(_) }
    ));
    commands::stop(&manager, &sandbox.spec(), &Default::default()).unwrap();
}

#[test]
fn read_only_install_failure_keeps_config_and_does_not_register() {
    let sandbox = Sandbox::new();
    let source = bundle(&sandbox);
    let backend = ProcessBackend::new(&sandbox);
    let manager = support::manager(&sandbox, backend.clone());
    let root = sandbox.root.join("install");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o500)).unwrap();
    let result = manager.install(
        &sandbox.spec(),
        &InstallRequest {
            source,
            version: "read-only".into(),
            origin: InstallSource::Desktop,
            auto_start: None,
        },
    );
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(result.is_err());
    assert_eq!(backend.starts(), 0);
    assert!(manager.inspect(&sandbox.spec()).unwrap().manifest.is_none());
    assert_eq!(
        meerkat_host::HostSettings::load(&sandbox.config).unwrap(),
        serde_json::from_str::<meerkat_host::HostSettings>(support::HOST_JSON).unwrap()
    );
}
