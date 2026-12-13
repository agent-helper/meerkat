# SDD ledger — plan: docs/superpowers/plans/2026-10-15-claude-rust-control-port.md

Execution: inline, offline only; real CLI/model calls explicitly excluded by user.

Ruling: Repository has no HEAD and all existing files are untracked. Use unborn codex/claude-rust-control branch in current workspace; no worktree or initial commit of unrelated files. Per-task commits deferred until initial repository ownership is settled. Cost: no commit-based rollback; file ledger records implementation.

Pre-flight shared interfaces:
- Tasks 1→2→4: Limits, bounded byte codec, process owner and Client; owner must survive cancellation of callers.
- Tasks 1→3→4: SdkError/ApprovalToken and router; expiration needs local event beyond original Event sketch.
- Tasks 4→5: result is turn completion only; adapter must retain native event and separate process exit.
- Tasks 2→6: native executable only, Windows process-tree cleanup unverified; do not claim Windows runtime support.
Ruling: Add ApprovalExpired event with token for explicit expiration; Fault alone cannot identify the expired approval. Cost: additional enum variant for callers.
Ruling: Reject all non-JSON stdout until a specific diagnostic prefix has been verified upstream; do not silently discard arbitrary output. Cost: noisy CLI versions fail explicitly.

Task 0: complete — fixed source archive fetched and inspected, license copied, contracts recorded. No CLI invoked. Baseline cargo test --locked passed.

Task 1: complete — codec RED missing imports → GREEN; fragmented UTF-8, CRLF, blank, invalid, oversize, EOF and unknown fields covered. Dependencies pinned in lockfile.
Task 2: complete (macOS offline scope) — argv RED missing command module → GREEN; bounded pumps, isolated group, EOF and TERM/KILL escalation verified via lifecycle tests. No Windows runtime support claimed.
Task 3: complete — router/approval unit tests observed todo panics → GREEN; virtual-time deadline/exit, out-of-order/error/duplicate replies, cancellation/generation/replay tested. Fake approval timeout/unsupported controls passed.
Task 4: complete — Client/lifecycle RED missing Client → GREEN; two turns, background after result, approval + interrupt, old reply, stderr flood, output/write backpressure, consumer drop, canceled close, nonzero exit and malformed EOF covered.
Task 5: complete — adapter RED missing modules/dependency → GREEN; Host-scoped IDs, result vs exit and SDK failure mapped independently. No GUI runtime startup added.
Task 6: offline implementation underway; 6 ignored live scenarios compile, none executed. Script default gate verified with nonexistent CLI path: unverified/no CLI invoked. Live abnormal termination scenario remains deferred (offline fake crash covered).

Ruling: Used internal unit tests for router/book plus public Client integration tests in tests/control.rs and approvals.rs, keeping the raw control router private. Cost: named external test commands need test-support to exercise process cases.
Ruling: Approval replay tombstones are bounded to 65,536 IDs / 1 MiB ID bytes; concurrent approvals bounded by queued_events; queue configuration capped at 65,536 entries. At the limit fail with Backpressure and close. Cost: unusually long sessions must reconnect explicitly.
Ruling: Task 6 live abnormal termination scenario deferred because public API intentionally does not expose raw transport/process controls; offline fake covers crash and reaping. Cost: a future live acceptance run is incomplete without that scenario.
Ruling: Existing index was populated by external activity during this session. Do not stage, unstage or commit these pre-existing files. Cost: implementation remains uncommitted.

Regression fixes before final review: null success ACK accepted; trailing events drained before terminal publication; command-queue Backpressure cached. Each reproduced RED then passed GREEN.

Final review: independent reviewer found 2 P1 and 2 P2 defects; no minors. Single consolidated fix pass completed.
Final: fixed adapter concurrency — public caller with commands().interrupt() + next_event() failed to compile before split handle, compiled afterward; delayed_ack_allows_concurrent_output_beyond_queue_capacity passed (128 events, capacity 16).
Final: fixed command starvation — queued_interrupt_is_serviced_before_full_frame_backlog RED (1000 frames first) → GREEN after 32-frame budget, deadline priority, bounded pre-approval cancellation drain.
Final: fixed Host approval ID consumption — sdk_preflight_failure_preserves_host_approval_for_retry RED StaleApproval → GREEN; cancellation_keeps_host_id_after_rejected_late_answer RED lost cancellation mapping → GREEN.
Final: fixed verifier descendants — two offline supervisor tests RED missing helper → GREEN; timeout and normal leader exit clean children in distinct process groups within the supervised session.
Ruling: POSIX-session supervisor excludes descendants intentionally escaping via setsid; SDK owns its process group, not hostile daemonized processes. Cost: escaped descendants would require stronger platform containment before claiming that support.

Task 6: offline checks complete; real CLI acceptance deliberately not run. cargo fmt --all --check passed; cargo test --workspace 39/39 + 6 ignored; cargo test -p claude-code-sdk --features test-support 31/31 + 6 ignored; both strict clippy commands passed; normal cargo build --release --locked passed; Python supervisor 2/2 passed. Tests and CLI compatibility are separate evidence levels.

Commit follow-up: user explicitly authorized committing. Verified main contains initial commit 48f053b; attached the previously unborn codex/claude-rust-control branch to that baseline without touching worktree/index contents. Scoped implementation commit excludes concurrent iOS selection changes in README.md, remote-agent-host.md and src/protocol/README.md. Prior no-commit rulings describe the earlier implementation phase and are superseded by this authorization.
