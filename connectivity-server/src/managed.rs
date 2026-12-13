//! Deployment-scoped relay authorization. The Host remains authoritative for pairing.
mod https;
pub(super) use https::serve;

use super::{Error, bounded_read};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use http::{HeaderMap, StatusCode};
use iroh_base::{EndpointId, Signature};
use meerkat_connectivity::managed::{ControlConfig, SignedRoute, unix_ms};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs::{File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime},
};
use subtle::ConstantTimeEq;

const HOST_LEASE_MS: u64 = 24 * 60 * 60 * 1000;
const DEVICE_LEASE_MS: u64 = HOST_LEASE_MS;
const INVITATION_LEASE_MS: u64 = 5 * 60 * 1000;
const ROUTE_LEASE_MS: u64 = 2 * 60 * 1000;
const CHALLENGE_LEASE: Duration = Duration::from_secs(30);
const MAX_CHALLENGES: usize = 4096;
const CHALLENGES_PER_SECOND: u32 = 128;
const MAX_HOSTS: usize = 256;
const MAX_DEVICE_RECORDS: usize = 4096;
const MAX_INVITATIONS_PER_HOST: usize = 64;
const MAX_INVITATIONS: usize = 4096;
const MAX_STATE_BYTES: usize = 8 * 1024 * 1024;
const STATE_VERSION: u8 = 1;

type Rejection = StatusCode;
type Reply = Result<Value, Rejection>;
const INVALID: Rejection = StatusCode::BAD_REQUEST;
const DENIED: Rejection = StatusCode::FORBIDDEN;
const CONFLICT: Rejection = StatusCode::CONFLICT;
const UNAVAILABLE: Rejection = StatusCode::SERVICE_UNAVAILABLE;
const RATE_LIMITED: Rejection = StatusCode::TOO_MANY_REQUESTS;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedConfig {
    pub bind_addr: std::net::SocketAddr,
    pub public_origin: String,
    pub deployment_id: String,
    pub secret_file: PathBuf,
    pub state_file: PathBuf,
    #[serde(default)]
    pub disabled_host_endpoint_ids: Vec<EndpointId>,
}

impl ManagedConfig {
    pub(super) fn validate(&self) -> Result<(), Error> {
        self.control().validate().map_err(|_| Error::Config)?;
        if self.secret_file == self.state_file || self.disabled_host_endpoint_ids.len() > MAX_HOSTS
        {
            return Err(Error::Config);
        }
        Ok(())
    }

    fn control(&self) -> ControlConfig {
        ControlConfig {
            origin: self.public_origin.clone(),
            deployment_id: self.deployment_id.clone(),
        }
    }
}

pub(super) struct Managed {
    control: ControlConfig,
    state_file: PathBuf,
    bearer: Vec<u8>,
    _state_lock: File,
    disabled: HashSet<EndpointId>,
    inner: Mutex<Runtime>,
    pub(super) changed: tokio::sync::Notify,
}

struct Runtime {
    challenges: HashMap<String, (EndpointId, Instant)>,
    challenge_bucket: (Instant, u32),
    data: Database,
    snapshot: Option<Snapshot>,
}

#[derive(PartialEq, Eq)]
struct Snapshot {
    size: u64,
    modified: SystemTime,
    #[cfg(unix)]
    unix_identity: (u64, u64, i64, i64),
}

impl Snapshot {
    fn read(path: &Path) -> io::Result<Self> {
        require_private_file(path)?;
        let metadata = File::open(path)?.metadata()?;
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Ok(Self {
            size: metadata.len(),
            modified: metadata.modified()?,
            #[cfg(unix)]
            unix_identity: (
                metadata.dev(),
                metadata.ino(),
                metadata.ctime(),
                metadata.ctime_nsec(),
            ),
        })
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Database {
    version: u8,
    deployment_id: String,
    origin: String,
    hosts: HashMap<EndpointId, Host>,
}

impl Database {
    fn within_limits(&self) -> bool {
        self.hosts.len() <= MAX_HOSTS
            && self
                .hosts
                .values()
                .map(|host| host.devices.len())
                .sum::<usize>()
                <= MAX_DEVICE_RECORDS
            && self
                .hosts
                .values()
                .all(|host| host.invitations.len() <= MAX_INVITATIONS_PER_HOST)
            && self
                .hosts
                .values()
                .map(|host| host.invitations.len())
                .sum::<usize>()
                <= MAX_INVITATIONS
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Host {
    expires: u64,
    devices: HashMap<EndpointId, Device>,
    invitations: HashMap<String, Invitation>,
    route: Option<StoredRoute>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Device {
    revision: u64,
    expires: u64,
    revoked: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Invitation {
    ticket: String,
    expires: u64,
    redeemed_by: Option<EndpointId>,
    closed: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredRoute {
    revision: u64,
    expires: u64,
    signed: SignedRoute,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Challenge {
    endpoint_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    endpoint_id: String,
    nonce: String,
    payload: String,
    signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InvitationId {
    invitation_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Redeem {
    ticket: String,
    host_endpoint_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirm {
    invitation_id: Option<String>,
    device_endpoint_id: String,
    revision: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Revoke {
    device_endpoint_id: String,
    revision: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lookup {
    host_endpoint_id: String,
}

impl std::fmt::Debug for Managed {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Managed").finish_non_exhaustive()
    }
}

impl Managed {
    pub(super) fn open(config: ManagedConfig) -> Result<Self, Error> {
        require_private_file(&config.secret_file).map_err(|_| Error::Managed)?;
        let secret = bounded_read(&config.secret_file, 514).map_err(|_| Error::Managed)?;
        let secret = std::str::from_utf8(&secret)
            .map_err(|_| Error::Managed)?
            .trim_end_matches(['\r', '\n']);
        if !(22..=512).contains(&secret.len())
            || !secret.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return Err(Error::Managed);
        }
        let bearer = format!("Bearer {secret}").into_bytes();
        let disabled = config.disabled_host_endpoint_ids.iter().copied().collect();
        let mut lock_path = config.state_file.as_os_str().to_owned();
        lock_path.push(".lock");
        let state_lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)
            .map_err(|_| Error::Managed)?;
        state_lock.try_lock().map_err(|_| Error::Managed)?;
        let data = match std::fs::symlink_metadata(&config.state_file) {
            Ok(_) => {
                require_private_file(&config.state_file).map_err(|_| Error::Managed)?;
                let bytes = bounded_read(&config.state_file, MAX_STATE_BYTES)
                    .map_err(|_| Error::Managed)?;
                let data: Database = serde_json::from_slice(&bytes).map_err(|_| Error::Managed)?;
                if data.version != STATE_VERSION
                    || data.deployment_id != config.deployment_id
                    || data.origin != config.public_origin
                    || !data.within_limits()
                {
                    return Err(Error::Managed);
                }
                data
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let data = Database {
                    version: STATE_VERSION,
                    deployment_id: config.deployment_id.clone(),
                    origin: config.public_origin.clone(),
                    hosts: HashMap::new(),
                };
                persist(&config.state_file, &data).map_err(|_| Error::Managed)?;
                data
            }
            _ => return Err(Error::Managed),
        };
        let snapshot = Snapshot::read(&config.state_file).map_err(|_| Error::Managed)?;
        Ok(Self {
            control: config.control(),
            state_file: config.state_file,
            bearer,
            _state_lock: state_lock,
            disabled,
            inner: Mutex::new(Runtime {
                challenges: HashMap::new(),
                challenge_bucket: (Instant::now(), 0),
                data,
                snapshot: Some(snapshot),
            }),
            changed: tokio::sync::Notify::new(),
        })
    }

    fn storage_ok(&self, state: &mut Runtime) -> bool {
        if let Some(snapshot) = &state.snapshot
            && Snapshot::read(&self.state_file).is_ok_and(|current| current == *snapshot)
        {
            return true;
        }
        state.snapshot = None;
        false
    }

    pub(super) fn admitted_endpoints(&self) -> HashSet<EndpointId> {
        let Ok(mut state) = self.inner.lock() else {
            return HashSet::new();
        };
        if !self.storage_ok(&mut state) {
            return HashSet::new();
        }
        let Ok(now) = unix_ms() else {
            return HashSet::new();
        };
        self.admitted_at(&state.data, now)
    }

    fn admitted_at(&self, db: &Database, now: u64) -> HashSet<EndpointId> {
        let mut ids = HashSet::new();
        for (&id, host) in &db.hosts {
            if !self.host_live(id, host, now) {
                continue;
            }
            ids.insert(id);
            ids.extend(host.devices.iter().filter_map(|(&device, lease)| {
                (!lease.revoked && lease.expires > now).then_some(device)
            }));
            ids.extend(
                host.invitations
                    .values()
                    .filter(|ticket| !ticket.closed && ticket.expires > now)
                    .filter_map(|ticket| ticket.redeemed_by),
            );
        }
        ids
    }

    fn host_live(&self, id: EndpointId, host: &Host, now: u64) -> bool {
        host.expires > now && !self.disabled.contains(&id)
    }

    pub(super) fn dispatch(&self, operation: &str, headers: &HeaderMap, bytes: &[u8]) -> Reply {
        if operation == "challenge" {
            return self.challenge(parse(bytes)?);
        }
        let host_operation = match operation {
            "register" | "issue" | "confirm" | "revoke" | "cancel" | "publish" => true,
            "redeem" | "lookup" => false,
            _ => return Err(StatusCode::NOT_FOUND),
        };
        if host_operation {
            let mut auth = headers.get_all(http::header::AUTHORIZATION).iter();
            let authorized = auth
                .next()
                .is_some_and(|header| bool::from(header.as_bytes().ct_eq(self.bearer.as_slice())))
                && auth.next().is_none();
            if !authorized {
                return Err(DENIED);
            }
        }
        let envelope: Envelope = parse(bytes)?;
        if envelope.nonce.len() != 43 || envelope.signature.len() != 86 {
            return Err(INVALID);
        }
        let endpoint = endpoint_id(&envelope.endpoint_id)?;
        let signature = signature(&envelope.signature)?;
        let message = [
            "meerkat-managed-v1",
            &self.control.origin,
            &self.control.deployment_id,
            operation,
            &envelope.endpoint_id,
            &envelope.nonce,
            &envelope.payload,
        ]
        .join("\n");
        endpoint
            .verify(message.as_bytes(), &signature)
            .map_err(|_| DENIED)?;
        let mut state = self.inner.lock().map_err(|_| UNAVAILABLE)?;
        let now = unix_ms().map_err(|_| UNAVAILABLE)?;
        if !self.storage_ok(&mut state) {
            return Err(UNAVAILABLE);
        }
        if !state
            .challenges
            .get(&envelope.nonce)
            .is_some_and(|&(id, expires)| id == endpoint && expires > Instant::now())
        {
            return Err(DENIED);
        }
        state.challenges.remove(&envelope.nonce);
        if host_operation && self.disabled.contains(&endpoint) {
            return Err(DENIED);
        }
        let payload = URL_SAFE_NO_PAD
            .decode(envelope.payload)
            .map_err(|_| INVALID)?;
        if operation == "lookup" {
            return self.lookup(&state.data, endpoint, parse(&payload)?, now);
        }

        // Commit before exposing changes to Iroh or answering the request.
        let (next, reply) = if operation == "redeem" {
            let Some(next) = self.redeem(&state.data, endpoint, parse(&payload)?, now)? else {
                return Ok(json!({}));
            };
            (next, json!({}))
        } else {
            let mut next = state.data.clone();
            let reply = self.mutate_host(&mut next, endpoint, operation, &payload, now)?;
            (next, reply)
        };
        state.snapshot = persist(&self.state_file, &next).ok();
        self.changed.notify_one();
        if state.snapshot.is_none() {
            return Err(UNAVAILABLE);
        }
        state.data = next;
        Ok(reply)
    }

    fn challenge(&self, request: Challenge) -> Reply {
        let endpoint = endpoint_id(&request.endpoint_id)?;
        let mut state = self.inner.lock().map_err(|_| UNAVAILABLE)?;
        let now = Instant::now();
        if !self.storage_ok(&mut state) {
            return Err(UNAVAILABLE);
        }
        if now.duration_since(state.challenge_bucket.0) >= Duration::from_secs(1) {
            state.challenge_bucket = (now, 0);
            state.challenges.retain(|_, (_, expires)| *expires > now);
        }
        if state.challenges.len() >= MAX_CHALLENGES
            || state.challenge_bucket.1 >= CHALLENGES_PER_SECOND
        {
            return Err(RATE_LIMITED);
        }
        let nonce = random_token()?;
        state.challenge_bucket.1 += 1;
        state
            .challenges
            .insert(nonce.clone(), (endpoint, now + CHALLENGE_LEASE));
        Ok(json!({"nonce": nonce, "deployment_id": self.control.deployment_id}))
    }

    fn lookup(&self, db: &Database, device: EndpointId, lookup: Lookup, now: u64) -> Reply {
        let host_id = endpoint_id(&lookup.host_endpoint_id)?;
        let host = db.hosts.get(&host_id).ok_or(DENIED)?;
        if !self.host_live(host_id, host, now)
            || !host
                .devices
                .get(&device)
                .is_some_and(|lease| !lease.revoked && lease.expires > now)
        {
            return Err(DENIED);
        }
        let route = host
            .route
            .as_ref()
            .filter(|route| route.expires > now)
            .ok_or(StatusCode::NOT_FOUND)?;
        Ok(json!(route.signed))
    }

    fn redeem(
        &self,
        db: &Database,
        device: EndpointId,
        request: Redeem,
        now: u64,
    ) -> Result<Option<Database>, Rejection> {
        let host_id = endpoint_id(&request.host_endpoint_id)?;
        let host = db
            .hosts
            .get(&host_id)
            .filter(|host| self.host_live(host_id, host, now))
            .ok_or(DENIED)?;
        let (invitation_id, invitation) = host
            .invitations
            .iter()
            .find(|(_, invitation)| {
                !invitation.closed
                    && invitation.expires > now
                    && bool::from(
                        invitation
                            .ticket
                            .as_bytes()
                            .ct_eq(request.ticket.as_bytes()),
                    )
            })
            .ok_or(DENIED)?;
        match invitation.redeemed_by {
            Some(previous) if previous == device => return Ok(None),
            Some(_) => return Err(CONFLICT),
            None => {}
        }
        let mut next = db.clone();
        let invitation = next
            .hosts
            .get_mut(&host_id)
            .and_then(|host| host.invitations.get_mut(invitation_id))
            .expect("redemption target exists in the cloned database");
        invitation.redeemed_by = Some(device);
        Ok(Some(next))
    }

    fn mutate_host(
        &self,
        db: &mut Database,
        endpoint: EndpointId,
        operation: &str,
        bytes: &[u8],
        now: u64,
    ) -> Reply {
        if operation == "register" {
            parse::<Empty>(bytes)?;
            if !db.hosts.contains_key(&endpoint) && db.hosts.len() >= MAX_HOSTS {
                return Err(RATE_LIMITED);
            }
            db.hosts.entry(endpoint).or_default().expires = now + HOST_LEASE_MS;
            return Ok(json!({}));
        }
        let total_devices: usize = db.hosts.values().map(|host| host.devices.len()).sum();
        let total_invitations: usize = db
            .hosts
            .values_mut()
            .map(|host| {
                host.invitations.retain(|_, ticket| ticket.expires > now);
                host.invitations.len()
            })
            .sum();
        let host = db
            .hosts
            .get_mut(&endpoint)
            .filter(|host| self.host_live(endpoint, host, now))
            .ok_or(StatusCode::GONE)?;
        match operation {
            "issue" => issue(host, parse(bytes)?, total_invitations, now),
            "confirm" => confirm(host, parse(bytes)?, total_devices, now),
            "revoke" => revoke(host, parse(bytes)?, total_devices),
            "cancel" => cancel(host, parse(bytes)?, total_invitations, now),
            "publish" => self.publish(host, endpoint, parse(bytes)?, now),
            _ => Err(StatusCode::NOT_FOUND),
        }
    }

    fn publish(
        &self,
        host: &mut Host,
        endpoint: EndpointId,
        signed: SignedRoute,
        now: u64,
    ) -> Reply {
        let record = signed
            .verify(&self.control, endpoint, now)
            .map_err(|_| INVALID)?;
        if record.expires_unix_ms > now + ROUTE_LEASE_MS {
            return Err(INVALID);
        }
        if let Some(previous) = &host.route {
            if record.revision == previous.revision && signed.record == previous.signed.record {
                return Ok(json!({}));
            }
            if record.revision <= previous.revision {
                return Err(CONFLICT);
            }
        }
        host.route = Some(StoredRoute {
            revision: record.revision,
            expires: record.expires_unix_ms,
            signed,
        });
        Ok(json!({}))
    }
}

fn issue(host: &mut Host, request: InvitationId, total: usize, now: u64) -> Reply {
    if !opaque_id(&request.invitation_id) {
        return Err(INVALID);
    }
    if let Some(ticket) = host.invitations.get(&request.invitation_id) {
        if ticket.closed {
            return Err(CONFLICT);
        }
        return Ok(json!({"ticket": ticket.ticket}));
    }
    if total >= MAX_INVITATIONS || host.invitations.len() >= MAX_INVITATIONS_PER_HOST {
        return Err(RATE_LIMITED);
    }
    let ticket = random_token()?;
    host.invitations.insert(
        request.invitation_id,
        Invitation {
            ticket: ticket.clone(),
            expires: now + INVITATION_LEASE_MS,
            redeemed_by: None,
            closed: false,
        },
    );
    Ok(json!({"ticket": ticket}))
}

fn cancel(host: &mut Host, request: InvitationId, total: usize, now: u64) -> Reply {
    if !opaque_id(&request.invitation_id) {
        return Err(INVALID);
    }
    if let Some(ticket) = host.invitations.get_mut(&request.invitation_id) {
        ticket.close();
    } else {
        if total >= MAX_INVITATIONS || host.invitations.len() >= MAX_INVITATIONS_PER_HOST {
            return Err(RATE_LIMITED);
        }
        host.invitations.insert(
            request.invitation_id,
            Invitation {
                ticket: String::new(),
                expires: now + INVITATION_LEASE_MS,
                redeemed_by: None,
                closed: true,
            },
        );
    }
    Ok(json!({}))
}

impl Invitation {
    fn close(&mut self) {
        self.ticket.clear();
        self.redeemed_by = None;
        self.closed = true;
    }
}

fn confirm(host: &mut Host, request: Confirm, total: usize, now: u64) -> Reply {
    let endpoint = endpoint_id(&request.device_endpoint_id)?;
    if request.revision == 0
        || request
            .invitation_id
            .as_deref()
            .is_some_and(|id| !opaque_id(id))
    {
        return Err(INVALID);
    }
    if let Some(previous) = host.devices.get(&endpoint) {
        if request.revision < previous.revision
            || (request.revision == previous.revision && previous.revoked)
        {
            return Err(CONFLICT);
        }
    } else if total >= MAX_DEVICE_RECORDS {
        return Err(RATE_LIMITED);
    }
    host.devices.insert(
        endpoint,
        Device {
            revision: request.revision,
            expires: now + DEVICE_LEASE_MS,
            revoked: false,
        },
    );
    if let Some(ticket) = request
        .invitation_id
        .and_then(|id| host.invitations.get_mut(&id))
    {
        ticket.close();
    }
    Ok(json!({}))
}

fn revoke(host: &mut Host, request: Revoke, total: usize) -> Reply {
    let endpoint = endpoint_id(&request.device_endpoint_id)?;
    if request.revision == 0 {
        return Err(INVALID);
    }
    if let Some(previous) = host.devices.get(&endpoint) {
        if request.revision < previous.revision {
            return Ok(json!({}));
        }
    } else if total >= MAX_DEVICE_RECORDS {
        return Err(RATE_LIMITED);
    }
    host.devices.insert(
        endpoint,
        Device {
            revision: request.revision,
            expires: 0,
            revoked: true,
        },
    );
    for ticket in host.invitations.values_mut() {
        if ticket.redeemed_by == Some(endpoint) {
            ticket.close();
        }
    }
    Ok(json!({}))
}

fn parse<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Rejection> {
    serde_json::from_slice(bytes).map_err(|_| INVALID)
}

fn endpoint_id(value: &str) -> Result<EndpointId, Rejection> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(INVALID);
    }
    value.parse().map_err(|_| INVALID)
}

fn signature(value: &str) -> Result<Signature, Rejection> {
    let bytes = URL_SAFE_NO_PAD.decode(value).map_err(|_| INVALID)?;
    Signature::try_from(bytes.as_slice()).map_err(|_| INVALID)
}

fn opaque_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn random_token() -> Result<String, Rejection> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| UNAVAILABLE)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn require_private_file(path: &Path) -> io::Result<()> {
    let metadata = path.symlink_metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::other(
            "managed credentials and state require regular files",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::other(
                "managed credentials and state require owner-only permissions",
            ));
        }
    }
    Ok(())
}

fn persist(path: &Path, data: &Database) -> io::Result<Snapshot> {
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let bytes = serde_json::to_vec(data)?;
    if bytes.len() > MAX_STATE_BYTES {
        return Err(io::Error::other("managed state limit reached"));
    }
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    #[cfg(unix)]
    File::open(directory)?.sync_all()?;
    Snapshot::read(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroh_base::SecretKey;

    #[test]
    fn managed_leases_expire_and_ticket_retry_cannot_extend_temporary_admission() {
        let dir = tempfile::tempdir().unwrap();
        let mut secret = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        secret.write_all(b"isolated-test-secret-123456").unwrap();
        let managed = Managed::open(ManagedConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            public_origin: "https://control.example".into(),
            deployment_id: "expiry-test".into(),
            secret_file: secret.path().into(),
            state_file: dir.path().join("managed.json"),
            disabled_host_endpoint_ids: vec![],
        })
        .unwrap();
        let host = SecretKey::from_bytes(&[44; 32]).public();
        let temporary = SecretKey::from_bytes(&[45; 32]).public();
        let paired = SecretKey::from_bytes(&[46; 32]).public();
        let now = 1_000_000;
        let mut db = managed.inner.lock().unwrap().data.clone();
        let apply = |db: &mut Database, id, operation: &str, data: Value, now| {
            managed.mutate_host(db, id, operation, &serde_json::to_vec(&data).unwrap(), now)
        };

        apply(&mut db, host, "register", json!({}), now).unwrap();
        let issue = apply(
            &mut db,
            host,
            "issue",
            json!({"invitation_id": "first"}),
            now,
        )
        .unwrap();
        let redemption = || Redeem {
            ticket: issue["ticket"].as_str().unwrap().into(),
            host_endpoint_id: host.to_string(),
        };
        db = managed
            .redeem(&db, temporary, redemption(), now + 1)
            .unwrap()
            .unwrap();
        let invitation_end = now + INVITATION_LEASE_MS;
        assert!(
            managed
                .redeem(&db, temporary, redemption(), invitation_end - 1)
                .unwrap()
                .is_none()
        );
        assert!(
            managed
                .admitted_at(&db, invitation_end - 1)
                .contains(&temporary)
        );
        assert!(
            !managed
                .admitted_at(&db, invitation_end)
                .contains(&temporary)
        );
        assert!(matches!(
            managed.redeem(&db, temporary, redemption(), invitation_end),
            Err(DENIED),
        ));

        let confirmation = json!({"device_endpoint_id": paired.to_string(), "revision": 1});
        apply(&mut db, host, "confirm", confirmation.clone(), now + 1).unwrap();
        let host_end = now + HOST_LEASE_MS;
        assert_eq!(
            managed.admitted_at(&db, host_end - 1),
            HashSet::from([host, paired])
        );
        assert!(managed.admitted_at(&db, host_end).is_empty());
        assert_eq!(
            apply(&mut db, host, "confirm", confirmation.clone(), host_end),
            Err(StatusCode::GONE),
        );

        apply(&mut db, host, "register", json!({}), host_end).unwrap();
        assert!(managed.admitted_at(&db, host_end).contains(&paired));
        let device_end = now + 1 + DEVICE_LEASE_MS;
        assert!(!managed.admitted_at(&db, device_end).contains(&paired));
        let lookup = || Lookup {
            host_endpoint_id: host.to_string(),
        };
        assert_eq!(
            managed.lookup(&db, paired, lookup(), device_end),
            Err(DENIED)
        );
        apply(&mut db, host, "confirm", confirmation, device_end).unwrap();
        assert!(managed.admitted_at(&db, device_end).contains(&paired));

        db.hosts.get_mut(&host).unwrap().route = Some(StoredRoute {
            revision: 1,
            expires: device_end + 1,
            signed: SignedRoute {
                record: "signed-record".into(),
                signature: "signature".into(),
            },
        });
        assert!(managed.lookup(&db, paired, lookup(), device_end).is_ok());
        assert_eq!(
            managed.lookup(&db, paired, lookup(), device_end + 1),
            Err(StatusCode::NOT_FOUND)
        );
    }
}
