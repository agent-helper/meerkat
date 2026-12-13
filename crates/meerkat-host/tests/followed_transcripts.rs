//! A session another process runs, followed by a protocol client of a Host thread: while
//! the client subscribes to its Conversation, the transcript that process writes is watched
//! on disk, so a message appended is told and a re-read shows it. The Host runs in a temp
//! folder whose Agents' files are the test's: the test stands in for a Claude Code terminal
//! (its own process is the one the registry names), and no Agent runs.

#[path = "support/client.rs"]
mod client;

use client::ask;
use meerkat_host::application::Principal;
use meerkat_host::host::{ChangeSink, ClientConnection};
use meerkat_protocol::view::{
    ClientOperation, ClientProfile, ClientReplyPayload, Provider, ResourceChanges, ResourceKey,
    SessionAddress, SessionResource, SubscriptionOperation,
};
use serde_json::json;
use std::io::Write as _;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// The session the terminal runs.
const ID: &str = "0b5e7a1c-0000-4000-8000-00000000c0de";

/// Receives the connection's change sets.
struct Sink(mpsc::Sender<ResourceChanges>);

impl ChangeSink for Sink {
    fn deliver(&self, changes: ResourceChanges) {
        let _ = self.0.send(changes);
    }
}

/// Claude Code's row of message `n`, alternately the user's and the Agent's, after `n - 1`.
fn row(n: usize, text: &str) -> String {
    let parent = match n {
        0 => serde_json::Value::Null,
        n => format!("m{}", n - 1).into(),
    };
    let row = if n.is_multiple_of(2) {
        json!({"type":"user","uuid":format!("m{n}"),"parentUuid":parent,"sessionId":ID,
            "message":{"content":text}})
    } else {
        json!({"type":"assistant","uuid":format!("m{n}"),"parentUuid":parent,"sessionId":ID,
            "message":{"content":[{"type":"text","text":text}]}})
    };
    format!("{row}\n")
}

/// The file Claude Code keeps session [`ID`] of a terminal in `cwd` in, under `agents`.
fn transcript(agents: &Path, cwd: &Path) -> std::path::PathBuf {
    let project: String = cwd
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    agents
        .join("projects")
        .join(project)
        .join(format!("{ID}.jsonl"))
}

fn append(path: &Path, text: &str) {
    let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

fn wait_until(mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Whether the Host's session list shows `session` running a turn.
fn running(client: &ClientConnection, session: &SessionAddress) -> bool {
    let read = ClientOperation::ReadSnapshot {
        source_filter: Default::default(),
        cursor: None,
        limit: 200,
    };
    match ask(client, "snapshot", read).payload {
        ClientReplyPayload::Snapshot(snapshot) => snapshot
            .sessions
            .iter()
            .any(|summary| summary.address == *session && summary.state.running),
        other => panic!("not a snapshot: {other:?}"),
    }
}

fn texts(client: &ClientConnection, session: &SessionAddress) -> Vec<String> {
    let read = ClientOperation::ReadConversation {
        session: session.clone(),
        before: None,
        limit: 50,
    };
    match ask(client, "page", read).payload {
        ClientReplyPayload::Conversation(detail) => detail
            .transcript
            .messages
            .iter()
            .map(|message| message.text.clone())
            .collect(),
        other => panic!("not a conversation: {other:?}"),
    }
}

#[test]
fn a_message_another_process_appends_is_told_to_its_subscriber_and_read() {
    let dir = tempfile::tempdir().unwrap();
    let agents = dir.path().join("agents");
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let file = transcript(&agents, &project);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, row(0, "first") + &row(1, "reply")).unwrap();
    // The terminal's registry entry, named by a live process: this one.
    let pid = std::process::id();
    std::fs::create_dir_all(agents.join("sessions")).unwrap();
    let entry = json!({"pid": pid, "sessionId": ID, "cwd": project, "status": "busy",
        "entrypoint": "cli"});
    std::fs::write(
        agents.join(format!("sessions/{pid}.json")),
        entry.to_string(),
    )
    .unwrap();

    let host = client::host(dir.path());
    let (sender, changes) = mpsc::channel();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let handle = host.handle();
    let open = handle.open(
        Principal::LocalUser,
        ClientProfile::Desktop,
        Box::new(Sink(sender)),
    );
    let (client, _) = runtime.block_on(open).expect("connected");
    let session = SessionAddress::new(Provider::Claude, ID).unwrap();
    wait_until(|| running(&client, &session));
    assert_eq!(texts(&client, &session), ["first", "reply"]);

    let page = ResourceKey::Session {
        session: session.clone(),
        resource: SessionResource::Conversation,
    };
    let subscribe = ClientOperation::Subscriptions(SubscriptionOperation::Subscribe {
        source_filter: Default::default(),
        subscription_id: "page".into(),
        resources: vec![page.clone()],
        after: None,
    });
    let reply = ask(&client, "subscribe", subscribe);
    assert!(
        matches!(reply.payload, ClientReplyPayload::Subscription(_)),
        "{reply:?}"
    );
    // The terminal writes on. Its file is watched once the Host's batch is done, maybe just
    // after the reply: it writes until told.
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut n = 2;
    let told = loop {
        append(&file, &row(n, &format!("message {n}")));
        match changes.recv_timeout(Duration::from_secs(1)) {
            Ok(told) => break told,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                assert!(Instant::now() < deadline, "no change was told");
                n += 1;
            }
            Err(error) => panic!("{error}"),
        }
    };
    assert_eq!(told.subscription_id, "page");
    let keys: Vec<_> = told.changes.iter().map(|change| &change.key).collect();
    assert_eq!(keys, [&page]);
    let shown = texts(&client, &session);
    assert_eq!(shown.len(), n + 1, "{shown:?}");
    assert_eq!(shown.last(), Some(&format!("message {n}")));
}
