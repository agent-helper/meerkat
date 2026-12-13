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
| [RM-001](#rm-001) | 端口转发：在本机访问远程 Host 的回环服务 | desktop、Host、协议、relay | 未排期 | 2026-11-03 |
| [RM-002](#rm-002) | Codex：跟随 ChatGPT.app / VS Code 持有的线程 | Host、`codex-app-server` | 未排期 | 2026-11-03 |
| [RM-003](#rm-003) | Claude：进程释放时保住后台任务与定时任务 | Host | 未排期，先核实现状 | 2026-11-03 |
| [RM-004](#rm-004) | Slash 命令：会话输入框的 `/` 菜单 | desktop、iOS、Host、协议、`codex-app-server`、`claude-code-sdk` | 未排期，调研已完成 | 2026-11-03 |
| [RM-007](#rm-007) | Agent 状态上报与统一展示 | desktop、Host | 未排期 | 2026-11-11 |
| [RM-008](#rm-008) | 桌面变更审批与源码、文档批注 | desktop、Host、协议（复用审批与消息链路） | 未排期 | 2026-11-12 |
| [RM-009](#rm-009) | 消息发送区统一上下文引用 | desktop、Host、协议（复用消息链路） | 未排期 | 2026-11-12 |

<a id="rm-001"></a>

## RM-001 端口转发：在本机访问远程 Host 的回环服务

状态：未排期。记录日期：2026-11-03。

### 场景

Agent 在远程 Host 上起了只监听回环地址的服务（开发服务器、预览页、调试面板），用户想在本机浏览器里打开。现在 desktop 点会话里的 `http://localhost:3000`，打开的是本机的 3000 端口。[链接预览设计](archive/superpowers/specs/2026-10-30-link-preview-design.md)把“链接指向 Host 本机、客户端却不在本机”留到远程 Host 落地后处理，本条就是这件事。

局域网直连时也可以让开发服务器监听 `0.0.0.0`、本机直接访问 `http://<Host 地址>:<端口>`，但很多开发服务器默认只监听回环地址或校验 `Host` 头，经 relay 时这条路也不通。转发的价值主要在这两种情况。

### 首期范围

- 只做 desktop。iOS 不做：Safari 是另一个 App，Meerkat 切到后台就被挂起，本地监听撑不住，除非引入 App 内浏览器。
- 目标只允许 Host 本机的回环地址（`127.0.0.1`、`::1`），不转发到 Host 所在局域网的其他机器，避免变成开放代理。
- 由用户确认后建立：在远程会话里点 `localhost` / `127.0.0.1` 链接时，提示“经 Host 转发后在本机打开”；设置 → 主机页列出当前的转发，可以关闭。
- desktop 与 Host 在同一台机器时不需要转发。

### 方案要点

```text
本机浏览器 → 127.0.0.1:<端口>（desktop 监听）
  → 该 Host 的经认证加密转发连接（拟复用 Iroh）
  → Host 连接它本机的 127.0.0.1:<端口>
```

- desktop 侧由 `meerkat-client` 只在本机回环地址监听，不暴露给本机所在的局域网。端口号尽量与远端一致，让校验 `Host` 头的开发服务器（如 Vite）不拒绝请求。
- 每台 Host 单独一条已认证的转发连接，内部复用多个流，按流做流量控制；不与 `/v1` 控制连接混用，免得大流量堵住控制与订阅消息。
- 中继路径应复用转发连接，为开发服务器可能打开的多条连接设置有界缓冲和并发预算。转发流量计入自部署 relay 的带宽。

### 待定问题

- 哪种设备角色可以用：只给 owner，还是 controller 也可以；每个端口是否要单独确认。
- 端口从哪来：只靠用户点链接，还是 Host 检测到 Agent 进程监听的端口后主动提示。
- 本机同号端口被占用、只能换端口时，校验 `Host` 头的服务会拒绝请求，怎么提示。
- Windows 上的监听与回环行为尚未验证。

### 参考

`ssh -L` 与 VS Code Remote 的端口转发。

端口隧道应同时支持 Iroh 直连和中继路径。底层路由见[通信架构](architecture/communication.md)。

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

## RM-004 Slash 命令：会话输入框的 `/` 菜单

状态：未排期，调研已完成。记录日期：2026-11-03。

### 场景

在 desktop 与 iOS 的会话输入框里输入 `/`，列出当前 Agent 可用的命令（内置命令、skills、插件命令），选中后执行，和在终端里用 Claude Code / Codex 一样。现在 Meerkat 没有命令菜单；历史里已执行的命令由 Host 读成 `notice`，客户端画成小标签（[会话目录](architecture/remote-session-catalog.md)）。

### 调研结论（2026-11-03）

两家命令的来源不同。

**Claude：CLI 提供列表，也负责执行。**

- `initialize` 控制请求的回答带 `commands`，每条为 `{name, description, argumentHint, aliases?, builtin?}`，官方 Agent SDK 的 `supportedCommands()` 读的就是它。Claude Code 2.1.316 本机实测返回 100 条：内置命令（`builtin: true`）加上当前目录可用的 skills 与插件命令，随会话与 cwd 变化。列表只含 headless 模式支持的命令，`/resume`、`/help` 等终端交互命令不在其中。
- 执行时把 `/name args` 当普通 user 文本发出，由 CLI 处理。这是 SDK 的用法，Meerkat 里尚未实测。
- `crates/claude-code-sdk` 的 `Client::server_info()` 已经保存这个回答，目前没有地方读 `commands`。

**Codex：App Server 没有命令列表，slash 命令由 TUI 实现。**

- TUI（`codex-rs/tui`，Rust；本身是 App Server 的 client，见 `app_server_session.rs`）的命令是写死的枚举 `slash_command.rs`，约 70 个，枚举顺序即菜单顺序，由 `chatwidget/slash_dispatch.rs` 分派。核对的是 openai/codex commit `c60cda3` 与本机 `codex-cli 0.166.0` 导出的 schema。
- skills 有列表：`skills/list`，变化时发 `skills/changed`；调用时在 `turn/start` 的 input 里放 `{type:"skill", name, path}`。0.166.0 的 schema 里没有列出自定义 prompts 的方法。
- 按实现方式分为四类：

| 类别 | 命令 | Meerkat 的做法 |
|---|---|---|
| A. 一两条 stable 请求 | compact（`thread/compact/start`）、review（`review/start`，目标为 uncommittedChanges / baseBranch / commit / custom）、rename（`thread/name/set`）、goal（`thread/goal/*`）、model、permissions / approve、new / fork / resume / archive / delete、skills、hooks（`hooks/list`）、mcp（`mcpServerStatus/list`）、apps（`app/list`）、plugins（`plugin/list`，官方标为开发中）、status / usage（`account/read`、`account/rateLimits/read`、`account/usage/read`）、logout、feedback、experimental | 补方法即可；GUI 已有对应功能的不进菜单（见下）。review 选分支、选 commit 的列表由 Host 用 git 取 |
| B. 需要 experimental API | stop / ps（`thread/backgroundTerminals/*`）、plan（`collaborationMode/list`）、memories（`thread/memoryMode/set`、`memory/reset`）、voice（`thread/realtime/*`） | stdio 的 `Client` 目前不声明 `experimentalApi`（daemon、`Query`、monitor 已声明）。0.166.0 的 stable 方法 106 个，含 experimental 共 179 个 |
| C. TUI 在请求之上自行编排 | init（把内置的 `assets/prompt_for_init_command.md` 当普通消息发出）、recap（起临时线程跑结构化 turn，`temporary_structured_request.rs`）、side / btw（从当前线程开旁支会话）、diff（TUI 在本地跑 git）、mention（插入文件引用，对应 `fuzzyFileSearch`）、copy / export | 读 TUI 源码移植逻辑；本地操作在 Host 上执行 |
| D. 终端界面专属 | vim、keymap、theme、title、statusline、pets、raw、tui、clear、quit / exit、cd / pwd、ide、presets、config、debug-config、rollout、test-approval、daemon、warnings、setup-default-sandbox、worktree、import、agents / multi-agents、app、daybreak | 不做，或 Meerkat 已有自己的版本 |

memory-drop / memory-update 在 TUI 里本身就是 stub，执行时报不可用。

菜单优先提供当前界面缺少的命令。已有独立入口的操作按现有 State/Action 处理。

**官方 Codex SDK 帮不上。** TS SDK 走 `codex exec`，Python SDK 只封装 App Server 原语，都没有 slash 命令（对照见 [Host 架构](architecture/remote-agent-host.md) §4.1.1）。Codex 的 Rust crate 也不能直接依赖：官方没有发布到 crates.io（那里的 `codex-app-server-protocol` 是第三方 fork 发的 0.63.0），git 依赖会带进整个 `codex-rs` workspace，TUI 逻辑又和 ratatui 界面耦合。做法是读 TUI 的 Rust 源码移植小段逻辑，按 Apache-2.0 注明出处。

### 方案要点

- 命令列表由 Host 生成，经协议按会话发给 desktop 与 iOS，客户端只负责渲染。Claude 取 `initialize.commands`；Codex 用 Host 维护的静态表（按 CLI 版本、experimental 开关与平台过滤），合并 `skills/list` 的结果。
- 执行：Claude 原样发送 `/name args` 文本；Codex 由客户端发命令 id 与参数，Host 映射为 App Server 请求或移植的编排逻辑。
- 会改变 Meerkat 已跟踪状态的命令（模型、强度、权限模式、新建 / Fork / 重命名会话）走现有 State/Action，不绕过 Host。
- Codex 命令表按 CLI 版本建立；升级 CLI 时 diff TUI 的 `slash_command.rs`，并重新导出 schema 对比所用方法。

### 待定问题

- 首期范围。初步想法：Claude 的列表去掉 GUI 已有的命令；Codex 做 A 类的 compact、review、skills、rename，加 C 类的 init。
- Claude 的 `/model`、`/clear` 等以文本执行时，Meerkat 显示的模型、会话 id 等状态怎么同步；这类命令是否从菜单隐藏、改走 Action。
- Claude 执行 `reload-skills` / `reload-plugins` 后，命令列表有没有更新通知；没有的话何时重新获取。
- 带参数的命令（review 目标、goal 条件）在 iOS 上怎么输入。
- 远程 Host：diff、review 目标列表、mention 的文件搜索都要在 Host 上执行。
- 是否开放 B 类的 experimental API：接口变动更快，要不要等它们进入 stable。

### 复现调研

- Claude 命令列表：在临时目录运行 `claude -p --input-format stream-json --output-format stream-json --verbose`，stdin 写入 `{"type":"control_request","request_id":"r1","request":{"subtype":"initialize","hooks":null}}`，读 `control_response.response.commands`。不发 user 消息就不会调用模型，也不留会话记录；会触发用户配置的 SessionStart hook，加 `--setting-sources= --strict-mcp-config --no-session-persistence`（即 Meerkat 探测模型与用量时的隔离参数）则不触发。
- Codex schema：`codex app-server generate-json-schema --out <dir>`，加 `--experimental` 则包含 experimental 方法；方法列表在 `ClientRequest.json`。
- Codex TUI 源码：sparse checkout openai/codex 的 `codex-rs/tui/src`，看 `slash_command.rs`、`chatwidget/slash_dispatch.rs`、`app_server_session.rs`。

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

## RM-008 桌面变更审批与源码、文档批注

状态：未排期。记录日期：2026-11-12。

### 场景

Agent 提出改动时，用户希望先看 diff 再批准或拒绝。审阅已经写入工作区的代码或文档时，也能直接选中一段内容留下批注，稍后把几条意见一起交给 Agent 修改。

### 首期范围

- 从会话审批卡片打开对应的变更，在审阅时批准或拒绝仍待处理的请求。审阅本机工作区时从现有「变更」侧栏进入。
- 直接查看源码、文档或 diff 时，选中一行或多行添加批注。允许暂存、编辑和删除批注。
- 选中一条或多条批注，加入目标会话的[消息发送区](#rm-009)，预览文件位置、摘录和意见后发送，让 Agent 据此处理。

### 方案要点

- desktop 负责审阅界面、批注和草稿。运行时审批复用 Host 与协议的待处理请求，按 Host 和会话回传决定，显示请求已在别处处理或失效的状态。
- 批注记录项目或 worktree、文件路径、选区和原文摘录。文件改动导致位置失效时，保留原摘录并标明位置变化。发送复用普通会话消息链路。

### 待定问题

- 首期是否支持关闭应用后恢复批注，以及在多个会话之间复用。
- 各 runtime 能提供哪些可预览的待审批变更，是否支持逐文件审批。

<a id="rm-009"></a>

## RM-009 消息发送区统一上下文引用

状态：未排期。记录日期：2026-11-12。

### 场景

用户在写下一条消息时，想直接引用 Agent 刚给出的某段建议或先前的需求。发送区提供引用入口，在写消息的同时选择上下文。发送后的消息保留具体摘录和来源。

### 首期范围

- 消息发送区提供「引用上下文」按钮。点击后在发送区打开选择器，浏览当前会话的消息，选择整条消息或在预览中选取片段，确认后加入当前草稿。
- 同一选择器可选取项目文件与 [RM-008](#rm-008) 的已保存批注。选文件时可在选择器内预览并截取片段。
- 每个会话草稿在发送区集中显示待发送的引用，可以预览、移除或混合添加多条引用。会话引用保留消息来源，文件引用保留项目或 worktree、文件路径与行号，批注同时保留审阅意见。Codex 与 Claude Code 共用这一交互。

### 方案要点

- desktop 用统一的引用表示管理选区和草稿。首期在发送时把正文、摘录、来源及批注意见组成普通用户消息，经现有 Host、协议和各 Agent adapter 发送。富文本展示与来源跳转可在客户端和协议层按需扩展。
- Codex IDE 扩展与 Claude Code 的 VS Code 插件都支持把选区作为消息上下文，可参考它们对摘录来源的呈现。[Codex 官方文档](https://learn.chatgpt.com/docs/developer-commands?surface=ide#extension-commands) · [Claude Code 官方文档](https://code.claude.com/docs/en/vs-code#automatic-context-from-your-selection-and-open-file)

### 待定问题

- 是否需要点击引用跳回原消息或文件选区，以及跨会话引用。
- 是否需要结构化引用协议，以便客户端恢复引用展示与跳转。
