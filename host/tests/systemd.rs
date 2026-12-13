//! Opt-in Linux system smoke: the real `systemctl --user` with a unique isolated unit,
//! whose config, install and runtime files all live in a temporary directory. Never part
//! of cargo test's default run; the default `meerkat-host.service` is not touched, and
//! lingering is neither read nor changed. Needs a login session with a user manager.
#![cfg(target_os = "linux")]
mod support;

use meerkat_host_cli::commands;
use meerkat_service_manager::{CommandOutput, CommandRunner, SystemRunner};
use meerkat_service_manager::{
    InstallRequest, InstallRoot, InstallSource, ServiceId, ServiceManager, SystemdUserBackend,
    SystemdUserLayout,
};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;
use support::{Sandbox, WAIT};

/// The user manager does not inherit the calling test's environment. Before each reload
/// the unit gets only fixture isolation (sandbox HOME/TMPDIR, no runtime directory, no
/// login shell); restart policy and every manager call are production.
struct IsolatedRunner {
    unit: PathBuf,
    home: PathBuf,
    tmp: PathBuf,
}

impl CommandRunner for IsolatedRunner {
    fn run(&self, program: &Path, args: &[OsString]) -> std::io::Result<CommandOutput> {
        if args.iter().any(|arg| arg == "daemon-reload")
            && let Ok(unit) = std::fs::read_to_string(&self.unit)
            && !unit.contains("--no-login-env")
        {
            let mut patched = String::new();
            for line in unit.lines() {
                patched.push_str(line);
                if line.starts_with("ExecStart=") {
                    patched.push_str(" \"--no-login-env\"");
                }
                patched.push('\n');
                if line == "[Service]" {
                    patched.push_str(&format!(
                        "Environment=\"HOME={}\" \"TMPDIR={}\" \"PATH=/usr/bin:/bin\"\n\
                         UnsetEnvironment=XDG_RUNTIME_DIR XDG_CONFIG_HOME\n",
                        self.home.display(),
                        self.tmp.display()
                    ));
                }
            }
            std::fs::write(&self.unit, patched)?;
        }
        SystemRunner.run(program, args)
    }
}

struct Cleanup<'a> {
    manager: &'a ServiceManager,
    sandbox: &'a Sandbox,
}

impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        let _ = self.manager.uninstall(&self.sandbox.spec());
    }
}

fn process(manager: &ServiceManager, sandbox: &Sandbox) -> meerkat_service_manager::ProcessState {
    manager.inspect(&sandbox.spec()).unwrap().service.process
}

#[test]
#[ignore = "explicit real systemd --user validation; never touches the default service"]
fn isolated_unit_start_auto_start_toggle_stop_and_crash_restart() {
    let sandbox = Sandbox::new();
    let root = InstallRoot::new(sandbox.root.join("install"));
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let unit_dir = dirs::config_dir().unwrap().join("systemd/user");
    let name = SystemdUserBackend::unit_name(&ServiceId::new(&sandbox.paths()));
    let backend = SystemdUserBackend::new(
        SystemdUserLayout {
            uid,
            unit_dir: unit_dir.clone(),
            systemctl: "systemctl".into(),
            loginctl: "loginctl".into(),
        },
        Box::new(IsolatedRunner {
            unit: unit_dir.join(&name),
            home: sandbox.home.clone(),
            tmp: sandbox.tmp.clone(),
        }),
    );
    let manager =
        ServiceManager::new(root, Box::new(backend)).with_runtime_base(sandbox.tmp.clone());
    let _cleanup = Cleanup {
        manager: &manager,
        sandbox: &sandbox,
    };
    let source = std::env::var_os("MEERKAT_TEST_HOST")
        .map(PathBuf::from)
        .unwrap_or_else(|| support::EXE.into());
    manager
        .install(
            &sandbox.spec(),
            &InstallRequest {
                source,
                version: "systemd-smoke".into(),
                origin: InstallSource::Cli,
                auto_start: None,
            },
        )
        .unwrap();
    let wants = unit_dir.join("default.target.wants").join(&name);
    assert!(!wants.exists());
    assert!(!process(&manager, &sandbox).is_running());

    let first = commands::start(&manager, &sandbox.spec(), WAIT)
        .unwrap()
        .ready;
    let first_pid = process(&manager, &sandbox)
        .pid()
        .expect("systemd reports the service PID");
    manager.set_auto_start(&sandbox.spec(), true).unwrap();
    assert!(wants.exists(), "enabled for default.target");
    assert!(manager.inspect(&sandbox.spec()).unwrap().service.auto_start);
    assert_eq!(process(&manager, &sandbox).pid(), Some(first_pid));
    manager.set_auto_start(&sandbox.spec(), false).unwrap();
    assert!(!wants.exists());
    assert_eq!(process(&manager, &sandbox).pid(), Some(first_pid));

    // SAFETY: this PID is our unique service's main process.
    assert_eq!(unsafe { libc::kill(first_pid as i32, libc::SIGKILL) }, 0);
    support::wait_for(
        || {
            process(&manager, &sandbox)
                .pid()
                .is_some_and(|pid| pid != first_pid)
        },
        "systemd to restart after a crash (RestartSec=10)",
    );
    let restarted = commands::start(&manager, &sandbox.spec(), WAIT)
        .unwrap()
        .ready;
    assert_ne!(first.epoch, restarted.epoch);

    // A protocol shutdown exits 0: Restart=on-failure leaves it down.
    commands::stop(&manager, &sandbox.spec(), &Default::default()).unwrap();
    std::thread::sleep(Duration::from_secs(11));
    assert!(!process(&manager, &sandbox).is_running());

    commands::start(&manager, &sandbox.spec(), WAIT).unwrap();
    manager.stop(&sandbox.spec()).unwrap();
    assert!(!process(&manager, &sandbox).is_running());
    std::thread::sleep(Duration::from_secs(11));
    assert!(
        !process(&manager, &sandbox).is_running(),
        "an explicit stop must outlast RestartSec"
    );
    manager.uninstall(&sandbox.spec()).unwrap();
    assert!(!unit_dir.join(&name).exists());
    println!(
        "SYSTEMD_SMOKE_PASS: manual start, enable/disable, crash restart, protocol stop, OS stop; login, lingering and boot start NOT VERIFIED"
    );
}
