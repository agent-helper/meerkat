//! Byte-stream transports. Each connect attempt yields one fresh stream; framing,
//! handshake and request handling are shared above this layer.

pub(crate) mod local;
pub mod peer;

use std::future::Future;
use std::pin::Pin;

use tokio::io::{AsyncRead, AsyncWrite};

use crate::{ClientError, HostMachine};

/// A connected, ordered, reliable byte stream to a Host.
pub trait Transport: AsyncRead + AsyncWrite + Send + Unpin + 'static {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin + 'static> Transport for T {}

pub type BoxTransport = Box<dyn Transport>;
pub type ConnectFuture<'a> = Pin<Box<dyn Future<Output = Result<Opened, ClientError>> + Send + 'a>>;

/// A new stream to a Host, and the computer it runs on as this connection found it.
pub struct Opened {
    pub resources: Option<peer::PeerResources>,
    pub stream: BoxTransport,
    /// Remote routes only: over local IPC the Host runs on this computer.
    pub machine: Option<HostMachine>,
}

impl From<BoxTransport> for Opened {
    fn from(stream: BoxTransport) -> Self {
        Self {
            stream,
            machine: None,
            resources: None,
        }
    }
}

/// Opens a new stream per attempt. Implemented for each [`crate::Endpoint`]; tests and
/// in-process embedders can supply their own (e.g. an in-memory duplex).
pub trait Connector: Send + Sync + 'static {
    fn connect(&self) -> ConnectFuture<'_>;

    fn accept_managed_connection(&self, _config: meerkat_protocol::v1::ManagedConnection) {}

    fn discovered_route(&self) -> Option<peer::DiscoveredRoute> {
        None
    }

    /// Optional network hints from a validated application Welcome.
    fn claim_relay_qad(
        &self,
        _config: meerkat_protocol::v1::RelayQadConfig,
    ) -> Option<meerkat_connectivity::RelayQadLease> {
        None
    }
}
