#![cfg(unix)]
use codex_app_server::{
    ApprovalDecision, CliOptions, Client, Event, Permission, Sandbox, SdkError,
};
use serde_json::Value;
use std::{os::unix::fs::PermissionsExt, time::Duration};

fn options(mode: &str) -> (tempfile::TempDir, CliOptions) {
    let dir = tempfile::tempdir().unwrap();
    let executable = dir.path().join("fake-codex");
    std::fs::write(&executable, include_str!("peer.py")).unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(dir.path().join("mode"), mode).unwrap();
    let mut o = CliOptions::new(
        executable,
        dir.path().to_path_buf(),
        dir.path().to_path_buf(),
    );
    o.limits.init_timeout = Duration::from_secs(2);
    o.limits.control_timeout = Duration::from_millis(300);
    o.limits.close_grace = Duration::from_millis(50);
    (dir, o)
}
async fn next(events: &mut codex_app_server::Events) -> Event {
    tokio::time::timeout(Duration::from_secs(3), events.recv())
        .await
        .unwrap()
        .unwrap()
}
async fn completed(events: &mut codex_app_server::Events) -> Value {
    loop {
        if let Event::Message(v) = next(events).await
            && v["method"] == "turn/completed"
        {
            return v;
        }
    }
}
#[tokio::test]
async fn handshake_text_and_completion_before_ack_allow_multiple_turns() {
    let (_dir, o) = options("early");
    let (client, mut events) = Client::connect(o).await.unwrap();
    assert_eq!(client.thread_id(), "thread-1");
    for _ in 0..2 {
        client.send_text("hello 世界".into()).await.unwrap();
        assert_eq!(
            completed(&mut events).await["params"]["turn"]["status"],
            "completed"
        );
    }
    assert_eq!(client.close().await.unwrap(), client.close().await.unwrap());
}
#[tokio::test]
async fn explicit_resume_and_stream_delta() {
    let (_dir, mut o) = options("resume");
    o.resume = Some("saved-thread".into());
    let (client, mut events) = Client::connect(o).await.unwrap();
    assert_eq!(client.thread_id(), "saved-thread");
    client.send_text("hello".into()).await.unwrap();
    let mut delta = false;
    loop {
        if let Event::Message(v) = next(&mut events).await {
            if v["method"] == "item/agentMessage/delta" {
                delta = true;
            }
            if v["method"] == "turn/completed" {
                break;
            }
        }
    }
    assert!(delta);
    client.close().await.unwrap();
}
#[tokio::test]
async fn cold_resume_verifies_defaults_before_allowing_the_first_turn() {
    for mode in [
        "resume-defaults",
        "resume-legacy-defaults",
        "resume-wrong-permissions",
    ] {
        let (_dir, mut options) = options(mode);
        options.resume = Some("saved-thread".into());
        options.permission = None;
        options.resume_with_defaults = true;
        let connected = Client::connect(options).await;
        if mode == "resume-wrong-permissions" {
            assert!(matches!(connected, Err(SdkError::ResumePermissions)));
        } else {
            let (client, _events) = connected.unwrap();
            assert_eq!(client.thread_id(), "saved-thread");
            assert_eq!(
                client.thread_settings()["sandboxPolicy"]["type"],
                "readOnly"
            );
            client.send_text("first message".into()).await.unwrap();
            client.close().await.unwrap();
        }
    }
}
#[tokio::test]
async fn approvals_reject_duplicates_and_interrupt_waits_for_terminal_notification() {
    let (_dir, o) = options("approval");
    let (client, mut events) = Client::connect(o).await.unwrap();
    client.send_text("task".into()).await.unwrap();
    assert_eq!(client.send_text("busy".into()).await, Err(SdkError::Busy));
    let token = loop {
        if let Event::Approval { token, .. } = next(&mut events).await {
            break token;
        }
    };
    client
        .resolve_approval(token.clone(), ApprovalDecision::Accept)
        .await
        .unwrap();
    assert_eq!(
        client
            .resolve_approval(token, ApprovalDecision::Accept)
            .await,
        Err(SdkError::StaleApproval)
    );
    client.interrupt().await.unwrap();
    assert_eq!(
        completed(&mut events).await["params"]["turn"]["status"],
        "interrupted"
    );
    client.close().await.unwrap();
}
#[tokio::test]
async fn request_timeout_closes_uncertain_connection() {
    let (_dir, o) = options("timeout");
    let (client, mut events) = Client::connect(o).await.unwrap();
    assert_eq!(
        client.send_text("task".into()).await,
        Err(SdkError::ControlTimeout)
    );
    let mut fault = false;
    loop {
        match next(&mut events).await {
            Event::Fault(_) => fault = true,
            Event::Closed(_) => break,
            _ => {}
        }
    }
    assert!(fault);
    let _ = client.close().await;
}
#[tokio::test]
async fn receiver_drop_shuts_down_process_and_invalid_options_do_not_spawn() {
    let (_dir, o) = options("early");
    let (client, events) = Client::connect(o).await.unwrap();
    drop(events);
    tokio::time::timeout(Duration::from_secs(2), client.wait_closed())
        .await
        .unwrap()
        .unwrap();
    let (_dir, mut o) = options("early");
    o.limits.queued_events = 0;
    assert!(matches!(
        Client::connect(o).await,
        Err(SdkError::InvalidOptions)
    ));
}
#[tokio::test]
#[ignore = "requires MEERKAT_CODEX_TEST_EXE; isolated real CLI, no inference"]
async fn real_cli_handshake_opt_in() {
    let exe = std::env::var_os("MEERKAT_CODEX_TEST_EXE").expect("set MEERKAT_CODEX_TEST_EXE");
    let dir = tempfile::tempdir().unwrap();
    let o = CliOptions::new(exe.into(), dir.path().into(), dir.path().into());
    let (client, _events) = Client::connect(o).await.unwrap();
    assert!(!client.thread_id().is_empty());
    client.close().await.unwrap();
}
#[tokio::test]
async fn revoked_and_expired_approvals_cannot_be_answered() {
    for mode in ["revoke", "expire"] {
        let (_dir, mut o) = options(mode);
        o.limits.approval_timeout = Duration::from_millis(40);
        let (client, mut events) = Client::connect(o).await.unwrap();
        client.send_text("task".into()).await.unwrap();
        let token = loop {
            if let Event::Approval { token, .. } = next(&mut events).await {
                break token;
            }
        };
        loop {
            if matches!(
                next(&mut events).await,
                Event::ApprovalCancelled { .. } | Event::ApprovalExpired { .. }
            ) {
                break;
            }
        }
        assert_eq!(
            client
                .resolve_approval(token, ApprovalDecision::Accept)
                .await,
            Err(SdkError::StaleApproval)
        );
        client.close().await.unwrap();
    }
}
#[tokio::test]
async fn rejects_unknown_requests_and_preserves_future_notifications() {
    let (_dir, o) = options("unknown");
    let (client, mut events) = Client::connect(o).await.unwrap();
    client.send_text("task".into()).await.unwrap();
    let mut unsupported = false;
    let mut future = false;
    loop {
        match next(&mut events).await {
            Event::Fault(SdkError::UnsupportedControl) => unsupported = true,
            Event::Message(v) if v["method"] == "future/event" => future = true,
            Event::Message(v) if v["method"] == "turn/completed" => break,
            _ => {}
        }
    }
    assert!(unsupported && future);
    client.close().await.unwrap();
}
#[tokio::test]
async fn file_approval_allowed_decisions_and_native_id_reuse() {
    let (_dir, o) = options("reuse");
    let (client, mut events) = Client::connect(o).await.unwrap();
    client.send_text("task".into()).await.unwrap();
    let first = loop {
        if let Event::Approval { token, .. } = next(&mut events).await {
            break token;
        }
    };
    assert_eq!(
        client
            .resolve_approval(first.clone(), ApprovalDecision::Accept)
            .await,
        Err(SdkError::ControlRejected)
    );
    client
        .resolve_approval(first.clone(), ApprovalDecision::Decline)
        .await
        .unwrap();
    let second = loop {
        if let Event::Approval { token, .. } = next(&mut events).await {
            break token;
        }
    };
    assert_ne!(first, second);
    assert_eq!(
        client
            .resolve_approval(first, ApprovalDecision::Decline)
            .await,
        Err(SdkError::StaleApproval)
    );
    client
        .resolve_approval(second, ApprovalDecision::Decline)
        .await
        .unwrap();
    assert_eq!(
        completed(&mut events).await["params"]["turn"]["status"],
        "failed"
    );
    client.close().await.unwrap();
}
#[tokio::test]
async fn malformed_output_and_saturation_keep_terminal_outcome_observable() {
    for mode in ["malformed", "huge", "flood", "duplicate", "partial"] {
        let (_dir, mut o) = options(mode);
        o.limits.queued_events = 2;
        o.limits.frame_bytes = 4096;
        let (client, mut events) = Client::connect(o).await.unwrap();
        let _ = client.send_text("task".into()).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut fault = false;
        loop {
            match next(&mut events).await {
                Event::Fault(_) => fault = true,
                Event::Closed(_) => break,
                _ => {}
            }
        }
        assert!(fault, "{mode}");
        let _ = client.close().await;
    }
}
#[tokio::test]
async fn clean_eof_drains_all_buffered_notifications() {
    let (_dir, o) = options("eof");
    let (client, mut events) = Client::connect(o).await.unwrap();
    let _ = client.send_text("task".into()).await;
    let mut found = false;
    loop {
        match next(&mut events).await {
            Event::Message(v) if v["method"] == "turn/completed" => found = true,
            Event::Closed(_) => break,
            _ => {}
        }
    }
    assert!(found);
    let _ = client.close().await;
}
#[tokio::test]
async fn canceled_request_and_last_handle_drop_reap_process() {
    let (dir, o) = options("timeout");
    let (client, events) = Client::connect(o).await.unwrap();
    let copy = client.clone();
    let task = tokio::spawn(async move { copy.send_text("task".into()).await });
    tokio::time::sleep(Duration::from_millis(30)).await;
    task.abort();
    assert_eq!(client.wait_closed().await, Err(SdkError::ControlTimeout));
    drop(events);
    let pid: i32 = std::fs::read_to_string(dir.path().join("pid"))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    let (dir, o) = options("early");
    let (client, mut events) = Client::connect(o).await.unwrap();
    let pid: i32 = std::fs::read_to_string(dir.path().join("pid"))
        .unwrap()
        .parse()
        .unwrap();
    drop(client);
    loop {
        if matches!(next(&mut events).await, Event::Closed(_)) {
            break;
        }
    }
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
}

#[tokio::test]
async fn concurrent_requests_correlate_out_of_order_responses() {
    let (_dir, o) = options("out-of-order");
    let (client, mut events) = Client::connect(o).await.unwrap();
    let copy = client.clone();
    let start = tokio::spawn(async move { copy.send_text("task".into()).await });
    loop {
        if let Event::Message(v) = next(&mut events).await
            && v["method"] == "turn/started"
        {
            break;
        }
    }
    client.interrupt().await.unwrap();
    start.await.unwrap().unwrap();
    assert_eq!(
        completed(&mut events).await["params"]["turn"]["status"],
        "interrupted"
    );
    client.close().await.unwrap();
}
#[tokio::test]
async fn number_and_string_approval_ids_are_distinct() {
    let (_dir, o) = options("two-ids");
    let (client, mut events) = Client::connect(o).await.unwrap();
    client.send_text("task".into()).await.unwrap();
    let mut tokens = vec![];
    while tokens.len() < 2 {
        if let Event::Approval { token, .. } = next(&mut events).await {
            tokens.push(token);
        }
    }
    assert_ne!(tokens[0].request_id, tokens[1].request_id);
    for token in tokens {
        client
            .resolve_approval(token, ApprovalDecision::Accept)
            .await
            .unwrap();
    }
    completed(&mut events).await;
    client.close().await.unwrap();
}
#[tokio::test]
async fn rejected_turn_can_retry_and_init_failures_are_cleaned_up() {
    for mode in ["init-reject", "init-timeout", "wrong-resume"] {
        let (_dir, mut o) = options(mode);
        o.limits.init_timeout = Duration::from_millis(100);
        if mode == "wrong-resume" {
            o.resume = Some("missing".into());
        }
        assert!(Client::connect(o).await.is_err(), "{mode}");
    }
    let (_dir, o) = options("turn-reject");
    let (client, mut events) = Client::connect(o).await.unwrap();
    assert_eq!(
        client.send_text("rejected".into()).await,
        Err(SdkError::ControlRejected)
    );
    client.send_text("retry".into()).await.unwrap();
    completed(&mut events).await;
    client.close().await.unwrap();
}
#[tokio::test]
async fn owned_descendants_do_not_survive_close() {
    let (dir, o) = options("descendant");
    let (client, _events) = Client::connect(o).await.unwrap();
    let pid: i32 = std::fs::read_to_string(dir.path().join("descendant-pid"))
        .unwrap()
        .parse()
        .unwrap();
    client.close().await.unwrap();
    // The peer reaps its child in SIGTERM on forced shutdown; no inherited pipes remain.
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
}

#[tokio::test]
async fn offered_accept_cancel_is_supported_and_timeout_never_grants() {
    let (_dir, mut o) = options("accept-cancel");
    o.limits.approval_timeout = Duration::from_millis(50);
    let (client, mut events) = Client::connect(o).await.unwrap();
    client.send_text("task".into()).await.unwrap();
    let token = loop {
        if let Event::Approval { token, .. } = next(&mut events).await {
            break token;
        }
    };
    assert_eq!(
        client
            .resolve_approval(token, ApprovalDecision::Decline)
            .await,
        Err(SdkError::ControlRejected)
    );
    loop {
        if matches!(next(&mut events).await, Event::ApprovalExpired { .. }) {
            break;
        }
    }
    assert_eq!(
        completed(&mut events).await["params"]["turn"]["status"],
        "interrupted"
    );
    client.close().await.unwrap();
}

#[tokio::test]
async fn concurrent_duplicate_answers_write_exactly_one_native_response() {
    let (_dir, o) = options("approval");
    let (client, mut events) = Client::connect(o).await.unwrap();
    client.send_text("task".into()).await.unwrap();
    let token = loop {
        if let Event::Approval { token, .. } = next(&mut events).await {
            break token;
        }
    };
    let mut old_generation = token.clone();
    old_generation.generation += 1;
    assert_eq!(
        client
            .resolve_approval(old_generation, ApprovalDecision::Accept)
            .await,
        Err(SdkError::StaleApproval)
    );
    let (a, b) = tokio::join!(
        client.resolve_approval(token.clone(), ApprovalDecision::Accept),
        client.resolve_approval(token, ApprovalDecision::Accept)
    );
    assert!(matches!(
        (a, b),
        (Ok(()), Err(SdkError::StaleApproval)) | (Err(SdkError::StaleApproval), Ok(()))
    ));
    client.interrupt().await.unwrap();
    completed(&mut events).await;
    client.close().await.unwrap();
}
#[tokio::test]
async fn approval_expiry_answer_race_writes_only_one_decision() {
    let (dir, mut o) = options("expiry-race");
    o.limits.approval_timeout = Duration::from_millis(40);
    let (client, mut events) = Client::connect(o).await.unwrap();
    client.send_text("task".into()).await.unwrap();
    let token = loop {
        if let Event::Approval { token, .. } = next(&mut events).await {
            break token;
        }
    };
    tokio::time::sleep(Duration::from_millis(40)).await;
    let answer = client
        .resolve_approval(token.clone(), ApprovalDecision::Accept)
        .await;
    assert!(matches!(answer, Ok(()) | Err(SdkError::StaleApproval)));
    completed(&mut events).await;
    assert_eq!(
        client
            .resolve_approval(token, ApprovalDecision::Accept)
            .await,
        Err(SdkError::StaleApproval)
    );
    client.close().await.unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("response-count")).unwrap(),
        "1"
    );
}

#[tokio::test]
async fn fork_returns_the_new_thread_id() {
    let (_dir, mut o) = options("fork");
    o.fork = Some("saved-thread".into());
    let (client, mut events) = Client::connect(o).await.unwrap();
    assert_eq!(client.thread_id(), "forked-thread");
    client.send_text("hello".into()).await.unwrap();
    completed(&mut events).await;
    client.close().await.unwrap();
}
#[tokio::test]
async fn fork_through_a_turn_names_it() {
    let (_dir, mut o) = options("fork-at");
    o.fork = Some("saved-thread".into());
    o.last_turn = Some("turn-2".into());
    let (client, mut events) = Client::connect(o).await.unwrap();
    assert_eq!(client.thread_id(), "forked-thread");
    client.send_text("hello".into()).await.unwrap();
    completed(&mut events).await;
    client.close().await.unwrap();
}
#[tokio::test]
async fn a_last_turn_without_a_fork_is_invalid() {
    let (_dir, mut o) = options("resume");
    o.resume = Some("saved-thread".into());
    o.last_turn = Some("turn-2".into());
    assert!(matches!(
        Client::connect(o).await,
        Err(SdkError::InvalidOptions)
    ));
}
#[tokio::test]
async fn no_sandbox_follows_user_config() {
    let (_dir, mut o) = options("no-policy");
    o.permission = None;
    let (client, mut events) = Client::connect(o).await.unwrap();
    client.send_text("hello".into()).await.unwrap();
    completed(&mut events).await;
    client.close().await.unwrap();
}
#[tokio::test]
async fn permission_rides_on_turn_starts_until_one_is_accepted() {
    let (_dir, o) = options("permission");
    let (client, mut events) = Client::connect(o).await.unwrap();
    assert_eq!(client.thread_settings()["approvalPolicy"], "on-request");
    assert_eq!(
        client.thread_settings()["sandboxPolicy"]["type"],
        "readOnly"
    );
    assert_eq!(
        client.thread_settings()["activePermissionProfile"]["id"],
        ":read-only"
    );
    client.send_text("one".into()).await.unwrap();
    completed(&mut events).await;
    client
        .set_permission(Permission::new("never", "user", Sandbox::DangerFullAccess))
        .await
        .unwrap();
    // The peer refuses the first turn carrying it: the next one carries it again.
    assert_eq!(
        client.send_text("two".into()).await,
        Err(SdkError::ControlRejected)
    );
    client.send_text("three".into()).await.unwrap();
    let mut reported = false;
    loop {
        let Event::Message(v) = next(&mut events).await else {
            continue;
        };
        if v["method"] == "thread/settings/updated" {
            assert_eq!(v["params"]["threadSettings"]["approvalPolicy"], "never");
            reported = true;
        }
        if v["method"] == "turn/completed" {
            break;
        }
    }
    assert!(reported);
    // Dropped before it went: the next turn carries none.
    client
        .set_permission(Permission::new("untrusted", "user", Sandbox::ReadOnly))
        .await
        .unwrap();
    client.clear_permission().await.unwrap();
    client.send_text("four".into()).await.unwrap();
    completed(&mut events).await;
    let invalid = Permission {
        sandbox: serde_json::json!({"type":"somethingElse"}),
        ..Permission::new("never", "user", Sandbox::ReadOnly)
    };
    assert_eq!(
        client.set_permission(invalid).await,
        Err(SdkError::InvalidOptions)
    );
    client.close().await.unwrap();
}
#[tokio::test]
async fn model_rides_on_turn_starts_until_one_is_accepted() {
    let (_dir, o) = options("model");
    let (client, mut events) = Client::connect(o).await.unwrap();
    assert_eq!(client.thread_settings()["model"], "gpt-a");
    assert_eq!(client.thread_settings()["effort"], "low");
    let models = client.models().await.unwrap();
    let names: Vec<_> = models.iter().map(|m| m["model"].clone()).collect();
    assert_eq!(names, ["gpt-a", "gpt-b"], "both pages");
    client.send_text("one".into()).await.unwrap();
    completed(&mut events).await;
    client.set_model("gpt-b".into()).await.unwrap();
    client.set_effort("high".into()).await.unwrap();
    // The peer refuses the first turn asking for them: the next one asks again.
    assert_eq!(
        client.send_text("two".into()).await,
        Err(SdkError::ControlRejected)
    );
    client.send_text("three".into()).await.unwrap();
    let mut reported = false;
    loop {
        let Event::Message(v) = next(&mut events).await else {
            continue;
        };
        if v["method"] == "thread/settings/updated" {
            assert_eq!(v["params"]["threadSettings"]["model"], "gpt-b");
            assert_eq!(v["params"]["threadSettings"]["effort"], "high");
            reported = true;
        }
        if v["method"] == "turn/completed" {
            break;
        }
    }
    assert!(reported);
    // Dropped before it went: the next turn asks for none.
    client.set_model("gpt-c".into()).await.unwrap();
    client.clear_model().await.unwrap();
    client.set_effort("max".into()).await.unwrap();
    client.clear_effort().await.unwrap();
    client.send_text("four".into()).await.unwrap();
    completed(&mut events).await;
    assert_eq!(
        client.set_model(String::new()).await,
        Err(SdkError::InvalidOptions)
    );
    assert_eq!(
        client.set_effort(String::new()).await,
        Err(SdkError::InvalidOptions)
    );
    client.close().await.unwrap();
}
#[tokio::test]
async fn reads_requirements_and_config() {
    let (dir, o) = options("early");
    let (client, _events) = Client::connect(o).await.unwrap();
    assert_eq!(
        client.config_requirements().await.unwrap()["requirements"]["allowedApprovalsReviewers"],
        serde_json::json!(["user"])
    );
    assert_eq!(
        client.config(dir.path()).await.unwrap()["config"]["approval_policy"],
        "untrusted"
    );
    client.close().await.unwrap();
}
#[tokio::test]
async fn fork_and_resume_together_are_invalid() {
    let (_dir, mut o) = options("fork");
    o.fork = Some("a".into());
    o.resume = Some("b".into());
    assert!(matches!(
        Client::connect(o).await,
        Err(SdkError::InvalidOptions)
    ));
}

#[tokio::test]
async fn interrupt_during_provider_startup_is_distinct_from_unsupported() {
    let (_dir, o) = options("interrupt-starting");
    let (client, _events) = Client::connect(o).await.unwrap();
    client.send_text("hello".into()).await.unwrap();
    assert_eq!(
        client.interrupt().await.unwrap_err().to_string(),
        "provider turn is still starting"
    );
    client.close().await.unwrap();
}
async fn user_message(events: &mut codex_app_server::Events) -> Value {
    loop {
        if let Event::Message(v) = next(events).await
            && v["method"] == "item/completed"
            && v["params"]["item"]["type"] == "userMessage"
        {
            return v;
        }
    }
}
#[tokio::test]
async fn steer_reaches_the_running_turn_by_its_id() {
    let (_dir, o) = options("approval");
    let (client, mut events) = Client::connect(o).await.unwrap();
    client.send_text("task".into()).await.unwrap();
    client.steer_text("more 世界".into()).await.unwrap();
    let v = user_message(&mut events).await;
    assert_eq!(v["params"]["turnId"], "turn-1");
    assert_eq!(v["params"]["item"]["content"][0]["text"], "more 世界");
    client
        .steer_content(vec![serde_json::json!({"type":"text","text":"again"})])
        .await
        .unwrap();
    let v = user_message(&mut events).await;
    assert_eq!(v["params"]["item"]["content"][0]["text"], "again");
    client.close().await.unwrap();
}
#[tokio::test]
async fn steer_with_no_turn_running_says_not_running() {
    let (_dir, o) = options("early");
    let (client, _events) = Client::connect(o).await.unwrap();
    assert_eq!(
        client.steer_text("x".into()).await,
        Err(SdkError::NotRunning)
    );
    client.close().await.unwrap();
    let (_dir, o) = options("steer-race");
    let (client, _events) = Client::connect(o).await.unwrap();
    client.send_text("task".into()).await.unwrap();
    assert_eq!(
        client.steer_text("x".into()).await,
        Err(SdkError::NotRunning)
    );
    client.close().await.unwrap();
}
#[tokio::test]
async fn steer_refused_keeps_codex_words() {
    let (_dir, o) = options("steer-review");
    let (client, mut events) = Client::connect(o).await.unwrap();
    client.send_text("task".into()).await.unwrap();
    assert_eq!(
        client.steer_text("x".into()).await,
        Err(SdkError::Refused("cannot steer a review turn".into()))
    );
    completed(&mut events).await;
    client.send_text("next".into()).await.unwrap();
    client.close().await.unwrap();
}
#[tokio::test]
async fn steer_refused_without_words_still_says_why() {
    let (_dir, o) = options("steer-silent");
    let (client, mut events) = Client::connect(o).await.unwrap();
    client.send_text("task".into()).await.unwrap();
    assert_eq!(
        client.steer_text("x".into()).await,
        Err(SdkError::Refused(
            "Codex refused the steer (error -32603)".into()
        ))
    );
    completed(&mut events).await;
    client.close().await.unwrap();
}
#[tokio::test]
async fn steer_while_the_turn_is_starting_says_starting() {
    let (_dir, o) = options("steer-starting");
    let (client, _events) = Client::connect(o).await.unwrap();
    let copy = client.clone();
    let start = tokio::spawn(async move { copy.send_text("task".into()).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        client.steer_text("x".into()).await,
        Err(SdkError::TurnStarting)
    );
    let _ = start.await;
}

fn blue() -> ApprovalDecision {
    ApprovalDecision::Answers(
        serde_json::json!({"preferred_color": {"answers": ["Blue"]}})
            .as_object()
            .unwrap()
            .clone(),
    )
}
#[tokio::test]
async fn request_user_input_is_an_approval_answered_by_question_id() {
    let (dir, o) = options("ask");
    let (client, mut events) = Client::connect(o).await.unwrap();
    client.send_text("task".into()).await.unwrap();
    let (token, method, request) = loop {
        if let Event::Approval {
            token,
            method,
            request,
        } = next(&mut events).await
        {
            break (token, method, request);
        }
    };
    assert_eq!(method, "item/tool/requestUserInput");
    assert_eq!(request["questions"][0]["id"], "preferred_color");
    // A question takes no ordinary decision, and the refusal leaves it pending.
    for decision in [ApprovalDecision::Accept, ApprovalDecision::Decline] {
        assert_eq!(
            client.resolve_approval(token.clone(), decision).await,
            Err(SdkError::ControlRejected)
        );
    }
    client
        .resolve_approval(token.clone(), blue())
        .await
        .unwrap();
    assert_eq!(
        client.resolve_approval(token, blue()).await,
        Err(SdkError::StaleApproval)
    );
    completed(&mut events).await;
    let written: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("answer")).unwrap()).unwrap();
    assert_eq!(
        written,
        serde_json::json!({"id":0,"result":{"answers":{"preferred_color":{"answers":["Blue"]}}}})
    );
    client.close().await.unwrap();
}
#[tokio::test]
async fn answers_are_refused_for_an_approval() {
    let (_dir, o) = options("approval");
    let (client, mut events) = Client::connect(o).await.unwrap();
    client.send_text("task".into()).await.unwrap();
    let token = loop {
        if let Event::Approval { token, .. } = next(&mut events).await {
            break token;
        }
    };
    assert_eq!(
        client.resolve_approval(token.clone(), blue()).await,
        Err(SdkError::ControlRejected)
    );
    // Still pending: an ordinary decision goes through.
    client
        .resolve_approval(token, ApprovalDecision::Accept)
        .await
        .unwrap();
    client.close().await.unwrap();
}
