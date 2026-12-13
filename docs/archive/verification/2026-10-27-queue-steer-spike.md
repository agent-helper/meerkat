# 排队与引导：Agent 实测

日期：2026-10-27。对应设计：[消息排队与引导](../superpowers/specs/2026-10-27-message-queue-steer-design.md)。
脚本在会话 scratchpad，未入库；临时项目目录与会话文件已删除，Codex 测试线程已 `thread/delete`。

## Claude Code 2.1.310（stream-json，`--model haiku`，`--setting-sources= --strict-mcp-config`）

每条写入的 user 消息都带自定的 `uuid`；CLI 以它为 `command_uuid` 报告 `command_lifecycle`（顶层 `type`，不是 `system` 子类型）：`queued` → `started` → `completed` / `cancelled`。

| 场景 | 结果 |
|---|---|
| 工具运行中写入 u2，之后还有工具调用 | u2 立即 `queued`；在下一个 `tool_result` 之后 `started`，随后的 `system/status requesting` 的 `user_message_uuids` 为 `[u1, u2]`；模型用上了 u2（回答 Blue）。只有一个 `result`：`user_message_uuids [u1, u2]`、`queued_turn_count 0`。stdout 不回显 u2 的正文 |
| 模型写最终回复时写入 u2，之后不再调用工具 | 第一个 `result` 只列 `[u1]`，`queued_turn_count` **仍为 0**；紧接着 u2 `started`，CLI 自己开下一轮，第二个 `result` 列 `[u2]` |
| 写入 u2 后 `interrupt`（不带 `cancel_queued`） | 回答 `{"still_queued":[u2]}`；u1 那轮 `aborted_tools` 结束后，**u2 自己开了一轮并得到回答**（MANGO） |
| 写入 u2 后 `interrupt` 带 `cancel_queued: true` | u2 立即 `command_lifecycle cancelled`；回答 `{"still_queued":[],"cancelled":[u2]}`；u1 那轮结束后不再有轮次 |
| 后台 shell 完成后 CLI 自己唤醒 | 第一轮 `result` 后：`system/task_updated`、`system/task_notification`、`system/background_tasks_changed`，然后 `system/status requesting`（**没有** `user_message_uuids`），`stream_event message_start`，最后 `result` 的 `user_message_uuids` 为 null。期间没有 `command_lifecycle` |

会话文件：并入当前轮的 u2 记为 `{"type":"attachment","attachment":{"type":"queued_command","prompt":"The color is blue.","source_uuid":"<u2>","commandMode":"prompt",...}}`，位于它并入处的 `tool_result` 之后；前后各有 `queue-operation` 行（enqueue / remove）。没有 `origin` 字段。

`system/init` 的 `capabilities` 列出 `interrupt_cancel_queued_v1`、`msg_lifecycle_v1` 等。

结论：
- 运行中写入就是引导，并入时机是下一个工具结果之后，否则成为紧接着的下一轮。
- `queued_turn_count` 不能用来判断还有没有后续轮，要按自己写入的 uuid 跟踪：`result.user_message_uuids` 列出的、`command_lifecycle` `completed` / `cancelled` 的都已了结，其余仍待执行。
- 停止必须带 `cancel_queued: true`，否则已引导、未并入的消息会在停止后自己跑起来。
- CLI 自起的轮次以「空闲时出现 `system/status requesting`」开始，以 `result` 结束。

## Codex 0.164.0（`codex app-server` stdio，`approvalPolicy: never`，`sandbox: read-only`）

| 场景 | 结果 |
|---|---|
| 命令运行中 `turn/steer {expectedTurnId: 当前轮}` | 立即回 `{"turnId": 当前轮}`；同一轮内立刻出现 `item/started` / `item/completed` `userMessage`（引导的正文）；模型用上了（回答 blue）。只有一个 `turn/completed` |
| `expectedTurnId` 不符 | JSON-RPC error `-32600`：`expected active turn id \`not-a-turn\` but found \`<当前轮>\`` |
| 没有轮在跑 | `-32600`：`no active turn to steer` |
| `thread/read` | 同一轮的 items：`userMessage`（原提问）、`agentMessage`、`userMessage`（引导）、`agentMessage` |

未测（已在下文「实现后补测」补上，compact 轮除外）：review / compact 轮中引导，带图片的引导，共享 daemon 跟随轮上的引导。

## 实现后补测（2026-10-27，Claude Code 2.1.310 / Codex 0.164.0）

实现完成后用真实 Agent 补测。脚本在会话 scratchpad，未入库。Claude 同上（`--model haiku`，`--setting-sources= --strict-mcp-config`，临时目录为 cwd，`env -u CLAUDECODE -u CLAUDE_CODE_ENTRYPOINT`）；Codex 用独立的 `codex app-server`（stdio），`approvalPolicy: never`、`sandbox: read-only`。测试图是 64×64 纯红 PNG（178 bytes）。

| 场景 | 结果 |
|---|---|
| Claude 图片引导：`sleep 6` 运行中写入 u2 = `[{"type":"image","source":{"type":"base64","media_type":"image/png","data":…}},{"type":"text",…}]`，之后还有一个工具调用 | 与纯文字引导一致：u2 立即 `queued`，在 `tool_result` 之后 `started`，`system/status requesting` 的 `user_message_uuids` 为 `[u1, u2]`；模型回答 `Red.`，即看到了图片。`result` 只有一个，`queued_turn_count 0`；u2 随后 `completed` |
| Codex 图片引导：命令运行中 `turn/steer {input: [{"type":"localImage","path":…}, {"type":"text",…,"text_elements":[]}], expectedTurnId}` | 立即回 `{"turnId": 当前轮}`；同一轮内出现 `userMessage`（`localImage` + `text`）；模型回答 `Red`。`thread/read` 中该轮的 items 为 `userMessage`、`agentMessage`、`userMessage`（带图）、`agentMessage`。`image` data URL 形式未另测 |
| Codex review 轮中引导：`review/start {threadId, target: {"type":"custom",…}, delivery: "inline"}`，然后 `turn/steer` | 见下文 |
| Codex 共享 daemon 跟随轮：两个客户端连同一个已在运行的 daemon，A 起轮，B `thread/resume` 后 `turn/steer` | B 的 `turn/steer` 成功（`{"turnId": A 的轮}`），同一轮并入，模型回答 `blue`；`thread/read` 中该轮 items 为 `userMessage`、`agentMessage`、`userMessage`（引导）、`agentMessage`。详见下文 |
| Claude 停止 CLI 自起的轮：后台任务完成后 CLI 自己开轮，轮在跑时 `interrupt` 带 `cancel_queued: true`（Claude Code 2.1.311） | 轮以一个 `result` 结束：`error_during_execution`、`is_error: true`、`user_message_uuids: null`，`terminal_reason` 为 `aborted_tools` 或 `aborted_streaming`；之后不再有轮。详见下文 |

### Codex review 轮

`review/start` 的回复里 `turn.id` 是**根轮** id（`rootTurnId` 为 null）。随后 `turn/started` 报告的是另一个**子轮** id，其 `rootTurnId` 指向根轮。review 还会在磁盘上建一个 `source: {"subagent": "review"}` 的独立线程（rollout）。

| `expectedTurnId` | 结果 |
|---|---|
| 子轮（`turn/started` 里的 id） | `-32600`：`expected active turn id \`<子轮>\` but found \`<根轮>\`` |
| 根轮（`review/start` 回复里的 id） | `-32600`，`message` 为 `cannot steer a review turn`，`data` 为 `{"message":"cannot steer a review turn","codexErrorInfo":{"activeTurnNotSteerable":{"turnKind":"review"}},"additionalDetails":null,"misalignment":null}` |

结论：
- 错误形态与协议一致：JSON-RPC error `-32600`，`error.data.codexErrorInfo.activeTurnNotSteerable.turnKind` 为 `"review"`，`message` 为 `cannot steer a review turn`。meerkat 带回 Agent 原话即可。
- review 里「当前活动轮」是 `review/start` 回复里的根轮，不是 `turn/started` 的子轮；用子轮 id 只会得到 id 不符的错误。meerkat 若在 review 轮里引导，两种 id 都只会失败，消息回队列并带原话，不影响。
- 与 steer 相反，`turn/interrupt` 用子轮 id 成功（回 `{}`，随后根轮 `turn/completed` 为 `interrupted`），用根轮 id 则回 id 不符（`found` 子轮）。review 与 compact 都属不可引导的轮；compact 轮未另测（预期是同一个 `activeTurnNotSteerable {turnKind}` 分支）。

### Codex 共享 daemon 跟随轮

- 前提：`codex app-server daemon version`（只读）报告 daemon 已在运行（`backend: pid`，socket `~/.codex/app-server-control/app-server-control.sock`）。全程没有 start / stop / restart，也没有碰用户已有的线程。
- 做法：`codex app-server proxy` 只转发字节，且对端要求 WebSocket 握手，直接喂 JSON-RPC 行会断管；改为脚本里自己连 unix socket 做 WebSocket 升级（HTTP `101 Switching Protocols`），两个连接 A、B 各自 `initialize`。A `thread/start` + `turn/start`（`sleep 8` 后再 `echo second`）；命令开始后 B 对同一线程 `thread/resume`；B 发 `turn/steer {expectedTurnId: A 的轮}`。
- 结果：见上表。注意 B 必须在线程至少有过一轮之后才能 `thread/resume`：空线程上 B 的 `thread/resume` 回 `no rollout found for thread id …`，此时 `turn/steer` 回 `no active turn to steer`。

### Claude 停止 CLI 自起的轮

设计里这一点标为需要实测确认。脚本由 spike 的 `self_started` 场景改成：u1 让 Claude 用 Bash 在后台跑 `sleep 5 && echo bg-finished`、立即回复 `started` 结束本轮，并要求它得知后台完成后先在前台跑一条长命令再回复。第一轮 `result` 之后出现 `system/status requesting` 且**没有** `user_message_uuids`，即 CLI 自起的轮在跑（与上文一致：之前是 `system/task_updated`、`task_notification`、`background_tasks_changed`、`system/init`）；等它发出 `tool_use` 后 1.5 s 写入 `{"subtype":"interrupt","cancel_queued":true}`，之后再观察 10 s。Claude Code 2.1.311，跑了两次：

| 停止时自起轮在做什么 | 停止后的帧 |
|---|---|
| 前台 `sleep 20 && echo slept` 运行中 | 控制回答 `{"still_queued":[],"cancelled":[]}`；`user` `tool_result`（用户不让继续）、`user` 文本 `[Request interrupted by user for tool use]`；`result`：`subtype: error_during_execution`、`is_error: true`、`num_turns: 3`、`queued_turn_count: 0`、`user_message_uuids: null`、`terminal_reason: aborted_tools`、`result: ""` |
| 模型流式输出中（它先调的 `sleep 25` 被 CLI 自己拦下：`Blocked: standalone sleep 25. …`，于是发起下一次请求） | 控制回答同上；`user` 文本 `[Request interrupted by user]`；`result` 同上，`terminal_reason: aborted_streaming` |

两次都在控制回答后 10 ms 内收到 `result`，此后 10 s 没有新轮，也没有 `command_lifecycle`。

结论：
- CLI 自起的轮能用同一个 `interrupt`（`cancel_queued: true`）停下，以 `result` 结束，不需要另外的处理。`terminal_reason` 与 meerkat 自己的轮被停时相同（`aborted_tools` / `aborted_streaming`），meerkat 按「已停止」处理，不显示为错误。
- 这个 `result` 的 `user_message_uuids` 为 null，不会了结 meerkat 写入的任何消息；SDK 在没有未了结消息时以它结束这一轮（`busy` 复位），与 SDK 测试里假 CLI 的 `self-start-stop` 一致（假 CLI 不带 `terminal_reason`）。
- `cancelled` 为空：这一轮里没有被引导、未并入的消息时，停止不撤回任何东西。

### 清理

- Claude：已删除 `~/.claude/projects/` 下本次临时目录对应的会话文件夹。「停止 CLI 自起的轮」两次运行各建了一个会话（临时 cwd 在会话 scratchpad），两个会话文件夹均已删除，CLI 为后台任务在 `/private/tmp/claude-501/` 下建的输出目录也已删除。
- Codex：所有线程均已 `thread/delete`，包括 review 产生的 3 个 `subagent: review` 子线程（它们不随父线程删除，是另外找到磁盘上的 rollout 后逐个 `thread/delete` 的）。`~/.codex/sessions` 下已无本次临时目录的 rollout。提示：真实 review 轮会留下独立的子线程，meerkat 若要清理 review 测试数据需要一并处理。
- 临时项目目录在 scratchpad，不在仓库内。
