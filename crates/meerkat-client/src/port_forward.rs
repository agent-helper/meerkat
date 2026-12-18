//! Loopback TCP port forwarding over an authenticated peer QUIC connection (RM-001).
//!
//! Listeners bind strictly to `127.0.0.1` on the client side and connect strictly to
//! loopback (`127.0.0.1` / `::1`) on the Host side.

use crate::{ClientError, PeerResources};
use meerkat_connectivity::{PeerStream, attachment};
use meerkat_protocol::{
    connectivity::{MAX_PORT_FORWARD_STREAMS, VERSION},
    v1 as pb,
};
use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use tokio::{net::TcpListener, sync::Semaphore, task::AbortHandle};

fn error(e: impl std::fmt::Display) -> ClientError {
    ClientError::Protocol(e.to_string())
}

/// An active local `127.0.0.1:<local_port>` TCP listener forwarding to a remote Host's
/// loopback `<remote_port>`. Dropping this handle stops accepting and closes the listener.
pub struct LocalPortForward {
    remote_port: u16,
    local_port: u16,
    remapped: bool,
    generation: u64,
    abort: AbortHandle,
}

impl LocalPortForward {
    pub fn remote_port(&self) -> u16 {
        self.remote_port
    }

    pub fn local_port(&self) -> u16 {
        self.local_port
    }

    /// True when `remote_port` was already in use locally and an ephemeral port was chosen.
    pub fn remapped(&self) -> bool {
        self.remapped
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }
}

impl Drop for LocalPortForward {
    fn drop(&mut self) {
        self.abort.abort();
    }
}

impl PeerResources {
    /// Opens a single forwarded bidirectional stream targeting `remote_port` on the Host's
    /// loopback interface.
    pub async fn open_port_forward(&self, remote_port: u16) -> Result<PeerStream, ClientError> {
        if remote_port == 0 {
            return Err(error("invalid port 0"));
        }
        tokio::select! {
            _ = self.connection.closed() => Err(error("connection closed")),
            result = self.open_port_forward_inner(remote_port) => result,
        }
    }

    async fn open_port_forward_inner(&self, remote_port: u16) -> Result<PeerStream, ClientError> {
        if self.connection.is_closed() {
            return Err(error("connection closed"));
        }
        let stream = self.connection.open_bi().await.map_err(error)?;
        let preface = pb::PeerStreamPreface {
            version: VERSION,
            kind: pb::PeerStreamKind::PortForward as i32,
            target_port: u32::from(remote_port),
            ..Default::default()
        };
        if let Err(err) = attachment::write(&stream, &self.budget, &preface).await {
            stream.cancel();
            return Err(error(err));
        }
        let mut status = [0u8; 1];
        match tokio::time::timeout(Duration::from_secs(6), stream.read_exact(&mut status)).await {
            Ok(Ok(())) if status[0] == 0 => Ok(stream),
            Ok(Ok(())) if status[0] == 2 => {
                stream.cancel();
                Err(error(
                    "remote Host reached concurrent port-forward stream limit",
                ))
            }
            Ok(Ok(())) => {
                stream.cancel();
                Err(error(format!(
                    "remote Host refused loopback connection on port {remote_port}"
                )))
            }
            Ok(Err(err)) => {
                stream.cancel();
                Err(error(err))
            }
            Err(_) => {
                stream.cancel();
                Err(error("timed out waiting for remote loopback connection"))
            }
        }
    }

    /// Starts a local loopback listener on `127.0.0.1` forwarding to `remote_port` on this
    /// Host. Prefers binding the same port number so dev servers validating `Host` headers
    /// work without rewriting; falls back to an OS-assigned ephemeral port if occupied.
    pub async fn start_port_forward(
        &self,
        remote_port: u16,
    ) -> Result<LocalPortForward, ClientError> {
        if remote_port == 0 {
            return Err(error("invalid port 0"));
        }
        let preferred = SocketAddr::from((Ipv4Addr::LOCALHOST, remote_port));
        let (listener, remapped) = match TcpListener::bind(preferred).await {
            Ok(listener) => (listener, false),
            Err(_) => {
                let fallback = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
                let listener = TcpListener::bind(fallback)
                    .await
                    .map_err(|e| ClientError::Connect(format!("cannot bind loopback port: {e}")))?;
                (listener, true)
            }
        };
        let local_port = listener
            .local_addr()
            .map_err(|e| ClientError::Connect(format!("cannot read bound loopback port: {e}")))?
            .port();
        let resources = self.clone();
        let generation = self.generation;
        let permits = Arc::new(Semaphore::new(MAX_PORT_FORWARD_STREAMS as usize));
        let handle = tokio::spawn(async move {
            loop {
                let accepted = tokio::select! {
                    _ = resources.connection.closed() => break,
                    result = listener.accept() => result,
                };
                let Ok((tcp, _)) = accepted else {
                    break;
                };
                let _ = tcp.set_nodelay(true);
                let Ok(permit) = permits.clone().try_acquire_owned() else {
                    drop(tcp);
                    continue;
                };
                let resources = resources.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    if let Ok(stream) = resources.open_port_forward(remote_port).await {
                        let _ = stream.bridge_tcp(tcp).await;
                    }
                });
            }
        });
        Ok(LocalPortForward {
            remote_port,
            local_port,
            remapped,
            generation,
            abort: handle.abort_handle(),
        })
    }
}
