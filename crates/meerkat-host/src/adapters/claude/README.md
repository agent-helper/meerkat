# Claude Adapter

> 状态：最小 adapter 与 Rust 控制 crate 已实现并进行离线测试；真实 CLI/platform 兼容性尚未验证。

以官方 Python Agent SDK 的固定 commit 为行为基准，直接将最小控制子集移植到 Rust，通过 stdio 控制 Host 启动的 Claude Code 子进程。社区 Rust SDK 仅供参考，不作为默认依赖或 fork 基底。

`src/adapters/claude/` 负责 Host 会话映射、统一事件和审批/取消协调。`crates/claude-code-sdk/` 负责启动、分帧、双向控制、原生审批、会话与退出；两者随 desktop 同仓库分发，底层 wire 类型不进入 Host 领域模型。Host 审批 ID 绑定 session/attempt，不直接暴露 native token；result 映射为 TurnResult，进程退出单独映射。

首期覆盖文本输入、多轮、流式输出、审批允许/拒绝、原生审批撤销、中断、显式 session ID 恢复和进程清理。不移植全套 hooks、内进程 MCP、会话文件修改或完整官方 SDK API。TypeScript sidecar 仅为回退。

- [架构与官方源码基线](../../../../../docs/architecture/remote-agent-host.md#42-claude-rust-stdio移植官方-python-sdk-最小控制子集)

正常 GUI 启动仅在后台执行 CLI --version 探测，不创建 adapter 或 agent 会话。Windows 启动暂时拒绝。AskUserQuestion 作为待答项（不列审批选项），`answer` 按问题原文作答，多选以 `", "` 连接。
验证结果见 [离线记录](../../../../../docs/archive/verification/claude-control-results.md)。
