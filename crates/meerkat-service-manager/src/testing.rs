//! In-memory OS backend and clock for tests of the manager and its callers (Host CLI,
//! desktop). Nothing here touches launchd or real directories.

use crate::ServiceError;
use crate::backend::{ProcessState, ServiceBackend, ServiceDefinition, ServiceId, ServiceStatus};
use crate::upgrade::Clock;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendOp {
    Register,
    Unregister,
    Start,
    Stop,
    Status,
    SetAutoStart,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackendCall {
    Register {
        key: String,
        executable: PathBuf,
        auto_start: bool,
    },
    Unregister {
        key: String,
    },
    Start {
        key: String,
    },
    Stop {
        key: String,
    },
    Status {
        key: String,
    },
    SetAutoStart {
        key: String,
        enabled: bool,
    },
}

#[derive(Default)]
struct Service {
    definition: Option<ServiceDefinition>,
    auto_start: bool,
    process: Option<ProcessState>,
}

#[derive(Default)]
struct State {
    services: HashMap<String, Service>,
    calls: Vec<BackendCall>,
    /// (operation, matching calls still to let through before failing one).
    failures: Vec<(BackendOp, usize)>,
    next_pid: u32,
}

/// Behaves like a supervisor that loads on start, unloads on stop and keeps a
/// running process on its old program when re-registered. Clones share state.
#[derive(Clone, Default)]
pub struct FakeBackend {
    state: Arc<Mutex<State>>,
}

impl FakeBackend {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn calls(&self) -> Vec<BackendCall> {
        self.lock().calls.clone()
    }

    /// The next call of `op` fails with [`ServiceError::Backend`].
    pub fn fail_next(&self, op: BackendOp) {
        self.fail_call(op, 0);
    }

    /// Lets `skip` calls of `op` succeed, then fails one.
    pub fn fail_call(&self, op: BackendOp, skip: usize) {
        self.lock().failures.push((op, skip));
    }

    pub fn definition(&self, key: &str) -> Option<ServiceDefinition> {
        self.lock()
            .services
            .get(key)
            .and_then(|service| service.definition.clone())
    }

    pub fn status_process(&self, key: &str) -> ProcessState {
        self.lock()
            .services
            .get(key)
            .and_then(|service| service.process)
            .unwrap_or(ProcessState::NotLoaded)
    }

    pub fn pid(&self, key: &str) -> Option<u32> {
        self.status_process(key).pid()
    }

    /// The registration vanished behind the manager's back.
    pub fn forget(&self, key: &str) {
        let mut state = self.lock();
        let service = state.services.entry(key.to_owned()).or_default();
        service.definition = None;
        service.auto_start = false;
    }

    /// The process exited by itself; the job stays loaded.
    pub fn simulate_exit(&self, key: &str, code: i32) {
        self.lock()
            .services
            .entry(key.to_owned())
            .or_default()
            .process = Some(ProcessState::Stopped {
            last_exit: Some(code),
        });
    }

    /// The supervisor relaunched the job (failure restart); returns the new PID.
    pub fn simulate_relaunch(&self, key: &str) -> u32 {
        let mut state = self.lock();
        let pid = state.allocate_pid();
        state.services.entry(key.to_owned()).or_default().process =
            Some(ProcessState::Running { pid: Some(pid) });
        pid
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn enter(
        &self,
        op: BackendOp,
        call: BackendCall,
    ) -> Result<MutexGuard<'_, State>, ServiceError> {
        let mut state = self.lock();
        state.calls.push(call);
        if let Some(index) = state
            .failures
            .iter()
            .position(|(failing, _)| *failing == op)
        {
            if state.failures[index].1 == 0 {
                state.failures.remove(index);
                return Err(ServiceError::Backend {
                    operation: "fake",
                    message: format!("injected {op:?} failure"),
                });
            }
            state.failures[index].1 -= 1;
        }
        Ok(state)
    }
}

impl State {
    fn allocate_pid(&mut self) -> u32 {
        self.next_pid += 1;
        1000 + self.next_pid
    }
}

impl ServiceBackend for FakeBackend {
    fn register(&self, definition: &ServiceDefinition) -> Result<(), ServiceError> {
        let key = definition.id.key.clone();
        let mut state = self.enter(
            BackendOp::Register,
            BackendCall::Register {
                key: key.clone(),
                executable: definition.executable.clone(),
                auto_start: definition.auto_start,
            },
        )?;
        let service = state.services.entry(key).or_default();
        service.definition = Some(definition.clone());
        service.auto_start = definition.auto_start;
        if matches!(service.process, Some(ProcessState::Stopped { .. })) {
            service.process = None;
        }
        Ok(())
    }

    fn unregister(&self, id: &ServiceId) -> Result<(), ServiceError> {
        let mut state = self.enter(
            BackendOp::Unregister,
            BackendCall::Unregister {
                key: id.key.clone(),
            },
        )?;
        state.services.remove(&id.key);
        Ok(())
    }

    fn start(&self, id: &ServiceId) -> Result<(), ServiceError> {
        let mut state = self.enter(
            BackendOp::Start,
            BackendCall::Start {
                key: id.key.clone(),
            },
        )?;
        let registered = state
            .services
            .get(&id.key)
            .is_some_and(|service| service.definition.is_some());
        if !registered {
            return Err(ServiceError::NotRegistered(id.key.clone()));
        }
        let pid = state.allocate_pid();
        let service = state.services.get_mut(&id.key).expect("checked above");
        if !matches!(service.process, Some(ProcessState::Running { .. })) {
            service.process = Some(ProcessState::Running { pid: Some(pid) });
        }
        Ok(())
    }

    fn stop(&self, id: &ServiceId) -> Result<(), ServiceError> {
        let mut state = self.enter(
            BackendOp::Stop,
            BackendCall::Stop {
                key: id.key.clone(),
            },
        )?;
        if let Some(service) = state.services.get_mut(&id.key) {
            service.process = None;
        }
        Ok(())
    }

    fn status(&self, id: &ServiceId) -> Result<ServiceStatus, ServiceError> {
        let state = self.enter(
            BackendOp::Status,
            BackendCall::Status {
                key: id.key.clone(),
            },
        )?;
        Ok(match state.services.get(&id.key) {
            Some(service) => ServiceStatus {
                registered: service.definition.is_some(),
                auto_start: service.auto_start,
                process: service.process.unwrap_or(ProcessState::NotLoaded),
            },
            None => ServiceStatus {
                registered: false,
                auto_start: false,
                process: ProcessState::NotLoaded,
            },
        })
    }

    fn set_auto_start(&self, id: &ServiceId, enabled: bool) -> Result<(), ServiceError> {
        let mut state = self.enter(
            BackendOp::SetAutoStart,
            BackendCall::SetAutoStart {
                key: id.key.clone(),
                enabled,
            },
        )?;
        let service = state.services.entry(id.key.clone()).or_default();
        if enabled && service.definition.is_none() {
            return Err(ServiceError::NotRegistered(id.key.clone()));
        }
        service.auto_start = enabled;
        Ok(())
    }
}

/// A clock that only moves when told to; `sleep` advances it instantly.
pub struct ManualClock {
    start: Instant,
    offset: Mutex<Duration>,
}

impl ManualClock {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
            offset: Mutex::new(Duration::ZERO),
        }
    }

    pub fn advance(&self, by: Duration) {
        *self.offset.lock().unwrap_or_else(|p| p.into_inner()) += by;
    }

    pub fn elapsed(&self) -> Duration {
        *self.offset.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl Default for ManualClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Instant {
        self.start + self.elapsed()
    }

    fn sleep(&self, duration: Duration) {
        self.advance(duration);
    }
}
