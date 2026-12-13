//! Every client operation through the Host's one dispatcher: answered under its own request
//! ID, owner-only management refused to controllers, management served with remote control
//! off, and a committed maintenance lease shutting the Host down.

#[path = "support/client.rs"]
mod client;

use client::{ask, controller, failure, host, owner};
use meerkat_protocol::view::*;

fn session() -> SessionAddress {
    SessionAddress::new(Provider::Claude, "missing").unwrap()
}

fn prompt() -> SubmittedPrompt {
    SubmittedPrompt {
        text: "hello".into(),
        attachments: Vec::new(),
    }
}

/// One of each operation the coverage matrix maps to the standard protocol.
fn every_operation() -> Vec<(&'static str, ClientOperation)> {
    use ClientOperation as O;
    vec![
        ("read-settings", O::ReadSettings),
        (
            "update-settings",
            O::UpdateSettings {
                expected_revision: 0,
                patch: HostSettingsPatch {
                    hide_claude_imports: Some(true),
                    ..Default::default()
                },
            },
        ),
        (
            "attachment-capabilities",
            O::Attachments(AttachmentOperation::ReadCapabilities),
        ),
        (
            "attachment-delete",
            O::Attachments(AttachmentOperation::Delete {
                attachment_id: "missing".into(),
            }),
        ),
        ("remote-status", O::Remote(RemoteOperation::ReadStatus)),
        (
            "remote-devices",
            O::Remote(RemoteOperation::ReadDevices {
                cursor: None,
                limit: 10,
            }),
        ),
        (
            "remote-revoke",
            O::Remote(RemoteOperation::RevokeDevice {
                device_id: "missing".into(),
                expected_revision: 0,
            }),
        ),
        (
            "remote-rename",
            O::Remote(RemoteOperation::RenameDevice {
                device_id: "missing".into(),
                expected_revision: 0,
                display_name: None,
            }),
        ),
        (
            "remote-role",
            O::Remote(RemoteOperation::SetDeviceRole {
                device_id: "missing".into(),
                expected_revision: 0,
                role: DeviceRole::Owner,
            }),
        ),
        (
            "remote-pair",
            O::Remote(RemoteOperation::StartPairing {
                role: Some(DeviceRole::Controller),
            }),
        ),
        (
            "remote-read-pairing",
            O::Remote(RemoteOperation::ReadPairing {
                pairing_id: "missing".into(),
            }),
        ),
        (
            "remote-cancel-pairing",
            O::Remote(RemoteOperation::CancelPairing {
                pairing_id: "missing".into(),
                expected_revision: 0,
            }),
        ),
        (
            "subscribe",
            O::Subscriptions(SubscriptionOperation::Subscribe {
                source_filter: Default::default(),
                subscription_id: "s".into(),
                resources: vec![ResourceKey::Global(GlobalResource::Root)],
                after: None,
            }),
        ),
        (
            "unsubscribe",
            O::Subscriptions(SubscriptionOperation::Unsubscribe {
                subscription_id: "s".into(),
            }),
        ),
        (
            "defer-fork",
            O::Observe(ObservationOperation::DeferFork {
                session: session(),
                through: None,
            }),
        ),
        (
            "read-deferred-fork",
            O::Observe(ObservationOperation::ReadDeferredFork {
                intent_id: "missing".into(),
            }),
        ),
        (
            "cancel-deferred-fork",
            O::Observe(ObservationOperation::CancelDeferredFork {
                intent_id: "missing".into(),
                expected_revision: 0,
            }),
        ),
        (
            "commit-deferred-fork",
            O::Observe(ObservationOperation::CommitDeferredFork {
                intent_id: "missing".into(),
                expected_revision: 0,
                input: prompt(),
            }),
        ),
        (
            "history-status",
            O::Observe(ObservationOperation::ReadHistoryStatus),
        ),
        (
            "history-refresh",
            O::Observe(ObservationOperation::RefreshHistory),
        ),
        (
            "history-job",
            O::Observe(ObservationOperation::ReadHistoryJob {
                job_id: "missing".into(),
            }),
        ),
        (
            "attention",
            O::Observe(ObservationOperation::ReadAttention {
                source_filter: Default::default(),
                cursor: None,
                limit: 10,
                include_handled: false,
            }),
        ),
        (
            "attention-ack",
            O::Observe(ObservationOperation::AcknowledgeAttention {
                source_filter: Default::default(),
                expected_revision: 0,
                ids: vec!["1".into()],
            }),
        ),
        (
            "create",
            O::Sessions(SessionOperation::Create {
                provider: Provider::Claude,
                location: SessionLocation::Directory("/nonexistent".into()),
                source: None,
                input: prompt(),
                permission: None,
                model: None,
                effort: None,
                worktree: false,
            }),
        ),
        (
            "resume",
            O::Sessions(SessionOperation::Resume {
                session: session(),
                input: None,
            }),
        ),
        ("join", O::Sessions(SessionOperation::Join(session()))),
        (
            "fork",
            O::Sessions(SessionOperation::Fork {
                session: session(),
                through: None,
                input: prompt(),
            }),
        ),
        (
            "set-marks",
            O::Sessions(SessionOperation::SetMarks {
                session: session(),
                expected_revision: 0,
                archived: Some(true),
                unread: None,
            }),
        ),
        (
            "read-marks",
            O::Sessions(SessionOperation::ReadMarks(session())),
        ),
        (
            "read-input",
            O::Sessions(SessionOperation::ReadInput {
                session: None,
                input_id: "missing".into(),
            }),
        ),
        (
            "file-preview",
            O::ReadFilePreview {
                session: session(),
                target: "README.md".into(),
            },
        ),
        ("runtimes", O::Runtimes(RuntimeOperation::Read)),
        ("runtimes-detect", O::Runtimes(RuntimeOperation::Detect)),
        (
            "runtimes-job",
            O::Runtimes(RuntimeOperation::ReadJob {
                job_id: "missing".into(),
            }),
        ),
        ("integrations", O::Integrations(IntegrationOperation::Read)),
        (
            "integrations-change",
            O::Integrations(IntegrationOperation::Change {
                provider: Provider::Claude,
                expected_revision: 0,
                action: IntegrationAction::Install,
            }),
        ),
        (
            "integrations-job",
            O::Integrations(IntegrationOperation::ReadJob {
                job_id: "missing".into(),
            }),
        ),
        ("locale", O::SetClientLocale(ClientLocale::Chinese)),
        (
            "presence",
            O::SetClientPresence {
                list_open: true,
                notifications_open: false,
            },
        ),
        (
            "worktrees",
            O::Worktrees(WorktreeOperation::Read {
                cursor: None,
                limit: 10,
            }),
        ),
        (
            "worktree-session",
            O::Worktrees(WorktreeOperation::ReadSession(session())),
        ),
        ("worktrees-check", O::Worktrees(WorktreeOperation::Check)),
        (
            "worktree-remove",
            O::Worktrees(WorktreeOperation::Remove {
                worktree_id: "missing".into(),
                expected_revision: 0,
                force: false,
            }),
        ),
        (
            "worktree-job",
            O::Worktrees(WorktreeOperation::ReadJob {
                job_id: "missing".into(),
            }),
        ),
        (
            "projects",
            O::Projects(ProjectOperation::Read {
                cursor: None,
                limit: 10,
            }),
        ),
        (
            "project-add",
            O::Projects(ProjectOperation::Add {
                path: "/nonexistent".into(),
                name: None,
                expected_revision: 0,
            }),
        ),
        (
            "project-remove",
            O::Projects(ProjectOperation::Remove {
                project_id: "/nonexistent".into(),
                expected_revision: 0,
            }),
        ),
        (
            "project-import",
            O::Projects(ProjectOperation::Import {
                sources: vec![Provider::Claude],
                expected_revision: 0,
            }),
        ),
        (
            "project-import-job",
            O::Projects(ProjectOperation::ReadImport {
                job_id: "missing".into(),
            }),
        ),
        (
            "session-configuration",
            O::ReadSessionConfiguration(session()),
        ),
        ("models", O::ReadModelOptions(Provider::Claude)),
        (
            "permission",
            O::SetPermission {
                session: session(),
                expected_revision: 0,
                option: PermissionSelection::Default,
            },
        ),
        (
            "model",
            O::SetModel {
                session: session(),
                expected_revision: 0,
                option: "m".into(),
            },
        ),
        (
            "effort",
            O::SetEffort {
                session: session(),
                expected_revision: 0,
                option: "e".into(),
            },
        ),
        (
            "queue",
            O::ReadQueue {
                session: session(),
                cursor: None,
                limit: 10,
            },
        ),
        (
            "queue-edit",
            O::EditQueued {
                session: session(),
                queue_id: "q".into(),
                expected_revision: 0,
                text: "t".into(),
            },
        ),
        (
            "queue-cancel",
            O::CancelQueued {
                session: session(),
                queue_id: "q".into(),
                expected_revision: 0,
            },
        ),
        (
            "queue-steer",
            O::SteerQueued {
                session: session(),
                queue_id: "q".into(),
                expected_revision: 0,
            },
        ),
        (
            "queue-resume",
            O::ResumeQueue {
                session: session(),
                expected_revision: 0,
            },
        ),
        (
            "snapshot",
            O::ReadSnapshot {
                source_filter: Default::default(),
                cursor: None,
                limit: 10,
            },
        ),
        ("view", O::SetClientView(Some(session()))),
        (
            "conversation",
            O::ReadConversation {
                session: session(),
                before: None,
                limit: 10,
            },
        ),
        (
            "send",
            O::SubmitInput {
                session: session(),
                text: "t".into(),
                attachments: Vec::new(),
                mode: SubmitMode::Send,
            },
        ),
        (
            "enqueue",
            O::SubmitInput {
                session: session(),
                text: "t".into(),
                attachments: Vec::new(),
                mode: SubmitMode::Enqueue,
            },
        ),
        (
            "steer",
            O::SubmitInput {
                session: session(),
                text: "t".into(),
                attachments: Vec::new(),
                mode: SubmitMode::Steer,
            },
        ),
        ("interrupt", O::Interrupt(session())),
        (
            "tool-output",
            O::ReadToolOutput {
                session: session(),
                tool_id: "t".into(),
                cursor: None,
                max_bytes: 1024,
            },
        ),
        (
            "pending-detail",
            O::ReadPendingDetail {
                session: session(),
                pending_id: "p".into(),
                cursor: None,
                max_bytes: 1024,
            },
        ),
        (
            "image",
            O::ReadImage {
                session: session(),
                image_id: "i".into(),
            },
        ),
        (
            "answers",
            O::RespondAnswers {
                session: session(),
                pending_id: "p".into(),
                answers: vec![QuestionAnswer {
                    index: 0,
                    answers: vec!["a".into()],
                }],
            },
        ),
        (
            "choice",
            O::RespondChoice {
                session: session(),
                pending_id: "p".into(),
                choice_id: "c".into(),
                review_token: None,
                feedback: None,
            },
        ),
    ]
}

/// Requests served by a later task, answered with an explicit `unsupported_operation`
/// until then; everything else, including persisted device roles, is served now.
const DEFERRED: &[&str] = &[];

#[test]
fn every_operation_is_answered_with_its_request_id() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let client = owner(&host);
    let mut unsupported = Vec::new();
    for (id, operation) in every_operation() {
        // `ask` checks the reply carries the request's own ID, failures included.
        let reply = ask(&client, id, operation);
        // Every reply, failures included, is one a client reads off the wire.
        let wire = meerkat_protocol::v1::DesktopReply::from(reply.clone());
        assert_eq!(
            ClientReply::try_from(wire).as_ref(),
            Ok(&reply),
            "{id} answers with a reply valid on the wire"
        );
        if matches!(&reply.payload, ClientReplyPayload::Failure(f) if f.code == "unsupported_operation")
        {
            unsupported.push(id);
        }
    }
    assert_eq!(unsupported, DEFERRED, "served operations changed");
}

#[test]
fn reads_answer_with_typed_projections() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let client = owner(&host);
    let typed = |id, operation| ask(&client, id, operation).payload;
    assert!(matches!(
        typed("s", ClientOperation::ReadSettings),
        ClientReplyPayload::Settings(_)
    ));
    match typed(
        "snap",
        ClientOperation::ReadSnapshot {
            source_filter: Default::default(),
            cursor: None,
            limit: 10,
        },
    ) {
        ClientReplyPayload::Snapshot(snapshot) => {
            assert!(snapshot.settings.is_some(), "an owner sees the settings");
            assert!(snapshot.sessions.len() <= 10);
        }
        other => panic!("not a snapshot: {other:?}"),
    }
    assert!(matches!(
        typed(
            "q",
            ClientOperation::ReadQueue {
                session: session(),
                cursor: None,
                limit: 10,
            }
        ),
        ClientReplyPayload::Failure(f) if f.code == "not_found"
    ));
}

/// A Claude history session `hist` of two messages, saved for the Host's listing, its
/// folder holding `notes.md`.
fn saved_history(dir: &std::path::Path) -> SessionAddress {
    let project = dir.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("notes.md"), "# Notes\n").unwrap();
    let saved = dir.join("agents/projects/-project");
    std::fs::create_dir_all(&saved).unwrap();
    let cwd = project.to_string_lossy();
    let rows = [
        serde_json::json!({"type":"user","uuid":"u1","parentUuid":null,"sessionId":"hist","cwd":cwd,"message":{"role":"user","content":"first"}}),
        serde_json::json!({"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"hist","cwd":cwd,"message":{"role":"assistant","content":[{"type":"text","text":"one"}]}}),
    ];
    let rows: String = rows.iter().map(|row| format!("{row}\n")).collect();
    std::fs::write(saved.join("hist.jsonl"), rows).unwrap();
    SessionAddress::new(Provider::Claude, "hist").unwrap()
}

/// `session`'s row once the Host's listing has it.
fn listed_row(client: &meerkat_host::ClientConnection, session: &SessionAddress) -> SessionSummary {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let snapshot = ClientOperation::ReadSnapshot {
            source_filter: Default::default(),
            cursor: None,
            limit: 200,
        };
        if let ClientReplyPayload::Snapshot(snapshot) = ask(client, "snap", snapshot).payload
            && let Some(row) = snapshot.sessions.iter().find(|s| s.address == *session)
        {
            return row.clone();
        }
        assert!(std::time::Instant::now() < deadline, "never listed");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[test]
fn listed_history_is_read_off_the_host_thread_without_opening_it() {
    let dir = tempfile::tempdir().unwrap();
    let session = saved_history(dir.path());
    let host = host(dir.path());
    let client = owner(&host);
    let before = listed_row(&client, &session);
    let read = ClientOperation::ReadConversation {
        session: session.clone(),
        before: None,
        limit: 10,
    };
    let reply = ask(&client, "read", read);
    let ClientReplyPayload::Conversation(detail) = reply.payload else {
        panic!("not a conversation: {reply:?}");
    };
    let texts: Vec<_> = detail.transcript.messages.iter().map(|m| &m.text).collect();
    assert_eq!(texts, ["first", "one"]);
    assert_eq!(detail.identity, reply.identity);
    // Read, not opened: its row is as it was.
    assert_eq!(listed_row(&client, &session), before);
    let preview = ClientOperation::ReadFilePreview {
        session,
        target: "notes.md".into(),
    };
    match ask(&client, "preview", preview).payload {
        ClientReplyPayload::FilePreview(preview) => match preview.content {
            FilePreviewContent::Text(text) => {
                assert_eq!(text.format, PreviewTextFormat::Markdown);
                assert_eq!(text.text, "# Notes\n");
            }
            other => panic!("not text: {other:?}"),
        },
        other => panic!("not a preview: {other:?}"),
    }
}

#[test]
fn controller_is_refused_owner_operations() {
    let dir = tempfile::tempdir().unwrap();
    let host = client::host_with_controller(dir.path());
    let phone = controller(&host, "phone-1");
    for (id, operation) in [
        ("settings", ClientOperation::ReadSettings),
        (
            "status",
            ClientOperation::Remote(RemoteOperation::ReadStatus),
        ),
        (
            "update",
            ClientOperation::UpdateSettings {
                expected_revision: 1,
                patch: HostSettingsPatch {
                    remote_enabled: Some(true),
                    ..Default::default()
                },
            },
        ),
        (
            "pair",
            ClientOperation::Remote(RemoteOperation::StartPairing {
                role: Some(DeviceRole::Controller),
            }),
        ),
    ] {
        assert_eq!(failure(&ask(&phone, id, operation).payload), "forbidden");
    }
    // Controllers still read the session projection, without the owner's settings.
    match ask(
        &phone,
        "snap",
        ClientOperation::ReadSnapshot {
            source_filter: Default::default(),
            cursor: None,
            limit: 10,
        },
    )
    .payload
    {
        ClientReplyPayload::Snapshot(snapshot) => assert_eq!(snapshot.settings, None),
        other => panic!("not a snapshot: {other:?}"),
    }
}

#[test]
fn management_is_served_with_remote_control_off() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let client = owner(&host);
    match ask(
        &client,
        "status",
        ClientOperation::Remote(RemoteOperation::ReadStatus),
    )
    .payload
    {
        ClientReplyPayload::Remote(status) => {
            assert!(!status.enabled);
            assert!(
                status
                    .peer
                    .is_none_or(|peer| peer.state == ListenerState::Off)
            );
        }
        other => panic!("not a remote status: {other:?}"),
    }
    match ask(
        &client,
        "devices",
        ClientOperation::Remote(RemoteOperation::ReadDevices {
            cursor: None,
            limit: 10,
        }),
    )
    .payload
    {
        ClientReplyPayload::Devices(page) => assert!(page.devices.is_empty()),
        other => panic!("not devices: {other:?}"),
    }
    // Pairing needs a listener; asking for it with remote control off says so.
    assert_eq!(
        failure(
            &ask(
                &client,
                "pair",
                ClientOperation::Remote(RemoteOperation::StartPairing {
                    role: Some(DeviceRole::Controller)
                })
            )
            .payload
        ),
        "peer_setup_required"
    );
}

#[test]
fn committed_maintenance_lease_shuts_the_host_down() {
    let dir = tempfile::tempdir().unwrap();
    let host = client::host_with_controller(dir.path());
    let client = owner(&host);
    let lease = client.prepare_shutdown(true).unwrap();
    assert_eq!(lease.epoch, client::epoch(&client).as_str());
    // While the lease is held a controller cannot take one, and the Host is still serving.
    let phone = controller(&host, "phone-1");
    assert_eq!(
        phone.prepare_shutdown(true),
        Err(meerkat_host::application::MaintenanceError::Forbidden)
    );
    client.commit_shutdown(&lease).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while host
        .handle()
        .connect(
            meerkat_host::application::Principal::LocalUser,
            ClientProfile::Desktop,
        )
        .is_some()
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the Host kept running"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn cancelled_lease_cannot_be_committed() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let client = owner(&host);
    let lease = client.prepare_shutdown(true).unwrap();
    client.cancel_maintenance(&lease.token).unwrap();
    assert_eq!(
        client.commit_shutdown(&lease),
        Err(meerkat_host::application::MaintenanceError::NoLease)
    );
    // Admission is back: the Host serves and grants a new lease.
    assert!(client.prepare_shutdown(true).is_ok());
}

fn auto_start(reply: ClientReply) -> bool {
    match reply.payload {
        ClientReplyPayload::AutoStart(enabled) => enabled,
        other => panic!("not an auto-start reply: {other:?}"),
    }
}

#[test]
fn owner_reads_and_sets_auto_start_through_the_service_control() {
    let dir = tempfile::tempdir().unwrap();
    let service = std::sync::Arc::new(client::FakeService::default());
    let host = client::host_with_service(dir.path(), service.clone());
    let client = owner(&host);
    let read = || {
        auto_start(ask(
            &client,
            "read",
            ClientOperation::Service(ServiceOperation::ReadAutoStart),
        ))
    };
    assert!(!read());
    let on = ask(
        &client,
        "on",
        ClientOperation::Service(ServiceOperation::SetAutoStart(true)),
    );
    assert!(auto_start(on));
    assert!(read());
    assert!(!auto_start(ask(
        &client,
        "off",
        ClientOperation::Service(ServiceOperation::SetAutoStart(false)),
    )));
    assert_eq!(
        *service.calls.lock().unwrap(),
        ["read", "set true", "read", "set false"]
    );
    // The blocking service calls never ran on the Host's own thread.
    let threads = service.threads.lock().unwrap();
    assert!(threads.iter().all(|t| *t != std::thread::current().id()));
}

#[test]
fn setting_auto_start_needs_the_epoch_and_a_failing_service_is_reported() {
    struct Broken;
    impl meerkat_host::ServiceControl for Broken {
        fn auto_start(&self) -> Result<bool, String> {
            Err("launchctl said no".into())
        }
        fn set_auto_start(&self, _: bool) -> Result<bool, String> {
            Err("launchctl said no".into())
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let host = client::host_with_service(dir.path(), std::sync::Arc::new(Broken));
    let client = owner(&host);
    let stale = client::wait(client.request(ClientRequest {
        id: "stale".into(),
        epoch: None,
        operation: ClientOperation::Service(ServiceOperation::SetAutoStart(true)),
    }));
    assert_eq!(failure(&stale.payload), "host_restarted");
    let reply = ask(
        &client,
        "set",
        ClientOperation::Service(ServiceOperation::SetAutoStart(true)),
    );
    assert_eq!(failure(&reply.payload), "service_failed");
}

#[test]
fn unsupervised_host_reports_not_supervised() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let client = owner(&host);
    for (id, operation) in [
        ("read", ServiceOperation::ReadAutoStart),
        ("set", ServiceOperation::SetAutoStart(true)),
    ] {
        let reply = ask(&client, id, ClientOperation::Service(operation));
        assert_eq!(failure(&reply.payload), "not_supervised");
    }
}
