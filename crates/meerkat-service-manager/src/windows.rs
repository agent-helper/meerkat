//! Current-user Task Scheduler backend (Windows). Not verified on Windows yet.
//!
//! Login start was decided from the documentation, without platform verification (plan
//! Task 15): a per-user scheduled task, registered and driven with `schtasks.exe` through
//! argument arrays, rather than an `HKCU\…\Run` value or a Windows service.
//! - The task runs as the current user (`InteractiveToken`, `LeastPrivilege`): only while
//!   that user is logged on, in their session, never as LocalSystem; the documentation
//!   says registering a task for oneself needs no elevation (not verified, nor whether that
//!   holds for its logon trigger). A Windows service (another account, administrator
//!   install) would need its own deployment design; desktop never elevates.
//! - Task Scheduler starts the Host, so it is never a child of desktop and never in
//!   desktop's Job Object: quitting desktop does not end it. A Run value would only cover
//!   login, and a Host desktop spawned itself would share its Job.
//! - Start at login is a `LogonTrigger` for this user alone, present only with auto start
//!   on. The task stays enabled either way so `/Run` works; toggling rewrites the private
//!   definition and registers it again (`/Create /F`), which must leave a running Host
//!   alone (not verified on Windows yet).
//! - No execution time limit (the default ends a task after 72 hours), no battery or idle
//!   conditions, `IgnoreNew` for a second start, normal priority. `RestartOnFailure` asks
//!   for up to three restarts a minute apart; whether Task Scheduler counts a non-zero exit
//!   as a failure, rather than only a failed launch, is not verified, so a crashed Host may
//!   stay down until the next start or login.
//! - Status comes from `/Query /V /FO CSV`: the task's numeric last result, never its
//!   localized status text. `SCHED_S_TASK_RUNNING` is running, any other result is the
//!   Host's last exit code. Task Scheduler reports no process ID.
//! - An explicit stop first sets the instance's stop event ([`stop_event_name`]), which
//!   `serve` turns into its normal shutdown (the 15 s budget), and waits up to 20 s for the
//!   task to stop running; only then, or when nothing listens for the event (another
//!   session), `/End` terminates it. The Host's Agents run in kill-on-close Job Objects of
//!   its own (`process-guard`), so they end with it either way.
//! - Task names in the root folder are machine-wide, so every name carries the instance
//!   key (which already separates users); the definition files stay in the user's private
//!   install root.

use crate::backend::{
    CommandOutput, CommandRunner, ProcessState, ServiceBackend, ServiceDefinition, ServiceId,
    ServiceStatus,
};
use crate::macos::{remove_if_present, write_atomic};
use crate::{ServiceError, io};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const TASK: &str = "Meerkat Host";
/// `SCHED_S_TASK_RUNNING`: the task's last result while an instance runs.
const TASK_RUNNING: u32 = 0x0004_1301;
/// `SCHED_S_TASK_QUEUED`: about to run.
const TASK_QUEUED: u32 = 0x0004_1325;
/// `SCHED_S_TASK_HAS_NOT_RUN`: registered, never started.
const TASK_HAS_NOT_RUN: u32 = 0x0004_1303;
/// How long an explicit stop waits for the Host's own shutdown before ending the task:
/// the Host's 15 s budget plus margin, as the LaunchAgent's `ExitTimeOut`.
const STOP_TIMEOUT: Duration = Duration::from_secs(20);
const POLL_INTERVAL: Duration = Duration::from_millis(250);
const LOGON_TRIGGER_TAG: &str = "<LogonTrigger>";

/// The named event a running Host waits on for an explicit stop: in the session namespace,
/// where Task Scheduler runs the user's task and desktop runs too.
pub fn stop_event_name(key: &str) -> String {
    format!(r"Local\meerkat-host-{key}-stop")
}

/// Asks a running Host of the instance to shut itself down.
pub trait StopRequest: Send + Sync {
    /// `Ok(false)` when no Host of the instance listens for the request here.
    fn request(&self, id: &ServiceId) -> Result<bool, ServiceError>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskSchedulerLayout {
    /// The current user's SID: the task's principal and its logon trigger's user.
    pub user_sid: String,
    /// The authoritative task definitions, which auto start rewrites.
    pub definitions_dir: PathBuf,
    pub schtasks: PathBuf,
    /// How long an explicit stop waits for the Host to exit by itself.
    pub stop_timeout: Duration,
    /// Between status queries while waiting.
    pub poll_interval: Duration,
}

impl TaskSchedulerLayout {
    /// With the production timings: a stop waits 20 s, querying every 250 ms.
    pub fn new(user_sid: String, definitions_dir: PathBuf, schtasks: PathBuf) -> Self {
        Self {
            user_sid,
            definitions_dir,
            schtasks,
            stop_timeout: STOP_TIMEOUT,
            poll_interval: POLL_INTERVAL,
        }
    }
}

pub struct TaskSchedulerBackend {
    layout: TaskSchedulerLayout,
    runner: Box<dyn CommandRunner>,
    stop: Box<dyn StopRequest>,
}

impl TaskSchedulerBackend {
    pub fn new(
        layout: TaskSchedulerLayout,
        runner: Box<dyn CommandRunner>,
        stop: Box<dyn StopRequest>,
    ) -> Self {
        Self {
            layout,
            runner,
            stop,
        }
    }

    /// The real `schtasks.exe` for the current user; definitions go under `install_root`.
    #[cfg(windows)]
    pub fn for_current_user(install_root: &Path) -> Result<Self, ServiceError> {
        let user_sid = crate::win32::Sid::current_user()
            .and_then(|sid| sid.to_string_sid())
            .map_err(io("Cannot read the current user's SID"))?;
        // Never through PATH: the system's own copy.
        let system_root = std::env::var_os("SystemRoot")
            .filter(|root| !root.is_empty())
            .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        Ok(Self::new(
            TaskSchedulerLayout::new(
                user_sid,
                install_root.join("services"),
                system_root.join("System32").join("schtasks.exe"),
            ),
            Box::new(HiddenRunner),
            Box::new(EventStop),
        ))
    }

    /// `\Meerkat Host <key>` in the root folder.
    pub fn task_name(id: &ServiceId) -> String {
        format!(r"\{TASK} {}", id.key)
    }

    /// The task definition `/Create /XML` reads (written as UTF-16 with a byte order mark).
    pub fn task_xml(
        definition: &ServiceDefinition,
        user_sid: &str,
    ) -> Result<String, ServiceError> {
        let sid = xml_text(user_sid)?;
        let command = xml_text(path_text(definition.executable.as_os_str())?)?;
        let arguments = xml_text(&command_line(&definition.arguments())?)?;
        let kind = if definition.id.is_default {
            "default instance"
        } else {
            "isolated instance"
        };
        let description = xml_text(&format!(
            "{TASK} ({kind}) for {}",
            path_text(definition.config_dir.as_os_str())?
        ))?;
        let mut out = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\n\
             <Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\n\
             \x20 <RegistrationInfo>\n\
             \x20   <Author>Meerkat</Author>\n",
        );
        out.push_str(&format!("    <Description>{description}</Description>\n"));
        out.push_str("  </RegistrationInfo>\n");
        out.push_str(&triggers(definition.auto_start, &sid));
        out.push_str(&format!(
            "  <Principals>\n\
             \x20   <Principal id=\"Author\">\n\
             \x20     <UserId>{sid}</UserId>\n\
             \x20     <LogonType>InteractiveToken</LogonType>\n\
             \x20     <RunLevel>LeastPrivilege</RunLevel>\n\
             \x20   </Principal>\n\
             \x20 </Principals>\n"
        ));
        out.push_str(
            "  <Settings>\n\
             \x20   <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\n\
             \x20   <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\n\
             \x20   <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\n\
             \x20   <AllowHardTerminate>true</AllowHardTerminate>\n\
             \x20   <StartWhenAvailable>false</StartWhenAvailable>\n\
             \x20   <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>\n\
             \x20   <IdleSettings>\n\
             \x20     <StopOnIdleEnd>false</StopOnIdleEnd>\n\
             \x20     <RestartOnIdle>false</RestartOnIdle>\n\
             \x20   </IdleSettings>\n\
             \x20   <AllowStartOnDemand>true</AllowStartOnDemand>\n\
             \x20   <Enabled>true</Enabled>\n\
             \x20   <Hidden>false</Hidden>\n\
             \x20   <RunOnlyIfIdle>false</RunOnlyIfIdle>\n\
             \x20   <WakeToRun>false</WakeToRun>\n\
             \x20   <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>\n\
             \x20   <Priority>5</Priority>\n\
             \x20   <RestartOnFailure>\n\
             \x20     <Interval>PT1M</Interval>\n\
             \x20     <Count>3</Count>\n\
             \x20   </RestartOnFailure>\n\
             \x20 </Settings>\n",
        );
        out.push_str(&format!(
            "  <Actions Context=\"Author\">\n\
             \x20   <Exec>\n\
             \x20     <Command>{command}</Command>\n\
             \x20     <Arguments>{arguments}</Arguments>\n\
             \x20   </Exec>\n\
             \x20 </Actions>\n\
             </Task>\n"
        ));
        Ok(out)
    }

    fn definition_path(&self, id: &ServiceId) -> PathBuf {
        self.layout
            .definitions_dir
            .join(format!("{TASK} {}.xml", id.key))
    }

    fn schtasks(&self, args: &[&OsStr]) -> Result<CommandOutput, ServiceError> {
        let args: Vec<OsString> = args.iter().map(|arg| (*arg).to_owned()).collect();
        self.runner
            .run(&self.layout.schtasks, &args)
            .map_err(io(format!("Cannot run {}", self.layout.schtasks.display())))
    }

    fn checked(&self, operation: &'static str, args: &[&OsStr]) -> Result<(), ServiceError> {
        let output = self.schtasks(args)?;
        if output.status == Some(0) {
            Ok(())
        } else {
            Err(failure(operation, &output))
        }
    }

    /// `None` when the task does not exist. `schtasks` answers every error with exit 1 and
    /// localized text, so an unreadable task looks absent too; registering it again reports
    /// the real reason.
    fn query(&self, id: &ServiceId) -> Result<Option<ProcessState>, ServiceError> {
        let name = Self::task_name(id);
        let output = self.schtasks(&[
            "/Query".as_ref(),
            "/TN".as_ref(),
            name.as_ref(),
            "/FO".as_ref(),
            "CSV".as_ref(),
            "/NH".as_ref(),
            "/V".as_ref(),
        ])?;
        if output.status != Some(0) {
            return Ok(None);
        }
        parse_query(&output.stdout, &name)
            .map(Some)
            .map_err(|message| ServiceError::Backend {
                operation: "query",
                message,
            })
    }

    fn create(&self, id: &ServiceId, xml: &str) -> Result<(), ServiceError> {
        let path = self.definition_path(id);
        write_atomic(&path, &utf16_with_bom(xml))?;
        let name = Self::task_name(id);
        self.checked(
            "create",
            &[
                "/Create".as_ref(),
                "/TN".as_ref(),
                name.as_ref(),
                "/XML".as_ref(),
                path.as_os_str(),
                "/F".as_ref(),
            ],
        )
    }

    /// The Host runs: ask it to stop, give it the time its shutdown takes, then end it.
    fn stop_running(&self, id: &ServiceId) -> Result<(), ServiceError> {
        if self.stop.request(id)? {
            let deadline = Instant::now() + self.layout.stop_timeout;
            while Instant::now() < deadline {
                std::thread::sleep(self.layout.poll_interval);
                match self.query(id)? {
                    Some(ProcessState::Running { .. }) => {}
                    _ => return Ok(()),
                }
            }
        }
        // Not asked (nothing listens here) or not gone in time.
        let name = Self::task_name(id);
        self.checked("end", &["/End".as_ref(), "/TN".as_ref(), name.as_ref()])
    }
}

impl ServiceBackend for TaskSchedulerBackend {
    fn register(&self, definition: &ServiceDefinition) -> Result<(), ServiceError> {
        let xml = Self::task_xml(definition, &self.layout.user_sid)?;
        self.create(&definition.id, &xml)
    }

    fn unregister(&self, id: &ServiceId) -> Result<(), ServiceError> {
        if let Some(process) = self.query(id)? {
            if process.is_running() {
                self.stop_running(id)?;
            }
            let name = Self::task_name(id);
            self.checked(
                "delete",
                &[
                    "/Delete".as_ref(),
                    "/TN".as_ref(),
                    name.as_ref(),
                    "/F".as_ref(),
                ],
            )?;
        }
        remove_if_present(&self.definition_path(id))
    }

    fn start(&self, id: &ServiceId) -> Result<(), ServiceError> {
        let name = Self::task_name(id);
        match self.query(id)? {
            None => Err(ServiceError::NotRegistered(name)),
            Some(ProcessState::Running { .. }) => Ok(()),
            Some(_) => self.checked("run", &["/Run".as_ref(), "/TN".as_ref(), name.as_ref()]),
        }
    }

    fn stop(&self, id: &ServiceId) -> Result<(), ServiceError> {
        match self.query(id)? {
            Some(ProcessState::Running { .. }) => self.stop_running(id),
            // Not running: nothing relaunches a task that exited normally.
            _ => Ok(()),
        }
    }

    fn status(&self, id: &ServiceId) -> Result<ServiceStatus, ServiceError> {
        let process = self.query(id)?;
        let definition = read_definition(&self.definition_path(id))?;
        let registered = process.is_some() && definition.is_some();
        Ok(ServiceStatus {
            registered,
            auto_start: registered && definition.is_some_and(|xml| xml.contains(LOGON_TRIGGER_TAG)),
            process: process.unwrap_or(ProcessState::NotLoaded),
        })
    }

    fn set_auto_start(&self, id: &ServiceId, enabled: bool) -> Result<(), ServiceError> {
        let path = self.definition_path(id);
        let xml = read_definition(&path)?
            .ok_or_else(|| ServiceError::NotRegistered(Self::task_name(id)))?;
        let sid = xml_text(&self.layout.user_sid)?;
        let xml = with_triggers(&xml, &triggers(enabled, &sid)).ok_or_else(|| {
            ServiceError::InvalidDefinition(format!("{} has no triggers section", path.display()))
        })?;
        self.create(id, &xml)
    }
}

/// The task's triggers: a logon trigger for this user alone, or none.
fn triggers(auto_start: bool, sid: &str) -> String {
    if auto_start {
        format!(
            "  <Triggers>\n\
             \x20   {LOGON_TRIGGER_TAG}\n\
             \x20     <Enabled>true</Enabled>\n\
             \x20     <UserId>{sid}</UserId>\n\
             \x20   </LogonTrigger>\n\
             \x20 </Triggers>\n"
        )
    } else {
        "  <Triggers />\n".to_owned()
    }
}

/// Replaces the triggers section of a definition [`TaskSchedulerBackend::task_xml`] wrote.
fn with_triggers(xml: &str, replacement: &str) -> Option<String> {
    let start = xml.find("  <Triggers")?;
    let rest = &xml[start..];
    let end = if rest.starts_with("  <Triggers />\n") {
        start + "  <Triggers />\n".len()
    } else {
        let close = "</Triggers>\n";
        start + rest.find(close)? + close.len()
    };
    Some(format!("{}{replacement}{}", &xml[..start], &xml[end..]))
}

/// The row of `task` in `schtasks /Query /V /FO CSV /NH` output. Column positions are
/// fixed (their headers and the status text are localized): 1 is the task name, 3 the
/// status, 6 the last result. NULs are dropped first, in case the tool wrote UTF-16.
fn parse_query(stdout: &str, task: &str) -> Result<ProcessState, String> {
    let text: String = stdout.chars().filter(|&c| c != '\0').collect();
    let bare = |name: &str| name.trim().trim_start_matches('\\').to_ascii_lowercase();
    let fields = text
        .lines()
        .map(csv_fields)
        .find(|fields| fields.get(1).is_some_and(|name| bare(name) == bare(task)))
        .ok_or_else(|| format!("schtasks listed no row for {task}: {}", text.trim()))?;
    let last_result = fields
        .get(6)
        .map(|field| field.trim())
        .ok_or_else(|| format!("schtasks listed too few columns for {task}"))?;
    let code = last_result
        .parse::<i64>()
        .ok()
        .and_then(|code| {
            i32::try_from(code)
                .ok()
                .or_else(|| u32::try_from(code).ok().map(|code| code as i32))
        })
        .ok_or_else(|| format!("schtasks reported last result {last_result:?} for {task}"))?;
    let status = fields.get(3).map_or("", |field| field.trim());
    Ok(match code as u32 {
        TASK_RUNNING | TASK_QUEUED => ProcessState::Running { pid: None },
        // English Windows says so in its status text too.
        _ if status == "Running" => ProcessState::Running { pid: None },
        TASK_HAS_NOT_RUN => ProcessState::Stopped { last_exit: None },
        _ => ProcessState::Stopped {
            last_exit: Some(code),
        },
    })
}

/// One CSV line: comma-separated, fields quoted with `"`, `""` for a quote inside.
fn csv_fields(line: &str) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut quoted = false;
    let mut chars = line.trim_end_matches('\r').chars().peekable();
    while let Some(c) = chars.next() {
        let field = fields.last_mut().expect("there is always a current field");
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            '"' => quoted = !quoted,
            ',' if !quoted => fields.push(String::new()),
            c => field.push(c),
        }
    }
    fields
}

/// The program's arguments as one Windows command line (`CommandLineToArgvW` rules). A `"`
/// cannot occur in a Windows path and is refused rather than escaped.
fn command_line(args: &[OsString]) -> Result<String, ServiceError> {
    let mut line = String::new();
    for arg in args {
        let arg = path_text(arg)?;
        if arg.contains('"') {
            return Err(ServiceError::InvalidDefinition(format!(
                "{arg:?} contains a quote"
            )));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        if !arg.is_empty() && !arg.contains([' ', '\t']) {
            line.push_str(arg);
            continue;
        }
        line.push('"');
        line.push_str(arg);
        // Backslashes before the closing quote would escape it: double them.
        let trailing = arg.len() - arg.trim_end_matches('\\').len();
        line.push_str(&"\\".repeat(trailing));
        line.push('"');
    }
    Ok(line)
}

fn path_text(value: &OsStr) -> Result<&str, ServiceError> {
    let text = value
        .to_str()
        .ok_or_else(|| ServiceError::InvalidDefinition(format!("{value:?} is not Unicode")))?;
    if text.contains('\0') {
        return Err(ServiceError::InvalidDefinition(format!(
            "{text:?} contains a NUL"
        )));
    }
    Ok(text)
}

/// Element text: escape markup, refuse what XML cannot carry.
fn xml_text(text: &str) -> Result<String, ServiceError> {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c if c.is_control() => {
                return Err(ServiceError::InvalidDefinition(format!(
                    "{text:?} contains a control character"
                )));
            }
            c => out.push(c),
        }
    }
    Ok(out)
}

fn utf16_with_bom(text: &str) -> Vec<u8> {
    std::iter::once(0xfeff)
        .chain(text.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// A definition this backend wrote, or `None` when there is none.
fn read_definition(path: &Path) -> Result<Option<String>, ServiceError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io(format!("Cannot read {}", path.display()))(error)),
    };
    let invalid = || ServiceError::InvalidDefinition(format!("{} is not UTF-16", path.display()));
    let body = bytes.strip_prefix(&[0xff, 0xfe]).ok_or_else(invalid)?;
    let (pairs, odd) = body.as_chunks::<2>();
    if !odd.is_empty() {
        return Err(invalid());
    }
    let units: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
    String::from_utf16(&units).map(Some).map_err(|_| invalid())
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
            Some(code) => format!("schtasks exited {code}: {detail}"),
            None => format!("schtasks was terminated: {detail}"),
        },
    }
}

/// `schtasks.exe` without a console window: desktop is a windowed program, and a console
/// tool it starts would otherwise open one for every query.
#[cfg(windows)]
struct HiddenRunner;

#[cfg(windows)]
impl CommandRunner for HiddenRunner {
    fn run(&self, program: &Path, args: &[OsString]) -> std::io::Result<CommandOutput> {
        use std::os::windows::process::CommandExt as _;
        let output = std::process::Command::new(program)
            .args(args)
            .stdin(std::process::Stdio::null())
            .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
            .output()?;
        Ok(CommandOutput {
            status: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}

/// The instance's stop event ([`crate::win32::request_stop`]).
#[cfg(windows)]
struct EventStop;

#[cfg(windows)]
impl StopRequest for EventStop {
    fn request(&self, id: &ServiceId) -> Result<bool, ServiceError> {
        crate::win32::request_stop(&id.key).map_err(io("Cannot ask the Host to stop"))
    }
}
