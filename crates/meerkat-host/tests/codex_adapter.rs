use codex_app_server::{ApprovalToken, Event, ExitSummary, RequestId, SdkError};
use meerkat_host::{
    adapters::codex::CodexEventMapper,
    domain::{AttemptContext, ProviderEvent},
};
use serde_json::json;
fn context() -> AttemptContext {
    AttemptContext {
        session_id: "session-1".into(),
        attempt: 3,
    }
}
#[test]
fn terminal_turn_preserves_failed_status_and_exit_is_separate() {
    let mut mapper = CodexEventMapper::new(context());
    let payload = json!({"method":"turn/completed","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"failed"}}});
    let ProviderEvent::TurnResult {
        context: c,
        provider,
        payload: p,
    } = mapper.map(Event::Message(payload.clone()))
    else {
        panic!()
    };
    assert_eq!(c, context());
    assert_eq!(provider, "codex");
    assert_eq!(p, payload);
    assert!(matches!(
        mapper.map(Event::Closed(ExitSummary {
            code: Some(0),
            forced: false
        })),
        ProviderEvent::ProcessExited { .. }
    ));
}
#[test]
fn approval_is_scoped_and_revoked() {
    let mut mapper = CodexEventMapper::new(context());
    let token = ApprovalToken {
        request_id: RequestId::Number(42),
        generation: 8,
        sequence: 2,
    };
    let ProviderEvent::ApprovalRequested { id, .. } = mapper.map(Event::Approval {
        token: token.clone(),
        method: "item/fileChange/requestApproval".into(),
        request: json!({"itemId":"i"}),
    }) else {
        panic!()
    };
    let mut wrong = context();
    wrong.attempt += 1;
    assert_eq!(
        mapper.approval_token(&wrong, &id),
        Err(SdkError::StaleApproval)
    );
    assert_eq!(mapper.approval_token(&context(), &id).unwrap(), token);
    assert!(
        matches!(mapper.map(Event::ApprovalCancelled{token}),ProviderEvent::ApprovalCancelled{id:actual,..} if actual==id)
    );
    assert_eq!(
        mapper.approval_token(&context(), &id),
        Err(SdkError::StaleApproval)
    );
}
#[test]
fn providers_allocate_distinct_host_approval_ids() {
    let ProviderEvent::ApprovalRequested { id: codex, .. } =
        CodexEventMapper::new(context()).map(Event::Approval {
            token: ApprovalToken {
                request_id: RequestId::Number(1),
                generation: 1,
                sequence: 1,
            },
            method: "item/fileChange/requestApproval".into(),
            request: json!({}),
        })
    else {
        panic!()
    };
    let ProviderEvent::ApprovalRequested { id: claude, .. } =
        meerkat_host::adapters::claude::ClaudeEventMapper::new(context()).map(
            claude_code_sdk::Event::Approval {
                token: claude_code_sdk::ApprovalToken {
                    request_id: "1".into(),
                    generation: 1,
                },
                request: json!({}),
            },
        )
    else {
        panic!()
    };
    assert_ne!(codex, claude);
}
#[allow(dead_code)]
async fn commands_are_independent_of_events(
    mut adapter: meerkat_host::adapters::codex::CodexAdapter,
) {
    let commands = adapter.commands();
    let _ = tokio::join!(commands.interrupt(), adapter.next_event());
    // Codex names no steered input: nothing comes back.
    let (_steered, _event): (Result<(), SdkError>, _) =
        tokio::join!(commands.steer_text("x".into()), adapter.next_event());
    let _: Result<(), SdkError> = commands.steer_content(Vec::new()).await;
    let _: Result<(), SdkError> = adapter.steer_text("x".into()).await;
    let _: Result<(), SdkError> = adapter.steer_content(Vec::new()).await;
}

/// What the `log` macros of the Host and its Agent SDKs wrote while this test binary ran,
/// once the first call set the logger that keeps it (other crates' records are dropped
/// unread).
#[cfg(all(unix, feature = "test-support"))]
fn logged() -> Vec<String> {
    use std::sync::Mutex;
    struct Kept(Mutex<Vec<String>>);
    impl log::Log for Kept {
        fn enabled(&self, metadata: &log::Metadata) -> bool {
            ["meerkat", "claude_code_sdk", "codex_app_server"]
                .iter()
                .any(|own| metadata.target().starts_with(own))
        }
        fn log(&self, record: &log::Record) {
            if !self.enabled(record.metadata()) {
                return;
            }
            let line = format!("{} {}", record.target(), record.args());
            self.0.lock().unwrap_or_else(|e| e.into_inner()).push(line);
        }
        fn flush(&self) {}
    }
    static KEPT: Kept = Kept(Mutex::new(Vec::new()));
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| {
        log::set_logger(&KEPT).expect("no other logger in this test binary");
        log::set_max_level(log::LevelFilter::Trace);
    });
    KEPT.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// A `Command::Answer` reaches Codex as the result its `item/tool/requestUserInput` takes:
/// each question's answers by its id. The answer to a secret question is written there
/// and nowhere in the logs.
#[cfg(all(unix, feature = "test-support"))]
#[test]
fn an_answer_reaches_codex_by_question_id() {
    use meerkat_host::agent_chat::{Chat, Prompt};
    use meerkat_host::runtime::{Provider, RuntimePaths};
    use std::{os::unix::fs::PermissionsExt, time::Duration};
    const SECRET: &str = "Blue-secret-4242";
    logged();
    let dir = tempfile::tempdir().unwrap();
    let cli = dir.path().join("codex");
    // The app-server stand-in, launched as the Host launches it: no settings of its own.
    let peer = include_str!("../../codex-app-server/tests/peer.py")
        .replacen(
            "import json, sys, os, subprocess, signal, time",
            "import json, sys, os, subprocess, signal, time\nif '--version' in sys.argv: print('codex-cli 1.0'); sys.exit(0)",
            1,
        )
        .replacen(
            "assert v['params']['approvalPolicy']=='on-request'",
            "assert 'approvalPolicy' not in v['params']",
            1,
        )
        .replacen(
            "assert v['params']['sandbox']=='read-only'",
            "assert 'sandbox' not in v['params']",
            1,
        )
        .replacen("isSecret=False", "isSecret=True", 1);
    std::fs::write(&cli, peer).unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(dir.path().join("mode"), "ask").unwrap();
    let mut paths = RuntimePaths::default();
    paths.set(Provider::Codex, Some(cli));
    let mut chat = Chat::default();
    let conv = chat.new_session(Provider::Codex, dir.path().to_string_lossy().into_owned());
    chat.hold(Some(conv));
    let prompt = Prompt {
        text: "ask me".into(),
        images: Vec::new(),
    };
    chat.send(
        conv,
        prompt,
        paths,
        RuntimePaths::default(),
        dir.path().into(),
    );
    let job = chat.take_jobs().remove(0);
    let (tx, rx) = std::sync::mpsc::channel();
    let _worker = job.spawn(move |update| {
        let _ = tx.send(update);
    });
    while chat.sessions[0].approvals.is_empty() {
        chat.update(rx.recv_timeout(Duration::from_secs(10)).expect("question"));
    }
    let id = chat.sessions[0].approvals[0].0.clone();
    let answers = vec![("preferred_color".to_owned(), vec![SECRET.to_owned()])];
    assert!(chat.get_mut(conv).unwrap().answer_question(id, answers));
    while chat.sessions[0].busy {
        chat.update(rx.recv_timeout(Duration::from_secs(10)).expect("turn end"));
    }
    assert!(
        chat.sessions[0].error.is_none(),
        "{:?}",
        chat.sessions[0].error
    );
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("answer")).unwrap()).unwrap();
    assert_eq!(
        written,
        json!({"id":0,"result":{"answers":{"preferred_color":{"answers":[SECRET]}}}})
    );
    let logs = logged();
    assert!(!logs.iter().any(|line| line.contains(SECRET)), "{logs:?}");
}
