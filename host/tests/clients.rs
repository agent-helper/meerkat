//! Two desktop clients of one `meerkat-host serve`. What one connection looks at, the
//! language it asks for and its leaving are its own: the other keeps following the same
//! execution, sees its approval requests and answers them; the Host goes on in the same
//! run and process; a client that connects again reads the same execution.
//!
//! Each Agent is an isolated protocol peer selected through the Host's runtime settings.

#![cfg(unix)]

mod support;

use meerkat_client::{Client, ClientError, ClientOptions, Endpoint, EventStream};
use meerkat_protocol::view::{
    ClientLocale, ClientOperation, ClientReplyPayload, ConversationDetail, MessageRole,
    ProjectOperation, Provider, ResourceKey, SessionAddress, SessionLocation, SessionOperation,
    SessionResource, SubmitMode, SubmittedPrompt,
};
use std::time::Duration;
use support::{Sandbox, WAIT, fake_codex};

/// The Host's 15 s budget plus the process's own start and exit.
const STOP_WITHIN: Duration = Duration::from_secs(20);

async fn connect(sandbox: &Sandbox) -> Client {
    Client::connect(Endpoint::Local(sandbox.paths()), ClientOptions::default())
        .await
        .unwrap()
}

fn conversation_key(session: &SessionAddress) -> ResourceKey {
    ResourceKey::Session {
        session: session.clone(),
        resource: SessionResource::Conversation,
    }
}

fn read_conversation(session: &SessionAddress) -> ClientOperation {
    ClientOperation::ReadConversation {
        session: session.clone(),
        before: None,
        limit: 50,
    }
}

/// What `client` holds of `key` once a re-read it is told of satisfies `done`: it waits on
/// the client's change events, never re-reading by itself.
async fn followed(
    client: &Client,
    events: &mut EventStream,
    key: &ResourceKey,
    what: &str,
    done: impl Fn(&ConversationDetail) -> bool,
) -> ConversationDetail {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        // Read on this connection, not kept from an earlier one.
        if let Some(cached) = client.cached(key)
            && !cached.stale
            && let ClientReplyPayload::Conversation(detail) = cached.payload.as_ref()
            && done(detail)
        {
            return (**detail).clone();
        }
        match tokio::time::timeout_at(deadline, events.recv()).await {
            Ok(Some(_)) => {}
            Ok(None) => panic!("{what}: the client's events ended"),
            Err(_) => panic!("timed out waiting for {what}: {:?}", client.cached(key)),
        }
    }
}

fn replies(detail: &ConversationDetail) -> Vec<&str> {
    detail
        .transcript
        .messages
        .iter()
        .filter(|message| message.role == MessageRole::Assistant)
        .map(|message| message.text.as_str())
        .collect()
}

fn accepted<T>(result: &Result<T, ClientError>) -> bool {
    match result {
        Ok(_) => true,
        Err(error) => panic!("{error}"),
    }
}

/// Whether `session` runs a turn, as the session list read over `client` says.
async fn running(client: &Client, session: &SessionAddress) -> bool {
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
            .any(|summary| summary.address == *session && summary.state.running),
        other => panic!("not a snapshot: {other:?}"),
    }
}

#[test]
fn one_clients_view_language_and_leaving_leave_the_others_execution_alone() {
    shared_execution(Provider::Codex);
}

#[test]
fn antigravity_acp_session_and_approvals_work_across_clients() {
    shared_execution(Provider::Antigravity);
}

fn shared_execution(provider: Provider) {
    use std::os::unix::fs::PermissionsExt;
    let sandbox = Sandbox::new();
    // Outside the temp folders, where the Host takes no project.
    let project = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    std::fs::write(project.path().join("mode"), "approval").unwrap();
    let (name, executable) = match provider {
        Provider::Codex => ("codex", fake_codex(&sandbox.root)),
        Provider::Antigravity => {
            let path = sandbox.root.join("agy");
            std::fs::write(&path, include_bytes!("support/agy.py")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            ("antigravity", path)
        }
        _ => unreachable!(),
    };
    let mut config: serde_json::Value = serde_json::from_str(support::HOST_JSON).unwrap();
    config["runtime_paths"][name] = serde_json::json!(executable);
    serde_json::from_value::<meerkat_host::HostSettings>(config)
        .unwrap()
        .save(&sandbox.config)
        .unwrap();
    let mut served = sandbox.serve();
    let pid = served.pid();
    let rt = support::runtime();
    rt.block_on(async {
        let a = connect(&sandbox).await;
        let b = connect(&sandbox).await;
        let epoch = a.welcome().unwrap().identity.epoch;
        assert_eq!(b.welcome().unwrap().identity.epoch, epoch);

        // A lists the project and starts a session there; its first turn asks to approve.
        let revision = match a
            .request(ClientOperation::Projects(ProjectOperation::Read {
                cursor: None,
                limit: 10,
            }))
            .await
            .unwrap()
            .payload
        {
            ClientReplyPayload::Projects(page) => page.revision,
            other => panic!("not a project page: {other:?}"),
        };
        let path = project.path().canonicalize().unwrap();
        let path = path.to_str().unwrap().to_owned();
        a.request(ClientOperation::Projects(ProjectOperation::Add {
            path: path.clone(),
            name: None,
            expected_revision: revision,
        }))
        .await
        .unwrap();
        let created = a
            .request(ClientOperation::Sessions(SessionOperation::Create {
                provider,
                location: SessionLocation::Project(path),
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
            .await
            .unwrap();
        let session = match created.payload {
            ClientReplyPayload::SessionOpened(opened) => opened.session,
            other => panic!("not opened: {other:?}"),
        };
        a.request(ClientOperation::SetClientPresence {
            list_open: true,
            notifications_open: false,
        })
        .await
        .unwrap();
        a.request(ClientOperation::SetClientView(Some(session.clone())))
            .await
            .unwrap();

        // B follows the session as the desktop does: one watch, told of every change.
        let key = conversation_key(&session);
        let mut events = b.take_events().unwrap();
        b.watch(vec![(key.clone(), read_conversation(&session))])
            .await
            .unwrap();
        b.request(ClientOperation::SetClientPresence {
            list_open: true,
            notifications_open: false,
        })
        .await
        .unwrap();
        b.request(ClientOperation::SetClientView(Some(session.clone())))
            .await
            .unwrap();
        followed(&b, &mut events, &key, "the first approval", |detail| {
            !detail.pending.is_empty()
        })
        .await;

        // A looks elsewhere (a session of its history), changes its language, then leaves.
        let elsewhere = SessionAddress::new(Provider::Claude, "history-elsewhere").unwrap();
        a.request(ClientOperation::SetClientView(Some(elsewhere)))
            .await
            .unwrap();
        a.request(ClientOperation::SetClientLocale(ClientLocale::Chinese))
            .await
            .unwrap();
        a.close();
        drop(a);

        // B still has the same request to answer, and its answer moves the turn on.
        let waiting = followed(
            &b,
            &mut events,
            &key,
            "the approval after A left",
            |detail| !detail.pending.is_empty(),
        )
        .await;
        let respond =
            |pending: &meerkat_protocol::view::PendingRequest| ClientOperation::RespondChoice {
                session: session.clone(),
                pending_id: pending.id.clone(),
                choice_id: pending
                    .choices
                    .iter()
                    .find(|c| c.kind == meerkat_protocol::view::ApprovalChoiceKind::AllowOnce)
                    .unwrap()
                    .id
                    .clone(),
                review_token: None,
                feedback: None,
            };
        assert!(accepted(&b.request(respond(&waiting.pending[0])).await));
        followed(&b, &mut events, &key, "the first reply", |detail| {
            detail.pending.is_empty() && replies(detail) == ["approved 1"]
        })
        .await;
        // A new request of the same execution reaches B too, and B answers it.
        b.request(ClientOperation::SubmitInput {
            session: session.clone(),
            text: "second".into(),
            attachments: Vec::new(),
            mode: SubmitMode::Send,
        })
        .await
        .unwrap();
        let waiting = followed(&b, &mut events, &key, "the second approval", |detail| {
            !detail.pending.is_empty()
        })
        .await;
        assert!(accepted(&b.request(respond(&waiting.pending[0])).await));
        followed(&b, &mut events, &key, "the second reply", |detail| {
            detail.pending.is_empty() && replies(detail) == ["approved 1", "approved 2"]
        })
        .await;

        // Another client finds the same Host run, in the same process, and the same
        // execution; so does A once it connects again.
        let outside = connect(&sandbox).await;
        assert_eq!(outside.welcome().unwrap().identity.epoch, epoch);
        drop(outside);
        let again = connect(&sandbox).await;
        assert_eq!(again.welcome().unwrap().identity.epoch, epoch);
        let read = again.request(read_conversation(&session)).await.unwrap();
        let ClientReplyPayload::Conversation(detail) = read.payload else {
            panic!("not a conversation: {:?}", read.payload);
        };
        assert_eq!(detail.session, session);
        assert_eq!(replies(&detail), ["approved 1", "approved 2"]);
        let inputs: Vec<&str> = detail
            .transcript
            .messages
            .iter()
            .filter(|message| message.role == MessageRole::User)
            .map(|message| message.text.as_str())
            .collect();
        assert_eq!(inputs, ["first", "second"]);
        assert!(!running(&again, &session).await);
        // B was never cut off on the way.
        assert_eq!(b.state(), meerkat_client::ConnectionState::Connected);
        assert_eq!(b.welcome().unwrap().identity.epoch, epoch);
    });
    assert!(served.running(), "the Host process still runs");
    assert_eq!(served.pid(), pid);
    let deadline = std::time::Instant::now() + STOP_WITHIN;
    served.signal(libc::SIGTERM);
    let (status, stderr) = served.wait(STOP_WITHIN);
    assert_eq!(status.code(), Some(0), "{stderr}");
    // Linux may schedule a probe or ACP peer to finish handling EOF after
    // waitpid returns for the Host. Keep both within the same shutdown budget.
    loop {
        let remaining = support::processes_in(&sandbox.root);
        if remaining.is_empty() {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "fake Agent still running after Host shutdown: {remaining:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    if provider == Provider::Antigravity {
        let restarted = sandbox.serve();
        rt.block_on(async {
            let client = connect(&sandbox).await;
            let saved = SessionAddress::new(provider, "test-acp-session").unwrap();
            let mut events = client.take_events().unwrap();
            let key = conversation_key(&saved);
            client
                .watch(vec![(key.clone(), read_conversation(&saved))])
                .await
                .unwrap();
            followed(
                &client,
                &mut events,
                &key,
                "persisted ACP history",
                |detail| replies(detail) == ["approved 1", "approved 2"],
            )
            .await;
            let reply = client
                .request(ClientOperation::Sessions(SessionOperation::Resume {
                    session: saved,
                    input: Some(SubmittedPrompt {
                        text: "third".into(),
                        attachments: Vec::new(),
                    }),
                }))
                .await
                .unwrap();
            let ClientReplyPayload::SessionOpened(opened) = reply.payload else {
                panic!("resume failed: {:?}", reply.payload);
            };
            let key = conversation_key(&opened.session);
            client
                .watch(vec![(key.clone(), read_conversation(&opened.session))])
                .await
                .unwrap();
            followed(&client, &mut events, &key, "resumed ACP reply", |detail| {
                replies(detail) == ["approved 1", "approved 2", "resumed"]
            })
            .await;
        });
        restarted.signal(libc::SIGTERM);
        let (status, stderr) = restarted.wait(STOP_WITHIN);
        assert_eq!(status.code(), Some(0), "{stderr}");
    }
}
