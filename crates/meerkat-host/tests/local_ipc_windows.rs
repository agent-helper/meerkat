//! The Host's local IPC over a real Windows Named Pipe: the same framing both ways as over a
//! Unix socket, a pipe this user alone may open, no client through the network, a name no
//! other process can take first, one listener per instance, bounded connections, and
//! `meerkat-client` end to end. Runs only on Windows (CI or a Windows machine).

#![cfg(windows)]

#[path = "support/client.rs"]
mod client;

use meerkat_host::host::Host;
use meerkat_host::transport::{LocalError, LocalListener, LocalService, MAX_CONNECTIONS};
use meerkat_protocol::ipc::{read_frame, write_frame};
use meerkat_protocol::v1 as pb;
use meerkat_protocol::view::{ClientOperation, ClientReply, ClientReplyPayload, ClientRequest};
use meerkat_protocol::view::{Epoch, ProtocolRevision};
use meerkat_protocol::{decode_frame, encode_frame};
use meerkat_service_manager::win32::handle_admits_current_user_alone;
use meerkat_service_manager::{InstanceGuard, InstancePaths, InstanceSpec};
use prost::Message as _;
use std::os::windows::io::AsHandle as _;
use std::path::Path;
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt as _;
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient, ServerOptions};

use pb::client_message::Kind as FromClient;
use pb::host_message::Kind as FromHost;

const WAIT: Duration = Duration::from_secs(10);
/// `ERROR_PIPE_BUSY`: every instance is taken for a moment.
const PIPE_BUSY: i32 = 231;

struct Served {
    service: Option<LocalService>,
    host: Option<Host>,
    paths: InstancePaths,
    _guard: InstanceGuard,
}

impl Drop for Served {
    fn drop(&mut self) {
        drop(self.service.take());
        drop(self.host.take());
    }
}

fn instance(dir: &Path) -> InstancePaths {
    InstancePaths::resolve_in(
        &InstanceSpec {
            config_dir: dir.join("config"),
            is_default: false,
        },
        &dir.join("run"),
    )
    .unwrap()
}

/// A Host with local IPC, started as `serve` does: lock, bind, serve on its own thread.
fn serve(dir: &Path) -> Served {
    let host = client::host(dir);
    let paths = instance(dir);
    let guard = InstanceGuard::acquire(&paths)
        .unwrap()
        .expect("instance lock");
    let service = LocalListener::bind(&paths, host.handle())
        .unwrap()
        .spawn()
        .unwrap();
    Served {
        service: Some(service),
        host: Some(host),
        paths,
        _guard: guard,
    }
}

async fn open(name: &Path) -> std::io::Result<NamedPipeClient> {
    let deadline = Instant::now() + WAIT;
    loop {
        match ClientOptions::new().open(name) {
            Err(error) if error.raw_os_error() == Some(PIPE_BUSY) && Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            done => return done,
        }
    }
}

/// A client speaking raw frames; `epoch` is the welcome's, for writes.
struct Raw(NamedPipeClient, Option<Epoch>);

impl Raw {
    async fn connect(paths: &InstancePaths) -> Self {
        Self(open(&paths.endpoint).await.unwrap(), None)
    }

    async fn send(&mut self, kind: FromClient) {
        let frame = encode_frame(&pb::ClientMessage { kind: Some(kind) });
        write_frame(&mut self.0, &frame).await.unwrap();
        self.0.flush().await.unwrap();
    }

    async fn recv(&mut self) -> FromHost {
        self.try_recv(WAIT).await.expect("a Host message in time")
    }

    async fn try_recv(&mut self, wait: Duration) -> Option<FromHost> {
        let bytes = tokio::time::timeout(wait, read_frame(&mut self.0))
            .await
            .ok()?
            .ok()?;
        pb::HostMessage::decode(decode_frame(&bytes).unwrap().as_slice())
            .unwrap()
            .kind
    }

    async fn hello_with(&mut self, revision: u32) -> FromHost {
        self.send(FromClient::ServiceHello(pb::ServiceHello {
            request_id: "hello-1".into(),
            protocol_revision: revision,
            profile: pb::ClientProfile::Desktop as i32,
        }))
        .await;
        self.recv().await
    }

    async fn hello(&mut self) -> pb::ServiceWelcome {
        match self.hello_with(ProtocolRevision::CURRENT.0).await {
            FromHost::ServiceWelcome(welcome) => {
                let epoch = welcome.identity.as_ref().unwrap().epoch.clone();
                self.1 = Some(Epoch::new(epoch).unwrap());
                welcome
            }
            other => panic!("not welcomed: {other:?}"),
        }
    }

    async fn ask(&mut self, id: &str, operation: ClientOperation) -> ClientReply {
        let request = ClientRequest {
            id: id.into(),
            epoch: self.1.clone(),
            operation,
        };
        self.send(FromClient::DesktopRequest(request.into())).await;
        loop {
            match self.recv().await {
                FromHost::DesktopReply(reply) if reply.id == id => {
                    return reply.try_into().unwrap();
                }
                FromHost::ResourceChanges(_) | FromHost::SubscriptionInvalidated(_) => {}
                other => panic!("waiting for {id}: {other:?}"),
            }
        }
    }
}

#[tokio::test]
async fn the_same_user_is_welcomed_as_owner_and_frames_go_both_ways() {
    let dir = tempfile::tempdir().unwrap();
    let served = serve(dir.path());
    let endpoint = served.paths.endpoint.to_string_lossy().into_owned();
    assert!(
        endpoint.starts_with(r"\\.\pipe\meerkat-host-"),
        "{endpoint}"
    );

    let mut raw = Raw::connect(&served.paths).await;
    let welcome = raw.hello().await;
    assert_eq!(welcome.request_id, "hello-1");
    assert_eq!(welcome.role, pb::DeviceRole::Owner as i32);
    let identity = welcome.identity.unwrap();
    assert_eq!(
        identity.host_id,
        std::fs::read_to_string(dir.path().join("config/host-id")).unwrap()
    );
    for n in 0..3 {
        let reply = raw
            .ask(&format!("settings-{n}"), ClientOperation::ReadSettings)
            .await;
        assert!(matches!(reply.payload, ClientReplyPayload::Settings(_)));
        assert_eq!(reply.identity.epoch.as_str(), identity.epoch);
    }
}

#[tokio::test]
async fn the_pipe_admits_this_user_alone() {
    let dir = tempfile::tempdir().unwrap();
    let served = serve(dir.path());
    let raw = Raw::connect(&served.paths).await;
    assert!(handle_admits_current_user_alone(raw.0.as_handle()).unwrap());
}

#[tokio::test]
async fn a_client_through_the_network_redirector_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let served = serve(dir.path());
    let name = served
        .paths
        .endpoint
        .to_string_lossy()
        .replace(r"\\.\pipe\", r"\\localhost\pipe\");
    // Through SMB the pipe sees a remote client, which it rejects (with the Server service
    // stopped the path does not resolve at all: refused either way).
    assert!(ClientOptions::new().open(&name).is_err());
    // A local client still gets in.
    Raw::connect(&served.paths).await.hello().await;
}

#[tokio::test]
async fn an_incompatible_hello_is_refused_with_its_code() {
    let dir = tempfile::tempdir().unwrap();
    let served = serve(dir.path());
    let mut raw = Raw::connect(&served.paths).await;
    match raw.hello_with(ProtocolRevision::CURRENT.0 - 1).await {
        FromHost::Error(error) => assert_eq!(error.code, "revision_mismatch"),
        other => panic!("{other:?}"),
    }
    assert!(raw.try_recv(Duration::from_secs(2)).await.is_none());
}

#[tokio::test]
async fn a_name_another_process_took_first_keeps_the_host_from_listening() {
    let dir = tempfile::tempdir().unwrap();
    let host = client::host(dir.path());
    let paths = instance(dir.path());
    let _squatter = ServerOptions::new()
        .first_pipe_instance(true)
        .create(&paths.endpoint)
        .unwrap();
    assert!(matches!(
        LocalListener::bind(&paths, host.handle()),
        Err(LocalError::EndpointInUse(_))
    ));
}

#[tokio::test]
async fn one_instance_has_one_listener_and_frees_the_name_when_it_stops() {
    let dir = tempfile::tempdir().unwrap();
    let served = serve(dir.path());
    let host = client::host(&dir.path().join("second"));
    assert!(matches!(
        LocalListener::bind(&served.paths, host.handle()),
        Err(LocalError::EndpointInUse(_))
    ));
    let paths = served.paths.clone();
    drop(served);
    // Every instance closed with the service: the next Host can take the name.
    let deadline = Instant::now() + WAIT;
    let rebound = loop {
        match LocalListener::bind(&paths, host.handle()) {
            Ok(listener) => break listener,
            Err(LocalError::EndpointInUse(_)) if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            Err(error) => panic!("{error}"),
        }
    };
    drop(rebound);
}

#[tokio::test]
async fn connections_beyond_the_limit_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let served = serve(dir.path());
    let mut open = Vec::new();
    for _ in 0..MAX_CONNECTIONS {
        let mut raw = Raw::connect(&served.paths).await;
        raw.hello().await;
        open.push(raw);
    }
    let mut extra = Raw::connect(&served.paths).await;
    match extra.recv().await {
        FromHost::Error(error) => assert_eq!(error.code, "too_many_connections"),
        other => panic!("{other:?}"),
    }
    drop(open.pop());
    let deadline = Instant::now() + WAIT;
    loop {
        let mut raw = Raw::connect(&served.paths).await;
        match raw.hello_with(ProtocolRevision::CURRENT.0).await {
            FromHost::ServiceWelcome(_) => break,
            FromHost::Error(error) if error.code == "too_many_connections" => {
                assert!(Instant::now() < deadline, "slot never freed");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test]
async fn a_client_that_leaves_does_not_disturb_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let served = serve(dir.path());
    let mut stays = Raw::connect(&served.paths).await;
    stays.hello().await;
    for _ in 0..5 {
        let mut leaves = Raw::connect(&served.paths).await;
        leaves.hello().await;
        drop(leaves);
        // One that connects and leaves before its hello.
        drop(Raw::connect(&served.paths).await);
    }
    let reply = stays.ask("still", ClientOperation::ReadSettings).await;
    assert!(matches!(reply.payload, ClientReplyPayload::Settings(_)));
}

#[tokio::test]
async fn meerkat_client_connects_over_the_pipe() {
    use meerkat_client::{Client, ClientOptions, Endpoint};
    let dir = tempfile::tempdir().unwrap();
    let served = serve(dir.path());
    let client = Client::connect(
        Endpoint::Local(served.paths.clone()),
        ClientOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        client.welcome().unwrap().role,
        meerkat_protocol::view::DeviceRole::Owner
    );
    let reply = client.request(ClientOperation::ReadSettings).await.unwrap();
    assert!(matches!(reply.payload, ClientReplyPayload::Settings(_)));
}

#[tokio::test]
async fn meerkat_client_reports_a_host_that_is_not_running() {
    use meerkat_client::{Client, ClientError, ClientOptions, Endpoint};
    let dir = tempfile::tempdir().unwrap();
    let paths = instance(dir.path());
    match Client::connect(Endpoint::Local(paths), ClientOptions::default()).await {
        Err(ClientError::Connect(_)) => {}
        Err(other) => panic!("{other:?}"),
        Ok(_) => panic!("connected to nothing"),
    }
}
