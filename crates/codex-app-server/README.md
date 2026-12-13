# Codex App Server client

Rust client for a caller-owned `codex app-server --listen stdio://` child process,
or for Codex's shared app-server daemon (`Transport::Daemon`, see below).
Uses the stable API subset checked against `codex-cli 0.162.0-alpha.17.2`.
No credentials are discovered or copied by this crate. Provide an existing absolute
executable, working directory and CODEX_HOME directory explicitly.

```rust,no_run
use codex_app_server::{Client, CliOptions, Event};

# async fn example() -> Result<(), codex_app_server::SdkError> {
let options = CliOptions::new(
    "/absolute/path/to/codex".into(),
    "/absolute/workspace".into(),
    "/absolute/codex-home".into(),
);
let (client, mut events) = Client::connect(options).await?;
let commands = client.clone();
// Consume events while commands await RPC responses. Channels are bounded.
let consume = tokio::spawn(async move {
    while let Some(event) = events.recv().await {
        match event {
            Event::Message(payload) if payload["method"] == "turn/completed" => {
                // Inspect params.turn.status: completed, failed or interrupted.
                let _ = commands.close().await;
            }
            Event::Approval { token, .. } => {
                // A real Host displays the request and waits for an explicit decision.
                commands.resolve_approval(token, codex_app_server::ApprovalDecision::Decline).await?;
            }
            Event::Closed(_) => break,
            _ => {}
        }
    }
    Ok::<_, codex_app_server::SdkError>(())
});
client.send_text("Describe this workspace".into()).await?;
consume.await.expect("event task")?;
# Ok(())
# }
```

`CliOptions.permission` defaults to a read-only sandbox with on-request approvals
reviewed by the user; `None` leaves all three to the user's config.toml.
`Client::set_permission` makes the next `turn/start` carry approvalPolicy,
approvalsReviewer and sandboxPolicy until one carrying them is accepted;
`Client::set_model` does the same for the model; `Client::models` and
`Query::models` read every page of `model/list`.
`Client::thread_settings` holds what the thread request answered (the model too), and
`thread/settings/updated` reports later changes. `CliOptions.resume` resumes a supplied thread ID without
fallback or replay. An interrupt ACK does not mean the turn has finished.
A timed-out RPC closes the uncertain connection; the crate never retries prompts.

One thread and one active turn per client. Command/file approvals support
accept/acceptForSession/decline/cancel. Command approvals can additionally apply
an exact execpolicy or network-policy amendment. `approval_decisions(method, request)`
returns supported choices: `availableDecisions` is authoritative when present;
otherwise the documented choices and native `proposedExecpolicyAmendment` /
`proposedNetworkPolicyAmendments` are used. The SDK rejects unoffered or modified
amendments without consuming the pending request. Timeout declines, or cancels
when decline is unavailable. Unknown server requests receive an unsupported RPC
error; unsupported UI questions and permission grants are never auto-approved.

Event and frame queues, pending requests and approvals have bounded capacity.
`Limits::frame_bytes` defaults to 128 MiB per JSON-RPC message for both stdio
and daemon connections, including history queries. This matches the upstream
[Codex client's receive limit](https://github.com/openai/codex/blob/main/codex-rs/app-server-client/src/remote.rs).
It is not a total thread size or model context limit, and does not raise the
daemon's independent incoming request limit.
Overflow terminates the connection. `Events::recv` exposes fault/exit separately
from the bounded event queue; dropping Events or the last Client initiates cleanup.
`close` and `wait_closed` wait for the owned process group to be reaped.
Windows native `.exe` startup uses a kill-on-close Job Object. The child is created
suspended, assigned to the Job, then resumed, so descendants are owned from startup.
Shutdown, leader exit, task cancellation and host exit clean up the owned tree.
Shell shims (`.cmd` / `.ps1`) are rejected; environment keys owned by the SDK are
matched case-insensitively on Windows. See [Windows verification](../../docs/archive/verification/2026-10-21-windows-agent-runtime.md).

`CliOptions.transport = Transport::Daemon(socket)` connects to the daemon's control
socket (`<CODEX_HOME>/app-server-control/app-server-control.sock`) instead of spawning:
WebSocket over the Unix socket, handshake URI `ws://localhost/`, one JSON-RPC message
per text frame, `initialize` declares `capabilities.experimentalApi`. `executable`,
`config_dir` and `env` are unused. The crate never starts, stops or restarts the daemon.
The daemon closing or dropping the connection ends the client without a fault;
the exit summary is always `ExitSummary { code: None, forced: false }`.
Unix only; elsewhere `connect` fails with `SdkError::Unsupported`.

Other clients (the terminal TUI) share the thread, so the session layer differs from stdio:
- A `turn/started` from another client while idle becomes the current turn, as does the
  last `inProgress` turn of an `active` thread returned by `thread/resume`; its approvals
  and `turn/completed` are handled as usual and `send_text` returns `Busy` meanwhile.
  `interrupt` stops it. All notifications are still forwarded as `Event::Message`; each such
  turn is first announced as `Event::Followed { turn_id }`, which a turn this client started
  never gets (nor does anything over stdio).
- Server requests other than command/file approvals, and approvals without `decline` or
  `cancel`, get no reply and no `Fault`: another client may answer them.
- Approvals never expire; they are revoked by `serverRequest/resolved`, `turn/completed`
  or the connection ending.
- `close` first interrupts the turn this client started if it still runs, by that turn's
  id (a turn another client started runs on; pending approvals stay unanswered), then sends
  `thread/unsubscribe` (waiting at most one second for each answer) and disconnects. The
  daemon keeps the thread loaded.

`Query` is a separate read-only connection for persisted history, always over its own
stdio app-server (`transport` is ignored): it initializes without a thread and only
sends `project/list`, `thread/list`, `thread/read`, `thread/items/list`,
`thread/turns/list`, `model/list`, `config/read` and `account/rateLimits/read` (the
logged-in account's plan windows, `Query::rate_limits`); other methods fail with
`UnsupportedControl` before reaching the CLI. Calls are sequential,
notifications are dropped and server requests declined.
A rejected call keeps the connection; timeouts and protocol faults close it.

`monitor(socket, limits)` is a second, read-only daemon connection for listing threads: it sends
only `initialize`, `thread/loaded/list` (following `nextCursor`) and `thread/read` (no turns),
never `thread/resume`. `MonitorEvents::recv` first yields one `Snapshot` of the loaded threads
(ephemeral threads, sub-agents and threads that fail to read are left out; status changes that
arrive meanwhile follow it), then `Started`, `Status { id, status }` and `Closed(id)`, and
`None` once the connection is gone. A thread another client resumes from its rollout is
announced by the daemon with `thread/status/changed` alone, no `thread/started`: a status for
a thread not heard of is read, and the thread reported as `Started` once loaded. A failing `initialize` or list is returned as an error.
`ThreadStatus::Active` carries `waitingOnApproval` / `waitingOnUserInput` as `approval` / `input`.

Tests use a Python 3 fake peer at `/usr/bin/python3` on Unix; daemon tests use an in-process
fake daemon on a socket in a short temp dir and never touch the real one. A credential-free
real CLI handshake is opt-in:

```sh
MEERKAT_CODEX_TEST_EXE=/absolute/path/to/codex cargo test -p codex-app-server real_cli_handshake_opt_in -- --ignored
```

This only verifies initialize/thread creation/exit, not authenticated inference,
real tool approvals or persisted-thread resume. See the repository's verification record.
