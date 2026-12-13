#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathState {
    Direct,
    Relay,
    Unknown,
}

pub(crate) fn selected(paths: &iroh::endpoint::PathList<'_>) -> PathState {
    match paths.iter().find(|p| p.is_selected()) {
        Some(p) if p.is_relay() => PathState::Relay,
        Some(_) => PathState::Direct,
        None => PathState::Unknown,
    }
}

/// The transport address selected for application traffic, never inferred from hints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectedPath {
    Direct(std::net::SocketAddr),
    Relay(url::Url),
    Unknown,
}
pub(crate) fn selected_detail(paths: &iroh::endpoint::PathList<'_>) -> SelectedPath {
    match paths
        .iter()
        .find(|p| p.is_selected())
        .map(|p| p.remote_addr().clone())
    {
        Some(iroh::TransportAddr::Ip(address)) => SelectedPath::Direct(address),
        Some(iroh::TransportAddr::Relay(url)) => SelectedPath::Relay(url.into()),
        _ => SelectedPath::Unknown,
    }
}
