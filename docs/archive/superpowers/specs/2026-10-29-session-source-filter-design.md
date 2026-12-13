# 外部会话来源开关设计

日期：2026-10-29。历史设计。2026-11-12 确认使用 client 本地偏好，包括总开关和按 Agent、CLI / Desktop 切换。Host 按请求和订阅的条件过滤。现行接口见 [Host 协议](../../../../crates/meerkat-host/src/protocol/README.md)。

## 背景

Meerkat 的会话列表里有两类会话：

- **自己的会话**：Meerkat 创建或接手的会话，可以随意对话、控制。
- **外部会话**：Claude Code CLI、Claude Desktop、Codex CLI、Codex Desktop（ChatGPT.app）创建的会话。运行中只能只读查看，不能回复或控制，要处理只能 Fork 一个新会话。

两类会话混在同一个列表、同一套运行状态和提醒里，且现在无法按来源过滤，外部会话会干扰用户使用自己的会话。之后独立部署的 Host CLI（`host/`，尚未实现）也需要让用户决定是否关注外部会话。

本设计给 Host 增加按来源的开关，关掉的来源完全不显示；Meerkat 自己的会话不受影响。为此 Host 需要能分辨一个会话是不是 Meerkat 的，本设计同时定下怎么标记、怎么识别。

## 已确认的决定

1. 开关分 4 个来源：Claude CLI、Claude Desktop、Codex CLI、Codex Desktop。
2. 关掉一个来源就是完全不显示：列表、运行状态、提醒、只读查看、手机端都不出现，已结束的历史会话也不出现。
3. 开关的控制源头在 Host；desktop 在 Settings 里提供 UI；手机也能远程读写这些开关。
4. 用逻辑过滤，不停 watcher（原因见「为什么不停 watcher」）。
5. 会话归属按「谁创建的 / 谁接手了」判断，不按「哪个进程在跑它」判断。
6. Meerkat 新建或 Fork 的会话算 Meerkat 创建：Claude 用官方 SDK 的 `tagSession` 方式打 tag，Codex 用原生的 `originator`。
7. Meerkat 接手的会话（在不是自己创建的会话里发出第一条消息）记在 Meerkat 自己的 `session-marks.json`，两个 provider 都不往原生文件里写（方案 A）。
8. 不引入 SQLite，继续用现有的 JSON 文件。
9. 项目分组与新建会话的项目选择改由 Meerkat 自己的项目列表提供（[Meerkat 项目列表](2026-10-29-meerkat-projects-design.md)），项目不会因为它的会话被隐藏而消失。本设计依赖它，建议先实施项目列表。

## 目标、非目标与反目标

**目标**

- Host 能给每个会话判定归属：Meerkat 的，或 4 个外部来源之一。
- 4 个开关持久化在 `host.json`，desktop、手机都能读写，切换立即生效。
- 关掉的来源在 Host 的所有对外出口都不出现。
- Meerkat 新建、Fork 的 Claude 会话写入 tag；接手的会话记入 `session-marks.json`。

**非目标**

- 不停止或缩小任何 watcher，不做按来源的资源优化（可作为以后的优化，见「留给实现者」）。
- 不读 Claude Desktop 自己的索引（`~/Library/Application Support/Claude/claude-code-sessions/`）。
- 不给 Meerkat 的会话做「来源」标签展示（desktop、iOS 上显示「Meerkat / CLI / Desktop」徽标），本设计只做过滤。
- 不补标旧会话：本设计上线前 Meerkat 创建的 Claude 会话没有 tag，按 CLI 来源处理。

**反目标**（技术上能跑但算失败）

- 关掉 CLI 开关后，终端打开 Meerkat 正持有的会话，Meerkat 没有让出进程（`yield_to` 失效），两个进程写同一个 transcript。
- Meerkat 自己的会话（包括终端里继续过的）因为开关被隐藏。
- 改 Claude 会话的 `entrypoint`：设置 `CLAUDE_CODE_ENTRYPOINT` 会让 Meerkat 的会话出现在 Claude 的 `/resume` 里（commit 92174af 有意不设，记为 `sdk-cli`）。
- 往 Claude transcript 写官方 SDK 格式以外的记录，或往 Codex 的 rollout、`state_5.sqlite` 写任何东西。
- 只在部分出口过滤：例如列表里没有了，手机 catalog 或提醒里还在。

## 来源识别

### Claude

transcript 在 `~/.claude/projects/<project>/<id>.jsonl`，CLI 与 Desktop 共用这个目录；运行中登记在 `~/.claude/sessions/<pid>.json`，也共用。两处都有 `entrypoint`：

| `entrypoint` | 含义 | 归类 |
|---|---|---|
| `cli` | 终端里的 Claude Code，包括被 Claude Desktop「导入」的 CLI 会话（导入不改写 entrypoint） | Claude CLI |
| `claude-desktop` | Claude Desktop 的 Code 会话 | Claude Desktop |
| `sdk-cli` | 用 stream-json 驱动 CLI 的程序：Meerkat、`claude -p`、`claude rc` | 有 `meerkat` tag 时是 Meerkat，否则 Claude CLI |
| 其他（`claude-vscode`、`sdk-ts`、`sdk-py`、缺失等） | IDE 插件、官方 SDK 等 | Claude CLI |

- 历史会话按 transcript **第一条带 `entrypoint` 的记录**判定来源。终端创建、后来在 Meerkat 里继续的会话会同时有 `cli` 和 `sdk-cli`，按第一条算 `cli`，是否归 Meerkat 由 `adopted` 决定。
- tag 是单值，读 transcript 中**最后一条** `{"type":"tag"}` 的 `tag`，读法同现有的 `customTitle`（`agent_history::entry` 已经采样文件头尾）。空字符串表示已清除。
- 运行中的会话：已有 transcript 的按 transcript 判定；还没发过消息（`ClaudeLive::unsent`：没有 transcript，或 transcript 里只有设置、hook 输出与本地命令，没有 prompt）的按登记文件里的 `entrypoint` 判定。登记文件现在没有读 `entrypoint`，需要在 `live.rs` 里加上。

本机 2026-10-29 的统计：`cli` 228、`sdk-cli` 6、`claude-desktop` 2、`claude-vscode` 2、缺失 2；另有 1 个先 `cli` 后 `sdk-cli`。

### Codex

CLI 与 Desktop 共用 `~/.codex`，靠创建时记录的 `originator` 区分。它来自创建 thread 的客户端在 `initialize` 里传的 `clientInfo.name`，Meerkat 传的是 `meerkat`（`crates/codex-app-server/src/client.rs` 等处）。

| `originator` | 归类 |
|---|---|
| `meerkat` | Meerkat |
| `Codex Desktop`、`codex_work_desktop` | Codex Desktop |
| `codex-tui` 及其他所有值、缺失 | Codex CLI |

读取位置：

- 历史列表：`app_server::list` 走 `thread/list`，codex-cli 0.164.0 的 `Thread` 对象带 `originator` 字段（schema 说明：「Originator recorded when the thread was created, independent of its current client or executor」）。app-server 不可用时退回的 `list(Provider::Codex)` 从 rollout 的 `session_meta.payload.originator` 读。
- 运行中（writer lock + rollout）：rollout 的 `session_meta`。
- 共享 daemon 上的 thread：daemon 给出的 `Thread.originator`。

本机统计：`Codex Desktop` 133、`codex-tui` 65、`meerkat` 16、`codex_work_desktop` 2。resume 不会改写 `originator`（检查了最近 300 个 rollout，没有续聊后 `originator` 变化的）。

## 标记 Meerkat 的会话

### 新建与 Fork：Claude 打 tag

按官方 Agent SDK 的 `tagSession()` 实现（参考 Python SDK `claude_agent_sdk/_internal/session_mutations.py` 的 `tag_session` / `_try_append`），在 `crates/claude-code-sdk` 里加一个等价函数：

- 往 `<id>.jsonl` 末尾追加一行 `{"type":"tag","tag":"meerkat","sessionId":"<id>"}`，紧凑 JSON 加 `\n`。
- 用 `O_WRONLY | O_APPEND` 打开，不带 `O_CREAT`；文件不存在或为 0 字节时视为「还没写」，不创建文件。
- 文件位置的找法同 `agent_chat::saved_session`（在 `projects/*/` 下按文件名找）。

时机：Claude 在第一条消息时才创建 transcript，所以在会话的**第一个 turn 已经落盘之后**打 tag，例如第一个 `result` 之后。从没发过消息的会话（包括被丢弃的 Fork）不打。

会话运行中写是安全的：官方 SDK 注释说明 CLI 在补写会话元数据（`reAppendSessionMetadata()`）前会读文件尾部，吸收 SDK 刚写入的 tag 再一起写回，不会被旧值覆盖；本机 Claude Code 2.1.312 的二进制里也能看到它读取并补写 `type:"tag"`。

新建与 Fork 的判断：Meerkat 的 `Conversation` 起始时 `native_id` 为 `None`（新建），或 `fork_from` 有值（Fork）。

### 新建与 Fork：Codex 不用写

`originator` 在创建时由 Codex 自己写入，Meerkat 新建或 `thread/fork` 出来的 thread 应为 `meerkat`。见「需要实测」第 1 条。

### 接手：记在 `session-marks.json`

`session-marks.json`（`crates/meerkat-host/src/session_marks.rs`，在配置目录里，现在存 `unread`、`archived`）增加第三类 `adopted`：`(provider, native id)` 的集合，原子保存，沿用现有格式与 `version`。

- 接手的定义：Meerkat 在一个**不是自己创建的**会话里**发出第一条消息**。只读查看、打开但没发消息都不算。
- 包括 Codex 在共享 daemon 上加入别人的 thread 并发出消息。
- 从外部会话 Fork 出来的新会话算新建，不记 `adopted`。
- 已经是 Meerkat 的（有 tag 或 `originator` 为 `meerkat`）不重复记。
- `placeholder` 的 `live-N` 键不记，与现有标记一致。
- 持久化沿用现有「自动标记」的规则（`session_marks.rs` 的 `automatic_marks_do_not_replace_an_unreadable_file`）：`session-marks.json` 损坏或版本更新时，`adopted` 只留在内存里，不覆盖该文件，并像现有标记的保存失败一样显式报错。这次运行中会话照常显示；重启后如果文件仍读不了、来源又关着，这个会话会被隐藏，属已知限制。

## 显示规则

一个会话**显示**，当且仅当：它是 Meerkat 的（Claude 有 `meerkat` tag，或 Codex 的 `originator` 为 `meerkat`，或在 `adopted` 里），或者它的来源开关是开的。

4 个开关默认全开，行为与现在一致。

## 在哪里过滤

已有一个同类先例：`CodexConfig::hide_claude_imports`（隐藏 Codex Desktop 从 Claude 导入的重复会话）。它存在 `host.json`，用 `HostCommand::SetHideClaudeImports` 切换，在 `agent_history` 的 `show()` 里只过滤展示用的 `sessions`，完整的 `listed` 保留，所以切换立即生效、不用重新列历史。来源开关照这个模式做。

**原始数据保留，展示用的数据过滤**：

- **历史列表**：`Session` 带上来源与 tag 信息，`listed` 全量保留，`show()` 按显示规则过滤，与 `hides` 并列。被隐藏的会话不计入项目的会话列表与数量；项目本身来自项目列表，照常显示，新建会话的项目选择也不受影响。
- **运行中快照**（`LiveSnapshot`）与 **daemon 快照**：`HostCore` 保留原始快照，另外派生一份过滤后的快照。保护 Meerkat 自己会话的逻辑必须用原始快照，至少包括：`agent_chat.yield_to`（终端打开 Meerkat 持有的会话时让出进程）、`on_daemon` / 加入共享 daemon 上的 thread、`runs`、`keep_ended`、`fork_pending`。其余面向用户的逻辑用过滤后的快照。
- **面向用户的出口**都只能看到显示的会话：
  - `session_list` 生成的列表行（含运行状态、待处理）；
  - attention：外部会话的提醒、hook 上报（`Input::Hook`）、`vanished`；
  - 只读查看（`external_view`、`viewable_session`、transcript watch）；
  - 手机 catalog（`publish_remote_catalog`）与 updates；
  - `/v1` control 请求：针对隐藏会话的请求按「找不到会话」处理。

具体是在每个出口调用同一个判定函数，还是集中派生快照，由实现者决定；要求是只有一个判定函数，不在各处各写一遍规则。

**提醒在入口过滤**：提醒可能变成系统通知，发出后收不回，所以关掉的来源不能先进 attention 再在出口滤掉。

- hook 上报在 link 的分发线程里（已经在那里跑 `locate`，不在 Host 线程上）先判定来源，随 `HookEvent` 交给 Host：
  - Claude：读 hook 里 `transcript_path` 的头部（第一条 `entrypoint`）和尾部（最后一条 tag）；还没有 transcript 时读该进程的登记文件 `~/.claude/sessions/<pid>.json`；
  - Codex：读 `transcript_path` 指向的 rollout 的 `session_meta.originator`。
- 判定不了的（文件还没写、读失败）按「来源识别」里「其他 → CLI」的规则归类，不另设「未知」状态。
- Host 在 `Input::Hook` 里结合 `adopted` 套用显示规则；隐藏的会话不进 attention。
- Meerkat worker 的 Agent 事件产生的提醒（`Location::Meerkat`）同样套用显示规则，见下面「切换时」的 worker 一条。

**切换时**：

- 关掉：已经显示的、现在被隐藏的会话立即消失；正在只读查看的隐藏会话退出查看；它们的提醒清除（`attention.settle` 或等价操作）。`unread` 等标记不删，重新打开后恢复。
- 打开：从保留的原始数据重新派生，立即出现，不需要重新扫描。
- Meerkat 正持有的 `Conversation`（`agent_chat` 里的）在关闭前始终显示；关闭后按显示规则处理。打开后还没发消息的外部会话不算 Meerkat 的，被关掉时按只读查看处理。
- 已经挂着 worker、但还没发消息的外部会话（desktop 的 Join → `agent_chat.attach`、手机的 `attach_remote`，例如加入 Codex Desktop 在共享 daemon 上的 thread）：当作用户离开了这个会话，走现有的 release 机制让 worker 自然离开，不另加立即断开的逻辑。worker 离开前，它的事件产生的提醒同样按显示规则过滤。

## 为什么不停 watcher

- 按来源停不了：CLI 与 Desktop 写同一批目录（`~/.claude/projects`、`~/.claude/sessions`、`~/.codex/sessions`、writer locks），FSEvents 按目录监听。
- 同一 provider 两个来源都关了也停不干净：Meerkat 自己结束的会话也从这些文件列出；`yield_to` 需要运行中登记；共享 daemon 上的 thread 需要跟着 daemon。
- FSEvents 本身很便宜；真正的开销在事件之后的重新列表、每 5 秒的 liveness 复查和读 rollout 尾部。

## 开关

### Host

`HostSettings`（`crates/meerkat-host/src/host_core/settings.rs`，`host.json`）增加 4 个布尔值，例如：

```json
"sources": {"claude_cli": true, "claude_desktop": true, "codex_cli": true, "codex_desktop": true}
```

注意 `HostSettings` 是 `#[serde(default)]`，`bool` 的默认值是 `false`；这 4 个值缺失时必须是 `true`，需要手写 `Default` 或 serde 默认函数。

新增 `HostCommand`（例如 `SetSourceVisible(Source, bool)`），处理方式同 `SetHideClaudeImports`：改设置、`settings_changed()`、触发重新派生。

### desktop

Settings 页面里加 4 个开关，放在现有「隐藏导入会话」开关附近（`desktop/src/app.rs`，现在约第 658 行 `hide_claude_imports` 那段）。只渲染 `HostView` 里的设置，通过 `HostCommand` 修改，遵守 desktop 只渲染 Host 快照的分层。文案中英双语，与该页现有文案风格一致。

### 手机（`/v1` 与 iOS）

- `/v1` 增加读取与修改这 4 个开关的请求，并更新 `crates/meerkat-host/src/protocol/README.md` 与 `schema/` 下对应的 JSON schema。命名、放在 control 还是 catalog 里，跟随现有协议风格，由实现者决定。
- 开关在任一端（desktop 或任一手机）修改后，其他已连接的手机能拿到新值，且 catalog 按新规则重新发布。
- 按「不做向后兼容」的约定，Host 与 iOS 一起改，不加版本判断。
- iOS 增加对应的设置界面。iOS 现在没有独立的设置页（`ios/Meerkat/Features/` 下只有 Connection、Conversation、Pairing），放在哪里由实现者按现有导航决定，遵守 `ios/AGENTS.md`。

## 需要实测

1. **Codex 在共享 daemon 上的 `originator`**：Meerkat 在 Codex Desktop 的共享 daemon 上 `thread/start` 与 `thread/fork` 出来的 thread，`originator` 是否为 `meerkat`。若不是，退回方案：`session-marks.json` 再加一个 `created` 集合，记录 Meerkat 在 daemon 上新建或 Fork 的 Codex thread。
2. **Claude tag 的写入与保留**：Meerkat 的 Claude 进程运行中打 tag 后，CLI 是否吸收并在补写元数据时带上；之后 `--resume`、`--fork-session` 是否正常；Claude 的 `/resume` 是否仍然不列出这个会话。
3. **CLI 的 `--fork-session` 会不会复制源会话的 tag**：如果会，终端里 Fork Meerkat 的会话得到的新会话也会被当作 Meerkat 的。可以接受，结果记进文档。

实测用隔离项目目录，跑完清理生成的会话（`live_test::Project`、`thread/delete`）。

## 边界情况

- tag 写入后，如果会话继续增长、又没有 CLI 进程补写元数据，tag 可能落在头尾采样之外，会话就会被当作 CLI 来源。Meerkat 自己的 Claude 进程会补写元数据，正常不会发生。实现者若发现会发生，可以在 Meerkat 的 worker 结束时检查尾部，读不到 tag 就再追加一次（官方 SDK 说明重复追加是安全的）。
- 终端里继续 Meerkat 创建的会话：tag 仍在，仍算 Meerkat 的，显示并标为「在别处运行」，与现在一致。
- Codex Desktop 从 Claude 导入的 thread：`originator` 是 Codex Desktop，归 Codex Desktop 来源；`hide_claude_imports` 照旧独立生效。
- 历史列表的 1000 条上限（`MAX_SESSIONS`）按原始文件计，过滤在上限之后发生。被隐藏的会话可能占掉名额，属已知限制，不在本设计处理。
- Windows：来源识别与过滤不依赖平台；共享 daemon 在非 Unix 平台本来就没有。Windows 上尚未验证。

## 我的决定（可复核）

以下是讨论中没有明确、由我定下的：

- `claude-vscode`、`sdk-ts`、`sdk-py` 等其他 Claude 来源，以及没有 tag 的 `sdk-cli`，归 Claude CLI，不单独设开关。
- 未知的 Codex `originator` 归 Codex CLI。
- 4 个开关默认全开。
- iOS 也做设置界面，不只是协议。
- 针对隐藏会话的 `/v1` 请求按「找不到会话」处理。
- 关掉开关时清除隐藏会话的提醒，但保留 `unread` 等标记。
- 提醒在入口过滤；hook 的来源在 link 分发线程里判定，判定不了的按 CLI 规则归类。
- 挂着 worker 但没发消息的外部会话被隐藏时，走现有 release 机制，不立即断开。
- `adopted` 的持久化沿用自动标记规则，不覆盖读不了的 `session-marks.json`。

## 留给实现者

- 过滤是在各出口调用同一判定函数，还是集中派生过滤后的快照。
- `HostCommand`、`/v1` 请求的具体命名与形状。
- 来源在 `Session`、`ClaudeLive`、`CodexLive`、daemon 快照里的表示方式。
- desktop 与 iOS 开关的具体文案和位置。
- 以后的资源优化：对隐藏的运行中会话跳过读尾部等后续工作。本设计不要求。

## 参考

- [Agent SDK reference - TypeScript](https://code.claude.com/docs/en/agent-sdk/typescript)：`listSessions`、`tagSession`、`renameSession`、`forkSession`
- [claude-agent-sdk-python `session_mutations.py`](https://github.com/anthropics/claude-agent-sdk-python/blob/main/src/claude_agent_sdk/_internal/session_mutations.py)：tag 记录格式与追加方式
- [Codex App Server](https://learn.chatgpt.com/docs/app-server.md)：`thread/list` 参数、`thread/metadata/update`、`serviceName`
- [Host 服务化与标准客户端设计](2026-10-31-host-cli-execution-design.md)
- [远程控制协议](../../../../crates/meerkat-host/src/protocol/README.md)
