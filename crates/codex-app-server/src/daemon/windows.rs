//! Codex's daemon listens on an AF_UNIX socket on Windows too, which tokio cannot reach:
//! the socket is connected blocking, and two threads carry its bytes to and from an
//! in-memory stream that the WebSocket runs over. A monitor's traffic is small.
use super::log_io;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::os::windows::io::FromRawSocket;
use std::path::Path;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use windows_sys::Win32::Networking::WinSock::{
    AF_UNIX, INVALID_SOCKET, SOCK_STREAM, SOCKADDR, SOCKADDR_UN, WSADATA, WSAGetLastError,
    WSAStartup, connect as connect_socket, socket,
};

/// What the in-memory stream holds while one side waits for the other.
const BRIDGE: usize = 64 * 1024;
const CHUNK: usize = 16 * 1024;

pub(super) async fn connect(path: &Path) -> io::Result<DuplexStream> {
    let path = path.to_owned();
    let socket = tokio::task::spawn_blocking(move || open(&path))
        .await
        .map_err(io::Error::other)
        .inspect_err(|e| log_io("socket.worker", e))??;
    bridge(Arc::new(socket))
}

/// A connected AF_UNIX socket, owned as a `TcpStream`: that is a plain owner of a Winsock
/// socket, whose reads, writes, shutdown and close do not depend on its family.
fn open(path: &Path) -> io::Result<TcpStream> {
    let invalid = || {
        let e = io::Error::from(io::ErrorKind::InvalidInput);
        log_io("socket.path", &e);
        e
    };
    let bytes = path.to_str().ok_or_else(invalid)?.as_bytes();
    let mut address = SOCKADDR_UN {
        sun_family: AF_UNIX,
        ..Default::default()
    };
    // Room for the NUL that ends the path.
    if bytes.is_empty() || bytes.contains(&0) || bytes.len() >= address.sun_path.len() {
        return Err(invalid());
    }
    for (to, &from) in address.sun_path.iter_mut().zip(bytes) {
        *to = from as i8;
    }
    let last_error = |stage| {
        let e = io::Error::from_raw_os_error(unsafe { WSAGetLastError() });
        log_io(stage, &e);
        e
    };
    init_winsock()?;
    // SAFETY: no pointers; the socket returned is owned below.
    let raw = unsafe { socket(i32::from(AF_UNIX), SOCK_STREAM, 0) };
    if raw == INVALID_SOCKET {
        return Err(last_error("socket.create"));
    }
    // SAFETY: a new socket that nothing else owns; dropping the stream closes it.
    let stream = unsafe { TcpStream::from_raw_socket(raw as u64) };
    // SAFETY: a valid address of the given size.
    let connected = unsafe {
        connect_socket(
            raw,
            (&address as *const SOCKADDR_UN).cast::<SOCKADDR>(),
            size_of::<SOCKADDR_UN>() as i32,
        )
    };
    if connected != 0 {
        return Err(last_error("socket.connect"));
    }
    Ok(stream)
}

// Keep one process-wide Winsock reference across reconnects. Retry failed startups.
fn init_winsock() -> io::Result<()> {
    static READY: std::sync::Mutex<bool> = std::sync::Mutex::new(false);
    let mut ready = READY.lock().unwrap();
    if *ready {
        return Ok(());
    }
    // SAFETY: plain storage that the call fills.
    let mut data: WSADATA = unsafe { std::mem::zeroed() };
    // SAFETY: version 2.2 and a valid out pointer.
    let started = unsafe { WSAStartup(0x0202, &mut data) };
    if started != 0 {
        let e = io::Error::from_raw_os_error(started);
        log_io("WSAStartup", &e);
        return Err(e);
    }
    *ready = true;
    Ok(())
}

/// The in-memory end of `socket`. Either side ending ends the other: a socket that closes
/// ends the stream, and a dropped stream shuts the socket down.
fn bridge(socket: Arc<TcpStream>) -> io::Result<DuplexStream> {
    let (ours, theirs) = tokio::io::duplex(BRIDGE);
    let (mut from_stream, mut to_stream) = tokio::io::split(theirs);
    // The in-memory stream needs no driver, so the threads wait on it from outside.
    let runtime = tokio::runtime::Handle::current();
    let (reading, writing) = (socket.clone(), socket);
    let waits = runtime.clone();
    std::thread::Builder::new()
        .name("codex-daemon-read".into())
        .spawn(move || {
            let mut buffer = vec![0; CHUNK];
            while let Ok(n @ 1..) = (&*reading)
                .read(&mut buffer)
                .inspect_err(|e| log_io("socket.read", e))
            {
                if waits.block_on(to_stream.write_all(&buffer[..n])).is_err() {
                    break;
                }
            }
            let _ = waits.block_on(to_stream.shutdown());
        })
        .inspect_err(|e| log_io("bridge.spawn_read", e))?;
    std::thread::Builder::new()
        .name("codex-daemon-write".into())
        .spawn(move || {
            let mut buffer = vec![0; CHUNK];
            while let Ok(n @ 1..) = runtime.block_on(from_stream.read(&mut buffer)) {
                if (&*writing)
                    .write_all(&buffer[..n])
                    .inspect_err(|e| log_io("socket.write", e))
                    .is_err()
                {
                    break;
                }
            }
            let _ = writing.shutdown(Shutdown::Both);
        })
        .inspect_err(|e| log_io("bridge.spawn_write", e))?;
    Ok(ours)
}
