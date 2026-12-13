# Claude Rust control — offline verification

Date: 2026-10-15. Platform: macOS 27.0.1 arm64. Rust: 1.99.0 (b940084d7 2026-09-28).
Reference SDK: 0.2.167, commit c10b52c674e5c709c7263544b38e8a5dad10e01d.
Real CLI version: **unverified**. No real CLI or model request was run.

## Executed checks

| Command | Result |
|---|---|
| `cargo fmt --all --check` | passed |
| `cargo test --workspace` | 39 passed, 0 failed, 6 live ignored |
| `cargo test -p claude-code-sdk --features test-support` | 31 passed, 0 failed, 6 live ignored |
| `cargo clippy --workspace --all-targets -- -D warnings` | passed |
| `cargo clippy -p claude-code-sdk --features test-support --all-targets -- -D warnings` | passed |
| `cargo build --release --locked` | passed, normal build, no diagnostics/test-support |
| `python3 -m unittest discover -s scripts/tests -v` | 2 passed; real local sleeping subprocesses only |
| `python3 scripts/verify_claude_control.py --cli /nonexistent/claude --output /tmp/meerkat-live-disabled.json` | expected exit 2, unverified/no CLI invoked |

Rust command totals overlap; they must not be added. Python supervisor tests required process-enumeration access outside the filesystem sandbox; neither test uses Claude or credentials. Cargo metadata confirms fake-claude requires test-support; normal App has only meerkat binary. SDK dependency tree has no GUI dependencies.

## Contract evidence

- codec: byte-by-byte Chinese/emoji, multiple frames, CRLF/blank, malformed JSON/UTF-8, per-frame and partial-buffer limits, complete/incomplete EOF, unknown payload fields and golden fixture.
- control: pending registered before writes, out-of-order/error/duplicate/late response, null ACK, virtual-time deadline cleanup and fail-on-exit.
- approvals: allow original input only, deny, cancellation, replay rejection, process generation, expiry with deny, late answers, AskUserQuestion/unsupported controls rejected; oversized answer preflight can be retried.
- lifecycle: persistent two-turn stdin, background notification after result, interrupt ACK does not release Busy, approval waiting while messages/interrupt flow, 128 events during delayed ACK with queue capacity 16, initialized-before-prompt boundary, malformed EOF and crash, stderr flood, output/write backpressure, receiver drop, idempotent close and canceled close with EOF-ignoring process killed/reaped.
- fairness: deterministic 1000-frame backlog reproduced command starvation; fixed with bounded frame batches (32), priority deadlines and bounded snapshot drain before approval decisions to honor already-decoded cancellations.
- adapter: result maps to TurnResult, exit separately; failures remain failures; Host IDs bind session/attempt; cloneable ClaudeCommands allows concurrent event consumption. SDK rejection preserves Host mapping for retry or later cancellation event.
- supervisor: timeout and normal cargo exit clean surviving children even in separate process groups within the owned POSIX session before deleting isolated config.

## Upstream scenario mapping

| Fixed upstream assertion/scenario | Local test |
|---|---|
| test_transport command construction / stream-json / permission prompt / resume | process::prompt_is_not_a_shell_argument, resume_is_explicit_and_never_uses_recent_session |
| test_transport JSON line/buffer handling | codec::* |
| test_query initialize/control response routing | control::tests::*; lifecycle::initialization_timeout_is_bounded |
| test_query result_with_inflight_task_keeps_stdin_open | client::two_turns_preserve_process_and_late_background_events |
| test_query close_from_different_task | lifecycle::cancelled_close_still_reaps_eof_ignoring_process |
| test_tool_callbacks permission_callback_allow / deny | client::allow_returns_original_input_and_deny_stays_deny |
| test_streaming_client manual_connect_disconnect / interrupt | lifecycle::stderr_flood_does_not_block_stdout_and_close_is_idempotent; client::approval_wait_does_not_block_interrupt_or_messages |

These are scenario mappings, not a claim of upstream test-suite parity. Suggestions/permission mutation, hook callbacks, SDK MCP, attachments, task stopping, dynamic configuration and session-file mutation are not ported. Background/session state is preserved raw; aggregate task success is not inferred from result.

## Independent review and fixes

One independent reviewer inspected the final implementation and found four issues. Each was addressed in one consolidated pass:

1. Adapter event borrow blocked concurrent commands: cloneable ClaudeCommands; public concurrent-usage compilation check plus delayed-ACK output test.
2. Biased frame select starved commands: deterministic backlog test failed before fix, then passed after bounded batching.
3. Host ID consumed on SDK preflight rejection: controlled SDK-boundary test failed before fix, then passed with retry. Additional late-answer/cancellation mapping regression also failed before fix and passed afterward.
4. Verifier timeout left descendants alive: offline supervisor tests initially failed for missing supervision, then passed with POSIX-session cleanup.

No deferred minor review findings. No claim of a second independent review after the fixes; fixes were verified by regression tests and full suites.

## Not run / remaining acceptance

- All six ignored live scenarios: read-only/two-turn, controlled Write allow/deny, interrupt during approval, interrupt running turn, explicit known-ID resume. They compile but have never run.
- Live abnormal termination scenario still needs implementation without exposing arbitrary process controls; offline crash/reaping tests cover the corresponding transport path.
- Authentication validity, actual CLI argv/wire compatibility, model behavior and quota usage: unverified. Script only checks explicit auth availability; server acceptance is not established until an authorized live stage.
- Windows: runtime blocked; command construction rejects Windows until native process-tree ownership is implemented and verified. No cross-build/runtime claims.
- POSIX cleanup owns the spawned process group; the verifier additionally supervises all groups in its session. Descendants deliberately escaping with setsid are outside that ownership contract.
- No native GUI diagnostic run required for this change; no tray/UI behavior changed. GUI startup does not create an agent runtime.
- Implementation was initially left uncommitted. After explicit user authorization, codex/claude-rust-control was attached to the existing main baseline 48f053b for a scoped implementation commit. Concurrent iOS selection documentation changes remain outside this commit; see Git history for the commit ID.

See [execution ledger](claude-control-progress.md) for all rulings and RED→GREEN evidence.
