//! The receiver on Windows: a named pipe that stands for the socket's path, open to this
//! user alone, and the client of it that the Agents' hooks run (`meerkat-hook.exe`).
//! Not verified on Windows yet.
use super::*;
use crate::locate::{RealSystem, System};
use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::BufReader;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread::JoinHandle;
use std::time::Duration;
use windows_sys::Win32::Foundation::{
    ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GENERIC_ALL, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACL, ACL_REVISION, AddAccessAllowedAce, GetLengthSid, GetTokenInformation,
    InitializeAcl, InitializeSecurityDescriptor, SE_DACL_PROTECTED, SECURITY_ATTRIBUTES,
    SECURITY_DESCRIPTOR, SetSecurityDescriptorControl, SetSecurityDescriptorDacl, TOKEN_QUERY,
    TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FlushFileBuffers, PIPE_ACCESS_DUPLEX,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    WaitNamedPipeW,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// Pause after a failure to open another instance of the pipe.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);
/// How long a client waits, per attempt, for an instance of the pipe that is free.
const BUSY_WAIT_MS: u32 = 1000;
const BUFFER: u32 = 64 * 1024;

/// Keeps the pipe open; dropping it stops accepting.
pub struct LinkServer {
    name: PathBuf,
    stopping: Arc<AtomicBool>,
    accept: Option<JoinHandle<()>>,
}

/// As on Unix: each connection is read on its own thread, and `on_request` runs on a
/// single dispatch thread, one report at a time in the order they were read. A pipe has no
/// read timeout, so a client that stalls holds only its own thread.
pub fn serve(
    path: &Path,
    mut on_request: impl FnMut(LinkRequest) + Send + 'static,
) -> io::Result<LinkServer> {
    let name = pipe_name(path);
    let wide = wide(name.as_os_str());
    // The first instance claims the name: it fails if another process made the pipe first.
    let first = create(&wide, true)?;
    let stopping = Arc::new(AtomicBool::new(false));
    let (queue, queued) = mpsc::channel();
    std::thread::Builder::new()
        .name("link-dispatch".into())
        .spawn(move || queued.into_iter().for_each(&mut on_request))?;
    let accept = {
        let stopping = stopping.clone();
        std::thread::Builder::new()
            .name("link-accept".into())
            .spawn(move || accept_loop(&wide, first, &stopping, &queue))?
    };
    Ok(LinkServer {
        name,
        stopping,
        accept: Some(accept),
    })
}

impl Drop for LinkServer {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        // The accept thread waits for a client: this is the last one. If no instance takes
        // it, the thread is left to end with the process rather than hang the Host.
        match open(&self.name) {
            Ok(_last) => {
                if let Some(accept) = self.accept.take() {
                    let _ = accept.join();
                }
            }
            Err(err) => log::debug!("link: cannot stop the pipe's accept thread: {err}"),
        }
    }
}

/// Waits for a client on the listening instance, then hands it to a thread of its own
/// and listens on a new instance. Ends at the first client after `stopping`.
fn accept_loop(
    name: &[u16],
    mut listening: OwnedHandle,
    stopping: &AtomicBool,
    queue: &Sender<LinkRequest>,
) {
    loop {
        // SAFETY: an instance this thread owns, without overlapped I/O; it blocks until a
        // client connects. A client that connected before the call is reported by the error.
        let connected = unsafe {
            ConnectNamedPipe(listening.as_raw_handle(), std::ptr::null_mut()) != 0
                || io::Error::last_os_error().raw_os_error() == Some(ERROR_PIPE_CONNECTED as i32)
        };
        if stopping.load(Ordering::SeqCst) {
            return;
        }
        let next = loop {
            match create(name, false) {
                Ok(next) => break next,
                Err(err) => {
                    log::debug!("link: cannot open another pipe instance: {err}");
                    if stopping.load(Ordering::SeqCst) {
                        return;
                    }
                    std::thread::sleep(ACCEPT_BACKOFF);
                }
            }
        };
        let pipe = std::mem::replace(&mut listening, next);
        if !connected {
            continue;
        }
        let queue = queue.clone();
        let spawned = std::thread::Builder::new()
            .name("link-conn".into())
            .spawn(move || {
                if let Err(err) = handle(pipe, &queue) {
                    log::debug!("link: connection dropped: {err}");
                }
            });
        if let Err(err) = spawned {
            log::debug!("link: cannot spawn connection thread: {err}");
        }
    }
}

fn handle(pipe: OwnedHandle, queue: &Sender<LinkRequest>) -> io::Result<()> {
    let client = client_pid(&pipe);
    let pipe = File::from(pipe);
    let mut reader = BufReader::new(&pipe);
    let mut out = &pipe;
    let status = match read_request(&mut reader, &mut out)? {
        Ok(request) => {
            // The kernel names the client: the forwarder a Codex hook ran, whose parent
            // ran the hook (on Unix the forwarder reports it in `X-Meerkat-Parent`).
            let parent_pid = match request.provider {
                Provider::Codex => client.and_then(|pid| RealSystem.parent_of(pid)),
                Provider::Claude | Provider::Antigravity => None,
            };
            // Queued before the reply, as on Unix.
            let _ = queue.send(LinkRequest {
                parent_pid,
                ..request
            });
            204
        }
        Err(status) => {
            log::debug!("link: rejected request with {status}");
            status
        }
    };
    reply(&mut out, status)?;
    // Wait for the client to read the reply before closing. A duplex pipe has no
    // write half-close, so draining to EOF would deadlock a client waiting for our EOF.
    // SAFETY: a pipe handle this thread owns.
    unsafe { FlushFileBuffers(pipe.as_raw_handle()) };
    Ok(())
}

fn client_pid(pipe: &OwnedHandle) -> Option<u32> {
    let mut pid = 0;
    // SAFETY: a connected pipe handle and a valid out pointer.
    let ok = unsafe { GetNamedPipeClientProcessId(pipe.as_raw_handle(), &mut pid) } != 0;
    (ok && pid != 0).then_some(pid)
}

/// An instance of the pipe `name` (NUL-terminated) that only this user can open, local
/// clients only.
fn create(name: &[u16], first: bool) -> io::Result<OwnedHandle> {
    let security = Security::user_only()?;
    let mut open_mode = PIPE_ACCESS_DUPLEX;
    if first {
        open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    // SAFETY: a NUL-terminated name; the security attributes live through the call, which
    // copies them.
    let handle = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            open_mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            BUFFER,
            BUFFER,
            0,
            &security.attributes,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a new handle that nothing else owns.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// Security attributes whose protected DACL lets this process's user alone open the pipe:
/// the default DACL also lets other accounts read it. The buffers the descriptor points
/// into are held with it.
struct Security {
    _user: Vec<usize>,
    _acl: Vec<u32>,
    _descriptor: Box<SECURITY_DESCRIPTOR>,
    attributes: SECURITY_ATTRIBUTES,
}

impl Security {
    fn user_only() -> io::Result<Self> {
        let check = |ok: i32| {
            if ok == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        };
        let mut raw = std::ptr::null_mut();
        // SAFETY: the process pseudo-handle and a valid out pointer.
        check(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) })?;
        // SAFETY: a new handle that nothing else owns.
        let token = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut needed = 0;
        // SAFETY: an empty buffer asks for the size needed.
        unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                std::ptr::null_mut(),
                0,
                &mut needed,
            )
        };
        let mut user = vec![0usize; (needed as usize).div_ceil(size_of::<usize>())];
        // SAFETY: an aligned buffer of the size asked for.
        check(unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                user.as_mut_ptr().cast(),
                needed,
                &mut needed,
            )
        })?;
        // SAFETY: the call above filled `user` with a TOKEN_USER and the SID it points to.
        let sid = unsafe { (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        // SAFETY: a valid SID, alive in `user`.
        let size = size_of::<ACL>()
            + size_of::<ACCESS_ALLOWED_ACE>()
            + unsafe { GetLengthSid(sid) } as usize;
        let mut acl = vec![0u32; size.div_ceil(4)];
        let acl_ptr = acl.as_mut_ptr().cast::<ACL>();
        // SAFETY: aligned, writable ACL storage of `size` bytes; the SID is copied into it.
        unsafe {
            check(InitializeAcl(acl_ptr, size as u32, ACL_REVISION))?;
            check(AddAccessAllowedAce(acl_ptr, ACL_REVISION, GENERIC_ALL, sid))?;
        }
        // SAFETY: plain storage that the calls below initialize.
        let mut descriptor: Box<SECURITY_DESCRIPTOR> = Box::new(unsafe { std::mem::zeroed() });
        let descriptor_ptr = (&mut *descriptor as *mut SECURITY_DESCRIPTOR).cast();
        // SAFETY: the descriptor and the ACL it points to live as long as `Self`.
        // SECURITY_DESCRIPTOR_REVISION is 1.
        unsafe {
            check(InitializeSecurityDescriptor(descriptor_ptr, 1))?;
            check(SetSecurityDescriptorDacl(descriptor_ptr, 1, acl_ptr, 0))?;
            check(SetSecurityDescriptorControl(
                descriptor_ptr,
                SE_DACL_PROTECTED,
                SE_DACL_PROTECTED,
            ))?;
        }
        Ok(Self {
            attributes: SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor_ptr,
                bInheritHandle: 0,
            },
            _user: user,
            _acl: acl,
            _descriptor: descriptor,
        })
    }
}

/// Sends one report to the pipe that stands for the socket at `socket`: to `provider`'s
/// endpoint, with `body` and those `X-Meerkat-*` `headers` that are set. Returns once
/// Meerkat has queued it.
pub fn forward(
    socket: &Path,
    provider: Provider,
    body: &[u8],
    headers: &[(&str, &str)],
) -> io::Result<()> {
    // The receiver refuses an oversized body before reading it. Sending it could
    // block in a write while the receiver waits for us to read the refusal.
    if body.len() > MAX_BODY {
        return Err(io::Error::other("HTTP/1.1 413 Payload Too Large"));
    }
    let pipe = open(&pipe_name(socket))?;
    let target = match provider {
        Provider::Antigravity => return Err(io::ErrorKind::Unsupported.into()),
        Provider::Claude => "/v1/claude",
        Provider::Codex => "/v1/codex",
    };
    let mut request = format!(
        "POST {target} HTTP/1.1\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (name, value) in headers {
        // A value that would end its line is left out.
        if !value.is_empty() && !value.contains(['\r', '\n']) {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    request.push_str("\r\n");
    let mut out = &pipe;
    out.write_all(request.as_bytes())?;
    out.write_all(body)?;
    let mut status = String::new();
    BufReader::new(&pipe)
        .take(MAX_LINE)
        .read_line(&mut status)?;
    match status.split_whitespace().nth(1) {
        Some("204") => Ok(()),
        _ => Err(io::Error::other(status.trim().to_owned())),
    }
}

/// The client's end of pipe `name`, waiting a while for a free instance.
fn open(name: &Path) -> io::Result<File> {
    let connect = || OpenOptions::new().read(true).write(true).open(name);
    for _ in 0..3 {
        match connect() {
            Err(err) if err.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                // SAFETY: a NUL-terminated name.
                unsafe { WaitNamedPipeW(wide(name.as_os_str()).as_ptr(), BUSY_WAIT_MS) };
            }
            done => return done,
        }
    }
    connect()
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}
