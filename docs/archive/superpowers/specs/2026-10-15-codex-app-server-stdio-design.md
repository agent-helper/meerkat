# Codex App Server stdio 接入设计

日期：2026-10-15。状态：范围已确认，设计待审核，尚未实现。

## 1. 目标与现状

用户确认按现有 Claude 层级实现 Rust stdio client 与 Codex adapter，覆盖
thread/turn、流式事件、审批、中断、恢复及进程清理。

现有 `src/host/domain` 已定义 `AttemptContext`、`ApprovalId` 和
`ProviderEvent`；`src/adapters/claude` 提供可克隆 commands 与独立事件流的先例。
`src/adapters/codex` 目前只有 README。完整 Host、调度、数据库和远程入口仍为规划。

本次成功标准是可由 Rust 调用方显式启动 adapter，完成上述控制流程，并通过协议、
生命周期和 Host 映射测试。正常 GUI 启动保持现有行为，不创建 Agent 进程。
不包含桌面聊天界面、移动端、完整 Host、认证界面、runtime 下载或更新。

## 2. 方案与代码边界

采用独立 workspace crate `crates/codex-app-server` 负责 stdio 协议和进程，
`src/adapters/codex/mod.rs` 负责 Host 映射；两者同仓维护和发布。

将所有逻辑放进 adapter 可以减少文件，但会混合协议状态和 Host 审批状态；
使用 sidecar 会增加分发和进程管理成本。因此采用与现有 Claude 相同的分层方向，
不将 Claude 的控制协议复用于 Codex，也不为本次工作抽象通用进程框架。

底层 crate 使用 Tokio、serde_json 和结构化 Command；模块划分为启动配置、
JSONL codec、RPC 路由、会话/审批状态及进程 owner。Host 不依赖其 wire 类型。
原生 payload 保留未知字段，未知 notification 继续传递，未知 server request
返回明确的不支持错误，不自动接受。

## 3. 协议基线和配置

依据官方 [App Server 文档](https://learn.chatgpt.com/docs/app-server)，并以本机
`codex-cli 0.162.0-alpha.17.2` 导出的稳定 API JSON schema 校对字段。
schema 生成已成功；尚未完成真实握手、推理、审批或恢复验证。
实现阶段保存所用方法的必要协议样本和版本记录，不提交整份庞大 schema bundle。

调用方显式提供 executable、绝对 cwd、隔离 CODEX_HOME、可选 model 和 resume thread ID，
以及受限环境变量和资源上限。启动 `codex app-server --listen stdio://`，
不开放监听端口，不依赖 Desktop 私有内部路径，不复制用户凭据。
exe 发现和产品设置入口留给后续 Runtime Resolver。

首期默认采用 read-only sandbox 和 on-request 审批；只有调用方显式选择时才允许
workspace-write，首期不提供绕过 sandbox/审批的选项。
配置文件加载是 Codex 原生行为，进程隔离不表示工作区或凭据隔离。

## 4. 连接、请求与会话

启动后发送带 Meerkat clientInfo 的 `initialize`，等待成功再发送 `initialized`。
握手超时或失败必须清理子进程，不能暴露半初始化 client。

每个 adapter 管理一个原生 thread 和一个 Host attempt；恢复通过显式 thread ID
调用 `thread/resume`，新建通过 `thread/start`。保存实际返回的 thread ID，
只允许该 thread 的控制和业务事件进入当前 Host attempt。
恢复失败向调用方返回错误，不自动创建新 thread 或重发旧输入。

请求采用唯一 ID 与 pending map 关联 response，接收循环独立运行。
数字和字符串形式的原生请求 ID 分别保留，不通过字符串化混淆。
可克隆 commands 允许在调用方等待 ACK 时继续消费事件或处理审批。

文本输入使用 `turn/start`。限制一个在途 turn，并保存原生 turn ID；
处理 notification 先于 response 到达的竞争，不能因 ACK 迟到覆盖已经完成的状态。
`turn/interrupt` 使用当前 thread/turn ID，ACK 只表示请求被接受，
最终状态仍以 `turn/completed` 为准。请求超时后不自动重发有副作用的操作；
无法确认是否执行时标记结果不确定并关闭当前连接，避免误启动第二个 turn。

## 5. 事件与审批

`item/agentMessage/delta` 等通知保留 method、params 及原生 thread/turn/item ID，
映射为带 `provider: "codex"` 和 AttemptContext 的 ProviderEvent::Message。
`turn/completed` 映射为 TurnResult，保留并检查实际 status：
completed、failed、interrupted 均是终态，只有 completed 表示成功。
进程退出独立映射为 ProcessExited，退出码 0 不等于 turn 成功。

首期实现 `item/commandExecution/requestApproval` 和
`item/fileChange/requestApproval`，支持单次 accept、decline 和 cancel。
不提供 acceptForSession、权限策略修改或持久网络放行。
若提供 availableDecisions，回答必须在允许集合内。

Host 审批 ID 为不透明本地 ID，绑定 session、attempt、进程 generation 和原生 ID。
验证 context 后原子裁决，同一请求只允许一次回答；编码或入队失败不得静默消耗审批。
serverRequest/resolved、turn 结束、进程关闭和审批超时均撤销挂起审批，
发出 ApprovalCancelled，旧 attempt 或迟到答案返回 stale 错误。
超时审批尝试回传单次 decline，不能把超时转换为允许。
读取循环不能等待用户决定。

`item/permissions/requestApproval`、用户问答、MCP elicitation、动态工具和旧版审批
首期显式不支持；返回结构化 RPC 错误并发出 Failure，不能用普通工具批准代替回答。

## 6. 资源、故障与退出

JSONL decoder 支持分块 UTF-8、多帧、CRLF 和 EOF；非法 JSON、超大帧及残缺帧明确失败。
写队列、事件队列、pending 请求及挂起审批均设上限；慢消费者不能无限占用内存。
事件队列满时结束连接并清理进程，保留可观察的最终错误和退出结果，不能静默丢弃审批。
stderr 独立排空且不直接进入 Host 错误或日志，避免泄露配置、prompt 和凭据。

close 幂等；关闭 stdin 后等待有界时间，必要时终止进程组并回收子进程。
最后一个 client 被释放时触发清理；仅释放 event receiver 也不能留下后台进程。
所有 pending 请求在失败或退出时收到确定错误。
macOS/Unix 使用独立进程组；Windows 在实现 Job Object 进程树清理之前显式拒绝启动，
保持与现有 Claude 的能力声明一致，不能将未验证平台标记为支持。

## 7. 验证和交付

离线 fake app-server 覆盖：初始化顺序、乱序响应、通知/反向请求穿插、
文本多轮、显式恢复、失败/中断终态、重复审批、跨 attempt 回答、撤销/超时竞争、
未知请求、畸形/超大输出、背压、请求超时、异常退出及幂等 close/Drop 清理。
adapter 测试独立验证 Host context、审批 ID 和事件映射。

真实 CLI 测试显式 opt-in，并使用临时 cwd 和隔离 CODEX_HOME。
无需模型认证的初始化握手可以独立验证；推理、真实工具审批和恢复仅在具备可用认证后
按实际结果记录，不能用 fake server 结果替代。测试不读取或复制个人认证文件。

验收运行 `cargo fmt --check`、`cargo test`、
`cargo clippy --all-targets -- -D warnings`，并额外运行 workspace 新 crate 测试。
正常构建不启用 diagnostics。更新 adapter README、架构实施状态及验证记录，
明确区分离线通过、真实 CLI 通过和未验证项。

## 8. 自查

设计复用既有领域事件，产品状态不进入 UI 控件；没有 GUI 轮询或托盘动画改动。
用户已确认的范围全部落到上述行为和测试中。限制明确：首期单 thread/单在途 turn、
文本输入、两类单次审批；完整 Host 与其他交互类型后续接入。
