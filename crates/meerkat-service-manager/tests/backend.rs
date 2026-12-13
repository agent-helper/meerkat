#![cfg(unix)]

use meerkat_service_manager::testing::{BackendCall, BackendOp, FakeBackend};
use meerkat_service_manager::{
    AutoStartOutcome, CommandOutput, CommandRunner, InstallOutcome, InstallRequest, InstallRoot,
    InstallSource, InstanceGuard, InstancePaths, InstanceSpec, LaunchAgentBackend,
    LaunchAgentLayout, ProcessState, ServiceBackend, ServiceDefinition, ServiceError, ServiceId,
    ServiceManager, StartOutcome, StopOutcome, UninstallOutcome,
};
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

struct Fixture {
    temp: tempfile::TempDir,
    backend: FakeBackend,
    manager: ServiceManager,
    spec: InstanceSpec,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let backend = FakeBackend::new();
        let manager = ServiceManager::new(
            InstallRoot::new(temp.path().join("host")),
            Box::new(backend.clone()),
        )
        .with_runtime_base(temp.path().join("run"));
        let spec = InstanceSpec {
            config_dir: temp.path().join("config"),
            is_default: false,
        };
        Self {
            temp,
            backend,
            manager,
            spec,
        }
    }

    fn source(&self, name: &str, body: &str) -> PathBuf {
        let dir = self.temp.path().join("bundles").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("meerkat-host");
        std::fs::write(&path, format!("#!/bin/sh\necho {body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn request(&self, version: &str) -> InstallRequest {
        InstallRequest {
            source: self.source(version, version),
            version: version.into(),
            origin: InstallSource::Desktop,
            auto_start: None,
        }
    }

    fn paths(&self) -> InstancePaths {
        InstancePaths::resolve_in(&self.spec, &self.temp.path().join("run")).unwrap()
    }

    fn id(&self) -> ServiceId {
        ServiceId::new(&self.paths())
    }

    /// Another instance in the same install root and supervisor.
    fn other(&self) -> InstanceSpec {
        InstanceSpec {
            config_dir: self.temp.path().join("other-config"),
            is_default: false,
        }
    }

    /// What the installed program prints.
    fn installed_body(&self) -> String {
        std::fs::read_to_string(self.temp.path().join("host/bin/meerkat-host")).unwrap()
    }
}

#[test]
fn install_registers_stable_executable_without_starting() {
    let fx = Fixture::new();
    let outcome = fx.manager.install(&fx.spec, &fx.request("1.0.0")).unwrap();
    let InstallOutcome::Installed {
        manifest,
        program,
        previous,
    } = outcome
    else {
        panic!("{outcome:?}");
    };
    assert!(previous.is_none());
    assert_eq!(
        program.executable,
        fx.temp.path().join("host/bin/meerkat-host")
    );
    assert_eq!(program.version, "1.0.0");
    assert_eq!(program.source, InstallSource::Desktop);
    assert!(!manifest.auto_start, "auto start defaults off");
    let def = fx.backend.definition(&fx.id().key).unwrap();
    assert_eq!(def.executable, program.executable);
    assert_eq!(def.config_dir, manifest.config_dir);
    assert!(!def.auto_start);
    assert!(
        !fx.backend
            .calls()
            .iter()
            .any(|call| matches!(call, BackendCall::Start { .. })),
        "install never starts"
    );
    let status = fx.manager.inspect(&fx.spec).unwrap();
    assert_eq!(status.manifest.as_ref(), Some(&manifest));
    assert_eq!(status.program.as_ref(), Some(&program));
    assert!(status.service.registered);
    assert_eq!(status.service.process, ProcessState::NotLoaded);
}

#[test]
fn same_version_install_is_idempotent() {
    let fx = Fixture::new();
    let request = fx.request("1.0.0");
    fx.manager.install(&fx.spec, &request).unwrap();
    fx.manager.start(&fx.spec).unwrap();
    let before = fx.backend.calls().len();
    let outcome = fx.manager.install(&fx.spec, &request).unwrap();
    assert!(
        matches!(outcome, InstallOutcome::AlreadyInstalled { .. }),
        "{outcome:?}"
    );
    let after: Vec<_> = fx.backend.calls().into_iter().skip(before).collect();
    assert!(
        after
            .iter()
            .all(|call| matches!(call, BackendCall::Status { .. })),
        "no re-registration or restart: {after:?}"
    );
}

#[test]
fn same_version_install_repairs_missing_registration() {
    let fx = Fixture::new();
    let request = fx.request("1.0.0");
    fx.manager.install(&fx.spec, &request).unwrap();
    fx.backend.forget(&fx.id().key);
    fx.manager.install(&fx.spec, &request).unwrap();
    assert!(fx.backend.definition(&fx.id().key).is_some());
}

#[test]
fn failed_registration_rolls_back_to_previous_install() {
    let fx = Fixture::new();
    let (first, program) = match fx.manager.install(&fx.spec, &fx.request("1.0.0")).unwrap() {
        InstallOutcome::Installed {
            manifest, program, ..
        } => (manifest, program),
        other => panic!("{other:?}"),
    };
    fx.backend.fail_next(BackendOp::Register);
    let error = fx.manager.install(&fx.spec, &fx.request("2.0.0"));
    assert!(
        matches!(error, Err(ServiceError::Backend { .. })),
        "{error:?}"
    );
    let status = fx.manager.inspect(&fx.spec).unwrap();
    assert_eq!(status.manifest.as_ref(), Some(&first), "manifest restored");
    assert_eq!(status.program.as_ref(), Some(&program), "program restored");
    assert!(fx.installed_body().contains("1.0.0"));
    assert_eq!(
        fx.backend.definition(&fx.id().key).unwrap().executable,
        program.executable,
        "registration restored"
    );
}

#[test]
fn failed_first_registration_leaves_nothing_installed() {
    let fx = Fixture::new();
    fx.backend.fail_next(BackendOp::Register);
    assert!(fx.manager.install(&fx.spec, &fx.request("1.0.0")).is_err());
    let status = fx.manager.inspect(&fx.spec).unwrap();
    assert!(status.manifest.is_none());
    assert!(status.program.is_none(), "the new program is removed too");
    assert!(!status.service.registered);
}

#[test]
fn different_version_install_while_running_requires_upgrade() {
    let fx = Fixture::new();
    fx.manager.install(&fx.spec, &fx.request("1.0.0")).unwrap();
    fx.manager.start(&fx.spec).unwrap();
    let error = fx.manager.install(&fx.spec, &fx.request("2.0.0"));
    assert!(
        matches!(error, Err(ServiceError::UpgradeRequired { .. })),
        "{error:?}"
    );
    assert_eq!(
        fx.manager
            .inspect(&fx.spec)
            .unwrap()
            .program
            .unwrap()
            .version,
        "1.0.0"
    );
    assert!(fx.installed_body().contains("1.0.0"));
}

#[test]
fn stopped_service_switches_version_offline() {
    let fx = Fixture::new();
    fx.manager.install(&fx.spec, &fx.request("1.0.0")).unwrap();
    fx.manager.start(&fx.spec).unwrap();
    fx.manager.stop(&fx.spec).unwrap();
    let outcome = fx.manager.install(&fx.spec, &fx.request("2.0.0")).unwrap();
    let InstallOutcome::Installed {
        program, previous, ..
    } = outcome
    else {
        panic!("{outcome:?}");
    };
    assert!(previous.is_some());
    assert_eq!(program.version, "2.0.0");
    assert!(fx.installed_body().contains("2.0.0"));
    assert_eq!(
        fx.backend.definition(&fx.id().key).unwrap().executable,
        program.executable,
        "the registered path stays the same"
    );
}

#[test]
fn a_rebuilt_program_of_the_same_version_replaces_the_installed_one() {
    let fx = Fixture::new();
    fx.manager.install(&fx.spec, &fx.request("1.0.0")).unwrap();
    let rebuilt = InstallRequest {
        source: fx.source("rebuilt", "rebuilt"),
        ..fx.request("1.0.0")
    };
    let outcome = fx.manager.install(&fx.spec, &rebuilt).unwrap();
    assert!(
        matches!(outcome, InstallOutcome::Installed { .. }),
        "{outcome:?}"
    );
    assert!(fx.installed_body().contains("rebuilt"));
}

#[test]
fn every_instance_runs_the_one_installed_program() {
    let fx = Fixture::new();
    fx.manager.install(&fx.spec, &fx.request("1.0.0")).unwrap();
    let outcome = fx
        .manager
        .install(&fx.other(), &fx.request("1.0.0"))
        .unwrap();
    assert!(
        matches!(outcome, InstallOutcome::Installed { .. }),
        "the other instance is registered: {outcome:?}"
    );
    let other = InstancePaths::resolve_in(&fx.other(), &fx.temp.path().join("run")).unwrap();
    assert_eq!(
        fx.backend.definition(&other.key).unwrap().executable,
        fx.backend.definition(&fx.id().key).unwrap().executable
    );
}

#[test]
fn replacing_the_program_is_refused_while_another_instance_runs_it() {
    let fx = Fixture::new();
    fx.manager
        .install(&fx.other(), &fx.request("1.0.0"))
        .unwrap();
    fx.manager.start(&fx.other()).unwrap();
    let other = InstancePaths::resolve_in(&fx.other(), &fx.temp.path().join("run")).unwrap();

    let error = fx.manager.install(&fx.spec, &fx.request("2.0.0"));
    assert!(
        matches!(&error, Err(ServiceError::ProgramInUse(running)) if *running == [other.config_dir.clone()]),
        "{error:?}"
    );
    assert!(fx.installed_body().contains("1.0.0"));
    assert!(fx.manager.inspect(&fx.spec).unwrap().manifest.is_none());

    fx.manager.stop(&fx.other()).unwrap();
    fx.manager.install(&fx.spec, &fx.request("2.0.0")).unwrap();
    assert!(fx.installed_body().contains("2.0.0"));
}

#[test]
fn reinstall_keeps_auto_start_unless_requested() {
    let fx = Fixture::new();
    fx.manager.install(&fx.spec, &fx.request("1.0.0")).unwrap();
    fx.manager.set_auto_start(&fx.spec, true).unwrap();
    let outcome = fx.manager.install(&fx.spec, &fx.request("2.0.0")).unwrap();
    let InstallOutcome::Installed { manifest, .. } = outcome else {
        panic!("{outcome:?}");
    };
    assert!(manifest.auto_start);
    assert!(fx.backend.definition(&fx.id().key).unwrap().auto_start);
}

#[test]
fn start_and_stop_drive_the_backend() {
    let fx = Fixture::new();
    fx.manager.install(&fx.spec, &fx.request("1.0.0")).unwrap();
    let started = fx.manager.start(&fx.spec).unwrap();
    let StartOutcome::Started { pid: Some(pid) } = started else {
        panic!("{started:?}");
    };
    assert_eq!(
        fx.manager.start(&fx.spec).unwrap(),
        StartOutcome::AlreadyRunning { pid: Some(pid) }
    );
    assert_eq!(fx.manager.stop(&fx.spec).unwrap(), StopOutcome::Stopped);
    assert_eq!(fx.manager.stop(&fx.spec).unwrap(), StopOutcome::NotRunning);
    assert!(
        !fx.manager
            .inspect(&fx.spec)
            .unwrap()
            .service
            .process
            .is_running()
    );
}

#[test]
fn start_requires_install() {
    let fx = Fixture::new();
    let error = fx.manager.start(&fx.spec);
    assert!(
        matches!(error, Err(ServiceError::NotInstalled(_))),
        "{error:?}"
    );
}

#[test]
fn missing_installed_executable_is_an_error_not_a_bundle_fallback() {
    let fx = Fixture::new();
    let request = fx.request("1.0.0");
    let program = match fx.manager.install(&fx.spec, &request).unwrap() {
        InstallOutcome::Installed { program, .. } => program,
        other => panic!("{other:?}"),
    };
    std::fs::remove_file(&program.executable).unwrap();
    let error = fx.manager.start(&fx.spec);
    assert!(
        matches!(&error, Err(ServiceError::ExecutableUnavailable { path, .. }) if *path == program.executable),
        "{error:?}"
    );
    assert!(
        request.source.exists(),
        "bundle copy still there but unused"
    );
    assert!(
        !fx.backend
            .calls()
            .iter()
            .any(|call| matches!(call, BackendCall::Start { .. }))
    );
}

#[test]
fn non_executable_installed_program_is_refused() {
    let fx = Fixture::new();
    let program = match fx.manager.install(&fx.spec, &fx.request("1.0.0")).unwrap() {
        InstallOutcome::Installed { program, .. } => program,
        other => panic!("{other:?}"),
    };
    std::fs::set_permissions(&program.executable, std::fs::Permissions::from_mode(0o644)).unwrap();
    let error = fx.manager.start(&fx.spec);
    assert!(
        matches!(error, Err(ServiceError::ExecutableUnavailable { .. })),
        "{error:?}"
    );
}

#[test]
fn non_executable_source_is_refused_before_staging() {
    let fx = Fixture::new();
    let request = fx.request("1.0.0");
    std::fs::set_permissions(&request.source, std::fs::Permissions::from_mode(0o644)).unwrap();
    let error = fx.manager.install(&fx.spec, &request);
    assert!(
        matches!(error, Err(ServiceError::ExecutableUnavailable { .. })),
        "{error:?}"
    );
    assert!(!fx.temp.path().join("host/bin").exists());
}

#[test]
fn start_refuses_when_another_host_holds_the_instance() {
    let fx = Fixture::new();
    fx.manager.install(&fx.spec, &fx.request("1.0.0")).unwrap();
    let _foreground = InstanceGuard::acquire(&fx.paths()).unwrap().unwrap();
    let error = fx.manager.start(&fx.spec);
    assert!(
        matches!(error, Err(ServiceError::HostRunningOutsideService(_))),
        "{error:?}"
    );
}

#[test]
fn auto_start_is_independent_of_running_state() {
    let fx = Fixture::new();
    fx.manager.install(&fx.spec, &fx.request("1.0.0")).unwrap();
    fx.manager.start(&fx.spec).unwrap();
    let pid = fx.manager.inspect(&fx.spec).unwrap().service.process;
    assert_eq!(
        fx.manager.set_auto_start(&fx.spec, true).unwrap(),
        AutoStartOutcome {
            previous: false,
            current: true
        }
    );
    let status = fx.manager.inspect(&fx.spec).unwrap();
    assert_eq!(
        status.service.process, pid,
        "still the same running process"
    );
    assert!(status.service.auto_start);
    assert!(status.manifest.unwrap().auto_start);

    fx.manager.stop(&fx.spec).unwrap();
    let status = fx.manager.inspect(&fx.spec).unwrap();
    assert!(status.service.auto_start, "stop keeps auto start");
    fx.manager.set_auto_start(&fx.spec, false).unwrap();
    let status = fx.manager.inspect(&fx.spec).unwrap();
    assert!(
        !status.service.process.is_running(),
        "disabling does not start"
    );
    assert!(!status.service.auto_start);
}

#[test]
fn failed_auto_start_change_keeps_manifest() {
    let fx = Fixture::new();
    fx.manager.install(&fx.spec, &fx.request("1.0.0")).unwrap();
    fx.backend.fail_next(BackendOp::SetAutoStart);
    assert!(fx.manager.set_auto_start(&fx.spec, true).is_err());
    assert!(
        !fx.manager
            .inspect(&fx.spec)
            .unwrap()
            .manifest
            .unwrap()
            .auto_start
    );
}

#[test]
fn uninstall_removes_registration_and_manifest_but_keeps_data() {
    let fx = Fixture::new();
    fx.manager.install(&fx.spec, &fx.request("1.0.0")).unwrap();
    fx.manager.start(&fx.spec).unwrap();
    let data = fx.spec.config_dir.join("host.sqlite3");
    std::fs::write(&data, "{}").unwrap();
    assert_eq!(
        fx.manager.uninstall(&fx.spec).unwrap(),
        UninstallOutcome::Removed { was_running: true }
    );
    let status = fx.manager.inspect(&fx.spec).unwrap();
    assert!(status.manifest.is_none());
    assert!(!status.service.registered);
    assert!(data.exists(), "Host data kept");
    assert_eq!(
        fx.manager.uninstall(&fx.spec).unwrap(),
        UninstallOutcome::NotInstalled
    );
}

// ---- macOS LaunchAgent backend through an injected command runner ----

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

const NOT_FOUND: i32 = 113;

fn launchd(temp: &Path) -> (LaunchAgentBackend, ScriptedRunner, LaunchAgentLayout) {
    let runner = ScriptedRunner::default();
    let layout = LaunchAgentLayout {
        uid: 501,
        definitions_dir: temp.join("services"),
        launch_agents_dir: temp.join("LaunchAgents"),
        launchctl: PathBuf::from("/bin/launchctl"),
    };
    (
        LaunchAgentBackend::new(layout.clone(), Box::new(runner.clone())),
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
        executable: "/Users/me/Library/Application Support/Meerkat/host/bin/meerkat-host".into(),
        config_dir: "/Users/me/Library/Application Support/Meerkat & <Co>".into(),
        auto_start,
    }
}

fn print_running(pid: u32) -> String {
    format!(
        "gui/501/app.meerkat.host = {{\n\tactive count = 1\n\tpath = /x.plist\n\tstate = running\n\n\tprogram = /x\n\tpid = {pid}\n\tlast exit code = (never exited)\n\tevent triggers = {{\n\t\tstate = waiting\n\t\tpid = 9\n\t}}\n}}\n"
    )
}

#[test]
fn labels_are_stable_and_isolated_instances_differ() {
    let default = definition(true, false).id;
    let other = definition(false, false).id;
    assert_eq!(LaunchAgentBackend::label(&default), "app.meerkat.host");
    assert_eq!(
        LaunchAgentBackend::label(&other),
        "app.meerkat.host.0123456789abcdef"
    );
}

#[test]
fn plist_runs_serve_with_failure_restart_policy() {
    let plist = LaunchAgentBackend::plist(&definition(true, false)).unwrap();
    let expected = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>app.meerkat.host</string>
	<key>ProgramArguments</key>
	<array>
		<string>/Users/me/Library/Application Support/Meerkat/host/bin/meerkat-host</string>
		<string>serve</string>
		<string>--config-dir</string>
		<string>/Users/me/Library/Application Support/Meerkat &amp; &lt;Co&gt;</string>
		<string>--supervised</string>
	</array>
	<key>AssociatedBundleIdentifiers</key>
	<array>
		<string>app.meerkat.desktop</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<dict>
		<key>SuccessfulExit</key>
		<false/>
	</dict>
	<key>ThrottleInterval</key>
	<integer>10</integer>
	<key>ExitTimeOut</key>
	<integer>20</integer>
	<key>StandardErrorPath</key>
	<string>/Users/me/Library/Application Support/Meerkat &amp; &lt;Co&gt;/host-stderr.log</string>
</dict>
</plist>
"#;
    assert_eq!(plist, expected);
}

#[test]
fn plist_rejects_control_characters() {
    let mut def = definition(true, false);
    def.config_dir = "/tmp/a\u{1}b".into();
    assert!(matches!(
        LaunchAgentBackend::plist(&def),
        Err(ServiceError::InvalidDefinition(_))
    ));
}

#[test]
fn register_writes_definition_and_auto_start_copy_atomically() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, layout) = launchd(temp.path());
    runner.reply(NOT_FOUND, "");
    backend.register(&definition(true, false)).unwrap();
    let def_path = layout.definitions_dir.join("app.meerkat.host.plist");
    let agent_path = layout.launch_agents_dir.join("app.meerkat.host.plist");
    assert_eq!(
        std::fs::read_to_string(&def_path).unwrap(),
        LaunchAgentBackend::plist(&definition(true, false)).unwrap()
    );
    assert!(
        !agent_path.exists(),
        "auto start off: nothing in LaunchAgents"
    );
    assert_eq!(
        runner.argv(),
        [vec!["/bin/launchctl", "print", "gui/501/app.meerkat.host"]]
    );

    runner.reply(NOT_FOUND, "");
    backend.register(&definition(true, true)).unwrap();
    assert_eq!(
        std::fs::read(&agent_path).unwrap(),
        std::fs::read(&def_path).unwrap()
    );
    let leftovers: Vec<_> = std::fs::read_dir(&layout.launch_agents_dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(leftovers, ["app.meerkat.host.plist"]);
}

#[test]
fn register_reloads_an_idle_loaded_job_but_leaves_a_running_one() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, _) = launchd(temp.path());
    runner.reply(
        0,
        "gui/501/app.meerkat.host = {\n\tstate = not running\n\tlast exit code = 0\n}\n",
    );
    backend.register(&definition(true, false)).unwrap();
    assert_eq!(
        runner.argv()[1],
        ["/bin/launchctl", "bootout", "gui/501/app.meerkat.host"]
    );

    let (backend, runner, _) = launchd(temp.path());
    runner.reply(0, &print_running(42));
    backend.register(&definition(true, false)).unwrap();
    assert_eq!(runner.argv().len(), 1, "running job is not touched");
}

#[test]
fn start_bootstraps_or_kickstarts_with_argument_arrays() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, layout) = launchd(temp.path());
    let id = definition(false, false).id;
    runner.reply(NOT_FOUND, "Could not find service");
    assert!(
        matches!(backend.start(&id), Err(ServiceError::NotRegistered(_))),
        "no definition, nothing to bootstrap"
    );
    let plist = layout
        .definitions_dir
        .join("app.meerkat.host.0123456789abcdef.plist");
    std::fs::create_dir_all(&layout.definitions_dir).unwrap();
    std::fs::write(&plist, "plist").unwrap();

    let (backend, runner, _) = launchd(temp.path());
    runner.reply(NOT_FOUND, "Could not find service");
    backend.start(&id).unwrap();
    assert_eq!(
        runner.argv()[1],
        [
            "/bin/launchctl".to_owned(),
            "bootstrap".into(),
            "gui/501".into(),
            plist.to_string_lossy().into_owned(),
        ]
    );

    let (backend, runner, _) = launchd(temp.path());
    runner.reply(0, "x = {\n\tstate = not running\n\tlast exit code = 0\n}\n");
    backend.start(&id).unwrap();
    assert_eq!(
        runner.argv()[1],
        [
            "/bin/launchctl",
            "kickstart",
            "gui/501/app.meerkat.host.0123456789abcdef"
        ]
    );
}

#[test]
fn stop_boots_out_only_a_loaded_job() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, _) = launchd(temp.path());
    let id = definition(true, false).id;
    runner.reply(0, &print_running(42));
    backend.stop(&id).unwrap();
    assert_eq!(
        runner.argv()[1],
        ["/bin/launchctl", "bootout", "gui/501/app.meerkat.host"]
    );
    let (backend, runner, _) = launchd(temp.path());
    runner.reply(NOT_FOUND, "");
    backend.stop(&id).unwrap();
    assert_eq!(runner.argv().len(), 1);
}

#[test]
fn status_reads_top_level_pid_and_exit_code() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, layout) = launchd(temp.path());
    let id = definition(true, false).id;
    runner.reply(0, &print_running(42));
    let status = backend.status(&id).unwrap();
    assert_eq!(status.process, ProcessState::Running { pid: Some(42) });
    assert!(!status.registered);

    std::fs::create_dir_all(&layout.definitions_dir).unwrap();
    std::fs::write(layout.definitions_dir.join("app.meerkat.host.plist"), "x").unwrap();
    runner.reply(
        0,
        "x = {\n\tstate = not running\n\tlast exit code = 78\n}\n",
    );
    let status = backend.status(&id).unwrap();
    assert_eq!(
        status.process,
        ProcessState::Stopped {
            last_exit: Some(78)
        }
    );
    assert!(status.registered);

    runner.reply(NOT_FOUND, "");
    assert_eq!(
        backend.status(&id).unwrap().process,
        ProcessState::NotLoaded
    );

    runner.reply(5, "boom");
    assert!(matches!(
        backend.status(&id),
        Err(ServiceError::Backend { .. })
    ));
}

#[test]
fn auto_start_toggles_only_the_launch_agents_copy() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, layout) = launchd(temp.path());
    let def = definition(true, false);
    runner.reply(NOT_FOUND, "");
    backend.register(&def).unwrap();
    let before = runner.argv().len();
    backend.set_auto_start(&def.id, true).unwrap();
    let agent = layout.launch_agents_dir.join("app.meerkat.host.plist");
    assert!(agent.exists());
    let text = std::fs::read_to_string(&agent).unwrap();
    assert!(text.contains("SuccessfulExit"));
    backend.set_auto_start(&def.id, false).unwrap();
    assert!(!agent.exists());
    assert_eq!(runner.argv().len(), before, "no launchctl calls");
}

#[test]
fn unregister_boots_out_and_removes_both_plists() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, layout) = launchd(temp.path());
    let def = definition(true, true);
    runner.reply(NOT_FOUND, "");
    backend.register(&def).unwrap();
    runner.reply(0, &print_running(7));
    backend.unregister(&def.id).unwrap();
    assert_eq!(
        runner.argv().last().unwrap(),
        &["/bin/launchctl", "bootout", "gui/501/app.meerkat.host"]
    );
    assert!(
        !layout
            .definitions_dir
            .join("app.meerkat.host.plist")
            .exists()
    );
    assert!(
        !layout
            .launch_agents_dir
            .join("app.meerkat.host.plist")
            .exists()
    );
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
#[test]
fn other_platforms_report_unsupported() {
    assert!(matches!(
        ServiceManager::for_current_user(),
        Err(ServiceError::Unsupported(_))
    ));
}

#[test]
fn service_arguments_mark_the_host_supervised() {
    let arguments = definition(true, false).arguments();
    assert_eq!(arguments.first().map(|a| a.to_str()), Some(Some("serve")));
    assert_eq!(
        arguments.last().map(|a| a.to_str()),
        Some(Some("--supervised")),
        "{arguments:?}"
    );
}

#[test]
fn plist_associates_the_desktop_bundle() {
    let plist = LaunchAgentBackend::plist(&definition(true, false)).unwrap();
    assert!(
        plist.contains(
            "<key>AssociatedBundleIdentifiers</key>\n\t<array>\n\t\t<string>app.meerkat.desktop</string>\n\t</array>"
        ),
        "{plist}"
    );
}
