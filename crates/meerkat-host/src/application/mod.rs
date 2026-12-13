//! The one entry every client request takes, local IPC or remote alike: who asks
//! ([`ClientContext`]) travels with what is asked, and the reply goes back to that request
//! alone instead of being read off the Host's broadcast events.

mod configuration;
mod context;
mod deferred;
mod details;
mod identity;
mod maintenance_ops;
mod management;
mod observation;
mod operations;
mod projection;
mod publication;
mod service_ops;
mod sessions;
pub mod settings;
mod transcripts;
mod workspace;
mod workspace_git;
pub(crate) use workspace_git::WorkspaceRequest;

pub use context::{ClientContext, ClientState, Clients, ConnectionId, Principal};
pub(crate) use deferred::DeferredReads;
pub use deferred::{MAX_DEFERRED, MAX_DEFERRED_PER_CONNECTION, MAX_READS_OUT};
pub(crate) use identity::load_host_id;
pub use management::{
    MAINTENANCE_LEASE, Maintenance, MaintenanceError, MaintenanceLease, PairingFlow,
    RemoteRevisions,
};
pub use observation::DeferredFork;
pub(crate) use operations::{failure, unsupported};
pub(crate) use publication::Publications;
pub use sessions::HistoryJob;
pub(crate) use transcripts::FollowedTranscripts;
pub use transcripts::MAX_FOLLOWED_TRANSCRIPTS;
pub use workspace::{ImportJobRecord, IntegrationJobRecord, WorktreeJobRecord};

/// Where one request's reply goes, answered once and never through the Host's broadcast
/// events; dropped unanswered only when the Host stops or the connection closes first.
pub enum Responder {
    Plain(tokio::sync::oneshot::Sender<meerkat_protocol::view::ClientReply>),
    Accounted {
        reply: tokio::sync::oneshot::Sender<(
            meerkat_protocol::view::ClientReply,
            Option<meerkat_connectivity::budget::MemoryPermit>,
        )>,
        permit: Option<meerkat_connectivity::budget::MemoryPermit>,
    },
}
impl From<tokio::sync::oneshot::Sender<meerkat_protocol::view::ClientReply>> for Responder {
    fn from(reply: tokio::sync::oneshot::Sender<meerkat_protocol::view::ClientReply>) -> Self {
        Self::Plain(reply)
    }
}
impl Responder {
    pub fn send(self, value: meerkat_protocol::view::ClientReply) -> bool {
        match self {
            Self::Plain(reply) => reply.send(value).is_ok(),
            Self::Accounted { reply, permit } => reply.send((value, permit)).is_ok(),
        }
    }
}

/// A request from one connection. The caller's identity is looked up from the connection,
/// never taken from the request, so a client cannot claim another's principal.
#[derive(Clone, Debug)]
pub struct ApplicationRequest {
    pub connection: ConnectionId,
    pub request: meerkat_protocol::view::ClientRequest,
}

pub(crate) mod reply_budget;
mod resources;
