//! Current-user LaunchAgent backend (`gui/<uid>` domain).
//!
//! Policy:
//! - `KeepAlive = { SuccessfulExit = false }`: launchd relaunches only after a non-zero
//!   exit or a crash signal (after `ThrottleInterval`). A protocol shutdown exits 0 and
//!   stays down; an explicit stop is a `bootout`, which unloads the job so nothing can
//!   relaunch it. `KeepAlive = true` would undo both.
//! - `SuccessfulExit` implies `RunAtLoad` (launchd.plist(5)), so the plist says
//!   `RunAtLoad = true` honestly and start-at-login is decided by *where* the plist lives:
//!   the definition always sits in the private `definitions_dir` (bootstrapped from
//!   there on start); only with auto start on does a byte-identical copy sit in
//!   `~/Library/LaunchAgents`, which launchd loads at login.
//! - `ExitTimeOut = 20` gives the Host's 15 s shutdown budget room before SIGKILL on
//!   `bootout`.

use crate::backend::{
    CommandOutput, CommandRunner, ProcessState, ServiceBackend, ServiceDefinition, ServiceId,
    ServiceStatus,
};
use crate::{ServiceError, io};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

const LABEL: &str = "app.meerkat.host";
/// `launchctl` exit status for an unknown service.
const NOT_FOUND: i32 = 113;
const THROTTLE_SECS: u32 = 10;
const EXIT_TIMEOUT_SECS: u32 = 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchAgentLayout {
    pub uid: u32,
    /// Authoritative plists, outside LaunchAgents so login does not load them.
    pub definitions_dir: PathBuf,
    /// `~/Library/LaunchAgents`: holds a copy only while auto start is on.
    pub launch_agents_dir: PathBuf,
    pub launchctl: PathBuf,
}

pub struct LaunchAgentBackend {
    layout: LaunchAgentLayout,
    runner: Box<dyn CommandRunner>,
}

impl LaunchAgentBackend {
    pub fn new(layout: LaunchAgentLayout, runner: Box<dyn CommandRunner>) -> Self {
        Self { layout, runner }
    }

    /// The real `launchctl` for the current user; definitions go under `install_root`.
    #[cfg(target_os = "macos")]
    pub fn for_current_user(install_root: &Path) -> Result<Self, ServiceError> {
        let home = dirs::home_dir().ok_or(ServiceError::NoUserDirectory("home"))?;
        // SAFETY: getuid has no preconditions and cannot fail.
        let uid = unsafe { libc::getuid() };
        Ok(Self::new(
            LaunchAgentLayout {
                uid,
                definitions_dir: install_root.join("services"),
                launch_agents_dir: home.join("Library").join("LaunchAgents"),
                launchctl: PathBuf::from("/bin/launchctl"),
            },
            Box::new(crate::backend::SystemRunner),
        ))
    }

    pub fn label(id: &ServiceId) -> String {
        if id.is_default {
            LABEL.to_owned()
        } else {
            format!("{LABEL}.{}", id.key)
        }
    }

    pub fn plist(definition: &ServiceDefinition) -> Result<String, ServiceError> {
        let mut program = vec![xml_text(definition.executable.as_os_str())?];
        for arg in definition.arguments() {
            program.push(xml_text(&arg)?);
        }
        let stderr = xml_text(definition.config_dir.join("host-stderr.log").as_os_str())?;
        let label = Self::label(&definition.id);
        let mut out = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\">\n<dict>\n",
        );
        out.push_str(&format!("\t<key>Label</key>\n\t<string>{label}</string>\n"));
        out.push_str("\t<key>ProgramArguments</key>\n\t<array>\n");
        for arg in program {
            out.push_str(&format!("\t\t<string>{arg}</string>\n"));
        }
        out.push_str("\t</array>\n");
        // Login Items lists the Host under Meerkat's name instead of the developer's.
        out.push_str(
            "\t<key>AssociatedBundleIdentifiers</key>\n\t<array>\n\t\t<string>app.meerkat.desktop</string>\n\t</array>\n",
        );
        out.push_str("\t<key>RunAtLoad</key>\n\t<true/>\n");
        out.push_str(
            "\t<key>KeepAlive</key>\n\t<dict>\n\t\t<key>SuccessfulExit</key>\n\t\t<false/>\n\t</dict>\n",
        );
        out.push_str(&format!(
            "\t<key>ThrottleInterval</key>\n\t<integer>{THROTTLE_SECS}</integer>\n"
        ));
        out.push_str(&format!(
            "\t<key>ExitTimeOut</key>\n\t<integer>{EXIT_TIMEOUT_SECS}</integer>\n"
        ));
        out.push_str(&format!(
            "\t<key>StandardErrorPath</key>\n\t<string>{stderr}</string>\n"
        ));
        out.push_str("</dict>\n</plist>\n");
        Ok(out)
    }

    fn definition_path(&self, id: &ServiceId) -> PathBuf {
        self.layout
            .definitions_dir
            .join(format!("{}.plist", Self::label(id)))
    }

    fn agent_path(&self, id: &ServiceId) -> PathBuf {
        self.layout
            .launch_agents_dir
            .join(format!("{}.plist", Self::label(id)))
    }

    fn domain(&self) -> String {
        format!("gui/{}", self.layout.uid)
    }

    fn target(&self, id: &ServiceId) -> String {
        format!("{}/{}", self.domain(), Self::label(id))
    }

    fn launchctl(&self, args: Vec<OsString>) -> Result<CommandOutput, ServiceError> {
        self.runner
            .run(&self.layout.launchctl, &args)
            .map_err(io(format!(
                "Cannot run {}",
                self.layout.launchctl.display()
            )))
    }

    fn checked(&self, operation: &'static str, args: Vec<OsString>) -> Result<(), ServiceError> {
        let output = self.launchctl(args)?;
        if output.status == Some(0) {
            Ok(())
        } else {
            Err(failure(operation, &output))
        }
    }

    fn process(&self, id: &ServiceId) -> Result<ProcessState, ServiceError> {
        let output = self.launchctl(vec!["print".into(), self.target(id).into()])?;
        match output.status {
            Some(0) => Ok(parse_print(&output.stdout)),
            Some(NOT_FOUND) => Ok(ProcessState::NotLoaded),
            _ => Err(failure("print", &output)),
        }
    }

    fn bootout(&self, id: &ServiceId) -> Result<(), ServiceError> {
        self.checked("bootout", vec!["bootout".into(), self.target(id).into()])
    }
}

impl ServiceBackend for LaunchAgentBackend {
    fn register(&self, definition: &ServiceDefinition) -> Result<(), ServiceError> {
        let plist = Self::plist(definition)?;
        let id = &definition.id;
        let process = self.process(id)?;
        write_atomic(&self.definition_path(id), plist.as_bytes())?;
        if definition.auto_start {
            write_atomic(&self.agent_path(id), plist.as_bytes())?;
        } else {
            remove_if_present(&self.agent_path(id))?;
        }
        // launchd keeps the loaded copy; an idle job is unloaded so the next start
        // bootstraps the new file. A running job keeps its program until it exits.
        if matches!(process, ProcessState::Stopped { .. }) {
            self.bootout(id)?;
        }
        Ok(())
    }

    fn unregister(&self, id: &ServiceId) -> Result<(), ServiceError> {
        if self.process(id)? != ProcessState::NotLoaded {
            self.bootout(id)?;
        }
        remove_if_present(&self.agent_path(id))?;
        remove_if_present(&self.definition_path(id))
    }

    fn start(&self, id: &ServiceId) -> Result<(), ServiceError> {
        match self.process(id)? {
            ProcessState::Running { .. } => Ok(()),
            // RunAtLoad (implied by SuccessfulExit) starts it on bootstrap.
            ProcessState::NotLoaded => {
                let path = self.definition_path(id);
                if !path.exists() {
                    return Err(ServiceError::NotRegistered(Self::label(id)));
                }
                self.checked(
                    "bootstrap",
                    vec!["bootstrap".into(), self.domain().into(), path.into()],
                )
            }
            ProcessState::Stopped { .. } => self.checked(
                "kickstart",
                vec!["kickstart".into(), self.target(id).into()],
            ),
        }
    }

    fn stop(&self, id: &ServiceId) -> Result<(), ServiceError> {
        // bootout sends SIGTERM, waits ExitTimeOut, and unloads: no KeepAlive relaunch.
        match self.process(id)? {
            ProcessState::NotLoaded => Ok(()),
            _ => self.bootout(id),
        }
    }

    fn status(&self, id: &ServiceId) -> Result<ServiceStatus, ServiceError> {
        Ok(ServiceStatus {
            registered: self.definition_path(id).exists(),
            auto_start: self.agent_path(id).exists(),
            process: self.process(id)?,
        })
    }

    fn set_auto_start(&self, id: &ServiceId, enabled: bool) -> Result<(), ServiceError> {
        let agent = self.agent_path(id);
        if !enabled {
            return remove_if_present(&agent);
        }
        let path = self.definition_path(id);
        let plist = std::fs::read(&path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                ServiceError::NotRegistered(Self::label(id))
            } else {
                io(format!("Cannot read {}", path.display()))(error)
            }
        })?;
        write_atomic(&agent, &plist)
    }
}

/// Reads top-level `state`, `pid` and `last exit code` from `launchctl print`; nested
/// blocks (event triggers, endpoints) reuse the same names and are skipped.
fn parse_print(stdout: &str) -> ProcessState {
    let mut running = false;
    let mut pid = None;
    let mut last_exit = None;
    for line in stdout.lines() {
        let Some(field) = line.strip_prefix('\t') else {
            continue;
        };
        if field.starts_with('\t') {
            continue;
        }
        let Some((name, value)) = field.split_once(" = ") else {
            continue;
        };
        match name.trim() {
            "state" => running = value.trim() == "running",
            "pid" => pid = value.trim().parse().ok(),
            // Newer releases append a description: `1: Operation not permitted`.
            "last exit code" => {
                last_exit = value
                    .trim()
                    .split(|c: char| !(c.is_ascii_digit() || c == '-'))
                    .next()
                    .and_then(|code| code.parse().ok());
            }
            _ => {}
        }
    }
    if running || pid.is_some() {
        ProcessState::Running { pid }
    } else {
        ProcessState::Stopped { last_exit }
    }
}

fn failure(operation: &'static str, output: &CommandOutput) -> ServiceError {
    let detail = if output.stderr.trim().is_empty() {
        output.stdout.trim()
    } else {
        output.stderr.trim()
    };
    ServiceError::Backend {
        operation,
        message: match output.status {
            Some(code) => format!("launchctl exited {code}: {detail}"),
            None => format!("launchctl was terminated: {detail}"),
        },
    }
}

/// Plist strings are UTF-8 XML text: escape markup, refuse what XML cannot carry.
fn xml_text(value: &std::ffi::OsStr) -> Result<String, ServiceError> {
    let text = value
        .to_str()
        .ok_or_else(|| ServiceError::InvalidDefinition(format!("{value:?} is not UTF-8")))?;
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() && !matches!(c, '\t' | '\n' | '\r') => {
                return Err(ServiceError::InvalidDefinition(format!(
                    "{text:?} contains a control character"
                )));
            }
            c => out.push(c),
        }
    }
    Ok(out)
}

/// Also writes the systemd units (`linux.rs`).
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), ServiceError> {
    use std::io::Write;
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(io(format!("Cannot create {}", dir.display())))?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)
        .map_err(io(format!("Cannot write in {}", dir.display())))?;
    temp.write_all(bytes)
        .and_then(|()| temp.as_file().sync_all())
        .map_err(io(format!("Cannot write {}", path.display())))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o644))
            .map_err(io(format!("Cannot set mode of {}", path.display())))?;
    }
    temp.persist(path)
        .map_err(|error| io(format!("Cannot replace {}", path.display()))(error.error))?;
    Ok(())
}

pub(crate) fn remove_if_present(path: &Path) -> Result<(), ServiceError> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(io(format!("Cannot remove {}", path.display()))(error))
        }
        _ => Ok(()),
    }
}
