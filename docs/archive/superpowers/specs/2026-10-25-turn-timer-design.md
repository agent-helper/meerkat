# 会话计时：Host 提供本轮开始时间（第一步：Meerkat 自己运行的会话）

日期：2026-10-25。状态：设计待审。涉及仓库：`meerkat-desktop`（记录时间、协议字段）、`meerkat-ios`（显示）。

## 背景

手机上的「正在思考」只有文字，等了多久、是不是卡住了看不出来。ChatGPT 和 Claude 的移动端在思考提示旁边附计时，等得久了还会换文案。

计时的起点必须由 Host 给出。手机自己从「看到在运行」开始数，中途上线、重开页面、App 重启都会让数字偏小，而且偏小得不明显，比没有数字更糟。

调研结论（2026-10-25，读代码、二进制和本机文件得出）：

| 来源 | 本轮开始时间 | 等待开始时间 |
|---|---|---|
| Claude stream-json（Meerkat 自己运行） | 没有，只在轮次结束时给 `duration_ms` | 没有 |
| Codex app-server（stdio 与 daemon） | `turn/started` 的 `params.turn.startedAt`，unix 秒，可空；加入运行中的 thread 时，`thread/resume` 结果最后一个 turn 的 `startedAt` | `item/commandExecution/requestApproval`、`item/fileChange/requestApproval` 带 `startedAtMs`；提问（`requestUserInput`）没有 |
| 终端里的 Claude（第二步） | 从 JSONL 每条记录的 `timestamp` 推算 | registry `~/.claude/sessions/<pid>.json` 在 `status == "waiting"` 时，`statusUpdatedAt` 即等待开始 |
| 别的进程持有的 Codex（第二步） | rollout 中 `event_msg/task_started` 的 `payload.started_at`，或 `thread/turns/list` | 没有 |

Host 目前一个时间都没读：`Event::Followed`（`crates/codex-app-server/src/wire.rs:107`）不带时间，`turn/started` 只当普通消息处理。

## 目标

1. Meerkat 自己运行的会话（Claude stdio、Codex stdio 与 daemon）在 conversation 快照和会话列表中带上本轮开始时间与本次等待开始时间。
2. 手机显示「正在思考 · 12s」「等待审批 · 2m 10s」。手机中途上线、重开页面、App 重启后数字仍然准确，且在本地每秒走表。
3. 运行时间长时换文案。

## 非目标

- 终端里的 Claude、别的进程持有的 Codex thread、只读历史会话的计时，放到第二步（见文末）。
- 等待动画的图标：用户决定暂时不动，扫光照旧。
- 会话列表行显示计时：字段会随 `states` 进入列表数据，但列表界面这次不改。
- 「正在停止」计时。

## 反目标（能跑也算失败）

- 手机在没有 Host 时间时自己计时，冒充真实耗时。拿不到时间就只显示文字，不显示数字。
- 计时字段让 catalog 每次发布都不同，导致运行中的会话不停推送更新。所以协议里不发「已过去多少毫秒」。
- Mac 与 iPhone 的时钟差直接显示出来，比如出现负数，或者数字在两次刷新之间大幅跳动。
- 为了计时改动 busy、审批、队列、发送的任何现有行为。

## 已定的做法

标「我的选择」的是写设计时定的，审阅时可以推翻；其余是讨论中用户确认的方向（Host 提供时间；先做 Meerkat 自己运行的会话，终端会话第二步）。

### 起点的定义

- **本轮开始 = 消息发出的时刻**，即 `Conversation::prompt`（`src/agent_chat.rs:1451`，与 `busy = true` 同一处）。不论消息来自桌面还是手机，也不论 Claude 还是 Codex。这个时间包括 agent 进程启动和加入会话的时间。
  我的选择：和 ChatGPT、Claude 应用一样从按下发送算起。不在 Codex `turn/started` 到达后改用 `startedAt`：它只精确到秒，也不含启动时间，替换会让手机上的数字往回跳。
- **跟随别的客户端发起的 Codex 轮次**（`follow()`，`src/agent_chat.rs:1428`，即 daemon 上由 TUI 等发起的轮次）：用该轮的 `startedAt`（秒换算成毫秒）。来源有两个：
  - 轮次进行中收到的 `turn/started` 里的 `params.turn.startedAt`；
  - 加入时轮次已在运行，取 `thread/resume` 结果中最后一个 `inProgress` turn 的 `startedAt`（`crates/codex-app-server/src/session.rs:316-335` 已经在这里找到这个 turn 并调用 `follow`）。

  因此 `Event::Followed` 和 `ProviderEvent::TurnFollowed` 需要带上这个时间。拿不到（字段为空）时发 `null`，手机不显示数字。我的选择：不用 `follow()` 被调用的时刻充当估计值。

  daemon 上还有第三种进入跟随的情况：没有先收到 `turn/started`，就直接收到审批请求或 `turn/completed`。这种情况拿不到开始时间，同样发 `null`。
- **排队消息**在上一轮结束后才发出（`send_after_turn` → `prompt`），这时重新计时。
- **一轮结束**（`busy` 变为 false 的所有路径：TurnResult、`end`、`unsend`、`defer`、Closed）后，快照里的 `running_since_ms` 为 `null`。
  我的选择：只在 `busy` 为真时输出这个时间，不在每个出口单独清理。前提是所有把 `busy` 设为真的地方都会记下时间；生产代码里目前只有 `prompt` 和 `follow` 两处。
- **等待开始 = 每条待处理请求进入 `approvals` 的时刻**（`ProviderEvent::ApprovalRequested`，`src/agent_chat.rs:1094-1105`）。Codex 审批请求带 `startedAtMs` 时用它，否则用收到的时刻。
  - 审批提交失败后请求会被放回（`Update::ApprovalFailed`，`src/agent_chat.rs:914-922`），这时要保留原来的时间。所以时间按 `ApprovalId` 记，不跟着 `approvals` 列表的进出变。
  - 请求被移除时（Cancelled、Resolved、TurnResult 或 `end` 清空列表）一并删除对应的时间。
- **`waiting_since_ms`** = 当前所有待处理请求中最早的时间，包括审批和提问；没有待处理请求时为 `null`。
  Codex daemon 的 `waitingOnApproval` 状态（`owned_control_states` 中的 approval、input）如果没有对应的请求，就不给时间。

### 协议（Host → 手机）

- `states.running_since_ms`：本轮开始时间，unix 毫秒，以 Mac 时钟为准；不在运行时为 `null`。
- `states.waiting_since_ms`：本次等待开始时间，取值规则同上。
- 每条待处理请求自己的时间只记在 Host 内部，用来算 `waiting_since_ms`，这次不随 `pending[]` 发给手机。我的选择：手机这次只显示整体的等待时长，不发一个没人读的字段；以后审批卡片要显示「已等待多久」时再加。
- 回复外壳（`type: "bridge"` 那一层 HostMessage）加 `host_now_ms`，即发出这一帧时 Mac 的时钟。
  放在外壳而不放进 result，是因为 catalog 的结果来自缓存的发布，`remote_receipts` 也会重放存下的回复（`src/state_control.rs:37-43`），result 里的「现在」会过时。
- 会话列表不用另外改：catalog `Summary.states` 直接取自 `owned_control_states`（`src/state.rs:624-627`），两个字段会自动进入列表。字段值在一轮之内不变，所以不会增加推送（catalog 按条目是否相等决定是否推送，`src/remote/catalog.rs:302-356`）。
- 兼容：旧版手机会忽略这些未知字段；旧版 Host 没有这些字段时，手机只显示文字。

### 手机

- **时钟差**：每收到一个带 `host_now_ms` 的回复，就算一次 `offset = host_now_ms − 本机收到时刻`，用最近一次的结果。误差大约是一次单程网络延迟。我的选择：不做平滑。
- **显示的时长** = `max(0, 本机现在 + offset − since)`。在本地每秒刷新；页面不在前台时不刷新（沿用现有的 `scenePhase` 判断）。
- **格式**：不到 1 分钟显示「12s」，不到 1 小时显示「1m 05s」，1 小时以上显示「1h 02m」。数字用等宽字体，扫光只作用于状态文字，不扫数字。
- **文案**（我的选择，用户可改）：
  - 正在运行：30 秒内「正在思考」，30 秒到 2 分钟「仍在思考」，2 分钟以上「耗时较长 · 任务在电脑上继续运行」，后面都接时长；
  - 等待：「等待审批」或「等待处理」加时长，不分档；
  - 正在停止：不计时。
- **读屏**：不能逐秒播报，具体做法由实现者决定。
- **显示位置**：`ConversationActivityView` 有两个真实调用处，都要加计时：`LiveSessionsView.swift`（打开已有会话）和 `SessionComposerSheet.swift:192`（新建会话后的对话）。`ConversationView` 是本地演示，不加。

## 约束

- iOS 的 UI 只在 iPhone 真机上验收（`meerkat-ios/AGENTS.md`）。
- 写本设计时，`meerkat-ios` 的 `Meerkat/Features/Conversation/LiveSessionsView.swift` 有另一会话未提交的改动，而计时要改它调用 `ConversationActivityView` 的地方。动手前先确认那份改动已经提交。

## 留给实现者

- Rust 侧字段放在哪、叫什么，例如 `Conversation` 上加 `running_since: Option<SystemTime>` 和按 `ApprovalId` 记录的时间表。
- `startedAt` 如何从 `crates/codex-app-server` 传到 `agent_chat`。
- `host_now_ms` 加到 HostMessage 的哪个变体，以及 iOS `Messages.swift` / `ConnectionController` 怎么解出来、`offset` 存在哪里。
- `ConversationActivityView` 怎么拿到 `since` 和 `offset`。
- 测试：
  - Host（`src/state_control_tests.rs`）：字段在发送、跟随、结束、审批放回、请求移除时的取值；重放存下的回复时，外壳上的 `host_now_ms` 是发送时刻的新值（快照本身本来就是旧的，不在此列）；
  - Codex 跟随：用 fake daemon 发带 `startedAt` 的 `turn/started`，以及 `thread/resume` 中正在运行的轮次；
  - iOS（MeerkatKit）：时长格式、文案分档、offset 计算、没有 `since` 时不显示数字。

## 第二步（不在本次范围）

- **终端里的 Claude**：读 registry 的 `waiting` 与 `statusUpdatedAt` 得到准确的等待开始时间；本轮开始从 JSONL 推算。
  顺带修正现有问题：`src/host/live.rs:126` 只认 `busy`，终端里正在等审批的会话目前显示为「没在运行」。
  注意：`statusUpdatedAt` 在每次审批后都会重置，`busy` 在后台 agent 收尾时也会保持；同一 Claude 会话在两个进程里时取最早的时间。
  **已实现（2026-10-26，`src/host/live.rs`）**：本轮开始取 JSONL 中最新 `promptId` 的第一条 user 记录的 `timestamp`。同一轮的 prompt、tool_result 都带同一个 `promptId`，不随审批重置；开启一轮的可以是 human、`task-notification` 或 `peer`。最后一条相关记录是 `system/turn_duration` 时视为上一轮已结束、新 prompt 尚未写入，发 `null`。等待开始取 `status == "waiting"` 时的 `statusUpdatedAt`；等待中的终端会话在列表里为 `NeedsInput`。iOS 无需改动。
- **别的进程持有的 Codex**：读 rollout 的 `task_started.started_at`，或调用 `thread/turns/list`。
  **已实现（2026-10-26，`src/host/live.rs`）**：判断是否在运行时本来就要倒着读 rollout，找到最后一个 `task_started` 时顺带取它的 `started_at`（unix 秒），不另读文件；daemon 上由别的客户端运行的 thread 也在其中，因为 daemon 持有它们的写锁。rollout 里没有审批事件，所以 `waiting_since_ms` 仍为 `null`。
- **Host 重启**：Meerkat 自己运行的进程推测会随 Host 一起退出（未验证）；daemon 上跟随的轮次重新加入时，从 `thread/resume` 取回时间。
