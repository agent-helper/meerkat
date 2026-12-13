#![cfg(feature = "test-support")]
mod support;
use claude_code_sdk::{ApprovalDecision, Client, Event, SdkError};

#[tokio::test]
async fn large_messages_roundtrip_with_default_limits() {
    let (_d, options) = support::options("two-turns");
    let (client, mut events) = Client::connect(options).await.unwrap();
    let text = "x".repeat(2 * 1024 * 1024);
    client.send_text(text.clone()).await.unwrap();
    loop {
        match next(&mut events).await {
            Event::Message(value) if value["type"] == "result" => {
                assert_eq!(value["echo"], text);
                break;
            }
            Event::Fault(error) => panic!("{error}"),
            _ => {}
        }
    }
    client.close().await.unwrap();
}
async fn next(rx: &mut tokio::sync::mpsc::Receiver<Event>) -> Event {
    tokio::time::timeout(std::time::Duration::from_secs(3), rx.recv())
        .await
        .unwrap()
        .unwrap()
}
#[tokio::test]
async fn two_turns_preserve_process_and_late_background_events() {
    let (_d, o) = support::options("two-turns");
    let (c, mut rx) = Client::connect(o).await.unwrap();
    for _ in 0..2 {
        c.send_text("你好🙂".into()).await.unwrap();
        loop {
            match next(&mut rx).await {
                Event::Message(v) if v["type"] == "result" => break,
                Event::Closed(_) | Event::Fault(_) => panic!("premature close"),
                _ => {}
            }
        }
        assert!(
            matches!(next(&mut rx).await,Event::Message(v) if v["subtype"]=="task_notification")
        );
    }
    c.close().await.unwrap();
}
#[tokio::test]
async fn approval_wait_does_not_block_interrupt_or_messages() {
    let (_d, o) = support::options("approval");
    let (c, mut rx) = Client::connect(o).await.unwrap();
    c.send_text("write".into()).await.unwrap();
    let token = loop {
        if let Event::Approval { token, .. } = next(&mut rx).await {
            break token;
        }
    };
    assert!(matches!(
        c.send_text("overlap".into()).await,
        Err(SdkError::Busy)
    ));
    assert!(matches!(next(&mut rx).await,Event::Message(v) if v["type"]=="stream_event"));
    c.interrupt().await.unwrap();
    loop {
        if let Event::ApprovalCancelled { .. } = next(&mut rx).await {
            break;
        }
    }
    assert_eq!(
        c.resolve_approval(token, ApprovalDecision::AllowOriginal)
            .await,
        Err(SdkError::StaleApproval)
    );
    c.close().await.unwrap();
}
#[tokio::test]
async fn allow_returns_original_input_and_deny_stays_deny() {
    for (mode, decision, want) in [
        ("approval", ApprovalDecision::AllowOriginal, "allow"),
        (
            "approval",
            ApprovalDecision::Deny {
                message: "no".into(),
            },
            "deny",
        ),
    ] {
        let (_d, o) = support::options(mode);
        let (c, mut rx) = Client::connect(o).await.unwrap();
        c.send_text("write".into()).await.unwrap();
        let token = loop {
            if let Event::Approval { token, .. } = next(&mut rx).await {
                break token;
            }
        };
        c.resolve_approval(token.clone(), decision).await.unwrap();
        assert!(
            c.resolve_approval(token, ApprovalDecision::AllowOriginal)
                .await
                .is_err()
        );
        loop {
            if let Event::Message(v) = next(&mut rx).await
                && v["type"] == "result"
            {
                assert_eq!(v["decision"], want);
                break;
            }
        }
        c.close().await.unwrap();
    }
}

#[tokio::test]
async fn delayed_ack_allows_concurrent_output_beyond_queue_capacity() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let (_d, mut o) = support::options("delayed-ack");
    o.limits.queued_events = 16;
    let (c, mut rx) = Client::connect(o).await.unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let observed = count.clone();
    let drain = tokio::spawn(async move {
        while let Some(event) = rx.recv().await {
            match event {
                Event::Message(v) if v["type"] == "stream_event" => {
                    observed.fetch_add(1, Ordering::Relaxed);
                }
                Event::Fault(e) => panic!("unexpected {e}"),
                _ => {}
            }
        }
    });
    tokio::time::timeout(std::time::Duration::from_secs(3), c.interrupt())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(count.load(Ordering::Relaxed), 128);
    c.close().await.unwrap();
    drain.await.unwrap();
}
#[tokio::test]
async fn oversized_decision_does_not_consume_sdk_approval() {
    let (_d, mut o) = support::options("approval");
    o.limits.frame_bytes = 1024;
    let (c, mut rx) = Client::connect(o).await.unwrap();
    c.send_text("write".into()).await.unwrap();
    let token = loop {
        if let Event::Approval { token, .. } = next(&mut rx).await {
            break token;
        }
    };
    assert_eq!(
        c.resolve_approval(
            token.clone(),
            ApprovalDecision::Deny {
                message: "x".repeat(2048)
            }
        )
        .await,
        Err(SdkError::FrameTooLarge)
    );
    c.resolve_approval(
        token,
        ApprovalDecision::Deny {
            message: "no".into(),
        },
    )
    .await
    .unwrap();
    loop {
        if let Event::Message(v) = next(&mut rx).await
            && v["type"] == "result"
        {
            assert_eq!(v["decision"], "deny");
            break;
        }
    }
    c.close().await.unwrap();
}

#[tokio::test]
async fn interrupt_ack_does_not_mark_turn_finished() {
    let (_d, o) = support::options("hold-turn");
    let (c, mut rx) = Client::connect(o).await.unwrap();
    c.send_text("hold".into()).await.unwrap();
    loop {
        if let Event::Message(v) = next(&mut rx).await
            && v["type"] == "stream_event"
        {
            break;
        }
    }
    c.interrupt().await.unwrap();
    assert_eq!(c.send_text("next".into()).await, Err(SdkError::Busy));
    c.close().await.unwrap();
}
#[tokio::test]
async fn permission_mode_switch_is_reported_and_a_refusal_keeps_the_session() {
    let (_d, o) = support::options("two-turns");
    let (c, mut rx) = Client::connect(o).await.unwrap();
    c.set_permission_mode("acceptEdits").await.unwrap();
    loop {
        match next(&mut rx).await {
            Event::Message(v) if v["subtype"] == "status" => {
                assert_eq!(v["permissionMode"], "acceptEdits");
                break;
            }
            Event::Closed(_) | Event::Fault(_) => panic!("premature close"),
            _ => {}
        }
    }
    assert_eq!(
        c.set_permission_mode("auto").await,
        Err(SdkError::ControlRejected)
    );
    assert_eq!(
        c.set_permission_mode("").await,
        Err(SdkError::InvalidOptions)
    );
    c.send_text("still here".into()).await.unwrap();
    loop {
        match next(&mut rx).await {
            Event::Message(v) if v["type"] == "result" => break,
            Event::Closed(_) | Event::Fault(_) => panic!("refusal closed the session"),
            _ => {}
        }
    }
    c.close().await.unwrap();
}
#[tokio::test]
async fn initialize_lists_models_and_a_model_switch_answers_with_the_model_run() {
    let (_d, o) = support::options("two-turns");
    let (c, _rx) = Client::connect(o).await.unwrap();
    assert_eq!(c.server_info()["models"][1]["value"], "sonnet");
    assert_eq!(
        c.set_model("sonnet").await,
        Ok(Some("claude-sonnet-1".into()))
    );
    assert_eq!(c.set_model("missing").await, Err(SdkError::ControlRejected));
    assert_eq!(c.set_model("").await, Err(SdkError::InvalidOptions));
    c.close().await.unwrap();
}
#[tokio::test]
async fn effort_is_set_and_read_back_and_an_unknown_level_changes_nothing() {
    let (_d, o) = support::options("two-turns");
    let (c, _rx) = Client::connect(o).await.unwrap();
    let effort = async || c.settings().await.unwrap()["applied"]["effort"].clone();
    assert_eq!(effort().await, "medium");
    c.set_effort(Some("high")).await.unwrap();
    assert_eq!(effort().await, "high");
    c.set_effort(Some("turbo")).await.unwrap();
    assert_eq!(effort().await, "high", "taken without effect");
    c.set_model("haiku").await.unwrap();
    assert!(effort().await.is_null());
    assert_eq!(c.set_effort(Some("")).await, Err(SdkError::InvalidOptions));
    c.close().await.unwrap();
}
#[tokio::test]
async fn usage_reads_the_plan_windows_without_scanning_transcripts() {
    let (_d, o) = support::options("two-turns");
    let (c, _rx) = Client::connect(o).await.unwrap();
    let usage = c.usage().await.unwrap();
    assert_eq!(usage["subscription_type"], "max");
    assert_eq!(usage["rate_limits_available"], true);
    assert_eq!(usage["rate_limits"]["five_hour"]["utilization"], 12);
    assert!(usage["behaviors"].is_null());
    c.close().await.unwrap();
}
/// The next event that is not a message other than a `result`.
async fn turn_event(rx: &mut tokio::sync::mpsc::Receiver<Event>) -> Event {
    loop {
        match next(rx).await {
            Event::Message(v) if v["type"] != "result" => {}
            Event::Closed(_) | Event::Fault(_) => panic!("premature close"),
            event => return event,
        }
    }
}
/// Waits until the running turn has started streaming.
async fn streaming(rx: &mut tokio::sync::mpsc::Receiver<Event>) {
    loop {
        if let Event::Message(v) = next(rx).await
            && v["type"] == "stream_event"
        {
            return;
        }
    }
}
#[tokio::test]
async fn every_written_message_carries_a_fresh_uuid() {
    let (_d, o) = support::options("two-turns");
    let (c, mut rx) = Client::connect(o).await.unwrap();
    let mut ids = Vec::new();
    for _ in 0..2 {
        c.send_text("hi".into()).await.unwrap();
        let Event::Message(result) = turn_event(&mut rx).await else {
            panic!("no result")
        };
        ids.push(result["user_message_uuids"][0].as_str().unwrap().to_owned());
    }
    assert_ne!(ids[0], ids[1]);
    for id in &ids {
        assert_eq!(id.len(), 36, "{id}");
        assert_eq!(&id[14..15], "4", "{id}");
        assert!("89ab".contains(&id[19..20]), "{id}");
    }
    c.close().await.unwrap();
}
#[tokio::test]
async fn steer_while_a_turn_runs_is_written_with_its_uuid_and_settles_in_one_result() {
    let (_d, o) = support::options("steer-absorbed");
    let (c, mut rx) = Client::connect(o).await.unwrap();
    c.send_text("first".into()).await.unwrap();
    streaming(&mut rx).await;
    let steered = c.steer_text("also this".into()).await.unwrap();
    match turn_event(&mut rx).await {
        Event::Message(v) => {
            assert_eq!(v["type"], "result");
            assert!(
                v["user_message_uuids"]
                    .as_array()
                    .unwrap()
                    .contains(&steered.clone().into())
            );
        }
        other => panic!("expected the turn's one result, got {other:?}"),
    }
    c.send_text("idle again".into()).await.unwrap();
    c.close().await.unwrap();
}
#[tokio::test]
async fn steer_left_for_the_next_turn_keeps_the_session_running() {
    let (_d, o) = support::options("steer-next-turn");
    let (c, mut rx) = Client::connect(o).await.unwrap();
    c.send_text("first".into()).await.unwrap();
    streaming(&mut rx).await;
    let steered = c
        .steer_content(vec![serde_json::json!({"type":"text","text":"next"})])
        .await
        .unwrap();
    let Event::ResultContinued(first) = turn_event(&mut rx).await else {
        panic!("the first result should continue")
    };
    assert_ne!(first["user_message_uuids"][0], steered.as_str());
    assert_eq!(c.send_text("overlap".into()).await, Err(SdkError::Busy));
    c.settings().await.unwrap(); // lets the fake finish the next turn
    match turn_event(&mut rx).await {
        Event::Message(v) => assert_eq!(v["user_message_uuids"][0], steered.as_str()),
        other => panic!("expected the second result, got {other:?}"),
    }
    c.send_text("idle again".into()).await.unwrap();
    c.close().await.unwrap();
}
#[tokio::test]
async fn interrupt_cancels_queued_input_and_reports_it_withdrawn() {
    let (_d, o) = support::options("steer-cancel");
    let (c, mut rx) = Client::connect(o).await.unwrap();
    c.send_text("first".into()).await.unwrap();
    streaming(&mut rx).await;
    let steered = c.steer_text("never mind".into()).await.unwrap();
    c.interrupt().await.unwrap();
    let mut withdrawn = Vec::new();
    // Until the first message's own cancellation, which comes last.
    loop {
        match next(&mut rx).await {
            Event::Withdrawn { uuid } => withdrawn.push(uuid),
            Event::ResultContinued(_) => panic!("nothing runs after the interrupt"),
            Event::Message(v)
                if v["type"] == "command_lifecycle"
                    && v["state"] == "cancelled"
                    && v["command_uuid"] != steered.as_str() =>
            {
                break;
            }
            Event::Closed(_) | Event::Fault(_) => panic!("premature close"),
            _ => {}
        }
    }
    assert_eq!(withdrawn, [steered]);
    c.send_text("idle again".into()).await.unwrap();
    c.close().await.unwrap();
}
#[tokio::test]
async fn a_turn_the_cli_starts_itself_is_reported_and_ends_with_its_result() {
    let (_d, o) = support::options("self-start");
    let (c, mut rx) = Client::connect(o).await.unwrap();
    c.send_text("start a background task".into()).await.unwrap();
    assert!(matches!(turn_event(&mut rx).await, Event::Message(v) if v["type"] == "result"));
    assert!(matches!(turn_event(&mut rx).await, Event::TurnStarted));
    assert_eq!(c.send_text("overlap".into()).await, Err(SdkError::Busy));
    c.settings().await.unwrap(); // lets the fake finish the turn
    let Event::Message(end) = turn_event(&mut rx).await else {
        panic!("the CLI's own turn should end with its result")
    };
    assert!(end["user_message_uuids"].is_null());
    c.send_text("idle again".into()).await.unwrap();
    c.close().await.unwrap();
}
#[tokio::test]
async fn a_stop_between_turns_withdraws_the_steered_message_and_the_session_is_idle() {
    let (_d, o) = support::options("steer-gap");
    let (c, mut rx) = Client::connect(o).await.unwrap();
    c.send_text("first".into()).await.unwrap();
    streaming(&mut rx).await;
    let steered = c.steer_text("next".into()).await.unwrap();
    assert!(matches!(
        turn_event(&mut rx).await,
        Event::ResultContinued(_)
    ));
    c.interrupt().await.unwrap();
    assert!(matches!(turn_event(&mut rx).await, Event::Withdrawn { uuid } if uuid == steered));
    assert!(matches!(turn_event(&mut rx).await, Event::Idle));
    c.send_text("idle again".into()).await.unwrap();
    c.close().await.unwrap();
}
#[tokio::test]
async fn a_stop_before_the_cli_starts_the_message_leaves_the_session_idle() {
    let (_d, o) = support::options("stop-before-start");
    let (c, mut rx) = Client::connect(o).await.unwrap();
    c.send_text("first".into()).await.unwrap();
    assert_eq!(c.send_text("overlap".into()).await, Err(SdkError::Busy));
    c.interrupt().await.unwrap();
    // The uuid of a message sent with `send_text`, which the caller never saw.
    assert!(matches!(turn_event(&mut rx).await, Event::Withdrawn { .. }));
    assert!(matches!(turn_event(&mut rx).await, Event::Idle));
    c.send_text("idle again".into()).await.unwrap();
    c.close().await.unwrap();
}
#[tokio::test]
async fn a_result_settles_a_started_message_it_does_not_list() {
    let (_d, o) = support::options("unlisted");
    let (c, mut rx) = Client::connect(o).await.unwrap();
    c.send_text("first".into()).await.unwrap();
    let Event::Message(result) = turn_event(&mut rx).await else {
        panic!("the result should end the turn")
    };
    assert!(result["user_message_uuids"].is_null());
    c.send_text("idle again".into()).await.unwrap();
    c.close().await.unwrap();
}
#[tokio::test]
async fn a_stop_during_the_clis_own_turn_withdraws_what_was_steered_in_and_ends_with_its_result() {
    let (_d, o) = support::options("self-start-stop");
    let (c, mut rx) = Client::connect(o).await.unwrap();
    c.send_text("start a background task".into()).await.unwrap();
    assert!(matches!(turn_event(&mut rx).await, Event::Message(v) if v["type"] == "result"));
    assert!(matches!(turn_event(&mut rx).await, Event::TurnStarted));
    let steered = c.steer_text("also".into()).await.unwrap();
    c.interrupt().await.unwrap();
    assert!(matches!(turn_event(&mut rx).await, Event::Withdrawn { uuid } if uuid == steered));
    assert!(matches!(turn_event(&mut rx).await, Event::Message(v) if v["type"] == "result"));
    c.send_text("idle again".into()).await.unwrap();
    c.close().await.unwrap();
}
#[tokio::test]
async fn a_message_completed_before_its_result_still_ends_with_the_result() {
    let (_d, o) = support::options("completed-first");
    let (c, mut rx) = Client::connect(o).await.unwrap();
    c.send_text("first".into()).await.unwrap();
    assert!(matches!(turn_event(&mut rx).await, Event::Message(v) if v["type"] == "result"));
    c.send_text("idle again".into()).await.unwrap();
    c.close().await.unwrap();
}
#[tokio::test]
async fn steer_while_idle_writes_nothing_and_says_no_turn_runs() {
    let (_d, o) = support::options("two-turns");
    let (c, mut rx) = Client::connect(o).await.unwrap();
    assert_eq!(
        c.steer_text("too late".into()).await,
        Err(SdkError::NotRunning)
    );
    assert_eq!(
        c.steer_content(vec![serde_json::json!({"type":"text","text":"too late"})])
            .await,
        Err(SdkError::NotRunning)
    );
    // Nothing was written: the session is idle, and the send is the CLI's first message.
    c.send_text("hello".into()).await.unwrap();
    let Event::Message(result) = turn_event(&mut rx).await else {
        panic!("the send's result should end its turn")
    };
    assert_eq!(
        (&result["turn"], &result["echo"]),
        (&1.into(), &"hello".into())
    );
    c.close().await.unwrap();
}
