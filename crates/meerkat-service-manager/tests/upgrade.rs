#![cfg(unix)]

use meerkat_service_manager::testing::{BackendCall, BackendOp, FakeBackend, ManualClock};
use meerkat_service_manager::{
    AbortReason, Clock, HostIncarnation, InstallOutcome, InstallRequest, InstallRoot,
    InstallSource, InstanceSpec, MaintenanceControl, MaintenanceError, MaintenanceLease,
    RestoreState, ServiceManager, UpgradeError, UpgradeOptions, UpgradeOutcome,
};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, Debug)]
enum OnCommit {
    ExitNormally,
    ExitAbnormally(i32),
    Relaunch,
    Hang,
    Reject,
    LoseReply,
}

/// Stands in for the Host reached through the client: drives the fake OS backend
/// the way a real Host would react to maintenance requests.
struct ScriptedHost {
    backend: FakeBackend,
    key: String,
    clock: Arc<ManualClock>,
    calls: Vec<&'static str>,
    current: Result<HostIncarnation, MaintenanceError>,
    prepare: Result<MaintenanceLease, MaintenanceError>,
    prepare_takes: Duration,
    on_commit: OnCommit,
    ready: Vec<Result<HostIncarnation, MaintenanceError>>,
}

impl MaintenanceControl for ScriptedHost {
    fn current(&mut self) -> Result<HostIncarnation, MaintenanceError> {
        self.calls.push("current");
        let mut current = self.current.clone()?;
        current.pid = self.backend.pid(&self.key);
        Ok(current)
    }

    fn prepare(&mut self) -> Result<MaintenanceLease, MaintenanceError> {
        self.calls.push("prepare");
        self.clock.advance(self.prepare_takes);
        self.prepare.clone()
    }

    fn cancel(&mut self, _lease: &MaintenanceLease) -> Result<(), MaintenanceError> {
        self.calls.push("cancel");
        Ok(())
    }

    fn commit(&mut self, _lease: &MaintenanceLease) -> Result<(), MaintenanceError> {
        self.calls.push("commit");
        match self.on_commit {
            OnCommit::ExitNormally => self.backend.simulate_exit(&self.key, 0),
            OnCommit::ExitAbnormally(code) => self.backend.simulate_exit(&self.key, code),
            OnCommit::Relaunch => {
                self.backend.simulate_exit(&self.key, 1);
                self.backend.simulate_relaunch(&self.key);
            }
            OnCommit::Hang => {}
            OnCommit::Reject => return Err(MaintenanceError::Rejected("lease expired".into())),
            OnCommit::LoseReply => {
                self.backend.simulate_exit(&self.key, 0);
                return Err(MaintenanceError::Unavailable("connection closed".into()));
            }
        }
        Ok(())
    }

    fn wait_ready(&mut self, _timeout: Duration) -> Result<HostIncarnation, MaintenanceError> {
        self.calls.push("wait_ready");
        let mut ready = if self.ready.is_empty() {
            Ok(incarnation("epoch-new"))
        } else {
            self.ready.remove(0)
        }?;
        ready.pid = self.backend.pid(&self.key);
        Ok(ready)
    }
}

fn incarnation(epoch: &str) -> HostIncarnation {
    HostIncarnation {
        epoch: epoch.into(),
        pid: None,
    }
}

fn lease(epoch: &str) -> MaintenanceLease {
    MaintenanceLease {
        token: "token".into(),
        epoch: epoch.into(),
        generation: 3,
        ttl: Duration::from_secs(30),
    }
}

struct Fixture {
    temp: tempfile::TempDir,
    backend: FakeBackend,
    clock: Arc<ManualClock>,
    manager: ServiceManager,
    spec: InstanceSpec,
    key: String,
    old_executable: PathBuf,
}

impl Fixture {
    /// 1.0.0 installed and running.
    fn running() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let backend = FakeBackend::new();
        let clock = Arc::new(ManualClock::new());
        let manager = ServiceManager::new(
            InstallRoot::new(temp.path().join("host")),
            Box::new(backend.clone()),
        )
        .with_runtime_base(temp.path().join("run"))
        .with_clock(clock.clone());
        let spec = InstanceSpec {
            config_dir: temp.path().join("config"),
            is_default: true,
        };
        let mut fx = Self {
            temp,
            backend,
            clock,
            manager,
            spec,
            key: String::new(),
            old_executable: PathBuf::new(),
        };
        let (manifest, program) = match fx.manager.install(&fx.spec, &fx.request("1.0.0")).unwrap()
        {
            InstallOutcome::Installed {
                manifest, program, ..
            } => (manifest, program),
            other => panic!("{other:?}"),
        };
        fx.key = manifest.instance_key.clone();
        fx.old_executable = program.executable;
        fx.manager.start(&fx.spec).unwrap();
        fx
    }

    fn request(&self, version: &str) -> InstallRequest {
        self.build(version, version)
    }

    /// A build that prints `body`, offered as `version`.
    fn build(&self, version: &str, body: &str) -> InstallRequest {
        let dir = self.temp.path().join("bundles").join(body);
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("meerkat-host");
        std::fs::write(&source, format!("#!/bin/sh\necho {body}\n")).unwrap();
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o755)).unwrap();
        InstallRequest {
            source,
            version: version.into(),
            origin: InstallSource::Cli,
            auto_start: None,
        }
    }

    fn host(&self) -> ScriptedHost {
        ScriptedHost {
            backend: self.backend.clone(),
            key: self.key.clone(),
            clock: self.clock.clone(),
            calls: Vec::new(),
            current: Ok(incarnation("epoch-old")),
            prepare: Ok(lease("epoch-old")),
            prepare_takes: Duration::from_millis(50),
            on_commit: OnCommit::ExitNormally,
            ready: Vec::new(),
        }
    }

    fn upgrade(&self, host: &mut ScriptedHost) -> Result<UpgradeOutcome, UpgradeError> {
        self.manager
            .upgrade(&self.spec, &self.request("2.0.0"), host)
    }

    fn installed_version(&self) -> String {
        self.manager
            .inspect(&self.spec)
            .unwrap()
            .program
            .unwrap()
            .version
    }

    /// What the installed program prints.
    fn installed_body(&self) -> String {
        std::fs::read_to_string(&self.old_executable).unwrap()
    }

    fn registered_executable(&self) -> PathBuf {
        self.backend.definition(&self.key).unwrap().executable
    }

    fn assert_untouched(&self, pid: Option<u32>) {
        assert_eq!(self.installed_version(), "1.0.0");
        assert!(self.installed_body().contains("1.0.0"), "old program back");
        assert_eq!(self.registered_executable(), self.old_executable);
        assert!(!self.temp.path().join("host/bin.previous").exists());
        if let Some(pid) = pid {
            assert_eq!(self.backend.pid(&self.key), Some(pid));
        }
    }

    fn stop_calls(&self) -> usize {
        self.backend
            .calls()
            .iter()
            .filter(|call| matches!(call, BackendCall::Stop { .. }))
            .count()
    }
}

#[test]
fn upgrade_switches_after_normal_exit_and_checks_readiness() {
    let fx = Fixture::running();
    let old_pid = fx.backend.pid(&fx.key).unwrap();
    let mut host = fx.host();
    let outcome = fx.upgrade(&mut host).unwrap();
    assert_eq!(host.calls, ["current", "prepare", "commit", "wait_ready"]);
    let UpgradeOutcome::Upgraded { from, to, ready } = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!((from.as_str(), to.as_str()), ("1.0.0", "2.0.0"));
    assert_eq!(ready.epoch, "epoch-new");
    assert_ne!(ready.pid, Some(old_pid));
    assert_eq!(fx.installed_version(), "2.0.0");
    assert!(fx.installed_body().contains("2.0.0"));
    assert_eq!(
        fx.registered_executable(),
        fx.old_executable,
        "the registered path stays the same"
    );
    assert_eq!(
        fx.stop_calls(),
        0,
        "Host stopped itself; the manager never stops it"
    );
    assert!(
        !fx.temp.path().join("host/bin.previous").exists(),
        "the replaced program is removed once the new one answers"
    );
}

#[test]
fn a_rebuild_under_the_same_version_is_upgraded() {
    let fx = Fixture::running();
    let mut host = fx.host();
    let outcome = fx
        .manager
        .upgrade(&fx.spec, &fx.build("1.0.0", "rebuilt"), &mut host)
        .unwrap();
    let UpgradeOutcome::Upgraded { from, to, .. } = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!((from.as_str(), to.as_str()), ("1.0.0", "1.0.0"));
    assert!(fx.installed_body().contains("rebuilt"));
}

#[test]
fn upgrade_is_refused_while_another_instance_runs_the_program() {
    let fx = Fixture::running();
    let other = InstanceSpec {
        config_dir: fx.temp.path().join("other-config"),
        is_default: false,
    };
    fx.manager.install(&other, &fx.request("1.0.0")).unwrap();
    fx.manager.start(&other).unwrap();
    let mut host = fx.host();
    let error = fx.upgrade(&mut host);
    assert!(
        matches!(
            error,
            Err(UpgradeError::Service(
                meerkat_service_manager::ServiceError::ProgramInUse(_)
            ))
        ),
        "{error:?}"
    );
    assert!(host.calls.is_empty(), "no lease asked for");
    fx.assert_untouched(fx.backend.pid(&fx.key));
}

#[test]
fn same_version_upgrade_does_nothing() {
    let fx = Fixture::running();
    let mut host = fx.host();
    let outcome = fx
        .manager
        .upgrade(&fx.spec, &fx.request("1.0.0"), &mut host)
        .unwrap();
    assert!(
        matches!(outcome, UpgradeOutcome::AlreadyCurrent { .. }),
        "{outcome:?}"
    );
    assert!(host.calls.is_empty());
}

#[test]
fn stopped_service_is_switched_offline_without_a_lease() {
    let fx = Fixture::running();
    fx.manager.stop(&fx.spec).unwrap();
    let mut host = fx.host();
    let outcome = fx.upgrade(&mut host).unwrap();
    assert!(
        matches!(outcome, UpgradeOutcome::SwitchedOffline { .. }),
        "{outcome:?}"
    );
    assert!(host.calls.is_empty());
    assert_eq!(fx.installed_version(), "2.0.0");
    assert!(
        !fx.backend.status_process(&fx.key).is_running(),
        "left stopped"
    );
}

#[test]
fn busy_after_precheck_is_rejected_without_touching_the_service() {
    let fx = Fixture::running();
    let pid = fx.backend.pid(&fx.key);
    let mut host = fx.host();
    // The precheck saw an idle Host; a task arrived before the lease closed admission.
    host.prepare = Err(MaintenanceError::Busy("1 running task".into()));
    let error = fx.upgrade(&mut host);
    assert!(matches!(error, Err(UpgradeError::Busy(_))), "{error:?}");
    assert_eq!(host.calls, ["current", "prepare"]);
    fx.assert_untouched(pid);
    assert_eq!(fx.stop_calls(), 0);
}

#[test]
fn incompatible_protocol_refuses_and_offline_upgrade_works_after_explicit_stop() {
    let fx = Fixture::running();
    let pid = fx.backend.pid(&fx.key);
    let mut host = fx.host();
    host.current = Err(MaintenanceError::Incompatible("protocol 0 < 1".into()));
    let error = fx.upgrade(&mut host);
    assert!(
        matches!(error, Err(UpgradeError::Incompatible(_))),
        "{error:?}"
    );
    assert_eq!(host.calls, ["current"], "no guessed business operations");
    fx.assert_untouched(pid);
    assert_eq!(fx.stop_calls(), 0, "never guess idle and stop");

    fx.manager.stop(&fx.spec).unwrap();
    let outcome = fx.manager.install(&fx.spec, &fx.request("2.0.0")).unwrap();
    assert!(matches!(outcome, InstallOutcome::Installed { .. }));
    assert_eq!(fx.installed_version(), "2.0.0");
}

#[test]
fn incompatible_prepare_also_refuses() {
    let fx = Fixture::running();
    let mut host = fx.host();
    host.prepare = Err(MaintenanceError::Incompatible("no maintenance op".into()));
    let error = fx.upgrade(&mut host);
    assert!(
        matches!(error, Err(UpgradeError::Incompatible(_))),
        "{error:?}"
    );
    fx.assert_untouched(None);
}

#[test]
fn lease_from_another_epoch_is_cancelled() {
    let fx = Fixture::running();
    let mut host = fx.host();
    host.prepare = Ok(lease("epoch-other"));
    let error = fx.upgrade(&mut host);
    assert!(
        matches!(error, Err(UpgradeError::Aborted(AbortReason::EpochChanged))),
        "{error:?}"
    );
    assert_eq!(host.calls, ["current", "prepare", "cancel"]);
    fx.assert_untouched(None);
}

#[test]
fn failure_between_prepare_and_commit_cancels_the_lease() {
    let fx = Fixture::running();
    let mut host = fx.host();
    // First status call is the precheck; the second runs while the lease is held.
    fx.backend.fail_call(BackendOp::Status, 1);
    let error = fx.upgrade(&mut host);
    assert!(
        matches!(error, Err(UpgradeError::Aborted(AbortReason::PreCommit(_)))),
        "{error:?}"
    );
    assert_eq!(host.calls, ["current", "prepare", "cancel"]);
    fx.assert_untouched(None);
}

#[test]
fn lease_close_to_expiry_is_cancelled_not_committed() {
    let fx = Fixture::running();
    let mut host = fx.host();
    host.prepare_takes = Duration::from_secs(29);
    let error = fx.upgrade(&mut host);
    assert!(
        matches!(
            error,
            Err(UpgradeError::Aborted(AbortReason::LeaseExpiring))
        ),
        "{error:?}"
    );
    assert_eq!(host.calls, ["current", "prepare", "cancel"]);
    fx.assert_untouched(None);
}

#[test]
fn rejected_commit_aborts_without_stopping() {
    let fx = Fixture::running();
    let pid = fx.backend.pid(&fx.key);
    let mut host = fx.host();
    host.on_commit = OnCommit::Reject;
    let error = fx.upgrade(&mut host);
    assert!(
        matches!(
            error,
            Err(UpgradeError::Aborted(AbortReason::CommitRejected(_)))
        ),
        "{error:?}"
    );
    fx.assert_untouched(pid);
    assert_eq!(fx.stop_calls(), 0);
}

#[test]
fn lost_commit_reply_still_waits_for_the_exit() {
    let fx = Fixture::running();
    let mut host = fx.host();
    host.on_commit = OnCommit::LoseReply;
    let outcome = fx.upgrade(&mut host).unwrap();
    assert!(
        matches!(outcome, UpgradeOutcome::Upgraded { .. }),
        "{outcome:?}"
    );
}

#[test]
fn abnormal_restart_after_commit_aborts_without_overwriting() {
    let fx = Fixture::running();
    let old_pid = fx.backend.pid(&fx.key).unwrap();
    let mut host = fx.host();
    host.on_commit = OnCommit::Relaunch;
    let error = fx.upgrade(&mut host);
    let Err(UpgradeError::Aborted(AbortReason::HostRestarted { before, after })) = error else {
        panic!("{error:?}");
    };
    assert_eq!(before, Some(old_pid));
    let relaunched = fx.backend.pid(&fx.key);
    assert_eq!(after, relaunched);
    fx.assert_untouched(relaunched);
    assert_eq!(fx.stop_calls(), 0);
}

#[test]
fn abnormal_exit_after_commit_aborts_for_the_supervisor_to_restart() {
    let fx = Fixture::running();
    let mut host = fx.host();
    host.on_commit = OnCommit::ExitAbnormally(70);
    let error = fx.upgrade(&mut host);
    assert!(
        matches!(
            error,
            Err(UpgradeError::Aborted(AbortReason::ExitedAbnormally(Some(
                70
            ))))
        ),
        "{error:?}"
    );
    fx.assert_untouched(None);
}

#[test]
fn host_that_never_exits_times_out_without_being_killed() {
    let fx = Fixture::running();
    let pid = fx.backend.pid(&fx.key);
    let mut host = fx.host();
    host.on_commit = OnCommit::Hang;
    let started = std::time::Instant::now();
    let error = fx.upgrade(&mut host);
    assert!(
        matches!(error, Err(UpgradeError::Aborted(AbortReason::ExitTimeout))),
        "{error:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "fake clock, no real wait"
    );
    assert!(
        fx.clock.elapsed() >= UpgradeOptions::default().exit_timeout,
        "waited the full budget on the fake clock"
    );
    fx.assert_untouched(pid);
    assert_eq!(fx.stop_calls(), 0);
}

#[test]
fn start_failure_after_exit_restores_and_starts_the_old_program() {
    let fx = Fixture::running();
    let mut host = fx.host();
    fx.backend.fail_next(BackendOp::Start);
    let error = fx.upgrade(&mut host);
    let Err(UpgradeError::RolledBack { restore, .. }) = error else {
        panic!("{error:?}");
    };
    assert!(
        matches!(restore, RestoreState::Restored { .. }),
        "{restore:?}"
    );
    fx.assert_untouched(None);
    assert!(
        fx.backend.status_process(&fx.key).is_running(),
        "old Host started again"
    );
}

#[test]
fn registration_failure_after_exit_restores_the_old_program() {
    let fx = Fixture::running();
    let mut host = fx.host();
    fx.backend.fail_next(BackendOp::Register);
    let error = fx.upgrade(&mut host);
    assert!(
        matches!(
            error,
            Err(UpgradeError::RolledBack {
                restore: RestoreState::Restored { .. },
                ..
            })
        ),
        "{error:?}"
    );
    fx.assert_untouched(None);
    assert!(fx.backend.status_process(&fx.key).is_running());
}

#[test]
fn readiness_failure_stops_new_and_restores_old() {
    let fx = Fixture::running();
    let mut host = fx.host();
    host.ready = vec![
        Err(MaintenanceError::Unavailable("no handshake".into())),
        Ok(incarnation("epoch-restored")),
    ];
    let error = fx.upgrade(&mut host);
    let Err(UpgradeError::RolledBack { restore, .. }) = error else {
        panic!("{error:?}");
    };
    let RestoreState::Restored { ready } = restore else {
        panic!("{restore:?}");
    };
    assert_eq!(ready.unwrap().epoch, "epoch-restored");
    assert_eq!(
        host.calls,
        ["current", "prepare", "commit", "wait_ready", "wait_ready"]
    );
    assert_eq!(
        fx.stop_calls(),
        1,
        "only the never-ready new Host is stopped"
    );
    fx.assert_untouched(None);
    assert!(fx.backend.status_process(&fx.key).is_running());
}

#[test]
fn ready_host_with_the_old_epoch_is_not_accepted() {
    let fx = Fixture::running();
    let mut host = fx.host();
    host.ready = vec![
        Ok(incarnation("epoch-old")),
        Ok(incarnation("epoch-restored")),
    ];
    let error = fx.upgrade(&mut host);
    assert!(
        matches!(error, Err(UpgradeError::RolledBack { .. })),
        "{error:?}"
    );
    fx.assert_untouched(None);
}

#[test]
fn foreground_host_without_service_is_not_upgraded() {
    let fx = Fixture::running();
    fx.manager.stop(&fx.spec).unwrap();
    let paths =
        meerkat_service_manager::InstancePaths::resolve_in(&fx.spec, &fx.temp.path().join("run"))
            .unwrap();
    let _serve = meerkat_service_manager::InstanceGuard::acquire(&paths)
        .unwrap()
        .unwrap();
    let mut host = fx.host();
    let error = fx.upgrade(&mut host);
    assert!(
        matches!(
            error,
            Err(UpgradeError::Service(
                meerkat_service_manager::ServiceError::HostRunningOutsideService(_)
            ))
        ),
        "{error:?}"
    );
    assert_eq!(fx.installed_version(), "1.0.0");
}

#[test]
fn manual_clock_sleep_advances_time() {
    let clock = ManualClock::new();
    let start = clock.now();
    clock.sleep(Duration::from_secs(30));
    assert_eq!(clock.now() - start, Duration::from_secs(30));
}
