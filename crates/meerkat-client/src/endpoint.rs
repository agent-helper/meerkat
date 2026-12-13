use std::sync::Arc;

use meerkat_service_manager::InstancePaths;

use crate::ClientError;
use crate::transport::{self, Connector};

/// Where a Host is reached.
#[derive(Clone, Debug)]
pub enum Endpoint {
    /// Unified authenticated QUIC control connection.
    Peer(crate::PeerConnector),
    /// This user's local Host instance over local IPC (UDS on unix, Named Pipe on Windows).
    Local(InstancePaths),
}

impl Endpoint {
    /// A fresh-stream factory for this endpoint (one stream per connect attempt).
    pub fn connector(&self) -> Result<Arc<dyn Connector>, ClientError> {
        match self {
            Self::Peer(peer) => Ok(Arc::new(peer.clone())),
            Self::Local(paths) => transport::local::connector(paths),
        }
    }
}
