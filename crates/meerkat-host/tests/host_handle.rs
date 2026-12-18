//! The Host on its own thread: an idle Host stays quiet toward its protocol clients, and
//! dropping it shuts it down.

#[path = "support/client.rs"]
mod client;

use client::enable_remote;

use meerkat_host::application::Principal;
use meerkat_host::host::{ChangeSink, ClientConnection, Host, HostOptions, prepare};
use meerkat_protocol::view::{
    ClientOperation, ClientProfile, ClientReplyPayload, ClientRequest, Epoch, GlobalResource,
    RemoteOperation, ResourceChanges, ResourceKey, RuntimeOperation, SubscriptionOperation,
};
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How the tests start the Host in `dir`: no login shell, phones on loopback only and not
/// advertised, both Agents' config folders inside `dir`, and runtimes that do not exist, so
/// no real Agent CLI runs.
fn options(dir: &Path, user_dir: &Path) -> HostOptions {
    HostOptions {
        user_dir: user_dir.to_owned(),
        ..client::options(dir)
    }
}

/// Starts the Host in `dir` for protocol clients.
fn host(dir: &Path, user_dir: &Path) -> Host {
    prepare(options(dir, user_dir)).serve().unwrap()
}

/// Remembers every delta the Host delivers to one connection.
struct Recorder(mpsc::Sender<ResourceChanges>);

impl ChangeSink for Recorder {
    fn deliver(&self, changes: ResourceChanges) {
        let _ = self.0.send(changes);
    }
}

/// Waits until nothing is delivered for `quiet`, as the Host's startup work (runtime
/// detection, its watchers' and the remote thread's first reports) settles; false if it
/// never does within `within`.
fn settle(changes: &mpsc::Receiver<ResourceChanges>, quiet: Duration, within: Duration) -> bool {
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if changes.recv_timeout(quiet).is_err() {
            return true;
        }
    }
    false
}

/// Sends `operation` and waits for its reply.
async fn ask(
    connection: &ClientConnection,
    epoch: &Epoch,
    operation: ClientOperation,
) -> ClientReplyPayload {
    let reply = tokio::time::timeout(
        Duration::from_secs(10),
        connection.request(ClientRequest {
            id: "ask".into(),
            epoch: Some(epoch.clone()),
            operation,
        }),
    )
    .await
    .expect("the Host answers")
    .expect("the reply is not dropped");
    reply.payload
}

#[tokio::test]
async fn idle_host_sends_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path(), dir.path());
    let (sender, changes) = mpsc::channel();
    let (connection, identity) = host
        .handle()
        .open(
            Principal::LocalUser,
            ClientProfile::Desktop,
            Box::new(Recorder(sender)),
        )
        .await
        .expect("the Host takes a connection");
    let epoch = identity.epoch;
    // Everything a client can watch.
    let resources = [
        GlobalResource::Root,
        GlobalResource::History,
        GlobalResource::Attention,
        GlobalResource::Projects,
        GlobalResource::Worktrees,
        GlobalResource::Runtimes,
        GlobalResource::Integrations,
        GlobalResource::Remote,
        GlobalResource::Devices,
    ]
    .map(ResourceKey::Global);
    let subscribed = ask(
        &connection,
        &epoch,
        ClientOperation::Subscriptions(SubscriptionOperation::Subscribe {
            source_filter: Default::default(),
            subscription_id: "idle".into(),
            resources: resources.to_vec(),
            after: None,
        }),
    )
    .await;
    assert!(
        matches!(subscribed, ClientReplyPayload::Subscription(_)),
        "{subscribed:?}"
    );
    // A quiet interval alone can occur before startup work completes (remote startup such as
    // resolving the computer name, or initial runtime and host-tool probes). Wait for those
    // initial reports so that delayed startup work is not mistaken for periodic idle work.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let devices = ask(
            &connection,
            &epoch,
            ClientOperation::Remote(RemoteOperation::ReadDevices {
                cursor: None,
                limit: 64,
            }),
        )
        .await;
        let status = ask(
            &connection,
            &epoch,
            ClientOperation::Remote(RemoteOperation::ReadStatus),
        )
        .await;
        let runtimes = ask(
            &connection,
            &epoch,
            ClientOperation::Runtimes(RuntimeOperation::Read),
        )
        .await;
        // Devices and remote status start at revision 1 until the remote thread reports;
        // runtime and host-tool probes stay busy until initial startup detection finishes.
        if let (
            ClientReplyPayload::Devices(devices),
            ClientReplyPayload::Remote(status),
            ClientReplyPayload::Runtimes(runtimes),
        ) = (&devices, &status, &runtimes)
            && devices.revision > 1
            && status.revision > 1
            && runtimes.probes.iter().all(|probe| !probe.busy)
            && runtimes.host_tools.iter().all(|tool| !tool.busy)
        {
            assert!(
                devices.error.is_none(),
                "isolated devices load: {devices:?}"
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the Host completes startup before the idle check: {devices:?} / {status:?} / {runtimes:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // A Host that kept itself busy (polling, changing on every pass) never goes quiet.
    assert!(
        settle(
            &changes,
            Duration::from_millis(400),
            Duration::from_secs(10)
        ),
        "the Host settles after starting"
    );
    // A read changes nothing and starts no work of the Host's: nothing is delivered.
    let snapshot = ask(
        &connection,
        &epoch,
        ClientOperation::ReadSnapshot {
            source_filter: Default::default(),
            cursor: None,
            limit: 10,
        },
    )
    .await;
    assert!(
        matches!(snapshot, ClientReplyPayload::Snapshot(_)),
        "{snapshot:?}"
    );
    let next = changes.recv_timeout(Duration::from_millis(300));
    assert!(next.is_err(), "an idle Host tells nothing: {next:?}");
}

#[cfg(unix)]
#[test]
fn dropping_host_stops_it_and_removes_link_socket() {
    let dir = tempfile::tempdir().unwrap();
    // macOS limits socket paths to 104 bytes, so the socket's directory is short.
    let user_dir = tempfile::Builder::new()
        .prefix("mk")
        .tempdir_in("/tmp")
        .unwrap();
    let socket = user_dir.path().join("link.sock");
    let host = host(dir.path(), user_dir.path());
    let deadline = Instant::now() + Duration::from_secs(3);
    while !socket.exists() {
        assert!(Instant::now() < deadline, "the Host listens on link.sock");
        std::thread::sleep(Duration::from_millis(10));
    }
    let dropped = Instant::now();
    drop(host);
    assert!(
        dropped.elapsed() < Duration::from_secs(3),
        "{:?}",
        dropped.elapsed()
    );
    assert!(!socket.exists(), "dropping the Host removes its socket");
}

#[test]
fn dropping_host_keeps_atomically_saved_peer_settings() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path(), dir.path());
    // Explicit peer settings are saved before they take effect.
    let connection = host
        .handle()
        .connect(Principal::LocalUser, ClientProfile::Desktop)
        .unwrap();
    let port = enable_remote(&connection);
    drop(connection);
    drop(host);
    let saved = meerkat_host::HostSettings::load(&dir.path().join("config")).unwrap();
    assert_eq!(saved.remote.peer.unwrap().bind_address.port(), port);
}

#[test]
fn unreadable_settings_are_known_before_the_host_starts() {
    let dir = tempfile::tempdir().unwrap();
    let options = options(dir.path(), dir.path());
    let file = options.config_dir.join("host.sqlite3");
    std::fs::write(&file, "broken").unwrap();
    // Not started here: with its defaults it would look for the real Agent CLIs.
    let prepared = prepare(options);
    assert!(
        prepared.settings_error().is_some(),
        "known before it starts"
    );
    drop(prepared);
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "broken",
        "left as it is"
    );
}
