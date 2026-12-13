//! Opt-in integration verification, excluded from normal builds.
use meerkat_service_manager::{
    ProcessState, ServiceBackend, ServiceDefinition, ServiceError, ServiceId, ServiceStatus,
};
use std::collections::HashMap;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::{path::Path, time::Duration};

/// How the self-test reaches its Host: it installs the development Host
/// ([`crate::host_setup::dev_source`]) itself, then goes through the same bring-up as the
/// app (start it, wait for it), but installed into the test's own config
/// folder and run as this process's child ([`SelfTestHost`]), never as an OS service. Its
/// `serve` inherits this process's environment, so the Agent fixture folders the
/// verification sets (`CODEX_HOME`, `CLAUDE_CONFIG_DIR`) are the ones it reads, and it
/// reads no login shell. `meerkat-host` must be built beside this program.
pub fn host_setup(config_dir: &Path) -> Result<crate::host_setup::SetupEnv, String> {
    use crate::host_setup::{SetupEnv, dev_source, local_connect};
    use meerkat_service_manager::{
        InstallRequest, InstallRoot, InstallSource, InstanceSpec, ServiceManager,
    };
    let source = dev_source().ok_or("no meerkat-host to install for the self-test")?;
    let manager = ServiceManager::new(
        InstallRoot::new(config_dir.join("host-install")),
        Box::new(SelfTestHost::default()),
    );
    let spec = InstanceSpec {
        config_dir: config_dir.to_owned(),
        is_default: false,
    };
    let version = match option_env!("MEERKAT_HOST_BUILD_ID") {
        Some(build) if !build.is_empty() => format!("{}+{build}", env!("CARGO_PKG_VERSION")),
        _ => env!("CARGO_PKG_VERSION").to_owned(),
    };
    manager
        .install(
            &spec,
            &InstallRequest {
                source,
                version,
                origin: InstallSource::Desktop,
                auto_start: None,
            },
        )
        .map_err(|error| format!("Cannot install the Host for the self-test: {error}"))?;
    Ok(SetupEnv {
        manager: Arc::new(manager),
        spec,
        connect: local_connect(Default::default()),
        ready_timeout: Duration::from_secs(10),
        ready_retry: Duration::from_millis(100),
        watch_retry: Duration::from_secs(1),
        launch: true,
        maintenance: crate::host_setup::MaintenanceEnv::local(Default::default()),
        exit_timeout: Duration::from_secs(25),
    })
}

/// A service backend that runs the registered program as this process's child, in the
/// foreground and without a login shell, and stops it (SIGTERM, then waits within the
/// Host's shutdown budget) when dropped: the self-test's Host goes with the desktop. It
/// never relaunches anything and touches no OS service.
#[derive(Default)]
pub struct SelfTestHost {
    state: Mutex<SelfTestServices>,
}

#[derive(Default)]
struct SelfTestServices {
    definitions: HashMap<String, ServiceDefinition>,
    auto_start: HashMap<String, bool>,
    children: HashMap<String, Child>,
    last_exit: HashMap<String, Option<i32>>,
}

impl SelfTestServices {
    fn reap(&mut self, key: &str) {
        if let Some(child) = self.children.get_mut(key)
            && let Ok(Some(status)) = child.try_wait()
        {
            self.last_exit.insert(key.to_owned(), status.code());
            self.children.remove(key);
        }
    }
}

/// Asks `child` to stop as the OS service would, and waits for it; killed if it outlives the
/// Host's shutdown budget.
fn stop_child(mut child: Child) -> Option<i32> {
    #[cfg(unix)]
    // SAFETY: kill has no memory preconditions; the pid is this process's own child.
    unsafe {
        libc::kill(child.id() as i32, libc::SIGTERM);
    }
    #[cfg(not(unix))]
    let _ = child.kill();
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.code(),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20))
            }
            _ => {
                let _ = child.kill();
                return child.wait().ok().and_then(|status| status.code());
            }
        }
    }
}

impl Drop for SelfTestHost {
    fn drop(&mut self) {
        let state = self.state.get_mut().unwrap_or_else(|e| e.into_inner());
        for (_, child) in state.children.drain() {
            stop_child(child);
        }
    }
}

impl ServiceBackend for SelfTestHost {
    fn register(&self, definition: &ServiceDefinition) -> Result<(), ServiceError> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let key = definition.id.key.clone();
        state.auto_start.insert(key.clone(), definition.auto_start);
        state.definitions.insert(key, definition.clone());
        Ok(())
    }

    fn unregister(&self, id: &ServiceId) -> Result<(), ServiceError> {
        self.stop(id)?;
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.definitions.remove(&id.key);
        state.auto_start.remove(&id.key);
        Ok(())
    }

    fn start(&self, id: &ServiceId) -> Result<(), ServiceError> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.reap(&id.key);
        if state.children.contains_key(&id.key) {
            return Ok(());
        }
        let definition = state
            .definitions
            .get(&id.key)
            .ok_or_else(|| ServiceError::NotRegistered(id.key.clone()))?;
        let child = Command::new(&definition.executable)
            .args(definition.arguments())
            .arg("--no-login-env")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .map_err(|error| ServiceError::Backend {
                operation: "start",
                message: error.to_string(),
            })?;
        state.children.insert(id.key.clone(), child);
        Ok(())
    }

    fn stop(&self, id: &ServiceId) -> Result<(), ServiceError> {
        let child = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.children.remove(&id.key)
        };
        if let Some(child) = child {
            let code = stop_child(child);
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.last_exit.insert(id.key.clone(), code);
        }
        Ok(())
    }

    fn status(&self, id: &ServiceId) -> Result<ServiceStatus, ServiceError> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.reap(&id.key);
        let process = match (state.children.get(&id.key), state.last_exit.get(&id.key)) {
            (Some(child), _) => ProcessState::Running {
                pid: Some(child.id()),
            },
            (None, Some(code)) => ProcessState::Stopped { last_exit: *code },
            (None, None) => ProcessState::NotLoaded,
        };
        Ok(ServiceStatus {
            registered: state.definitions.contains_key(&id.key),
            auto_start: state.auto_start.get(&id.key).copied().unwrap_or(false),
            process,
        })
    }

    fn set_auto_start(&self, id: &ServiceId, enabled: bool) -> Result<(), ServiceError> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.auto_start.insert(id.key.clone(), enabled);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// A program standing in for `meerkat-host`: it records its arguments and the `HOME` it
    /// inherited, then waits to be stopped.
    #[cfg(unix)]
    fn stand_in(dir: &std::path::Path) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let program = dir.join("meerkat-host");
        let seen = dir.join("seen");
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\necho \"$* $HOME\" > '{}'\nexec sleep 30\n",
                seen.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        program
    }

    #[cfg(unix)]
    #[test]
    fn the_self_tests_host_is_its_own_child_and_goes_with_it() {
        use meerkat_service_manager::{ServiceBackend, ServiceDefinition, ServiceId};
        let dir = tempfile::tempdir().unwrap();
        let id = ServiceId {
            key: "self-test".into(),
            is_default: false,
        };
        let definition = ServiceDefinition {
            id: id.clone(),
            executable: stand_in(dir.path()),
            config_dir: dir.path().join("config"),
            auto_start: false,
        };
        let backend = SelfTestHost::default();
        assert!(!backend.status(&id).unwrap().registered);
        backend.register(&definition).unwrap();
        backend.start(&id).unwrap();
        let status = backend.status(&id).unwrap();
        let pid = status.process.pid().expect("running");
        // Started again while it runs: the same child.
        backend.start(&id).unwrap();
        assert_eq!(backend.status(&id).unwrap().process.pid(), Some(pid));
        let seen = dir.path().join("seen");
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !seen.exists() {
            assert!(std::time::Instant::now() < deadline, "the child never ran");
            std::thread::sleep(Duration::from_millis(10));
        }
        let line = std::fs::read_to_string(&seen).unwrap();
        assert_eq!(
            line.trim(),
            format!(
                "serve --config-dir {} --no-login-env {}",
                definition.config_dir.display(),
                std::env::var("HOME").unwrap_or_default()
            ),
            "the Host serves in the foreground, in the self-test's environment"
        );
        // Start at login is kept for the manager, never handed to an OS service.
        backend.set_auto_start(&id, true).unwrap();
        assert!(backend.status(&id).unwrap().auto_start);
        // Dropped with the desktop's service manager: the child goes too.
        drop(backend);
        // SAFETY: kill with signal 0 only checks that the process exists.
        assert_ne!(
            unsafe { libc::kill(pid as i32, 0) },
            0,
            "the Host outlived the test"
        );
    }
}
