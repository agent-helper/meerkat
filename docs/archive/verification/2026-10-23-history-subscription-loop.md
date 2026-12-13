# History subscription feedback loop — 2026-10-23

## Root cause

The phone's catalog subscription correctly reads again after an invalidation. Desktop's
HistoryWatch treated unchanged SQLite writes and extensionless runtime directories as
history changes. Each history scan started a short-lived Codex app-server; its startup
and SQLite side effects could therefore schedule the next history scan. The 75 ms
batching window limited the frequency but did not break the feedback loop.

An isolated real Codex app-server probe reproduced write notifications for state_5.sqlite
and its WAL on a subsequent startup while both files retained exactly the same byte
fingerprints. No phone polling was required to cause these notifications.

## Change

- Seed state database/WAL content fingerprints before the initial scan.
- Coalesce database paths and fingerprint them on the existing event-driven worker;
  notify subscribers only if bytes changed. Unreadable files conservatively invalidate.
- Exclude extensionless runtime shims and temporary directories. Keep root/ancestor
  creation/removal and sessions, archived_sessions, and projects topology changes.
- Preserve conservative rescan handling, the existing trailing batch, and real JSONL
  and database write notifications. No periodic polling or mobile throttling was added.

## Validation

- The new scanning_side_effects_do_not_schedule_another_scan regression failed on
  the old implementation, then passed after the fix. It covers unchanged DB/WAL
  rewrites, runtime temporary directories, a real WAL change, and new JSONL history.
- All four HistoryWatch tests pass.
- cargo test: 658 passed, 17 ignored, 0 failed.
- cargo fmt --check and cargo clippy --all-targets -- -D warnings pass.
- A real Codex app-server with an isolated temporary CODEX_HOME lists successfully,
  settles after the initial watched scan, refreshes after a session_index.jsonl write,
  and settles again. Each quiet observation lasted three seconds.
- Independent read-only code review found no substantive issue.

The isolated probe validates the native scan/watch boundary. It does not claim a full
phone UI acceptance pass or Windows runtime validation. The iOS Debug pairing work is
separate and does not form part of this desktop fix.
