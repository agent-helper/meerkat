# Agent Adapters

> 状态：已接入最小 Claude/Codex Provider 事件与 session/attempt 审批映射；完整 Host、Scheduler、网络与持久化仍未实现。Codex 真实 CLI 仅验证隔离握手/thread 创建/关闭；真实推理、审批和恢复未验证。

定义统一 Provider 控制契约、注册方式、能力声明与事件映射。

codex/ 接入 App Server；claude/ 优先验证 Rust 直连 Claude Code stdio，以官方 Python SDK 为基准移植最小控制子集，社区 SDK 仅作参考；TypeScript sidecar 仅为回退。适配会话、输入、事件、审批、取消和生命周期，不重写 agent loop；保留原生标识及特有事件。Host 负责产品状态和调度。Adapters 与 desktop 同仓库开发、验证和发布，随 desktop 分发，不拆仓库。

架构依据：[Remote Agent Host](../../../../docs/architecture/remote-agent-host.md)。
