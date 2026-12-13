//! One authenticated QUIC control stream runs the existing business session.
use super::auth::AuthenticatedPeer;
use crate::{
    application::Principal,
    transport::{ConnectionSession, Dispatcher},
};

pub struct PeerSession {
    pub authenticated: AuthenticatedPeer,
    pub mobile: Option<crate::remote::mobile::MobileServices>,
}
pub async fn run_peer_session<D: Dispatcher>(
    session: PeerSession,
    dispatcher: D,
) -> std::io::Result<()> {
    let peer = session.authenticated;
    let principal = Principal::Device {
        id: peer.device_id,
        role: peer.role,
    };
    let budget =
        meerkat_connectivity::budget::ConnectionBudget::new(Default::default(), peer.capabilities)
            .map_err(std::io::Error::other)?;
    let network = peer.connection.clone();
    let transport = meerkat_connectivity::control::into_stream_accounted(
        peer.connection,
        peer.control,
        peer.capabilities.max_frame_bytes,
        &budget,
    )
    .await?;
    let (registered, ready) = tokio::sync::oneshot::channel();
    let control = ConnectionSession::run_registered_with_mobile(
        Default::default(),
        principal,
        transport,
        dispatcher,
        Some(super::attachments::ResourceContext {
            network_id: peer.connection_id,
            budget: budget.clone(),
        }),
        Some(registered),
        session.mobile,
    );
    let resources = async {
        if let Ok(connection) = ready.await {
            super::streams::run(network.clone(), connection, budget).await;
            true
        } else {
            false
        }
    };
    tokio::pin!(control);
    tokio::select! {
        _ = &mut control => {},
        registered = resources, if peer.capabilities.max_bulk_streams > 0 => {
            // Registration can close because the bounded handshake is refusing a
            // profile. Let its control future finish the explicit refusal write.
            if !registered { control.await; }
        }
    }
    network.close(b"peer session ended");
    Ok(())
}
