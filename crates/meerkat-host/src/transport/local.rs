//! Local IPC at the instance endpoint, for this OS user only: a Unix domain socket, or on
//! Windows a Named Pipe. Both carry the same frames to the same `ConnectionSession`.
//!
//! The socket lives in the instance's private runtime directory (0700, owned by this user)
//! and is made 0600 at once; each peer is also checked by its OS credentials
//! (`getpeereid` / `SO_PEERCRED`): the same user is the Host's owner, anyone else is
//! refused. Binding comes after the caller holds the instance lock
//! ([`meerkat_service_manager::InstanceGuard`]) and cleared a stale endpoint with it; this
//! listener never removes a path it did not create.
//!
//! The pipe (`\\.\pipe\meerkat-host-<key>`, a machine-wide name) is created with a protected
//! DACL for this user alone, rejects remote clients, and claims its name with
//! `FILE_FLAG_FIRST_PIPE_INSTANCE`: when any process already has a pipe of that name (a
//! second Host, or one that took the name first) binding reports the endpoint in use. Each
//! client's process must run as this user too. It is not the desktop's one-way activation
//! pipe. Not verified on Windows yet.

use super::Dispatcher;
use meerkat_service_manager::InstancePaths;
use std::path::PathBuf;

/// At most this many local connections at once; more are refused with
/// `too_many_connections`.
pub const MAX_CONNECTIONS: usize = 16;

#[derive(Debug, thiserror::Error)]
pub enum LocalError {
    #[error("runtime directory {0} is not a private directory owned by this user")]
    UnsafeRuntimeDir(PathBuf),
    #[error("{} is in use: another Host listens there, or a stale endpoint was not cleared", .0.display())]
    EndpointInUse(PathBuf),
    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },
    #[error("local IPC is not implemented on this platform yet")]
    Unsupported,
}

/// A bound local endpoint, not yet serving.
pub struct LocalListener<D: Dispatcher> {
    #[cfg(unix)]
    inner: unix::Bound,
    #[cfg(windows)]
    inner: pipe::Bound,
    dispatcher: D,
    #[cfg(unix)]
    owner: u32,
    #[cfg(windows)]
    owner: meerkat_service_manager::win32::Sid,
}

impl<D: Dispatcher> LocalListener<D> {
    /// Binds `paths.endpoint`. The caller holds the instance lock and cleared a stale
    /// endpoint first; an existing path is reported, never removed here.
    #[cfg(unix)]
    pub fn bind(paths: &InstancePaths, dispatcher: D) -> Result<Self, LocalError> {
        Ok(Self {
            inner: unix::Bound::new(paths)?,
            dispatcher,
            // SAFETY: geteuid has no preconditions and cannot fail.
            owner: unsafe { libc::geteuid() },
        })
    }

    /// Creates the pipe's first instance, claiming its name. The caller holds the instance
    /// lock first; a name that exists already is reported, never taken over.
    #[cfg(windows)]
    pub fn bind(paths: &InstancePaths, dispatcher: D) -> Result<Self, LocalError> {
        let owner = meerkat_service_manager::win32::Sid::current_user().map_err(|source| {
            LocalError::Io {
                context: "Cannot read this user's SID".into(),
                source,
            }
        })?;
        Ok(Self {
            inner: pipe::Bound::new(paths)?,
            dispatcher,
            owner,
        })
    }

    #[cfg(not(any(unix, windows)))]
    pub fn bind(_paths: &InstancePaths, _dispatcher: D) -> Result<Self, LocalError> {
        Err(LocalError::Unsupported)
    }

    /// Accepts connections until the future is dropped. Runs inside a Tokio runtime with
    /// I/O and time enabled.
    pub async fn serve(self) -> Result<(), LocalError> {
        #[cfg(unix)]
        {
            unix::serve(self.inner, self.owner, self.dispatcher).await
        }
        #[cfg(windows)]
        {
            pipe::serve(self.inner, self.owner, self.dispatcher).await
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = self.dispatcher;
            Err(LocalError::Unsupported)
        }
    }

    /// Serves on a thread of its own; dropping the [`LocalService`] stops it.
    pub fn spawn(self) -> Result<LocalService, LocalError> {
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|source| LocalError::Io {
                context: "Cannot start the local IPC runtime".into(),
                source,
            })?;
        let thread = std::thread::Builder::new()
            .name("meerkat-local-ipc".into())
            .spawn(move || {
                runtime.block_on(async move {
                    tokio::select! {
                        result = self.serve() => {
                            if let Err(error) = result {
                                log::error!("Local IPC stopped: {error}");
                            }
                        }
                        _ = stopped => {}
                    }
                });
                // Dropping the runtime ends every connection task.
            })
            .map_err(|source| LocalError::Io {
                context: "Cannot start the local IPC thread".into(),
                source,
            })?;
        Ok(LocalService {
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    #[cfg(all(test, unix))]
    fn expect_owner(mut self, uid: u32) -> Self {
        self.owner = uid;
        self
    }

    #[cfg(all(test, windows))]
    fn expect_owner(mut self, sid: meerkat_service_manager::win32::Sid) -> Self {
        self.owner = sid;
        self
    }
}

/// Local IPC serving on its own thread. Dropping it stops accepting, closes every local
/// connection and removes the socket it created.
pub struct LocalService {
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for LocalService {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            log::error!("The local IPC thread panicked");
        }
    }
}

#[cfg(unix)]
mod unix {
    use super::{LocalError, MAX_CONNECTIONS};
    use crate::application::Principal;
    use crate::transport::Dispatcher;
    use crate::transport::session::{ConnectionSession, refuse};
    use meerkat_service_manager::InstancePaths;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::PathBuf;
    use std::sync::Arc;

    /// The socket this listener created; removed on drop only while it is still that one.
    pub(super) struct Bound {
        listener: Option<std::os::unix::net::UnixListener>,
        path: PathBuf,
        inode: (u64, u64),
    }

    impl Bound {
        pub(super) fn new(paths: &InstancePaths) -> Result<Self, LocalError> {
            // SAFETY: geteuid has no preconditions and cannot fail.
            let uid = unsafe { libc::geteuid() };
            let dir = &paths.runtime_dir;
            match std::fs::symlink_metadata(dir) {
                Ok(meta) if meta.is_dir() && meta.uid() == uid && meta.mode() & 0o077 == 0 => {}
                _ => return Err(LocalError::UnsafeRuntimeDir(dir.clone())),
            }
            let path = paths.endpoint.clone();
            let listener = std::os::unix::net::UnixListener::bind(&path).map_err(|source| {
                if source.kind() == std::io::ErrorKind::AddrInUse {
                    LocalError::EndpointInUse(path.clone())
                } else {
                    LocalError::Io {
                        context: format!("Cannot listen on {}", path.display()),
                        source,
                    }
                }
            })?;
            // Nobody else can reach it meanwhile: the directory is this user's alone.
            let io = |context: &str| {
                let context = format!("{context} {}", path.display());
                move |source| LocalError::Io { context, source }
            };
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .map_err(io("Cannot restrict"))?;
            let meta = std::fs::symlink_metadata(&path).map_err(io("Cannot inspect"))?;
            listener
                .set_nonblocking(true)
                .map_err(io("Cannot configure"))?;
            Ok(Self {
                listener: Some(listener),
                path,
                inode: (meta.dev(), meta.ino()),
            })
        }
    }

    impl Drop for Bound {
        fn drop(&mut self) {
            drop(self.listener.take());
            if let Ok(meta) = std::fs::symlink_metadata(&self.path)
                && (meta.dev(), meta.ino()) == self.inode
            {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }

    pub(super) async fn serve<D: Dispatcher>(
        mut bound: Bound,
        owner: u32,
        dispatcher: D,
    ) -> Result<(), LocalError> {
        let std_listener = bound.listener.take().expect("a bound listener serves once");
        let listener =
            tokio::net::UnixListener::from_std(std_listener).map_err(|source| LocalError::Io {
                context: format!("Cannot listen on {}", bound.path.display()),
                source,
            })?;
        let slots = Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS));
        let mut connections = tokio::task::JoinSet::new();
        loop {
            let (mut stream, _) = match listener.accept().await {
                Ok(accepted) => accepted,
                Err(error) => {
                    log::warn!("Local IPC accept failed: {error}");
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    continue;
                }
            };
            // Finished connections are reaped as new ones come.
            while connections.try_join_next().is_some() {}
            let peer = stream.peer_cred().map(|cred| cred.uid());
            if peer.as_ref().ok() != Some(&owner) {
                log::warn!("Refused a local peer of another user: {peer:?}");
                connections.spawn(async move { refuse(&mut stream, "forbidden_peer", None).await });
                continue;
            }
            let Ok(slot) = slots.clone().try_acquire_owned() else {
                log::warn!("Refused a local client: {MAX_CONNECTIONS} already connected");
                connections
                    .spawn(async move { refuse(&mut stream, "too_many_connections", None).await });
                continue;
            };
            let dispatcher = dispatcher.clone();
            connections.spawn(async move {
                ConnectionSession::run(Principal::LocalUser, stream, dispatcher).await;
                drop(slot);
            });
        }
    }
}

#[cfg(windows)]
mod pipe {
    use super::{LocalError, MAX_CONNECTIONS};
    use crate::application::Principal;
    use crate::transport::Dispatcher;
    use crate::transport::session::{ConnectionSession, refuse};
    use meerkat_service_manager::InstancePaths;
    use meerkat_service_manager::win32::{OwnerOnly, Sid};
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStrExt as _;
    use std::os::windows::io::OwnedHandle;
    use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, IntoRawHandle as _};
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX,
    };
    use windows_sys::Win32::System::Pipes::{
        CreateNamedPipeW, GetNamedPipeClientProcessId, PIPE_READMODE_BYTE,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };

    /// Each direction's buffer, as Tokio's default.
    const BUFFER: u32 = 64 * 1024;
    /// Pause after a failure to open the next instance.
    const RETRY: Duration = Duration::from_millis(50);

    /// The pipe's first instance, made outside any runtime (overlapped, for Tokio later).
    pub(super) struct Bound {
        first: OwnedHandle,
        name: OsString,
        endpoint: PathBuf,
        security: OwnerOnly,
    }

    impl Bound {
        pub(super) fn new(paths: &InstancePaths) -> Result<Self, LocalError> {
            let endpoint = paths.endpoint.clone();
            let io = |context: &str| {
                let context = format!("{context} {}", endpoint.display());
                move |source| LocalError::Io { context, source }
            };
            let security = OwnerOnly::new().map_err(io("Cannot secure"))?;
            let name = endpoint.as_os_str().to_owned();
            let wide: Vec<u16> = name.encode_wide().chain([0]).collect();
            // SAFETY: a NUL-terminated name; the attributes live through the call, which
            // copies them.
            let handle = unsafe {
                CreateNamedPipeW(
                    wide.as_ptr(),
                    PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    PIPE_UNLIMITED_INSTANCES,
                    BUFFER,
                    BUFFER,
                    0,
                    security.as_ptr(),
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                let source = std::io::Error::last_os_error();
                let code = source.raw_os_error().map(|code| code as u32);
                // A pipe of that name exists: another Host's, or a process that took it.
                return Err(
                    if matches!(code, Some(ERROR_ACCESS_DENIED | ERROR_PIPE_BUSY)) {
                        LocalError::EndpointInUse(endpoint)
                    } else {
                        io("Cannot listen on")(source)
                    },
                );
            }
            Ok(Self {
                // SAFETY: a new handle that nothing else owns.
                first: unsafe { OwnedHandle::from_raw_handle(handle) },
                name,
                endpoint,
                security,
            })
        }
    }

    pub(super) async fn serve<D: Dispatcher>(
        bound: Bound,
        owner: Sid,
        dispatcher: D,
    ) -> Result<(), LocalError> {
        let Bound {
            first,
            name,
            endpoint,
            security,
        } = bound;
        // SAFETY: an overlapped pipe instance this function owns from here on.
        let mut listening = unsafe { NamedPipeServer::from_raw_handle(first.into_raw_handle()) }
            .map_err(|source| LocalError::Io {
                context: format!("Cannot listen on {}", endpoint.display()),
                source,
            })?;
        let slots = Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS));
        let mut connections = tokio::task::JoinSet::new();
        loop {
            let accepted = listening.connect().await;
            // The next client finds an instance while this one is handled.
            let next = next_instance(&name, &security).await;
            let mut stream = std::mem::replace(&mut listening, next);
            if let Err(error) = accepted {
                log::debug!("A local client left before it was accepted: {error}");
                continue;
            }
            // Finished connections are reaped as new ones come.
            while connections.try_join_next().is_some() {}
            let peer = client_user(&stream);
            if peer.as_ref().ok() != Some(&owner) {
                log::warn!("Refused a local client that does not run as this user: {peer:?}");
                connections.spawn(async move { refuse(&mut stream, "forbidden_peer", None).await });
                continue;
            }
            let Ok(slot) = slots.clone().try_acquire_owned() else {
                log::warn!("Refused a local client: {MAX_CONNECTIONS} already connected");
                connections
                    .spawn(async move { refuse(&mut stream, "too_many_connections", None).await });
                continue;
            };
            let dispatcher = dispatcher.clone();
            connections.spawn(async move {
                ConnectionSession::run(Principal::LocalUser, stream, dispatcher).await;
                drop(slot);
            });
        }
    }

    /// Another instance of the pipe, as the first one was made but without claiming the
    /// name; retried while the system refuses (instances or handles running out).
    async fn next_instance(name: &OsString, security: &OwnerOnly) -> NamedPipeServer {
        loop {
            // SAFETY: the attributes outlive the call, which copies them.
            let created = unsafe {
                ServerOptions::new()
                    .reject_remote_clients(true)
                    .in_buffer_size(BUFFER)
                    .out_buffer_size(BUFFER)
                    .create_with_security_attributes_raw(name, security.as_raw())
            };
            match created {
                Ok(server) => return server,
                Err(error) => {
                    log::warn!("Cannot open another local IPC pipe instance: {error}");
                    tokio::time::sleep(RETRY).await;
                }
            }
        }
    }

    /// The user the client's process runs as, as the kernel names that process.
    fn client_user(stream: &NamedPipeServer) -> std::io::Result<Sid> {
        let mut pid = 0;
        // SAFETY: a connected pipe instance and a valid out pointer.
        if unsafe { GetNamedPipeClientProcessId(stream.as_raw_handle(), &mut pid) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Sid::of_process(pid)
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use crate::application::Principal;
    use crate::host::ChangeSink;
    use crate::transport::DispatchConnection;
    use meerkat_protocol::ipc::{read_frame, write_frame};
    use meerkat_protocol::v1 as pb;
    use meerkat_protocol::view::{ClientProfile, ClientReply, ClientRequest, HostIdentity};
    use meerkat_protocol::{decode_frame, encode_frame};
    use meerkat_service_manager::InstanceSpec;
    use meerkat_service_manager::win32::Sid;
    use prost::Message as _;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Clone, Default)]
    struct Counting(Arc<AtomicUsize>);
    struct Nothing;
    impl DispatchConnection for Nothing {
        fn request(&self, _: ClientRequest) -> tokio::sync::oneshot::Receiver<ClientReply> {
            tokio::sync::oneshot::channel().1
        }
    }
    impl Dispatcher for Counting {
        type Connection = Nothing;
        async fn identity(&self) -> Option<HostIdentity> {
            None
        }
        async fn open(
            &self,
            _: Principal,
            _: ClientProfile,
            _: Box<dyn ChangeSink>,
        ) -> Option<(Nothing, HostIdentity)> {
            self.0.fetch_add(1, Ordering::SeqCst);
            None
        }
    }

    #[tokio::test]
    async fn a_client_of_another_user_is_refused_before_the_host_sees_it() {
        let dir = tempfile::tempdir().unwrap();
        let paths = InstancePaths::resolve_in(
            &InstanceSpec {
                config_dir: dir.path().join("config"),
                is_default: false,
            },
            &dir.path().join("run"),
        )
        .unwrap();
        let dispatcher = Counting::default();
        // LocalSystem stands in for another user: this test process is not it.
        let listener = LocalListener::bind(&paths, dispatcher.clone())
            .unwrap()
            .expect_owner(Sid::parse("S-1-5-18").unwrap());
        let serving = tokio::spawn(listener.serve());
        let mut pipe = tokio::net::windows::named_pipe::ClientOptions::new()
            .open(&paths.endpoint)
            .unwrap();
        let hello = encode_frame(&pb::ClientMessage {
            kind: Some(pb::client_message::Kind::ServiceHello(pb::ServiceHello {
                request_id: "hello".into(),
                protocol_revision: meerkat_protocol::view::ProtocolRevision::CURRENT.0,
                profile: pb::ClientProfile::Desktop as i32,
            })),
        });
        let _ = write_frame(&mut pipe, &hello).await;
        let bytes = read_frame(&mut pipe).await.unwrap();
        match pb::HostMessage::decode(decode_frame(&bytes).unwrap().as_slice())
            .unwrap()
            .kind
            .unwrap()
        {
            pb::host_message::Kind::Error(error) => assert_eq!(error.code, "forbidden_peer"),
            other => panic!("{other:?}"),
        }
        assert_eq!(dispatcher.0.load(Ordering::SeqCst), 0);
        serving.abort();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::application::Principal;
    use crate::host::ChangeSink;
    use crate::transport::DispatchConnection;
    use meerkat_protocol::ipc::{read_frame, write_frame};
    use meerkat_protocol::v1 as pb;
    use meerkat_protocol::view::{ClientProfile, ClientReply, ClientRequest, HostIdentity};
    use meerkat_protocol::{decode_frame, encode_frame};
    use meerkat_service_manager::InstanceSpec;
    use prost::Message as _;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Counts registrations; never answers requests.
    #[derive(Clone, Default)]
    struct Counting(Arc<AtomicUsize>);
    struct Nothing;
    impl DispatchConnection for Nothing {
        fn request(&self, _: ClientRequest) -> tokio::sync::oneshot::Receiver<ClientReply> {
            tokio::sync::oneshot::channel().1
        }
    }
    impl Dispatcher for Counting {
        type Connection = Nothing;
        async fn identity(&self) -> Option<HostIdentity> {
            None
        }
        async fn open(
            &self,
            _: Principal,
            _: ClientProfile,
            _: Box<dyn ChangeSink>,
        ) -> Option<(Nothing, HostIdentity)> {
            self.0.fetch_add(1, Ordering::SeqCst);
            None
        }
    }

    fn paths(dir: &std::path::Path) -> InstancePaths {
        InstancePaths::resolve_in(
            &InstanceSpec {
                config_dir: dir.join("config"),
                is_default: false,
            },
            &dir.join("run"),
        )
        .unwrap()
    }

    async fn first_reply(paths: &InstancePaths) -> pb::host_message::Kind {
        let mut stream = tokio::net::UnixStream::connect(&paths.endpoint)
            .await
            .unwrap();
        let hello = encode_frame(&pb::ClientMessage {
            kind: Some(pb::client_message::Kind::ServiceHello(pb::ServiceHello {
                request_id: "hello".into(),
                protocol_revision: meerkat_protocol::view::ProtocolRevision::CURRENT.0,
                profile: pb::ClientProfile::Desktop as i32,
            })),
        });
        let _ = write_frame(&mut stream, &hello).await;
        let bytes = read_frame(&mut stream).await.unwrap();
        pb::HostMessage::decode(decode_frame(&bytes).unwrap().as_slice())
            .unwrap()
            .kind
            .unwrap()
    }

    #[tokio::test]
    async fn a_peer_of_another_user_is_refused_before_the_host_sees_it() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths(dir.path());
        let dispatcher = Counting::default();
        // SAFETY: geteuid has no preconditions and cannot fail.
        let other = unsafe { libc::geteuid() } + 1;
        let listener = LocalListener::bind(&paths, dispatcher.clone())
            .unwrap()
            .expect_owner(other);
        let serving = tokio::spawn(listener.serve());
        match first_reply(&paths).await {
            pb::host_message::Kind::Error(error) => assert_eq!(error.code, "forbidden_peer"),
            other => panic!("{other:?}"),
        }
        assert_eq!(dispatcher.0.load(Ordering::SeqCst), 0);
        serving.abort();
    }

    #[tokio::test]
    async fn a_shared_runtime_directory_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let paths = paths(dir.path());
        std::fs::set_permissions(&paths.runtime_dir, std::fs::Permissions::from_mode(0o755))
            .unwrap();
        assert!(matches!(
            LocalListener::bind(&paths, Counting::default()),
            Err(LocalError::UnsafeRuntimeDir(_))
        ));
    }

    #[test]
    fn an_existing_endpoint_is_reported_not_removed() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths(dir.path());
        std::fs::write(&paths.endpoint, "someone else's").unwrap();
        assert!(matches!(
            LocalListener::bind(&paths, Counting::default()),
            Err(LocalError::EndpointInUse(_))
        ));
        assert_eq!(std::fs::read(&paths.endpoint).unwrap(), b"someone else's");
    }
}
