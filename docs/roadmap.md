# 功能路线图

记录尚待实现的功能。每项写清场景、首期范围、方案要点与待定问题，足够判断值不值得做、排期时从哪里开始；不写实施步骤。

## 维护规则

- 在途状态为未排期、设计中、已排期。开始设计后，在条目中链接相关设计文档或讨论；部分交付后删去已完成的范围，全部交付后从索引和正文删除，并更新引用。
- 方案要点是记录时的判断，排期时以当时的代码与设计为准。
- 索引「涉及」列标记预计涉及的产品或模块。首期与后续扩展的模块不同时，在该列注明范围。
- 编号 `RM-xxx` 永久保留，不重排、不复用；下一编号为 `RM-010`，新增时递增。
- 别处已有清单的内容不重复登记：桌面精灵见[桌面精灵需求清单](desktop-pet-ideas.md)。

## 索引

| 编号 | 功能 | 涉及 | 状态 | 记录日期 |
|---|---|---|---|---|
| [RM-001](#rm-001) | 端口转发：主动探测与 Windows 验证 | desktop、Host | 未排期 | 2026-11-03 |
| [RM-002](#rm-002) | Codex：跟随 ChatGPT.app / VS Code 持有的线程 | Host、`codex-app-server` | 未排期 | 2026-11-03 |
| [RM-003](#rm-003) | Claude：进程释放时保住后台任务与定时任务 | Host | 未排期，先核实现状 | 2026-11-03 |
| [RM-004](#rm-004) | Slash 命令：iOS `/` 菜单与扩展命令 | iOS、Host、`codex-app-server` | 未排期 | 2026-11-03 |
| [RM-007](#rm-007) | Agent 状态上报与统一展示 | desktop、Host | 未排期 | 2026-11-11 |
| [RM-008](#rm-008) | 桌面变更审批与源码、文档批注（后续增强） | desktop、Host、协议 | 未排期 | 2026-11-12 |
| [RM-009](#rm-009) | 消息发送区统一上下文引用（后续增强） | desktop、Host、协议 | 未排期 | 2026-11-12 |

<a id="rm-001"></a>

## RM-001 端口转发：主动探测与 Windows 验证

状态：未排期。记录日期：2026-11-03。

### 剩余范围

桌面端点击远程回环链接确认转发、本机 `127.0.0.1` 监听、`PeerStreamKind::PortForward` 隧道及「设置 → 主机 → 概览」端口转发管理已交付。剩余待定与后续增强：

- 主动探测：Host 检测到 Agent 进程新监听回环端口后主动提示用户建立转发，而非仅依赖点击会话里的链接或手动添加端口。
- 权限策略：明确仅 owner 可用还是 controller 也可以建立转发，以及是否需要按端口单独授权。
- 端口重映射与校验：本机同号端口被占用改用临时端口时，校验 `Host` 头的开发服务器（如 Vite）可能拒绝请求，评估更明确的引导或代理头重写。
- Windows 验证：在 Windows 上实测本机回环监听与高并发连接行为。

### 参考

`ssh -L` 与 VS Code Remote 的端口转发；底层路由见[通信架构](architecture/communication.md)。

<a id="rm-002"></a>

## RM-002 Codex：跟随 ChatGPT.app / VS Code 持有的线程

状态：未排期。记录日期：2026-11-03。

### 场景

ChatGPT.app（桌面版 Codex）自己的 app-server 打开一个线程后会一直持有写锁，从不卸载空闲线程；ChatGPT iPhone App 的 Codex remote 也经它打开线程。此时 Meerkat 按写锁判定会话被别处持有（`crates/meerkat-host/src/occupancy.rs`），只能查看或 Fork，手机上显示“会话正在别处使用”，只有退出 ChatGPT.app 才能释放。VS Code 插件持有的线程同理。终端 TUI 走共享 daemon，Meerkat 已经能加入，不在本条范围。

### 首期范围

- 只做 follower：线程被 ChatGPT.app 或 VS Code 持有、且能找到 owner 时，经它们的 IpcRouter 跟随。Meerkat 不当 router，也不为自己持有的线程应答 owner 发现。
- 写操作（开回合、steer、中断、回审批）请 owner 代为执行；读取继续用 `thread/read` 与 rollout，不 `thread/resume`，不抢写锁。
- 找不到 owner 时维持现状：只能查看，可以 Fork。
- 设置里可以关闭。

### 方案要点

- IpcRouter 在 `~/.codex/ipc/ipc.sock`（Windows 为 `\\.\pipe\codex-ipc`），帧为 4 字节小端长度 + JSON。`initialize` 后用 `thread-owner-discovery` 找 owner，广播 following 后收到 snapshot，之后按 JSON Patch 增量更新；写操作是发给 owner 的 `thread-follower-*` 请求。
- 持有关系仍以 `~/.codex/thread-writer-locks/<id>.lock` 为准，现有占用检测已经在用。
- 现成参考：Agents Anywhere 仓库里的 `docs/codex-ipc-takeover.md`、`connector/connector/runtimes/codex/ipc/` 与只读探针 `devtools/codex-ipc/`。
- 第一步：用 AA 的只读探针，在本机当前版本的 Codex 与 ChatGPT.app 上核对握手、方法名与版本号。

### 风险与待定问题

- 协议私有、没有文档，方法版本表随 Codex 升级变化；要做版本检测，失败时退回只能查看。
- discovery 只有持有者应答，其余要等 router 的 10 s 超时，所以超时分不清“无人持有”和“持有者挂死”。
- router 随进程退出而转移，要处理断线重连并重新 following。
- snapshot 是桌面 App 的界面状态，怎样映射到 Host 的会话视图与审批模型。
- 审批同时出现在 ChatGPT.app 与 Meerkat 时，先答的生效，另一端怎样收回。
- 找不到 owner 时，要不要像 AA 一样用 `codex://threads/<id>` 让运行中的桌面 App 接手再跟随。
- 要不要反过来为 Meerkat 持有的线程充当 owner，让 ChatGPT.app 跟随 Meerkat。Meerkat 在会话空闲且用户离开时就释放进程，这个方向的冲突窗口较小。

<a id="rm-003"></a>

## RM-003 Claude：进程释放时保住后台任务与定时任务

状态：未排期，第一步是核实现状。记录日期：2026-11-03。

### 场景

Claude Code 一轮结束后，后台 Bash、后台 subagent、`ScheduleWakeup` / `CronCreate` 定时唤醒仍可能在同一个进程里运行或等待。Meerkat 在会话空闲且用户离开时立即释放进程（`agent_chat::RELEASE_AFTER` 为 0），让终端能马上接手。从代码看，空闲只判定用户是否还在这个会话、有没有回合在跑、有没有待审批（`crates/meerkat-host/src/agent_chat/worker.rs` 的释放判定），没有考虑后台任务。因此离开会话后，这些任务可能随进程一起结束，定时唤醒也不会再触发。

### 第一步

实测：在 Meerkat 里让 Claude 启动后台 Bash、后台 subagent 与定时唤醒，回合结束后离开会话，确认进程是否被释放、任务是否中断、界面上的 subagent 状态如何变化。

### 可能的方向

- 参考 Agents Anywhere 与 oxi 的做法：观察到后台任务时不释放，判据是 `task_started` / `task_progress` 出现、直到 `task_updated` / `task_notification` 给出终态；有定时任务时保留进程，直到确认没有待触发的任务。
- 与“终端能马上接手”的取舍：保留进程期间终端不能马上接手，界面要说明原因。

### 待定问题

- 后台任务事件在各 Claude Code 版本里是否一致；任务一直没有确认完成时，进程保留多久。
- 进程已经释放后，定时任务能否恢复（AA 只在 Connector 启动时重连登记过定时任务的会话）。
- 用户主动关闭会话时是否仍然结束后台任务，要不要提示。

<a id="rm-004"></a>

## RM-004 Slash 命令：iOS `/` 菜单与扩展命令

状态：未排期。记录日期：2026-11-03。

### 剩余范围

协议 `SlashCommandOption`、Host 侧 Claude/Codex/Antigravity 命令发现与 Codex 首期命令分派（`compact`、`review`、`rename`、`init`、动态 `skills`）以及 Desktop 输入框 `/` 菜单已交付。剩余项：

- **iOS `/` 菜单**：在 iPhone 输入框接入 `SessionConfiguration.slash_commands` 与带参命令（如 `review` 目标、`rename` 名称）的移动端输入交互。
- **动态刷新**：Claude 执行 `reload-skills` / `reload-plugins` 及 Codex 收到 `skills/changed` 后自动刷新会话命令列表。
- **Codex 扩展命令**：按需补齐 `review` 选分支/选 commit 列表、`goal`、B 类 experimental API（`stop`/`ps`/`plan`/`memories`/`voice`）及 C 类编排命令（`recap`、`side`/`btw`）。

命令分类与协议边界背景见 [Host 架构](architecture/remote-agent-host.md)。

<a id="rm-007"></a>

## RM-007 Agent 状态上报与统一展示

状态：未排期。记录日期：2026-11-11。

### 场景

同时运行多个 Agent 时，用户想在标签和状态总览中直接看见谁在工作、谁在等待处理、谁刚完成或出错。Meerkat 已有会话状态与 Mission Control。本条关注把同一套状态表示扩到能主动上报的外部 CLI、脚本和辅助 Agent。

### 首期范围

- 将外部上报的状态接入标签与 Mission Control，沿用等待处理和刚完成的提醒规则。
- 评估一种本机通用上报入口，用一个外部 CLI 或脚本验证「上报 → 会话归属 → 展示 → 退出后清理」。上报只提供状态，审批和问答能力仍由对应 runtime 决定。

### 方案要点

- 由 Host 将外部信号映射到现有状态与提醒模型，并按 Host、会话和运行实例区分。进程退出或来源失联后清理过期状态。已有 adapter 提供的结构化状态保留其优先级。
- Herdr Desktop 的 Core 从终端输出接收 OSC 7501 状态，再在标签和 Agent 列表中展示。Meerkat 可借鉴主动上报的设计，排期时再比较 OSC 7501 与现有本机 hook 或 IPC 的接入成本。[Herdr Core](https://github.com/herdrdev/herdr-core#status-comes-from-the-program)

### 待定问题

- 通用上报如何绑定到已有会话，以及如何表示没有会话历史的脚本或辅助 Agent。
- 重复上报、退出与断线怎样影响「刚完成」和「等待处理」，以及何时扩到 iPhone。


<a id="rm-008"></a>

## RM-008 桌面变更审批与源码、文档批注（后续增强）

状态：未排期。记录日期：2026-11-12。

### 剩余范围

桌面源码/Diff 选区批注、本文件批注管理条、审批卡片结构化 Diff 预览与批注加入[消息发送区](#rm-009)已交付。剩余项：

- **持久化与跨会话复用**：支持关闭应用后恢复未发送批注，以及在多个会话之间复用。
- **位置漂移追踪**：源文件被修改导致原行号偏移时，自动标明位置变化并保留原文摘录。
- **逐文件审批**：视各 Agent runtime 能力，评估对多文件变更请求提供逐文件预览与审批。

<a id="rm-009"></a>

## RM-009 消息发送区统一上下文引用（后续增强）

状态：未排期。记录日期：2026-11-12。

### 剩余范围

发送区统一引用芯片、预览/移除以及「引用上下文」选择器（会话消息、项目文件、[RM-008](#rm-008) 批注）已交付。剩余项：

- **来源跳转与跨会话引用**：点击已发送或草稿中的引用卡片跳回原消息或文件选区，并支持跨会话引用。
- **结构化引用协议**：将引用作为结构化字段纳入协议，便于客户端在历史消息中恢复富文本引用展示与跳转。
