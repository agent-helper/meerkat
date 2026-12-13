# Meerkat 执行主机（Host）

> [Host 服务化设计](../../docs/archive/superpowers/specs/2026-10-31-host-cli-execution-design.md)：Host 由 `host/` 的 `meerkat-host serve` 作为独立 service 运行，desktop 与手机都经协议连接（desktop 不内嵌 Host，Host 进程内接口已移除）。

Meerkat Host 中文称“执行主机”，承担执行节点（Execution Node）角色；desktop UI 与 iOS 是控制客户端。desktop 经本地 IPC、iOS 经网络连接它。角色与命名约定见[架构术语](../../docs/architecture/README.md#术语与角色)。

> 状态：
>
> - Host 已从 desktop 迁出，由 `meerkat-host serve` 运行；desktop 只经协议访问。
> - 已接入：会话、队列、审批、attention、live / daemon / history、adapters、runtime 探测、`link.sock`、手机 catalog / updates / `/v1` 控制、配对与 Iroh 远程连接。
> - Codex 真实 CLI 仅验证隔离握手/thread 创建/关闭；真实推理、审批和恢复未验证。
> - 下列「未实现」各项仍是规划。

管理会话、任务、审批、事件、持久化与进程生命周期。核心不依赖 GPUI 等 GUI 库或远程传输：desktop 与手机经协议的请求与订阅连接它，adapters 等 Host 自己的工作以 `Input` 回报。运行在 `meerkat-host serve` 进程的独立线程（`host::prepare(..).serve()`，选项见 `HostOptions`；测试经 `HostHandle::connect` 与 `ClientConnection::request` 驱动）。

本 crate（`meerkat-host`）不依赖任何 GUI 库，不读命令行参数、不初始化 logger、不调用 `process::exit`、不持有单实例锁。

## 模块

- `host` / `host_core`：Host 线程（`prepare`、`Host`、`HostHandle`）与同步核心（会话、队列、审批、设置、远程）。
- `view`：Host 对自己所持数据的派生判断（`Facts`：会话对应的原生会话、是否在 Codex 共享 daemon 上、是否在别处继续、是否有 turn 在运行、是否仍有进程、会话列表的行）。
- `domain/`：领域模型。
- `agent_chat`、`session_list`、`session_marks`、`attention`、`occupancy`：会话与任务。
- `integrations`：Claude 插件与 hook 的安装。
- `adapters/`（Claude、Codex）、`agent_history/`、`live`、`daemon`、`link`（`link.sock`）、`locate/`：与外部 Agent 的接入、历史与发现。
- `runtime/`：发现并监督外部 CLI 进程，见 [Runtime discovery](src/runtime/README.md)。
- `remote/`、`protocol/`：局域网 TLS、relay、配对、catalog 与 `/v1` 协议（protobuf 定义在顶层 `proto/`，生成代码在 `crates/meerkat-protocol`）。
- `language` 与 `preview`：语言/系统 locale 与 Host 文件预览；系统环境和文件读取仍不属于公共 DTO。
- `effects`：Host 线程执行的副作用；`live_test`（feature `test-support`，同时带出 `fake-runtime` 测试程序与测试可见的字段）：测试辅助。

## 未实现

以下原先在 `application/`、`approvals/`、`persistence/` 下只有 README 的规划，没有代码，现并入此处：

- 应用服务：协调命令校验、会话注册、任务排队、并发限制、工作区锁、取消和恢复；通过接口调用 adapters、审批、持久化与 runtime 服务；接收请求不等于任务成功；不实现模型内部 agent loop，不自动重跑结果不确定的副作用。
- 审批与用户输入的独立 broker：挂起审批和交互问题，将本地或远程用户回答送回正确的原生请求；请求绑定会话、任务、执行尝试、进程 generation 和原生 request ID，裁决与过期原子化；区分用户决定、回传结果与实际执行结果，不扩大 Provider 原权限（审批与问题作答的现有映射在 adapters 与 `host_core` 内）。
- 持久化与恢复：会话映射、任务记录、事件、订阅游标、审批审计和恢复索引，计划用 SQLite 由 Host 统一管理；不读取官方 Desktop 私有数据库，不替代 Provider 原生会话文件，不把会话恢复解释为文件系统回滚；schema 与 migrations 在实际实现时加入。
- Windows 进程树监督。

## 未实现的测试

以下原为 `tests/{host,adapters,remote}/` 下的规划，目前没有对应测试代码：

- Host：覆盖状态机、调度、持久化恢复、审批竞争和进程故障；用 fake adapter 验证断线继续、幂等提交、取消与完成竞争、崩溃后结果不确定。
- Adapters：覆盖消息、审批、取消、恢复与未知事件；真实 runtime 测试显式启用，隔离工作目录与配置，不自动发起付费请求或修改用户凭据，记录平台和版本。
- 远程协议：覆盖认证授权、版本、幂等请求、审批归属、事件补发与背压；验证重连不重复执行、撤销设备后访问失效、补发与实时流衔接以及消息和队列限额，用 fake Host 验证可离线场景。

测试与示例：`cargo test -p meerkat-host`（集成测试在 `tests/`，`headless.rs` 是无界面的手机经 `/v1` 驱动会话）；需要 `fake-runtime` 的测试加 `--features test-support`；无界面主机 `cargo run -p meerkat-host --example remote_host -- <临时配置目录> [秒数]`。

架构依据：[Remote Agent Host](../../docs/architecture/remote-agent-host.md)。
