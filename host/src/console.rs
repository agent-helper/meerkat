//! The console of `serve` on Windows, which has no signals.
//!
//! Task Scheduler starts the Host as a console program in the user's session, so Windows
//! gives it a console window of its own; `serve` lets go of a console that is its alone
//! (it may flash as the Host starts), and the Host's own child processes start without
//! windows. Run from a terminal it keeps the terminal's console, where Ctrl+C, Ctrl+Break
//! and closing the window reach `serve` as SIGINT, SIGBREAK and SIGTERM do in the CRT, and
//! end it through its normal shutdown. An explicit stop of the service reaches it through
//! the instance's stop event instead (`meerkat_service_manager::win32::StopListener`).
//! Not verified on Windows yet.

use std::io;
use std::sync::OnceLock;
use std::time::Duration;
use windows_sys::Win32::System::Console::{
    CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT,
    FreeConsole, GetConsoleProcessList, SetConsoleCtrlHandler,
};

/// The CRT's numbers for what each console event stands for.
const SIGINT: i32 = 2;
const SIGTERM: i32 = 15;
const SIGBREAK: i32 = 21;

/// How long a closing console waits in the handler for the shutdown: Windows ends the
/// process when the handler returns, or a few seconds after the event at the latest.
const CLOSE_GRACE: Duration = Duration::from_secs(30);

type Notify = Box<dyn Fn(i32) + Send + Sync>;

static NOTIFY: OnceLock<Notify> = OnceLock::new();

/// Lets go of a console no other process shares: the one Windows made for this process.
pub fn detach_own_console() {
    let mut processes = [0u32; 2];
    // SAFETY: a buffer of the length given.
    let attached = unsafe { GetConsoleProcessList(processes.as_mut_ptr(), 2) };
    if attached == 1 {
        // SAFETY: no preconditions; this process's console is no longer used.
        unsafe { FreeConsole() };
    }
}

/// Calls `notify` with a signal number for each console event. Once per process.
pub fn forward(notify: impl Fn(i32) + Send + Sync + 'static) -> io::Result<()> {
    if NOTIFY.set(Box::new(notify)).is_err() {
        return Err(io::Error::other("console events are already forwarded"));
    }
    // SAFETY: a handler with the required signature that stays valid for the process.
    if unsafe { SetConsoleCtrlHandler(Some(handler), 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

unsafe extern "system" fn handler(event: u32) -> windows_sys::core::BOOL {
    let signal = match event {
        CTRL_C_EVENT => SIGINT,
        CTRL_BREAK_EVENT => SIGBREAK,
        CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT => SIGTERM,
        _ => return 0,
    };
    if let Some(notify) = NOTIFY.get() {
        notify(signal);
    }
    if signal == SIGTERM {
        // Returning lets Windows end the process now: wait for `serve` to finish first (its
        // exit ends this thread too).
        std::thread::sleep(CLOSE_GRACE);
    }
    1
}
