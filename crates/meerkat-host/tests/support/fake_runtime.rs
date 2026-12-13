//! Native protocol peer: never invokes an Agent or model.
use serde_json::{Value, json};
use std::io::{BufRead, Write};
fn emit(value: Value) {
    println!("{value}");
    std::io::stdout().flush().unwrap();
}
#[allow(clippy::zombie_processes)] // Probe fixture deliberately leaves inherited stdout open.
fn main() {
    if std::env::args().any(|arg| arg == "--leaf") {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
    let mode = std::fs::read_to_string("mode").unwrap_or_default();
    if std::env::args().any(|arg| arg == "--version") {
        let executable = std::env::current_exe().unwrap();
        if executable.file_name().unwrap() == "spawn.exe" {
            let child = std::process::Command::new(&executable)
                .arg("--leaf")
                .spawn()
                .unwrap();
            std::fs::write(executable.with_extension("pid"), child.id().to_string()).unwrap();
        }
        if mode == "hang" {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
        }
        let version = match std::env::current_exe()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_lowercase()
            .as_str()
        {
            "claude.exe" => "2.0 (Claude Code)",
            _ => "codex-cli 1.0",
        };
        println!("{version}");
        return;
    }
    let mut turn = 0;
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let value: Value = serde_json::from_str(&line).unwrap();
        let id = &value["id"];
        match value["method"].as_str() {
            Some("initialize") => {
                if mode != "init-timeout" {
                    emit(json!({"id":id,"result":{"userAgent":"fake"}}));
                }
            }
            Some("thread/start" | "thread/resume") => {
                emit(json!({"id":id,"result":{"thread":{"id":"windows-thread"}}}))
            }
            Some("turn/start") => {
                turn += 1;
                emit(
                    json!({"id":id,"result":{"turn":{"id":format!("turn-{turn}"),"status":"inProgress"}}}),
                );
                if mode == "approval" {
                    emit(
                        json!({"id":42,"method":"item/commandExecution/requestApproval","params":{"threadId":"windows-thread","turnId":format!("turn-{turn}"),"itemId":"item-1","command":"echo hello","availableDecisions":["accept","decline"]}}),
                    );
                } else if mode != "interrupt" {
                    emit(
                        json!({"method":"turn/completed","params":{"threadId":"windows-thread","turn":{"id":format!("turn-{turn}"),"status":"completed"}}}),
                    );
                }
            }
            Some("turn/interrupt") => {
                emit(json!({"id":id,"result":{}}));
                emit(
                    json!({"method":"turn/completed","params":{"threadId":"windows-thread","turn":{"id":format!("turn-{turn}"),"status":"interrupted"}}}),
                );
            }
            _ if value["id"] == 42 => {
                assert_eq!(value["result"]["decision"], "accept");
                emit(
                    json!({"method":"serverRequest/resolved","params":{"threadId":"windows-thread","requestId":42}}),
                );
                emit(
                    json!({"method":"turn/completed","params":{"threadId":"windows-thread","turn":{"id":format!("turn-{turn}"),"status":"completed"}}}),
                );
            }
            _ => {}
        }
    }
}
