//! Pairing with remote Hosts and reaching them: this desktop's device key (in the login
//! Keychain on macOS, Credential Manager on Windows; other platforms' stores are not
//! implemented yet), and how a saved
//! [`RemoteHostConfig`] becomes a client endpoint. The worker runs all of it; nothing here
//! touches the UI thread.

use crate::host_setup::ConnectFuture;
use crate::hosts::PairRequest;
use meerkat::config::RemoteHostConfig;
use meerkat_client::{
    Backoff, CandidatePeerConnector, Client, ClientError, ClientOptions, CredentialStore,
    DeviceKey, RemoteCredentials,
};
use meerkat_connectivity::managed::{self, ControlClient};
use meerkat_service_manager::InstanceSpec;
use std::sync::Arc;
use std::time::Duration;

/// One connection attempt to a remote Host, handshake included.
pub type PeerConnectFn =
    Arc<dyn Fn(meerkat_client::CandidatePeerConnector) -> ConnectFuture + Send + Sync>;
/// The Keychain item's service; the account names the instance.
const KEYCHAIN_SERVICE: &str = "app.meerkat.desktop";

/// What reaching remote Hosts works with.
#[derive(Clone)]
pub struct RemoteEnv {
    pub store: Arc<dyn CredentialStore>,
    /// The device key's name in `store`.
    pub account: String,
    /// What remote Hosts list this computer as.
    pub device_name: String,
    pub peer_connect: PeerConnectFn,
    /// Between attempts to reach a saved Host not connected yet.
    pub retry: Backoff,
    pub peer_owner: Arc<PeerEndpointOwner>,
    pub options: ClientOptions,
}

/// One live endpoint per instance, shared by every Host and concurrent pairing.
/// The weak cache does not keep sockets awake once clients and pairing release them.
#[derive(Default)]
pub struct PeerEndpointOwner {
    config_dir: Option<std::path::PathBuf>,
    endpoint: tokio::sync::Mutex<std::sync::Weak<meerkat_connectivity::Endpoint>>,
}
impl PeerEndpointOwner {
    fn trust(&self) -> Result<meerkat_connectivity::trust::RelayTrust, ClientError> {
        self.config_dir
            .as_deref()
            .map(meerkat_connectivity::trust::RelayTrust::load)
            .transpose()
            .map(Option::unwrap_or_default)
            .map_err(|e| ClientError::Connect(e.to_string()))
    }
    async fn endpoint(
        &self,
        secret: meerkat_connectivity::SecretKey,
        relays: &[url::Url],
    ) -> Result<Arc<meerkat_connectivity::Endpoint>, ClientError> {
        let mut cached = self.endpoint.lock().await;
        let trust = self.trust()?;
        if let Some(endpoint) = cached.upgrade() {
            if endpoint.id() != secret.public() {
                return Err(ClientError::Connect(
                    "Stored endpoint identity changed while connected".into(),
                ));
            }
            if endpoint.relay_trust() == &trust {
                endpoint
                    .add_relay_urls(relays)
                    .await
                    .map_err(|e| ClientError::Connect(e.to_string()))?;
                return Ok(endpoint);
            }
            endpoint.close().await;
            *cached = Default::default();
        }
        let endpoint = Arc::new(
            meerkat_connectivity::Endpoint::bind_client(
                meerkat_connectivity::ConnectivityConfig {
                    relay_trust: trust,
                    ..Default::default()
                },
                secret,
            )
            .await
            .map_err(|e| ClientError::Connect(e.to_string()))?,
        );
        endpoint
            .add_relay_urls(relays)
            .await
            .map_err(|e| ClientError::Connect(e.to_string()))?;
        *cached = Arc::downgrade(&endpoint);
        Ok(endpoint)
    }
}

pub async fn prepare_endpoint(
    env: &RemoteEnv,
    remote: &RemoteHostConfig,
) -> Result<CandidatePeerConnector, ClientError> {
    let record = &remote.peer;
    if record.binding().host_id != remote.host_id {
        return Err(ClientError::Unauthorized(
            "Saved peer HostId differs from binding".into(),
        ));
    }
    let secret = network_key(env, false).await?;
    let (store, account) = (env.store.clone(), env.account.clone());
    let key = tokio::task::spawn_blocking(move || load_device_key(store.as_ref(), &account))
        .await
        .map_err(|_| ClientError::Connect("Device identity could not be read".into()))??;
    let candidates = record.candidates();
    let initial_relays = if remote.managed.is_some() {
        &[][..]
    } else {
        &candidates.relay_urls
    };
    let endpoint = env
        .peer_owner
        .endpoint(secret.clone(), initial_relays)
        .await?;
    let endpoint_owner = env.peer_owner.clone();
    let endpoint_key = secret.clone();
    let initial_relays = initial_relays.to_vec();
    Ok(CandidatePeerConnector::new(
        endpoint,
        candidates,
        record.binding().clone(),
        RemoteCredentials {
            device_id: remote.device_id.clone(),
            key,
            name: env.device_name.clone(),
        },
    )?
    .with_endpoint_provider(move || {
        let owner = endpoint_owner.clone();
        let secret = endpoint_key.clone();
        let relays = initial_relays.clone();
        async move { owner.endpoint(secret, &relays).await }
    })
    .with_managed_identity(
        secret,
        remote.managed.clone(),
        remote.managed_route_revision,
    ))
}
pub async fn connect(
    env: &RemoteEnv,
    connector: CandidatePeerConnector,
) -> Result<Client, ClientError> {
    (env.peer_connect)(connector).await
}
fn peer_options(env: &RemoteEnv) -> ClientOptions {
    ClientOptions {
        handshake_timeout: Duration::from_secs(35),
        ..env.options.clone()
    }
}

impl RemoteEnv {
    /// The real pairing and connections, with this user's Keychain; one device key per
    /// desktop instance (an isolated `--config-dir` has its own).
    pub fn for_current_user(spec: &InstanceSpec, options: ClientOptions) -> Self {
        let account = if spec.is_default {
            "device-key".to_owned()
        } else {
            format!("device-key:{}", spec.config_dir.display())
        };
        Self {
            peer_owner: Arc::new(PeerEndpointOwner {
                config_dir: Some(spec.config_dir.clone()),
                ..Default::default()
            }),
            options: options.clone(),
            peer_connect: {
                let options = ClientOptions {
                    handshake_timeout: Duration::from_secs(35),
                    ..options.clone()
                };
                Arc::new(move |connector| {
                    Box::pin(Client::connect_with(Arc::new(connector), options.clone()))
                })
            },
            store: credential_store(),
            account,
            device_name: device_name(),
            retry: Backoff {
                initial: Duration::from_secs(1),
                max: Duration::from_secs(30),
            },
        }
    }
}

#[cfg(target_os = "macos")]
fn credential_store() -> Arc<dyn CredentialStore> {
    Arc::new(meerkat_client::KeychainStore::new(KEYCHAIN_SERVICE))
}

/// Windows Credential Manager, under the same service name (not verified on Windows yet).
#[cfg(windows)]
fn credential_store() -> Arc<dyn CredentialStore> {
    Arc::new(meerkat_client::CredentialManagerStore::new(
        KEYCHAIN_SERVICE,
    ))
}

#[cfg(not(any(target_os = "macos", windows)))]
fn credential_store() -> Arc<dyn CredentialStore> {
    let _ = KEYCHAIN_SERVICE;
    Arc::new(NoStore)
}

/// Where no device-key store is implemented yet: remote Hosts cannot be paired.
#[cfg(not(any(target_os = "macos", windows)))]
struct NoStore;

#[cfg(not(any(target_os = "macos", windows)))]
impl CredentialStore for NoStore {
    fn load(&self, _account: &str) -> Result<Option<Vec<u8>>, ClientError> {
        Err(ClientError::Unsupported(
            "device keys are not stored on this platform yet",
        ))
    }
    fn add(&self, _account: &str, _secret: &[u8]) -> Result<bool, ClientError> {
        Err(ClientError::Unsupported(
            "device keys are not stored on this platform yet",
        ))
    }
}

/// This computer's name, read once.
pub(crate) fn this_computer() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(device_name)
}

/// This computer's name, as remote Hosts list it.
fn device_name() -> String {
    #[cfg(unix)]
    let name = {
        let mut buffer = [0u8; 256];
        // SAFETY: the buffer is valid for its length; the result is NUL-terminated on success.
        let ok = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) } == 0;
        ok.then(|| std::ffi::CStr::from_bytes_until_nul(&buffer).ok())
            .flatten()
            .and_then(|name| name.to_str().ok())
            .map(|name| name.trim_end_matches(".local").to_owned())
    };
    #[cfg(not(unix))]
    let name = std::env::var("COMPUTERNAME").ok();
    name.filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "Meerkat Desktop".into())
}

fn load_device_key(store: &dyn CredentialStore, account: &str) -> Result<DeviceKey, ClientError> {
    let bytes = store.load(account)?.ok_or_else(|| {
        ClientError::Connect("Device identity is missing; pair again to repair it".into())
    })?;
    DeviceKey::from_pkcs8(&bytes)
}

/// Provision a key only when the user pairs.
pub async fn device_key(env: &RemoteEnv) -> Result<DeviceKey, ClientError> {
    let (store, account) = (env.store.clone(), env.account.clone());
    tokio::task::spawn_blocking(move || DeviceKey::load_or_create(store.as_ref(), &account))
        .await
        .map_err(|_| ClientError::Connect("the device key could not be read".into()))?
}

/// The independently persisted network identity uses the same instance suffix.
fn endpoint_account(device_account: &str) -> String {
    match device_account.strip_prefix("device-key") {
        Some(suffix) => format!("endpoint-key{suffix}"),
        None => format!("endpoint-key:{device_account}"),
    }
}

/// Reconnect must never create a replacement network identity.
pub async fn network_key(
    env: &RemoteEnv,
    create: bool,
) -> Result<meerkat_connectivity::SecretKey, ClientError> {
    let (store, account) = (env.store.clone(), endpoint_account(&env.account));
    tokio::task::spawn_blocking(move || {
        if create {
            meerkat_client::peer::load_network_key(store.as_ref(), &account)
        } else {
            load_endpoint_key(store.as_ref(), &account)
        }
    })
    .await
    .map_err(|_| ClientError::Connect("Endpoint identity could not be read".into()))?
}

fn load_endpoint_key(
    store: &dyn CredentialStore,
    account: &str,
) -> Result<meerkat_connectivity::SecretKey, ClientError> {
    let bytes: [u8; 32] = store
        .load(account)?
        .ok_or_else(|| {
            ClientError::Connect("Endpoint identity is missing; pair again to repair it".into())
        })?
        .try_into()
        .map_err(|_| ClientError::Connect("Invalid stored endpoint identity".into()))?;
    Ok(meerkat_connectivity::SecretKey::from_bytes(&bytes))
}

/// Pair from a trusted peer invitation. Validate it and any route overrides before
/// provisioning credentials or sending the single-use invitation.
pub async fn pair(
    env: &RemoteEnv,
    request: PairRequest,
    public_identity: impl Fn(String),
) -> Result<RemoteHostConfig, ClientError> {
    use meerkat_client::pairing_link::PeerHostRecord;
    let (code, invitation) = managed::parse_invitation(&request.link).map_err(|_| {
        ClientError::Incompatible(
            "Invalid or unsupported pairing link. Copy a new link from the Host.".into(),
        )
    })?;
    let candidates = edited_candidates(
        code.candidates(),
        request.address.as_deref(),
        request.relay.as_deref(),
    )?;
    let key = device_key(env).await?;
    let secret = network_key(env, true).await?;
    public_identity(secret.public().to_string());
    let cancel = meerkat_connectivity::CancellationToken::new();
    let (endpoint, connection) = tokio::time::timeout(
        Duration::from_secs(meerkat_protocol::connectivity::DIAL_TIMEOUT_SECS),
        async {
            let mut fallback = candidates.clone();
            if let Some(invitation) = &invitation {
                let mut direct = candidates.clone();
                direct.relay_urls.clear();
                if !direct.addresses.is_empty() {
                    let direct_attempt = async {
                        let endpoint = Arc::new(meerkat_connectivity::Endpoint::bind(
                            Default::default(), secret.clone(),
                        ).await?);
                        let connection = endpoint.connect_candidates(&direct, &cancel).await?;
                        Ok::<_, meerkat_connectivity::Error>((endpoint, connection))
                    };
                    if let Ok(Ok(connected)) = tokio::time::timeout(Duration::from_secs(3), direct_attempt).await {
                        return Ok(connected);
                    }
                }
                let ticket = invitation.ticket.as_deref().filter(|_| !fallback.relay_urls.is_empty())
                    .ok_or_else(|| ClientError::Connect("This invitation requires a reachable direct route".into()))?;
                let control = ControlClient::with_trust(invitation.control.clone(), secret.clone(), &env.peer_owner.trust()?)
                    .map_err(|error| ClientError::Connect(error.to_string()))?;
                control.redeem(candidates.endpoint_id, ticket).await
                    .map_err(|error| ClientError::Connect(error.to_string()))?;
                fallback.addresses.clear();
            }
            let initial_relays = if invitation.is_some() { &[][..] } else { &fallback.relay_urls };
            let endpoint = env.peer_owner.endpoint(secret, initial_relays).await?;
            let result = if invitation.is_some() {
                endpoint.connect_discovered(&fallback, &cancel).await
            } else {
                endpoint.connect_candidates(&fallback, &cancel).await
            };
            let connection = result
                .map_err(|e| ClientError::Connect(format!("Peer DNS/QUIC connection failed: {e}. If using a private relay, its operator must authorize this client's EndpointId before pairing.")))?;
            Ok::<_, ClientError>((endpoint, connection))
        },
    ).await.map_err(|_| ClientError::Connect("Peer connection timed out".into()))??;
    let paired = meerkat_client::peer::pair_peer_from_code_with_key(
        connection,
        &code,
        &request.known,
        &env.device_name,
        key,
    )
    .await?;
    let device_id = paired.credentials.device_id.clone();
    let mut record = PeerHostRecord::from_verified_binding(paired.binding, candidates.clone())
        .map_err(|_| ClientError::Protocol("Invalid authenticated Host record".into()))?;
    let connector = CandidatePeerConnector::new(
        endpoint,
        candidates,
        record.binding().clone(),
        paired.credentials,
    )?
    .with_authenticated(paired.peer)
    .await?;
    let client = Client::connect_with(Arc::new(connector), peer_options(env)).await?;
    let welcome = client
        .welcome()
        .ok_or_else(|| ClientError::Protocol("Missing authenticated service welcome".into()))?;
    client.close();
    if welcome.identity.host_id.as_str() != record.binding().host_id {
        return Err(ClientError::Unauthorized(
            "Paired service identity differs from the authenticated binding".into(),
        ));
    }
    let managed = apply_managed_welcome(&mut record, welcome.managed_connection);
    Ok(RemoteHostConfig {
        host_id: welcome.identity.host_id.as_str().into(),
        name: welcome
            .host_name
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| welcome.identity.host_id.as_str().into()),
        alias: None,
        device_id,
        disconnected: false,
        peer: record,
        managed,
        managed_route_revision: 0,
    })
}

pub(crate) fn apply_managed_welcome(
    record: &mut meerkat_client::pairing_link::PeerHostRecord,
    welcome: Option<meerkat_protocol::v1::ManagedConnection>,
) -> Option<managed::ControlConfig> {
    let welcome = welcome?;
    let config = managed::ControlConfig::from_welcome(welcome.clone())?;
    let candidates = record.candidates();
    if !welcome.relay_urls.is_empty()
        && let Ok(relays) = welcome
            .relay_urls
            .iter()
            .map(|relay| url::Url::parse(relay))
            .collect::<Result<Vec<_>, _>>()
    {
        let _ = record.set_routes(candidates.addresses, relays);
    }
    Some(config)
}

/// Explicit route edits affect hints only; all identity pins remain in the public record.
pub fn edit_peer_routes(
    record: &mut meerkat_client::pairing_link::PeerHostRecord,
    address: Option<&str>,
    relay: Option<&str>,
) -> Result<(), ClientError> {
    let candidates = edited_candidates(record.candidates(), address, relay)?;
    record
        .set_routes(candidates.addresses, candidates.relay_urls)
        .map_err(|_| ClientError::Connect("Invalid peer route hints".into()))
}

fn edited_candidates(
    mut current: meerkat_connectivity::candidates::PeerCandidates,
    address: Option<&str>,
    relay: Option<&str>,
) -> Result<meerkat_connectivity::candidates::PeerCandidates, ClientError> {
    current.addresses = match address {
        None => current.addresses,
        Some("") => Vec::new(),
        Some(text) => text
            .lines()
            .map(|line| parse_peer_address(line.trim()))
            .collect::<Result<Vec<_>, _>>()?,
    };
    current.relay_urls = match relay {
        None => current.relay_urls,
        Some("") => Vec::new(),
        Some(text) => text
            .lines()
            .map(|line| {
                url::Url::parse(line.trim())
                    .map_err(|_| ClientError::Connect("Invalid HTTPS relay URL".into()))
            })
            .collect::<Result<Vec<_>, _>>()?,
    };
    current
        .validate()
        .map_err(|_| ClientError::Connect("Invalid peer route hints".into()))?;
    if current.addresses.is_empty() && current.relay_urls.is_empty() {
        return Err(ClientError::Connect("No peer address or relay".into()));
    }
    Ok(current)
}
pub(crate) fn format_peer_address(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}
pub(crate) fn route_text(remote: &RemoteHostConfig) -> (String, String) {
    let candidates = remote.peer.candidates();
    (
        candidates
            .addresses
            .iter()
            .map(|a| format_peer_address(a.host(), a.port()))
            .collect::<Vec<_>>()
            .join("\n"),
        candidates
            .relay_urls
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
}
pub(crate) fn parse_peer_address(
    text: &str,
) -> Result<meerkat_connectivity::candidates::DirectAddress, ClientError> {
    let invalid = || {
        ClientError::Connect(
            "Peer address needs an explicit host:UDP-port (IPv6: [address]:port)".into(),
        )
    };
    meerkat_connectivity::candidates::DirectAddress::parse_authority(text).map_err(|_| invalid())
}

/// Run on the blocking worker. Only a backup containing remote Hosts needs keys.
#[cfg(test)]
mod peer_credentials_tests {
    use super::*;
    use crate::hosts::fake::{FakeRemote, MemoryStore};
    #[test]
    fn endpoint_account_keeps_instance_scope_and_is_always_separate() {
        assert_eq!(endpoint_account("device-key"), "endpoint-key");
        assert_eq!(
            endpoint_account("device-key:/tmp/isolated"),
            "endpoint-key:/tmp/isolated"
        );
        assert_ne!(endpoint_account("custom-account"), "custom-account");
    }
    #[tokio::test]
    async fn unreadable_credentials_fail_visibly_on_blocking_pool_without_writes() {
        struct Unreadable(std::thread::ThreadId);
        impl CredentialStore for Unreadable {
            fn load(&self, _: &str) -> Result<Option<Vec<u8>>, ClientError> {
                assert_ne!(std::thread::current().id(), self.0);
                Err(ClientError::Connect("credential store locked".into()))
            }
            fn add(&self, _: &str, _: &[u8]) -> Result<bool, ClientError> {
                panic!("unreadable keys cannot be replaced")
            }
        }
        let env = RemoteEnv {
            store: Arc::new(Unreadable(std::thread::current().id())),
            ..FakeRemote::new(Vec::new()).env()
        };
        for create in [false, true] {
            assert!(
                network_key(&env, create)
                    .await
                    .unwrap_err()
                    .to_string()
                    .contains("locked")
            );
        }
        assert!(device_key(&env).await.is_err());
    }
    #[tokio::test]
    async fn endpoint_key_is_separate_persistent_and_reconnect_never_creates_it() {
        let env = FakeRemote::new(Vec::new()).env();
        assert!(network_key(&env, false).await.is_err());
        assert_eq!(env.store.load(&env.account).unwrap(), None);
        let first = network_key(&env, true).await.unwrap().public();
        assert_eq!(network_key(&env, false).await.unwrap().public(), first);
        assert!(env.store.load(&env.account).unwrap().is_none());
        assert_eq!(
            env.store
                .load(&endpoint_account(&env.account))
                .unwrap()
                .unwrap()
                .len(),
            32
        );
        let corrupt = Arc::new(MemoryStore::default());
        corrupt
            .add(&endpoint_account(&env.account), &[1; 31])
            .unwrap();
        let env = RemoteEnv {
            store: corrupt.clone(),
            ..env
        };
        assert!(network_key(&env, false).await.is_err());
        assert!(network_key(&env, true).await.is_err());
        assert_eq!(
            corrupt
                .load(&endpoint_account(&env.account))
                .unwrap()
                .unwrap()
                .len(),
            31
        );
    }
}

#[cfg(test)]
#[path = "remote_hosts_peer_tests.rs"]
pub(crate) mod peer_product_tests;
