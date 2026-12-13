# Subagent data for clients

Claude native history and Host-owned SDK sessions expose subagent metadata. Codex
subagent activity is not implemented in this version. No child transcript, stop
operation, or record-view capability is promised by this data.

Both `catalog detail` and owned `conversation` replies include `subagents`:

```json
{
  "items": [{
    "tool_use_id": "tool-call-id",
    "agent_id": "native-agent-id",
    "title": "Review changes",
    "agent_type": "reviewer",
    "background": true,
    "status": "completed",
    "started_at_ms": 1792972800000,
    "duration_ms": 55000,
    "total_tokens": 7400,
    "tool_count": 10,
    "summary": "Review done"
  }],
  "total": 1,
  "truncated": false
}
```

This is a full replacement on every reply, independent of message pagination and
`since`; clients must update it even when `messages` is empty. At most 100 items
and 16 KiB of serialized items are returned. Running tasks come first, followed
by newest finished tasks. `total` counts all known tasks; `truncated` means items
were omitted. Missing metrics and other unavailable fields are `null`, not zero.
Do not infer a live elapsed time when `started_at_ms` is absent. A running task's
elapsed time counts from `started_at_ms` (Unix milliseconds on the Host's clock); its `duration_ms` is only
the last progress report.

With `detail.activity: true`, the activity step `kind: "subagent"` contains the
same fields, placed where the Agent/Task invocation occurred. Later events update
that original step; a launch and its completion count as one task. Existing row
version tags and conversation update subscriptions include those changes.

Statuses: `unknown`, `running`, `completed`, `failed`, `stopped`. These are the last
reported states: a missing completion event (for example after a process crash)
may leave `running` in history. The Host reports `running` only while a process runs
the session (meerkat's worker, or another process continuing it); without one, such a
task is `unknown`, in `subagents` and in activity steps alike, and its other fields stay
as recorded. The main turn finishing does not finish background
agents. `async_launched` remains running; explicit completion/failure/stopping
settles it. Delayed progress cannot resurrect a finished task, but an explicit resume
starts another run of it: a SendMessage result naming `revivedAgentId`/`resumedAgentId`,
or an SDK `task_started` after it finished. The task returns to `running` under its
original `tool_use_id`, `started_at_ms` becomes the resume time, and duration, tokens,
tool count and summary are `null` until the new run reports them. A message queued
for an agent that is still running changes nothing. Each completion names the run it
ends by `tool_use_id` (the Agent call, then each reviving SendMessage call); one that
names an earlier run never settles a resumed run.

Sources are Agent/Task tool calls, native structured tool results and task
notifications (strings or system-prefixed text blocks, including nested usage), and SDK task_started/task_progress/task_notification/task_updated messages.
Claude Code 2.1 launches every Agent call asynchronously and saves its completion as a
`queued_command` attachment with `commandMode: "task-notification"`; its `prompt` is
read like the notification text above. That attachment is saved only when the main
session takes the notification from its queue (seconds, or minutes while it waits on
a long tool call), so the earlier `queue-operation` `enqueue` row's `content` is read
too and a task settles when it finishes.
Ordinary tools and child-session output do not create parent subagent entries.
SDK `tool_use_result` and native `toolUseResult` are both accepted. Later lifecycle
events link by `task_id` when their `tool_use_id` is absent or names no task, as a
resumed run's events name the SendMessage call.
Native agent IDs are opaque display/linking metadata, never paths supplied by a
client. Output-file paths, prompts and child transcript contents are not exposed.

Wire definitions (protobuf, `/v1`): `Subagent`, `Subagents` and `Step` in
[`conversation.proto`](../../proto/meerkat/v1/conversation.proto); `Snapshot` in
[`control.proto`](../../proto/meerkat/v1/control.proto). The JSON above shows the fields.
