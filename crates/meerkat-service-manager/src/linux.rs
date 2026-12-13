//! Current-user systemd backend: a user unit run by `systemctl --user`.
//!
//! Policy:
//! - `Restart=on-failure`: systemd restarts the Host after a non-zero exit or a crash
//!   signal (after `RestartSec`). A protocol shutdown exits 0 and stays down, and a
//!   `systemctl --user stop` is never followed by a restart. `Restart=always` would undo
//!   the first.
//! - The unit lives where the user manager reads the user's own units,
//!   `$XDG_CONFIG_HOME/systemd/user`; start at login is `systemctl --user enable`
//!   (`WantedBy=default.target`). Without lingering the user manager, and with it the
//!   Host, runs only while the user has a session; enabling lingering is the deployer's
//!   choice (`loginctl enable-linger`), never made here.
//! - `KillMode=mixed`: a stop sends SIGTERM to the Host alone, so it ends the Agents it
//!   runs within its 15 s shutdown budget; whatever is left in the unit's cgroup is
//!   killed afterwards. `TimeoutStopSec=20` gives that budget room before SIGKILL.
//! - Output goes to the journal (`journalctl --user -u <unit>`); the Host also writes
//!   its own log in its config directory.
//!
//! Unit generation compiles on every platform; only the constructor that drives the real
//! `systemctl` is Linux-only.

use crate::backend::{
    CommandOutput, CommandRunner, ProcessState, ServiceBackend, ServiceDefinition, ServiceId,
    ServiceStatus,
};
use crate::macos::{remove_if_present, write_atomic};
use crate::{ServiceError, io};
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

const UNIT: &str = "meerkat-host";
const RESTART_SECS: u32 = 10;
const STOP_TIMEOUT_SECS: u32 = 20;
/// What `status` reads, in one `systemctl show`.
const PROPERTIES: &str =
    "--property=LoadState,ActiveState,SubState,MainPID,ExecMainCode,ExecMainStatus,UnitFileState";
/// `ExecMainCode` of a process that exited by itself (`CLD_EXITED`); then
/// `ExecMainStatus` is its exit code, otherwise a signal number.
const CLD_EXITED: &str = "1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemdUserLayout {
    pub uid: u32,
    /// `$XDG_CONFIG_HOME/systemd/user`, where the user manager loads the user's units.
    pub unit_dir: PathBuf,
    pub systemctl: PathBuf,
    pub loginctl: PathBuf,
}

pub struct SystemdUserBackend {
    layout: SystemdUserLayout,
    runner: Box<dyn CommandRunner>,
}

/// `Name=value` lines from `systemctl show` or `loginctl show-user`.
struct Properties(HashMap<String, String>);

impl Properties {
    fn parse(stdout: &str) -> Self {
        Self(
            stdout
                .lines()
                .filter_map(|line| line.split_once('='))
                .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
                .collect(),
        )
    }

    fn get(&self, name: &str) -> &str {
        self.0.get(name).map_or("", String::as_str)
    }

    fn known(&self) -> bool {
        !matches!(self.get("LoadState"), "not-found" | "")
    }

    fn process(&self) -> ProcessState {
        if !self.known() {
            return ProcessState::NotLoaded;
        }
        let pid = self
            .get("MainPID")
            .parse::<u32>()
            .ok()
            .filter(|pid| *pid > 0);
        // Waiting to be restarted (`activating`/`auto-restart`) has no main process: it is
        // stopped, and a stop cancels the restart.
        if pid.is_some() || self.get("ActiveState") == "active" {
            return ProcessState::Running { pid };
        }
        let last_exit = if self.get("ExecMainCode") == CLD_EXITED {
            self.get("ExecMainStatus").parse().ok()
        } else {
            None
        };
        ProcessState::Stopped { last_exit }
    }
}

impl SystemdUserBackend {
    pub fn new(layout: SystemdUserLayout, runner: Box<dyn CommandRunner>) -> Self {
        Self { layout, runner }
    }

    /// The real `systemctl --user` for the current user, with units in
    /// `$XDG_CONFIG_HOME/systemd/user`.
    #[cfg(target_os = "linux")]
    pub fn for_current_user() -> Result<Self, ServiceError> {
        let config = dirs::config_dir().ok_or(ServiceError::NoUserDirectory("config"))?;
        // SAFETY: getuid has no preconditions and cannot fail.
        let uid = unsafe { libc::getuid() };
        Ok(Self::new(
            SystemdUserLayout {
                uid,
                unit_dir: config.join("systemd").join("user"),
                systemctl: system_tool("systemctl"),
                loginctl: system_tool("loginctl"),
            },
            Box::new(crate::backend::SystemRunner),
        ))
    }

    pub fn unit_name(id: &ServiceId) -> String {
        if id.is_default {
            format!("{UNIT}.service")
        } else {
            format!("{UNIT}-{}.service", id.key)
        }
    }

    pub fn unit(definition: &ServiceDefinition) -> Result<String, ServiceError> {
        let mut command = vec![quoted(&program(definition.executable.as_os_str())?)];
        for arg in definition.arguments() {
            command.push(quoted(&argument(&arg)?));
        }
        let description = if definition.id.is_default {
            "Meerkat Host".to_owned()
        } else {
            // The key is hex: nothing to escape.
            format!("Meerkat Host ({})", definition.id.key)
        };
        let mut out = String::from(
            "# Written by meerkat-host; install, upgrade and uninstall replace or remove it.\n",
        );
        out.push_str(&format!("[Unit]\nDescription={description}\n\n"));
        out.push_str("[Service]\nType=exec\n");
        out.push_str(&format!("ExecStart={}\n", command.join(" ")));
        // The service runs `serve --config-dir <dir>` and is the default instance only if
        // `<dir>` is its own default: pin the config home the installer resolved it under,
        // which the user manager's environment may not share.
        if definition.id.is_default
            && let Some(home) = definition.config_dir.parent()
        {
            let mut assignment = OsString::from("XDG_CONFIG_HOME=");
            assignment.push(home);
            out.push_str(&format!(
                "Environment={}\n",
                quoted(&environment(&assignment)?)
            ));
        }
        out.push_str(&format!(
            "Restart=on-failure\nRestartSec={RESTART_SECS}\nKillMode=mixed\n\
             TimeoutStopSec={STOP_TIMEOUT_SECS}\n\n"
        ));
        out.push_str("[Install]\nWantedBy=default.target\n");
        Ok(out)
    }

    /// Whether logind keeps this user's manager, and so the Host, running without a
    /// session (`loginctl enable-linger`). Read-only: lingering is never changed here.
    pub fn lingering(&self) -> Result<bool, ServiceError> {
        let args = vec![
            OsString::from("show-user"),
            self.layout.uid.to_string().into(),
            "--property=Linger".into(),
        ];
        let output = self
            .runner
            .run(&self.layout.loginctl, &args)
            .map_err(io(format!("Cannot run {}", self.layout.loginctl.display())))?;
        if output.status != Some(0) {
            return Err(failure("loginctl", "show-user", &output));
        }
        Ok(Properties::parse(&output.stdout).get("Linger") == "yes")
    }

    fn unit_path(&self, id: &ServiceId) -> PathBuf {
        self.layout.unit_dir.join(Self::unit_name(id))
    }

    fn systemctl(&self, args: &[&OsStr]) -> Result<CommandOutput, ServiceError> {
        let mut argv = vec![OsString::from("--user")];
        argv.extend(args.iter().map(|arg| arg.to_os_string()));
        self.runner
            .run(&self.layout.systemctl, &argv)
            .map_err(io(format!(
                "Cannot run {}",
                self.layout.systemctl.display()
            )))
    }

    fn checked(&self, operation: &'static str, unit: Option<&str>) -> Result<(), ServiceError> {
        let mut args = vec![OsStr::new(operation)];
        args.extend(unit.map(OsStr::new));
        let output = self.systemctl(&args)?;
        if output.status == Some(0) {
            Ok(())
        } else {
            Err(failure("systemctl --user", operation, &output))
        }
    }

    fn show(&self, id: &ServiceId) -> Result<Properties, ServiceError> {
        let unit = Self::unit_name(id);
        let output = self.systemctl(&[
            OsStr::new("show"),
            OsStr::new(PROPERTIES),
            OsStr::new(&unit),
        ])?;
        match output.status {
            // An unknown unit is shown too, as `LoadState=not-found`.
            Some(0) => Ok(Properties::parse(&output.stdout)),
            _ => Err(failure("systemctl --user", "show", &output)),
        }
    }

    fn set_enabled(&self, id: &ServiceId, enabled: bool) -> Result<(), ServiceError> {
        let unit = Self::unit_name(id);
        self.checked(if enabled { "enable" } else { "disable" }, Some(&unit))
    }
}

impl ServiceBackend for SystemdUserBackend {
    fn register(&self, definition: &ServiceDefinition) -> Result<(), ServiceError> {
        let unit = Self::unit(definition)?;
        let id = &definition.id;
        write_atomic(&self.unit_path(id), unit.as_bytes())?;
        // A running Host keeps its program until it exits; the next start reads this.
        self.checked("daemon-reload", None)?;
        let state = self.show(id)?;
        if state.get("LoadState") != "loaded" {
            return Err(ServiceError::Backend {
                operation: "daemon-reload",
                message: format!(
                    "systemd did not load {} (LoadState={}); the user manager may read its \
                     units from another directory (check XDG_CONFIG_HOME)",
                    self.unit_path(id).display(),
                    state.get("LoadState"),
                ),
            });
        }
        self.set_enabled(id, definition.auto_start)
    }

    fn unregister(&self, id: &ServiceId) -> Result<(), ServiceError> {
        let state = self.show(id)?;
        if state.known() {
            self.checked("stop", Some(&Self::unit_name(id)))?;
        }
        let path = self.unit_path(id);
        if !path.exists() {
            return Ok(());
        }
        if state.known() {
            self.set_enabled(id, false)?;
        }
        remove_if_present(&path)?;
        self.checked("daemon-reload", None)
    }

    fn start(&self, id: &ServiceId) -> Result<(), ServiceError> {
        let state = self.show(id)?;
        if state.process().is_running() {
            return Ok(());
        }
        let unit = Self::unit_name(id);
        if !self.unit_path(id).exists() {
            return Err(ServiceError::NotRegistered(unit));
        }
        // A failed unit may have hit its start limit; an explicit start begins afresh.
        if state.get("ActiveState") == "failed" {
            self.checked("reset-failed", Some(&unit))?;
        }
        // `Type=exec`: returns once the program runs; readiness is the caller's handshake.
        self.checked("start", Some(&unit))
    }

    fn stop(&self, id: &ServiceId) -> Result<(), ServiceError> {
        // SIGTERM to the Host, SIGKILL after TimeoutStopSec; systemd never restarts a unit
        // it stopped on request, and a stop also cancels a pending failure restart.
        if !self.show(id)?.known() {
            return Ok(());
        }
        self.checked("stop", Some(&Self::unit_name(id)))
    }

    fn status(&self, id: &ServiceId) -> Result<ServiceStatus, ServiceError> {
        let state = self.show(id)?;
        Ok(ServiceStatus {
            registered: self.unit_path(id).exists(),
            auto_start: state.get("UnitFileState") == "enabled",
            process: state.process(),
        })
    }

    fn set_auto_start(&self, id: &ServiceId, enabled: bool) -> Result<(), ServiceError> {
        if !self.unit_path(id).exists() {
            return if enabled {
                Err(ServiceError::NotRegistered(Self::unit_name(id)))
            } else {
                Ok(())
            };
        }
        self.set_enabled(id, enabled)
    }
}

/// The first of the usual locations, else the name for a `PATH` lookup.
#[cfg(target_os = "linux")]
fn system_tool(name: &str) -> PathBuf {
    ["/usr/bin", "/bin"]
        .iter()
        .map(|dir| std::path::Path::new(dir).join(name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from(name))
}

fn failure(tool: &str, operation: &'static str, output: &CommandOutput) -> ServiceError {
    let detail = if output.stderr.trim().is_empty() {
        output.stdout.trim()
    } else {
        output.stderr.trim()
    };
    ServiceError::Backend {
        operation,
        message: match output.status {
            Some(code) => format!("{tool} {operation} exited {code}: {detail}"),
            None => format!("{tool} {operation} was terminated: {detail}"),
        },
    }
}

/// Unit files are UTF-8 lines: refuse anything that would end or bend a line.
fn text(value: &OsStr) -> Result<&str, ServiceError> {
    let text = value
        .to_str()
        .ok_or_else(|| ServiceError::InvalidDefinition(format!("{value:?} is not UTF-8")))?;
    if text.chars().any(char::is_control) {
        return Err(ServiceError::InvalidDefinition(format!(
            "{text:?} contains a control character"
        )));
    }
    Ok(text)
}

/// The program path: systemd rejects quotes and backslashes in it and expands no
/// variables there, so only specifiers need escaping.
fn program(value: &OsStr) -> Result<String, ServiceError> {
    let text = text(value)?;
    if text.contains(['"', '\'', '\\', '$']) {
        return Err(ServiceError::InvalidDefinition(format!(
            "systemd cannot run a program whose path contains quotes, backslashes or `$`: {text:?}"
        )));
    }
    Ok(text.replace('%', "%%"))
}

/// A command argument: C escapes inside the quotes, `%%` for a specifier and `$$` for
/// variable expansion.
fn argument(value: &OsStr) -> Result<String, ServiceError> {
    Ok(escape(text(value)?).replace('$', "$$"))
}

/// An `Environment=` assignment: specifiers are expanded there, variables are not.
fn environment(value: &OsStr) -> Result<String, ServiceError> {
    Ok(escape(text(value)?))
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '%' => out.push_str("%%"),
            c => out.push(c),
        }
    }
    out
}

fn quoted(escaped: &str) -> String {
    format!("\"{escaped}\"")
}
