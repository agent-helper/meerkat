//! The Host's local IPC over a real Unix domain socket: the same user is served as owner
//! after the service handshake, incompatible clients are refused, a client that stops
//! reading neither blocks another nor is told it is in sync after a dropped change, and
//! `meerkat-client` works against it end to end.

#![cfg(unix)]

#[path = "support/client.rs"]
mod client;

use meerkat_host::host::Host;
use meerkat_host::transport::{LocalListener, LocalService};
use meerkat_protocol::ipc::{read_frame, write_frame};
use meerkat_protocol::v1 as pb;
use meerkat_protocol::view::{
    ClientOperation, ClientReply, ClientReplyPayload, ClientRequest, GlobalResource,
    ProjectOperation, ProtocolRevision, RemoteOperation, ResourceKey, SubscriptionOperation,
};
use meerkat_protocol::{decode_frame, encode_frame};
use meerkat_service_manager::{InstanceGuard, InstancePaths, InstanceSpec};
use prost::Message as _;
use std::path::Path;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::net::UnixStream;

use pb::client_message::Kind as FromClient;
use pb::host_message::Kind as FromHost;

const WAIT: Duration = Duration::from_secs(10);

struct Served {
    // Dropped first: connections close before the Host stops.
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

/// A Host with local IPC, started as a `serve` command would: lock, stale endpoint, bind.
fn serve(dir: &Path) -> Served {
    serve_with(dir, client::options(dir))
}

fn serve_with(dir: &Path, options: meerkat_host::host::HostOptions) -> Served {
    let host = meerkat_host::host::prepare(options).serve().unwrap();
    let paths = instance(dir);
    let guard = InstanceGuard::acquire(&paths)
        .unwrap()
        .expect("instance lock");
    guard.clear_stale_endpoint().unwrap();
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

/// A client speaking raw frames; `epoch` is the welcome's, for writes.
struct Raw(UnixStream, Option<meerkat_protocol::view::Epoch>);

impl Raw {
    async fn connect(paths: &InstancePaths) -> Self {
        Self(UnixStream::connect(&paths.endpoint).await.unwrap(), None)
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

    async fn hello_with(&mut self, revision: u32, profile: i32) -> FromHost {
        self.send(FromClient::ServiceHello(pb::ServiceHello {
            request_id: "hello-1".into(),
            protocol_revision: revision,
            profile,
        }))
        .await;
        self.recv().await
    }

    async fn hello(&mut self) -> pb::ServiceWelcome {
        match self
            .hello_with(
                ProtocolRevision::CURRENT.0,
                pb::ClientProfile::Desktop as i32,
            )
            .await
        {
            FromHost::ServiceWelcome(welcome) => {
                let epoch = welcome.identity.as_ref().unwrap().epoch.clone();
                self.1 = Some(meerkat_protocol::view::Epoch::new(epoch).unwrap());
                welcome
            }
            other => panic!("not welcomed: {other:?}"),
        }
    }

    async fn request(&mut self, id: &str, operation: ClientOperation) {
        let request = ClientRequest {
            id: id.into(),
            epoch: self.1.clone(),
            operation,
        };
        self.send(FromClient::DesktopRequest(request.into())).await;
    }

    /// The reply to `id`; deltas that come first are passed over.
    async fn reply(&mut self, id: &str) -> ClientReply {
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

    async fn ask(&mut self, id: &str, operation: ClientOperation) -> ClientReply {
        self.request(id, operation).await;
        self.reply(id).await
    }
}

fn projects() -> ResourceKey {
    ResourceKey::Global(GlobalResource::Projects)
}

fn add_project(dir: &Path, name: &str) -> ClientOperation {
    let path = dir.join(name);
    std::fs::create_dir_all(&path).unwrap();
    // Read first in the tests that need the revision; 0 is refused as stale otherwise.
    ClientOperation::Projects(ProjectOperation::Add {
        path: path.to_string_lossy().into_owned(),
        name: None,
        expected_revision: 0,
    })
}

#[tokio::test]
async fn the_same_user_is_welcomed_as_owner_and_served() {
    let dir = tempfile::tempdir().unwrap();
    let served = serve(dir.path());
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    let meta = std::fs::symlink_metadata(&served.paths.endpoint).unwrap();
    assert!(meta.file_type().is_socket());
    assert_eq!(meta.permissions().mode() & 0o777, 0o600);

    let mut raw = Raw::connect(&served.paths).await;
    let welcome = raw.hello().await;
    assert_eq!(welcome.request_id, "hello-1");
    assert_eq!(welcome.role, pb::DeviceRole::Owner as i32);
    let capabilities = welcome.capabilities.unwrap();
    assert!(capabilities.desktop && capabilities.management);
    let identity = welcome.identity.unwrap();
    assert_eq!(
        identity.host_id,
        std::fs::read_to_string(dir.path().join("config/host-id")).unwrap()
    );

    let reply = raw.ask("settings", ClientOperation::ReadSettings).await;
    assert!(matches!(reply.payload, ClientReplyPayload::Settings(_)));
    assert_eq!(reply.identity.epoch.as_str(), identity.epoch);
    // Management is an owner's, over local IPC with remote control off.
    let status = raw
        .ask(
            "remote",
            ClientOperation::Remote(RemoteOperation::ReadStatus),
        )
        .await;
    match status.payload {
        ClientReplyPayload::Remote(status) => {
            // Local-only: no network listener was opened for this client.
            assert!(!status.enabled, "{status:?}");
            assert!(
                status
                    .peer
                    .as_ref()
                    .is_none_or(|peer| peer.bound_address.is_none()),
                "{status:?}"
            );
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn welcome_carries_the_service_version_it_was_given() {
    let dir = tempfile::tempdir().unwrap();
    let mut options = client::options(dir.path());
    options.service_version = "9.9.9+test".into();
    let served = serve_with(dir.path(), options);

    let mut raw = Raw::connect(&served.paths).await;
    let welcome = raw.hello().await;
    assert_eq!(welcome.identity.unwrap().service_version, "9.9.9+test");
}

#[tokio::test]
async fn revision_mismatch_reports_the_host_revision_and_version() {
    let dir = tempfile::tempdir().unwrap();
    let mut options = client::options(dir.path());
    options.service_version = "9.9.9+test".into();
    let served = serve_with(dir.path(), options);

    let mut raw = Raw::connect(&served.paths).await;
    match raw
        .hello_with(
            ProtocolRevision::CURRENT.0 - 1,
            pb::ClientProfile::Desktop as i32,
        )
        .await
    {
        FromHost::Error(error) => {
            assert_eq!(error.code, "revision_mismatch");
            let identity = error.identity.expect("the Host identity comes with it");
            assert_eq!(identity.protocol_revision, ProtocolRevision::CURRENT.0);
            assert_eq!(identity.service_version, "9.9.9+test");
        }
        other => panic!("{other:?}"),
    }
    // Other refusals carry no identity.
    let mut raw = Raw::connect(&served.paths).await;
    match raw.hello_with(ProtocolRevision::CURRENT.0, 0).await {
        FromHost::Error(error) => assert!(error.identity.is_none()),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn an_incompatible_hello_is_refused_with_its_code() {
    let dir = tempfile::tempdir().unwrap();
    let served = serve(dir.path());
    for (revision, profile, code) in [
        (
            ProtocolRevision::CURRENT.0 + 1,
            pb::ClientProfile::Desktop as i32,
            "revision_mismatch",
        ),
        (ProtocolRevision::CURRENT.0, 0, "unsupported_profile"),
    ] {
        let mut raw = Raw::connect(&served.paths).await;
        match raw.hello_with(revision, profile).await {
            FromHost::Error(error) => assert_eq!(error.code, code),
            other => panic!("{other:?}"),
        }
        assert!(raw.try_recv(WAIT).await.is_none(), "closed after refusing");
    }
    // A request before the handshake is refused too.
    let mut raw = Raw::connect(&served.paths).await;
    raw.request("early", ClientOperation::ReadSettings).await;
    match raw.recv().await {
        FromHost::Error(error) => assert_eq!(error.code, "handshake_required"),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn deltas_follow_on_per_subscription_and_carry_the_identity() {
    let dir = tempfile::tempdir().unwrap();
    let served = serve(dir.path());
    let mut raw = Raw::connect(&served.paths).await;
    let welcome = raw.hello().await;
    let subscribed = raw
        .ask(
            "sub",
            ClientOperation::Subscriptions(SubscriptionOperation::Subscribe {
                source_filter: Default::default(),
                subscription_id: "projects".into(),
                resources: vec![projects()],
                after: None,
            }),
        )
        .await;
    let ClientReplyPayload::Subscription(ready) = subscribed.payload else {
        panic!("{subscribed:?}");
    };
    let mut cursor = ready.revision;
    for name in ["one", "two"] {
        let revision = match raw
            .ask(
                "read",
                ClientOperation::Projects(ProjectOperation::Read {
                    cursor: None,
                    limit: 10,
                }),
            )
            .await
            .payload
        {
            ClientReplyPayload::Projects(page) => page.revision,
            other => panic!("{other:?}"),
        };
        let ClientOperation::Projects(ProjectOperation::Add { path, .. }) =
            add_project(dir.path(), name)
        else {
            unreachable!()
        };
        raw.request(
            "add",
            ClientOperation::Projects(ProjectOperation::Add {
                path,
                name: None,
                expected_revision: revision,
            }),
        )
        .await;
        // The reply and the delta come in either order; both are waited for.
        let (mut answered, mut told) = (false, None);
        while !answered || told.is_none() {
            match raw.recv().await {
                FromHost::ResourceChanges(changes) if told.is_none() => told = Some(changes),
                FromHost::DesktopReply(reply) => {
                    let reply = ClientReply::try_from(reply).unwrap();
                    assert!(
                        !matches!(reply.payload, ClientReplyPayload::Failure(_)),
                        "{reply:?}"
                    );
                    answered = true;
                }
                other => panic!("{other:?}"),
            }
        }
        let changes = told.unwrap();
        let identity = changes.identity.clone().unwrap();
        assert_eq!(identity, welcome.identity.clone().unwrap());
        assert_eq!(changes.subscription_id, "projects");
        assert_eq!(changes.from_revision, cursor, "contiguous");
        cursor = changes.to_revision;
        assert_eq!(
            changes.changes[0].key.clone().unwrap(),
            pb::DesktopResourceKey::from(projects())
        );
    }
}

#[tokio::test]
async fn a_client_that_stops_reading_neither_blocks_another_nor_misses_a_change() {
    let dir = tempfile::tempdir().unwrap();
    let served = serve(dir.path());
    let mut slow = Raw::connect(&served.paths).await;
    slow.hello().await;
    // The projects, which the other client changes with every request.
    slow.ask(
        "sub",
        ClientOperation::Subscriptions(SubscriptionOperation::Subscribe {
            source_filter: Default::default(),
            subscription_id: "projects".into(),
            resources: vec![projects()],
            after: None,
        }),
    )
    .await;

    let mut fast = Raw::connect(&served.paths).await;
    fast.hello().await;
    let revision = |reply: ClientReply| match reply.payload {
        ClientReplyPayload::Projects(page) => page.revision,
        other => panic!("not the projects: {other:?}"),
    };
    let read = ClientOperation::Projects(ProjectOperation::Read {
        cursor: None,
        limit: 10,
    });
    let mut current = revision(fast.ask("read", read).await);
    let ClientOperation::Projects(ProjectOperation::Add { path, .. }) =
        add_project(dir.path(), "toggled")
    else {
        unreachable!()
    };
    // Far more changes than the slow client's queue and socket buffers hold.
    for n in 0..1500 {
        let change = if n % 2 == 0 {
            ProjectOperation::Add {
                path: path.clone(),
                name: None,
                expected_revision: current,
            }
        } else {
            ProjectOperation::Remove {
                project_id: path.clone(),
                expected_revision: current,
            }
        };
        let id = format!("change-{n}");
        let reply = tokio::time::timeout(
            Duration::from_secs(2),
            fast.ask(&id, ClientOperation::Projects(change)),
        )
        .await
        .expect("the other client is still served");
        current = revision(reply);
    }

    // The slow client reads at last: before it may believe it is in sync again, it is told
    // the subscription must be re-read.
    let mut cursor = None;
    loop {
        match slow.recv().await {
            FromHost::ResourceChanges(changes) => {
                if let Some(cursor) = cursor {
                    assert_eq!(changes.from_revision, cursor, "no silent gap");
                }
                cursor = Some(changes.to_revision);
            }
            FromHost::SubscriptionInvalidated(invalid) => {
                assert_eq!(invalid.subscription_id, "projects");
                assert_eq!(invalid.reason, "backpressure");
                break;
            }
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test]
async fn connections_beyond_the_limit_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let served = serve(dir.path());
    let mut open = Vec::new();
    for _ in 0..16 {
        let mut raw = Raw::connect(&served.paths).await;
        raw.hello().await;
        open.push(raw);
    }
    let mut extra = Raw::connect(&served.paths).await;
    match extra.recv().await {
        FromHost::Error(error) => assert_eq!(error.code, "too_many_connections"),
        other => panic!("{other:?}"),
    }
    // One leaves: a new client is let in.
    drop(open.pop());
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        let mut raw = Raw::connect(&served.paths).await;
        match raw
            .hello_with(
                ProtocolRevision::CURRENT.0,
                pb::ClientProfile::Desktop as i32,
            )
            .await
        {
            FromHost::ServiceWelcome(_) => break,
            FromHost::Error(error) if error.code == "too_many_connections" => {
                assert!(std::time::Instant::now() < deadline, "slot never freed");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test]
async fn meerkat_client_connects_reads_and_is_told_of_changes() {
    use meerkat_client::{Client, ClientEvent, ClientOptions, Endpoint};
    let dir = tempfile::tempdir().unwrap();
    let served = serve(dir.path());
    let client = Client::connect(
        Endpoint::Local(served.paths.clone()),
        ClientOptions::default(),
    )
    .await
    .unwrap();
    let mut events = client.take_events().unwrap();
    let welcome = client.welcome().unwrap();
    assert_eq!(welcome.role, meerkat_protocol::view::DeviceRole::Owner);

    let read = ClientOperation::Projects(ProjectOperation::Read {
        cursor: None,
        limit: 10,
    });
    client.watch(vec![(projects(), read)]).await.unwrap();
    let revision = match &*client.cached(&projects()).unwrap().payload {
        ClientReplyPayload::Projects(page) => page.revision,
        other => panic!("{other:?}"),
    };
    let ClientOperation::Projects(ProjectOperation::Add { path, .. }) =
        add_project(dir.path(), "watched")
    else {
        unreachable!()
    };
    client
        .request(ClientOperation::Projects(ProjectOperation::Add {
            path: path.clone(),
            name: None,
            expected_revision: revision,
        }))
        .await
        .unwrap();
    // The Host's delta makes the client re-read; the cache then lists the project.
    loop {
        match tokio::time::timeout(WAIT, events.recv()).await.unwrap() {
            Some(ClientEvent::Changed(keys)) if keys.contains(&projects()) => {
                let cached = client.cached(&projects()).unwrap();
                if let ClientReplyPayload::Projects(page) = &*cached.payload
                    && page.projects.iter().any(|p| p.path == path)
                {
                    assert!(!cached.stale);
                    break;
                }
            }
            Some(ClientEvent::Connected { .. } | ClientEvent::Changed(_)) => {}
            other => panic!("{other:?}"),
        }
    }
}

/// A Claude history session `hist`, saved where the Host's listing finds it.
fn saved_history(dir: &Path) -> meerkat_protocol::view::SessionAddress {
    let project = dir.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let saved = dir.join("agents/projects/-project");
    std::fs::create_dir_all(&saved).unwrap();
    let cwd = project.to_string_lossy();
    let rows = [
        serde_json::json!({"type":"user","uuid":"u1","parentUuid":null,"sessionId":"hist","cwd":cwd,"message":{"role":"user","content":"first"}}),
        serde_json::json!({"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"hist","cwd":cwd,"message":{"role":"assistant","content":[{"type":"text","text":"one"}]}}),
    ];
    let rows: String = rows.iter().map(|row| format!("{row}\n")).collect();
    std::fs::write(saved.join("hist.jsonl"), rows).unwrap();
    meerkat_protocol::view::SessionAddress::new(meerkat_protocol::view::Provider::Claude, "hist")
        .unwrap()
}

#[tokio::test]
async fn a_client_that_rereads_on_every_change_comes_to_rest() {
    use meerkat_client::{Client, ClientEvent, ClientOptions, Endpoint};
    use meerkat_protocol::view::{ObservationOperation, SessionResource};
    let dir = tempfile::tempdir().unwrap();
    let session = saved_history(dir.path());
    let served = serve(dir.path());
    let client = Client::connect(
        Endpoint::Local(served.paths.clone()),
        ClientOptions::default(),
    )
    .await
    .unwrap();
    let mut events = client.take_events().unwrap();
    let root = ResourceKey::Global(GlobalResource::Root);
    let page = ResourceKey::Session {
        session: session.clone(),
        resource: SessionResource::Conversation,
    };
    // What a desktop shows: the session list, attention, and a listed session it has not
    // opened, whose every read the Host answers off its thread.
    client
        .watch(vec![
            (
                root.clone(),
                ClientOperation::ReadSnapshot {
                    source_filter: Default::default(),
                    cursor: None,
                    limit: 200,
                },
            ),
            (
                ResourceKey::Global(GlobalResource::Attention),
                ClientOperation::Observe(ObservationOperation::ReadAttention {
                    source_filter: Default::default(),
                    cursor: None,
                    limit: 200,
                    include_handled: false,
                }),
            ),
            (
                page.clone(),
                ClientOperation::ReadConversation {
                    session: session.clone(),
                    before: None,
                    limit: 50,
                },
            ),
        ])
        .await
        .unwrap();
    let shown = || {
        let listed = matches!(
            client.cached(&root).as_deref_payload(),
            Some(ClientReplyPayload::Snapshot(snapshot))
                if snapshot.sessions.iter().any(|s| s.address == session)
        );
        let read = matches!(
            client.cached(&page).as_deref_payload(),
            Some(ClientReplyPayload::Conversation(detail)) if !detail.transcript.messages.is_empty()
        );
        listed && read
    };
    // Each change is re-read, each re-read is a Host batch: once all is shown and nothing
    // moves, nothing is told any more.
    let deadline = tokio::time::Instant::now() + WAIT;
    let mut told = 0;
    loop {
        match tokio::time::timeout(Duration::from_millis(1500), events.recv()).await {
            Err(_) if shown() => break,
            Err(_) => {}
            Ok(Some(ClientEvent::Changed(_) | ClientEvent::Connected { .. })) => told += 1,
            Ok(other) => panic!("{other:?}"),
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "never came to rest: {told} changes told"
        );
    }
    assert!(told < 20, "{told} changes told for a quiet Host");
}

trait Payload {
    fn as_deref_payload(&self) -> Option<&ClientReplyPayload>;
}

impl Payload for Option<meerkat_client::CachedResource> {
    fn as_deref_payload(&self) -> Option<&ClientReplyPayload> {
        self.as_ref().map(|cached| &*cached.payload)
    }
}

#[tokio::test]
async fn peer_settings_and_remote_off_are_managed_over_real_ipc() {
    use meerkat_protocol::view::{HostSettingsPatch, ListenerState, PeerConnectivitySettings};
    let dir = tempfile::tempdir().unwrap();
    let served = serve(dir.path());
    let mut raw = Raw::connect(&served.paths).await;
    raw.hello().await;
    let before = match raw
        .ask("read-before", ClientOperation::ReadSettings)
        .await
        .payload
    {
        ClientReplyPayload::Settings(v) => v,
        other => panic!("{other:?}"),
    };
    let peer = PeerConnectivitySettings {
        bind_address: "127.0.0.1:0".into(),
        advertised_addresses: vec![],
        relay_urls: vec!["https://127.0.0.1:9/".into()],
        automatic_port_mapping: false,
        relay_qad: Some(std::collections::BTreeMap::from([(
            "https://127.0.0.1:9/".into(),
            std::num::NonZeroU16::new(50555).unwrap(),
        )])),
    };
    let reply = raw
        .ask(
            "peer-on",
            ClientOperation::UpdateSettings {
                expected_revision: before.revision,
                patch: HostSettingsPatch {
                    remote_enabled: Some(true),
                    peer_connectivity: Some(peer.clone()),
                    ..Default::default()
                },
            },
        )
        .await;
    assert!(matches!(
        reply.payload,
        ClientReplyPayload::SettingsUpdate(_)
    ));
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let reply = raw
            .ask(
                "peer-status",
                ClientOperation::Remote(RemoteOperation::ReadStatus),
            )
            .await;
        match reply.payload {
            ClientReplyPayload::Remote(v)
                if v.peer
                    .as_ref()
                    .is_some_and(|p| p.state == ListenerState::Listening) =>
            {
                break;
            }
            other => assert!(tokio::time::Instant::now() < deadline, "{other:?}"),
        };
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let current = match raw
        .ask("read-configured", ClientOperation::ReadSettings)
        .await
        .payload
    {
        ClientReplyPayload::Settings(v) => v,
        other => panic!("{other:?}"),
    };
    assert_eq!(current.effective.peer_connectivity, Some(peer));
    let mut another = Raw::connect(&served.paths).await;
    assert!(another.hello().await.relay_qad.is_none());
    drop(another);
    let reply = raw
        .ask(
            "peer-off",
            ClientOperation::UpdateSettings {
                expected_revision: current.revision,
                patch: HostSettingsPatch {
                    remote_enabled: Some(false),
                    ..Default::default()
                },
            },
        )
        .await;
    assert!(matches!(
        reply.payload,
        ClientReplyPayload::SettingsUpdate(_)
    ));
    loop {
        let reply = raw
            .ask(
                "peer-off-status",
                ClientOperation::Remote(RemoteOperation::ReadStatus),
            )
            .await;
        match reply.payload {
            ClientReplyPayload::Remote(v)
                if v.peer
                    .as_ref()
                    .is_some_and(|p| p.state == ListenerState::Off) =>
            {
                break;
            }
            other => assert!(tokio::time::Instant::now() < deadline, "{other:?}"),
        };
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Both the existing IPC connection and a new IPC service session survive remote off.
    assert!(
        matches!(raw.ask("still-open",ClientOperation::ReadSettings).await.payload,ClientReplyPayload::Settings(v) if !v.effective.remote_enabled && v.effective.peer_connectivity.is_some())
    );
    let mut fresh = Raw::connect(&served.paths).await;
    fresh.hello().await;
    assert!(matches!(
        fresh
            .ask("fresh", ClientOperation::ReadSettings)
            .await
            .payload,
        ClientReplyPayload::Settings(_)
    ));
}

/// A desktop can forward the selected working-tree change to another independently
/// registered Host. The local source requires catalog registration, the apply target also needs a directory grant.
#[tokio::test]
async fn workspace_git_transfers_a_selected_file_between_two_hosts_over_ipc() {
    use meerkat_protocol::view::{WorkspaceOperation as Git, WorkspaceReply};
    use meerkat_service_manager::trusted_directories as trust;
    use std::process::Command;

    let source = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    let src = source.path().join("checkout");
    let dst = target.path().join("checkout");
    std::fs::create_dir(&src).unwrap();
    for args in [
        vec!["init", "-q"],
        vec![
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "user.name=Test",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "commit",
            "--allow-empty",
            "-qm",
            "base",
        ],
    ] {
        assert!(
            Command::new("git")
                .current_dir(&src)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    assert!(
        Command::new("git")
            .args(["clone", "-q", "--no-local"])
            .arg(&src)
            .arg(&dst)
            .status()
            .unwrap()
            .success()
    );

    let a = serve(source.path());
    let b = serve(target.path());
    let mut source_peer = Raw::connect(&a.paths).await;
    let mut target_peer = Raw::connect(&b.paths).await;
    for (peer, repo) in [(&mut source_peer, &src), (&mut target_peer, &dst)] {
        peer.hello().await;
        let read = peer
            .ask(
                "read",
                ClientOperation::Projects(ProjectOperation::Read {
                    cursor: None,
                    limit: 10,
                }),
            )
            .await;
        let ClientReplyPayload::Projects(page) = read.payload else {
            panic!("no catalog")
        };
        let add = peer
            .ask(
                "add",
                ClientOperation::Projects(ProjectOperation::Add {
                    path: repo.to_str().unwrap().into(),
                    name: None,
                    expected_revision: page.revision,
                }),
            )
            .await;
        assert!(
            matches!(add.payload, ClientReplyPayload::Projects(_)),
            "{add:?}"
        );
    }
    let workspace = |op| ClientOperation::Projects(ProjectOperation::Workspace(op));
    std::fs::write(src.join("selected.txt"), b"new contents\n").unwrap();
    std::fs::write(src.join("private.txt"), b"not selected\n").unwrap();
    let result = source_peer
        .ask(
            "export",
            workspace(Git::Diff {
                project_id: src.to_str().unwrap().into(),
                paths: vec!["selected.txt".into()],
            }),
        )
        .await
        .payload;
    let ClientReplyPayload::Workspace(payload) = result else {
        panic!("export: {result:?}")
    };
    let WorkspaceReply::Patch { base, patch } = *payload else {
        panic!("expected exported patch")
    };
    let apply = || {
        workspace(Git::Apply {
            project_id: dst.to_str().unwrap().into(),
            base: base.clone(),
            patch: patch.clone(),
        })
    };
    let refused = target_peer.ask("untrusted-apply", apply()).await;
    assert!(
        matches!(refused.payload, ClientReplyPayload::Failure(ref error) if error.code == "workspace_git_failed")
    );
    assert!(!dst.join("selected.txt").exists());
    trust::add(&target.path().join("config"), &dst).unwrap();
    let result = target_peer.ask("apply", apply()).await.payload;
    assert!(
        matches!(result,ClientReplyPayload::Workspace(ref payload) if matches!(**payload, WorkspaceReply::Message(_))),
        "{result:?}"
    );
    assert_eq!(
        std::fs::read(dst.join("selected.txt")).unwrap(),
        b"new contents\n"
    );
    assert!(!dst.join("private.txt").exists());
}
