# Claude control protocol baseline

Source: fixed Python SDK commit c10b52c674e5c709c7263544b38e8a5dad10e01d; see crate UPSTREAM.md and license.

- `_internal/query.py:initialize`: `{type:"control_request",request_id,request:{subtype:"initialize",hooks:null}}`.
- `client.py:query`: `{type:"user",message:{role:"user",content:text},parent_tool_use_id:null,session_id:"default"}`. Native init supplies the real session ID; resume is a CLI option, not session-file rewriting.
- `query.py:_send_control_request`: register pending before write; response is `{type:"control_response",response:{subtype:"success",request_id,response:{...}}}` or subtype error with error string.
- `query.py:_handle_control_request`: CLI `{type:"control_request",request_id,request:{subtype:"can_use_tool",tool_name,input,...}}`; allow response payload `{behavior:"allow",updatedInput:original}`; deny `{behavior:"deny",message}`.
- `query.py:_read_messages`: `{type:"control_cancel_request",request_id}` cancels callback and sends no response. Process generation plus request ID protects against stale approval replies.
- `query.py:interrupt`: control request subtype interrupt; ACK is not turn completion.
- `types.py:_configure_can_use_tool` injects permission_prompt_tool_name="stdio"; transport argv must include `--permission-prompt-tool stdio`.
- `transport/subprocess_cli.py`: stream-json input/output, verbose, optional model/resume; local policy adds default permission mode, empty setting sources, strict MCP config, isolated CLAUDE_CONFIG_DIR, explicit environment.
- `query.py:_track_task_lifecycle`: result ends a turn, session_state_changed and system task_started/task_notification carry independent background lifecycle. Preserve raw events without asserting aggregate completion.

Offline verification: fragmented Unicode, bounded framing, routing/deadlines, one-shot approvals/cancel/generation, persistent two-turn process, interruption during approval, output/stderr flood, consumer drop, canceled close, exit/reaping. CLI versions remain unverified. AskUserQuestion explicitly unsupported; allowing its tool permission does not constitute answering it.
