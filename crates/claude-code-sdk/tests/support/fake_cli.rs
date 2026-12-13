use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
fn emit(v: Value) {
    println!("{v}");
    io::stdout().flush().unwrap();
}
/// What the CLI reports about a user message it was given with `uuid`.
fn lifecycle(uuid: &Value, state: &str) -> Value {
    json!({"type":"command_lifecycle","command_uuid":uuid,"state":state,"uuid":format!("lifecycle-{state}"),"session_id":"fake-session"})
}
fn main() {
    let args: Vec<_> = std::env::args().collect();
    for pair in [
        ["--input-format", "stream-json"],
        ["--output-format", "stream-json"],
        ["--permission-prompt-tool", "stdio"],
        ["--permission-mode", "default"],
    ] {
        assert!(args.windows(2).any(|a| a[0] == pair[0] && a[1] == pair[1]));
    }
    assert!(args.iter().any(|a| a == "--setting-sources="));
    assert!(args.iter().any(|a| a == "--strict-mcp-config"));
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_none());
    assert!(std::env::var_os("CLAUDE_CONFIG_DIR").is_some());
    let mode = args
        .windows(2)
        .find(|a| a[0] == "--model")
        .map(|a| a[1].as_str())
        .unwrap_or("");
    if mode == "exit-nonzero" {
        std::process::exit(23);
    }
    if mode == "partial-frame" {
        print!("{{\"partial\":");
        return;
    }
    if mode == "stderr-flood" {
        for _ in 0..2048 {
            eprintln!("{}", "x".repeat(1024));
        }
    }
    let mut approval = false;
    let mut turn = 0;
    // The uuids of the user messages received, in order.
    let mut uuids: Vec<Value> = Vec::new();
    // Frames of a turn still running, sent once the next line arrives.
    let mut held: Vec<Value> = Vec::new();
    // What `get_settings` answers: Opus takes the levels below, Haiku none.
    let mut model = "claude-opus-1".to_owned();
    let mut effort = Some("medium".to_owned());
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            std::process::exit(31)
        };
        for frame in held.drain(..) {
            emit(frame);
        }
        match v["type"].as_str() {
            Some("control_request") => {
                if mode == "no-init" {
                    continue;
                }
                if matches!(
                    mode,
                    "steer-cancel" | "steer-gap" | "stop-before-start" | "self-start-stop"
                ) && v["request"]["subtype"] == "interrupt"
                {
                    assert!(v["request"]["cancel_queued"] == true);
                    // What is queued and not started: all of it when nothing started yet.
                    let queued = &uuids[if mode == "stop-before-start" { 0 } else { 1 }..];
                    for uuid in queued {
                        emit(lifecycle(uuid, "cancelled"));
                    }
                    emit(
                        json!({"type":"control_response","response":{"subtype":"success","request_id":v["request_id"],"response":{"still_queued":[],"cancelled":queued}}}),
                    );
                    // A turn still runs there, to stop: ours, or the CLI's own.
                    if mode == "self-start-stop" {
                        emit(
                            json!({"type":"result","subtype":"error_during_execution","is_error":true,"user_message_uuids":null}),
                        );
                    }
                    if mode == "steer-cancel" {
                        emit(
                            json!({"type":"result","subtype":"error_during_execution","is_error":true,"user_message_uuids":[uuids[0]]}),
                        );
                        emit(lifecycle(&uuids[0], "cancelled"));
                    }
                    continue;
                }
                if mode == "delayed-ack" && v["request"]["subtype"] == "interrupt" {
                    for _ in 0..128 {
                        emit(
                            json!({"type":"stream_event","event":{"type":"text_delta","text":"ongoing"}}),
                        );
                        std::thread::sleep(std::time::Duration::from_millis(2));
                    }
                }
                if v["request"]["subtype"] == "set_permission_mode" {
                    let requested = v["request"]["mode"].clone();
                    if requested == "auto" {
                        emit(
                            json!({"type":"control_response","response":{"subtype":"error","request_id":v["request_id"],"error":"auto mode unavailable"}}),
                        );
                    } else {
                        emit(
                            json!({"type":"control_response","response":{"subtype":"success","request_id":v["request_id"],"response":{}}}),
                        );
                        emit(
                            json!({"type":"system","subtype":"status","status":null,"permissionMode":requested}),
                        );
                    }
                    continue;
                }
                if v["request"]["subtype"] == "set_model" {
                    let requested = v["request"]["model"].as_str().unwrap_or_default();
                    if requested == "missing" {
                        emit(
                            json!({"type":"control_response","response":{"subtype":"error","request_id":v["request_id"],"error":"Model 'missing' not found","error_code":"not_found"}}),
                        );
                    } else {
                        model = format!("claude-{requested}-1");
                        if requested == "haiku" {
                            effort = None;
                        }
                        emit(
                            json!({"type":"control_response","response":{"subtype":"success","request_id":v["request_id"],"response":{"model":model}}}),
                        );
                    }
                    continue;
                }
                if v["request"]["subtype"] == "apply_flag_settings" {
                    let level = v["request"]["settings"]["effortLevel"].as_str();
                    // As the CLI does: success, though an unknown level changes nothing.
                    if let Some(level) = level.filter(|l| ["low", "medium", "high"].contains(l))
                        && !model.contains("haiku")
                    {
                        effort = Some(level.to_owned());
                    }
                    emit(
                        json!({"type":"control_response","response":{"subtype":"success","request_id":v["request_id"]}}),
                    );
                    continue;
                }
                if v["request"]["subtype"] == "get_settings" {
                    emit(
                        json!({"type":"control_response","response":{"subtype":"success","request_id":v["request_id"],"response":{"applied":{"model":model,"effort":effort}}}}),
                    );
                    continue;
                }
                // `/usage`'s data; the plan windows only when the transcript scan is skipped,
                // so a test sees that the request asked for that.
                if v["request"]["subtype"] == "get_usage" {
                    let skipped = v["request"]["skip_behaviors"] == true;
                    emit(
                        json!({"type":"control_response","response":{"subtype":"success","request_id":v["request_id"],"response":{
                            "session":{"total_cost_usd":0},
                            "subscription_type":"max",
                            "rate_limits_available":skipped,
                            "rate_limits":if skipped {json!({"five_hour":{"utilization":12,"resets_at":"2026-11-03T03:50:00+00:00"}})} else {Value::Null},
                            "behaviors":if skipped {Value::Null} else {json!({})}
                        }}}),
                    );
                    continue;
                }
                if v["request"]["subtype"] == "initialize" {
                    emit(
                        json!({"type":"control_response","response":{"subtype":"success","request_id":v["request_id"],"response":{"models":[
                            {"value":"default","resolvedModel":"claude-opus-1","displayName":"Default (recommended)","description":"Opus"},
                            {"value":"sonnet","resolvedModel":"claude-sonnet-1","displayName":"Sonnet","description":"Fast"}
                        ]}}}),
                    );
                } else {
                    emit(
                        json!({"type":"control_response","response":{"subtype":"success","request_id":v["request_id"],"response":{}}}),
                    );
                }
                if v["request"]["subtype"] == "initialize" {
                    emit(
                        json!({"type":"system","subtype":"init","session_id":"fake-session","pid":std::process::id()}),
                    );
                    if mode == "flood-after-init" {
                        for _ in 0..4096 {
                            emit(json!({"type":"future_event"}));
                        }
                    }
                } else if v["request"]["subtype"] == "interrupt" && approval {
                    approval = false;
                    emit(json!({"type":"control_cancel_request","request_id":"permission-1"}));
                    emit(
                        json!({"type":"result","subtype":"success","is_error":true,"user_message_uuids":[uuids.last()]}),
                    );
                }
            }
            Some("user") => {
                turn += 1;
                let uuid = v["uuid"].clone();
                uuids.push(uuid.clone());
                if mode == "hold-turn" {
                    emit(json!({"type":"stream_event"}));
                    continue;
                }
                if mode.starts_with("steer-") {
                    // The second message arrives while the first one's turn runs.
                    emit(lifecycle(&uuid, "queued"));
                    if turn == 1 {
                        emit(lifecycle(&uuid, "started"));
                        emit(json!({"type":"stream_event","event":{"type":"message_start"}}));
                    } else if mode == "steer-absorbed" {
                        emit(lifecycle(&uuid, "started"));
                        emit(
                            json!({"type":"result","subtype":"success","is_error":false,"user_message_uuids":uuids}),
                        );
                        for uuid in &uuids {
                            emit(lifecycle(uuid, "completed"));
                        }
                    } else if mode == "steer-next-turn" || mode == "steer-gap" {
                        emit(
                            json!({"type":"result","subtype":"success","is_error":false,"user_message_uuids":[uuids[0]]}),
                        );
                        emit(lifecycle(&uuids[0], "completed"));
                        // In `steer-gap` the stop comes before the next turn starts.
                        if mode == "steer-next-turn" {
                            emit(lifecycle(&uuid, "started"));
                            held.push(
                                json!({"type":"result","subtype":"success","is_error":false,"user_message_uuids":[uuid]}),
                            );
                            held.push(lifecycle(&uuid, "completed"));
                        }
                    }
                    continue;
                }
                if mode == "stop-before-start" || (mode == "self-start-stop" && turn == 2) {
                    // The stop comes before the CLI starts it.
                    emit(lifecycle(&uuid, "queued"));
                    continue;
                }
                if matches!(mode, "unlisted" | "completed-first") {
                    emit(lifecycle(&uuid, "queued"));
                    emit(lifecycle(&uuid, "started"));
                    if mode == "unlisted" {
                        // A result that leaves out the message it ran.
                        emit(json!({"type":"result","subtype":"success","is_error":false}));
                        emit(lifecycle(&uuid, "completed"));
                    } else {
                        emit(lifecycle(&uuid, "completed"));
                        emit(
                            json!({"type":"result","subtype":"success","is_error":false,"user_message_uuids":[uuid]}),
                        );
                    }
                    continue;
                }
                if mode == "approval"
                    || mode == "approval-rules"
                    || mode == "ask-user"
                    || mode == "unknown-control"
                {
                    approval = true;
                    let subtype = if mode == "unknown-control" {
                        "hook_callback"
                    } else {
                        "can_use_tool"
                    };
                    let tool = if mode == "ask-user" {
                        "AskUserQuestion"
                    } else {
                        "Write"
                    };
                    let suggestions = if mode == "approval-rules" {
                        json!([{"type":"addRules","rules":[{"toolName":"Write","ruleContent":"/project/**"}],"behavior":"allow","destination":"localSettings"}])
                    } else {
                        Value::Null
                    };
                    if mode == "ask-user" {
                        emit(
                            json!({"type":"control_request","request_id":"permission-1","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","display_name":"AskUserQuestion","input":{"questions":[{"question":"Which color do you prefer?","header":"Color","options":[{"label":"Red","description":"Choose red"},{"label":"Blue","description":"Choose blue"}],"multiSelect":false}]},"tool_use_id":"toolu_01SmPYj1ZywS86yktt8x36uR","requires_user_interaction":true}}),
                        );
                    } else {
                        emit(
                            json!({"type":"control_request","request_id":"permission-1","request":{"subtype":subtype,"tool_name":tool,"tool_use_id":"tool-1","permission_suggestions":suggestions,"blocked_path":null,"input":{"file_path":"sandbox.txt","content":"hello"}}}),
                        );
                    }
                    emit(
                        json!({"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"waiting"}}}),
                    );
                } else {
                    emit(
                        json!({"type":"system","subtype":"task_started","task_id":"bg1","task_type":"local_agent"}),
                    );
                    emit(
                        json!({"type":"result","subtype":"success","is_error":false,"turn":turn,"echo":v["message"]["content"],"user_message_uuids":[uuid]}),
                    );
                    emit(
                        json!({"type":"system","subtype":"task_notification","task_id":"bg1","status":"completed"}),
                    );
                    if mode.starts_with("self-start") && turn == 1 {
                        // The finished background task wakes the CLI into a turn of its own.
                        emit(json!({"type":"system","subtype":"status","status":"requesting"}));
                        emit(json!({"type":"stream_event","event":{"type":"message_start"}}));
                        // `self-start-stop` runs it until the interrupt.
                        if mode == "self-start" {
                            held.push(
                                json!({"type":"result","subtype":"success","is_error":false,"user_message_uuids":null}),
                            );
                        }
                    }
                    if mode == "late-exit" {
                        std::process::exit(23);
                    }
                }
            }
            Some("control_response") => {
                if !approval {
                    std::process::exit(41);
                }
                approval = false;
                let r = &v["response"];
                if r["subtype"] == "error" {
                    emit(
                        json!({"type":"result","is_error":true,"user_message_uuids":[uuids.last()]}),
                    );
                    continue;
                }
                let data = &r["response"];
                if data["behavior"] == "allow"
                    && mode != "ask-user"
                    && data["updatedInput"] != json!({"file_path":"sandbox.txt","content":"hello"})
                {
                    std::process::exit(42);
                }
                emit(
                    json!({"type":"result","subtype":"success","is_error":data["behavior"]!="allow","decision":data["behavior"],"updatedInput":data["updatedInput"],"updatedPermissions":data["updatedPermissions"],"user_message_uuids":[uuids.last()]}),
                );
            }
            _ => {
                std::process::exit(32);
            }
        }
    }
    if mode == "ignore-eof-after-init" {
        #[cfg(unix)]
        unsafe {
            libc::signal(libc::SIGTERM, libc::SIG_IGN);
        }
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
}
