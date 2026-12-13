//! Private-infrastructure transport. Authentication belongs to the Host/client.
pub mod candidates;
mod config;
mod connection;
mod endpoint;
pub mod handshake;
pub mod identity;
pub mod managed;
mod status;
mod stream;
pub mod trust;
pub use config::{ConnectivityConfig, PeerAddress, default_host_udp_port};
pub use connection::PeerConnection;
pub use endpoint::{Endpoint, RelayQadLease};
pub use iroh::{EndpointId, SecretKey};
pub use status::{PathState, SelectedPath};
pub use stream::PeerStream;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid connectivity configuration: {0}")]
    Configuration(&'static str),
    #[error("connection generation cancelled")]
    Cancelled,
    #[error("peer address resolution failed or timed out")]
    Resolving,
    #[error("connection deadline exceeded")]
    Timeout,
    #[error("connection or stream closed")]
    Closed,
    #[error("no configured route to peer")]
    NoRoute,
    #[error("transport failed: {0}")]
    Transport(String),
}
pub type Result<T> = std::result::Result<T, Error>;
fn transport(error: impl std::fmt::Display) -> Error {
    Error::Transport(error.to_string())
}

pub mod control;

pub mod budget;

#[cfg(feature = "test-support")]
pub mod test_support;

pub mod attachment;

pub use tokio_util::sync::CancellationToken;
pub mod frame;

pub mod pairing_link;
