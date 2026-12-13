# Task list data for clients

The task list an Agent keeps of its work: Claude Code's task tools (`TaskCreate`,
`TaskUpdate`, `TodoWrite`), Claude Desktop's `update_plan`, and Codex's `update_plan`.
The Host reads it from the session's history and live events; the design is in
[the task list design](../archive/superpowers/specs/2026-10-30-agent-task-list-design.md).

Both `catalog detail` (`DetailResult.plan`) and owned `conversation` replies
(`Snapshot.plan`) carry `optional Plan plan`, in
[`conversation.proto`](../../proto/meerkat/v1/conversation.proto). Shown as JSON:

```json
{
  "steps": [
    {"text": "Read the plan", "status": "PLAN_STATUS_COMPLETED"},
    {"text": "Build the card", "status": "PLAN_STATUS_IN_PROGRESS"},
    {"text": "Ship it", "status": "PLAN_STATUS_PENDING"}
  ]
}
```

or absent. Like `subagents`, it is a full replacement on every reply, independent of
message pagination and `since`; clients must update it even when `messages` is empty,
and clear it when a reply has none. At most 50 steps; each `text` at most 200
characters, its whitespace collapsed. Statuses (`PlanStatus`): `PLAN_STATUS_PENDING`,
`PLAN_STATUS_IN_PROGRESS`, `PLAN_STATUS_COMPLETED`; clients treat any other value as
pending.

The Host decides whether it shows; clients draw it under the last message whenever it
is present. It is absent when:

- the Agent kept no list, or the user sent a prompt since it last changed (the list may
  be about something else; it returns when the Agent changes it again). What wakes the
  Agent without the user, such as a background agent finishing, is no prompt;
- no turn runs and no process runs the session;
- no turn runs and the list is done: every step completed; or, while no background agent
  runs, only the last one left in progress, or Claude Desktop's `wrap_up` called after
  the list last changed.

A failed call (an error result, `TaskUpdate` with `success: false`) changes nothing.
Sessions meerkat starts have the tools enabled: Claude Code with
`CLAUDE_CODE_ENABLE_TODO_TOOLS=1` (unless the user's environment sets it), Codex on
meerkat's own app-server with `tools.update_plan.enabled` in the thread `config`. A
thread on the shared Codex daemon takes no override of meerkat's and follows the user's
`config.toml`.
