//! Optional per-instance managed relay credentials and background lease synchronization.

use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use meerkat_connectivity::{
    ConnectivityConfig, Endpoint, EndpointId, SecretKey,
    candidates::{DirectAddress, MAX_DIRECT_ADDRESSES, PeerCandidates},
    managed::{
        ControlClient, ControlConfig, Error as ControlError, RouteRecord, encode_invitation,
        endpoint_hex,
    },
};
use meerkat_protocol::v1 as pb;
use serde::Deserialize;
use serde_json::{Value, json};

use super::devices::{Authorization, DeviceStore};

const LEASE_RENEWAL: Duration = Duration::from_secs(12 * 60 * 60);
const ROUTE_RENEWAL: Duration = Duration::from_secs(60);
const REQUEST_LIMIT: Duration = Duration::from_secs(4);

#[derive(Clone)]
pub(super) struct Control {
    config: ControlConfig,
    client: ControlClient,
    key: std::sync::Arc<str>,
}

impl Control {
    pub fn load(
        dir: &Path,
        endpoint_key: impl FnOnce() -> Result<SecretKey, String>,
    ) -> Result<Option<Self>, String> {
        let remote = dir.join("remote");
        let config: ControlConfig = match std::fs::read(remote.join("managed.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| "invalid managed.json")?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err("cannot read managed.json".into()),
        };
        let path = remote.join("managed-key");
        let metadata =
            std::fs::symlink_metadata(&path).map_err(|_| "cannot inspect managed-key")?;
        if !metadata.is_file() {
            return Err("managed-key must be a private regular file".into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            if metadata.permissions().mode() & 0o077 != 0 {
                return Err("managed-key requires owner-only permissions".into());
            }
        }
        #[cfg(windows)]
        if !meerkat_service_manager::win32::admits_current_user_alone(&path).unwrap_or(false) {
            return Err("managed-key requires owner-only permissions".into());
        }
        if metadata.len() > 514 {
            return Err("invalid managed-key".into());
        }
        let key = std::fs::read_to_string(path).map_err(|_| "cannot read managed-key")?;
        let key = key.trim_end_matches(['\r', '\n']);
        if !(22..=512).contains(&key.len()) || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err("invalid managed-key".into());
        }
        let trust =
            meerkat_connectivity::trust::RelayTrust::load(dir).map_err(|e| e.to_string())?;
        let client = ControlClient::with_trust(config.clone(), endpoint_key()?, &trust)
            .map_err(|_| "invalid managed control origin or deployment ID")?;
        Ok(Some(Self {
            config,
            client,
            key: key.into(),
        }))
    }

    pub fn same_deployment(&self, other: &Self) -> bool {
        self.config == other.config
    }

    pub fn invitation(&self, base: &str, ticket: Option<&str>) -> Result<String, String> {
        encode_invitation(base, &self.config, ticket)
            .map_err(|_| "invalid managed invitation".into())
    }

    pub fn welcome(&self, relay_urls: Vec<String>) -> pb::ManagedConnection {
        pb::ManagedConnection {
            control_origin: self.config.origin.clone(),
            deployment_id: self.config.deployment_id.clone(),
            relay_urls,
            relay_ready: false,
        }
    }

    async fn request<T: serde::Serialize, R: serde::de::DeserializeOwned>(
        &self,
        op: &str,
        payload: &T,
    ) -> Result<R, ControlError> {
        tokio::time::timeout(
            REQUEST_LIMIT,
            self.client.call(op, payload, Some(self.key.as_ref())),
        )
        .await
        .map_err(|_| ControlError::Unavailable)?
    }

    pub async fn issue(&self, invitation_id: &str, register: bool) -> Result<String, ControlError> {
        #[derive(Deserialize)]
        struct Issued {
            ticket: String,
        }

        if register {
            self.request::<_, Value>("register", &json!({})).await?;
        }
        let payload = json!({ "invitation_id": invitation_id });
        let issued: Issued = match self.request("issue", &payload).await {
            Err(ControlError::NotRegistered) if !register => {
                self.request::<_, Value>("register", &json!({})).await?;
                self.request("issue", &payload).await?
            }
            result => result?,
        };
        Ok(issued.ticket)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Route {
    endpoint_id: String,
    direct: Vec<String>,
    relays: Vec<String>,
}

impl Route {
    pub fn new(candidates: PeerCandidates) -> Self {
        Self {
            endpoint_id: endpoint_hex(candidates.endpoint_id),
            direct: candidates
                .addresses
                .iter()
                .map(DirectAddress::authority)
                .collect(),
            relays: candidates
                .relay_urls
                .iter()
                .map(ToString::to_string)
                .collect(),
        }
    }

    fn record(&self, revision: u64) -> RouteRecord {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_millis() as u64);
        RouteRecord {
            endpoint_id: self.endpoint_id.clone(),
            revision,
            // Allow small clock differences between the control service and Host.
            expires_unix_ms: now + 115_000,
            direct: self.direct.clone(),
            relays: self.relays.clone(),
        }
    }
}

pub(super) fn configured_candidates(
    config: &ConnectivityConfig,
    endpoint_id: EndpointId,
) -> Result<PeerCandidates, String> {
    let candidates = PeerCandidates {
        endpoint_id,
        addresses: config
            .advertised_addrs
            .iter()
            .map(|authority| DirectAddress::parse_authority(authority))
            .collect::<Result<_, _>>()
            .map_err(|error| error.to_string())?,
        relay_urls: config.relay_urls.clone(),
    };
    candidates.validate().map_err(|error| error.to_string())?;
    Ok(candidates)
}

/// Combine current LAN/IPv6, configured and discovered UDP addresses within the candidate cap.
pub(super) fn candidates(configured: &PeerCandidates, endpoint: &Endpoint) -> PeerCandidates {
    let local = super::addresses::for_listeners(&endpoint.bound_addrs(), MAX_DIRECT_ADDRESSES);
    let discovered = endpoint.address().direct_addrs;
    let numeric = |address: std::net::SocketAddr| {
        let ip = address.ip();
        if ip.is_unspecified() || ip.is_multicast() || ip.is_loopback() {
            return None;
        }
        DirectAddress::new(ip.to_string(), address.port()).ok()
    };
    let mut addresses = Vec::new();
    for address in local
        .into_iter()
        .filter_map(numeric)
        .chain(configured.addresses.iter().cloned())
        .chain(discovered.into_iter().filter_map(numeric))
    {
        if addresses.len() == MAX_DIRECT_ADDRESSES {
            break;
        }
        if !addresses.contains(&address) {
            addresses.push(address);
        }
    }
    PeerCandidates {
        endpoint_id: configured.endpoint_id,
        addresses,
        relay_urls: configured.relay_urls.clone(),
    }
}

#[derive(Default)]
pub(super) struct Leases {
    registered: Option<Instant>,
    published: Option<(Route, Instant)>,
    confirmed: HashMap<String, (u64, Instant)>,
    cancellations: HashMap<String, Instant>,
}

pub(super) struct Sync {
    register: bool,
    route: Option<(Route, RouteRecord)>,
    authorizations: Vec<(bool, Authorization)>,
    cancellations: Vec<String>,
}

#[derive(Default)]
pub(super) struct Synced {
    registration_lost: bool,
    registered: bool,
    published: Option<Route>,
    authorizations: Vec<(bool, Authorization)>,
    cancellations: Vec<String>,
}

impl Leases {
    pub fn ready(&self, authorization: &Authorization) -> bool {
        self.confirmed
            .get(&authorization.device_endpoint_id)
            .is_some_and(|(revision, time)| {
                *revision == authorization.revision && time.elapsed() < LEASE_RENEWAL * 2
            })
    }

    pub fn registered(&self) -> bool {
        self.registered
            .is_some_and(|time| time.elapsed() < LEASE_RENEWAL)
    }

    pub fn cancel(&mut self, invitation: String, expires: Instant) {
        self.cancellations.insert(invitation, expires);
    }

    pub fn prepare(&mut self, store: &mut DeviceStore, route: Option<Route>) -> Option<Sync> {
        let now = Instant::now();
        self.cancellations.retain(|_, expires| *expires > now);
        let listening = route.is_some();
        let register = listening && self.registered.is_none_or(|t| t.elapsed() >= LEASE_RENEWAL);
        let route = route
            .filter(|route| {
                self.published.as_ref().is_none_or(|(previous, time)| {
                    previous != route || time.elapsed() >= ROUTE_RENEWAL
                })
            })
            .and_then(|route| match store.next_managed_revision() {
                Ok(revision) => Some((route.clone(), route.record(revision))),
                Err(error) => {
                    log::warn!("Cannot persist managed route revision: {error}");
                    None
                }
            });

        let authorizations: Vec<_> = store
            .managed_authorizations()
            .filter(|(active, authorization)| {
                !active
                    || listening
                        && self
                            .confirmed
                            .get(&authorization.device_endpoint_id)
                            .is_none_or(|(revision, time)| {
                                *revision != authorization.revision
                                    || time.elapsed() >= LEASE_RENEWAL
                            })
            })
            .map(|(active, authorization)| (active, authorization.clone()))
            .collect();
        let cancellations: BTreeSet<_> = self
            .cancellations
            .keys()
            .chain(store.managed_cancellations())
            .cloned()
            .collect();
        if !register && route.is_none() && authorizations.is_empty() && cancellations.is_empty() {
            return None;
        }
        Some(Sync {
            register,
            route,
            authorizations,
            cancellations: cancellations.into_iter().collect(),
        })
    }

    pub fn apply(&mut self, store: &mut DeviceStore, synced: Synced) {
        if synced.registration_lost {
            self.registered = None;
            self.published = None;
            self.confirmed.clear();
            return;
        }
        let now = Instant::now();
        if synced.registered {
            self.registered = Some(now);
        }
        if let Some(route) = synced.published {
            self.published = Some((route, now));
        }
        for id in &synced.cancellations {
            self.cancellations.remove(id);
        }
        if let Err(error) = store.acknowledge_cancellations(&synced.cancellations) {
            log::warn!("Cannot persist managed invitation cancellation: {error}");
        }
        for (active, authorization) in synced.authorizations {
            let endpoint = authorization.device_endpoint_id;
            let result = if active {
                self.confirmed
                    .insert(endpoint.clone(), (authorization.revision, now));
                store.acknowledge_confirmation(&endpoint, authorization.revision)
            } else {
                self.confirmed.remove(&endpoint);
                store.acknowledge_revocation(&endpoint, authorization.revision)
            };
            if let Err(error) = result {
                log::warn!("Cannot persist managed relay synchronization: {error}");
            }
        }
    }
}

impl Sync {
    pub async fn run(self, control: Control) -> Synced {
        let mut synced = Synced::default();
        if self.register {
            if control
                .request::<_, Value>("register", &json!({}))
                .await
                .is_err()
            {
                return synced;
            }
            synced.registered = true;
        }
        if let Some((route, record)) = self.route
            && let Ok(signed) = control.client.sign_route(&record)
        {
            match control.request::<_, Value>("publish", &signed).await {
                Ok(_) => synced.published = Some(route),
                Err(ControlError::NotRegistered) => {
                    synced.registration_lost = true;
                    return synced;
                }
                Err(_) => {}
            }
        }
        for id in self.cancellations {
            match control
                .request::<_, Value>("cancel", &json!({ "invitation_id": &id }))
                .await
            {
                Ok(_) => synced.cancellations.push(id),
                Err(ControlError::NotRegistered) => {
                    synced.registration_lost = true;
                    return synced;
                }
                Err(_) => {}
            }
        }
        // A bad request cannot block the other devices. Cap concurrency to keep
        // renewal time bounded when several devices have leases due together.
        use futures_util::{StreamExt as _, stream};
        let authorizations: Vec<_> = stream::iter(self.authorizations)
            .map(|(active, authorization)| {
                let control = &control;
                async move {
                    let operation = if active { "confirm" } else { "revoke" };
                    let result = control.request::<_, Value>(operation, &authorization).await;
                    (result, active, authorization)
                }
            })
            .buffer_unordered(8)
            .collect()
            .await;
        for (result, active, authorization) in authorizations {
            match result {
                Ok(_) => synced.authorizations.push((active, authorization)),
                Err(ControlError::NotRegistered) => synced.registration_lost = true,
                Err(_) => {}
            }
        }
        synced
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_registration_loss_republishes_after_reregistering() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = DeviceStore::load(&dir.path().join("devices.json")).unwrap();
        let route = Route {
            endpoint_id: endpoint_hex(SecretKey::generate().public()),
            direct: vec!["192.0.2.1:47615".into()],
            relays: Vec::new(),
        };
        let mut leases = Leases {
            registered: Some(Instant::now()),
            published: Some((route.clone(), Instant::now())),
            ..Default::default()
        };
        assert!(leases.prepare(&mut store, Some(route.clone())).is_none());
        leases.apply(
            &mut store,
            Synced {
                registration_lost: true,
                ..Default::default()
            },
        );
        let retry = leases.prepare(&mut store, Some(route)).unwrap();
        assert!(retry.register);
        assert!(retry.route.is_some());
    }
}
