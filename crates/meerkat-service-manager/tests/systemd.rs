//! Linux systemd user backend through an injected command runner: unit generation, the
//! `systemctl --user` calls and how their output is read. Nothing here runs systemd.
#![cfg(unix)]

use meerkat_service_manager::{
    CommandOutput, CommandRunner, InstallOutcome, InstallRequest, InstallRoot, InstallSource,
    ProcessState, ServiceBackend, ServiceDefinition, ServiceError, ServiceId, ServiceManager,
    SystemdUserBackend, SystemdUserLayout,
};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct ScriptedRunner {
    calls: Arc<Mutex<Vec<Vec<OsString>>>>,
    replies: Arc<Mutex<Vec<CommandOutput>>>,
}

impl ScriptedRunner {
    fn reply(&self, status: i32, stdout: &str) {
        self.replies.lock().unwrap().push(CommandOutput {
            status: Some(status),
            stdout: stdout.into(),
            stderr: String::new(),
        });
    }

    fn fail(&self, status: i32, stderr: &str) {
        self.replies.lock().unwrap().push(CommandOutput {
            status: Some(status),
            stdout: String::new(),
            stderr: stderr.into(),
        });
    }

    fn argv(&self) -> Vec<Vec<String>> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .map(|args| {
                args.iter()
                    .map(|arg| arg.to_string_lossy().into_owned())
                    .collect()
            })
            .collect()
    }
}

impl CommandRunner for ScriptedRunner {
    fn run(&self, program: &Path, args: &[OsString]) -> std::io::Result<CommandOutput> {
        let mut argv = vec![program.as_os_str().to_owned()];
        argv.extend(args.iter().cloned());
        self.calls.lock().unwrap().push(argv);
        let mut replies = self.replies.lock().unwrap();
        Ok(if replies.is_empty() {
            CommandOutput {
                status: Some(0),
                stdout: String::new(),
                stderr: String::new(),
            }
        } else {
            replies.remove(0)
        })
    }
}

const SHOW: &str =
    "--property=LoadState,ActiveState,SubState,MainPID,ExecMainCode,ExecMainStatus,UnitFileState";
const DEFAULT_UNIT: &str = "meerkat-host.service";
const ISOLATED_UNIT: &str = "meerkat-host-0123456789abcdef.service";

fn systemd(temp: &Path) -> (SystemdUserBackend, ScriptedRunner, SystemdUserLayout) {
    let runner = ScriptedRunner::default();
    let layout = SystemdUserLayout {
        uid: 1000,
        unit_dir: temp.join("systemd/user"),
        systemctl: PathBuf::from("/usr/bin/systemctl"),
        loginctl: PathBuf::from("/usr/bin/loginctl"),
    };
    (
        SystemdUserBackend::new(layout.clone(), Box::new(runner.clone())),
        runner,
        layout,
    )
}

fn definition(is_default: bool, auto_start: bool) -> ServiceDefinition {
    ServiceDefinition {
        id: ServiceId {
            key: "0123456789abcdef".into(),
            is_default,
        },
        executable: "/home/me/.local/share/Meerkat/host/bin/meerkat-host".into(),
        config_dir: "/home/me/my configs/Meerkat".into(),
        auto_start,
    }
}

/// `systemctl show` output: properties come back in systemd's order, not the asked one.
fn show(load: &str, active: &str, sub: &str, pid: u32, code: u32, status: i32) -> String {
    format!(
        "MainPID={pid}\nExecMainCode={code}\nExecMainStatus={status}\nLoadState={load}\n\
         ActiveState={active}\nSubState={sub}\nUnitFileState=disabled\n"
    )
}

fn running(pid: u32) -> String {
    show("loaded", "active", "running", pid, 0, 0)
}

fn not_found() -> String {
    "MainPID=0\nExecMainCode=0\nExecMainStatus=0\nLoadState=not-found\nActiveState=inactive\n\
     SubState=dead\nUnitFileState=\n"
        .into()
}

fn systemctl(args: &[&str]) -> Vec<String> {
    std::iter::once("/usr/bin/systemctl")
        .chain(std::iter::once("--user"))
        .chain(args.iter().copied())
        .map(str::to_owned)
        .collect()
}

#[test]
fn unit_names_are_stable_and_isolated_instances_differ() {
    assert_eq!(
        SystemdUserBackend::unit_name(&definition(true, false).id),
        DEFAULT_UNIT
    );
    assert_eq!(
        SystemdUserBackend::unit_name(&definition(false, false).id),
        ISOLATED_UNIT
    );
}

#[test]
fn unit_runs_serve_restarting_only_after_a_failure() {
    let unit = SystemdUserBackend::unit(&definition(true, false)).unwrap();
    let expected = r#"# Written by meerkat-host; install, upgrade and uninstall replace or remove it.
[Unit]
Description=Meerkat Host

[Service]
Type=exec
ExecStart="/home/me/.local/share/Meerkat/host/bin/meerkat-host" "serve" "--config-dir" "/home/me/my configs/Meerkat" "--supervised"
Environment="XDG_CONFIG_HOME=/home/me/my configs"
Restart=on-failure
RestartSec=10
KillMode=mixed
TimeoutStopSec=20

[Install]
WantedBy=default.target
"#;
    assert_eq!(unit, expected);
}

#[test]
fn isolated_unit_names_its_instance_and_keeps_the_environment() {
    let unit = SystemdUserBackend::unit(&definition(false, false)).unwrap();
    assert!(unit.contains("Description=Meerkat Host (0123456789abcdef)\n"));
    assert!(
        !unit.contains("Environment="),
        "only the default instance needs its config home pinned: {unit}"
    );
}

#[test]
fn unit_escapes_quotes_backslashes_specifiers_and_dollars() {
    let mut def = definition(true, false);
    def.executable = "/opt/50% off/meerkat-host".into();
    def.config_dir = "/home/me/$HOME %h \"q\" back\\slash/Meerkat".into();
    let unit = SystemdUserBackend::unit(&def).unwrap();
    assert!(
        unit.contains(
            "ExecStart=\"/opt/50%% off/meerkat-host\" \"serve\" \"--config-dir\" \
             \"/home/me/$$HOME %%h \\\"q\\\" back\\\\slash/Meerkat\" \"--supervised\"\n"
        ),
        "{unit}"
    );
    // Environment= values expand specifiers but never `$`.
    assert!(
        unit.contains(
            "Environment=\"XDG_CONFIG_HOME=/home/me/$HOME %%h \\\"q\\\" back\\\\slash\"\n"
        ),
        "{unit}"
    );
}

#[test]
fn unit_refuses_what_it_cannot_carry() {
    let mut def = definition(true, false);
    def.config_dir = "/tmp/a\nExecStartPre=/bin/evil".into();
    assert!(matches!(
        SystemdUserBackend::unit(&def),
        Err(ServiceError::InvalidDefinition(_))
    ));

    // systemd refuses quotes and backslashes in the program path, and does not expand
    // variables there, so `$$` would stay `$$`.
    for program in [
        "/home/$me/meerkat-host",
        "/home/\"me\"/meerkat-host",
        "/home/it's/meerkat-host",
        "/home/back\\slash/meerkat-host",
    ] {
        let mut def = definition(true, false);
        def.executable = program.into();
        assert!(
            matches!(
                SystemdUserBackend::unit(&def),
                Err(ServiceError::InvalidDefinition(_))
            ),
            "{program}"
        );
    }

    use std::os::unix::ffi::OsStringExt;
    let mut def = definition(true, false);
    def.config_dir = OsString::from_vec(b"/tmp/\xff".to_vec()).into();
    assert!(matches!(
        SystemdUserBackend::unit(&def),
        Err(ServiceError::InvalidDefinition(_))
    ));
}

#[test]
fn register_writes_the_unit_reloads_and_checks_systemd_loaded_it() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, layout) = systemd(temp.path());
    runner.reply(0, ""); // daemon-reload
    runner.reply(0, &show("loaded", "inactive", "dead", 0, 0, 0));
    backend.register(&definition(true, false)).unwrap();
    let path = layout.unit_dir.join(DEFAULT_UNIT);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        SystemdUserBackend::unit(&definition(true, false)).unwrap()
    );
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o644
    );
    assert_eq!(
        runner.argv(),
        [
            systemctl(&["daemon-reload"]),
            systemctl(&["show", SHOW, DEFAULT_UNIT]),
            systemctl(&["disable", DEFAULT_UNIT]),
        ]
    );
    let leftovers: Vec<_> = std::fs::read_dir(&layout.unit_dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(leftovers, [DEFAULT_UNIT], "no temporary file left behind");

    let (backend, runner, _) = systemd(temp.path());
    runner.reply(0, "");
    runner.reply(0, &running(42));
    backend.register(&definition(true, true)).unwrap();
    assert_eq!(
        runner.argv(),
        [
            systemctl(&["daemon-reload"]),
            systemctl(&["show", SHOW, DEFAULT_UNIT]),
            systemctl(&["enable", DEFAULT_UNIT]),
        ],
        "a running Host is not stopped or restarted by registering"
    );
}

#[test]
fn register_reports_a_unit_systemd_does_not_load() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, _) = systemd(temp.path());
    runner.reply(0, "");
    // The manager reads another unit directory (e.g. its XDG_CONFIG_HOME differs).
    runner.reply(0, &not_found());
    let error = backend.register(&definition(true, false));
    assert!(
        matches!(&error, Err(ServiceError::Backend { message, .. }) if message.contains("not-found")),
        "{error:?}"
    );
    assert_eq!(runner.argv().len(), 2, "nothing enabled or disabled");

    let (backend, runner, _) = systemd(temp.path());
    runner.fail(1, "Failed to connect to bus: No medium found");
    let error = backend.register(&definition(true, false));
    assert!(
        matches!(&error, Err(ServiceError::Backend { operation: "daemon-reload", message }) if message.contains("No medium found")),
        "{error:?}"
    );
}

#[test]
fn start_starts_an_idle_unit_and_clears_a_failed_one_first() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, layout) = systemd(temp.path());
    let id = definition(false, false).id;
    runner.reply(0, &not_found());
    assert!(
        matches!(backend.start(&id), Err(ServiceError::NotRegistered(_))),
        "no unit file, nothing to start"
    );
    assert_eq!(runner.argv().len(), 1);
    std::fs::create_dir_all(&layout.unit_dir).unwrap();
    std::fs::write(layout.unit_dir.join(ISOLATED_UNIT), "unit").unwrap();

    let (backend, runner, _) = systemd(temp.path());
    runner.reply(0, &show("loaded", "inactive", "dead", 0, 1, 0));
    backend.start(&id).unwrap();
    assert_eq!(runner.argv()[1], systemctl(&["start", ISOLATED_UNIT]));

    let (backend, runner, _) = systemd(temp.path());
    runner.reply(0, &show("loaded", "failed", "failed", 0, 1, 1));
    backend.start(&id).unwrap();
    assert_eq!(
        runner.argv()[1..],
        [
            systemctl(&["reset-failed", ISOLATED_UNIT]),
            systemctl(&["start", ISOLATED_UNIT]),
        ]
    );

    let (backend, runner, _) = systemd(temp.path());
    runner.reply(0, &running(7));
    backend.start(&id).unwrap();
    assert_eq!(runner.argv().len(), 1, "a running Host is left alone");

    let (backend, runner, _) = systemd(temp.path());
    runner.reply(0, &show("loaded", "inactive", "dead", 0, 0, 0));
    runner.fail(1, "Job for meerkat-host.service failed.");
    assert!(matches!(
        backend.start(&id),
        Err(ServiceError::Backend {
            operation: "start",
            ..
        })
    ));
}

#[test]
fn stop_is_a_systemctl_stop_which_systemd_never_restarts() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, _) = systemd(temp.path());
    let id = definition(true, false).id;
    runner.reply(0, &running(42));
    backend.stop(&id).unwrap();
    assert_eq!(runner.argv()[1], systemctl(&["stop", DEFAULT_UNIT]));

    // Waiting to restart after a failure: stopping cancels the pending restart.
    let (backend, runner, _) = systemd(temp.path());
    runner.reply(0, &show("loaded", "activating", "auto-restart", 0, 1, 1));
    backend.stop(&id).unwrap();
    assert_eq!(runner.argv()[1], systemctl(&["stop", DEFAULT_UNIT]));

    let (backend, runner, _) = systemd(temp.path());
    runner.reply(0, &not_found());
    backend.stop(&id).unwrap();
    assert_eq!(runner.argv().len(), 1, "nothing to stop");

    let unit = SystemdUserBackend::unit(&definition(true, false)).unwrap();
    assert!(unit.contains("\nRestart=on-failure\n"), "{unit}");
    assert!(!unit.contains("Restart=always"), "{unit}");
}

#[test]
fn status_reads_the_process_exit_and_auto_start() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, layout) = systemd(temp.path());
    let id = definition(true, false).id;
    runner.reply(0, &running(42));
    let status = backend.status(&id).unwrap();
    assert_eq!(status.process, ProcessState::Running { pid: Some(42) });
    assert!(!status.registered);
    assert!(!status.auto_start);
    assert_eq!(runner.argv(), [systemctl(&["show", SHOW, DEFAULT_UNIT])]);

    std::fs::create_dir_all(&layout.unit_dir).unwrap();
    std::fs::write(layout.unit_dir.join(DEFAULT_UNIT), "unit").unwrap();
    // A clean exit (the Host's protocol shutdown): code CLD_EXITED, status 0.
    runner.reply(
        0,
        &show("loaded", "inactive", "dead", 0, 1, 0).replace("=disabled", "=enabled"),
    );
    let status = backend.status(&id).unwrap();
    assert_eq!(status.process, ProcessState::Stopped { last_exit: Some(0) });
    assert!(status.registered);
    assert!(status.auto_start);

    runner.reply(0, &show("loaded", "failed", "failed", 0, 1, 78));
    assert_eq!(
        backend.status(&id).unwrap().process,
        ProcessState::Stopped {
            last_exit: Some(78)
        }
    );
    // Killed by SIGKILL (CLD_KILLED): no exit code.
    runner.reply(0, &show("loaded", "activating", "auto-restart", 0, 2, 9));
    assert_eq!(
        backend.status(&id).unwrap().process,
        ProcessState::Stopped { last_exit: None }
    );
    // Never ran since the manager started.
    runner.reply(0, &show("loaded", "inactive", "dead", 0, 0, 0));
    assert_eq!(
        backend.status(&id).unwrap().process,
        ProcessState::Stopped { last_exit: None }
    );
    // Shutting down after SIGTERM: still the same running process.
    runner.reply(0, &show("loaded", "deactivating", "stop-sigterm", 42, 0, 0));
    assert_eq!(
        backend.status(&id).unwrap().process,
        ProcessState::Running { pid: Some(42) }
    );
    runner.reply(0, &not_found());
    assert_eq!(
        backend.status(&id).unwrap().process,
        ProcessState::NotLoaded
    );
    runner.fail(1, "Failed to connect to bus");
    assert!(matches!(
        backend.status(&id),
        Err(ServiceError::Backend { .. })
    ));
}

#[test]
fn auto_start_enables_or_disables_without_touching_the_process() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, layout) = systemd(temp.path());
    let id = definition(true, false).id;
    assert!(matches!(
        backend.set_auto_start(&id, true),
        Err(ServiceError::NotRegistered(_))
    ));
    backend.set_auto_start(&id, false).unwrap();
    assert!(runner.argv().is_empty(), "nothing registered to disable");

    std::fs::create_dir_all(&layout.unit_dir).unwrap();
    std::fs::write(layout.unit_dir.join(DEFAULT_UNIT), "unit").unwrap();
    backend.set_auto_start(&id, true).unwrap();
    backend.set_auto_start(&id, false).unwrap();
    assert_eq!(
        runner.argv(),
        [
            systemctl(&["enable", DEFAULT_UNIT]),
            systemctl(&["disable", DEFAULT_UNIT])
        ]
    );
}

#[test]
fn unregister_stops_disables_and_removes_the_unit() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, layout) = systemd(temp.path());
    let def = definition(true, true);
    runner.reply(0, "");
    runner.reply(0, &running(7));
    backend.register(&def).unwrap();
    let path = layout.unit_dir.join(DEFAULT_UNIT);
    assert!(path.exists());

    let (backend, runner, _) = systemd(temp.path());
    runner.reply(0, &running(7));
    backend.unregister(&def.id).unwrap();
    assert_eq!(
        runner.argv(),
        [
            systemctl(&["show", SHOW, DEFAULT_UNIT]),
            systemctl(&["stop", DEFAULT_UNIT]),
            systemctl(&["disable", DEFAULT_UNIT]),
            systemctl(&["daemon-reload"]),
        ]
    );
    assert!(!path.exists());

    let (backend, runner, _) = systemd(temp.path());
    runner.reply(0, &not_found());
    backend.unregister(&def.id).unwrap();
    assert_eq!(runner.argv().len(), 1, "nothing left to remove");
}

#[test]
fn lingering_is_read_from_logind() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, _) = systemd(temp.path());
    runner.reply(0, "Linger=no\n");
    assert!(!backend.lingering().unwrap());
    runner.reply(0, "Linger=yes\n");
    assert!(backend.lingering().unwrap());
    assert_eq!(
        runner.argv()[0],
        [
            "/usr/bin/loginctl",
            "show-user",
            "1000",
            "--property=Linger"
        ]
    );
    runner.fail(1, "User 1000 is not logged in or lingering.");
    assert!(backend.lingering().is_err());
}

/// The manager drives the backend as on macOS: install registers without starting,
/// a clean exit reads as stopped with code 0 (what upgrade waits for).
#[test]
fn manager_installs_through_the_systemd_backend() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, layout) = systemd(temp.path());
    let manager = ServiceManager::new(
        InstallRoot::new(temp.path().join("host")),
        Box::new(backend),
    )
    .with_runtime_base(temp.path().join("run"));
    let spec = meerkat_service_manager::InstanceSpec {
        config_dir: temp.path().join("config"),
        is_default: false,
    };
    let source = temp.path().join("meerkat-host");
    std::fs::write(&source, "#!/bin/sh\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o755)).unwrap();
    runner.reply(0, &not_found()); // status before install
    runner.reply(0, ""); // daemon-reload
    runner.reply(0, &show("loaded", "inactive", "dead", 0, 0, 0)); // loaded check
    let outcome = manager
        .install(
            &spec,
            &InstallRequest {
                source,
                version: "1.0.0".into(),
                origin: InstallSource::Cli,
                auto_start: None,
            },
        )
        .unwrap();
    let InstallOutcome::Installed { program, .. } = outcome else {
        panic!("{outcome:?}");
    };
    let paths = meerkat_service_manager::InstancePaths::resolve_in(&spec, &temp.path().join("run"))
        .unwrap();
    let unit = std::fs::read_to_string(
        layout
            .unit_dir
            .join(SystemdUserBackend::unit_name(&ServiceId::new(&paths))),
    )
    .unwrap();
    assert!(unit.contains(&format!("ExecStart=\"{}\"", program.executable.display())));
    assert!(
        !runner
            .argv()
            .iter()
            .any(|argv| argv.iter().any(|arg| arg == "start")),
        "install never starts: {:?}",
        runner.argv()
    );
}

#[cfg(target_os = "linux")]
#[test]
fn the_current_user_gets_the_systemd_backend() {
    assert!(ServiceManager::for_current_user().is_ok());
}
