use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
};
use tokio::process::{Child, Command};
use windows_sys::Win32::{
    Foundation::{HANDLE, INVALID_HANDLE_VALUE},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
        },
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject, TerminateJobObject,
        },
        Threading::{
            CREATE_NO_WINDOW, CREATE_SUSPENDED, OpenThread, ResumeThread, THREAD_SUSPEND_RESUME,
        },
    },
};

/// An unnamed, non-inheritable Job. Closing its last handle kills all descendants,
/// including when the host crashes or its async runtime drops the owning future.
pub struct Job(OwnedHandle);

impl Job {
    fn new() -> io::Result<Self> {
        // SAFETY: No name or security attributes; the returned handle is owned here.
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = Self(unsafe { OwnedHandle::from_raw_handle(handle) });
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: Correctly sized and initialized structure, valid owned Job handle.
        if unsafe {
            SetInformationJobObject(
                job.0.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&limits) as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }

    /// Spawn suspended, assign to the Job, then resume the initial thread. No child
    /// code runs before ownership is established, so descendants cannot escape the Job.
    /// Assignment failure is an error, never a fallback to an unowned process.
    pub fn spawn(command: &mut Command) -> io::Result<(Child, Self)> {
        let job = Self::new()?;
        command
            .creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW)
            .kill_on_drop(true);
        let mut child = command.spawn()?;
        let setup = (|| {
            let handle = child
                .raw_handle()
                .ok_or_else(|| io::Error::other("missing child handle"))?;
            // SAFETY: Both handles are alive; the child is still suspended.
            if unsafe { AssignProcessToJobObject(job.0.as_raw_handle(), handle) } == 0 {
                return Err(io::Error::last_os_error());
            }
            resume(
                child
                    .id()
                    .ok_or_else(|| io::Error::other("missing child PID"))?,
            )
        })();
        if let Err(error) = setup {
            // Also covers assignment failure, when the Job does not own the child yet.
            let _ = child.start_kill();
            return Err(error);
        }
        Ok((child, job))
    }

    /// Stop the whole tree before waiting on inherited stdio pipes.
    pub fn terminate(&self) {
        // SAFETY: This handle owns only the processes launched for this Job.
        unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) };
    }
}

fn resume(pid: u32) -> io::Result<()> {
    // std/tokio do not expose the primary thread handle on stable Rust. A suspended
    // fresh child has exactly its initial thread; enumerate by its live process ID.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut entry: THREADENTRY32 = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of_val(&entry) as u32;
    let mut found = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) } != 0;
    while found {
        if entry.th32OwnerProcessID == pid {
            let raw: HANDLE = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            let thread = unsafe { OwnedHandle::from_raw_handle(raw) };
            if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
                return Err(io::Error::last_os_error());
            }
            return Ok(());
        }
        found = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) } != 0;
    }
    Err(io::Error::other("suspended child thread not found"))
}
