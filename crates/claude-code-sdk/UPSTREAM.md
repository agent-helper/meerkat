# Upstream provenance

Behavior reference: [anthropics/claude-agent-sdk-python 0.2.167](https://github.com/anthropics/claude-agent-sdk-python/tree/c10b52c674e5c709c7263544b38e8a5dad10e01d), commit `c10b52c674e5c709c7263544b38e8a5dad10e01d`.
MIT copyright Anthropic, PBC (2025); full notice in LICENSE-MIT-UPSTREAM.
Rust is a minimal behavior port, not a fork or full SDK parity.

| Python source | Rust module |
|---|---|
| types.py, _errors.py | options, error, wire, events |
| _internal/transport/subprocess_cli.py | command, codec, process |
| _internal/query.py | control, approval, session |
| client.py, _internal/message_parser.py | client, events |
| tests/test_transport.py | tests/codec.rs, process.rs |
| tests/test_query.py | tests/control.rs, lifecycle.rs |
| tests/test_tool_callbacks.py | tests/approvals.rs, client.rs |
| tests/test_streaming_client.py | tests/client.rs |

Local differences: env is cleared then explicit allowlist applied; fixed default permission mode; no setting sources and strict MCP config; no runtime installation/version compatibility claim; bounded buffers, deadlines, deny-on-expiry; no hooks, attachments, in-process MCP, session-file manipulation, permission mutation, or AskUserQuestion. Explicit resume ID only. Session result does not close stdin. Unknown data events preserved; malformed envelopes fail. Unsupported controls receive correlated errors.

| Platform | CLI version | Runtime verification |
|---|---|---|
| macOS arm64 | none | unverified, offline tests only |
| Windows | 2.1.302 | isolated initialize/close and native fake-CLI protocol tests; model turns unverified |

Implementation verification: 31 offline SDK tests passed, six live scenarios remain ignored. No real CLI invoked. Independent review fixes include bounded scheduling, concurrent adapter commands, retry-safe Host approval IDs, and verifier session cleanup. Exact commands and platform evidence: [results](../../docs/archive/verification/claude-control-results.md).

Resource policy: concurrent approvals bounded by queued_events; replay IDs bounded to 65,536 entries / 1 MiB bytes; queue capacities at most 65,536. Exhaustion closes with Backpressure. stderr tail stays private and is discarded after cleanup; no raw payload diagnostics are logged. Windows native `.exe` launch uses a kill-on-close Job Object, assigned before the child is resumed. See [Windows verification](../../docs/archive/verification/2026-10-21-windows-agent-runtime.md).
