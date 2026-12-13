//! Presentation projections shared by the desktop views.
pub(crate) mod activity;
pub(crate) mod alert;
pub(crate) mod find;
pub(crate) mod import_dialog;
pub(crate) mod markdown;
pub(crate) mod mission;
pub(crate) mod panel;
pub(crate) mod preview;
pub(crate) mod progress;
pub(crate) mod sidebar;
pub(crate) mod tabs;
pub(crate) mod texts;
use crate::state::State;
pub(crate) fn connection_of(state: &State, id: &meerkat_protocol::view::HostId) -> Option<String> {
    if !state.is_remote_host(id) {
        return None;
    }
    // Only while its client is up, or about to be again: disconnected here or closed, the
    // last route is history.
    let slot = state.hosts.slot(id).filter(|slot| {
        matches!(
            slot.connection_state,
            meerkat_client::ConnectionState::Connected
                | meerkat_client::ConnectionState::Reconnecting
        )
    })?;
    let machine = slot.machine.as_ref()?;
    let locale = state.locale();
    Some(match &machine.route {
        meerkat_client::HostRoute::Unknown => return None,
        meerkat_client::HostRoute::Direct(address) => {
            format!("{} · {address}", locale.text("Direct", "直连"))
        }
        meerkat_client::HostRoute::Relay(name) => {
            format!("{} · {name}", locale.text("Via relay", "经中继"))
        }
    })
}
