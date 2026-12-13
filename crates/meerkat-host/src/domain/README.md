# 领域模型

> 状态：已接入最小 Claude Provider 事件与 session/attempt 审批映射；完整 Host、Scheduler、网络与持久化仍未实现。真实 CLI 未验证。

定义 Host Session、Task、Attempt、Workspace、事件、状态转换和 Provider capabilities。

不依赖 GUI、数据库、网络或具体 SDK。Host 标识与 Provider 原生标识分开；不强制各 agent 支持相同功能。

架构依据：[Remote Agent Host](../../../../docs/architecture/remote-agent-host.md)。
