//! Whether another process holds a native session. Checked before Resume: resuming a
//! session that is still open elsewhere would fork it silently.
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Holder {
    Free,
    /// A live Claude Code process registered the session.
    Process(u32),
    /// A process holds the Codex thread's writer lock.
    Writer,
}

/// Claude Code takes no lock; each running process registers its session in
/// `<config_dir>/sessions/<pid>.json`. An entry counts only while its pid is alive,
/// because a crashed process leaves its entry behind.
pub fn claude(config_dir: &Path, session_id: &str) -> Holder {
    let Ok(entries) = std::fs::read_dir(config_dir.join("sessions")) else {
        return Holder::Free;
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let Some(entry) = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        else {
            continue;
        };
        if entry["sessionId"] != session_id {
            continue;
        }
        let pid = entry["pid"]
            .as_u64()
            .or_else(|| path.file_stem()?.to_str()?.parse().ok())
            .and_then(|pid| u32::try_from(pid).ok());
        if let Some(pid) = pid.filter(|&pid| alive(pid)) {
            return Holder::Process(pid);
        }
    }
    Holder::Free
}

#[cfg(unix)]
pub(crate) fn alive(pid: u32) -> bool {
    // 0 and negative pids address process groups, not one process.
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: signal 0 only checks that the process exists and may be signalled.
    pid > 0 && unsafe { libc::kill(pid, 0) } == 0
}

/// Without a liveness check, a registered session is assumed to be open.
#[cfg(not(any(unix, windows)))]
pub(crate) fn alive(_: u32) -> bool {
    true
}

#[cfg(windows)]
pub(crate) fn alive(pid: u32) -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, ERROR_INVALID_PARAMETER},
        System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };
    if pid == 0 {
        return false;
    }
    // SAFETY: Read-only query; every successfully opened process handle is closed.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            // Access-denied processes may still hold a session; only a missing PID is free.
            return std::io::Error::last_os_error().raw_os_error()
                != Some(ERROR_INVALID_PARAMETER as i32);
        }
        let mut code = 0;
        let queried = GetExitCodeProcess(process, &mut code);
        CloseHandle(process);
        queried == 0 || code == 259 // STILL_ACTIVE
    }
}

/// The process that loads a Codex thread holds an exclusive `flock` on
/// `<codex_home>/thread-writer-locks/<id>.lock` and deletes the file on exit.
pub fn codex(codex_home: &Path, thread_id: &str) -> Holder {
    let name = format!("{thread_id}.lock");
    // Ids come from listings; never let one address a file outside the lock directory.
    if thread_id.is_empty() || Path::new(&name).file_name() != Some(name.as_ref()) {
        return Holder::Free;
    }
    let Ok(file) = std::fs::File::open(codex_home.join("thread-writer-locks").join(name)) else {
        return Holder::Free;
    };
    // A non-blocking exclusive flock (LOCK_EX | LOCK_NB); closing the file releases it.
    match file.try_lock() {
        Err(std::fs::TryLockError::WouldBlock) => Holder::Writer,
        Ok(()) | Err(std::fs::TryLockError::Error(_)) => Holder::Free,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_holder_requires_a_live_pid() {
        let dir = tempfile::tempdir().unwrap();
        let sessions = dir.path().join("sessions");
        std::fs::create_dir(&sessions).unwrap();
        let own = std::process::id();
        let register = |pid: u32, session: &str| {
            std::fs::write(
                sessions.join(format!("{pid}.json")),
                serde_json::json!({"pid": pid, "sessionId": session, "status": "idle"}).to_string(),
            )
            .unwrap();
        };
        assert_eq!(claude(dir.path(), "s-1"), Holder::Free, "no registry entry");
        register(own, "s-1");
        assert_eq!(claude(dir.path(), "s-1"), Holder::Process(own));
        assert_eq!(claude(dir.path(), "other"), Holder::Free, "other sessionId");
        std::fs::remove_file(sessions.join(format!("{own}.json"))).unwrap();
        register(999_999, "s-1");
        assert_eq!(claude(dir.path(), "s-1"), Holder::Free, "dead pid");
        assert_eq!(
            claude(&dir.path().join("missing"), "s-1"),
            Holder::Free,
            "no sessions directory"
        );
    }

    #[cfg(unix)]
    #[test]
    fn codex_writer_lock_is_detected_and_released() {
        let dir = tempfile::tempdir().unwrap();
        let locks = dir.path().join("thread-writer-locks");
        std::fs::create_dir(&locks).unwrap();
        assert_eq!(codex(dir.path(), "t-1"), Holder::Free, "missing lock file");
        let held = std::fs::File::create(locks.join("t-1.lock")).unwrap();
        held.lock().unwrap();
        assert_eq!(codex(dir.path(), "t-1"), Holder::Writer);
        assert_eq!(codex(dir.path(), "t-2"), Holder::Free, "other thread");
        drop(held);
        // A child that another test forks meanwhile shares the descriptor, and so the
        // lock, until it execs; wait that out instead of failing.
        let released = (0..200).any(|_| {
            let free = codex(dir.path(), "t-1") == Holder::Free;
            if !free {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            free
        });
        assert!(released, "released");
    }
}
