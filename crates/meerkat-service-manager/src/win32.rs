//! Windows identity and access primitives the local Host relies on: the current user's
//! SID, security attributes that admit that user alone (the Host's Named Pipe, its stop
//! event), the user behind a process (pipe peers), owner-only files (the Host's private
//! keys) and the instance's stop event. Shared by the Host, its clients, `serve` and the
//! Task Scheduler backend. Not verified on Windows yet.

use std::ffi::{OsStr, c_void};
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::io::{AsRawHandle as _, BorrowedHandle, FromRawHandle as _, OwnedHandle};
use std::path::Path;
use std::sync::Arc;
use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, GetLastError, HLOCAL, LocalFree, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    ConvertStringSidToSidW, GetNamedSecurityInfoW, GetSecurityInfo, SDDL_REVISION_1,
    SE_FILE_OBJECT, SE_KERNEL_OBJECT, SetNamedSecurityInfoW,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACL, ACL_SIZE_INFORMATION, AclSizeInformation, DACL_SECURITY_INFORMATION,
    GetAce, GetAclInformation, GetLengthSid, GetSecurityDescriptorControl,
    GetSecurityDescriptorDacl, GetTokenInformation, IsValidSid, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SE_DACL_PROTECTED,
    SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, EVENT_MODIFY_STATE, GetCurrentProcess, INFINITE, OpenEventW, OpenProcess,
    OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION, ResetEvent, SetEvent,
    WaitForMultipleObjects,
};

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

/// A security identifier, held as its bytes.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Sid(Vec<u8>);

impl Sid {
    /// The user this process runs as.
    pub fn current_user() -> io::Result<Self> {
        // SAFETY: the process pseudo-handle needs no closing.
        Self::of_process_handle(unsafe { GetCurrentProcess() })
    }

    /// The user process `pid` runs as; an error when it cannot be opened, as for most
    /// processes of other users.
    pub fn of_process(pid: u32) -> io::Result<Self> {
        // SAFETY: no pointers; a null result is checked.
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a new handle that nothing else owns.
        let process = unsafe { OwnedHandle::from_raw_handle(raw) };
        Self::of_process_handle(process.as_raw_handle())
    }

    /// A SID in its string form (`S-1-5-…`).
    pub fn parse(text: &str) -> io::Result<Self> {
        let text = wide(OsStr::new(text));
        let mut sid: PSID = std::ptr::null_mut();
        // SAFETY: a NUL-terminated string and a valid out pointer.
        check(unsafe { ConvertStringSidToSidW(text.as_ptr(), &mut sid) })?;
        let _free = Local(sid);
        // SAFETY: the call above returned a valid SID.
        Ok(unsafe { Self::copy(sid) })
    }

    fn of_process_handle(process: windows_sys::Win32::Foundation::HANDLE) -> io::Result<Self> {
        let mut raw = std::ptr::null_mut();
        // SAFETY: a process handle and a valid out pointer.
        check(unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut raw) })?;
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
        let mut buffer = vec![0usize; (needed as usize).div_ceil(size_of::<usize>())];
        // SAFETY: an aligned buffer of the size asked for.
        check(unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                buffer.as_mut_ptr().cast(),
                needed,
                &mut needed,
            )
        })?;
        // SAFETY: the call filled `buffer` with a TOKEN_USER whose SID lies inside it.
        Ok(unsafe { Self::copy((*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid) })
    }

    /// # Safety
    /// `sid` points to a valid SID.
    unsafe fn copy(sid: PSID) -> Self {
        // SAFETY: the caller's SID; GetLengthSid gives its size in bytes.
        unsafe {
            let length = GetLengthSid(sid) as usize;
            Self(std::slice::from_raw_parts(sid.cast::<u8>(), length).to_vec())
        }
    }

    fn as_psid(&self) -> PSID {
        // The Win32 functions taking it only read it.
        self.0.as_ptr().cast_mut().cast()
    }

    /// The string form, as SDDL and Task Scheduler take it.
    pub fn to_string_sid(&self) -> io::Result<String> {
        let mut text = std::ptr::null_mut();
        // SAFETY: a valid SID and a valid out pointer.
        check(unsafe { ConvertSidToStringSidW(self.as_psid(), &mut text) })?;
        let _free = Local(text.cast());
        let mut length = 0;
        // SAFETY: a NUL-terminated string the call allocated, read up to its NUL.
        while unsafe { *text.add(length) } != 0 {
            length += 1;
        }
        // SAFETY: `length` units precede the NUL.
        let units = unsafe { std::slice::from_raw_parts(text, length) };
        String::from_utf16(units).map_err(|_| io::Error::other("a SID that is not UTF-16"))
    }
}

impl std::fmt::Debug for Sid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.to_string_sid() {
            Ok(text) => f.write_str(&text),
            Err(_) => write!(f, "Sid({:02x?})", self.0),
        }
    }
}

/// Memory the system allocated with `LocalAlloc`, freed on drop.
struct Local(*mut c_void);

impl Drop for Local {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: memory the system allocated for this process.
            unsafe { LocalFree(self.0 as HLOCAL) };
        }
    }
}

/// A self-relative security descriptor made from SDDL.
struct Descriptor(Local);

// SAFETY: the descriptor is immutable once made and freed only on drop.
unsafe impl Send for Descriptor {}
// SAFETY: as above; the Win32 calls taking it only read it.
unsafe impl Sync for Descriptor {}

impl Descriptor {
    fn from_sddl(sddl: &str) -> io::Result<Self> {
        let sddl = wide(OsStr::new(sddl));
        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: a NUL-terminated string and a valid out pointer.
        check(unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                std::ptr::null_mut(),
            )
        })?;
        Ok(Self(Local(descriptor)))
    }

    fn dacl(&self) -> io::Result<*mut ACL> {
        let (mut present, mut defaulted) = (0, 0);
        let mut dacl = std::ptr::null_mut();
        // SAFETY: a valid descriptor and valid out pointers.
        check(unsafe {
            GetSecurityDescriptorDacl(self.0.0, &mut present, &mut dacl, &mut defaulted)
        })?;
        if present == 0 || dacl.is_null() {
            return Err(io::Error::other("the descriptor has no DACL"));
        }
        Ok(dacl)
    }
}

/// `SECURITY_ATTRIBUTES` whose protected DACL gives the current user full access and
/// nobody else any: what the Host's pipe and stop event are created with. The default
/// DACL would also let other accounts in (read access for Everyone on a pipe, for one).
pub struct OwnerOnly {
    _descriptor: Descriptor,
    attributes: SECURITY_ATTRIBUTES,
}

// SAFETY: the attributes only point into the immutable descriptor this value owns.
unsafe impl Send for OwnerOnly {}
// SAFETY: as above.
unsafe impl Sync for OwnerOnly {}

impl OwnerOnly {
    pub fn new() -> io::Result<Self> {
        let sid = Sid::current_user()?.to_string_sid()?;
        let descriptor = Descriptor::from_sddl(&format!("D:P(A;;GA;;;{sid})"))?;
        Ok(Self {
            attributes: SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor.0.0,
                bInheritHandle: 0,
            },
            _descriptor: descriptor,
        })
    }

    /// For `CreateNamedPipeW`, `CreateEventW` and the like; valid while `self` lives.
    pub fn as_ptr(&self) -> *const SECURITY_ATTRIBUTES {
        &self.attributes
    }

    /// The same, as Tokio's `ServerOptions::create_with_security_attributes_raw` takes it
    /// (it only reads it).
    pub fn as_raw(&self) -> *mut c_void {
        self.as_ptr().cast_mut().cast()
    }
}

/// Gives `path` a protected DACL for the current user alone, as `0600`/`0700` do on Unix;
/// a directory passes it on to what it holds later.
pub fn restrict_to_current_user(path: &Path) -> io::Result<()> {
    let sid = Sid::current_user()?.to_string_sid()?;
    let inherit = if std::fs::metadata(path)?.is_dir() {
        "OICI"
    } else {
        ""
    };
    let descriptor = Descriptor::from_sddl(&format!("D:P(A;{inherit};FA;;;{sid})"))?;
    let path = wide(path.as_os_str());
    // SAFETY: a NUL-terminated path and a DACL inside the live descriptor.
    let error = unsafe {
        SetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            descriptor.dacl()?,
            std::ptr::null(),
        )
    };
    if error != 0 {
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    Ok(())
}

/// Compare the target directory's owner (following junctions) with the Host's user.
pub fn directory_owned_by_current_user(path: &Path) -> io::Result<bool> {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, READ_CONTROL,
    };
    let directory = std::fs::OpenOptions::new()
        .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    if !directory.metadata()?.is_dir() {
        return Ok(false);
    }
    let mut owner = std::ptr::null_mut();
    let mut descriptor = std::ptr::null_mut();
    // SAFETY: the handle stays open and both out pointers are valid.
    let error = unsafe {
        GetSecurityInfo(
            directory.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    if error != 0 {
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    let _descriptor = Local(descriptor);
    // SAFETY: a non-null owner lies inside the live security descriptor.
    Ok(!owner.is_null() && unsafe { Sid::copy(owner) } == Sid::current_user()?)
}

/// Whether `path`'s DACL is protected and allows only the current user, as
/// [`restrict_to_current_user`] leaves it.
pub fn admits_current_user_alone(path: &Path) -> io::Result<bool> {
    let user = Sid::current_user()?;
    let path = wide(path.as_os_str());
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: a NUL-terminated path and valid out pointers; the descriptor is freed below.
    let error = unsafe {
        GetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    if error != 0 {
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    let descriptor = Local(descriptor);
    // SAFETY: the DACL lies inside the descriptor, alive until the end of this call.
    unsafe { dacl_admits_alone(descriptor.0, dacl, &user) }
}

/// [`admits_current_user_alone`] for an open kernel object, such as a pipe opened with
/// read access.
pub fn handle_admits_current_user_alone(handle: BorrowedHandle<'_>) -> io::Result<bool> {
    let user = Sid::current_user()?;
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: a live handle and valid out pointers; the descriptor is freed below.
    let error = unsafe {
        GetSecurityInfo(
            handle.as_raw_handle(),
            SE_KERNEL_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    if error != 0 {
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    let descriptor = Local(descriptor);
    // SAFETY: the DACL lies inside the descriptor, alive until the end of this call.
    unsafe { dacl_admits_alone(descriptor.0, dacl, &user) }
}

/// Whether `dacl` (inside `descriptor`) is protected and holds one allow entry, for `user`.
///
/// # Safety
/// `descriptor` is a valid security descriptor and `dacl` a valid ACL, or null.
unsafe fn dacl_admits_alone(
    descriptor: PSECURITY_DESCRIPTOR,
    dacl: *mut ACL,
    user: &Sid,
) -> io::Result<bool> {
    if dacl.is_null() {
        // A null DACL lets everyone in.
        return Ok(false);
    }
    let (mut control, mut revision) = (0u16, 0u32);
    // SAFETY: the caller's descriptor; valid out pointers.
    check(unsafe { GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) })?;
    let mut size = ACL_SIZE_INFORMATION::default();
    // SAFETY: the caller's ACL and an out buffer of the right size.
    check(unsafe {
        GetAclInformation(
            dacl,
            (&mut size as *mut ACL_SIZE_INFORMATION).cast(),
            size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    })?;
    if control & SE_DACL_PROTECTED == 0 || size.AceCount != 1 {
        return Ok(false);
    }
    let mut ace: *mut c_void = std::ptr::null_mut();
    // SAFETY: index 0 exists (one ACE).
    check(unsafe { GetAce(dacl, 0, &mut ace) })?;
    let ace = ace.cast::<ACCESS_ALLOWED_ACE>();
    // SAFETY: an ACE inside the ACL; access-allowed ACEs (type 0) hold their SID at SidStart.
    unsafe {
        if (*ace).Header.AceType != 0 {
            return Ok(false);
        }
        let sid: PSID = (&raw mut (*ace).SidStart).cast();
        if IsValidSid(sid) == 0 {
            return Ok(false);
        }
        Ok(Sid::copy(sid) == *user)
    }
}

/// Waits on the instance's stop event ([`crate::stop_event_name`]) on a thread of its own
/// and calls `on_stop` once when it is set. Dropping it stops waiting.
pub struct StopListener {
    cancel: Arc<OwnedHandle>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl StopListener {
    /// Creates the event (this user alone may open it) and waits on it. Call it while
    /// holding the instance lock: no other Host of the instance makes the event then. One
    /// that already exists (a manager still holding the previous Host's) is cleared first,
    /// so a request meant for that Host does not stop this one.
    pub fn spawn(key: &str, on_stop: impl FnOnce() + Send + 'static) -> io::Result<Self> {
        let security = OwnerOnly::new()?;
        let name = wide(OsStr::new(&crate::stop_event_name(key)));
        // SAFETY: valid attributes and a NUL-terminated name; auto-reset, not signaled.
        let raw = unsafe { CreateEventW(security.as_ptr(), 0, 0, name.as_ptr()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: read right after the call that set it.
        let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        // SAFETY: a new handle that nothing else owns.
        let event = unsafe { OwnedHandle::from_raw_handle(raw) };
        if existed {
            // SAFETY: a live event handle.
            check(unsafe { ResetEvent(event.as_raw_handle()) })?;
        }
        // SAFETY: no name, default security; manual-reset, not signaled.
        let raw = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a new handle that nothing else owns.
        let cancel = Arc::new(unsafe { OwnedHandle::from_raw_handle(raw) });
        let thread = {
            let cancel = cancel.clone();
            std::thread::Builder::new()
                .name("meerkat-stop-event".into())
                .spawn(move || {
                    let handles = [event.as_raw_handle(), cancel.as_raw_handle()];
                    // SAFETY: two live handles, owned by this thread and the listener.
                    let woke = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
                    if woke == WAIT_OBJECT_0 {
                        on_stop();
                    }
                })?
        };
        Ok(Self {
            cancel,
            thread: Some(thread),
        })
    }
}

impl Drop for StopListener {
    fn drop(&mut self) {
        // SAFETY: a live event handle.
        unsafe { SetEvent(self.cancel.as_raw_handle()) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Sets the stop event of the instance `key` names; `Ok(false)` when no Host of it waits
/// for one in this session.
pub fn request_stop(key: &str) -> io::Result<bool> {
    let name = wide(OsStr::new(&crate::stop_event_name(key)));
    // SAFETY: a NUL-terminated name.
    let raw = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) };
    if raw.is_null() {
        let error = io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(code) if code as u32 == ERROR_FILE_NOT_FOUND => Ok(false),
            _ => Err(error),
        };
    }
    // SAFETY: a new handle that nothing else owns.
    let event = unsafe { OwnedHandle::from_raw_handle(raw) };
    // SAFETY: a live event handle opened for EVENT_MODIFY_STATE.
    check(unsafe { SetEvent(event.as_raw_handle()) })?;
    Ok(true)
}
