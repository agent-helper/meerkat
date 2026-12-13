use crate::endpoint::EndpointInner;
use crate::{EndpointId, PathState, PeerStream, Result, transport};
use futures_util::{Stream, StreamExt};
use std::sync::Arc;

pub(crate) struct ConnectionInner {
    pub raw: iroh::endpoint::Connection,
    // Streams keep both connection and endpoint alive; final drop closes the connection.
    pub _endpoint: Arc<EndpointInner>,
    _relay_route: Option<crate::endpoint::RelayRouteLease>,
}
impl Drop for ConnectionInner {
    fn drop(&mut self) {
        self.raw.close(0u32.into(), b"owner released");
    }
}
#[derive(Clone)]
pub struct PeerConnection {
    pub(crate) inner: Arc<ConnectionInner>,
}
impl PeerConnection {
    pub(crate) fn new(raw: iroh::endpoint::Connection, endpoint: Arc<EndpointInner>) -> Self {
        Self {
            inner: Arc::new(ConnectionInner {
                raw,
                _endpoint: endpoint,
                _relay_route: None,
            }),
        }
    }
    pub(crate) fn retain_relay_route(&mut self, lease: crate::endpoint::RelayRouteLease) {
        Arc::get_mut(&mut self.inner)
            .expect("new connection has one owner")
            ._relay_route = Some(lease);
    }
    pub fn local_id(&self) -> EndpointId {
        self.inner._endpoint.id()
    }
    pub async fn closed(&self) {
        self.inner.raw.closed().await;
    }
    pub fn is_closed(&self) -> bool {
        self.inner.raw.close_reason().is_some()
    }
    pub fn remote_id(&self) -> EndpointId {
        self.inner.raw.remote_id()
    }
    pub async fn open_bi(&self) -> Result<PeerStream> {
        let (send, recv) = self.inner.raw.open_bi().await.map_err(transport)?;
        Ok(PeerStream::new(send, recv, self.inner.clone()))
    }
    pub async fn accept_bi(&self) -> Result<PeerStream> {
        let (send, recv) = self.inner.raw.accept_bi().await.map_err(transport)?;
        Ok(PeerStream::new(send, recv, self.inner.clone()))
    }
    pub fn close(&self, reason: &[u8]) {
        self.inner.raw.close(0u32.into(), reason);
    }
    pub fn path(&self) -> PathState {
        crate::status::selected(&self.inner.raw.paths())
    }
    pub fn path_events(&self) -> impl Stream<Item = PathState> + Send + '_ {
        self.inner
            .raw
            .paths_stream()
            .map(|paths| crate::status::selected(&paths))
    }
    pub fn selected_path(&self) -> crate::SelectedPath {
        if self.is_closed() {
            return crate::SelectedPath::Unknown;
        }
        crate::status::selected_detail(&self.inner.raw.paths())
    }
    pub fn selected_path_events(&self) -> impl Stream<Item = crate::SelectedPath> + Send + '_ {
        self.inner
            .raw
            .paths_stream()
            .map(|paths| crate::status::selected_detail(&paths))
    }
    pub fn exporter(&self) -> Result<[u8; 32]> {
        let mut key = [0; 32];
        self.inner
            .raw
            .export_keying_material(
                &mut key,
                meerkat_protocol::connectivity::EXPORTER_LABEL,
                b"",
            )
            .map_err(|_| crate::Error::Closed)?;
        Ok(key)
    }
}
