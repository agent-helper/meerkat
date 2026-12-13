//! Opt-in macOS system smoke: a unique label, all files under a temporary directory.
//! Never part of cargo test's default run; no user LaunchAgent is changed.
#![cfg(target_os = "macos")]
mod support;

use meerkat_host_cli::commands;
use meerkat_service_manager::{CommandOutput, CommandRunner, SystemRunner};
use meerkat_service_manager::{
    InstallRequest, InstallRoot, InstallSource, ServiceId, ServiceManager,
};
use meerkat_service_manager::{LaunchAgentBackend, LaunchAgentLayout};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;
use support::{Sandbox, WAIT};

// launchd does not inherit the calling test's environment. Add only fixture isolation
// and no-login-env before bootstrap; lifecycle policy and manager calls are production.
struct IsolatedRunner {
    home: PathBuf,
    tmp: PathBuf,
}
impl CommandRunner for IsolatedRunner {
    fn run(&self, program: &Path, args: &[OsString]) -> std::io::Result<CommandOutput> {
        if args.first().is_some_and(|arg| arg == "bootstrap") {
            let file = Path::new(&args[2]);
            let plist = std::fs::read_to_string(file)?;
            if plist.contains("<string>--no-login-env</string>") {
                return SystemRunner.run(program, args);
            }
            let plist = plist.replacen(
                "\t</array>",
                "\t\t<string>--no-login-env</string>\n\t</array>",
                1,
            );
            let fixture = format!(
                "<key>EnvironmentVariables</key><dict><key>HOME</key><string>{}</string><key>TMPDIR</key><string>{}</string><key>PATH</key><string>/usr/bin:/bin</string></dict>\n",
                self.home.display(),
                self.tmp.display()
            );
            let plist = plist.replacen("</dict>\n</plist>", &(fixture + "</dict>\n</plist>"), 1);
            std::fs::write(file, plist)?;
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

#[test]
#[ignore = "explicit real launchd validation; never touches the default service"]
fn isolated_launchagent_start_login_toggle_stop_and_crash_restart() {
    let sandbox = Sandbox::new();
    let root = InstallRoot::new(sandbox.root.join("install"));
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let login = sandbox.root.join("LaunchAgents");
    let backend = LaunchAgentBackend::new(
        LaunchAgentLayout {
            uid,
            definitions_dir: root.path().join("services"),
            launch_agents_dir: login.clone(),
            launchctl: "/bin/launchctl".into(),
        },
        Box::new(IsolatedRunner {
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
                version: "launchd-smoke".into(),
                origin: InstallSource::Desktop,
                auto_start: None,
            },
        )
        .unwrap();
    let label = LaunchAgentBackend::label(&ServiceId::new(&sandbox.paths()));
    let login_plist = login.join(format!("{label}.plist"));
    assert!(!login_plist.exists());
    assert!(
        !manager
            .inspect(&sandbox.spec())
            .unwrap()
            .service
            .process
            .is_running()
    );
    let first = commands::start(&manager, &sandbox.spec(), WAIT)
        .unwrap()
        .ready;
    let first_pid = manager
        .inspect(&sandbox.spec())
        .unwrap()
        .service
        .process
        .pid()
        .expect("launchd reports the service PID");
    manager.set_auto_start(&sandbox.spec(), true).unwrap();
    assert!(login_plist.exists());
    assert_eq!(
        manager
            .inspect(&sandbox.spec())
            .unwrap()
            .service
            .process
            .pid(),
        Some(first_pid)
    );
    manager.set_auto_start(&sandbox.spec(), false).unwrap();
    assert!(!login_plist.exists());
    assert_eq!(
        manager
            .inspect(&sandbox.spec())
            .unwrap()
            .service
            .process
            .pid(),
        Some(first_pid)
    );
    // SAFETY: this PID was returned by our unique service's protocol handshake.
    assert_eq!(unsafe { libc::kill(first_pid as i32, libc::SIGKILL) }, 0);
    support::wait_for(
        || {
            manager
                .inspect(&sandbox.spec())
                .unwrap()
                .service
                .process
                .pid()
                .is_some_and(|pid| pid != first_pid)
        },
        "launchd to restart after a crash",
    );
    let restarted = commands::start(&manager, &sandbox.spec(), WAIT)
        .unwrap()
        .ready;
    assert_ne!(first.epoch, restarted.epoch);
    commands::stop(&manager, &sandbox.spec(), &Default::default()).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        !manager
            .inspect(&sandbox.spec())
            .unwrap()
            .service
            .process
            .is_running()
    );
    commands::start(&manager, &sandbox.spec(), WAIT).unwrap();
    manager.stop(&sandbox.spec()).unwrap();
    // bootout returns before launchd has necessarily reaped the process.
    support::wait_for(
        || {
            !manager
                .inspect(&sandbox.spec())
                .unwrap()
                .service
                .process
                .is_running()
        },
        "the explicit OS stop to finish",
    );
    std::thread::sleep(Duration::from_secs(11));
    assert!(
        !manager
            .inspect(&sandbox.spec())
            .unwrap()
            .service
            .process
            .is_running(),
        "explicit stop must outlast launchd's restart throttle"
    );
    manager.uninstall(&sandbox.spec()).unwrap();
    assert!(!login_plist.exists());
    println!(
        "LAUNCHAGENT_SMOKE_PASS: manual start, login plist on/off, crash restart, protocol stop, OS stop; actual login restoration NOT VERIFIED"
    );
}

#[test]
#[ignore = "explicit real launchd validation; never touches the default service"]
fn restart_relaunches() {
    use meerkat_protocol::view::{ClientOperation, ClientReplyPayload, MaintenanceOperation};
    let sandbox = Sandbox::new();
    let root = InstallRoot::new(sandbox.root.join("install"));
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let backend = LaunchAgentBackend::new(
        LaunchAgentLayout {
            uid,
            definitions_dir: root.path().join("services"),
            launch_agents_dir: sandbox.root.join("LaunchAgents"),
            launchctl: "/bin/launchctl".into(),
        },
        Box::new(IsolatedRunner {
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
                version: "launchd-smoke".into(),
                origin: InstallSource::Desktop,
                auto_start: None,
            },
        )
        .unwrap();
    let first = commands::start(&manager, &sandbox.spec(), WAIT)
        .unwrap()
        .ready;
    let rt = support::runtime();
    let client = support::client(&rt, &sandbox.paths());
    let prepare = ClientOperation::Maintenance(MaintenanceOperation::PrepareShutdown {
        cancel_running: false,
    });
    let ClientReplyPayload::MaintenanceLease(grant) =
        rt.block_on(client.request(prepare)).unwrap().payload
    else {
        panic!("no lease");
    };
    let lease = grant.lease();
    let epoch = lease.epoch.clone();
    let restart = ClientOperation::Maintenance(MaintenanceOperation::CommitRestart(lease));
    rt.block_on(client.request_for(&epoch, restart)).unwrap();
    // Exit status 75 is a failure to launchd: it starts the Host again, a new run.
    let restarted = commands::start(&manager, &sandbox.spec(), WAIT)
        .unwrap()
        .ready;
    assert_ne!(first.epoch, restarted.epoch);
    manager.stop(&sandbox.spec()).unwrap();
}
