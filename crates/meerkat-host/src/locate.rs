//! Classify hook sources for notification filtering and suppress non-interactive runs.
use super::attention::{self, Location};
use super::link::LinkRequest;
use super::runtime::Provider;
#[cfg(unix)]
use std::ffi::OsStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodexParent {
    /// The shared app-server daemon used by terminal sessions.
    Daemon,
    /// The desktop App's own `codex … app-server`.
    DesktopApp,
    /// `codex exec`: not interactive.
    Exec,
    /// An embedded-mode TUI.
    Tui,
    Unknown,
}

/// Codex's global options that take a value (`codex --help`, 0.163): the value is the next
/// argument unless given as `--opt=value` (or `-mvalue`).
const CODEX_VALUE_OPTIONS: [&str; 20] = [
    "-c",
    "--config",
    "--enable",
    "--disable",
    "--remote",
    "--remote-auth-token-env",
    "-i",
    "--image",
    "-m",
    "--model",
    "--local-provider",
    "-p",
    "--profile",
    "-s",
    "--sandbox",
    "-C",
    "--cd",
    "--add-dir",
    "-a",
    "--ask-for-approval",
];

/// Classifies the command line of the process that ran a Codex hook.
pub fn codex_parent(command: &str) -> CodexParent {
    let (program, rest) = split_program(command);
    if program.is_empty() {
        return CodexParent::Unknown;
    }
    let args: Vec<&str> = rest.split_whitespace().collect();
    // Windows spells the daemon's package path with backslashes.
    if command
        .replace('\\', "/")
        .contains("/.codex/packages/app-server-daemon/")
    {
        CodexParent::Daemon
    } else if command.contains("ChatGPT.app/") && args.contains(&"app-server") {
        CodexParent::DesktopApp
    } else if !basename(program).eq_ignore_ascii_case("codex") {
        CodexParent::Unknown
    } else if matches!(codex_subcommand(&args), Some("exec" | "e")) {
        // `e` is `exec`'s alias.
        CodexParent::Exec
    } else {
        CodexParent::Tui
    }
}

/// The first argument that is no option nor an option's value: a subcommand, or the first
/// word of an inline prompt (`ps` joins argv with spaces). Nothing after `--`.
fn codex_subcommand<'a>(args: &[&'a str]) -> Option<&'a str> {
    let mut args = args.iter();
    while let Some(&arg) = args.next() {
        if arg == "--" {
            return None;
        }
        if !arg.starts_with('-') {
            return Some(arg);
        }
        if CODEX_VALUE_OPTIONS.contains(&arg) {
            args.next();
        }
    }
    None
}

/// A command line's program and the rest: its first word, or what its opening quotes
/// hold, as Windows quotes a program path with spaces.
fn split_program(command: &str) -> (&str, &str) {
    let command = command.trim_start();
    if let Some(quoted) = command.strip_prefix('"') {
        return quoted.split_once('"').unwrap_or((quoted, ""));
    }
    command
        .split_once(char::is_whitespace)
        .unwrap_or((command, ""))
}

/// The file name of `path`, either separator, without a Windows `.exe`.
fn basename(path: &str) -> &str {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match name.len().checked_sub(4) {
        Some(end) if name.is_char_boundary(end) && name[end..].eq_ignore_ascii_case(".exe") => {
            &name[..end]
        }
        _ => name,
    }
}

/// Whether `command` runs a shell, as a hook's command runs in: `$SHELL -lc` on Unix,
/// `cmd /C` on Windows.
fn is_shell(command: &str) -> bool {
    let name = basename(split_program(command).0).trim_start_matches('-');
    matches!(name, "sh" | "bash" | "zsh")
        || ["cmd", "powershell", "pwsh"]
            .iter()
            .any(|shell| name.eq_ignore_ascii_case(shell))
}

pub trait System {
    fn command_of(&self, pid: u32) -> Option<String>;
    fn parent_of(&self, pid: u32) -> Option<u32>;
}

/// Source categories feed the external-session filters. No external window is targeted.
pub fn hook_location(request: &LinkRequest, sys: &dyn System) -> Option<Location> {
    if request.interactive == Some(false) {
        return None;
    }
    if !attention::may_raise(request.provider, &request.hook) {
        return Some(Location::Unknown);
    }
    match request.provider {
        Provider::Antigravity => Some(Location::Unknown),
        Provider::Claude => Some(Location::Terminal),
        Provider::Codex => match codex_parent_of(request.parent_pid, sys) {
            CodexParent::Exec => None,
            CodexParent::DesktopApp => Some(Location::CodexApp),
            CodexParent::Daemon | CodexParent::Tui => Some(Location::Terminal),
            CodexParent::Unknown => Some(Location::Unknown),
        },
    }
}

/// The hook's parent, looking one level above a shell that wrapped the command.
fn codex_parent_of(parent_pid: Option<u32>, sys: &dyn System) -> CodexParent {
    let Some(pid) = parent_pid else {
        return CodexParent::Unknown;
    };
    let Some(mut command) = sys.command_of(pid) else {
        return CodexParent::Unknown;
    };
    if is_shell(&command) {
        let Some(above) = sys.parent_of(pid).and_then(|pid| sys.command_of(pid)) else {
            return CodexParent::Unknown;
        };
        command = above;
    }
    codex_parent(&command)
}

#[cfg(unix)]
mod proc {
    use std::ffi::OsStr;
    use std::io::{self, Read};
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    const DEADLINE: Duration = Duration::from_secs(3);

    pub struct Output {
        pub success: bool,
        pub stdout: Vec<u8>,
    }

    pub fn run(program: &OsStr, args: &[&OsStr]) -> io::Result<Output> {
        let mut command = Command::new(program);
        // A console program started from the GUI would flash a console window.
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(
            &mut command,
            windows_sys::Win32::System::Threading::CREATE_NO_WINDOW,
        );
        let mut child = command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdout = drain(child.stdout.take().expect("stdout is piped"));
        let deadline = Instant::now() + DEADLINE;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                return Err(io::Error::new(io::ErrorKind::TimedOut, "command timed out"));
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        Ok(Output {
            success: status.success(),
            stdout: stdout
                .recv_timeout(Duration::from_millis(500))
                .unwrap_or_default(),
        })
    }
    fn drain(mut pipe: impl Read + Send + 'static) -> mpsc::Receiver<Vec<u8>> {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            let _ = tx.send(buf);
        });
        rx
    }
}

pub struct RealSystem;

impl RealSystem {
    #[cfg(unix)]
    fn ps(args: &[&str]) -> Option<String> {
        let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        let output = proc::run("ps".as_ref(), &args).ok()?;
        output
            .success
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }
}

#[cfg(unix)]
impl System for RealSystem {
    fn command_of(&self, pid: u32) -> Option<String> {
        Self::ps(&["-o", "command=", "-p", &pid.to_string()]).filter(|s| !s.is_empty())
    }

    fn parent_of(&self, pid: u32) -> Option<u32> {
        Self::ps(&["-o", "ppid=", "-p", &pid.to_string()])?
            .parse()
            .ok()
    }
}

#[cfg(windows)]
impl System for RealSystem {
    fn command_of(&self, pid: u32) -> Option<String> {
        windows::command_line(pid).filter(|s| !s.is_empty())
    }

    fn parent_of(&self, pid: u32) -> Option<u32> {
        windows::parent(pid)
    }
}

/// Off Unix and Windows nothing is looked up.
#[cfg(not(any(unix, windows)))]
impl System for RealSystem {
    fn command_of(&self, _: u32) -> Option<String> {
        None
    }

    fn parent_of(&self, _: u32) -> Option<u32> {
        None
    }
}

#[cfg(windows)]
mod windows {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Wdk::System::Threading::{
        NtQueryInformationProcess, ProcessCommandLineInformation,
    };
    use windows_sys::Win32::Foundation::{INVALID_HANDLE_VALUE, UNICODE_STRING};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    /// Process `pid`'s command line as it was started, like `ps -o command=`.
    pub fn command_line(pid: u32) -> Option<String> {
        // SAFETY: opening for queries only; the handle is owned below.
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if raw.is_null() {
            return None;
        }
        // SAFETY: a new handle that nothing else owns.
        let process = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut needed = 0u32;
        // SAFETY: an empty buffer asks for the size needed.
        unsafe {
            NtQueryInformationProcess(
                process.as_raw_handle(),
                ProcessCommandLineInformation,
                std::ptr::null_mut(),
                0,
                &mut needed,
            )
        };
        if (needed as usize) < size_of::<UNICODE_STRING>() {
            return None;
        }
        // Aligned for the UNICODE_STRING at its start, which points into the rest.
        let mut buffer = vec![0usize; (needed as usize).div_ceil(size_of::<usize>())];
        // SAFETY: a writable, aligned buffer of the size asked for.
        let status = unsafe {
            NtQueryInformationProcess(
                process.as_raw_handle(),
                ProcessCommandLineInformation,
                buffer.as_mut_ptr().cast(),
                needed,
                &mut needed,
            )
        };
        if status < 0 {
            return None;
        }
        // SAFETY: on success the buffer starts with a UNICODE_STRING whose `Buffer` holds
        // `Length` bytes inside `buffer`.
        let text = unsafe {
            let line = &*buffer.as_ptr().cast::<UNICODE_STRING>();
            if line.Buffer.is_null() {
                return None;
            }
            std::slice::from_raw_parts(line.Buffer, usize::from(line.Length) / 2)
        };
        Some(String::from_utf16_lossy(text))
    }

    /// The process that started `pid`, while `pid` runs.
    pub fn parent(pid: u32) -> Option<u32> {
        // SAFETY: a snapshot of the process list; the handle is owned below.
        let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if raw == INVALID_HANDLE_VALUE {
            return None;
        }
        // SAFETY: a new handle that nothing else owns.
        let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
        // SAFETY: plain storage whose size field tells Windows its layout.
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        // SAFETY: a live snapshot and the entry it fills, again for each process.
        let mut found = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) } != 0;
        while found {
            if entry.th32ProcessID == pid {
                return Some(entry.th32ParentProcessID).filter(|&parent| parent != 0);
            }
            // SAFETY: as above.
            found = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) } != 0;
        }
        None
    }
}
