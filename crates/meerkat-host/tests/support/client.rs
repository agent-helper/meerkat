//! A protocol client on a Host thread started in a temp folder: requests are sent through
//! the same dispatcher local IPC will use, and each reply is waited for on its own channel.
#![allow(dead_code)]

use meerkat_host::application::Principal;
use meerkat_host::host::{ClientConnection, Host, HostOptions, prepare};
use meerkat_host::language::Locale;
use meerkat_protocol::view::{
    ClientOperation, ClientProfile, ClientReply, ClientReplyPayload, ClientRequest, Epoch,
    HostSettingsPatch, HostSettingsSnapshot, ListenerState, PairingState, ProjectOperation,
    RemoteOperation,
};
use std::path::Path;
use std::time::Duration;

pub fn fixture_settings(codex: impl Into<std::path::PathBuf>) -> meerkat_host::HostSettings {
    meerkat_host::HostSettings {
        runtime_paths: meerkat_host::runtime::RuntimePaths {
            codex: Some(codex.into()),
            claude: Some("/nonexistent/claude".into()),
            antigravity: Some("/nonexistent/agy".into()),
        },
        ..Default::default()
    }
}

pub fn options(dir: &Path) -> HostOptions {
    let config_dir = dir.join("config");
    std::fs::create_dir_all(&config_dir).unwrap();
    fixture_settings("/nonexistent/codex")
        .save(&config_dir)
        .unwrap();
    HostOptions {
        config_dir,
        user_dir: dir.to_owned(),
        capture_login_env: false,
        documents: None,
        temp_dirs: Vec::new(),
        locale: Locale::English,
        provider_root: Some(dir.join("agents")),
        service_version: "0.0.0-test".into(),
        supervised: false,
        updates_integrations: true,
        service: None,
        worktree_root: dir.join("worktrees"),
    }
}

pub fn host(dir: &Path) -> Host {
    prepare(options(dir)).serve().unwrap()
}

pub fn host_with_controller(dir: &Path) -> Host {
    let options = options(dir);
    let path = meerkat_host::remote::devices_path(&options.config_dir);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, r#"{"version":1,"devices":[{"id":"phone-1","name":"Fixture","model":"Phone","public_key":"fixture-key","paired_at":1,"role":"controller","kind":"mobile"}]}"#).unwrap();
    prepare(options).serve().unwrap()
}

/// A Host run under a service manager, whose registration is `service`.
pub fn host_with_service(
    dir: &Path,
    service: std::sync::Arc<dyn meerkat_host::ServiceControl>,
) -> Host {
    let mut options = options(dir);
    options.supervised = true;
    options.service = Some(service);
    prepare(options).serve().unwrap()
}

/// A [`meerkat_host::ServiceControl`] that remembers its setting and every call.
#[derive(Default)]
pub struct FakeService {
    pub enabled: std::sync::Mutex<bool>,
    pub calls: std::sync::Mutex<Vec<String>>,
    /// The thread each call ran on.
    pub threads: std::sync::Mutex<Vec<std::thread::ThreadId>>,
}

impl meerkat_host::ServiceControl for FakeService {
    fn auto_start(&self) -> Result<bool, String> {
        self.calls.lock().unwrap().push("read".into());
        self.threads
            .lock()
            .unwrap()
            .push(std::thread::current().id());
        Ok(*self.enabled.lock().unwrap())
    }
    fn set_auto_start(&self, enabled: bool) -> Result<bool, String> {
        self.calls.lock().unwrap().push(format!("set {enabled}"));
        self.threads
            .lock()
            .unwrap()
            .push(std::thread::current().id());
        *self.enabled.lock().unwrap() = enabled;
        Ok(enabled)
    }
}

pub fn owner(host: &Host) -> ClientConnection {
    host.handle()
        .connect(Principal::LocalUser, ClientProfile::Desktop)
        .unwrap()
}

pub fn controller(host: &Host, id: &str) -> ClientConnection {
    // Authentication can only happen after the remote worker has loaded its store.
    // These direct-dispatch fixtures wait for that boundary as a remote QUIC peer does.
    let local = owner(host);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let reply = ask(
            &local,
            "await-device",
            ClientOperation::Remote(meerkat_protocol::view::RemoteOperation::ReadDevices {
                cursor: None,
                limit: 64,
            }),
        );
        if matches!(reply.payload, ClientReplyPayload::Devices(page) if page.devices.iter().any(|d| d.id == id))
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "fixture device was not loaded"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    host.handle()
        .connect(
            Principal::Device {
                id: id.into(),
                role: meerkat_protocol::view::DeviceRole::Controller,
            },
            ClientProfile::Mobile,
        )
        .unwrap()
}

pub fn wait(receiver: tokio::sync::oneshot::Receiver<ClientReply>) -> ClientReply {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut receiver = receiver;
    loop {
        match receiver.try_recv() {
            Ok(reply) => return reply,
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {
                assert!(std::time::Instant::now() < deadline, "no reply");
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("reply dropped: {error}"),
        }
    }
}

/// Sends `operation` as `id`, with the Host's current epoch, and checks the reply answers it.
pub fn ask(client: &ClientConnection, id: &str, operation: ClientOperation) -> ClientReply {
    let epoch = epoch(client);
    let reply = wait(client.request(ClientRequest {
        id: id.into(),
        epoch: Some(epoch),
        operation,
    }));
    assert_eq!(reply.id, id, "the reply answers its own request");
    reply
}

pub fn epoch(client: &ClientConnection) -> Epoch {
    wait(client.request(ClientRequest {
        id: "epoch".into(),
        epoch: None,
        operation: ClientOperation::SetClientView(None),
    }))
    .identity
    .epoch
}

pub fn failure(payload: &ClientReplyPayload) -> &str {
    match payload {
        ClientReplyPayload::Failure(failure) => &failure.code,
        other => panic!("not a failure: {other:?}"),
    }
}

pub fn settings(client: &ClientConnection) -> HostSettingsSnapshot {
    match ask(client, "read-settings", ClientOperation::ReadSettings).payload {
        ClientReplyPayload::Settings(snapshot) => *snapshot,
        other => panic!("not settings: {other:?}"),
    }
}

/// Polls `read` until it returns `Some`, for at most `within`; panics with the last
/// reply `read` saw (passed back as `Err`) when it does not.
pub fn until<T, E: std::fmt::Debug>(
    what: &str,
    within: Duration,
    mut read: impl FnMut() -> Result<T, E>,
) -> T {
    let deadline = std::time::Instant::now() + within;
    loop {
        match read() {
            Ok(value) => return value,
            Err(last) => {
                assert!(
                    std::time::Instant::now() < deadline,
                    "never reached: {what}; last reply: {last:?}"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

/// Lists `path` as a project over the protocol and waits until the project list holds it.
pub fn add_project(client: &ClientConnection, path: &str) {
    let read = || match ask(
        client,
        "projects",
        ClientOperation::Projects(ProjectOperation::Read {
            cursor: None,
            limit: 200,
        }),
    )
    .payload
    {
        ClientReplyPayload::Projects(page) => *page,
        other => panic!("not projects: {other:?}"),
    };
    let revision = read().revision;
    let reply = ask(
        client,
        "add-project",
        ClientOperation::Projects(ProjectOperation::Add {
            path: path.to_owned(),
            name: None,
            expected_revision: revision,
        }),
    );
    assert!(
        !matches!(reply.payload, ClientReplyPayload::Failure(_)),
        "the project is refused: {:?}",
        reply.payload
    );
    until("the project is listed", Duration::from_secs(20), || {
        let page = read();
        if page.projects.iter().any(|project| project.path == path) {
            Ok(())
        } else {
            Err(format!("{page:?}"))
        }
    });
}

/// Lets phones in (`remote_enabled` in the Host settings) and waits until the Host listens;
/// returns the port.
pub fn enable_remote(client: &ClientConnection) -> u16 {
    let before = settings(client);
    if before.effective.remote_enabled
        && let ClientReplyPayload::Remote(status) = ask(
            client,
            "status",
            ClientOperation::Remote(RemoteOperation::ReadStatus),
        )
        .payload
        && let Some(peer) = status.peer
        && peer.state == ListenerState::Listening
        && let Some(address) = peer.bound_address
    {
        return address.parse::<std::net::SocketAddr>().unwrap().port();
    }
    let reply = ask(
        client,
        "enable-remote",
        ClientOperation::UpdateSettings {
            expected_revision: before.revision,
            patch: HostSettingsPatch {
                remote_enabled: Some(true),
                peer_connectivity: {
                    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
                    let port = socket.local_addr().unwrap().port();
                    Some(meerkat_protocol::view::PeerConnectivitySettings {
                        bind_address: format!("127.0.0.1:{port}"),
                        advertised_addresses: vec![meerkat_protocol::view::PeerDirectAddress {
                            host: "127.0.0.1".into(),
                            port,
                        }],
                        relay_urls: vec![],
                        automatic_port_mapping: false,
                        relay_qad: None,
                    })
                },
                ..Default::default()
            },
        },
    );
    assert!(
        matches!(reply.payload, ClientReplyPayload::SettingsUpdate(_)),
        "remote is not enabled: {:?}",
        reply.payload
    );
    until("the Host listens", Duration::from_secs(20), || {
        match ask(
            client,
            "remote-status",
            ClientOperation::Remote(RemoteOperation::ReadStatus),
        )
        .payload
        {
            ClientReplyPayload::Remote(status) => status
                .peer
                .as_ref()
                .filter(|peer| peer.state == ListenerState::Listening)
                .and_then(|peer| peer.bound_address.as_deref())
                .and_then(|address| address.parse::<std::net::SocketAddr>().ok())
                .map(|address| address.port())
                .ok_or_else(|| format!("{status:?}")),
            other => Err(format!("{other:?}")),
        }
    })
}

/// Lets phones in, waits until the Host listens, and returns the pairing URL a phone scans.
pub fn start_pairing(client: &ClientConnection) -> String {
    enable_remote(client);
    let reply = ask(
        client,
        "start-pairing",
        ClientOperation::Remote(RemoteOperation::StartPairing { role: None }),
    );
    assert!(
        matches!(reply.payload, ClientReplyPayload::Acknowledged(_)),
        "pairing is not started: {:?}",
        reply.payload
    );
    // The pairing flow is named by the request that started it.
    until(
        "a pairing code is shown",
        Duration::from_secs(20),
        || match ask(
            client,
            "read-pairing",
            ClientOperation::Remote(RemoteOperation::ReadPairing {
                pairing_id: "start-pairing".into(),
            }),
        )
        .payload
        {
            ClientReplyPayload::Pairing(pairing) if pairing.state == PairingState::Showing => {
                pairing
                    .payload
                    .as_ref()
                    .map(|payload| payload.as_str().to_owned())
                    .ok_or_else(|| format!("{pairing:?}"))
            }
            other => Err(format!("{other:?}")),
        },
    )
}
