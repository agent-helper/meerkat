use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The only request a duplicate launch may send: show the running instance's main window.
const ACTIVATE: &[u8] = b"meerkat:activate\n";
/// The holder binds its endpoint right after taking the lock; cover that startup gap.
const CONNECT_DEADLINE: Duration = Duration::from_secs(1);
const CONNECT_RETRY: Duration = Duration::from_millis(50);

/// Where a launch for the `chosen` instance holds the single-instance lock: the default
/// instance's own folder, so every desktop on it is one; any other instance in this build's
/// own folder (`build`, [`meerkat_service_manager::InstanceSpec::for_build`]), so one desktop
/// runs per build however its `--config-dir` is spelled, and a debug build runs beside the
/// release's.
pub fn lock_directory(
    chosen: &meerkat_service_manager::InstanceSpec,
    build: &meerkat_service_manager::InstanceSpec,
) -> PathBuf {
    if chosen.is_default {
        chosen.config_dir.clone()
    } else {
        build.config_dir.clone()
    }
}

/// Keeps the process-wide exclusive lock alive until the app exits.
pub struct SingleInstance {
    _file: File,
    directory: PathBuf,
}

impl SingleInstance {
    /// Returns `None` when another instance already holds the lock.
    /// Launches pass the directory [`lock_directory`] picks.
    pub fn acquire(directory: &Path) -> io::Result<Option<Self>> {
        std::fs::create_dir_all(directory)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("instance.lock"))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self {
                _file: file,
                directory: directory.to_owned(),
            })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error),
        }
        // Never unlink the file: another process could lock a replacement inode
        // while the original file is still locked. Closing the handle releases it.
    }

    /// Binds the endpoint duplicate launches use to reach this instance.
    /// Holding the lock proves no other live instance owns an endpoint here.
    pub fn listen(&self) -> io::Result<ActivationListener> {
        platform::listen(&self.directory).map(ActivationListener)
    }
}

/// Asks the instance holding the lock in `directory` to show its main window.
pub fn activate_running(directory: &Path) -> io::Result<()> {
    let deadline = Instant::now() + CONNECT_DEADLINE;
    loop {
        match platform::connect(directory) {
            Ok(mut endpoint) => {
                endpoint.write_all(ACTIVATE)?;
                // FlushFileBuffers waits for the server to consume the bytes before
                // closing the client. Closing before ConnectNamedPipe loses activation.
                #[cfg(windows)]
                endpoint.sync_all()?;
                return Ok(());
            }
            Err(error) if platform::retryable(&error) && Instant::now() < deadline => {
                std::thread::sleep(CONNECT_RETRY)
            }
            Err(error) => return Err(error),
        }
    }
}

pub struct ActivationListener(platform::Listener);

impl ActivationListener {
    /// Calls `on_activate` from a dedicated thread for each valid request.
    /// The thread blocks on the endpoint and lives until the process exits.
    pub fn serve(self, on_activate: impl Fn() + Send + 'static) -> io::Result<()> {
        let listener = self.0;
        std::thread::Builder::new()
            .name("meerkat-activation".into())
            .spawn(move || {
                platform::serve(listener, |request| {
                    let mut message = Vec::with_capacity(ACTIVATE.len());
                    // One byte over the limit distinguishes an exact match from a longer request.
                    let result = request
                        .take(ACTIVATE.len() as u64 + 1)
                        .read_to_end(&mut message);
                    // Windows named pipes report client disconnect as BrokenPipe,
                    // after delivering the request bytes, rather than an EOF read.
                    let complete = result.is_ok()
                        || result.as_ref().is_err_and(|error| {
                            cfg!(windows) && error.kind() == io::ErrorKind::BrokenPipe
                        });
                    match result {
                        _ if complete && message == ACTIVATE => on_activate(),
                        Ok(_) => log::warn!("Ignored malformed activation request"),
                        Err(error) => log::warn!("Cannot read activation request: {error}"),
                    }
                })
            })?;
        Ok(())
    }
}

#[cfg(unix)]
mod platform {
    use std::io::{self, ErrorKind};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    pub type Listener = UnixListener;

    fn endpoint(directory: &Path) -> PathBuf {
        directory.join("instance.sock")
    }

    pub fn listen(directory: &Path) -> io::Result<UnixListener> {
        let path = endpoint(directory);
        // A crashed instance leaves its socket behind; the lock holder may replace it.
        match std::fs::remove_file(&path) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let listener = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        Ok(listener)
    }

    pub fn connect(directory: &Path) -> io::Result<UnixStream> {
        UnixStream::connect(endpoint(directory))
    }

    pub fn retryable(error: &io::Error) -> bool {
        matches!(
            error.kind(),
            ErrorKind::NotFound | ErrorKind::ConnectionRefused
        )
    }

    pub fn serve(listener: UnixListener, mut handle: impl FnMut(&mut UnixStream)) {
        for stream in listener.incoming() {
            match stream {
                Ok(mut stream) => {
                    // A stalled client must not block later activations indefinitely.
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
                    handle(&mut stream);
                }
                Err(error) => {
                    log::warn!("Cannot accept activation request: {error}");
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
    }
}

#[cfg(windows)]
mod platform {
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::path::Path;
    use windows_sys::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GetLastError,
        INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };

    /// The server end of the pipe, read through std's pipe-aware `File`.
    pub type Listener = File;

    /// Pipe names are machine-wide; derive one from the per-user lock directory.
    fn endpoint(directory: &Path) -> String {
        // FNV-1a over the UTF-16 path: stable across launches and releases.
        let hash = directory
            .as_os_str()
            .encode_wide()
            .fold(0xcbf2_9ce4_8422_2325_u64, |hash, unit| {
                (hash ^ u64::from(unit)).wrapping_mul(0x0100_0000_01b3)
            });
        format!(r"\\.\pipe\meerkat-{hash:016x}")
    }

    pub fn listen(directory: &Path) -> io::Result<File> {
        let name: Vec<u16> = endpoint(directory).encode_utf16().chain([0]).collect();
        // SAFETY: `name` is NUL-terminated; null security attributes select the default
        // DACL, which grants write access only to the creating user and administrators.
        let handle = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                0,
                64,
                0,
                std::ptr::null(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: CreateNamedPipeW returned a fresh handle that nothing else owns.
        Ok(unsafe { File::from_raw_handle(handle) })
    }

    pub fn connect(directory: &Path) -> io::Result<File> {
        OpenOptions::new().write(true).open(endpoint(directory))
    }

    pub fn retryable(error: &io::Error) -> bool {
        matches!(
            error.raw_os_error().map(|code| code as u32),
            Some(ERROR_FILE_NOT_FOUND | ERROR_PIPE_BUSY)
        )
    }

    pub fn serve(mut pipe: File, mut handle: impl FnMut(&mut File)) {
        loop {
            // SAFETY: `pipe` owns a valid synchronous server handle for the whole loop.
            let connected = unsafe { ConnectNamedPipe(pipe.as_raw_handle(), std::ptr::null_mut()) }
                != 0
                || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
            if connected {
                // The receiver handles ERROR_BROKEN_PIPE after reading the request.
                handle(&mut pipe);
            } else {
                log::warn!(
                    "Cannot accept activation request: {}",
                    io::Error::last_os_error()
                );
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            // SAFETY: Same owned handle; ready the single pipe instance for the next client.
            unsafe { DisconnectNamedPipe(pipe.as_raw_handle()) };
        }
    }
}
