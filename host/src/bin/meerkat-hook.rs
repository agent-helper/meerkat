//! `meerkat-hook.exe`: forwards one hook report from an Agent to the Host's `link.sock` on
//! Windows, as the `integrations/meerkat-hook` script does with curl on Unix. `claude`
//! forwards the Claude plugin envelope. Codex and Antigravity send raw hook JSON.
//! The Host copies it from beside its own program
//! to `<config dir>\bin`, so it reaches the pipe of `<config dir>\link.sock` unless
//! `MEERKAT_LINK_SOCKET` names another socket. Never prints and always exits 0: no hook
//! fails because of Meerkat. Off Windows it does nothing.

fn main() {
    #[cfg(windows)]
    {
        if std::env::args().nth(1).as_deref() == Some("--test-forwarder") {
            // Explicit diagnostic only. Ordinary Agent hooks always exit successfully.
            let ok = std::env::current_exe()
                .ok()
                .and_then(|exe| {
                    let dir = exe.parent()?.parent()?;
                    meerkat_host::link::forward(
                        &meerkat_host::link::socket_path(dir),
                        meerkat_host::runtime::Provider::Codex,
                        br#"{"hook_event_name":"MeerkatProbe"}"#,
                        &[],
                    )
                    .ok()
                })
                .is_some();
            if !ok {
                std::process::exit(1);
            }
            return;
        }
        let _ = forward();
    }
}

#[cfg(windows)]
fn forward() -> std::io::Result<()> {
    use meerkat_host::{link, runtime::Provider};
    use std::io::{ErrorKind, Read};
    use std::path::{Path, PathBuf};
    // Bound raw input before reducing it to the receiver's 1 MiB budget.
    const LIMIT: u64 = 16 * 1024 * 1024;
    let provider = match std::env::args().nth(1).as_deref() {
        Some("claude") => Provider::Claude,
        Some("codex") => Provider::Codex,
        Some("antigravity") => Provider::Antigravity,
        _ => return Err(ErrorKind::InvalidInput.into()),
    };
    // All of the input is read, so the Agent's write never fails.
    let mut stdin = std::io::stdin().lock();
    let mut body = Vec::new();
    (&mut stdin).take(LIMIT + 1).read_to_end(&mut body)?;
    if body.len() as u64 > LIMIT {
        std::io::copy(&mut stdin, &mut std::io::sink())?;
        return Err(ErrorKind::InvalidData.into());
    }
    let socket = match std::env::var_os("MEERKAT_LINK_SOCKET") {
        Some(socket) => PathBuf::from(socket),
        None => {
            let exe = std::env::current_exe()?;
            let config = exe.parent().and_then(Path::parent);
            link::socket_path(config.ok_or(ErrorKind::NotFound)?)
        }
    };
    if provider != Provider::Claude {
        body = compact(&body)?;
    }
    link::forward(&socket, provider, &body, &[])
}

#[cfg(any(windows, test))]
fn compact(body: &[u8]) -> std::io::Result<Vec<u8>> {
    use serde_json::Value;
    let mut event: Value = serde_json::from_slice(body)?;
    if let Some(fields) = event.as_object_mut() {
        fields.remove("tool_response");
        fields.remove("lastUserInput");
        fields.remove("transcriptPath");
        if let Some(input) = fields.get_mut("tool_input") {
            if let Some(obj) = input.as_object_mut() {
                obj.retain(|key, _| {
                    matches!(
                        key.as_str(),
                        "questions" | "command" | "file_path" | "description"
                    )
                });
            }
            if serde_json::to_vec(input)?.len() > 16384 {
                *input = serde_json::json!({"truncated":true});
            }
        }
    }
    Ok(serde_json::to_vec(&event)?)
}

#[test]
fn drops_large_results_before_ipc() {
    let raw = serde_json::json!({"session_id":"x","agent_id":"a","tool_input":{"command":"a".repeat(20000)},"tool_response":"x".repeat(1100000)});
    let small = compact(&serde_json::to_vec(&raw).unwrap()).unwrap();
    assert!(small.len() < 128);
    let v: serde_json::Value = serde_json::from_slice(&small).unwrap();
    assert_eq!(v["agent_id"], "a");
    assert_eq!(v["tool_input"]["truncated"], true);
}
