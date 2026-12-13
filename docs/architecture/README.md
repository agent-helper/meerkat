# 架构文档索引

Meerkat 的 desktop 和 iOS 客户端通过协议连接执行主机（Host）。Agent 进程在 Host 所在的机器上运行，会话历史和项目文件也由这台机器管理。客户端默认可在任务运行时退出，稍后重新连接查看结果。

## 术语与角色

| 角色 | 职责 |
|---|---|
| 控制客户端（Control Client） | desktop（`desktop/`）和 iOS（`ios/`）提供创建和恢复会话、发送输入、审批和查看结果的界面。 |
| 执行主机（Meerkat Host） | 管理会话、队列、审批和执行生命周期。核心实现在 `crates/meerkat-host/`，服务程序与管理 CLI 在 `host/`。多主机场景中的每台 Host 称为一个执行节点（Execution Node）。 |
| Agent Harness | Claude Code、Codex 等实际调用模型和工具的运行时。Host 通过 adapter 接入。 |
| 中继（Relay） | 直连不可用时，在客户端与 Host 之间转发加密流量。自部署连接服务在 `connectivity-server/`。 |

## Host 与连接

- [通信架构](communication.md)介绍本机 UDS / Named Pipe、远程 Iroh QUIC 直连与中继，以及各条路径的认证边界。
- [Host 使用说明](../../host/README.md)说明 Host 的安装、配置和管理。Host 可在前台运行，也可由 macOS LaunchAgent、Windows 当前用户计划任务或 Linux systemd 用户服务管理。
- [配对、重连与配置恢复](../protocol/connectivity-migration.md)说明首次连接如何建立信任、设备凭据保存在哪里，以及配置读取失败时如何恢复。
- [连接服务部署](../../connectivity-server/deploy/README.md)说明自部署中继的 HTTPS 入口、EndpointId 准入、限额与计量。

## 客户端与 Agent 接入

| 文档 | 范围 |
|---|---|
| [会话目录](remote-session-catalog.md) | desktop 与 iOS 如何从 Host 读取 Claude Code 和 Codex 会话列表与详情 |
| [Claude Code 插件（meerkat-link）](claude-link-plugin.md) | 终端会话的状态上报与桌面通知 |
| [桌面视觉规范](../../desktop/docs/design/visual-guidelines.md) | desktop 界面的视觉与交互约定 |
| [iOS 客户端架构](../../ios/docs/architecture/ios-client.md) | 配对、连接与客户端分层 |
| [iOS 会话界面](../../ios/docs/architecture/conversation-ui.md) | 会话页的输入、排队与输出展示 |
| [iOS 视觉规范](../../ios/docs/design/visual-guidelines.md)与 [iPhone Duo 适配](../../ios/docs/design/duo-adaptation.md) | iOS 界面的视觉与布局约定 |

## 协议

| 文档 | 范围 |
|---|---|
| [统一连接 v1](../protocol/connectivity-v1.md) | Iroh peer 握手、身份绑定与数据流 |
| [Host 业务协议](../../crates/meerkat-host/src/protocol/README.md) | 消息封装、客户端请求与订阅。消息字段见 [protobuf 定义](../../proto/meerkat/v1/) |
| [iOS 会话控制](ios-session-control.md) | 发起、继续、审批与中断会话的操作语义 |
| [会话图片附件](../protocol/photos-v1.md) | Host 与客户端之间的图片附件协议 |
| [子 Agent 数据](../protocol/subagents-v1.md) | 客户端读取的子 Agent 数据 |
| [任务列表](../protocol/plan-v1.md) | 客户端读取的 Agent 任务计划 |
