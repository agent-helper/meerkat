# Mobile large conversation messages

Desktop and iOS application WebSocket messages now allow 128 MiB. History pages
and active snapshots preserve complete message text, with a serialized page
budget leaving 64 KiB for envelopes. A single message that cannot fit returns
`capacity`. History count pagination and approval full-detail review remain.
Native transcript readers no longer shorten individual messages at 64 KiB;
the overall 128 MiB file read budget remains, and the JSONL line cap is 128 MiB.

Claude Bridge events allow 64 MiB, retained event/command bytes 128 MiB, and
local HTTP requests 128 MiB. Plugin prompt echoes, completions and history keep
full text within these budgets; an oversized newest history row fails explicitly.
Relay outer chunks remain at the negotiated maximum of 64 KiB. The inner
application WebSocket uses the same 128 MiB limit as direct connections.
Large application sends receive longer deadlines; bounded queues remain.

Validation:

- Rust workspace: 753 passed, 24 ignored, 0 failed (`claude-code-sdk/test-support`).
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, diff check passed.
- JS mod boundary tests: 15 passed, including oversized newest-history failure.
- Direct TLS and Relay inner TLS tests roundtrip more than 1 MiB of Unicode
  message text. The Relay test uses 113/257-byte tunnel chunks.
- Swift: 198 executed, 8 skipped; all new large-message tests pass. Two existing
  tests still fail (three assertions):
  `CatalogProjectTests.testRefreshPreservesLoadedWindowsAndProjectOrder` and
  `ConnectionControllerPairingTests.testPairIgnoredWhileConnected`.
  Both failures also reproduced on the original iOS baseline. Focused Bridge/Relay tests: 11 passed.
- iPhone Debug build succeeded; installed and launched `com.meerkat.ios` on the
  connected physical iPhone. Existing unrelated iOS photo edits were preserved.

No physical-device transfer of a maximum-size message was performed. The running
Desktop process must use the new Host build for its increased limits to apply.
