#![cfg(feature = "test-support")]
mod support;
use claude_code_sdk::{Client, Event, SdkError};
use std::time::Duration;

#[tokio::test]
async fn stderr_flood_does_not_block_stdout_and_close_is_idempotent() {
    let (_dir, o) = support::options("stderr-flood");
    let (c, _events) = Client::connect(o).await.unwrap();
    let a = c.close().await.unwrap();
    let b = c.close().await.unwrap();
    assert_eq!(a, b);
    assert_eq!(a.code, Some(0));
    assert!(!a.forced);
}
#[tokio::test]
async fn incomplete_frame_and_nonzero_exit_fail_connect() {
    for mode in ["partial-frame", "exit-nonzero"] {
        let (_dir, o) = support::options(mode);
        assert!(Client::connect(o).await.is_err());
    }
}
#[tokio::test]
async fn initialization_timeout_is_bounded() {
    let (_dir, mut o) = support::options("no-init");
    o.limits.init_timeout = Duration::from_millis(20);
    assert!(matches!(
        Client::connect(o).await,
        Err(SdkError::ControlTimeout)
    ));
}
#[tokio::test]
async fn consumer_drop_closes_process() {
    let (_dir, o) = support::options("initialize-and-wait");
    let (c, events) = Client::connect(o).await.unwrap();
    drop(events);
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if c.send_text("probe".into()).await.is_err() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let _ = c.close().await;
}
#[tokio::test]
async fn output_flood_fails_with_bounded_backpressure() {
    let (_dir, mut o) = support::options("flood-after-init");
    o.limits.queued_events = 2;
    let result = Client::connect(o).await;
    if let Ok((c, _events)) = result {
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(matches!(c.close().await, Err(SdkError::Backpressure)));
    }
}
#[tokio::test]
async fn closed_event_is_separate_from_turn_result() {
    let (_dir, o) = support::options("initialize-and-wait");
    let (c, mut events) = Client::connect(o).await.unwrap();
    c.close().await.unwrap();
    let mut closed = false;
    while let Some(e) = events.recv().await {
        if matches!(e, Event::Closed(_)) {
            closed = true;
        }
    }
    assert!(closed);
}

#[tokio::test]
async fn cancelled_close_still_reaps_eof_ignoring_process() {
    let (_dir, o) = support::options("ignore-eof-after-init");
    let (c, mut rx) = Client::connect(o).await.unwrap();
    let pid = loop {
        if let Some(Event::Message(v)) = rx.recv().await
            && v["subtype"] == "init"
        {
            break v["pid"].as_u64().unwrap() as i32;
        }
    };
    // The CLI itself, as its session registry names it.
    assert_eq!(c.pid() as i32, pid);
    assert!(
        tokio::time::timeout(Duration::from_millis(5), c.close())
            .await
            .is_err()
    );
    let result = tokio::time::timeout(Duration::from_secs(2), c.close())
        .await
        .unwrap()
        .unwrap();
    assert!(result.forced);
    #[cfg(unix)]
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
}
#[tokio::test]
async fn trailing_messages_are_delivered_before_crash_exit() {
    let (_dir, o) = support::options("late-exit");
    let (c, mut rx) = Client::connect(o).await.unwrap();
    c.send_text("go".into()).await.unwrap();
    let mut result = false;
    let mut late = false;
    let mut fault = false;
    while let Some(event) = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
    {
        match event {
            Event::Message(v) => {
                result |= v["type"] == "result";
                late |= v["subtype"] == "task_notification";
            }
            Event::Fault(SdkError::ChildExited) => fault = true,
            _ => {}
        }
    }
    assert!(result && late && fault);
    assert_eq!(c.close().await, Err(SdkError::ChildExited));
}
#[tokio::test]
async fn write_backpressure_is_cached_as_terminal_failure() {
    let (_dir, mut o) = support::options("initialize-and-wait");
    o.limits.queued_writes = 1;
    let (c, _rx) = Client::connect(o).await.unwrap();
    let (a, b, d) = tokio::join!(c.interrupt(), c.interrupt(), c.interrupt());
    assert!([a, b, d].contains(&Err(SdkError::Backpressure)));
    assert_eq!(c.close().await, Err(SdkError::Backpressure));
}
