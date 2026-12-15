//! Test-only stand-ins for this machine's Host service: the shared service manager over its
//! in-memory OS backend in temporary directories, and a scripted Host that speaks the
//! standard service frames over in-memory streams whenever that backend says it runs.
//! Nothing here touches launchd, the user's LaunchAgents or real Meerkat directories.

#[cfg(unix)]
use crate::host_package::{HostPackage, StagedFile, Verification};
use crate::host_setup::{ConnectFn, MaintenanceEnv, SetupEnv};
use meerkat_client::maintenance::{StopError, Stopped};
use meerkat_client::{
    Backoff, BoxTransport, Client, ClientError, ClientOptions, ConnectFuture, Connector,
    HostMachine, Opened,
};
use meerkat_protocol::ipc::{read_frame, write_frame};
use meerkat_protocol::v1 as pb;
use meerkat_protocol::view::{
    ClientOperation, ClientReply, ClientReplyPayload, ClientRequest, DesktopSnapshot, Epoch,
    HostId, HostIdentity, HostSettings, HostSettingsSnapshot, InputRecord, InputState,
    OperationAcknowledged, OperationFailure, ProtocolRevision, Provider, ResourceChange,
    ResourceChanges, ResourceContext, ResourceKey, SessionAddress, SessionOperation,
    SettingsUpdateOutcome, SubscriptionOperation, SubscriptionReady,
};
use meerkat_protocol::{decode_frame, encode_frame};
use meerkat_service_manager::testing::{BackendCall, FakeBackend};
use meerkat_service_manager::{
    HostIncarnation, InstallRequest, InstallRoot, InstallSource, InstancePaths, InstanceSpec,
    MaintenanceControl, MaintenanceError, MaintenanceLease, ServiceManager,
};
use prost::Message as _;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncWriteExt, DuplexStream, ReadHalf, WriteHalf};

pub(crate) const HOST_ID: &str = "host-under-test";
pub(crate) const EPOCH: &str = "epoch-1";

pub(crate) fn identity() -> HostIdentity {
    HostIdentity {
        host_id: HostId::new(HOST_ID).unwrap(),
        epoch: Epoch::new(EPOCH).unwrap(),
        protocol_revision: ProtocolRevision::CURRENT,
        service_version: "0.1.0-test".into(),
        process_id: Some(4242),
        os_name: None,
        os_version: None,
        config_dir: None,
    }
}

pub(crate) fn host_id() -> HostId {
    HostId::new(HOST_ID).unwrap()
}

pub(crate) fn session() -> SessionAddress {
    SessionAddress::new(Provider::Claude, "session-1").unwrap()
}

/// How the scripted Host behaves, and what it was asked.
pub(crate) struct FakeHost {
    pub loading_usage: Option<meerkat_protocol::view::Provider>,
    pub identity: HostIdentity,
    /// Answers connections while it runs; `false`: up, but nothing answers.
    pub answering: bool,
    /// Refuses every handshake as a different protocol revision.
    pub incompatible: bool,
    /// Refuses every handshake as a revision mismatch that names this Host's protocol
    /// revision and version.
    pub mismatch: Option<(u32, String)>,
    /// Runs outside the service (a foreground `serve`): reachable whatever the backend says.
    pub outside: bool,
    /// What its device handshake says of its computer, reached as a remote Host.
    pub machine: HostMachine,
    /// The settings revision its snapshots carry.
    pub settings_revision: u64,
    /// The next input is taken and the connection dropped without a reply.
    pub drop_next_submit: bool,
    /// With `drop_next_submit`: the Host then restarts, so it comes back in another run.
    pub restart_after_drop: bool,
    /// Inputs it took, by input ID, for `ReadInput`.
    inputs: HashMap<String, SessionAddress>,
    /// Every operation received, in order, the client's own subscribe/read ones included.
    pub received: Vec<ClientOperation>,
    /// The open connections, to push changes to.
    connections: Vec<Connection>,
    next_connection: u64,
}

/// One open connection: where its outgoing frames go (`None` closes it) and what it
/// subscribed to, by subscription ID, with the publication revision each is at.
struct Connection {
    id: u64,
    outgoing: tokio::sync::mpsc::UnboundedSender<Option<pb::host_message::Kind>>,
    subscriptions: HashMap<String, (Vec<ResourceKey>, u64)>,
}

impl FakeHost {
    pub(crate) fn new(identity: HostIdentity) -> Self {
        Self {
            identity,
            loading_usage: None,
            answering: true,
            incompatible: false,
            mismatch: None,
            outside: false,
            machine: HostMachine {
                name: "Studio Mac".into(),
                route: meerkat_client::HostRoute::Direct("192.168.50.20".into()),
            },
            settings_revision: 7,
            drop_next_submit: false,
            restart_after_drop: false,
            inputs: HashMap::new(),
            received: Vec::new(),
            connections: Vec::new(),
            next_connection: 0,
        }
    }

    /// `key` changed: every subscription of it is told, as the Host's publication does.
    pub(crate) fn publish(&mut self, key: &ResourceKey) {
        for connection in &mut self.connections {
            for (subscription_id, (keys, revision)) in &mut connection.subscriptions {
                if !keys.contains(key) {
                    continue;
                }
                let from_revision = *revision;
                *revision += 1;
                let changes = ResourceChanges {
                    identity: self.identity.clone(),
                    subscription_id: subscription_id.clone(),
                    from_revision,
                    to_revision: *revision,
                    changes: vec![ResourceChange {
                        key: key.clone(),
                        revision: *revision,
                    }],
                };
                let kind = pb::host_message::Kind::ResourceChanges(changes.into());
                let _ = connection.outgoing.send(Some(kind));
            }
        }
    }

    /// Connections still open: a closed one's frames have nowhere to go.
    pub(crate) fn open_connections(&self) -> usize {
        self.connections
            .iter()
            .filter(|connection| !connection.outgoing.is_closed())
            .count()
    }

    /// Closes every connection, as a Host whose link dropped; clients then reconnect.
    pub(crate) fn drop_connections(&mut self) {
        for connection in self.connections.drain(..) {
            let _ = connection.outgoing.send(None);
        }
    }

    /// Subscriptions asked for that include `key`, over every connection so far.
    pub(crate) fn subscribes(&self, key: &ResourceKey) -> usize {
        self.received
            .iter()
            .filter(|operation| {
                matches!(
                    operation,
                    ClientOperation::Subscriptions(SubscriptionOperation::Subscribe { resources, .. })
                        if resources.contains(key)
                )
            })
            .count()
    }

    /// Conversation pages of `session` read so far.
    pub(crate) fn conversation_reads(&self, session: &SessionAddress) -> usize {
        self.received
            .iter()
            .filter(|operation| {
                matches!(operation, ClientOperation::ReadConversation { session: read, .. } if read == session)
            })
            .count()
    }

    /// What connection `id` subscribed to or released with `operation`.
    fn track(&mut self, id: u64, operation: &ClientOperation) {
        let Some(connection) = self.connections.iter_mut().find(|c| c.id == id) else {
            return;
        };
        match operation {
            ClientOperation::Subscriptions(SubscriptionOperation::Subscribe {
                subscription_id,
                resources,
                ..
            }) => {
                connection
                    .subscriptions
                    .insert(subscription_id.clone(), (resources.clone(), 1));
            }
            ClientOperation::Subscriptions(SubscriptionOperation::Unsubscribe {
                subscription_id,
            }) => {
                connection.subscriptions.remove(subscription_id);
            }
            _ => {}
        }
    }

    fn settings(&self) -> HostSettingsSnapshot {
        HostSettingsSnapshot {
            revision: self.settings_revision,
            effective: HostSettings {
                peer_connectivity: None,
                default_provider: Provider::Claude,
                runtime_paths: Default::default(),
                remote_enabled: false,
                hide_claude_imports: false,
            },
            pending: None,
            error: None,
        }
    }

    fn input(&self, id: &str, session: SessionAddress) -> ClientReplyPayload {
        ClientReplyPayload::Input(Box::new(InputRecord {
            context: ResourceContext {
                identity: self.identity.clone(),
                session,
            },
            id: id.to_owned(),
            revision: 1,
            status: InputState::Accepted,
            queue_id: None,
            native_turn_id: None,
            error: None,
        }))
    }

    /// The reply to `request`; `None` drops the connection without one.
    fn answer(&mut self, request: &ClientRequest) -> Option<ClientReplyPayload> {
        let identity = self.identity.clone();
        let failure = |code: &str| {
            ClientReplyPayload::Failure(Box::new(OperationFailure {
                code: code.into(),
                message: code.into(),
            }))
        };
        Some(match &request.operation {
            ClientOperation::Subscriptions(SubscriptionOperation::Subscribe {
                subscription_id,
                ..
            }) => ClientReplyPayload::Subscription(Box::new(SubscriptionReady {
                identity,
                subscription_id: subscription_id.clone(),
                revision: 1,
            })),
            ClientOperation::ReadSnapshot { .. } | ClientOperation::ReadHistorySnapshot { .. } => {
                ClientReplyPayload::Snapshot(Box::new(DesktopSnapshot {
                    identity,
                    revision: 1,
                    projects: Vec::new(),
                    sessions: Vec::new(),
                    attention: Vec::new(),
                    settings: Some(self.settings()),
                    next_cursor: None,
                    history_groups: Vec::new(),
                    history_has_more: false,
                }))
            }
            // Stands in for the page, numbered by how often it was read.
            ClientOperation::ReadConversation { session, .. } => {
                ClientReplyPayload::Acknowledged(Box::new(OperationAcknowledged {
                    revision: Some(self.conversation_reads(session) as u64),
                }))
            }
            ClientOperation::ReadAccountUsage { provider, .. } => {
                use meerkat_protocol::view::{AccountUsage, AccountUsageState, AccountUsageView};
                let loading = self.loading_usage == Some(*provider);
                ClientReplyPayload::AccountUsage(Box::new(AccountUsageView {
                    identity,
                    provider: *provider,
                    revision: if loading { 1 } else { 2 },
                    state: if loading {
                        AccountUsageState::Loading
                    } else {
                        AccountUsageState::Ready
                    },
                    usage: (!loading).then(|| AccountUsage {
                        plan: Some("pro".into()),
                        plan_limits: false,
                        windows: Vec::new(),
                        read_at_ms: 1,
                    }),
                    error: None,
                }))
            }
            ClientOperation::ReadHostMetrics => {
                use meerkat_protocol::view::{HostMetricsView, MachineMetrics, ProcessMetrics};
                ClientReplyPayload::HostMetrics(Box::new(HostMetricsView {
                    sampled_at_ms: 1_700_000_000_000,
                    process: ProcessMetrics {
                        pid: 1000,
                        cpu_percent_x10: Some(18),
                        memory_bytes: 48 * 1024 * 1024,
                        uptime_secs: 7200,
                    },
                    machine: MachineMetrics {
                        cpu_percent_x10: Some(245),
                        cpu_cores: 8,
                        memory_used_bytes: 12 * 1024 * 1024 * 1024,
                        memory_total_bytes: 32 * 1024 * 1024 * 1024,
                    },
                }))
            }
            ClientOperation::ReadSettings => {
                ClientReplyPayload::Settings(Box::new(self.settings()))
            }
            ClientOperation::UpdateSettings {
                expected_revision, ..
            } => {
                if *expected_revision != self.settings_revision {
                    failure("revision_conflict")
                } else {
                    self.settings_revision += 1;
                    ClientReplyPayload::SettingsUpdate(Box::new(SettingsUpdateOutcome::Applied {
                        revision: self.settings_revision,
                    }))
                }
            }
            ClientOperation::SubmitInput { session, .. } => {
                self.inputs.insert(request.id.clone(), session.clone());
                if std::mem::take(&mut self.drop_next_submit) {
                    if std::mem::take(&mut self.restart_after_drop) {
                        self.identity.epoch = Epoch::new("epoch-2").unwrap();
                        self.inputs.clear();
                    }
                    return None;
                }
                self.input(&request.id, session.clone())
            }
            ClientOperation::Sessions(SessionOperation::ReadInput { input_id, .. }) => {
                match self.inputs.get(input_id) {
                    Some(session) => self.input(input_id, session.clone()),
                    None => failure("outcome_unknown"),
                }
            }
            _ => {
                ClientReplyPayload::Acknowledged(Box::new(OperationAcknowledged { revision: None }))
            }
        })
    }

    pub(crate) fn submits(&self) -> usize {
        self.received
            .iter()
            .filter(|operation| matches!(operation, ClientOperation::SubmitInput { .. }))
            .count()
    }
}

/// One instance of this machine's Host: install root, runtime and config directories in a
/// temporary directory, the fake OS backend, a bundled Host program and the scripted Host.
pub(crate) struct FakeWorld {
    pub backend: FakeBackend,
    pub spec: InstanceSpec,
    pub host: Arc<Mutex<FakeHost>>,
    /// How the scripted Host answers maintenance, and what it was asked.
    pub maintenance: Arc<Mutex<MaintenanceScript>>,
    dir: tempfile::TempDir,
}

/// What the scripted Host does when asked to drain or stop.
#[derive(Default)]
pub(crate) struct MaintenanceScript {
    /// Work keeps it busy: asked without cancelling, it refuses with these reasons.
    pub busy: bool,
    /// An older Host: it cannot do maintenance at all.
    pub incompatible: bool,
    /// The `cancel_running` of each lease, stop or restart asked of it.
    pub asked: Vec<bool>,
}

const BUSY: &str = "The Host is busy: turn_running, queued_input";

struct ScriptedMaintenance {
    backend: FakeBackend,
    key: String,
    host: Arc<Mutex<FakeHost>>,
    script: Arc<Mutex<MaintenanceScript>>,
    cancel_running: bool,
}

impl ScriptedMaintenance {
    fn incarnation(&self) -> HostIncarnation {
        HostIncarnation {
            epoch: self.host.lock().unwrap().identity.epoch.as_str().to_owned(),
            pid: self.backend.pid(&self.key),
        }
    }
}

impl MaintenanceControl for ScriptedMaintenance {
    fn current(&mut self) -> Result<HostIncarnation, MaintenanceError> {
        if self.script.lock().unwrap().incompatible {
            return Err(MaintenanceError::Incompatible(
                "unsupported_operation".into(),
            ));
        }
        Ok(self.incarnation())
    }

    fn prepare(&mut self) -> Result<MaintenanceLease, MaintenanceError> {
        let mut script = self.script.lock().unwrap();
        script.asked.push(self.cancel_running);
        if script.busy && !self.cancel_running {
            return Err(MaintenanceError::Busy(BUSY.into()));
        }
        Ok(MaintenanceLease {
            token: "token".into(),
            epoch: self.incarnation().epoch,
            generation: 1,
            ttl: Duration::from_secs(30),
        })
    }

    fn cancel(&mut self, _: &MaintenanceLease) -> Result<(), MaintenanceError> {
        Ok(())
    }

    fn commit(&mut self, _: &MaintenanceLease) -> Result<(), MaintenanceError> {
        self.backend.simulate_exit(&self.key, 0);
        Ok(())
    }

    fn wait_ready(&mut self, _: Duration) -> Result<HostIncarnation, MaintenanceError> {
        // The new run: another epoch.
        self.host.lock().unwrap().identity.epoch = Epoch::new("epoch-after-update").unwrap();
        Ok(self.incarnation())
    }
}

impl FakeWorld {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let bundle = dir.path().join("bundle");
        std::fs::create_dir_all(&bundle).unwrap();
        let program = bundle.join("meerkat-host");
        std::fs::write(&program, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        Self {
            backend: FakeBackend::new(),
            spec: InstanceSpec {
                config_dir: dir.path().join("config"),
                is_default: false,
            },
            host: Arc::new(Mutex::new(FakeHost::new(identity()))),
            maintenance: Default::default(),
            dir,
        }
    }

    /// Where staged Host programs live.
    #[cfg(unix)]
    pub fn staging_root(&self) -> PathBuf {
        self.dir.path().join("downloads")
    }

    /// A staged Host program of `version`, different from every other version's.
    #[cfg(unix)]
    pub fn package(&self, version: &str) -> HostPackage {
        use std::os::unix::fs::PermissionsExt;
        let dir = self.staging_root().join(format!("host-{version}"));
        std::fs::create_dir_all(&dir).unwrap();
        let executable = dir.join("meerkat-host");
        std::fs::write(&executable, format!("#!/bin/sh\n# {version}\nexit 0\n")).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
        let sha256 = crate::host_package::sha256_of_file(&executable).unwrap();
        HostPackage {
            staged: StagedFile {
                dir,
                executable,
                hook: None,
                sha256,
                verification: Verification::Unverified,
            },
            version: version.into(),
            protocol_revision: ProtocolRevision::CURRENT.0,
        }
    }

    fn runtime_base(&self) -> PathBuf {
        self.dir.path().join("run")
    }

    pub fn install_root(&self) -> PathBuf {
        self.dir.path().join("install")
    }

    pub fn config_dir(&self) -> PathBuf {
        self.paths().config_dir
    }

    /// A manager over the shared fake backend, as desktop and the CLI each build one.
    pub fn manager(&self) -> ServiceManager {
        ServiceManager::new(
            InstallRoot::new(self.install_root()),
            Box::new(self.backend.clone()),
        )
        .with_runtime_base(self.runtime_base())
    }

    pub fn paths(&self) -> InstancePaths {
        InstancePaths::resolve_in(&self.spec, &self.runtime_base()).unwrap()
    }

    /// The Host program a user would install from a file.
    pub fn program(&self) -> PathBuf {
        self.dir.path().join("bundle").join("meerkat-host")
    }

    /// Installs the Host as the CLI would, without starting it.
    pub fn install(&self) {
        self.manager()
            .install(
                &self.spec,
                &InstallRequest {
                    source: self.program(),
                    version: "0.1.0-test".into(),
                    origin: InstallSource::Cli,
                    auto_start: None,
                },
            )
            .unwrap();
    }

    pub fn start(&self) {
        self.manager().start(&self.spec).unwrap();
    }

    /// The backend calls made so far; pass it to [`FakeWorld::calls_since`].
    pub fn mark(&self) -> usize {
        self.backend.calls().len()
    }

    pub fn calls_since(&self, mark: usize) -> Vec<BackendCall> {
        self.backend.calls().split_off(mark)
    }

    /// Backend calls since `mark` that change the OS service (anything but status reads).
    pub fn changes_since(&self, mark: usize) -> Vec<BackendCall> {
        self.calls_since(mark)
            .into_iter()
            .filter(|call| !matches!(call, BackendCall::Status { .. }))
            .collect()
    }

    pub fn options() -> ClientOptions {
        ClientOptions {
            request_timeout: Duration::from_secs(2),
            handshake_timeout: Duration::from_secs(2),
            reconnect: Backoff {
                initial: Duration::from_millis(10),
                max: Duration::from_millis(50),
            },
            ..ClientOptions::default()
        }
    }

    /// Connects through memory to the scripted Host while the backend says it runs.
    pub fn connect(&self) -> ConnectFn {
        let backend = self.backend.clone();
        let host = self.host.clone();
        Arc::new(move |paths: InstancePaths| {
            let connector = Arc::new(FakeConnector {
                backend: backend.clone(),
                key: paths.key,
                host: host.clone(),
            });
            Box::pin(Client::connect_with(connector, FakeWorld::options()))
        })
    }

    /// Maintenance against the scripted Host: leases drain it through the fake backend, stop
    /// and restart go through the manager, and "busy" is refused unless cancelling.
    fn maintenance_env(&self) -> MaintenanceEnv {
        let (backend, host, script) = (
            self.backend.clone(),
            self.host.clone(),
            self.maintenance.clone(),
        );
        let control = Arc::new(move |paths: InstancePaths, cancel_running| {
            Ok(Box::new(ScriptedMaintenance {
                backend: backend.clone(),
                key: paths.key,
                host: host.clone(),
                script: script.clone(),
                cancel_running,
            }) as Box<dyn MaintenanceControl + Send>)
        });
        let script = self.maintenance.clone();
        let host = self.host.clone();
        MaintenanceEnv {
            control,
            stop: Arc::new(move |manager, spec, options| {
                {
                    let mut script = script.lock().unwrap();
                    script.asked.push(options.cancel_running);
                    if script.busy && !options.cancel_running {
                        return Err(StopError::Busy(BUSY.into()));
                    }
                }
                manager.stop(spec)?;
                // Whatever starts next is another run.
                host.lock().unwrap().identity.epoch = Epoch::new("epoch-after-restart").unwrap();
                Ok(Stopped::ByService)
            }),
        }
    }

    pub fn env(&self) -> SetupEnv {
        SetupEnv {
            maintenance: self.maintenance_env(),
            exit_timeout: Duration::from_secs(2),
            manager: Arc::new(self.manager()),
            spec: self.spec.clone(),
            connect: self.connect(),
            launch: true,
            ready_timeout: Duration::from_secs(2),
            ready_retry: Duration::from_millis(10),
            watch_retry: Duration::from_millis(10),
        }
    }
}

struct FakeConnector {
    backend: FakeBackend,
    key: String,
    host: Arc<Mutex<FakeHost>>,
}

impl Connector for FakeConnector {
    fn connect(&self) -> ConnectFuture<'_> {
        Box::pin(async move {
            let reachable = {
                let host = self.host.lock().unwrap();
                let up = host.outside || self.backend.status_process(&self.key).is_running();
                up && host.answering
            };
            if !reachable {
                return Err(ClientError::Connect("connection refused".into()));
            }
            let (client, service) = tokio::io::duplex(1 << 20);
            tokio::spawn(serve(service, self.host.clone()));
            Ok((Box::new(client) as BoxTransport).into())
        })
    }
}

async fn receive(reader: &mut ReadHalf<DuplexStream>) -> Option<pb::client_message::Kind> {
    let bytes = read_frame(reader).await.ok()?;
    pb::ClientMessage::decode(decode_frame(&bytes).ok()?.as_slice())
        .ok()?
        .kind
}

async fn send(writer: &mut WriteHalf<DuplexStream>, kind: pb::host_message::Kind) -> bool {
    let frame = encode_frame(&pb::HostMessage { kind: Some(kind) });
    write_frame(writer, &frame).await.is_ok() && writer.flush().await.is_ok()
}

/// One connection of the scripted Host: the handshake, then a reply per request.
async fn serve(stream: DuplexStream, host: Arc<Mutex<FakeHost>>) {
    use pb::client_message::Kind as FromClient;
    use pb::host_message::Kind as FromHost;
    let (mut reader, mut writer) = tokio::io::split(stream);
    let Some(FromClient::ServiceHello(hello)) = receive(&mut reader).await else {
        return;
    };
    let (identity, incompatible, mismatch) = {
        let host = host.lock().unwrap();
        (
            host.identity.clone(),
            host.incompatible,
            host.mismatch.clone(),
        )
    };
    if let Some((revision, version)) = mismatch {
        let mut other = identity.clone();
        other.protocol_revision = ProtocolRevision(revision);
        other.service_version = version;
        let error = pb::ConnectionError {
            code: "revision_mismatch".into(),
            identity: Some(other.into()),
        };
        send(&mut writer, FromHost::Error(error)).await;
        return;
    }
    if incompatible {
        let error = pb::ConnectionError {
            code: "revision_mismatch".into(),
            identity: None,
        };
        send(&mut writer, FromHost::Error(error)).await;
        return;
    }
    let welcome = pb::ServiceWelcome {
        managed_connection: None,
        host_name: None,
        relay_qad: None,
        request_id: hello.request_id,
        identity: Some(identity.clone().into()),
        profile: hello.profile,
        role: pb::DeviceRole::Owner as i32,
        capabilities: Some(pb::ServiceCapabilities {
            github: true,
            github_icon_refresh: true,
            host_metrics: true,
            desktop: true,
            management: true,
        }),
    };
    if !send(&mut writer, FromHost::ServiceWelcome(welcome)).await {
        return;
    }
    // Replies and pushed changes leave through one queue; `None` closes the connection.
    let (outgoing, mut queued) = tokio::sync::mpsc::unbounded_channel();
    let id = {
        let mut host = host.lock().unwrap();
        host.next_connection += 1;
        let id = host.next_connection;
        host.connections.push(Connection {
            id,
            outgoing: outgoing.clone(),
            subscriptions: HashMap::new(),
        });
        id
    };
    let writing = async move {
        while let Some(Some(kind)) = queued.recv().await {
            if !send(&mut writer, kind).await {
                return;
            }
        }
    };
    let reading = {
        let host = host.clone();
        async move {
            while let Some(FromClient::DesktopRequest(request)) = receive(&mut reader).await {
                let request: ClientRequest = request.try_into().unwrap();
                let payload = {
                    let mut host = host.lock().unwrap();
                    host.received.push(request.operation.clone());
                    let payload = host.answer(&request);
                    host.track(id, &request.operation);
                    payload
                };
                let Some(payload) = payload else {
                    return;
                };
                let reply = ClientReply {
                    id: request.id,
                    identity: identity.clone(),
                    host_now_ms: None,
                    payload,
                };
                if outgoing
                    .send(Some(FromHost::DesktopReply(reply.into())))
                    .is_err()
                {
                    return;
                }
            }
        }
    };
    // Either side ending drops both halves, which closes the stream.
    tokio::select! {
        _ = writing => {}
        _ = reading => {}
    }
    host.lock().unwrap().connections.retain(|c| c.id != id);
}

/// What a fake remote world did: the endpoints connected to and the keys paired with.
#[derive(Default)]
pub(crate) struct RemoteCalls {
    pub attempts: usize,
}

/// Remote Hosts in memory: each of `hosts` answers (or not, as its `answering` says) a
/// connection whose endpoint expects its HostId; `paired` is what pairing yields. The
/// device key is kept in a memory store.
pub(crate) struct FakeRemote {
    pub hosts: Vec<Arc<Mutex<FakeHost>>>,
    /// What a connection to a Host not answering fails with.
    pub refusal: ClientError,
    pub calls: Arc<Mutex<RemoteCalls>>,
    pub store: Arc<MemoryStore>,
}

#[derive(Default)]
pub(crate) struct MemoryStore(Mutex<HashMap<String, Vec<u8>>>);

impl MemoryStore {
    pub(crate) fn len(&self) -> usize {
        self.0.lock().unwrap().len()
    }
}

impl meerkat_client::CredentialStore for MemoryStore {
    fn load(&self, account: &str) -> Result<Option<Vec<u8>>, ClientError> {
        Ok(self.0.lock().unwrap().get(account).cloned())
    }
    fn add(&self, account: &str, secret: &[u8]) -> Result<bool, ClientError> {
        let mut all = self.0.lock().unwrap();
        if all.contains_key(account) {
            return Ok(false);
        }
        all.insert(account.into(), secret.into());
        Ok(true)
    }
}

/// A remote Host's scripted service, reachable whatever the local backend says.
pub(crate) fn remote_host(host_id: &str) -> Arc<Mutex<FakeHost>> {
    let mut host = FakeHost::new(HostIdentity {
        host_id: HostId::new(host_id).unwrap(),
        ..identity()
    });
    host.outside = true;
    Arc::new(Mutex::new(host))
}

impl FakeRemote {
    pub(crate) fn new(hosts: Vec<Arc<Mutex<FakeHost>>>) -> Self {
        Self {
            hosts,
            refusal: ClientError::Connect("unreachable".into()),
            calls: Default::default(),
            store: Default::default(),
        }
    }

    pub(crate) fn env(&self) -> crate::remote_hosts::RemoteEnv {
        let (hosts, calls, refusal) =
            (self.hosts.clone(), self.calls.clone(), self.refusal.clone());
        let connect: crate::remote_hosts::PeerConnectFn =
            if hosts.is_empty() && matches!(refusal, ClientError::Connect(_)) {
                Arc::new(|connector| {
                    Box::pin(Client::connect_with(
                        Arc::new(connector),
                        FakeWorld::options(),
                    ))
                })
            } else {
                Arc::new(move |_| {
                    calls.lock().unwrap().attempts += 1;
                    let host = hosts
                        .first()
                        .filter(|h| h.lock().unwrap().answering)
                        .cloned();
                    let refusal = refusal.clone();
                    Box::pin(async move {
                        let host = host.ok_or(refusal)?;
                        Client::connect_with(Arc::new(MemoryConnector(host)), FakeWorld::options())
                            .await
                    })
                })
            };
        crate::remote_hosts::RemoteEnv {
            peer_connect: connect,
            peer_owner: Default::default(),
            options: FakeWorld::options(),
            store: self.store.clone(),
            account: "device-key".into(),
            device_name: "Test Mac".into(),
            retry: Backoff {
                initial: Duration::from_millis(10),
                max: Duration::from_millis(20),
            },
        }
    }
}

/// No remote Host: pairing is refused and connections fail.
pub(crate) fn remote_env(hosts: Vec<Arc<Mutex<FakeHost>>>) -> crate::remote_hosts::RemoteEnv {
    FakeRemote::new(hosts).env()
}

struct MemoryConnector(Arc<Mutex<FakeHost>>);

impl Connector for MemoryConnector {
    fn connect(&self) -> ConnectFuture<'_> {
        Box::pin(async move {
            let machine = {
                let host = self.0.lock().unwrap();
                if !host.answering {
                    return Err(ClientError::Connect("connection refused".into()));
                }
                host.machine.clone()
            };
            let (client, service) = tokio::io::duplex(1 << 20);
            tokio::spawn(serve(service, self.0.clone()));
            Ok(Opened {
                resources: None,
                stream: Box::new(client),
                machine: Some(machine),
            })
        })
    }
}
