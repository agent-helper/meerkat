#![cfg(unix)]
use codex_app_server::{CliOptions, Query, SdkError};
use serde_json::json;
use std::{os::unix::fs::PermissionsExt, time::Duration};

fn options(mode: &str) -> (tempfile::TempDir, CliOptions) {
    let dir = tempfile::tempdir().unwrap();
    let executable = dir.path().join("fake-codex");
    std::fs::write(&executable, include_str!("query_peer.py")).unwrap();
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

#[tokio::test]
async fn read_only_call_skips_notifications_and_declines_server_requests() {
    let (dir, o) = options("ok");
    let mut query = Query::connect(o).await.unwrap();
    let result = query
        .call("thread/list", json!({"cursor": "page-2"}))
        .await
        .unwrap();
    assert_eq!(result["data"][0], json!({"id": "t1", "cursor": "page-2"}));
    // A second call proves the declined server request left the connection usable.
    assert!(query.call("thread/list", json!({})).await.is_ok());
    query.close().await.unwrap();
    assert!(!dir.path().join("unexpected").exists());
}

#[tokio::test]
async fn models_reads_every_page() {
    let (dir, o) = options("ok");
    let mut query = Query::connect(o).await.unwrap();
    let models = query.models().await.unwrap();
    assert_eq!(models, [json!({"model": "m1"}), json!({"model": "m2"})]);
    query.close().await.unwrap();
    assert!(!dir.path().join("unexpected").exists());
}

#[tokio::test]
async fn config_reads_the_users_own() {
    let (dir, o) = options("ok");
    let mut query = Query::connect(o).await.unwrap();
    let config = query.config().await.unwrap();
    assert_eq!(config["config"]["model"], "m2");
    query.close().await.unwrap();
    assert!(!dir.path().join("unexpected").exists());
}

#[tokio::test]
async fn rate_limits_reads_the_logged_in_accounts() {
    let (dir, o) = options("ok");
    let mut query = Query::connect(o).await.unwrap();
    let limits = query.rate_limits().await.unwrap();
    assert_eq!(limits["rateLimits"]["planType"], "plus");
    assert_eq!(limits["rateLimits"]["primary"]["usedPercent"], 2);
    query.close().await.unwrap();
    assert!(!dir.path().join("unexpected").exists());
}

#[tokio::test]
async fn mutating_methods_are_refused_without_reaching_the_cli() {
    let (dir, o) = options("ok");
    let mut query = Query::connect(o).await.unwrap();
    for method in [
        "turn/start",
        "thread/start",
        "thread/archive",
        "thread/name/set",
    ] {
        assert_eq!(
            query.call(method, json!({})).await,
            Err(SdkError::UnsupportedControl)
        );
    }
    assert!(query.call("thread/list", json!({})).await.is_ok());
    query.close().await.unwrap();
    assert!(!dir.path().join("unexpected").exists());
}

#[tokio::test]
async fn rejected_call_keeps_connection_but_timeout_and_exit_close_it() {
    let (_dir, o) = options("reject");
    let mut query = Query::connect(o).await.unwrap();
    assert_eq!(
        query.call("thread/list", json!({})).await,
        Err(SdkError::ControlRejected)
    );
    assert!(query.call("thread/list", json!({})).await.is_ok());
    query.close().await.unwrap();

    let (_dir, o) = options("timeout");
    let mut query = Query::connect(o).await.unwrap();
    assert_eq!(
        query.call("thread/list", json!({})).await,
        Err(SdkError::ControlTimeout)
    );
    assert_eq!(
        query.call("thread/list", json!({})).await,
        Err(SdkError::Closed)
    );
    let _ = query.close().await;

    let (_dir, o) = options("exit");
    let mut query = Query::connect(o).await.unwrap();
    assert!(query.call("thread/list", json!({})).await.is_err());
    let _ = query.close().await;
}
