//! Service transports: where clients of the standard protocol reach the Host.
//!
//! A transport authenticates its peer and turns it into a [`Principal`] (local IPC: the
//! same OS user is the owner); everything after framing is the shared
//! [`ConnectionSession`]: service handshake, requests dispatched through the Host's one
//! dispatcher, replies and subscription deltas through a bounded per-connection queue.
//! Transport identity and business permission stay apart: the session never decides what
//! a principal may do, the dispatcher does.
//!
//! Local IPC uses the OS transport. The remote module manages the QUIC endpoint and
//! authenticates paired devices before opening a service session.

mod local;
mod session;

pub use local::{LocalError, LocalListener, LocalService, MAX_CONNECTIONS};
pub use session::{ConnectionSession, Limits};

use crate::application::Principal;
use crate::host::{ChangeSink, ClientConnection, HostHandle};
use meerkat_protocol::view::{ClientProfile, ClientReply, ClientRequest, HostIdentity};
use std::future::Future;
use tokio::sync::oneshot;

/// The business side a session hands requests to: the Host's thread in production.
pub trait Dispatcher: Clone + Send + Sync + 'static {
    type Connection: DispatchConnection;

    /// Called after service negotiation, before advertising Welcome. A transport
    /// may persist metadata and recheck that this is still its authorized peer.
    fn service_ready(
        &self,
        _profile: ClientProfile,
    ) -> impl Future<Output = Result<(), &'static str>> + Send {
        async { Ok(()) }
    }

    /// The Host's identity without registering a connection; `None` once it has stopped.
    fn identity(&self) -> impl Future<Output = Option<HostIdentity>> + Send;

    /// Registers a connection for `principal`; `None` once the Host has stopped.
    fn open(
        &self,
        principal: Principal,
        profile: ClientProfile,
        changes: Box<dyn ChangeSink>,
    ) -> impl Future<Output = Option<(Self::Connection, HostIdentity)>> + Send;
}

/// One registered connection. Dropping it releases what was the connection's alone.
pub trait DispatchConnection: Send + Sync + 'static {
    fn request_accounted(
        &self,
        request: ClientRequest,
        permit: Option<meerkat_connectivity::budget::MemoryPermit>,
    ) -> oneshot::Receiver<(
        ClientReply,
        Option<meerkat_connectivity::budget::MemoryPermit>,
    )> {
        let response = self.request(request);
        let (send, receive) = oneshot::channel();
        // Independent of the network task: on disconnect the owner must first release
        // its request/deferred read before the decoded-buffer reservation disappears.
        tokio::spawn(async move {
            let result = response.await;
            if let Ok(reply) = result {
                let _ = send.send((reply, permit));
            }
        });
        receive
    }

    fn resource(
        &self,
        _command: crate::remote::peer::attachments::ResourceCommand,
    ) -> oneshot::Receiver<crate::remote::peer::attachments::ResourceResult> {
        let (reply, receiver) = oneshot::channel();
        let _ = reply.send(Err("unsupported"));
        receiver
    }

    /// The reply to `request` alone; a dropped sender means the Host stopped first.
    fn request(&self, request: ClientRequest) -> oneshot::Receiver<ClientReply>;
}

impl Dispatcher for HostHandle {
    type Connection = ClientConnection;

    fn identity(&self) -> impl Future<Output = Option<HostIdentity>> + Send {
        HostHandle::identity(self)
    }

    fn open(
        &self,
        principal: Principal,
        profile: ClientProfile,
        changes: Box<dyn ChangeSink>,
    ) -> impl Future<Output = Option<(ClientConnection, HostIdentity)>> + Send {
        HostHandle::open(self, principal, profile, changes)
    }
}

impl DispatchConnection for ClientConnection {
    fn request_accounted(
        &self,
        request: ClientRequest,
        permit: Option<meerkat_connectivity::budget::MemoryPermit>,
    ) -> oneshot::Receiver<(
        ClientReply,
        Option<meerkat_connectivity::budget::MemoryPermit>,
    )> {
        ClientConnection::request_accounted(self, request, permit)
    }

    fn resource(
        &self,
        command: crate::remote::peer::attachments::ResourceCommand,
    ) -> oneshot::Receiver<crate::remote::peer::attachments::ResourceResult> {
        ClientConnection::resource(self, command)
    }

    fn request(&self, request: ClientRequest) -> oneshot::Receiver<ClientReply> {
        ClientConnection::request(self, request)
    }
}
