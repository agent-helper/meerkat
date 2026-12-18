//! Rust protocol client for a Meerkat Host, shared by desktop, the Host CLI and Rust tests.
//!
//! One [`Client`] owns one logical Host connection: transport, service handshake, request
//! IDs, pending replies, timeouts, reconnect with background backoff, and a read model fed
//! by subscription invalidations. It has no GUI dependency: state changes arrive as
//! [`ClientEvent`]s on an async [`EventStream`]; nothing needs to poll.
//!
//! Outcome rules: a request that fails before its frame was handed to the transport is
//! [`ClientError::NotSent`] and may be retried. Once written, a lost reply (timeout,
//! disconnect) is [`ClientError::OutcomeUnknown`]: the Host may have executed it. The client
//! never resends such a request; look it up (same epoch, e.g. by input ID) instead.

mod credentials;
mod endpoint;
pub mod pairing_link;
pub mod peer;
#[cfg(windows)]
pub use credentials::CredentialManagerStore;
#[cfg(target_os = "macos")]
pub use credentials::KeychainStore;
pub use credentials::{CredentialStore, DeviceKey, RemoteCredentials};
mod events;
mod machine;
pub mod maintenance;
mod model;
mod pending;
mod reconnect;
mod session;
mod transport;

pub use endpoint::Endpoint;
pub use events::{ClientEvent, EventStream};
pub use machine::{HostMachine, HostRoute};
pub use maintenance::LocalMaintenance;
pub use model::{CachedResource, WatchId};
pub use pending::{Outcome, PendingRequest};
pub use reconnect::Backoff;
pub use session::{Client, ClientOptions, ConnectionState};
pub use transport::{BoxTransport, ConnectFuture, Connector, Opened, Transport};

use meerkat_protocol::view::{Epoch, OperationFailure};

/// Why a request was refused before any byte of it reached the transport.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotSentReason {
    /// No live connection (reconnecting); cached data is read-only meanwhile.
    Disconnected,
    /// The Host is incompatible or changed identity; the client stopped reconnecting.
    Incompatible,
    /// The Host refused this device; the client stopped reconnecting.
    Unauthorized,
    /// The client was closed.
    Closed,
    /// The bounded send queue is full: the transport is not draining.
    SendQueueFull,
    /// Too many requests are awaiting replies.
    TooManyPending,
    /// The request timed out while still queued.
    Timeout,
    /// The request targets an earlier Host run; the Host restarted since.
    EpochChanged { expected: Epoch, current: Epoch },
    /// The request cannot be encoded within protocol limits.
    Invalid(String),
}

/// Why the outcome of a written request is unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnknownReason {
    Timeout,
    Disconnected,
    Closed,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ClientError {
    #[error("request not sent: {reason:?}")]
    NotSent { reason: NotSentReason },
    /// Written to the transport but no reply: it may have run. Never resent automatically.
    #[error("outcome of request {request_id} is unknown ({reason:?})")]
    OutcomeUnknown {
        request_id: String,
        epoch: Epoch,
        reason: UnknownReason,
    },
    /// The Host handled the request and answered with a failure.
    #[error("request {request_id} failed: {} {}", failure.code, failure.message)]
    Failed {
        request_id: String,
        failure: OperationFailure,
    },
    /// Protocol revision mismatch or a different Host at the endpoint.
    #[error("incompatible Host: {0}")]
    Incompatible(String),
    /// The Host speaks another protocol revision; it told which, and its version.
    #[error(
        "Host speaks protocol revision {host_revision} ({host_version}); this client speaks {}. Update Meerkat and the Host to compatible versions, then try again.",
        meerkat_protocol::view::ProtocolRevision::CURRENT.0
    )]
    RevisionMismatch {
        host_revision: u32,
        host_version: String,
    },
    /// The Host refused this device: revoked, a key that is not the paired one, or a
    /// pairing code that is not current. Retrying does not help.
    #[error("the Host refused this device: {0}")]
    Unauthorized(String),
    /// The endpoint kind has no transport implementation yet.
    #[error("unsupported endpoint: {0}")]
    Unsupported(&'static str),
    /// Connecting or the service handshake failed.
    #[error("cannot connect to Host: {0}")]
    Connect(String),
    /// The Host sent something that violates the protocol.
    #[error("protocol violation: {0}")]
    Protocol(String),
}

impl ClientError {
    /// Whether this Host cannot be talked to as it is, so retrying does not help.
    pub fn is_incompatible(&self) -> bool {
        matches!(self, Self::Incompatible(_) | Self::RevisionMismatch { .. })
    }

    pub(crate) fn not_sent(reason: NotSentReason) -> Self {
        Self::NotSent { reason }
    }
}

pub use transport::peer::{CandidatePeerConnector, DiscoveredRoute, PeerConnector, PeerResources};

mod attachments;
pub use attachments::{AttachmentStream, PreparedAttachment};
mod port_forward;
pub use port_forward::LocalPortForward;
