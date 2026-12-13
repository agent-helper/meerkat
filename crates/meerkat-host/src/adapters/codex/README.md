# Codex Adapter

> 状态：Rust stdio client 和 Host adapter 已接入构建；离线协议测试、隔离配置下的真实 CLI 初始化/thread 创建/关闭已验证。真实推理、工具审批及恢复尚未实测。

`crates/codex-app-server` 启动并管理调用方指定的 Codex executable，负责 JSONL、
初始化握手、请求关联、thread 创建/显式恢复、文本 turn、通知流、审批和进程清理。
`CodexAdapter::connect(options, context)` 映射到现有 Host `ProviderEvent`。
`commands()` 返回独立于事件流 borrow 的可克隆句柄，`thread_id()` 提供原生会话 ID。
正常 GUI 启动不创建 adapter 或 Agent 进程。

审批支持 commandExecution 和 fileChange 的单次 accept/decline/cancel，并遵守
availableDecisions。Host ApprovalId 在所有 Provider 间统一分配，绑定 session/attempt；
原生 token 额外绑定 process generation 和单次请求序号，防止 ID 重用后迟到回答。
撤销、到期、turn 结束和进程关闭会使审批失效。用户问答（`item/tool/requestUserInput`）
作为待答项，`answer` 按问题 id 作答（`{"<id>": {"answers": [..]}}`）；MCP elicitation、
动态工具、权限授予及旧版审批首期明确不支持。

`turn/completed` 映射 TurnResult 并保留 status；failed/interrupted 不代表成功。
共享 daemon 上由别的客户端（终端 TUI）发起、被跟随的轮次先映射为 TurnFollowed，自己发起的轮次没有。
ProcessExited 独立报告。调用方应并发消费事件，队列溢出会停止进程，终态通过独立
结果通道仍可读取。RPC 超时不重发输入，关闭连接后由 Host 核对不确定结果。

默认 read-only sandbox 和 on-request 审批；调用方显式提供 executable、cwd、
CODEX_HOME，可选择 workspace-write。CLI 发现与设置由 Runtime Resolver 提供，
adapter 不搜索官方 App 私有路径。Windows 支持启动原生 Codex executable，子进程树由 Job Object 管理。

- [底层使用示例](../../../../codex-app-server/README.md)
- [设计](../../../../../docs/archive/superpowers/specs/2026-10-15-codex-app-server-stdio-design.md)
- [验证结果](../../../../../docs/archive/verification/codex-stdio-results.md)
- [架构依据](../../../../../docs/architecture/remote-agent-host.md)
