//! Opt-in model tests. Never run by default; use scripts/verify_claude_control.py.
use claude_code_sdk::{ApprovalDecision, CliOptions, Client, Event, Limits};
use std::{collections::BTreeMap, path::PathBuf, time::Duration};

fn options(cwd: &std::path::Path) -> CliOptions {
    assert_eq!(
        std::env::var("MEERKAT_LIVE_MODEL_TESTS").as_deref(),
        Ok("explicitly-authorized"),
        "live tests require explicit authorization"
    );
    let executable = PathBuf::from(
        std::env::var_os("MEERKAT_LIVE_CLI").expect("explicit native CLI path required"),
    );
    let config_dir =
        PathBuf::from(std::env::var_os("MEERKAT_LIVE_CONFIG").expect("isolated config required"));
    let key = std::env::var("MEERKAT_LIVE_AUTH_ENV").expect("explicit auth selection required");
    assert!(matches!(
        key.as_str(),
        "ANTHROPIC_API_KEY" | "CLAUDE_CODE_OAUTH_TOKEN"
    ));
    let mut env = BTreeMap::new();
    env.insert(
        key.clone().into(),
        std::env::var_os(&key).expect("auth unavailable"),
    );
    let home = config_dir.join("isolated-home");
    std::fs::create_dir_all(&home).unwrap();
    env.insert("HOME".into(), home.into_os_string());
    if let Some(path) = std::env::var_os("PATH") {
        env.insert("PATH".into(), path);
    }
    CliOptions {
        executable,
        cwd: cwd.into(),
        config_dir: Some(config_dir),
        model: None,
        effort: None,
        resume: None,
        fork_session: false,
        resume_session_at: None,
        permission_mode: None,
        no_session_persistence: false,
        append_system_prompt: None,
        config_scope: claude_code_sdk::ConfigScope::Isolated,
        env,
        limits: Limits::default(),
    }
}
async fn next(rx: &mut tokio::sync::mpsc::Receiver<Event>) -> Event {
    tokio::time::timeout(Duration::from_secs(180), rx.recv())
        .await
        .expect("live event deadline")
        .expect("CLI stream closed")
}
async fn result(c: &Client, rx: &mut tokio::sync::mpsc::Receiver<Event>) -> String {
    let mut session = String::new();
    loop {
        match next(rx).await {
            Event::Message(v) => {
                if v["type"] == "system" && v["subtype"] == "init" {
                    session = v["session_id"].as_str().unwrap_or_default().into();
                }
                if v["type"] == "result" {
                    assert_ne!(v["is_error"], true, "CLI turn failed");
                    return session;
                }
            }
            Event::Approval { token, .. } => {
                c.resolve_approval(
                    token,
                    ApprovalDecision::Deny {
                        message: "No tools authorized in this scenario".into(),
                    },
                )
                .await
                .unwrap();
            }
            Event::Fault(_) | Event::Closed(_) => panic!("CLI failed before turn result"),
            _ => {}
        }
    }
}
#[tokio::test]
#[ignore = "uses model quota; explicit isolated live verification only"]
async fn read_only_and_two_turns() {
    let d = tempfile::tempdir().unwrap();
    let (c, mut rx) = Client::connect(options(d.path())).await.unwrap();
    for text in [
        "Reply with the word FIRST. Do not use tools.",
        "Reply with the word SECOND. Do not use tools.",
    ] {
        c.send_text(text.into()).await.unwrap();
        result(&c, &mut rx).await;
    }
    c.close().await.unwrap();
}
async fn write_approval(allow: bool) {
    let d = tempfile::tempdir().unwrap();
    let (c, mut rx) = Client::connect(options(d.path())).await.unwrap();
    c.send_text("Use the Write tool to create approved.txt containing exactly offline-control-test. Do not use Bash or any other tool. If denied, stop.".into()).await.unwrap();
    let mut requested = false;
    loop {
        match next(&mut rx).await {
            Event::Approval { token, request } => {
                let path = request["input"]["file_path"].as_str().map(PathBuf::from);
                let controlled = request["tool_name"] == "Write"
                    && matches!(path,Some(ref p) if p==&d.path().join("approved.txt") || p==&PathBuf::from("approved.txt"))
                    && request["input"]["content"]
                        .as_str()
                        .is_some_and(|s| s.trim_end() == "offline-control-test");
                requested |= controlled;
                let decision = if allow && controlled {
                    ApprovalDecision::AllowOriginal
                } else {
                    ApprovalDecision::Deny {
                        message: "Denied by controlled test".into(),
                    }
                };
                c.resolve_approval(token, decision).await.unwrap();
            }
            Event::Message(v) if v["type"] == "result" => break,
            Event::Fault(_) | Event::Closed(_) => panic!("live approval scenario failed"),
            _ => {}
        }
    }
    assert!(requested, "CLI did not request controlled Write approval");
    if allow {
        assert_eq!(
            std::fs::read_to_string(d.path().join("approved.txt"))
                .unwrap()
                .trim_end(),
            "offline-control-test"
        );
    } else {
        assert!(!d.path().join("approved.txt").exists());
    }
    c.close().await.unwrap();
}
#[tokio::test]
#[ignore = "uses model quota; explicit isolated live verification only"]
async fn controlled_write_allow() {
    write_approval(true).await;
}
#[tokio::test]
#[ignore = "uses model quota; explicit isolated live verification only"]
async fn controlled_write_deny() {
    write_approval(false).await;
}
#[tokio::test]
#[ignore = "uses model quota; explicit isolated live verification only"]
async fn interrupt_while_waiting_for_approval() {
    let d = tempfile::tempdir().unwrap();
    let (c, mut rx) = Client::connect(options(d.path())).await.unwrap();
    c.send_text(
        "Use the Write tool to create approved.txt containing test. Do not use other tools.".into(),
    )
    .await
    .unwrap();
    let token = loop {
        if let Event::Approval { token, .. } = next(&mut rx).await {
            break token;
        }
    };
    c.interrupt().await.unwrap();
    loop {
        match next(&mut rx).await {
            Event::ApprovalCancelled { token: cancelled } if cancelled == token => break,
            Event::Message(v) if v["type"] == "result" => break,
            Event::Fault(_) | Event::Closed(_) => panic!("interrupt failed"),
            _ => {}
        }
    }
    c.close().await.unwrap();
    assert!(!d.path().join("approved.txt").exists());
}
#[tokio::test]
#[ignore = "uses model quota; explicit isolated live verification only"]
async fn interrupt_running_turn() {
    let d = tempfile::tempdir().unwrap();
    let (c, mut rx) = Client::connect(options(d.path())).await.unwrap();
    c.send_text("Count in words from one to one thousand. Do not use tools.".into())
        .await
        .unwrap();
    loop {
        if let Event::Message(v) = next(&mut rx).await
            && v["type"] == "stream_event"
        {
            break;
        }
    }
    c.interrupt().await.unwrap();
    loop {
        match next(&mut rx).await {
            Event::Message(v) if v["type"] == "result" => break,
            Event::Fault(_) | Event::Closed(_) => panic!("interrupt failed"),
            _ => {}
        }
    }
    c.close().await.unwrap();
}
#[tokio::test]
#[ignore = "uses model quota; explicit isolated live verification only"]
async fn explicit_resume_known_session() {
    let d = tempfile::tempdir().unwrap();
    let o = options(d.path());
    let (c, mut rx) = Client::connect(o.clone()).await.unwrap();
    c.send_text("Remember the word cobalt. Reply OK. Do not use tools.".into())
        .await
        .unwrap();
    let id = result(&c, &mut rx).await;
    assert!(!id.is_empty());
    c.close().await.unwrap();
    let mut resumed = o;
    resumed.resume = Some(id);
    let (c, mut rx) = Client::connect(resumed).await.unwrap();
    c.send_text(
        "What word did I ask you to remember? Reply with that word only. Do not use tools.".into(),
    )
    .await
    .unwrap();
    let mut found = false;
    loop {
        match next(&mut rx).await {
            Event::Message(v) => {
                found |=
                    v["type"] == "assistant" && v.to_string().to_lowercase().contains("cobalt");
                if v["type"] == "result" {
                    assert_ne!(v["is_error"], true);
                    break;
                }
            }
            Event::Approval { token, .. } => {
                c.resolve_approval(
                    token,
                    ApprovalDecision::Deny {
                        message: "No tools authorized".into(),
                    },
                )
                .await
                .unwrap();
            }
            Event::Fault(_) | Event::Closed(_) => panic!("resume failed"),
            _ => {}
        }
    }
    assert!(found, "resumed conversation did not retain the word");
    c.close().await.unwrap();
}
