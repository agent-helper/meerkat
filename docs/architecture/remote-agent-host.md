# Meerkat 执行主机（Remote Agent Host）架构设计

> 当前桌面使用 Rust + GPUI Kit，入口和交互边界见 [GPUI 与 Web 原型设计约定](../../desktop/docs/design/gpui-vs-html.md)。下文 egui/eframe 选型与进程内 Host 方案属于历史设计，不是当前开发指引。
>
> 2026-11-09 Host 现状。Host 由 `host/` 的 `meerkat-host` 作为独立服务运行。desktop 本机经 UDS / Named Pipe，desktop 与 iOS 远程经 Iroh QUIC 直连或使用 HTTPS Iroh relay。Agent 在 Host 所在机器调用，业务配置经 Host 协议修改，服务安装与启停使用共用 service-manager。当前入口和平台验收见[通信架构](communication.md)与 [Host README](../../host/README.md)。
>
> 正文保留 2026-10 中旬的总体设计与决策记录。独立 Host 的实现背景见[服务化设计](../archive/superpowers/specs/2026-10-31-host-cli-execution-design.md)。


> 原始设计记录｜2026-10-15，2026-10-17 增补官方会话接力｜当时 Claude 最小控制子集已通过离线验证，Claude 与 Codex CLI 的官方会话接入已完成 spike。
>
> 目标项目：Meerkat 单仓（原 `meerkat-desktop` 仓库，2026-10-28 并入单仓）。
> 文档位置：`docs/architecture/remote-agent-host.md`。
> 本文记录架构设计；其中的模块、类型、协议和表结构是设计输入，实际实现以源码为准（Agent 接入、远程控制与 Host 服务化已实施）。

## 1. 文档定位与证据等级

本文汇总“介绍 Codex Harness”会话和用户本次请求中的确定决策，并补充可供编码执行的设计建议。此前对话中将桌面技术栈写为 Tauri 的内容已被用户纠正，当时基线为 **Rust + egui/eframe**。

全文使用以下标签，编码时不得混淆：

| 标签 | 含义 | 实施方式 |
|---|---|---|
| 已决策 | 用户明确的目标、范围或已接受的选型方向 | 保持，变更时说明原因并确认 |
| 官方支持 | 本文所引官方资料明确描述的能力 | 仍须以锁定版本、配置和账户实测为准 |
| 建议设计 | 本项目拟自行实现的应用层机制 | 可结合现有代码调整，不得称为厂商功能 |
| 待验证 | 尚无项目级实验或充分证据 | 先做技术验证，不作为既有能力承诺 |

官方文档核对日期为 2026-10-15，4.5 节为 2026-10-17，4.1.1 节为 2026-11-03。本文不是已安装二进制的兼容性报告，也不证明任何账号具备特定模型或订阅权限。引用集中描述官方边界；其余应用层接口、状态机、远程协议、审批存储和恢复策略均属建议设计。

## 2. 目标、范围与非目标

术语统一遵循[架构索引的术语与角色](README.md#术语与角色)：Meerkat Host 中文称“执行主机”，在多机器架构中承担“执行节点”角色；desktop UI 与 iOS 属于“控制客户端”。Host 以独立服务运行，desktop 与 iOS 都经协议访问它。

### 2.1 核心目标【已决策】

控制客户端（desktop/mobile）能够调度 Host 所在机器上的 Claude、Codex，以及未来更多 Agent。Host 拥有实际项目目录、工具执行环境与任务生命周期；客户端承担发起任务、查看进度、补充输入、审批和取消等控制职责。Host 已按服务化设计以独立服务运行。

这里的“本地 Agent”指 Agent runtime 和工具在桌面运行，不代表模型本地推理，也不代表可离线完成任务。

### 2.2 当前范围【已决策】

- 桌面 GUI：Rust + egui/eframe。
- Rust Agent Host：统一管理 Provider、会话、任务、事件、审批和远程访问。
- 异步工作：Tokio，与 GUI 帧循环解耦。
- Codex：优先通过 Codex App Server 的 stdio JSON-RPC 集成。
- Runtime：优先复用用户已安装的 Codex CLI，支持手动路径与兼容性检查；首期不内置 Agent Core，也不开发运行时下载更新系统。
- Claude：以官方 Python SDK 的固定 commit 为行为基准，直接移植最小 stdio 控制子集到 Rust；社区 SDK 仅作参考，官方 TypeScript sidecar 仅作回退。
- 移动端：`meerkat-ios`，iPhone 优先，使用 Swift + SwiftUI 原生实现，通过经设备认证的远程连接访问 Agent Host。
- 客户端选型：排除跨平台及共享 UI 方案；未来 Android 以独立 `meerkat-android` 项目采用 Kotlin + Jetpack Compose 原生实现，Web 另行规划。
- 应用状态：SQLite 持久化。
- 扩展方式：Provider Adapter 与能力声明。
- 官方会话接力：优先让手机接着处理用户在官方 CLI / App 中开启的会话；做不到时才由 Host 自建并管理会话。接入方式与降级顺序见 4.5。

### 2.3 不纳入核心范围【已决策】

> 决策更新：2026-10-17。产品定位确认为“移动端多 Agent remote control”，优先支持官方会话，原“不附加既有会话”（D03）由 D15 取代。接入已运行会话只走官方扩展点，下列边界保持不变。

- 不抓取终端 UI，不以 PTY 自动输入或键盘注入作为主集成方式。
- 不依赖官方 App 内部数据库、私有 socket 或未公开协议，例如 Claude Code 的 daemon、Codex 桌面 App 的私有 stdio app-server。
- 不以“每次启动都要加参数”或“必须改用 meerkat 包装命令启动”作为主接入方式。
- 桌面端是否提供完整聊天输入界面是附加能力，不影响移动端调度闭环。

早期方案将多设备控制、多用户、推送通知、定时任务和复杂多 Agent 协作留作扩展。当前跨网络连接和中继见[通信架构](communication.md)。

## 3. 总体架构

下图为建议模块划分，箭头表示受控通信关系，不表示厂商提供整套架构。

```text
meerkat-ios（iPhone / SwiftUI）
  任务 / 会话 / 事件 / 审批
              |
        远程连接 + 设备身份认证
              |
Rust Agent Host -----------------------------------+
  Remote Gateway / Authentication / Authorization    |
  Command Service / Session Registry / Scheduler     |
  Approval Broker / Event Normalizer / Event Store   |
  SQLite / Process Supervisor / Provider Registry    |
  Runtime Resolver / Compatibility Check             |
              |                                     |
              +-- Codex Adapter                     |
              |     stdio JSON-RPC                  |
              |     Codex App Server 子进程         |
              |                                     |
              +-- Claude Adapter                    |
              |     官方 Python SDK 最小 Rust 移植（待验证） |
              |     stdio JSON 消息 / 双向控制       |
              |     Claude Code 子进程              |
              |                                     |
              +-- Session Link（接入官方会话，见 4.5） |
              |     Claude：meerkat-link plugin     |
              |       → Unix socket 上的 HTTP       |
              |     Codex：共享 app-server daemon（已 spike）|
              |                                     |
              +-- Future Provider Adapter           |
                                                    |
  egui/eframe GUI -- 本地受控接口 --------------------+
```

**分层【已实施】**：上图的 Host 是 library crate `crates/meerkat-host`，服务化设计见[服务化设计](../archive/superpowers/specs/2026-10-31-host-cli-execution-design.md)。

- desktop（`desktop/`）是进程壳与 UI：单实例锁、日志、`settings.json`、egui 窗口、托盘、精灵、设置页。它经 `meerkat-client` 以 `/v1` 协议访问 Host，不直接持有会话状态。
- `meerkat-host` 不依赖 GUI 库，不读命令行参数、不初始化 logger、不调用 `process::exit`、不持有单实例锁。会话、队列、审批、attention、live / daemon / history、adapters、runtime、`link.sock`，以及面向手机的 catalog、updates、`/v1` 控制、配对、局域网与 relay 都在这里。
- Host 由 `meerkat-host serve` 运行（实例锁、本地 IPC、`link.sock`），由 service manager 监督；手机与 desktop 的请求都不经过任何 UI 线程。`crates/meerkat-host/tests/headless.rs` 证明 Host 可不带桌面运行。
- 独立部署的 bin 在顶层目录 `host/`（package `meerkat-host-cli`，提供 `serve`、`status`、`pair`、`devices`、`install-service`、`start` / `stop` / `restart`、`upgrade` 等子命令），不进 `meerkat-host` library；见 [Host README](../../host/README.md)。
- 布局规则：顶层目录是产品，`crates/` 放被产品共用的 lib。

**边界原则【建议设计】**：移动端连接 Host，不直接连接各 agent runtime。Provider 负责各自 Agent loop、模型交互和工具语义，Host 负责产品层调度、权限入口和统一记录，避免再实现一套重复的 Agent loop。

### 3.1 模块职责

| 模块 | 职责 | 边界 |
|---|---|---|
| egui/eframe | 配对二维码、已配对设备与踢出、在线状态、任务概览、本地审批及可选输入 | 不阻塞等待网络、数据库或子进程 |
| Remote Gateway | 连接握手、版本协商、身份校验、命令入口、变化通知 | 不透传任意 Provider RPC |
| Command Service | 校验请求、鉴权、幂等、持久化任务意图 | 接收成功不等于执行成功 |
| Session Registry | Host Session 与 Provider Session 的映射 | 不宣称跨 Provider 原生历史兼容 |
| Scheduler | 排队、并发限制、工作区锁、取消和失败协调 | 不替代模型内部任务规划 |
| Provider Registry | Adapter 注册、版本与能力状态 | 不凭产品名称猜测能力 |
| Runtime Resolver | 查找已安装 runtime、处理手动路径、记录来源与兼容结果 | 不接管既有进程，不默认下载或更新用户安装 |
| Session Link | 发现官方会话，经官方扩展点接入、转发事件与审批，判断能否 resume / fork | 只用官方扩展点；不抓终端、不读私有协议 |
| Process Supervisor | 启动、健康检测、退出、重启退避、进程树清理 | 重启进程不等于恢复原执行现场 |
| Approval Broker | 挂起请求、呈现上下文、原子裁决、回传与审计 | 不扩大 Provider 原权限 |
| Event Normalizer | 原生事件转统一事件、保留来源标识 | 不强行抹平 Provider 差异 |
| Persistence | 应用状态、事件日志、游标、审批与恢复索引 | 不替代 Provider 原生会话文件 |

### 3.2 GUI 与 Tokio 的关系

建议使用有界命令 channel 和状态快照连接 GUI 与 Host。异步任务更新状态后触发 egui repaint；不在每帧阻塞轮询或启动 runtime。文件、进程和数据库操作放在合适的异步或阻塞工作线程。

核心服务应不依赖 `egui::Context`；通过可替换通知接口使 GUI 获得更新，为未来独立后台服务保留空间。

## 4. Provider 集成与官方能力边界

### 4.1 Codex App Server

【官方支持】官方文档描述 stdio JSONL 传输及初始化握手，并提供 thread、turn、流式事件、中断与服务端审批请求。当前页面将 TCP WebSocket 标为 experimental and unsupported，也描述了 Unix socket。本文采用 stdio，不依赖其他传输或所谓稳定的 Rust in-process 嵌入接口。[官方 App Server 文档](https://learn.chatgpt.com/docs/app-server)

【建议设计】Rust 使用独立子进程启动 `codex app-server`，不为该连接开放网络端口。stdout 仅用于协议，stderr 单独收集并脱敏。持续读取消息，区分 response、notification 和 server request；以请求 ID 匹配响应，不能假设一问一答严格交替。

建议主流程如下，具体字段以锁定版本 schema 为准：

```text
启动子进程
→ initialize 请求并等待成功 → initialized 通知
→ thread/start 或 thread/resume
→ turn/start
→ 持续处理事件和反向审批请求
→ turn/completed 后检查终态
```

`turn/completed` 的方法名不能单独代表成功；应检查结果中的状态。Adapter 保存原生 thread/turn/item ID，避免移动端依赖原生结构。不得将自建远程协议直接当作 Codex RPC，也不得将“App Server”误认为普通 REST HTTP 服务。[官方接入流程](https://developers.openai.com/siwc/token-sharing-open-source/codex-app-server)

【待验证】锁定版本的 schema 导出方式、错误枚举、审批响应、恢复条件、同进程多 thread 隔离及并发限制。首期建议以运行任务为隔离单位启动进程，空闲时可退出；是否采用共享进程池由测量决定。进程隔离不等于文件系统或凭据隔离。

#### 4.1.1 与官方 Codex SDK 的关系【官方支持 / 已决策】

> 核对：2026-11-03，[openai/codex `sdk/`](https://github.com/openai/codex/tree/c60cda34a3ba6975f698d63da9e8ca8a1616f0c9/sdk) 源码（commit `c60cda3`）、官方 [Codex SDK](https://learn.chatgpt.com/docs/codex-sdk) 与 [App Server](https://learn.chatgpt.com/docs/app-server) 页面，及本机 `codex-cli 0.166.0` 导出的 schema。

Codex 与 Claude 的官方接口层次相反。Claude 的 stdio 控制协议没有正式文档，官方接口是 Agent SDK，所以 4.2 移植 SDK。Codex 的 App Server 本身是文档化接口：可按 CLI 版本导出 JSON Schema 或 TypeScript 定义，VS Code 插件也基于它；官方 SDK 是其上的薄封装。`crates/codex-app-server` 与 Python SDK 的底层 `CodexClient` 处在同一层。

官方 SDK 有两个：

| | TypeScript `@openai/codex-sdk` | Python `openai-codex` |
|---|---|---|
| 底层 | 每轮 spawn 一次 `codex exec --experimental-json`：prompt 写入 stdin，从 stdout 读 JSONL；续接为 `exec resume <id>`（`sdk/typescript/src/exec.ts`） | 常驻 `codex app-server --listen stdio://`，JSON-RPC（`sdk/python/src/openai_codex/client.py`） |
| 事件 | exec 的精简事件：`thread.started`、`turn.*`、`item.*` | App Server 原始 notification |
| 审批 | `approvalPolicy` 只作为 config 传入，没有审批回调 | 高层 `Codex` 只有 `auto_review`（on-request 加自动审查）与 `deny_all`（never）；底层 `CodexClient` 的同步 `approval_handler` 未传入时，命令与文件审批一律 accept |
| 中断与 steer | 只能用 AbortSignal 结束进程 | `steer`、`interrupt` |
| Runtime | 查找 `@openai/codex` 平台包，或使用指定路径 | 依赖固定版本的 `openai-codex-cli-bin`，stable 版本号与 CLI 一致 |

官方定位（Codex SDK 页面）："Use the Codex SDK to automate coding tasks, including jobs in CI. Use the Codex app server to build custom clients that handle authentication, conversation history, approvals, and streamed agent events." App Server 页面同样写明自动化与 CI 用 SDK。

【已决策】meerkat 不使用官方 Codex SDK（D05）：

- TS SDK 基于 `codex exec`，每轮一个进程，没有人工审批，也不能 steer。
- Python SDK 与本项目是同一协议，换用只会多出 Python runtime 与固定版本的 CLI；它的高层 API 不提供人工审批，也没有 daemon transport（4.5、Session Link 3）。

【建议设计】可参考之处：

- 方法覆盖：本 crate 尚未发送 `thread/compact/start`、`thread/name/set`、`thread/goal/*`、`review/start`、`skills/list`，补充时以 Python SDK 的封装作对照。App Server 没有命令列表：Codex TUI 的 slash 命令是 TUI 里写死的枚举（`codex-rs/tui/src/slash_command.rs`），由 `chatwidget/slash_dispatch.rs` 分派，多数转成上述 App Server 请求（TUI 本身是 App Server 的 client），`/init` 则把 TUI 内置的一段 prompt 当普通消息发出。做 `/` 菜单需自行维护命令到方法的映射，skills 取自 `skills/list`。Claude 则在 `initialize` 的回答中给出 `commands`，`/name` 原样发送即可。命令分类与方案见[路线图 RM-004](../roadmap.md#rm-004)。
- 版本基线：本 crate 按 `0.162.0-alpha.17.2` 导出的 schema 校对。官方 SDK 与 CLI 同版本发布；升级 CLI 时重新导出 schema，对比所用方法。
- 外部文本：Python SDK 把不可信的外部内容作为单独的 `ExternalMessage` 输入；接收手机、通知等外部文本时可参考。

### 4.2 Claude Rust stdio：移植官方 Python SDK 最小控制子集

> 决策更新：2026-10-15。以官方 Python SDK 为唯一行为基准，直接移植最小控制子集到 Rust；替代此前“社区 Rust SDK 经审查后 fork 自维护”的路线。已实现最小 Rust 控制 crate 与 adapter，并进行离线 fake CLI 验证；真实 CLI 尚未验收。完整 Host 仍未实现。

**基线**：[anthropics/claude-agent-sdk-python](https://github.com/anthropics/claude-agent-sdk-python/tree/c10b52c674e5c709c7263544b38e8a5dad10e01d)，源码版本 `0.2.167`，commit `c10b52c674e5c709c7263544b38e8a5dad10e01d`。这是源码与测试参考基线，不是 CLI 兼容版本承诺。源码已在临时目录只读审阅，未引入项目依赖；社区 Rust SDK 仅作参考，不作为默认依赖或 fork 基底。

**接入方向**：Rust 启动 Claude Code executable，通过 stdio JSON 消息进行双向控制。Claude runtime 继续负责 agent loop、模型交互和工具执行。默认交付不需要 Python/Node/Bun sidecar，也不包含 Claude runtime 下载更新系统；首期使用已安装的 CLI。

**协议边界**：公开 CLI 支持 JSON/流式调用；完整控制消息参考上述固定 SDK commit。stdio 本身不等于稳定协议保证，也不把 Claude 控制消息称为 Codex JSON-RPC。迁移行为、序列化格式和关键测试，不逐行模拟 Python 的类层次、anyio 或异常机制。Rust 使用 Tokio、serde 和受控任务生命周期。

```text
Host → crates/meerkat-host/src/adapters/claude/ → crates/claude-code-sdk/ → stdio → Claude Code
       产品状态与事件映射        最小控制协议客户端（离线测试）
```

底层 crate 与 desktop 同仓库开发、构建和分发，不另拆仓库。Host 和移动端协议不依赖其 wire 类型。实施时保留官方 MIT 许可证、版权、准确 commit、移植文件映射和本地差异记录。

#### 4.2.1 模块移植范围

| 官方 Python 模块 | Rust 规划 | 首期范围 |
|---|---|---|
| `types.py`、`_errors.py` | `options.rs`、`wire.rs`、`error.rs` | 必要启动配置、控制 envelope、错误与审批字段；payload 保留未知字段 |
| `_internal/transport/subprocess_cli.py` | `command.rs`、`codec.rs`、`process.rs` | 结构化启动、JSONL 分帧、stdin/stdout/stderr、EOF、关闭和退出回收 |
| `_internal/query.py` | `control.rs`、`approval.rs`、`session.rs` | initialize、请求关联、双向路由、can_use_tool、control_cancel_request、interrupt、单轮/会话状态 |
| `_internal/message_parser.py` | `wire.rs`、`events.rs` | session init、流式/普通消息、result、后台任务状态；未知事件保留 |
| `client.py` | `client.rs` | connect、发送输入、接收事件、审批回答、中断、显式 resume、幂等 close |
| `_task_compat.py` | Tokio 任务与进程 owner | 只移植取消、清理和任务归属语义，不模拟 Python 调度层 |
| 对应 `tests/` | crate 内离线契约测试与显式真实 CLI 测试 | 分帧、路由、审批竞争、多轮、中断、恢复和异常退出 |

不移植通用 hooks 框架、SDK 内进程 MCP server、自定义工具装饰器、会话文件扫描/修改、SessionStore/transcript mirror、fork/rewind、运行中换模型或权限、prewarm、runtime 自动下载与更新。外部 MCP 仅在实际需要且经过验证时通过显式配置传递，不实现 Rust 内进程 MCP 桥。

首期文本输入；图片/附件留扩展位但不宣称支持。AskUserQuestion 等交互问题不假定等于工具许可：在基线实验中确认其机制，未实现前声明不支持并显式报错，不用自动许可假装已回答。

#### 4.2.2 必须保留的行为与本地差异

- 读取循环独立运行，不在处理审批时等待用户。原生 request ID 与本地进程 generation 共同标识审批，过期或旧进程回答无效。
- 处理 `control_cancel_request`，撤销挂起审批；CLI 放弃请求后不再回传迟到决定。审批首期只支持允许原输入或拒绝，不开放修改输入或持久权限规则。
- initialize 成功前不发送用户任务。控制请求有 deadline、唯一 ID 和超时清理；断线或子进程退出使等待中的请求失败。
- `result` 是一轮结果，不代表整个进程/会话退出，也不证明后台任务全部结束。接收后台生命周期事件；缺少可信结束信息时保留不确定状态，不自动宣布整项任务成功。
- 中断 ACK 不等于任务已结束；等待后续 result/状态确认。中断、审批撤销和退出分别建模。
- close 幂等，先停接单与结束输入，再有界等待、升级终止并 wait 回收。调用者 future 被取消时，进程 owner 仍执行清理；不能只依赖异步 Drop。
- 消息、队列和日志有界；达到限额时显式失败并清理，不静默丢失审批或终态。普通未知事件保留原文，未知控制请求回协议错误；缺少必要 envelope 字段属于协议错误。
- CLI 配置来源、权限模式和环境变量显式选择；不继承绕过权限设置。（2026-10-17：桌面上由 meerkat 启动的会话改为与终端一致，继承用户的配置、权限模式与登录 shell 环境，见 D16。）可加载配置的范围与 SDK 默认值差异记入移植记录，不承诺所有工具都会触发审批。

#### 4.2.3 验证与兼容策略

先固定 SDK source commit，再记录实际可用的 CLI 版本与平台。使用官方测试场景和脱敏 golden fixtures 验证协议，默认测试不调用模型、不安装 runtime、不读取真实用户凭据。真实 CLI 测试显式启用，隔离项目与配置，认证使用官方支持的方法，不复制用户登录材料。

必须通过：初始化、流式输出、连续两轮、审批允许/拒绝、等待审批时中断、control_cancel_request 后迟到回答、运行中断、异常退出、显式 session ID 恢复；补充后台事件晚于 result、输出背压、路径带空格及 Windows native executable 用例。

兼容范围由测试确定，不能照抄 Python SDK 的最低版本常量。升级时对比官方 transport/query/types 与相关测试，不追求整个 SDK 的全量 parity。官方 TypeScript SDK sidecar 仅是未来可重新评估的备选，不预留目录、依赖或构建内容，不自动回退或改变权限。

离线验证结果见 [Claude 控制离线记录](../archive/verification/claude-control-results.md)。

### 4.3 权限与认证不能凭经验推断

【官方支持】Claude 的权限模式、规则、hooks 和 `canUseTool` 共同决定工具权限；部分调用会在回调前被允许或拒绝。不能把 `canUseTool` 当作天然拦截所有调用的总开关。[官方 Permissions 文档](https://code.claude.com/docs/en/agent-sdk/permissions)

【建议设计】分别维护 Host 设备认证与 Provider 模型认证。Provider 凭据由官方 runtime 的认证存储机制管理，优先使用其支持的系统安全存储；移动端只获得 Host 访问凭据。Codex 可按 4.4.4 的条件尝试复用已有登录状态，但不得推断所有 Provider 均支持，也不得向用户承诺订阅额度自动适用于本应用。首期验证也可采用官方允许的 API key 方式。官方 Claude SDK 概览对第三方产品提供 claude.ai 登录或额度另有明确限制，分发前须核对适用方式。[官方认证说明所在概览](https://code.claude.com/docs/en/agent-sdk/overview)

【官方支持】2026-10-17 核对 [Legal and compliance](https://code.claude.com/docs/en/legal-and-compliance)，有两段与本项目直接相关：

- 使用 Agent SDK 等构建产品的开发者“should use API key authentication”；Anthropic 不允许第三方开发者在自己的应用里提供 Claude.ai 登录，也不允许 “route requests through Free, Pro, or Max plan credentials on behalf of their users”，不得收集、存储或中转 Claude.ai 凭据或会话 token。
- 同一节也写明，这不妨碍终端用户用自己的 Claude 订阅登录**未经修改的** Claude Code 二进制。在产品中运行 Claude Code 需遵守商业条款：二进制不得修改，不得去掉、禁用或限制其内置认证方式，不得替用户支付、转售或中转 Claude 用量。

【建议设计 / 待确认】据此，Claude 侧原以 4.5.3 的 plugin 接入为主：请求由用户自己登录、未修改的官方 Claude Code 发出，meerkat 不接触凭据。2026-10-25 起撤销了插件热接入（插件只上报，见 [Claude 接入插件](claude-link-plugin.md)），由 Host 通过 SDK 拉起 Claude 进程的 Resume、Fork、Owned 成为 meerkat 控制 Claude 的唯一路线。这条路线属于灰色地带，分发前需要二选一：要求用户为这些路线配置 API key，或向 Anthropic 确认用订阅登录是否适用。产品名称和图标不得使用 Claude Code 或 Anthropic 的名称与 logo。以上是对条款的工程理解，不是法律意见。

### 4.4 运行时复用与 Runtime Resolver

#### 4.4.1 交付边界【已决策】

Rust + egui Agent Host 负责发现、启动和管理外部 Agent Runtime，首期不引入 `codex-core` 或其他 Agent Core 的进程内依赖。使用 Codex App Server 不要求本项目编译或分发 Codex Core，也不需要另装一份独立 App Server：已安装的 Codex CLI 可通过 `codex app-server` 启动服务，再由 Rust 客户端通过 stdin/stdout 通信。[官方启动与传输说明](https://learn.chatgpt.com/docs/app-server)

这里复用的是可执行文件和适用的运行环境，Adapter 仍启动并监督自己的子进程，本身不连接已有 Codex CLI / Desktop 会话；接入已运行的官方会话由 4.5 的 Session Link 负责。npm、Homebrew 或独立分发的 CLI 均可作为候选来源，是否可用取决于实际路径、启动环境与兼容检查。

```text
Meerkat
├── egui GUI
├── Rust Agent Host
│   ├── Runtime Resolver → 路径 / 来源 / 版本 / 兼容结果
│   ├── Process Supervisor
│   └── Provider Adapters
│       ├── Codex → 已安装 CLI → app-server / stdio
│       └── Claude → 最小 Rust 控制客户端 → stdio → 已安装 CLI（待验证）
└── SQLite
```

Claude 复用 runtime 发现与配置抽象，但其 executable 选择、控制协议握手、版本兼容及认证须独立验证，不能直接照搬 Codex 的启动方式。TypeScript sidecar 的运行时与打包仅在启用回退方案时评估。

#### 4.4.2 来源与选择顺序【建议设计】

| 优先级 | 来源 | 首期策略 |
|---|---|---|
| 1 | 用户手动指定的 Codex 可执行文件路径 | 最高优先级，验证失败时展示错误，避免静默切换到其他安装 |
| 2 | 系统已安装的 Codex CLI | 默认自动发现，记录最终绝对路径与安装来源 |
| 3 | Codex Desktop 内部打包的二进制 | 后续可选兼容来源，首期不自动依赖 |
| 4 | 应用自行下载或分发的 Codex Runtime | 后续扩展，首期不实施下载、更新与回滚系统 |

系统发现先检查进程 `PATH`，再按平台检查已知安装目录。macOS 从 Finder 启动时不能假定具有交互式 shell 的 `PATH`；需考虑 Homebrew、npm 自定义 prefix 和用户安装位置，未知位置由手动路径兜底。Windows 单独验证可执行文件、安装 shim 及其启动依赖，不把 Unix 路径规则直接移植过去。

Resolver 返回明确的候选来源与失败原因；存在多份安装时按稳定规则选取并显示实际版本。使用结构化参数启动，路径包含空格也不得拼接成 shell 命令。用户路径配置通过项目既有 State/Action 和原子保存机制接入，发现与探测不得阻塞 GUI。

Desktop App Bundle 内部文件布局不作为稳定集成契约。即使找到能启动的文件，也需要重新验证资源依赖、权限和更新后的兼容性；不能将某个私有路径写成产品保证。自行分发 runtime 则另行评估许可、签名、平台架构和更新责任。

#### 4.4.3 版本与协议兼容性【建议设计 / 待验证】

```text
用户路径或系统发现
→ 检查路径与启动条件
→ codex --version（有超时）
→ 启动 codex app-server
→ initialize 请求成功 → initialized 通知
→ 检查 Adapter 必需的接口与字段
→ ready / auth_required / incompatible / unavailable
```

版本号仅用于初步筛选和诊断，不代替协议检查；能够启动 `app-server` 或完成握手，也不能证明所有目标接口都受支持。以经过验证的版本/schema 组合维护 Adapter 兼容范围；必要时结合该 CLI 导出的 schema 和受控技术实验确认 thread/turn、审批、中断与恢复语义。初始化的 client capabilities 不是服务端全部能力清单，未知能力仍标记 unverified。[官方初始化与版本对应 schema 说明](https://learn.chatgpt.com/docs/app-server)

普通发现流程只做有界、低副作用探测，不为检查兼容性自动提交模型任务或执行工具。完整能力实验放在阶段 0 的隔离工作区。探测结束后关闭临时进程；stderr 与错误输出脱敏，超时、权限不足、缺失启动依赖和协议不兼容分别展示。

用户可能独立升级 CLI。每次启动重新确认实际版本与兼容结果；运行中的 Attempt 保留当次路径、版本和进程 generation，不在执行中热切换 runtime。升级不兼容时提示切换到受支持安装或手动指定路径，不自动降级或覆盖用户的 CLI。

#### 4.4.4 认证与配置复用【建议设计 / 待验证】

Codex 官方认证存储可位于 `CODEX_HOME` 下的文件或 OS credential store。因此，同一用户、相同有效 `CODEX_HOME`、认证存储配置和系统凭据访问权限下，可尝试让 App Server 使用已有登录状态；实际可用性需通过目标安装验证。相同目录本身不足以保证系统凭据可访问，CLI 与 Desktop 的登录状态也不作无条件等同。[官方认证与凭据存储说明](https://learn.chatgpt.com/docs/auth)

Host 通过 runtime 支持的账户状态与认证流程判断是否需要登录，不解析或复制 `auth.json`，不把 token 保存到 SQLite 或传给手机。需要重新认证时引导官方流程；共享 runtime 不代表共享一个正在运行的 Desktop 进程，也不代表产品自动获得任何订阅权限。

明确记录 runtime 使用的配置目录与配置加载策略；生产环境复用用户配置和隔离验证使用独立配置目录应分别处理。探测不得修改用户配置或登录状态，技术验证不得把现有凭据复制到隔离目录。

#### 4.4.5 首期交付范围【已决策】

首期只实现自动发现已安装 runtime、允许用户指定可执行文件路径、检查版本与必需接口兼容性。未发现可用 Codex 时，展示原因并引导用户按官方 CLI 安装说明安装；安装后可以重新检测。Desktop 内部路径回退和应用管理 runtime 不作为首期验收条件。

这进一步支持选择 stdio：它允许 GUI 与用户 CLI 复用同一安装文件，用户可独立更新，Rust 应用无需嵌入 Agent Core。进程内集成会引入源码依赖、构建和版本耦合，不作为首期替代方案。

### 4.5 官方会话接力（Session Handoff）

> 2026-10-17 新增。Claude 与 Codex CLI 的接入均已完成 spike，见 [Claude](../archive/verification/claude-attach-spike.md) 与 [Codex](../archive/verification/codex-attach-spike.md) 验证记录；Codex 桌面 App 仍不可接入。

#### 4.5.1 术语与降级顺序【已决策 / 建议设计】

| 术语 | 含义 | 原会话进程 | 官方对应 |
|---|---|---|---|
| Attach（热接入） | 接入正在运行的官方会话，终端和手机同时在线 | 继续运行 | Claude Remote Control、`codex --remote` |
| Resume（冷接力） | 原进程已退出或空闲，Host 启动新进程续写同一 session id | 已退出 | `claude --resume`、`thread/resume` |
| Fork（分叉接力） | 会话被占用又接不进去时，复制历史开新会话 | 不受影响 | `--fork-session`、`thread/fork` |
| Owned（自建） | Host 自己创建并管理 | — | 4.1、4.2 的 Adapter |

【已决策】优先接力官方会话，做不到才自建。【建议设计】按 Attach → Resume → Fork → Owned 依次尝试。Attach 目前只用于 Codex 共享 daemon；Claude 不做 Attach（2026-10-25 撤销），按 Resume（原进程已退出）→ Fork → Owned。每条链路在能力声明（5.2）中标出实际能力，手机端隐藏或禁用不支持的操作。SDK / app-server 这条线继续承担 Resume、Fork 和 Owned，不因增加 Attach 而废弃。

#### 4.5.2 接入成本分级【建议设计】

| 等级 | 用户要做什么 | 能得到什么 |
|---|---|---|
| 零接触 | 什么都不做 | 只读观察（transcript、活动会话列表）；Claude 还可经 inbox socket 以“其他会话”身份投递消息 |
| 一次性安装 | 在 meerkat 设置里打开“连接 Claude Code / Codex”，安装插件或 hooks，可随时卸载 | 实时事件、审批、以用户身份发消息 |
| 每次启动附加 | 启动时加参数（如 Claude Channels） | 不作为主路线 |
| 包装启动 | 改用 meerkat 的命令启动（Happy 式） | 不作为主路线 |

默认只用前两级。安装会写入用户配置，必须由用户在 GUI 中显式确认，并提供状态检查与卸载。

#### 4.5.3 Claude Code：meerkat-link plugin【官方支持 / 已 spike】

> 2026-10-25：热接入已撤销，meerkat-link 现在只上报通知（见 [Claude 接入插件](claude-link-plugin.md)）。本节的 spike 结果保留作历史。

Claude Code 的 plugin 可以包含 mod，即在 Claude Code 进程内运行的 JS/TS 事件处理器。mod 在 CLI、Desktop App 的 Code tab、VS Code 扩展以及 `-p` / Agent SDK 中都会运行；插件安装后，已打开的会话需执行 `/reload-plugins` 才会加载。[官方 Mods 文档](https://code.claude.com/docs/en/plugins/mods/overview)

meerkat-link 用到的接口和 spike 结果（Claude Code 2.1.302）：

| 需求 | mod 接口 | 结果 |
|---|---|---|
| 连接 Host | `$.http.fetch(url, { socketPath })`，走 Unix socket 上的 HTTP；`session.start` 中启动长轮询 | 通过。`socketPath` 必须是绝对路径，且受 macOS `sun_path` 104 字节限制 |
| 手机发消息 | `$.prompt.submit({ text, asUser: true })`：以用户本人身份开始一轮；会话忙时等到空闲再开始 | 通过。空闲时投递后数十毫秒内开始 turn；忙时排在当前 turn 之后 |
| 实时输出 | `turn.start`、`turn.step`（流式 chunk：text / tool / stop）、`turn.complete` | 通过 |
| 终端输入镜像 | 观察 `prompt.submit`，`e.origin` 区分终端输入（`composer`）与插件 | 通过 |
| 审批（推荐） | `classic.PermissionRequest`：终端原生对话框照常显示，手机与终端谁先答谁生效 | 通过，手机先答与终端先答两种顺序都验证 |
| 审批（备选） | `tool.check` 在返回 `ask` 前挂起等手机决定，超时后交给终端对话框 | 通过；但等待期间终端只显示 spinner，无法在本地审批 |

已确认的限制：

- mod API 在类型文件中标注 EARLY ACCESS，可能随版本变化。需要锁定已验证版本范围，并在 Settings 中做加载健康检查。组织可以通过 managed settings 禁用用户安装的 mod。
- 终端先答时，`classic.PermissionRequest` 的处理函数不会收到 abort，之后到达的手机决定会被 Claude Code 忽略。mod 需要观察工具实际执行（如 `tool.call`），通知 Host 撤销手机端的待审批项。
- `$.prompt.submit` 发起的输入在终端显示为一行 “Prompt from the meerkat-link plugin” 加上用户消息，终端用户能看到来源。
- 用户在终端中断（Esc）后，Claude Code 有意拒绝插件发起新 turn：`$.prompt.submit` 返回 `{ drop: "the session was stopped and nobody has sent input since" }`，直到终端有人输入一轮。手机端应把它显示为“会话已在终端停止”，并提供 Fork，而不是当作失败重试。
- 手机 deny 或终端 Esc 之后，模型有时会把后续相似请求当作“绕过拒绝”而不执行。mod 和 hooks 两种注入方式下都出现过，不稳定复现。deny 的 message 应写明这是用户针对这一次操作的决定。
- 中断（`$.turn.abort`）、AskUserQuestion 转发，以及 Desktop App 和 VS Code 中的行为尚未验证。

其他 Claude 接入方式的结论：

| 方案 | 安装 | 结论 |
|---|---|---|
| settings hooks：`PermissionRequest`，加上 `asyncRewake` 的 `SessionStart` / `Stop` | 写一次用户 settings，文件变更会自动生效 | spike 通过：审批与终端对话框并行，空闲时可唤醒会话。注入内容在终端显示为 “Stop hook feedback”，以 hook 反馈而不是用户消息进入会话。无流式输出，只能读 `transcript_path`。每个 `Stop` 都会新起一个等待进程，Host 需让旧的退出。用户中断时不触发 `Stop`，收件箱会断开到终端下一轮结束。作为 mod 不可用时的降级 |
| Cross-session inbox socket | 零安装，v2.1.224 起默认开启 | 消息被标记为来自其他会话，不能批准权限；文档只公开了 socket 路径与 auth 行，消息帧格式未公开。不作为主路线 |
| Channels | 每次启动加 `--channels` 或开发参数 | 不作为主路线 |
| Remote Control | Anthropic 官方远程 | 无第三方 API，与 meerkat 并存 |

模型调用仍由用户自己登录的官方 Claude Code 完成，meerkat 不持有也不转交 Claude 凭据。分发前仍需按 4.3 核对官方对第三方产品的使用条款。

#### 4.5.4 Codex【官方支持 / 已 spike】

> 2026-10-17 已在 `codex-cli 0.163.0-alpha.10.2` 上验证 CLI TUI 的接入，见 [Codex 官方会话接入验证记录](../archive/verification/codex-attach-spike.md)。
>
> 2026-10-19 Session Link 3 已实现 meerkat 作为共享 daemon 的客户端（只连接已在运行的 daemon，从不拉起），在 `codex-cli 0.163.0` 的真实 daemon 上验证，见 [Session Link 3 验证记录](../archive/verification/session-link-3-results.md)。

- **CLI TUI**：Codex 有共享的本地 app-server daemon（`codex app-server daemon`，feature `daemon_auto_start` 为 stable；据 openai/codex PR #47179，v0.157.0 起 `codex` 默认连接或拉起这个 daemon，可用 `--no-daemon` 关闭）。控制 socket 为 `~/.codex/app-server-control/app-server-control.sock`，上面跑的是 WebSocket（标准 HTTP Upgrade 握手，每条 JSON-RPC 一个 text frame），协议与 4.1 相同。spike 验证结果：
  - `thread/loaded/list` 加 `thread/read` 按 cwd 找到 TUI 的 thread，`thread/resume` 即可加入。TUI 同 cwd 下还有一个 `ephemeral` 的辅助 thread，没有 rollout，需要过滤掉。
  - 客户端 `turn/start` 发的消息在 TUI 里显示为普通用户消息，没有来源标记；TUI 里输入的每一轮也完整推送给客户端，包括流式 delta。
  - `turn/steer`（带 `expectedTurnId`）能改变运行中的 turn；`codex queue --thread <id>` 能排队消息。
  - 审批请求同时发给客户端和 TUI，谁先答谁生效，其余方收到 `serverRequest/resolved`。
  - TUI 里按 Esc 中断后，客户端可以立即发起新的一轮，没有 Claude 那样的限制。
- **接入前提与限制**：
  - 用户若带 `-c`、`--enable`、`--disable` 或 `--search` 启动 TUI，它会退回嵌入模式，不走 daemon，这类会话只能 Resume 或 Fork。
  - daemon 会在 `~/.codex/packages/app-server-daemon/` 复制一整套 CLI（约 325 MB），并加载用户完整的 Codex 配置（MCP server、插件、`notify`）。由 meerkat 拉起 daemon 前要向用户说明。
- **桌面 App（ChatGPT.app）**：内部以私有 stdio 启动 app-server，不使用共享 daemon，第三方无法作为客户端接入；官方的手机控制是 ChatGPT Remote。
- **Codex hooks**（feature `hooks` 为 stable）：`PermissionRequest` 可以 allow/deny；`Stop` 返回 block 时会生成一条作为新用户 prompt 的续写；用户自己添加的 hook 需要在 `/hooks` 中审核信任一次。待验证：桌面 App 的 app-server 是否执行用户 hooks。如果执行，就能为桌面 App 的会话提供审批和回合结束时的排队消息。[Codex Hooks](https://learn.chatgpt.com/docs/hooks)

#### 4.5.5 发现与占用检测【建议设计 / 待验证】

- Claude：`claude agents --json` 列出活动会话（pid、sessionId、cwd、kind、busy/idle），用于发现会话和 Resume 前的占用检测。装了 meerkat-link 的会话在 `session.start` 时主动向 Host 注册。`~/.claude/sessions/<pid>.json` 是内部文件，只作诊断参考。
- Codex：使用 `thread/loaded/list`；Resume 前验证 `thread-writer-locks` 如何仲裁两个进程。
- 会话被占用又无法 Attach 时，默认提供 Fork，并提示用户原会话仍在终端运行。

#### 4.5.6 业界做法与官方 IDE 的行为【调研，2026-10-17】

官方客户端之间也不做本机 attach：

- **Claude Code VS Code 扩展**（2.1.301 源码）：每个标签页通过内嵌的 Agent SDK 自己拉起 CLI 进程，打开历史会话就是 `--resume`。它扫描 `<配置目录>/sessions/<pid>.json` 判断会话是否被其他进程（终端、其他窗口、Claude App）持有；被持有时提示 “This conversation is still open somewhere else…”，用户可以等待对方释放，或 “Open here anyway” 在第二个进程里 resume。相关 issue #22202（attach 到运行中的进程）、#75723 均未被接受，#49246 记录了两个进程写同一 transcript 导致回复分叉。
- **Claude Desktop 与 JetBrains**：同样没有本机 attach；Desktop 打开终端里的会话前要求先关闭终端会话。官方唯一的实时接入是 Remote Control：一个会话进程挂多个 surface（类型中的 `session.attach`，surface 含 `mobile`），经 Anthropic 中继，客户端只限官方。

第三方方案按机制归类：

| 机制 | 代表 | 改启动方式 | 往运行中的会话发消息 | 审批 | 评价 |
|---|---|---|---|---|---|
| 包装启动 | Happy、Omnara（已弃用） | 要 | 只能重启进程（SDK `resume` 与本地 `--resume` 来回切） | 远程模式下能 | 本质是自动化的冷接力；Omnara 以“跟不上 Claude Code 更新”为由弃用 |
| 终端转发 / 注入 | VibeTunnel、claude-squad、coder/agentapi、Claude-Code-Remote | 要（PTY 包装或 tmux） | 模拟键盘输入 | 在终端界面里按键，或自动确认 | 违反 2.3 的边界 |
| 只用 hooks | Claude Island、CodeIsland、Vibe Island 等刘海 app | 不要 | 不能自由发消息 | 能 | 只做状态和审批 |
| 读 transcript | claude-code-viewer、CloudCLI | 查看不要 | 不能实时，发送时另起进程 resume | 不经手 | 只读 |
| mod | Plannotator、ai-maestro | 装一次插件 | 能（`$.prompt.submit`） | 能 | Plannotator 用 `$.http.fetch` 长轮询本机 loopback 服务，与 meerkat-link 同一模式；尚未见用于手机远程控制的 mod |
| Codex daemon | `codex --remote`、`codex queue`、ChatGPT Remote | 不要 | 能 | 能 | 官方路线，见 4.5.4 |
| 自带 Codex app-server | Remodex、Happy 的 Codex 模式 | 要 | 只限自己拉起的 thread | 能 | 与 4.1 的 Owned 相同 |

## 5. 统一 Provider 接口【建议设计】

以下是语义契约，不是可直接编译的 Rust 代码，也不是任一厂商 SDK 的实际 API：

```text
AgentProvider
  describe() -> ProviderDescriptor
  health() -> HealthStatus
  open_session(SessionSpec) -> SessionBinding
  resume_session(SessionBinding) -> ResumeOutcome
  start_task(TaskSpec, AttemptContext) -> RunHandle
  submit_input(RunHandle, UserInput) -> InputOutcome
  interrupt(RunHandle) -> InterruptOutcome
  resolve_approval(ApprovalBinding, Decision) -> ResolutionOutcome
  events(RunHandle) -> NormalizedEventStream
  shutdown(ShutdownPolicy) -> ShutdownOutcome
```

### 5.1 接口约束

- 所有操作返回结构化错误与可重试类别；非幂等执行不可因超时自动重发。
- `open_session` 可产生 deferred binding：某些 Provider 只有首次运行后才能给出原生 ID。
- `RunHandle` 引用 Host attempt、进程 generation 和原生运行标识，不把 PID 当作持久身份。
- `submit_input` 区分空闲会话的新任务、运行中 steering 和工具要求的用户回答；不支持的语义返回 `UnsupportedCapability`。
- `interrupt` 表示请求中断，最终状态需由 Provider 结果或进程确认；不得立即宣称取消成功。
- 事件流与响应并行处理，审批等待期间仍能接收取消、心跳及其他事件。
- 保留受限 `provider_extension` 命名空间用于差异；不向移动端开放通用任意 RPC 隧道。

### 5.2 能力声明

```text
ProviderDescriptor
  provider_id, adapter_version, runtime_version, protocol_version
  health: ready | auth_required | incompatible | unavailable | degraded
  capabilities:
    session_resume, interrupt, text_stream, tool_progress,
    approvals, user_questions, active_turn_input,
    usage_reporting, artifacts, concurrent_sessions
```

能力宜包含 `supported / unsupported / unverified`、限制及验证版本；能力为 supported 仍可能被配置或账号限制。模型清单不能当作账户实际可用性证明。默认隐藏或禁用 unverified 能力，并向用户解释原因。

更换 Provider 时创建新 Session；如用户希望迁移上下文，可显式提供摘要作为新输入，但不承诺原生历史、隐藏状态或工具上下文无损迁移。

## 6. 会话、任务与执行模型【建议设计】

| 实体 | 含义 | 关键字段 |
|---|---|---|
| Host（执行主机） | 承载会话与 Agent Harness 执行服务，在多机器架构中承担执行节点角色 | host_id、版本、在线状态 |
| Workspace | 本地登记并授权的工作区 | workspace_id、canonical_path、policy_ref |
| Session | 同一 Provider 下的长期上下文 | session_id、workspace_id、provider_id、binding、status |
| Task | 用户一次目标明确的请求 | task_id、session_id、input、request_id、state |
| Attempt | 一次实际启动或重试 | attempt_id、task_id、generation、native_run_id、outcome |
| Approval | 单个待裁决操作 | approval_id、attempt_id、native_binding、expires_at |
| Event | 可回放的状态与输出记录 | stream_id、seq、type、payload、关联 ID |
| Artifact | 任务产物或引用 | artifact_id、task_id、类型、受控位置、摘要 |

一个 Session 可有多个 Task；Task 可以有多个 Attempt，但只有显式重试才创建新 Attempt。首期同一 Session 同时仅一个活动 Task，含等待审批的 Task，避免历史交错。

### 6.1 状态机

```text
queued → starting → running ↔ waiting_approval
                         ↔ waiting_input
running / waiting_* → cancelling → cancelled
starting / running / waiting_* → succeeded | failed | interrupted
执行状态无法确认 → recovery_required
queued → cancelled
```

- `succeeded`：Provider 明确成功结束；任务要求的测试和交付结果另存，不把正常退出等同于代码正确。
- `failed`：获得明确错误，保留错误类别、原生状态和可重试提示。
- `interrupted`：运行被打断且已确认停止；不表示文件改动撤销。
- `recovery_required`：崩溃或通信失联后无法确认运行结果，必须核对状态，不能伪造成功或立即重跑。
- `waiting_approval` 与 `waiting_input` 是仍存活执行的等待状态；一个 Attempt 可有多个 PendingRequest，状态为其聚合视图。

Task 终态与 Attempt 终态分开记录。重试前保留旧 Attempt，说明可能已发生的工具副作用。手机连接状态与 Task 状态完全独立。

### 6.2 调度与工作区并发

首期建议每个工作区最多一个可能写入的活动任务，等待审批仍占锁。跨工作区可并行，受全局进程数、Provider 限流和资源上限约束。只读并行、Git worktree 隔离及自动分支属于后续优化。

工作区锁只能约束本应用的任务，不能阻止外部编辑器或 shell 改文件。记录运行前后的 Git 状态或文件摘要用于提示冲突；不要通过自动 reset 或回滚覆盖用户已有改动。

## 7. 移动端协议与事件【建议设计】

### 7.1 自有远程协议

移动端与 Host 使用版本化 `/v1` protobuf 应用协议，独立于 Codex JSON-RPC 和 Claude Code stdio 控制协议。客户端发送请求并接收回复，收到变化通知（`updates`）后按需重读。应用消息定义见 [proto/meerkat/v1](../../proto/meerkat/v1/) 与[远程控制协议](../../crates/meerkat-host/src/protocol/README.md)，远程握手与 framing 见[统一连接 v1](../protocol/connectivity-v1.md)。

### 7.2 统一事件结构

早期曾建议把 Provider 事件统一为 JSON 流。现行协议用 protobuf 表示会话、审批和工具结果等业务状态，变化通知提示客户端重新读取。输出应独立表示工具失败、审批与最终状态，用量缺失时显示 unknown。

### 7.3 断线重连、幂等与背压

早期曾考虑按事件游标重放。现行客户端重连后重新订阅并读取快照。请求重试和预算以[远程控制协议](../../crates/meerkat-host/src/protocol/README.md)与[统一连接 v1](../protocol/connectivity-v1.md)为准。

## 8. 审批与用户输入【建议设计】

### 8.1 权限分层

Host 的设备授权、工作区边界与 Provider 的工具权限、sandbox/运行环境限制同时生效。手机批准不能放宽桌面管理员策略或绕过原生拒绝。只设定 cwd 也不构成 sandbox，工具和 shell 可能访问其他路径；实际隔离依赖受验证的 Provider/OS 机制。

审批用于执行操作授权；用户问题用于补充需求。二者共享 PendingRequest 基础设施，但保持不同类型与响应 schema，不能把普通用户回答当作执行许可。

### 8.2 审批生命周期

```text
Provider 发出待决请求
→ Adapter 保存原生请求绑定
→ Host 持久化 Approval + approval.requested
→ 手机或本地 GUI 展示并提交决定
→ Host 鉴权并原子抢占 pending 状态
→ Adapter 回传原生决定
→ 记录实际回传/确认结果并广播
```

Approval 至少绑定 host、session、task、attempt、进程 generation、原生 request ID、规范化操作摘要和有效期。呈现工具名、命令/参数、工作目录、文件改动或权限范围；缺失信息明确显示，不能靠模型文字补造执行内容。

建议 Host 内部决定为 `allow_once / deny / cancel_task`，再按 Provider 支持映射。只有确认等价时才提供 session scope；不能把一次许可自动扩展为长期授权。

- 两设备或桌面与手机同时审批时，使用数据库条件更新确保单一胜者，后到请求返回已处理。
- Attach 链路中，官方终端本身也能审批（4.5.3）。以 Provider 实际生效的结果为准：终端先答时，由 Session Link 把“已在终端处理”回报给 Host，撤销手机端的待审批项。
- `decision_recorded`、`reply_sent` 与 `provider_resolved` 分别记录。手机选择允许不等于工具已经执行。
- 过期默认拒绝；手机离线可以等待到期限或由桌面处理，不自动放行。
- Provider 取消、任务结束或进程 generation 改变后，使旧审批失效。不可把数据库中的旧 request ID 回传给新进程。
- 如无法证明原生执行会在审批前停住，应关闭该远程操作能力；不得先执行后补审批。
- 终止审批不能保证撤销此前副作用；取消结果中应保留已发生操作信息。

对于“敏感操作必须逐项询问”的产品要求，必须验证 Provider 的 hooks/规则/模式组合确实覆盖目标工具。仅显示已收到的原生审批，不能推导为 Host 已完整约束所有执行。

## 9. 持久化与恢复【建议设计】

### 9.1 SQLite 数据分层

| 表/集合 | 保存内容 |
|---|---|
| hosts、devices | Host 身份、设备公钥/凭据引用、撤销状态、授权范围 |
| workspaces | 授权目录、策略引用、工作区状态 |
| sessions、provider_bindings | Host 会话、原生 ID、Provider/协议版本、恢复元数据 |
| tasks、attempts | 输入、请求关联、状态、执行时间、退出原因、错误 |
| commands | 幂等键、输入摘要、接收结果与关联对象 |
| events | 追加事件、seq、必要输出及来源 |
| pending_requests、approval_decisions | 原生绑定、有效期、裁决、回传与审计 |
| artifacts | 产物描述、受控路径、大小、摘要 |
| subscriptions | 可选设备消费游标 |

SQLite 保存 Host 的产品状态和可恢复索引；原生对话历史仍由 Provider 维护。只备份 SQLite 不保证能恢复完整 Agent 上下文，恢复说明需包含原生状态依赖、凭据引用、版本和工作区。

建议事务内写入命令/状态变更和对应事件，然后发送事件；数据库采用版本化 migration、约束和索引。可评估 WAL 与单写入队列，但要设置 busy timeout、日志轮转、磁盘预算与备份策略。原始输出、prompt、diff 可能包含秘密，需按权限存取并定义保留期限；不在 SQLite 明文保存 API key 或设备 bearer token。

### 9.2 崩溃窗口与恢复规则

数据库事务不能与外部 Provider 执行原子提交。采用先持久化调度意图、再发起运行的方式，同时显式处理“请求可能已送达但原生 ID 尚未存下”的不确定窗口。

Host 启动后：

1. 获取单实例所有权，打开数据库并完成 migration，防止两个 Host 同时调度。
2. 将遗留 starting/running/waiting/cancelling Attempt 标为待核对；确认旧进程的真实归属和存活，不能仅凭 PID 操作进程。
3. 若仍可连接同一有效执行通道，则按能力核对；否则结束原生 PendingRequest 的有效性并记录未知结果。
4. 具备恢复条件时可准备原生会话 resume，但不自动重放上一条有副作用的用户请求。
5. 无法确认结果时保留 `recovery_required`，呈现日志与工作区变化，再由用户选择继续或重试。

恢复对话历史、事件补发、进程重启、文件回滚是四种不同能力。进程死亡后原工具回调、shell 子进程和执行现场不保证可恢复；审批表可供审计，不等于恢复原阻塞调用。

## 10. 远程安全与连接拓扑【建议设计】

### 10.1 首期信任模型

建议先服务单个桌面所有者和其已配对手机。Host 以普通用户运行，远程功能由本地显式启用。项目内容、模型输出、工具返回和日志均视为不可信数据，不能据此扩大设备权限或执行隐藏控制指令。

### 10.2 连接方式

远程 desktop 与 iOS 通过 Iroh QUIC 直连或经 Iroh relay 连接 Host。中继仅转发加密流量，业务认证和授权由客户端与 Host 完成。Provider 接口留在 Host 内部，远程业务入口要求设备认证。拓扑和服务边界见[通信架构](communication.md)。

### 10.3 局域网配对与发现【已决策 / 建议设计】

首次配对使用 Host 创建的限时、单次邀请，iOS 可扫码，desktop 可粘贴邀请链接。地址与中继用于路由，信任由配对时校验的 Host 业务身份建立。配对入口和配置见 [Host README](../../host/README.md)，邀请与握手规范见[统一连接 v1](../protocol/connectivity-v1.md)。

### 10.4 身份、授权与防重放

- Host 的业务身份与 Iroh 网络身份分开。远程连接校验签名绑定和设备持钥证明，私钥存于受保护的位置。签名输入和防重放规则见[统一连接 v1](../protocol/connectivity-v1.md)。
- Host 以已认证连接确定设备身份，按设备角色和对象权限校验命令、订阅与资源访问。撤销设备关闭其现有连接，释放订阅和资源授权，并阻止重连。
- 使用请求幂等键、审批唯一绑定和有效期限制应用层重放。邀请和私钥须从日志中排除。

### 10.5 执行与数据边界

只允许选择本地登记的 workspace_id；路径解析需防目录穿越与符号链接逃逸，下载产物采用受控引用，不接受任意绝对路径。shell 参数用结构化参数传递，不拼接移动端输入生成启动命令。

Provider 启动环境使用允许列表，避免向 agent 子进程注入无关秘密。（2026-10-17 更新：Host 在桌面上启动的 agent 改为与终端一致，使用用户登录 shell 的环境，见 D16 与 [Session Link 设计](../archive/superpowers/specs/2026-10-17-session-link-design.md)；远程入口的其余限额与脱敏要求不变。）对消息大小、输出量、并发数、连接数、任务时长和磁盘占用设置限额；鉴权失败限速。日志、错误和诊断导出应脱敏，prompt/diff 的敏感性不能因属于“日志”而忽略。

产品界面提供暂停接收新任务、取消任务、吊销设备和关闭远程入口的本地控制。模型文本不能直接变成协议命令；从仓库加载的配置、hooks、MCP 或 Skills 也需要明确加载策略和信任边界。

## 11. 后台运行与进程生命周期【建议设计 / 待验证】

核心要求是手机离线或切后台后，已接收任务仍可在桌面继续；不据此承诺桌面退出、睡眠或关机后仍能执行。

| 状态 | 建议产品行为 | 能力边界 |
|---|---|---|
| 手机断线/切后台 | Host 继续运行，事件持久化，审批按策略等待或过期 | 不依赖手机持续在线 |
| GUI 窗口关闭 | 明确选择继续后台或结束 Host | 关闭窗口与退出进程需分别定义 |
| Host 正常退出 | 停止接单、协调取消/等待、落盘、清理进程树 | 不承诺保留活动执行 |
| Host 崩溃/系统重启 | 按恢复流程核对并展示未确认任务 | 不自动重跑副作用 |
| 桌面睡眠/断网 | 显示暂不可达，恢复后核对运行状态 | 不保证持续执行或自动唤醒 |

### 11.1 两种运行形态

**首期建议**：同一个桌面进程中使用独立 Host 核心与 Tokio runtime，GUI 最小化时继续工作。关闭最后窗口后是否保留进程、是否需要托盘或菜单栏入口，按目标平台验证；不假定 eframe 默认满足。

**后续可选**：独立 `agent-host` 后台进程，GUI 成为本地客户端。由 OS 服务机制管理；macOS 可评估用户级 LaunchAgent，其他平台另行设计。此时本地 IPC 同样需要身份与权限检查，数据库由 Host 单写，GUI 不独立调度。

后台化需要验证代码签名、Node/runtime 路径、GUI 与后台环境变量差异、安全存储访问、登录/注销行为、文件访问权限和更新兼容。不能仅把子进程设为 detached 就宣称已完成后台架构。

### 11.2 正常退出与升级

停止接收新任务后，先请求 Provider 中断，等待有界时间，再按进程归属升级为强制终止；保留未知结果和可能残留进程信息。不能把所有子进程退出强行写成 succeeded。

应用管理的 Adapter 和 Rust 协议客户端固定发布版本，并记录经过验证的 runtime 兼容范围。用户自管 CLI 可以独立升级，Host 在下次启动时重新检查兼容性，不静默替换其安装；活动任务继续绑定原进程。应用自身升级或未来应用管理 runtime 的替换优先在空闲期进行，升级前备份必要状态并准备回退；数据库不兼容时拒绝旧版本直接写入。

## 12. 实施阶段与验收【建议设计】

### 阶段 0：项目差异评估与 Provider 技术验证

先读取 meerkat 的项目指引、Rust workspace、GUI/runtime 结构和现有远程能力，形成差异清单。确认本文建议如何落到现有代码，不预设仓库中不存在相关模块。

先验证 Codex runtime 自动发现、手动路径、版本检查和初始化握手，覆盖 Finder 启动环境与多安装来源；未安装时提供官方安装引导。分别用锁定版本完成 Codex 与 Claude 最小实验：启动、鉴权、简单任务、流式输出、工具请求、需要审批的操作、取消、结束、显式 session ID 恢复与异常退出。记录平台、版本、配置、实际字段和结果，不在记录中包含凭据。

官方会话接力（4.5）同属阶段 0：

- Claude：meerkat-link plugin 的连接、注入、流式事件与审批，以及 settings hooks 降级方案（2026-10-17 已完成，见验证记录）；待补手机端中断（`$.turn.abort`）、AskUserQuestion、Desktop App 与 VS Code。
- Codex：CLI TUI 经共享 daemon 接入（2026-10-17 已完成，见验证记录）；待补桌面 App 是否执行用户 hooks、Resume 时 writer lock 的行为、多客户端重连与背压。
- Claude 冷接力：终端退出后 SDK `--resume` 是否正常，`claude agents --json` 做占用检测是否可靠。

**验收**：两 Provider 的官方边界和限制有可复现实验；待验证能力保持 unverified。审批或恢复未通过时明确阻塞对应功能，不通过切换宽松权限掩盖问题。

### 阶段 1：本地 Host 核心

实现领域模型、Runtime Resolver、Provider 契约、进程监督、调度、SQLite、事件和审批；以 fake Adapter 覆盖状态机，再接真实 Provider。GUI 提供 runtime 路径设置、检测结果、基本状态和本地操作入口。首期不实现 runtime 下载更新系统。

**验收**：本地提交任务并看到输出、审批、取消与终态；同 Session/工作区并发受控；进程异常不丢失任务记录；数据库重开可读历史。

### 阶段 2：移动端端到端闭环

实现安全连接、设备配对、能力展示、Session/Task 操作、变化通知与审批。移动端选型见 D13，现行连接验收见[通信架构](communication.md)。

**验收**：手机扫码完成首次配对，可分别调度两种 Provider，在已授权工作区完成任务。断线后重新读取状态，重连避免重复创建任务。手机审批回到正确的原生请求，Host 即时撤销设备授权并拒绝越权访问。

### 阶段 3：可靠性与后台

补齐崩溃核对、过期审批、磁盘预算、慢客户端背压、进程树退出、版本检测、GUI 关闭语义和安装更新流程。

**验收**：故障注入后无静默成功、无旧审批放行、无自动重复副作用；平台运行矩阵记录窗口关闭、睡眠、注销、重启后的实际行为。

### 阶段 4：扩展

再考虑更多 Provider、独立后台服务、worktree 并行、多设备协作、推送及更复杂任务编排。新增 Provider 通过同一契约验证套件，不强迫实现其不支持的能力。

### 12.1 重点验证用例

| 场景 | 预期 |
|---|---|
| 手机重发同 request_id | 返回同一 Task；不同内容返回冲突 |
| 手机断线但任务继续 | Host 保存进度，手机重连后读取当前状态 |
| 两端同时审批 | 只接受一个决定并记录最终回传结果 |
| 审批后 Provider 进程立即崩溃 | 不将许可视为工具完成，进入核对流程 |
| 原生启动成功、ID 落盘前 Host 崩溃 | 不自动重跑，标记结果不确定 |
| 取消与正常完成竞争 | 记录实际结果，不强制覆盖成功/失败 |
| 慢客户端与大量输出 | 内存有界，终态和审批可恢复 |
| 越权 workspace、路径逃逸、撤销设备 | 服务端拒绝，审计可追踪 |
| 邀请过期、重复使用或已取消 | 拒绝配对 |
| 撤销在线设备 | 立即断开，重连被拒 |
| 对端身份与配对记录不符 | 拒绝连接 |
| iOS 本地网络权限被拒，邀请仅含 LAN 候选 | 显示主机不可达，见 [iOS 配对与连接](../../ios/docs/architecture/ios-client.md#3-配对与连接) |
| SDK 自动允许工具 | 检验权限策略，避免误以为回调覆盖全部 |
| 版本升级导致未知事件/字段 | 保持解析安全，必要时标记不兼容 |
| Finder 启动时 PATH 缺少 CLI | 可从平台已知目录发现，或由用户指定路径 |
| 手动路径无效、多份 CLI 安装 | 明确展示选中路径与错误，不静默覆盖手动选择 |
| CLI 可返回版本但握手/接口不兼容 | 不标记 ready，显示兼容性原因 |
| 用户独立升级 CLI 或已有认证不可用 | 下次启动重新检测，必要时引导官方认证，不复制凭据 |

## 13. 已决策事项

| 编号 | 决策 | 理由 |
|---|---|---|
| D01 | 保持 Rust + egui/eframe | 符合用户当前项目，无 Tauri 迁移需求 |
| D02 | 移动端调度，桌面执行 | 复用桌面项目、工具与文件环境 |
| D03 | ~~不附加既有 CLI/App 会话~~（2026-10-17 由 D15 取代） | 原理由：用户曾撤销该需求 |
| D04 | Rust Host 统一管理 Provider | 把产品层调度与各家运行时分离 |
| D05 | Codex 优先 App Server stdio JSON-RPC | 使用官方集成面，便于父进程管理且无需本地网络监听；官方 Codex SDK 定位自动化与 CI，TS 版基于 `codex exec`，Python 版是同一协议的封装（4.1.1） |
| D06 | 以官方 Python SDK 固定 commit 为基准，移植最小控制子集到 Rust | 社区 SDK 仅作参考；同仓库维护，官方 TS sidecar 仅为回退 |
| D07 | 移动端经认证的远程连接访问 Host | 支撑双向交互。当前方案见[通信架构](communication.md) |
| D08 | SQLite 保存产品状态 | 支撑任务历史、审批审计与断线恢复 |
| D09 | Provider Adapter 支持未来扩展 | 统一基础语义，同时保留能力差异 |
| D10 | GUI 与 Agent Host 核心解耦 | 远程任务不依赖渲染帧，保留后台演进空间 |
| D11 | 首期复用已安装 Codex CLI，不嵌入 Agent Core | 降低构建与分发耦合，沿用 App Server stdio 集成面 |
| D12 | 首期提供自动发现、手动路径与版本/接口检查 | 未安装时引导官方安装，下载更新和 Desktop 内部路径回退后置 |
| D13 | `meerkat-ios`：iPhone 优先，Swift + SwiftUI 原生实现 | 客户端轻量，优先系统交互和平台集成，排除跨平台及共享 UI |
| D14 | Android 按需创建独立 `meerkat-android` 原生项目 | 使用 Kotlin + Jetpack Compose，各端共享协议契约与测试样例，不共享客户端实现 |
| D15 | 优先接力官方 CLI / App 中的会话，做不到才自建（4.5） | 产品定位为移动端多 Agent remote control：用户在官方工具里开始，打开 meerkat 后在手机上接着处理 |
| D16 | 桌面上由 meerkat 启动的会话（新建、Resume、Fork）的配置、权限与环境和用户在终端里启动的一致 | 用户要求“一样”：加载 settings、CLAUDE.md、MCP、Codex config.toml，并使用登录 shell 环境 |
| D17 | 早期局域网扫码配对与发现方案已退役 | 现行连接和配对见 §10.2–§10.3 |
| D18 | 早期曾考虑通过账号实现跨网络访问 | 跨网络连接现由 Iroh 直连或中继承载，设备授权仍由 Host 管理 |
| D19 | 配对邀请限时、单次使用，设备授权可撤销 | 具体邀请行为以[统一连接 v1](../protocol/connectivity-v1.md)为准 |

这些决策确定的是架构方向，不意味着各版本接口、认证方式或后台行为已经在 meerkat 中验证。

## 14. 待决定与待验证清单

| 类别 | 事项 | 决定/验证依据 |
|---|---|---|
| 项目现状 | meerkat 已有模块、约束与运行时组织 | 读取仓库和项目 AGENTS.md 后评估 |
| 版本 | 官方 Python 源码基线、Rust 移植与外部 runtime 兼容范围；sidecar 仅为回退 | 官方发布说明、类型/schema、兼容实验及用户 CLI 升级复测 |
| 认证 | Codex 现有认证复用条件、两 Provider 允许的登录/API key 方式 | 官方资料、配置目录与系统凭据访问实验，不承诺订阅复用 |
| 隔离 | 文件、网络、shell 和配置加载的真实边界 | 负向权限实验及目标 OS 能力 |
| 审批 | 哪些操作会询问、可否严格拦截、拒绝/超时语义 | 锁定版本逐项验证 |
| 取消 | 中断响应与子进程/工具终止的关系 | 运行中和等待审批时测试 |
| 恢复 | session ID 与原生文件依赖、异常恢复限制 | 重启与损坏/缺失状态实验 |
| 并发 | 按任务进程成本、会话并发与限流 | 实测内存、启动时延、隔离性 |
| iOS 实施 | 前后台恢复和长会话展示 | [iOS 客户端架构](../../ios/docs/architecture/ios-client.md)，iPhone 真机验证 |
| 网络 | 各平台的连接与服务验收 | [通信架构](communication.md) |
| 后台 | 关闭窗口、退出、托盘、登录启动与睡眠策略 | 用户期望及平台实验 |
| 数据 | 保留期限、加密、备份、删除与日志导出 | 本地数据敏感度和存储预算 |
| 分发 | 首期 CLI 发现规则、Rust 移植的上游 MIT 许可与 commit、Claude runtime 来源；回退 sidecar 的打包方案 | 目标平台与实际启动验证，Codex 首期无需捆绑或自动下载 |
| 扩展 | 更多 Provider、多用户、多设备协作、推送 | 首期闭环完成后另行排期 |
| 接力 | Claude 接入以 mod 为主还是 settings hooks 为主；mod API 版本兼容范围；插件分发方式（本地 marketplace 或 GitHub）；组织策略禁用 mod 时的提示 | 4.5.3 spike 结果、Claude Code 版本跟踪 |
| 接力 | Codex 桌面 App 用户 hooks、writer lock 仲裁、daemon 的安装与配置说明（4.5.4） | Codex spike 后续项 |
| 条款 | Host 经 SDK 拉起 Claude 的 Resume / Fork / Owned 能否用用户订阅登录，还是必须用 API key | 4.3 的条款核对；分发前向 Anthropic 确认 |

## 15. 给接手 Codex 的执行指引

本文是架构设计输入，不是要求立即重写项目的施工指令。接手项目后先完成以下工作：

1. 读取项目指导与现有实现，核对 Rust + egui/eframe、Tokio、状态存储和远程功能现状。
2. 按已决策事项形成“可复用、需调整、新增、待验证”差异清单，提出与现有结构兼容的分阶段计划。
3. 优先执行阶段 0 的 Provider 实验；以实际锁定版本修正 Adapter 映射和能力声明。
4. 保留本文的产品语义和信任边界；表名、接口签名、模块目录可依仓库惯例调整。
5. 将后续验证结果回写架构记录，注明版本、配置和限制，不把建议提升为无条件支持。

编码验收以“手机能安全调度桌面本地 Agent，收到可恢复的输出并完成审批/取消”为核心；不以复制官方 App 界面或一次实现全部扩展能力作为首期标准。官方会话接力按 4.5 的降级顺序逐步交付，每条链路按实测能力声明。

## 16. 官方参考资料

以下资料用于核对集成边界，页面内容可能更新，实施时需结合锁定版本再次核对。

- [Codex App Server：传输、thread/turn、事件与审批](https://learn.chatgpt.com/docs/app-server)
- [Codex SDK：TypeScript / Python 库，及 SDK 与 App Server 的分工](https://learn.chatgpt.com/docs/codex-sdk)
- [Codex 认证：登录缓存与凭据存储](https://learn.chatgpt.com/docs/auth)
- [Codex CLI：官方安装与使用入口](https://learn.chatgpt.com/docs/cli)
- [Codex app-server 接入流程示例：初始化、执行与终态判断](https://developers.openai.com/siwc/token-sharing-open-source/codex-app-server)；该页的 OAuth 配置是特定接入方案，不代表本项目已经选择或获得相应资格。
- [Claude Agent SDK 概览：库的定位、运行能力与认证说明](https://code.claude.com/docs/en/agent-sdk/overview)
- [Claude Agent SDK 权限：模式、规则、hooks 与回调](https://code.claude.com/docs/en/agent-sdk/permissions)
- [Claude Agent SDK Sessions：恢复和会话持久化边界](https://code.claude.com/docs/en/agent-sdk/sessions)
- [Claude Code Mods 概览：mod 能力与运行位置](https://code.claude.com/docs/en/plugins/mods/overview)
- [Claude Code Mods API：后台任务、`$.prompt.submit`、网络与进程](https://code.claude.com/docs/en/plugins/mods/api)
- [Claude Code Mods 参考：事件、限制与设置](https://code.claude.com/docs/en/plugins/mods/reference)
- [Claude Code Hooks：PermissionRequest、Stop、asyncRewake](https://code.claude.com/docs/en/hooks)
- [Claude Code 跨会话消息：inbox socket 与入站控制](https://code.claude.com/docs/en/cross-session-messaging)
- [Codex Hooks：PermissionRequest、Stop 与 hook 信任](https://learn.chatgpt.com/docs/hooks)
- [Claude Code Legal and compliance：认证方式与在产品中运行 Claude Code 的条件](https://code.claude.com/docs/en/legal-and-compliance)
- [Claude Code Remote Control：官方远程接入](https://code.claude.com/docs/en/remote-control)
- 第三方参考：[slopus/happy](https://github.com/slopus/happy)、[backnotprop/plannotator](https://github.com/backnotprop/plannotator)、[Emanuele-web04/remodex](https://github.com/Emanuele-web04/remodex)、[JessyTsui/Claude-Code-Remote](https://github.com/JessyTsui/Claude-Code-Remote)

本次未成功获取 Claude TypeScript reference 页面正文，因此本文未将具体 TypeScript 方法签名或取消 API 写成已核实事实；实施阶段须读取锁定 SDK 包的类型定义和可访问的官方 reference。

### Claude 控制子集实施记录（2026-10-15）

最小 Rust crate 和 adapter 已接入构建，验证范围限于离线 codec、fake CLI、故障与映射测试。
真实 CLI 版本兼容性全部保持 unverified；Windows 启动暂时拒绝，待进程树清理实现与实机验证。
详细命令、结果、未验证项见 [Claude 验证记录](../archive/verification/claude-control-results.md)。

### Codex stdio 控制子集实施记录（2026-10-15）

`crates/codex-app-server` 和 `crates/meerkat-host/src/adapters/codex` 已接入构建，覆盖 thread/turn、
流式通知、两类单次审批、显式恢复、中断及 Unix 进程组清理。默认 read-only/on-request，
RPC 超时关闭连接且不自动重试；Windows 启动暂时拒绝。
Host ApprovalId 在 Provider 间统一分配，避免不同 adapter 的本地计数器冲突。
本机 `codex-cli 0.162.0-alpha.17.2` 的隔离初始化/thread 创建/关闭已实测；
真实模型推理、工具审批与持久化恢复尚未验证。完整 Host 状态不因此改变。
详见 [Codex 验证记录](../archive/verification/codex-stdio-results.md)。

### 官方会话接入 spike 记录（2026-10-17）

在 Claude Code 2.1.302 的真实交互会话中验证了 meerkat-link mod 与 settings hooks 两种接入方式，
覆盖连接、空闲与忙时注入、流式事件、终端输入镜像、终端中断后的行为，以及审批的手机先答、终端先答和超时回落。
spike 代码当时在 `scripts/claude-attach-spike/`（2026-11-03 已删除，可用 `git checkout cba90e1 -- scripts/claude-attach-spike` 取回），只通过 `--plugin-dir` / `--settings` 加载到测试会话，不修改用户配置。
详见 [Claude 官方会话接入验证记录](../archive/verification/claude-attach-spike.md)。

同日在 `codex-cli 0.163.0-alpha.10.2` 上，以第二个客户端经共享 daemon 接入真实的 Codex TUI 会话，
验证了发消息、TUI 输入镜像、steer、`codex queue`、两侧审批和 TUI 中断后的行为。代码当时在 `scripts/codex-attach-spike/`
（2026-11-03 已删除，终端加入验收脚本移至 `scripts/join_meerkat_thread.py`），spike 结束后已停止 daemon 并删除它在 `~/.codex` 下产生的目录。详见 [Codex 官方会话接入验证记录](../archive/verification/codex-attach-spike.md)。

### Session Link 1：自有会话实施记录（2026-10-18）

meerkat 自有的 Claude Code / Codex 会话改为沿用登录 shell 环境与用户配置启动，历史会话可直接接着聊（Resume），
被终端等其他进程占用的会话改为确认后 Fork，空闲且用户离开后释放 agent 进程（最初为 10 分钟，2026-10-19 改为立即），下次发送自动 Resume。
在 Claude Code 2.1.302 与 `codex-cli 0.163.0-alpha.10.2` 上以真实 CLI 验证了项目 `CLAUDE.md` 生效、释放后 Resume、
终端占用时 Fork 且原 transcript 不变，三项均通过；Finder 启动的打包 app 中 nvm `npx` MCP 的检查未做（需人工）。
详见 [Session Link 1 验证记录](../archive/verification/session-link-1-results.md)。

### Session Link 2：发现与状态实施记录（2026-10-18）

侧栏合并 Claude 与 Codex 会话，按 `(Provider, 原生 id)` 去重（自有会话 > 活动信息 > 磁盘历史）。
正在别处运行的会话通过 Claude 的活动登记 `~/.claude/sessions/<pid>.json`（pid 存活才算；在 Unix 与 Windows 上读取，
Windows 用进程查询判断存活，2026-10-30 起，尚未在 Windows 上验证）、Codex 的 writer lock `thread-writer-locks/<id>.lock`
加 rollout 中最近的 `task_started` / `task_complete` / `turn_aborted`（从文件末尾按 256 KiB 分块向前找，超过 256 KiB 的长轮次仍算运行中）发现，
用 FSEvents（`notify`）监听，变化合并 300 ms 后经 Action 进入 State。登记文件解析失败时 20 ms 后重读一次（可能正在写入）。
登记里的 `entrypoint` 说明会话在哪里打开（2026-10-30 起）：`claude-desktop` 是 Claude 桌面版（选中会话就会在后台 resume 它，空闲也占着），
`cli` 是终端，其余（meerkat 自己经 SDK 启动的进程、编辑器）不说；桌面端与手机（`States.held_in`）据此写「在 Claude 桌面版中 / 在终端中 / 在别处」，
并区分只是打开着还是正在运行。Codex 的写锁不说持有者，一律是「别处」。
登记的 `status` 除 `busy` / `waiting` / `idle` 外还有 `shell`（2026-11-02 在 Claude Code 2.1.316 上确认，只有交互式终端写）：这一轮已结束，
后台命令（后台运行的 Bash、Monitor，都是 `local_bash` 任务）仍在跑；后台 Agent 不计入。Host 经 `States.background`（手机目录与对话）
和 `DesktopSessionState.background`（桌面端）告知，两端都把这样的行显示为运行中，对话里写「后台命令运行中」；它与 `running` 分开，
Fork、目录的 `SessionStatus` 与「从最新消息 Fork」仍只看这一轮。
监听从不越过 provider root（FSEvents 会推送被监听目录下整棵子树的事件）：登记 / 写锁目录不存在时监听 root 本身，
root 不存在时后台线程每 30 秒检查一次；只读查看的 transcript 在 root 以内整条路径都不存在时，每 2 秒检查一次（仅在查看期间）。
仅在有会话正在别处运行时，后台线程每 5 秒复查一次进程存活（被杀的终端 Claude、崩溃的 Codex 持有者不产生文件事件）；多个间隔同时适用时取较短者，
这些检查都在后台监听线程上，不会用定时器唤醒 UI。
行有运行中 / 需要输入 / 待审阅 / 已完成 / 已归档状态与筛选（“需要输入”目前只来自 meerkat 自有会话的审批与 Fork 提示）；
运行中的行转圈，需要输入的行画警告色“!”徽标，待审阅的行画强调色圆点，悬停与无障碍标签带对应文案。
归档、未读与自有会话标记存于 Host 实例的 `host.sqlite3`；尚无原生 id 的自有会话（占位键 `live-N`）不参与标记；
标记读取失败时，自动标记（轮次完成、查看）不覆盖它，用户归档 / 取消归档时才替换。
别处运行的会话以只读方式实时查看，发送消息经确认后 Fork（原会话仍在运行时可选等它跑完再 Fork）；
重读同一时间只有一次在途，在途期间的变化在其返回后再读一次。meerkat 自有的会话若被终端 Resume 或被 Codex App 打开、
而 meerkat 没有为它运行进程，同样按只读视图显示（侧栏仍为自有行），离开活动信息后恢复为可 Resume 的已结束会话。
2026-10-18 在 Claude Code 2.1.302 上确认：`claude -p --resume K --fork-session` 从启动起就在 `sessions/<pid>.json` 登记新会话的 id 而非 K，
所以 meerkat 自己的 Fork 不会让原会话显示为在别处运行。
在 Claude Code 2.1.302 与 `codex-cli 0.163.0-alpha.10.2` 上以真实 CLI 验证了发现：独立 Claude 进程注册后显示为 External 且空闲，
退出后消失；独立 `codex app-server` 在 `thread/start` 即持有 writer lock，被终止后释放。
详见 [Session Link 2 验证记录](../archive/verification/session-link-2-results.md)。
计划 3 / 4 当时尚未实现（计划 3 已于 2026-10-19 实施，见下文）：Codex TUI / App 的“需要输入”与共享属计划 3，Claude 接入（meerkat-link 插件、终端停止状态、插件安装）属计划 4。Codex 桌面 App 会话的只读查看、终端里 Claude 忙闲转换、Windows 与原生自检仍需人工验证。

### 通知链路实施记录（2026-10-18）

Claude 与 Codex 会话停下来等人时，meerkat 经 `~/Library/Application Support/Meerkat/link.sock`（HTTP over UDS，0600）实时收到上报，
在侧栏「通知」入口下的整页列表中列出“等审批 / 等回答 / 跑完一轮 / 出错中断”。外部会话只显示提醒，自有会话可在 Meerkat 中打开。通知只存内存，退出即清空。
库模块 `host::attention`（纯状态机：Claude 按 `agent_id` 区分主代理与子代理的等待项，Codex 等审批延迟 6 s）、`host::link`（接收端：先应答再按到达顺序处理）、
`host::locate`（区分通知来源并过滤非交互运行）；bin 侧经 State / Action 接线，自有会话以 `agent_chat` 事件为准，meerkat 正为它运行进程时忽略 link 上报。
上报端：Claude Code 的只上报 mod 插件 `meerkat-link@meerkat`（`integrations/claude`），Codex 插件 `meerkat-link@meerkat`（`integrations/codex`，
8 个 hook 经固定命令调用 POSIX `sh` 转发脚本 `bin/meerkat-hook`，meerkat 不运行时立即 exit 0）。安装、卸载与信任在 meerkat 中完成；
Codex 为“安装并信任”（经用户点击，按 Codex 0.163.0 的算法写入 hook 信任条目，从不覆盖已有条目）。
设计见 [通知链路设计](../archive/superpowers/specs/2026-10-18-attention-notifications-design.md)，真实环境验证见
[通知链路验证记录](../archive/verification/attention-notifications-results.md)。

Windows（2026-10-30 实现，已在 macOS 上交叉 clippy，尚未在 Windows 上验证）：`link.sock` 换成按其路径哈希命名的命名管道
`\\.\pipe\meerkat-link-<hash>`（`link::pipe_name`，DACL 只允许当前用户，拒绝远程客户端），请求格式与 Unix 相同；
两个插件都经 `%APPDATA%\Meerkat\bin\meerkat-hook.exe`（由 Host CLI 构建，安装与检查时从 Host 程序旁复制过来）上报：
Claude mod 用 `$.process.run`（`$.http.fetch` 不接受设备路径），Codex hook 用 `commandWindows`（cmd.exe 执行）。
Codex hook 的父进程取自管道客户端 PID 的父进程（内核给出，跳过 cmd.exe 一层），进程命令行经 `NtQueryInformationProcess` 读取；
NSIS 安装包把 `meerkat-hook.exe` 装在 `meerkat.exe` 旁边。

### Session Link 3：Codex 共享 daemon 实施记录（2026-10-19）

meerkat 成为 Codex 共享 app-server daemon 的客户端：`crates/codex-app-server` 增加 WebSocket over UDS 传输（`Transport::Daemon`，
控制 socket `<CODEX_HOME>/app-server-control/app-server-control.sock`）与只读的 `monitor` 连接；会话层在共享 thread 上跟随别的客户端
（终端 TUI）发起的轮次，只回答自己显示出来的命令 / 文件审批，且只在用户决定后回答，审批不超时自动作答，退出时只中断自己发起、仍在执行的轮次，
再对所有 daemon thread `thread/unsubscribe`。库模块 `host::daemon` 在后台保持 monitor 连接，断开后按控制目录变化或 socket 存在时每 30 s 重连，
变化经 `Input::DaemonChanged` 进入 Host，不唤醒 UI。侧栏新增 `RowKind::Shared`（daemon 上 `ephemeral == false`、无父 thread、rollout 已存在的 thread），
状态取 daemon 的 `ThreadStatus`（`waitingOnApproval` / `waitingOnUserInput` → 需要输入，其余 `active` → 运行中）；会话键优先级为
自有会话 > daemon > 写锁 / 登记 > 磁盘历史。进入可共享会话即在 daemon 上 `thread/resume` 加入，实时跟随并能直接发消息（运行中则排到本轮结束后，可取消回草稿）、审批；
daemon 连接时 meerkat 自己的 Codex 会话也新建 / Resume / Fork 在 daemon 上，终端 `codex resume` 可加入。通知链路对 daemon 上的会话改用 daemon 状态判定等审批。
daemon 未运行时行为与计划 2 相同（自有会话用私有 stdio app-server）。meerkat 从不启动、停止、重启或更新 daemon。
2026-10-19 在 `codex-cli 0.163.0`（`appServerVersion 0.163.0`）的真实 daemon 上验证：另一个客户端的 thread 显示为可共享并随 daemon 状态运行中 / 已完成；
meerkat 的会话跑在 daemon 上；终端 `codex resume` 加入该 thread（未退回嵌入模式），TUI 中的一轮被 meerkat 跟随。同时确认 `thread/resume` 会重放加入前已在等待的审批、
轮次进行中的 `turn/start` 并入当前轮、daemon 回显本客户端自己的提问、对已结束的轮次 `turn/interrupt` 报错。
详见 [Session Link 3 验证记录](../archive/verification/session-link-3-results.md)。Codex 桌面 App 的会话仍不可共享（App 不使用共享 daemon）；
daemon 停止 / 重启 / 升级期间、多个 meerkat 客户端只有假 daemon 测试或未验证。Claude 接入（计划 4）未实施。
Windows（2026-10-30）：Codex 自 2026-09 起在 Windows 上也运行共享 daemon，控制 socket 同为 AF_UNIX；`codex-app-server` 在 Windows 上
经 Winsock 连接它，再由两个线程桥接到 tokio 的内存流上跑 WebSocket（tokio 不支持 Windows 的 AF_UNIX），监听与会话两条路径都用它。
该 daemon 连接路径尚未在 Windows 上验证。
