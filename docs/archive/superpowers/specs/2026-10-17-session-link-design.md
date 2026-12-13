# Session Link 设计

日期：2026-10-17。状态：设计待用户审阅（已经过实现者视角审阅）。
计划 1（自有会话）、计划 2（合并侧栏、发现、状态与筛选、只读查看与 Fork 入口）与计划 3（Codex 共享 daemon：TUI 会话可共享、daemon 给出运行中 / 需要输入、meerkat 的 Codex 会话跑在 daemon 上）已实施，计划 4（Claude 接入：meerkat-link 插件、终端停止状态、插件安装）未实施；Codex 桌面 App 不使用共享 daemon，其会话仍不可共享；“需要输入”来自 meerkat 自有会话与共享 daemon 的状态；见 [计划 2 验证记录](../../verification/session-link-2-results.md)、[计划 3 验证记录](../../verification/session-link-3-results.md)。
上位文档：[Remote Agent Host 架构 §4.5](../../../architecture/remote-agent-host.md#45-官方会话接力session-handoff)。
依据的实测：[Claude 接入验证](../../verification/claude-attach-spike.md)、[Codex 接入验证](../../verification/codex-attach-spike.md)，
以及本文 §4 汇总的 2026-10-17 补充实验。

## 1. 目标与背景

meerkat 的定位是移动端多 Agent remote control：用户在官方 CLI / App 里开始的会话，打开 meerkat 后能直接接着处理；
做不到时才由 meerkat 自己创建并管理会话（架构决策 D15）。Session Link 是 Host 里负责“找到官方会话、判断能怎样接上、
再接上去”的那一层。

**本期只做桌面窗口**：主窗口侧栏同时列出历史会话和正在运行的会话，带状态；点进任意会话能看实时输出，并按会话类型输入。
手机端以后通过远程协议接入同一套模型，本期不做，但模型不能依赖 egui。

现状（`6187134`）：

- 侧栏按项目分组列出磁盘上的历史会话（`agent_history`），只读。
- “新建会话”已实现（`agent_chat`）：Host 自己拉起 Claude（Rust SDK，stream-json）或 Codex（stdio app-server）进程，
  支持多轮、审批、中断。会话用内部 id `live-N`，不关联原生 session id，进程退出后只能新建。
- 架构文档与两份 spike 已验证 Claude plugin（mod）和 Codex 共享 daemon 两条接入路线。

## 2. 用户已确认的决定

1. 先做桌面窗口的历史侧栏，手机以后再接。
2. 列表里既有历史会话，也有正在运行的会话；运行中的有状态显示；能进入会话查看实时输出并输入。
3. 历史会话（已结束的）可以再次输入，接着聊。正在跑的任务经常在用户看着时就结束了，输入要能接上。
4. 被 Esc 停下的 Claude 会话要友好提示：告诉用户它是在终端被停止的，以及如何唤醒。
5. 状态参考 Claude 手机 App 的筛选：全部、需要输入、待审阅、运行中、已完成、已归档；运行中的会话像 Codex App 一样在行上转圈。
6. 会话分三类，命名为**可共享会话**、**不可共享会话**、**已结束会话**（定义见 §5.1）。
7. 不可共享会话：能看到运行状态和流式输出，默认不可输入；输入统一走 **Fork**（Claude 也不做 Resume），
   旧会话与新会话分叉、出现差异是预期行为。原会话仍在运行时先提示，可选择等它跑完再 Fork，或立即 Fork。
   2026-10-19 起：输入框禁用，只提供 Fork 按钮；点 Fork 立即新建会话并切过去，第一条消息由用户自己发，
   进程在第一条消息时才启动（Fork 以那时原会话存盘的内容为准）；没发消息就离开的空 Fork 直接丢弃。
8. Fork 之后原会话继续运行，新会话独立运行；两者在同一工作目录可能同时修改相同内容，风险由用户承担（Fork 时提示）。
9. 已结束会话输入走 **Resume**。2026-10-19 起只对 meerkat 本次运行中自己的会话自动 Resume；
   在 meerkat 之外开始的历史会话输入框禁用，提供「唤醒会话」（Resume，续写同一会话）与「Fork 到新会话」两个按钮。
   2026-10-29 起：不再区分会话是否在 meerkat 之外开始（meerkat 重启后自己的会话也落在这里，来源无法可靠判断）。
   没有进程占用的历史会话直接显示输入框，占位文字「发送消息以继续此会话」，发送即 Resume；草稿按会话保留，发送前不会唤醒。
   「Fork 到新会话」移到侧栏右键菜单（未在运行的会话都有），手机同样直接发送、Fork 在会话菜单里。
10. 在 meerkat 里启动的会话（新建、Resume、Fork），权限和配置与用户在终端里启动的完全一样。
11. Claude 的 meerkat-link 插件：meerkat 启动后做 agent 检测时，发现未安装就提示安装。
12. “和终端一样”包括环境变量：启动时读取一次用户登录 shell 的环境，用于启动 agent、查找 CLI 与配置目录。
13. meerkat 自己启动的进程：用户仍在该会话里，或有执行中的轮次 / 待审批时保留；会话空闲且用户离开后立即释放
    （2026-10-19 由约 10 分钟改为立即：避免终端 resume 被 Codex 写锁拒绝、Claude 无锁双写，以及多个会话的进程同时驻留），
    会话成为已结束，终端可正常 resume，meerkat 里再输入时自动 Resume。共享 daemon 在运行时，meerkat 的 Codex 会话跑在 daemon 上。
    退出 meerkat 时停止执行中的轮次（与现状一致）。
14. 侧栏合并 Claude 与 Codex 为一个列表，每行显示 agent 图标，状态筛选同时作用于两边；现有 Agent 下拉框改为新建会话时选择 agent。

## 3. 非目标与反目标

**非目标（本期不做）**：手机端与远程协议；Codex 桌面 App 会话的接入（官方未开放，见 §4）；Fork 到独立 git worktree；
多设备、多用户；会话搜索；Windows（进程监督尚未实现，沿用现有拒绝）。

**反目标（即使能跑也算失败）**：

- 未经用户确认修改其 Claude / Codex 配置（安装插件必须先确认）。
- 自动批准任何审批，或用手机 / 桌面的决定扩大原生权限。
- 对进程仍存活的 Claude 会话做 Resume，造成静默双写分叉（§4.2）。
- 抓取终端画面、模拟键盘输入、要求用户改用包装命令或每次启动加参数。
- 为了刷新状态而轮询并保持 UI 唤醒（违反项目规则）；后台监听在有变化时通过 Action 触发重绘。
- 在 `/` 里启动 agent（`~` 允许：大量历史会话本就在 `~`；我的选择）。

## 4. 约束与已验证事实

### 4.1 Claude（Claude Code 2.1.302）

- **meerkat-link 是 mod（plugin 内进程内 JS）**，类型标注 EARLY ACCESS。能力与限制：
  - `$.http.fetch(url, { socketPath })` 连 Host；`socketPath` 必须是绝对路径，受 macOS `sun_path` 104 字节限制。
  - `$.prompt.submit({ text, asUser: true })` 以用户身份发起一轮，忙时排到当前轮之后。
    用户在终端按 Esc 后返回 `{ drop: "the session was stopped and nobody has sent input since" }`，直到终端有人输入；**不会 reject**。
  - `turn.start` / `turn.step`（流式 text、tool、stop chunk）/ `turn.complete`（`reason` 含 `aborted`）可上报实时输出。
  - `prompt.submit` 观察可区分终端输入（`origin.kind = "composer"`）与插件。
  - 审批用 `classic.PermissionRequest`：终端原生对话框照常显示，谁先答谁生效。终端先答时处理函数**不会**收到 abort，迟到的决定被忽略。
  - 插件发起的输入在终端显示为 “› Prompt from the meerkat-link plugin” 加用户消息。
  - 已打开的会话需 `/reload-plugins` 才会加载新装的插件。
- **活动登记**：`claude agents --json` 是官方给外部读会话状态的接口（pid、sessionId、cwd、kind、`busy`/`idle`）；
  底层 `~/.claude/sessions/<pid>.json` 含 `status`、`updatedAt`、`messagingSocketPath` 等，VS Code 扩展直接扫描它。只有 `busy` / `idle`，
  看不出等待审批或被 Esc 停止。
- **没有写锁**：终端进程空闲时外部 `claude -p --resume` 能成功、不报警，但终端进程内存里仍是旧上下文；
  之后终端继续输入会从旧状态写出另一条分支（transcript 中两条消息同一 `parentUuid`），再 resume 时后写的分支胜出。
- **Fork 安全**：`--resume <id> --fork-session` 在原会话仍开着时得到新 session id 与独立 transcript，原文件不变。
- **认证与配置**（`6187134` 修复的根因）：显式设置 `CLAUDE_CONFIG_DIR`（即使是 `~/.claude`）会改读 `<dir>/.claude.json` 与另一钥匙串条目；
  环境缺 `USER` 时钥匙串查不到登录。二者都会导致 “Not logged in”。
- **配置加载**：现有 SDK 传 `--setting-sources=`（空）与 `--strict-mcp-config`，因此跳过 user / project / local settings、
  `CLAUDE.md` 与 rules、skills、hooks、插件和 MCP。官方 SDK 不传 `settingSources` 时与 CLI 加载相同的配置。
- **条款**：见架构文档 §4.3。插件接入不触碰凭据；Host 拉起 Claude 的路线是否可用订阅登录分发前需确认，不影响本期功能设计。

### 4.2 Codex（`codex-cli 0.163.0-alpha.10.2`，ChatGPT.app 自带）

- **共享 daemon**：不带 `-c` / `--enable` / `--disable` / `--search` 启动的 TUI 会自动拉起或加入 daemon；带了则退回嵌入模式，不可接入。
  控制 socket `~/.codex/app-server-control/app-server-control.sock` 上是 WebSocket over UDS（HTTP Upgrade，每条 JSON-RPC 一个 text frame）。
  - `thread/loaded/list` + `thread/read` 找 thread；同 cwd 还有 `ephemeral: true`、无 rollout 的辅助 thread，需过滤。
  - `thread/resume` 加入运行中的 thread；客户端 `turn/start` 在 TUI 显示为普通用户消息；TUI 的每一轮完整推给客户端。
  - `turn/steer`（`expectedTurnId`）、`codex queue --thread` 可用。
  - 审批 server request 同时发给所有订阅者，谁先答谁生效，其余收到 `serverRequest/resolved`；
    `availableDecisions` 可能只有 `accept` / `acceptWithExecpolicyAmendment` / `cancel`。
  - TUI 里 Esc 中断后，客户端可立即发起新一轮。
  - daemon 加载用户完整配置（MCP、插件、`notify`），并在 `~/.codex/packages/app-server-daemon/` 复制整套 CLI（约 325 MB）。
- **写锁**：加载 thread 的进程持有 `~/.codex/thread-writer-locks/<threadId>.lock` 的独占锁（`flock` 与 `lockf` 非阻塞探测均 busy）；
  另一进程 `thread/resume` 立即返回 `-32600 "already has an active writer"`；持有者退出后锁文件删除，resume 成功且上下文完整。
  Codex 桌面 App 对其已加载的 thread 一直持锁（实测空闲一小时以上仍持有）。
- **Fork 安全**：持锁期间 `thread/fork` 仍成功，新 thread 有自己的锁，两边上下文独立。
- **rollout 实时写入**：`task_started` / `task_complete`、`item_completed`、`message` 等逐条追加，可判断运行状态并按条展示。
- **认证**：使用 `~/.codex/auth.json`，精简环境下可识别 ChatGPT 登录。

### 4.3 项目约束

新业务状态经 State/Action；Tokio 与 GUI 帧循环解耦；不轮询保持 UI 唤醒；配置原子保存、错误显式展示；
托盘在主线程；退出前保留 `macos::exit_delay`；`cargo fmt --check`、`cargo test`、`cargo clippy --all-targets -- -D warnings`。
依赖以 `=` 锁定精确版本。

决定 12 取代架构文档 §10.4 / §4.2.2 中“Provider 启动环境使用允许列表”的做法（Host 启动的 agent 改用用户登录 shell 环境）；随之用户默认的权限模式（包括 bypass 类模式）也会被继承，这是“与终端一致”的直接后果。架构文档在本设计提交时同步更新。

## 5. 会话模型

### 5.1 三类会话

| 类型 | 判定 | 例子 |
|---|---|---|
| **可共享会话** | 进程存活，且 meerkat 能控制它 | 装了 meerkat-link 的 Claude 会话；跑在共享 daemon 上的 Codex TUI 会话；meerkat 自己拉起的会话（新建 / Resume / Fork） |
| **不可共享会话** | 进程存活，但 meerkat 无法控制 | 未装插件或尚未 `/reload-plugins` 的 Claude 会话；Codex 桌面 App 的会话；嵌入模式的 Codex TUI |
| **已结束会话** | 没有存活进程持有它 | 终端已退出的 Claude 会话；写锁已释放的 Codex thread |

同一会话在三类之间按事实变化，例如不可共享会话的进程退出后即成为已结束会话。

### 5.2 状态

| 状态（筛选项与行标记） | 含义 | 来源 |
|---|---|---|
| 运行中（行上转圈） | 正在执行 | Claude：登记 `busy`、插件 `turn.start`；Codex：daemon `active`、rollout 有 `task_started` 无 `task_complete`；meerkat 自己的进程：本地状态 |
| 需要输入 | 在等人：审批、提问，或 Claude 会话被 Esc 停在终端 | 插件 / daemon / 自有进程上报；Codex `waitingOnApproval` / `waitingOnUserInput` |
| 待审阅 | 由 meerkat 发起的一轮在用户没看着时跑完、且之后未在 meerkat 中查看（我的选择，见下） | meerkat 记录的已读位置 |
| 已完成 | 跑完且已看过，或已结束 | 同上 |
| 已归档 | 用户归档的 | meerkat 本地记录 |

待审阅的规则（我的选择）：只统计 meerkat 发起的轮次（桌面或以后的手机端）；用户在终端里输入并看着跑完的轮次不算；meerkat 首次启动或重启前已经结束的轮次一律视为已读，避免历史会话刷屏；已结束会话若最后一轮由 meerkat 发起且未看过，仍为待审阅，直到被查看。

被 Esc 停下的 Claude 可共享会话，行上额外标记“终端已停止”。不可共享会话行上带一个“仅查看”图标；“能否接入”不作为筛选项。

### 5.3 进入与输入

| 类型 / 情况 | 实时视图 | 输入框 |
|---|---|---|
| 可共享，空闲 | 流式输出；审批在对话里出现 | 直接发进原会话 |
| 可共享，运行中 | 同上 | 可输入，消息排到当前轮结束后发出（我的选择，见 §7.3） |
| 可共享，Claude 被 Esc 停止 | 同上 | 禁用发送；提示“这个会话在终端被 Esc 停止了。Claude Code 规定停止后只能由终端重新开始：回到终端输入任意内容即可唤醒，或者 Fork 到这里继续。”并提供 Fork |
| 不可共享，空闲 | 只读，按条刷新 | 禁用；按钮「Fork 到新会话」：立即新建并切过去 |
| 不可共享，运行中 | 只读，按条刷新，显示运行中 | 禁用；提示“原会话仍在运行”，按钮：等它跑完再 Fork（默认）/ 立即 Fork |
| 已结束，meerkat 本次运行中自己的会话 | 历史记录 | 发送即 Resume 同一会话 |
| 已结束，在 meerkat 之外开始 | 历史记录 | 禁用；按钮「唤醒会话」（变为 meerkat 的会话，下一条消息 Resume）/「Fork 到新会话」 |

Fork 时提示：新会话与原会话在同一工作目录独立运行，可能同时修改相同文件，由用户自行判断。
用户正看着的会话状态变化时（例如进程退出），视图与输入框原地切换，草稿不丢。

## 6. 发现与状态来源

列表 = 两个 agent 的磁盘历史（现有 `agent_history`）叠加活动信息，按 (agent, 原生 session / thread id) 合并为一条。
`~/.claude`、`~/.codex` 的实际位置按登录 shell 环境中的 `CLAUDE_CONFIG_DIR` / `CODEX_HOME` 确定（决定 12）。

**Claude**

- 活动登记：监听 `~/.claude/sessions/` 目录变化（文件监听，非轮询），读取各 `<pid>.json`，并校验 pid 仍存活以过滤残留文件。
  启动时与监听失效时可调用一次 `claude agents --json` 作为校准。
- 可共享判定：该 session 的 meerkat-link 已向 Host 注册且连接存活。
- 只读实时视图：tail 该会话的 transcript JSONL（`~/.claude/projects/<编码后的 cwd>/<sessionId>.jsonl`），按行增量解析。

**Codex**

- daemon：若控制 socket 存在，Host 作为客户端连接，`thread/loaded/list` 初始化并订阅 `thread/status/changed`；daemon 不存在时不主动拉起（我的选择，避免为状态显示复制 325 MB 并加载用户全部配置）。
- 写锁：对 `~/.codex/thread-writer-locks/` 做文件监听；需要判定某 thread 是否被占用时，非阻塞 `flock` 探测其锁文件，拿到立即释放。
  被锁且不在 daemon 中 → 不可共享；未被锁且不在 daemon 中 → 已结束。
- 只读实时视图：tail rollout，`task_started` / `task_complete` 判断运行状态，按条展示消息。

所有监听都在后台线程，变化经 Action 进入 State，再请求重绘；不为状态定时唤醒 UI。

## 7. 接入（可共享会话）

### 7.1 Claude：meerkat-link

- **Host 端**：在 `~/Library/Application Support/Meerkat/link.sock`（绝对路径，长度远小于 104 字节）提供 HTTP over UDS，仅当前用户可访问（权限 0600）。
  接口沿用 spike 的形态：会话注册（sessionId、cwd、pid、Claude Code 版本）、事件上报、收件箱长轮询、审批登记与决定长轮询。
- **插件端**：
  - socket 路径默认由 `HOME` 推导，可被环境变量覆盖（spike 中的 `MEERKAT_LINK_SOCKET`）。
  - meerkat 未运行时静默等待，按退避间隔重试连接；连上后补注册，因此 meerkat 后启动也能接上已开的会话。
  - 上报 `prompt.submit`（含来源）、`turn.start` / `turn.step` 文本与工具 chunk / `turn.complete`。
  - 收件箱消息用 `$.prompt.submit({ text, asUser: true })` 注入；返回 `drop` 时把原因上报 Host，Host 据此标记“终端已停止”。
  - 审批用 `classic.PermissionRequest` 与终端并行；观察到对应工具已执行（如 `tool.call`）时通知 Host 撤销手机 / 桌面上的待审批项，并标注“已在终端处理”。
  - 在终端状态行显示连接状态（如 “meerkat: linked”）。
- **版本**（我的选择）：只设最低 Claude Code 版本，不锁版本范围（Claude Code 更新频繁，锁范围会在每次更新后断开）。插件在 `session.start` 自检所需 API（`$.prompt.submit`、`turn.step`、`classic.PermissionRequest`、`$.http.fetch` 的 `socketPath`），结果随注册上报；低于最低版本或自检失败时，Host 把该会话当不可共享，并提示原因。
- **停止**（我的选择）：`$.turn.abort` 未验证，若它与终端 Esc 一样触发“停止后插件不能发起新一轮”，meerkat 会把自己锁在外面。实现计划先安排验证；验证通过前，插件接入的 Claude 会话不显示“停止”按钮。

### 7.2 Codex：共享 daemon 客户端

- Host 以 WebSocket over UDS 连接 daemon，`initialize` 时声明 `experimentalApi`。
- 进入可共享 Codex 会话时 `thread/resume` 订阅；离开且无其他需要时 `thread/unsubscribe`。
- 通知映射到现有 transcript 模型（`item/agentMessage/delta`、`item/completed`、`turn/started`、`turn/completed` 等）。
- 审批：显示 server request；用户决定时，未提供 `decline` 就用 `cancel`（与 `6187134` 修复一致）；收到 `serverRequest/resolved` 即撤销本地待审批项。

### 7.3 运行中输入

两边统一为“排到当前轮结束后发出”（我的选择，体验一致）：Claude 由 `$.prompt.submit` 天然排队；Codex 由 Host 暂存，
收到 `turn/completed` 后再 `turn/start`。Codex 的 `turn/steer` 本期不暴露。

## 8. Host 自己拉起的会话：新建、Resume、Fork

- **合并到同一模型**：现有 `agent_chat` 的会话改为在拿到原生 id 后与列表中的磁盘会话合并，不再出现 `live-N` 与历史重复两条。
  进程退出后会话变为已结束，输入改走 Resume，不再提示“请新建会话以继续”。
- **环境**（决定 12）：meerkat 启动时在后台用 `$SHELL -l -i -c` 读取一次登录 shell 的环境（带超时；失败时退回当前进程环境并在设置里显示原因），
  启动 agent 时以它为基础环境，再叠加 SDK 必需的变量（如 `CLAUDE_CODE_ENTRYPOINT`）。Runtime 发现也使用其中的 `PATH`。
  两个 SDK 当前的 `env_clear` + 白名单校验需相应放开为“使用调用方给出的完整环境”。
- **进程生命周期**（决定 13）：
  - 保留条件：用户正停留在该会话，或有执行中的轮次 / 待审批 / 排队消息。
  - 释放：不满足保留条件后立即（`RELEASE_AFTER = 0`），正常关闭进程；会话转为已结束。下一条消息自动 Resume。
  - 别处打开（Claude，2026-10-19）：Claude 没有写锁，终端可以 `claude --resume` 一个 meerkat 正在运行的会话。
    meerkat 记下自己 CLI 的 pid；活动登记里出现同一 session id、但 pid 不同的进程时，即使用户仍在该会话里，也在进程空闲后
    （执行中的轮次与待审批先完成）立即释放，期间不再接受输入并提示原因；释放后会话按不可共享会话显示（只读、Fork）。
  - 自有进程关闭时，立即从 live 快照中去掉它的登记（Claude 按 pid，Codex 按 thread 写锁），
    以免在 watcher 下次扫描前把自己的会话误判为别处运行。
  - Codex：共享 daemon 在运行时，新建 / Resume / Fork 都在 daemon 上进行（Host 作为 daemon 客户端），终端 TUI 可加入同一 thread；
    daemon 不在运行时使用私有 stdio app-server，并按上面的规则释放。
  - 退出 meerkat：停止执行中的轮次并关闭自有进程（daemon 上的 thread 只 unsubscribe，不停止 daemon）。
- **配置与终端一致**（决定 10）：
  - Claude：不再传 `--setting-sources=` 与 `--strict-mcp-config`；不传 `--permission-mode`，跟随用户设置；保留 `--permission-prompt-tool stdio`，
    使需要用户确认的请求仍到 meerkat 界面。仅在用户自己设置了 `CLAUDE_CONFIG_DIR` 时透传（已在 `6187134` 实现）。
  - Codex：`thread/start` / `thread/resume` / `thread/fork` 不再强制 `sandbox` 与 `approvalPolicy`，跟随 `config.toml`。
  - 用户的插件与 hooks 会在这些会话里运行；meerkat-link 在 meerkat 自己的会话里注册时，Host 识别为同一会话并忽略重复链路。
- **Resume**：
  - Claude：SDK 已有 `resume`。启动前再次确认登记中无该 session 的存活进程；有则改为不可共享会话的流程（Fork）。
  - Codex：`thread/resume`；若返回 “already has an active writer”，按不可共享会话处理。
- **Fork**：
  - Claude：SDK 增加 `--fork-session` 支持，与 `--resume <id>` 一起使用。
  - Codex：codex-app-server crate 增加 `thread/fork`。
  - Fork 出的新会话标题沿用原标题并标注“（Fork）”（我的选择），工作目录与原会话相同。

## 9. 插件安装流程（决定 11）

- **时机**：启动后的 agent 检测确认 Claude Code 可用时，检查 meerkat-link 是否已安装并启用、版本是否匹配（`claude plugin list --json`）。
- **提示**：主窗口内非模态提示，说明插件用途（让 meerkat 接入终端里正在运行的 Claude 会话）、会写入用户的 Claude Code 插件配置、可随时卸载。
  选项：安装 / 稍后 / 不再提示；选择持久化，“稍后”下次启动再提示。
- **安装**：把随 app 分发的插件复制到 `~/Library/Application Support/Meerkat/integrations/claude/`（含 `marketplace.json`；通知链路已按此实现，市场名 `meerkat`），
  执行 `claude plugin marketplace add <该目录>` 与 `claude plugin install meerkat-link@<市场名>`；失败时显示命令输出摘要。
  meerkat 升级后插件版本变化时提示更新。
- **安装后**：提示已打开的 Claude 会话需执行 `/reload-plugins` 才能接入；新开的会话自动接入。
- **卸载**：设置窗口提供卸载入口（`claude plugin uninstall`）。
- 组织策略禁用 mod 时，显示原因并把 Claude 会话按不可共享处理。

## 10. 界面

- **侧栏**（决定 14）：Claude 与 Codex 合并为一个列表，仍按项目分组，每行显示 agent 图标；在此基础上合并活动会话，行上显示状态（运行中转圈、需要输入、待审阅等）与“仅查看”图标；顶部提供状态筛选
  （全部 / 需要输入 / 待审阅 / 运行中 / 已完成 / 已归档）；行的上下文菜单提供归档 / 取消归档。“新建会话”保留，现有 Agent 下拉框改为新建时选择 agent。
- **会话视图**：沿用现有 transcript 与 composer（审批、错误、发送、停止），按 §5.3 切换输入框状态与提示文案；
  所有提示随界面语言显示（`Locale::text`）。
- **已读**：用户打开会话并看到最新一轮结束时，记为已读；离开时未读结果使会话进入待审阅。

## 11. 持久化

meerkat 配置目录下新增一个原子保存的 JSON 文件（与 settings 分开），记录：每个会话的已读位置、归档集合、插件提示的选择。
不保存任何凭据或对话内容；原生历史仍以 Claude / Codex 自己的文件为准。

## 12. 验收

1. 终端里开着的 Claude 会话（已装插件）与 Codex TUI 会话，侧栏显示为可共享并带实时状态；进入后可看流式输出、发送消息、审批，终端同步可见。
2. 未装插件的 Claude 会话、Codex 桌面 App 会话显示为不可共享，能看到运行状态并按条刷新；发送触发 Fork，运行中时先提示两个选项。
3. 已结束会话发送即 Resume，且不会对存活进程的 Claude 会话执行 Resume。
4. 在终端 Esc 停止的 Claude 会话显示“终端已停止”与唤醒说明。
5. 正在查看的会话进程退出后，界面切到已结束且草稿保留，下一条消息走 Resume。
6. meerkat 拉起的会话加载用户的 settings、CLAUDE.md、MCP 与 Codex `config.toml` 的沙箱和审批设置；从 Finder 启动 meerkat 时，通过 nvm 等安装的 `npx` 类 MCP server 能正常启动。
6a. meerkat 自己的会话空闲且离开后进程立即被释放，终端可 resume；终端打开 meerkat 正在运行的 Claude 会话时，meerkat 在空闲后让出；共享 daemon 运行时，终端 TUI 能加入 meerkat 创建的 Codex thread。
6b. 侧栏同时显示两个 agent 的会话，状态筛选跨 agent 生效；新建会话可选择 agent。
7. 启动检测到 Claude Code 且未安装插件时出现安装提示；安装、稍后、不再提示、卸载均可用。
8. 状态筛选与已读 / 归档可用，重启后保留。
9. 无新增定时唤醒 UI 的轮询；三项检查通过。

测试以假 CLI / 假 peer 覆盖：插件协议（参照 `scripts/claude-attach-spike/fake_host.py` 的接口）、daemon WebSocket、写锁探测、
transcript / rollout 增量解析、状态机与 §5.3 的切换。真实 CLI 场景复用 `scripts/*-attach-spike/` 的驱动脚本做回归。

## 13. 留给实现者的决定

- HTTP over UDS 服务端、WebSocket over UDS 客户端、文件监听所用的库及版本（现有依赖都没有）。
- 插件协议的具体字段、重连退避参数、长轮询超时（`$.http.fetch` 单次上限 30 秒）。
- 筛选控件与状态标记的视觉细节、提示文案的最终措辞。
- 活动信息与历史列表的合并实现，以及 Host 模块（`src/host/*`）与现有 `agent_chat`、`agent_history` 的职责拆分。
