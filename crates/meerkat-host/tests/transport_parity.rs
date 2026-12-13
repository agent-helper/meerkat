//! One business fixture through both transports: a session on a fake Codex that asks for
//! an approval, two clients racing to approve it, then an interrupt. Over local IPC (the
//! standard protocol, via `meerkat-client`) and over real QUIC (the MOBILE profile)
//! the Host must reach the same outcome: one approval accepted, the other refused, the turn
//! interrupted and nothing left pending.
//!
//! The local run reads and writes through local IPC alone: the pending approval from the
//! conversation read, whether the turn runs from the session snapshot.

#![cfg(unix)]

#[path = "support/client.rs"]
mod client;
#[path = "support/phone.rs"]
mod phone;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use meerkat_client::{Client, ClientError, ClientOptions, Endpoint};
use meerkat_host::host::{Host, HostOptions, prepare};
use meerkat_host::language::Locale;
use meerkat_host::remote::control::Change;
use meerkat_host::transport::{LocalListener, LocalService};
use meerkat_protocol::view::{
    ClientOperation, ClientReplyPayload, ConversationDetail, Provider, RemoteOperation,
    SessionAddress, SessionLocation, SessionOperation, SubmittedPrompt,
};
use meerkat_service_manager::{InstanceGuard, InstancePaths, InstanceSpec};
use phone::QrPayload;
use phone::{
    Host as FromHost, Phone, Ws, control, control_reply, control_request, conversation_request,
    kind, pair, pb, recv, send,
};

const LONG: Duration = Duration::from_secs(20);

/// A fake `codex` asking for an approval on every turn, then waiting to be interrupted.
fn fake_codex(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let mut source = include_str!("../../codex-app-server/tests/peer.py").to_owned();
    for (from, to) in [
        (
            "import json, sys, os, subprocess, signal, time",
            "import json, sys, os, subprocess, signal, time\nif '--version' in sys.argv: print('codex-cli 1.0'); sys.exit(0)",
        ),
        ("open(\"pid\",\"w\").write(str(os.getpid()))", "pass"),
        (
            "assert v['params']['approvalPolicy']=='on-request'",
            "assert 'approvalPolicy' not in v['params']",
        ),
        (
            "assert v['params']['sandbox']=='read-only'",
            "assert 'sandbox' not in v['params']",
        ),
    ] {
        assert!(source.contains(from), "peer.py changed: {from}");
        source = source.replacen(from, to, 1);
    }
    let cli = dir.join("agent");
    std::fs::write(&cli, source).unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    cli
}

/// A Host with a listed project, a paired phone and local IPC.
struct Fixture {
    _dir: tempfile::TempDir,
    project: String,
    observer: Ws,
    service: Option<LocalService>,
    host: Option<Host>,
    paths: InstancePaths,
    _guard: InstanceGuard,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        drop(self.service.take());
        drop(self.host.take());
    }
}

async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let project = std::fs::canonicalize(project).unwrap();
    std::fs::write(project.join("mode"), "approval").unwrap();
    let config_dir = dir.path().join("config");
    std::fs::create_dir_all(&config_dir).unwrap();
    let codex = fake_codex(dir.path());
    client::fixture_settings(codex).save(&config_dir).unwrap();
    let host = prepare(HostOptions {
        config_dir: config_dir.clone(),
        user_dir: dir.path().to_owned(),
        capture_login_env: false,
        documents: None,
        temp_dirs: Vec::new(),
        locale: Locale::English,
        provider_root: Some(dir.path().join("agents")),
        service_version: "0.0.0-test".into(),
        supervised: false,
        updates_integrations: true,
        service: None,
        worktree_root: dir.path().join("worktrees"),
    })
    .serve()
    .unwrap();
    let project = project.to_str().unwrap().to_owned();
    // Listed project, phones let in, a code shown: over the protocol, off the test's runtime
    // (the client waits with blocking reads).
    let (owner, url) = {
        let handle = host.handle();
        let project = project.clone();
        tokio::task::spawn_blocking(move || {
            let owner = handle
                .connect(
                    meerkat_host::application::Principal::LocalUser,
                    meerkat_protocol::view::ClientProfile::Desktop,
                )
                .unwrap();
            client::add_project(&owner, &project);
            let url = client::start_pairing(&owner);
            // The pairing flow goes with the connection that started it.
            (owner, url)
        })
        .await
        .unwrap()
    };
    let qr = QrPayload::parse(&url).unwrap();
    let phone = Phone::new();
    let (observer, _) = pair(&phone, &qr).await;
    // The pairing flow goes with the connection that started it: the clients below start
    // their own.
    drop(owner);

    let paths = InstancePaths::resolve_in(
        &InstanceSpec {
            config_dir,
            is_default: false,
        },
        &dir.path().join("run"),
    )
    .unwrap();
    let guard = InstanceGuard::acquire(&paths).unwrap().unwrap();
    guard.clear_stale_endpoint().unwrap();
    let service = LocalListener::bind(&paths, host.handle())
        .unwrap()
        .spawn()
        .unwrap();
    Fixture {
        _dir: dir,
        project,
        observer,
        service: Some(service),
        host: Some(host),
        paths,
        _guard: guard,
    }
}

/// What the Host did with the fixture's requests.
#[derive(Debug, PartialEq, Eq)]
struct Outcome {
    created: bool,
    /// The two racing approvals' results, sorted: `accepted` or the refusal's code.
    approvals: Vec<String>,
    interrupted: bool,
    running_after: bool,
    pending_after: usize,
}

/// Reads `session` over the phone's connection.
async fn snapshot(ws: &mut Ws, id: &str, session: &str) -> pb::Snapshot {
    send(
        ws,
        &control_request(id, conversation_request(pb::Provider::Codex, session)),
    )
    .await;
    loop {
        let message = tokio::time::timeout(LONG, recv(ws)).await.unwrap();
        match kind(&message) {
            Some(FromHost::Reply(reply)) if reply.id == id => match control_reply(reply) {
                Ok(pb::control_reply::Kind::Conversation(snapshot)) => return snapshot,
                other => panic!("not a snapshot: {other:?}"),
            },
            Some(FromHost::Updates(_)) => {}
            _ => panic!("waiting for the snapshot: {message:?}"),
        }
    }
}

/// Reads `session` until `done` accepts it.
async fn snapshot_until(
    ws: &mut Ws,
    session: &str,
    done: impl Fn(&pb::Snapshot) -> bool,
) -> pb::Snapshot {
    let deadline = Instant::now() + LONG;
    let mut n = 0;
    loop {
        n += 1;
        let read = snapshot(ws, &format!("read-{n}"), session).await;
        if done(&read) {
            return read;
        }
        assert!(Instant::now() < deadline, "never reached: {read:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A phone reply as a result: `accepted`, or the refusal's code.
fn phone_result(message: &Option<pb::HostMessage>) -> String {
    match kind(message) {
        Some(FromHost::Reply(reply)) => match control_reply(reply) {
            Ok(pb::control_reply::Kind::Receipt(_)) => "accepted".into(),
            Ok(pb::control_reply::Kind::Failure(failure)) => failure.code.clone(),
            Ok(other) => panic!("not a receipt: {other:?}"),
            Err(code) => code,
        },
        other => panic!("not a reply: {other:?}"),
    }
}

async fn phone_change(ws: &mut Ws, id: &str, change: &Change) -> Option<pb::HostMessage> {
    send(ws, &control(id, change)).await;
    loop {
        let message = tokio::time::timeout(LONG, recv(ws)).await.unwrap();
        match kind(&message) {
            Some(FromHost::Reply(reply)) if reply.id == id => return message,
            Some(FromHost::Updates(_)) => {}
            _ => panic!("waiting for {id}: {message:?}"),
        }
    }
}

/// `session` as the standard protocol reads it over `client`.
async fn conversation(client: &Client, session: &SessionAddress) -> ConversationDetail {
    let reply = client
        .request(ClientOperation::ReadConversation {
            session: session.clone(),
            before: None,
            limit: 50,
        })
        .await
        .unwrap();
    match reply.payload {
        ClientReplyPayload::Conversation(detail) => *detail,
        other => panic!("not a conversation: {other:?}"),
    }
}

/// Reads `session` over `client` until `done` accepts it.
async fn conversation_until(
    client: &Client,
    session: &SessionAddress,
    done: impl Fn(&ConversationDetail) -> bool,
) -> ConversationDetail {
    let deadline = Instant::now() + LONG;
    loop {
        let read = conversation(client, session).await;
        if done(&read) {
            return read;
        }
        assert!(Instant::now() < deadline, "never reached: {read:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Whether a session in `project` runs a turn, as the session snapshot says. The session's
/// address there turns native once bound, so it is found by its folder: the fixture's only.
async fn running_in(client: &Client, project: &str) -> bool {
    let reply = client
        .request(ClientOperation::ReadSnapshot {
            source_filter: Default::default(),
            cursor: None,
            limit: 200,
        })
        .await
        .unwrap();
    match reply.payload {
        ClientReplyPayload::Snapshot(snapshot) => snapshot
            .sessions
            .iter()
            .filter(|s| s.cwd == project)
            .any(|s| s.state.running),
        other => panic!("not a snapshot: {other:?}"),
    }
}

/// Waits until no turn runs in `project`, as read over `client`.
async fn stopped_in(client: &Client, project: &str) {
    let deadline = Instant::now() + LONG;
    while running_in(client, project).await {
        assert!(Instant::now() < deadline, "the turn never stopped");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn client_result<T>(result: &Result<T, ClientError>) -> String {
    match result {
        Ok(_) => "accepted".into(),
        Err(ClientError::Failed { failure, .. }) => failure.code.clone(),
        Err(other) => panic!("{other}"),
    }
}

async fn over_local_ipc() -> Outcome {
    let fixture = fixture().await;
    let options = ClientOptions::default();
    let a = Client::connect(Endpoint::Local(fixture.paths.clone()), options.clone())
        .await
        .unwrap();
    let b = Client::connect(Endpoint::Local(fixture.paths.clone()), options)
        .await
        .unwrap();
    let created = a
        .request(ClientOperation::Sessions(SessionOperation::Create {
            provider: Provider::Codex,
            location: SessionLocation::Project(fixture.project.clone()),
            source: None,
            input: SubmittedPrompt {
                text: "first".into(),
                attachments: Vec::new(),
            },
            permission: None,
            model: None,
            effort: None,
            worktree: false,
        }))
        .await;
    let session = match &created {
        Ok(reply) => match &reply.payload {
            ClientReplyPayload::SessionOpened(opened) => opened.session.clone(),
            other => panic!("{other:?}"),
        },
        Err(error) => panic!("{error}"),
    };
    let pending = conversation_until(&a, &session, |c| !c.pending.is_empty())
        .await
        .pending[0]
        .id
        .clone();
    let respond = || ClientOperation::RespondChoice {
        session: session.clone(),
        pending_id: pending.clone(),
        choice_id: "approve".into(),
        review_token: None,
        feedback: None,
    };
    let (first, second) = tokio::join!(a.request(respond()), b.request(respond()));
    let mut approvals = vec![client_result(&first), client_result(&second)];
    approvals.sort();

    // A connection's own context goes with it: b's pairing flow ends when b leaves, while
    // the turn a started keeps running.
    let pairing = b
        .request(ClientOperation::Remote(RemoteOperation::StartPairing {
            role: Some(meerkat_protocol::view::DeviceRole::Controller),
        }))
        .await;
    assert_eq!(client_result(&pairing), "accepted");
    // While b holds the pairing flow, no other client takes it.
    let start = || {
        a.request(ClientOperation::Remote(RemoteOperation::StartPairing {
            role: Some(meerkat_protocol::view::DeviceRole::Controller),
        }))
    };
    assert_eq!(client_result(&start().await), "pairing_busy");
    b.close();
    drop(b);
    // b is gone and its flow with it: another client can pair now.
    let deadline = Instant::now() + LONG;
    loop {
        let result = client_result(&start().await);
        if result == "accepted" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "b's pairing outlived b: {result}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        running_in(&a, &fixture.project).await,
        "the other client's turn is untouched"
    );

    let interrupted = a.request(ClientOperation::Interrupt(session.clone())).await;
    stopped_in(&a, &fixture.project).await;
    let after = conversation(&a, &session).await;
    Outcome {
        created: created.is_ok(),
        approvals,
        interrupted: client_result(&interrupted) == "accepted",
        running_after: running_in(&a, &fixture.project).await,
        pending_after: after.pending.len(),
    }
}

async fn over_peer() -> Outcome {
    let mut fixture = fixture().await;
    let options = phone::control_request(
        "options",
        pb::control_request::Kind::Options(pb::Options {}),
    );
    send(&mut fixture.observer, &options).await;
    let epoch = loop {
        let message = tokio::time::timeout(LONG, recv(&mut fixture.observer))
            .await
            .unwrap();
        if let Some(FromHost::Reply(reply)) = kind(&message)
            && reply.id == "options"
            && let Ok(pb::control_reply::Kind::Options(options)) = control_reply(reply)
        {
            break options.epoch;
        }
    };
    // Distinct paired devices race approvals. A same-device reconnect now replaces
    // the previous connection, covered by peer_metadata/peer_mobile tests.
    let handle = fixture.host.as_ref().unwrap().handle();
    let (owner, url) = tokio::task::spawn_blocking(move || {
        let owner = handle
            .connect(
                meerkat_host::application::Principal::LocalUser,
                meerkat_protocol::view::ClientProfile::Desktop,
            )
            .unwrap();
        let url = client::start_pairing(&owner);
        (owner, url)
    })
    .await
    .unwrap();
    let qr = QrPayload::parse(&url).unwrap();
    let (mut other, _) = pair(&Phone::new(), &qr).await;
    drop(owner);
    let created = phone_change(
        &mut fixture.observer,
        "create",
        &Change::Create {
            place: Default::default(),
            id: "m-create".into(),
            epoch: epoch.clone(),
            project: fixture.project.clone(),
            provider: "codex".into(),
            text: "first".into(),
            permission: None,
            model: None,
            effort: None,
            attachments: Vec::new(),
            worktree: false,
        },
    )
    .await;
    let Some(FromHost::Reply(reply)) = kind(&created) else {
        unreachable!()
    };
    let Ok(pb::control_reply::Kind::Receipt(receipt)) = control_reply(reply) else {
        panic!("{created:?}")
    };
    let session = receipt.snapshot.unwrap().session.unwrap().session_id;
    let pending = snapshot_until(&mut fixture.observer, &session, |s| !s.pending.is_empty())
        .await
        .pending[0]
        .id
        .clone();
    let respond = |id: &str| Change::Respond {
        id: id.into(),
        epoch: epoch.clone(),
        provider: "codex".into(),
        session_id: session.clone(),
        pending_id: pending.clone(),
        operation: "approve".into(),
        review_token: None,
        feedback: None,
        answers: Vec::new(),
    };
    // Both are sent before either reply is read.
    send(
        &mut fixture.observer,
        &control("approve-a", &respond("approve-a")),
    )
    .await;
    send(&mut other, &control("approve-b", &respond("approve-b"))).await;
    let first = phone_change_reply(&mut fixture.observer, "approve-a").await;
    let second = phone_change_reply(&mut other, "approve-b").await;
    let mut approvals = vec![phone_result(&first), phone_result(&second)];
    approvals.sort();

    let interrupted = phone_change(
        &mut fixture.observer,
        "interrupt",
        &Change::Interrupt {
            id: "m-interrupt".into(),
            epoch,
            provider: "codex".into(),
            session_id: session.clone(),
        },
    )
    .await;
    let after = snapshot_until(&mut fixture.observer, &session, |s| !s.running).await;
    Outcome {
        created: true,
        approvals,
        interrupted: phone_result(&interrupted) == "accepted",
        running_after: after.running,
        pending_after: after.pending.len(),
    }
}

async fn phone_change_reply(ws: &mut Ws, id: &str) -> Option<pb::HostMessage> {
    loop {
        let message = tokio::time::timeout(LONG, recv(ws)).await.unwrap();
        match kind(&message) {
            Some(FromHost::Reply(reply)) if reply.id == id => return message,
            Some(FromHost::Updates(_)) => {}
            _ => panic!("waiting for {id}: {message:?}"),
        }
    }
}

#[tokio::test]
async fn local_ipc_and_peer_reach_the_same_business_outcome() {
    let local = over_local_ipc().await;
    let remote = over_peer().await;
    assert!(local.created && local.interrupted, "{local:?}");
    assert_eq!(local.approvals.len(), 2);
    assert_eq!(
        local.approvals[0], "accepted",
        "one approval taken: {local:?}"
    );
    assert_ne!(
        local.approvals[1], "accepted",
        "the other refused: {local:?}"
    );
    assert!(
        !local.running_after && local.pending_after == 0,
        "{local:?}"
    );
    assert_eq!(local, remote);
}
