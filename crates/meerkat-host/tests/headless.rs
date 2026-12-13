//! The Host without a desktop: a phone speaking `/v1` over real TLS pairs with a Host started
//! on its own thread, creates a session on a fake Codex runtime and reads its reply back.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use meerkat_host::host::{HostOptions, prepare};
use meerkat_host::language::Locale;
use phone::QrPayload;
use serde_json::{Value, json};

#[path = "support/client.rs"]
mod client;
#[path = "support/phone.rs"]
mod phone;
use meerkat_host::remote::control::Change;
use phone::{
    Host, Phone, Ws, catalog_reply, control, control_reply, control_request, conversation_request,
    kind, pair, pb, receipt, recv, reply_json, request, send, send_json, sessions_request,
};

/// How long the test waits for the Host and the fake runtime.
const LONG: Duration = Duration::from_secs(20);

/// A fake `codex` in `dir`: the peer the Codex adapter tests use, answering `--version` and
/// speaking the app-server protocol. It reads `mode` in its working folder.
fn fake_codex(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let mut source = include_str!("../../codex-app-server/tests/peer.py").to_owned();
    for (from, to) in [
        (
            "import json, sys, os, subprocess, signal, time",
            "import json, sys, os, subprocess, signal, time\nif '--version' in sys.argv: print('codex-cli 1.0'); sys.exit(0)",
        ),
        // Also started for the model list in the test's own folder: leaves no file there.
        ("open(\"pid\",\"w\").write(str(os.getpid()))", "pass"),
        // A turn ends only when the test says so (a `go` file in the project).
        (
            "            notice('item/agentMessage/delta',dict(threadId=thread,turnId='turn-'+str(turn),itemId='item-1',delta='hello'))",
            "            while not os.path.exists('go'): time.sleep(0.005)\n            notice('item/agentMessage/delta',dict(threadId=thread,turnId='turn-'+str(turn),itemId='item-1',delta='hello'))",
        ),
        // The Host leaves approval and sandbox to the user's Codex settings.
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

/// What a Codex rollout of a finished session says: its folder is how the Host learns of the
/// project a phone can start in.
fn seed_codex_history(root: &Path, project: &Path) {
    let file = root.join("sessions/2026/10/16/rollout-seed.jsonl");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let rows = [
        json!({"type":"session_meta","payload":{"id":"seed","cwd":project,"source":"cli"}}),
        json!({"type":"event_msg","payload":{"type":"user_message","message":"earlier"}}),
    ];
    let text: Vec<String> = rows.iter().map(Value::to_string).collect();
    std::fs::write(file, text.join("\n") + "\n").unwrap();
}

/// What the fake Codex answers every turn with.
const REPLY: &str = "hello";

/// The messages of a `conversation` snapshot.
fn messages(conversation: &pb::Snapshot) -> Vec<&pb::Message> {
    conversation
        .messages
        .iter()
        .filter_map(|item| match &item.kind {
            Some(pb::item::Kind::Message(message)) => Some(message),
            _ => None,
        })
        .collect()
}

/// The texts of the assistant's messages in a `conversation` snapshot.
fn assistant_texts(conversation: &pb::Snapshot) -> Vec<&str> {
    messages(conversation)
        .into_iter()
        .filter(|message| message.role() == pb::Role::Assistant)
        .map(|message| message.text.as_str())
        .collect()
}

/// A phone that has paired: its connection, and the `updates` it was told of meanwhile.
struct Session {
    ws: Ws,
    updates: Vec<String>,
    subscriptions: u64,
}

impl Session {
    /// Sends `message` and returns the `result` of the reply to its `id`; `updates` that come
    /// first are kept.
    async fn ask(&mut self, message: Value) -> Value {
        let id = message["id"].as_str().unwrap().to_owned();
        send_json(&mut self.ws, message).await;
        loop {
            let message = tokio::time::timeout(LONG, recv(&mut self.ws)).await;
            match message.as_ref().ok().and_then(kind) {
                Some(Host::Reply(reply)) if reply.id == id => return reply_json(reply),
                Some(Host::Updates(updates)) => self.updates.push(updates.id.clone()),
                _ => panic!("waiting for the reply to {id}: {message:?}"),
            }
        }
    }

    /// Reads the catalog's first page of sessions; `updates` that come first are kept.
    async fn sessions(&mut self) -> pb::SessionsResult {
        let read = pb::CatalogRequest {
            source_filter: None,
            kind: Some(sessions_request()),
        };
        send(
            &mut self.ws,
            &request("list", pb::request::Kind::Catalog(read)),
        )
        .await;
        loop {
            let message = tokio::time::timeout(LONG, recv(&mut self.ws)).await;
            match message.as_ref().ok().and_then(kind) {
                Some(Host::Reply(reply)) if reply.id == "list" => match catalog_reply(reply) {
                    Ok(pb::catalog_reply::Kind::Sessions(page)) => return page,
                    other => panic!("not a sessions page: {other:?}"),
                },
                Some(Host::Updates(updates)) => self.updates.push(updates.id.clone()),
                _ => panic!("waiting for the sessions page: {message:?}"),
            }
        }
    }

    /// Requires an `updates` of `subscription` (the Host must tell the phone something
    /// changed), then reads `session` each time it says so again, until it is idle with
    /// `answers` replies from the assistant; that reading.
    async fn replies(&mut self, subscription: &str, session: &str, answers: usize) -> pb::Snapshot {
        self.next_update(subscription).await;
        loop {
            let conversation = self.conversation("conversation", session).await;
            if !conversation.running && assistant_texts(&conversation).len() == answers {
                return conversation;
            }
            self.next_update(subscription).await;
        }
    }

    /// Waits for the next `updates` of subscription `id`; those of other subscriptions are
    /// passed over.
    async fn next_update(&mut self, id: &str) {
        if let Some(at) = self.updates.iter().position(|seen| seen == id) {
            self.updates.drain(..=at);
            return;
        }
        loop {
            let message = tokio::time::timeout(LONG, recv(&mut self.ws)).await;
            match message.as_ref().ok().and_then(kind) {
                Some(Host::Updates(updates)) if updates.id == id => return,
                Some(Host::Updates(_)) => {}
                _ => panic!("waiting for updates {id}: {message:?}"),
            }
        }
    }

    /// The Agent's own ID of the session `alias`, which a new session has until its Agent has
    /// one; the catalog's `updates` say when it may have.
    async fn native_id(&mut self, catalog: &str, alias: &str) -> String {
        loop {
            let conversation = self.conversation("identity", alias).await;
            let id = conversation.session.unwrap().session_id;
            if !id.starts_with("remote:") {
                return id;
            }
            self.next_update(catalog).await;
        }
    }

    /// Reads the snapshot of Codex session `session` under `id`; `updates` that come first
    /// are kept.
    async fn conversation(&mut self, id: &str, session: &str) -> pb::Snapshot {
        let read = conversation_request(pb::Provider::Codex, session);
        send(&mut self.ws, &control_request(id, read)).await;
        loop {
            let message = tokio::time::timeout(LONG, recv(&mut self.ws)).await;
            match message.as_ref().ok().and_then(kind) {
                Some(Host::Reply(reply)) if reply.id == id => match control_reply(reply) {
                    Ok(pb::control_reply::Kind::Conversation(snapshot)) => return snapshot,
                    other => panic!("not a snapshot: {other:?}"),
                },
                Some(Host::Updates(updates)) => self.updates.push(updates.id.clone()),
                _ => panic!("waiting for the snapshot: {message:?}"),
            }
        }
    }

    /// Sends `change` under `id` and returns its receipt; `updates` that come first are kept.
    async fn change(&mut self, id: &str, change: Change) -> pb::Receipt {
        send(&mut self.ws, &control(id, &change)).await;
        loop {
            let message = tokio::time::timeout(LONG, recv(&mut self.ws)).await;
            match message.as_ref().ok().and_then(kind) {
                Some(Host::Reply(reply)) if reply.id == id => return receipt(reply),
                Some(Host::Updates(updates)) => self.updates.push(updates.id.clone()),
                _ => panic!("waiting for the receipt to {id}: {message:?}"),
            }
        }
    }

    /// Reads `options` under `id`; `updates` that come first are kept.
    async fn options(&mut self, id: &str) -> pb::OptionsResult {
        send(
            &mut self.ws,
            &control_request(id, pb::control_request::Kind::Options(pb::Options {})),
        )
        .await;
        loop {
            let message = tokio::time::timeout(LONG, recv(&mut self.ws)).await;
            match message.as_ref().ok().and_then(kind) {
                Some(Host::Reply(reply)) if reply.id == id => match control_reply(reply) {
                    Ok(pb::control_reply::Kind::Options(options)) => return options,
                    other => panic!("not options: {other:?}"),
                },
                Some(Host::Updates(updates)) => self.updates.push(updates.id.clone()),
                _ => panic!("waiting for options: {message:?}"),
            }
        }
    }

    /// Subscribes to `session`'s changes under a new subscription id, which is returned. The
    /// `updates` of earlier subscriptions are of no interest after this.
    async fn watch(&mut self, session: &str) -> String {
        self.subscriptions += 1;
        let id = format!("00000000-0000-4000-8000-{:012}", self.subscriptions);
        let subscribed = self
            .ask(json!({"type":"updates_subscribe","id":id,"scope":{
                "type":"conversation","provider":"codex","session_id":session}}))
            .await;
        assert_eq!(subscribed["updates_version"], 1, "{subscribed}");
        // Every frame the Host sent before this reply has been read: what was told about
        // the session until now is not what the next step must be told.
        let _ = self.options("barrier").await;
        self.updates.clear();
        id
    }
}

#[tokio::test]
async fn phone_drives_a_session_without_desktop() {
    let dir = tempfile::tempdir().unwrap();
    // A project the phone can start in, once listed.
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let project = std::fs::canonicalize(project).unwrap();
    std::fs::write(project.join("mode"), "ok").unwrap();
    let root = dir.path().join("agents");
    seed_codex_history(&root, &project);

    let config_dir = dir.path().join("config");
    std::fs::create_dir_all(&config_dir).unwrap();
    let codex = fake_codex(dir.path());
    client::fixture_settings(codex).save(&config_dir).unwrap();
    let host = prepare(HostOptions {
        config_dir,
        user_dir: dir.path().to_owned(),
        capture_login_env: false,
        documents: None,
        temp_dirs: Vec::new(),
        locale: Locale::English,
        provider_root: Some(root),
        service_version: "0.0.0-test".into(),
        supervised: false,
        updates_integrations: true,
        service: None,
        worktree_root: dir.path().join("worktrees"),
    })
    .serve()
    .unwrap();

    // Listed, the project is one a phone can start in. Phones are let in, and a code is
    // shown. Over the protocol, off the test's runtime: the client waits with blocking reads.
    let project_id = project.to_str().unwrap().to_owned();
    let (owner, url) = {
        let handle = host.handle();
        let project_id = project_id.clone();
        tokio::task::spawn_blocking(move || {
            let owner = handle
                .connect(
                    meerkat_host::application::Principal::LocalUser,
                    meerkat_protocol::view::ClientProfile::Desktop,
                )
                .unwrap();
            client::add_project(&owner, &project_id);
            let url = client::start_pairing(&owner);
            // The pairing flow goes with the connection that started it.
            (owner, url)
        })
        .await
        .unwrap()
    };
    let qr = QrPayload::parse(&url).unwrap();
    let _owner = owner;

    // The phone pairs, which leaves it authenticated on that connection.
    let (ws, _device) = pair(&Phone::new(), &qr).await;
    let mut phone = Session {
        ws,
        updates: Vec::new(),
        subscriptions: 0,
    };

    let options = phone.options("options").await;
    let epoch = options.epoch.clone();
    assert!(!epoch.is_empty(), "an epoch");
    assert!(
        options
            .agents
            .iter()
            .any(|agent| agent.provider() == pb::Provider::Codex),
        "{options:?}"
    );

    let catalog = "00000000-0000-4000-8000-ffffffffffff";
    let subscribed = phone
        .ask(json!({"type":"updates_subscribe","id":catalog,"scope":{"type":"catalog"}}))
        .await;
    assert_eq!(subscribed["updates_version"], 1, "{subscribed}");

    // The fake Codex finishes a turn only once `go` exists in the project, so the phone is
    // subscribed to the session before anything is told about the turn's end. A fresh
    // subscription for each turn means an `updates` that arrives after `go` is about that turn.
    let go = project.join("go");

    // The phone starts a session; the Host runs the fake Codex for it.
    let created = phone
        .change(
            "create",
            Change::Create {
                place: Default::default(),
                id: "m-create".into(),
                epoch: epoch.clone(),
                project: project_id.clone(),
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
    assert_eq!(created.result(), pb::ReceiptResult::Accepted, "{created:?}");
    let alias = &created.snapshot.unwrap().session.unwrap().session_id;
    let session = phone.native_id(catalog, alias).await;
    // The phone opens the session under the ID `create` gave, which the catalog no longer
    // lists: the subscription follows the session under its own ID.
    let watch = phone.watch(alias).await;
    std::fs::write(&go, "").unwrap();
    let conversation = phone.replies(&watch, &session, 1).await;
    assert_eq!(assistant_texts(&conversation), [REPLY]);
    assert_eq!(messages(&conversation)[0].text, "first");
    send_json(
        &mut phone.ws,
        json!({"type":"updates_unsubscribe","id":watch}),
    )
    .await;

    // The same session takes another message.
    std::fs::remove_file(&go).unwrap();
    let sent = phone
        .change(
            "send",
            Change::Send {
                id: "m-send".into(),
                epoch: epoch.clone(),
                provider: "codex".into(),
                session_id: session.clone(),
                text: "second".into(),
                attachments: Vec::new(),
            },
        )
        .await;
    assert_eq!(sent.result(), pb::ReceiptResult::Accepted, "{sent:?}");
    let watch = phone.watch(&session).await;
    std::fs::write(&go, "").unwrap();
    let conversation = phone.replies(&watch, &session, 2).await;
    assert_eq!(assistant_texts(&conversation), [REPLY, REPLY]);
    assert_eq!(messages(&conversation)[2].text, "second");

    // The catalog lists it too, under the project's folder.
    let listed = phone.sessions().await;
    assert!(
        listed
            .sessions
            .iter()
            .any(|row| row.provider() == pb::Provider::Codex && row.cwd == project_id),
        "{listed:?}"
    );
}
