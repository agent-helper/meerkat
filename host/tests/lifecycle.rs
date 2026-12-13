//! The management commands with the shared service manager and the standard client: a stop
//! goes through the Host's maintenance lease and waits for the Host to exit by itself; start,
//! restart and upgrade wait until the Host answers; install keeps auto start as asked. The OS
//! supervisor is an in-memory fake or a stand-in that runs `serve` itself — never launchd.

#![cfg(unix)]

mod support;

use meerkat_client::maintenance::{StopError, StopOptions, Stopped, stop_local};
use meerkat_client::{Client, ClientOptions, Endpoint, LocalMaintenance};
use meerkat_host_cli::commands::{self};
use meerkat_protocol::view::{
    ClientOperation, ClientReplyPayload, ProjectOperation, Provider, SessionLocation,
    SessionOperation, SubmittedPrompt,
};
use meerkat_service_manager::testing::FakeBackend;
use meerkat_service_manager::{
    InstallOutcome, MaintenanceControl, MaintenanceError, ProcessState, StartOutcome,
    UpgradeOutcome,
};
use std::time::Duration;
use support::{ProcessBackend, Sandbox, WAIT};

const STOP_WITHIN: Duration = Duration::from_secs(20);

#[test]
fn the_client_side_of_maintenance_stops_one_run_and_finds_the_next() {
    let sandbox = Sandbox::new();
    let served = sandbox.serve();
    let mut control = LocalMaintenance::new(sandbox.paths()).unwrap();
    let before = control.current().unwrap();
    let lease = control.prepare().unwrap();
    assert_eq!(lease.epoch, before.epoch, "bound to this run");
    assert_eq!(lease.ttl, Duration::from_secs(30));
    control.cancel(&lease).unwrap();
    assert!(
        matches!(control.commit(&lease), Err(MaintenanceError::Rejected(_))),
        "a cancelled lease stops nothing"
    );
    let lease = control.prepare().unwrap();
    control.commit(&lease).unwrap();
    let (status, stderr) = served.wait(STOP_WITHIN);
    assert_eq!(
        status.code(),
        Some(0),
        "a committed lease is a clean exit: {stderr}"
    );
    assert!(!sandbox.paths().endpoint.exists());

    let next = sandbox.serve();
    let ready = control.wait_ready(WAIT).unwrap();
    assert_ne!(ready.epoch, before.epoch, "another run");
    next.signal(libc::SIGTERM);
    assert_eq!(next.wait(STOP_WITHIN).0.code(), Some(0));
}

#[test]
fn readiness_gives_up_without_a_host() {
    let sandbox = Sandbox::new();
    let mut control = LocalMaintenance::new(sandbox.paths()).unwrap();
    assert!(matches!(
        control.current(),
        Err(MaintenanceError::Unavailable(_))
    ));
    assert!(matches!(
        control.wait_ready(Duration::from_millis(300)),
        Err(MaintenanceError::Unavailable(_))
    ));
}

#[test]
fn stop_takes_a_lease_and_waits_for_a_foreground_host_to_exit() {
    let sandbox = Sandbox::new();
    let backend = FakeBackend::new();
    let manager = support::manager(&sandbox, backend.clone());
    let served = sandbox.serve();
    let stopped = commands::stop(&manager, &sandbox.spec(), &StopOptions::default()).unwrap();
    assert!(matches!(stopped, Stopped::ByLease { .. }), "{stopped:?}");
    // The stop returned once the Host released its instance.
    assert!(
        meerkat_service_manager::InstanceGuard::acquire(&sandbox.paths())
            .unwrap()
            .is_some()
    );
    let (status, _) = served.wait(Duration::from_secs(2));
    assert_eq!(status.code(), Some(0));
    assert!(
        backend.calls().iter().all(|call| !matches!(
            call,
            meerkat_service_manager::testing::BackendCall::Stop { .. }
        )),
        "no OS stop for a Host the service does not run"
    );
}

#[test]
fn nothing_to_stop_without_a_host_or_a_service() {
    let sandbox = Sandbox::new();
    let manager = support::manager(&sandbox, FakeBackend::new());
    assert_eq!(
        commands::stop(&manager, &sandbox.spec(), &StopOptions::default()).unwrap(),
        Stopped::NotRunning
    );
}

#[test]
fn status_reports_the_service_and_the_running_host() {
    let sandbox = Sandbox::new();
    let manager = support::manager(&sandbox, FakeBackend::new());
    let served = sandbox.serve();
    let status = commands::status(&manager, &sandbox.spec()).unwrap();
    assert_eq!(status.instance.paths.config_dir, sandbox.config);
    assert!(status.instance.manifest.is_none(), "not installed");
    assert_eq!(status.instance.service.process, ProcessState::NotLoaded);
    let host = status.host.expect("the Host answers");
    assert!(!host.remote.enabled, "local only");
    assert!(host.settings_error.is_none());
    served.signal(libc::SIGTERM);
    served.wait(STOP_WITHIN);
    let status = commands::status(&manager, &sandbox.spec()).unwrap();
    assert!(status.host.is_err(), "not running");
}

fn program(sandbox: &Sandbox) -> std::path::PathBuf {
    // A copy, so the installed program stays independent of the build's binary.
    let path = sandbox.root.join("meerkat-host");
    std::fs::copy(support::EXE, &path).unwrap();
    path
}

/// Another build of the Host: runs the same program, with other contents.
fn rebuilt_program(sandbox: &Sandbox, build: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = sandbox.root.join(build);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("meerkat-host");
    let script = format!("#!/bin/sh\n# {build}\nexec '{}' \"$@\"\n", support::EXE);
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[test]
fn install_service_registers_the_program_with_auto_start_as_asked() {
    let sandbox = Sandbox::new();
    let backend = FakeBackend::new();
    let manager = support::manager(&sandbox, backend.clone());
    let source = program(&sandbox);
    let installed =
        commands::install_service(&manager, &sandbox.spec(), &source, "1.0.0", Some(true)).unwrap();
    let InstallOutcome::Installed {
        manifest, program, ..
    } = &installed.outcome
    else {
        panic!("{installed:?}");
    };
    assert!(manifest.auto_start);
    assert_ne!(program.executable, source, "a stable copy is registered");
    let definition = backend.definition(&manifest.instance_key).unwrap();
    assert!(definition.auto_start);
    // Installing the same version again only changes auto start.
    let again = commands::install_service(&manager, &sandbox.spec(), &source, "1.0.0", Some(false))
        .unwrap();
    assert!(matches!(
        again.outcome,
        InstallOutcome::AlreadyInstalled { .. }
    ));
    assert_eq!(again.auto_start.map(|a| a.current), Some(false));
    let status = manager.inspect(&sandbox.spec()).unwrap();
    assert!(!status.service.auto_start);
    assert!(!status.manifest.unwrap().auto_start);
}

#[test]
fn setup_starts_the_service_and_keeps_preferences_on_repeat_install() {
    let sandbox = Sandbox::new();
    let backend = ProcessBackend::new(&sandbox);
    let manager = support::manager(&sandbox, backend.clone());
    let spec = sandbox.spec();
    let source = program(&sandbox);
    let first = commands::setup(&manager, &spec, &source, "1.0.0", WAIT).unwrap();
    assert!(manager.inspect(&spec).unwrap().manifest.unwrap().auto_start);
    commands::set_auto_start(&manager, &spec, false).unwrap();
    let again = commands::setup(&manager, &spec, &source, "1.0.0", WAIT).unwrap();
    assert_eq!(first.ready.epoch, again.ready.epoch);
    assert!(!manager.inspect(&spec).unwrap().manifest.unwrap().auto_start);
    commands::stop(&manager, &spec, &StopOptions::default()).unwrap();
}

#[test]
fn auto_start_command_toggles_and_reports_previous() {
    let sandbox = Sandbox::new();
    let backend = FakeBackend::new();
    let manager = support::manager(&sandbox, backend.clone());
    let spec = sandbox.spec();
    let error = commands::set_auto_start(&manager, &spec, true).unwrap_err();
    assert!(
        matches!(error, commands::CommandError::NotInstalled(_)),
        "{error:?}"
    );
    let source = program(&sandbox);
    commands::install_service(&manager, &spec, &source, "1.0.0", None).unwrap();
    let on = commands::set_auto_start(&manager, &spec, true).unwrap();
    assert!(!on.previous && on.current);
    assert!(manager.inspect(&spec).unwrap().manifest.unwrap().auto_start);
    let off = commands::set_auto_start(&manager, &spec, false).unwrap();
    assert!(off.previous && !off.current);
    assert!(!manager.inspect(&spec).unwrap().service.auto_start);
}

#[test]
fn start_restart_and_stop_a_service_that_runs_serve() {
    let sandbox = Sandbox::new();
    let backend = ProcessBackend::new(&sandbox);
    let manager = support::manager(&sandbox, backend.clone());
    let spec = sandbox.spec();
    commands::install_service(&manager, &spec, &program(&sandbox), "1.0.0", None).unwrap();

    let started = commands::start(&manager, &spec, WAIT).unwrap();
    assert!(matches!(started.outcome, StartOutcome::Started { .. }));
    let first = started.ready.epoch;

    let restarted = commands::restart(&manager, &spec, &StopOptions::default(), WAIT).unwrap();
    assert_ne!(restarted.ready.epoch, first, "a new run answers");
    assert_eq!(backend.starts(), 2);

    let stopped = commands::stop(&manager, &spec, &StopOptions::default()).unwrap();
    assert!(matches!(stopped, Stopped::ByLease { .. }), "{stopped:?}");
    let status = manager.inspect(&spec).unwrap();
    assert!(
        !status.service.process.is_running(),
        "{:?}",
        status.service.process
    );
    assert!(commands::status(&manager, &spec).unwrap().host.is_err());
}

#[test]
fn restart_refuses_a_host_the_service_does_not_run() {
    let sandbox = Sandbox::new();
    let manager = support::manager(&sandbox, FakeBackend::new());
    let served = sandbox.serve();
    let error =
        commands::restart(&manager, &sandbox.spec(), &StopOptions::default(), WAIT).unwrap_err();
    assert!(error.to_string().contains("not installed"), "{error}");
    // Still running: refused before anything was asked of the Host.
    assert!(
        support::client(&support::runtime(), &sandbox.paths())
            .welcome()
            .is_some()
    );
    served.signal(libc::SIGTERM);
    served.wait(STOP_WITHIN);
}

#[test]
fn upgrade_hands_a_running_service_over_to_the_new_program() {
    let sandbox = Sandbox::new();
    let backend = ProcessBackend::new(&sandbox);
    let manager = support::manager(&sandbox, backend.clone());
    let spec = sandbox.spec();
    let source = program(&sandbox);
    commands::install_service(&manager, &spec, &source, "1.0.0", None).unwrap();
    let before = commands::start(&manager, &spec, WAIT).unwrap().ready;
    let key = manager.inspect(&spec).unwrap().paths.key;
    let old = backend.executable(&key).unwrap();

    // The same program under another version is the installed one.
    assert!(matches!(
        commands::upgrade(&manager, &spec, &source, "1.0.1").unwrap(),
        UpgradeOutcome::AlreadyCurrent { .. }
    ));
    let rebuilt = rebuilt_program(&sandbox, "build-2");
    match commands::upgrade(&manager, &spec, &rebuilt, "1.0.1").unwrap() {
        UpgradeOutcome::Upgraded { from, to, ready } => {
            assert_eq!((from.as_str(), to.as_str()), ("1.0.0", "1.0.1"));
            assert_ne!(ready.epoch, before.epoch);
        }
        other => panic!("{other:?}"),
    }
    let new = backend.executable(&key).unwrap();
    assert_eq!(new, old, "the registered path stays the same");
    assert!(
        std::fs::read_to_string(&new).unwrap().contains("build-2"),
        "the service now runs the new program"
    );
    commands::stop(&manager, &spec, &StopOptions::default()).unwrap();
}

/// A Host with one turn waiting for an approval (the fake Codex asks on every turn).
fn busy_host(sandbox: &Sandbox, project: &std::path::Path) -> (support::Served, Client) {
    std::fs::write(project.join("mode"), "approval").unwrap();
    let codex = support::fake_codex(&sandbox.root);
    let mut settings = meerkat_host::HostSettings::load(&sandbox.config).unwrap();
    settings.runtime_paths.codex = Some(codex);
    settings.save(&sandbox.config).unwrap();
    let served = sandbox.serve();
    let path = project.canonicalize().unwrap().to_str().unwrap().to_owned();
    let client = support::runtime().block_on(async {
        let client = Client::connect(Endpoint::Local(sandbox.paths()), ClientOptions::default())
            .await
            .unwrap();
        let ClientReplyPayload::Projects(page) = client
            .request(ClientOperation::Projects(ProjectOperation::Read {
                cursor: None,
                limit: 10,
            }))
            .await
            .unwrap()
            .payload
        else {
            panic!("not a project page");
        };
        client
            .request(ClientOperation::Projects(ProjectOperation::Add {
                path: path.clone(),
                name: None,
                expected_revision: page.revision,
            }))
            .await
            .unwrap();
        client
            .request(ClientOperation::Sessions(SessionOperation::Create {
                provider: Provider::Codex,
                location: SessionLocation::Project(path),
                source: None,
                input: SubmittedPrompt {
                    text: "first".into(),
                    attachments: Vec::new(),
                },
                permission: None,
                model: None,
                effort: None,
                worktree: false,
            }))
            .await
            .unwrap();
        client
    });
    (served, client)
}

#[test]
fn stop_local_refuses_busy_and_cancels_when_asked() {
    let sandbox = Sandbox::new();
    // Outside the temp folders, where the Host takes no project.
    let project = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let (served, _client) = busy_host(&sandbox, project.path());
    let manager = support::manager(&sandbox, FakeBackend::new());
    let spec = sandbox.spec();

    // Waiting for an approval is work: neither a plain stop nor a plain lease goes through.
    let mut options = StopOptions::default();
    let refused = stop_local(&manager, &spec, &options).unwrap_err();
    assert!(matches!(refused, StopError::Busy(_)), "{refused:?}");
    let mut plain = LocalMaintenance::new(sandbox.paths()).unwrap();
    assert!(matches!(plain.prepare(), Err(MaintenanceError::Busy(_))));
    // The explicit choice gets the lease, for the lease taker as for the stop.
    let mut cancelling = LocalMaintenance::new(sandbox.paths())
        .unwrap()
        .cancelling_running();
    let lease = cancelling.prepare().unwrap();
    cancelling.cancel(&lease).unwrap();

    options.cancel_running = true;
    let stopped = stop_local(&manager, &spec, &options).unwrap();
    assert!(matches!(stopped, Stopped::ByLease { .. }), "{stopped:?}");
    assert_eq!(served.wait(STOP_WITHIN).0.code(), Some(0));
}
