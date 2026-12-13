# iOS 客户端架构

> iOS 通过统一 Iroh peer 连接独立 Host 服务。已接入 Claude / Codex 会话列表、会话详情、创建、发送、审批与停止。跨端设计见[通信架构](../../../docs/architecture/communication.md)，配对与认证见[统一连接 v1](../../../docs/protocol/connectivity-v1.md)，业务消息见[远程控制协议](../../../crates/meerkat-host/src/protocol/README.md)。

## 1. 定位与边界

- iPhone 优先，Swift + SwiftUI 原生实现；最低 iOS 18.0，暂不适配 iPad。
- 客户端只访问 Host 的产品级协议。推理、工具执行、工作区与任务生命周期由 Host 所在机器上的独立服务管理。见 [Host README](../../../host/README.md)。
- 手机只持有 Host 访问凭据（设备密钥）；Provider 的模型认证由 Host 所在机器的 runtime 管理，不经过手机。
- 手机断开或进入后台后，任务继续由 Host 执行。desktop 默认退出时 Host 也继续运行。
- 各端共享 protobuf 契约、测试样例与 Rust Iroh 网络核心。iOS 通过 FFI 使用网络核心，界面与连接状态由 Swift 实现。

## 2. 模块划分

| 模块 | 职责 | 边界 |
|---|---|---|
| 界面（`Features/`） | SwiftUI 页面：扫码配对、连接状态、会话列表、对话与审批 | 只读状态、发出用户意图，不直接操作网络 |
| 会话状态 | 会话、任务与审批的本地视图，收到变化通知后刷新 | 以 Host 的快照和操作回复为准 |
| 连接 | Iroh QUIC 拨号、Host 身份校验、重连与前后台切换 | 通过 Rust FFI 建立连接，由 `ConnectionController` 管理状态 |
| 协议 | protobuf 消息、错误码、签名内容 | 与 `proto/meerkat/v1/` 共用契约和样例 |
| 安全存储 | Secure Enclave 设备密钥、Keychain 中的配对记录 | 私钥不出 Secure Enclave |
| 支持（`Support/`） | 日志等基础设施 | — |

本地 Swift Package `MeerkatKit` 包含 protobuf 消息、peer 认证及 `ConnectionController`，可在 Mac 上运行 `swift test`。状态机注入 `CredentialStore`、`PeerConnecting` 与 `NetworkPathMonitoring`，App Target 提供 Secure Enclave 签名、Keychain、扫码和界面。隔离 Host 联调见 §6。

新增 App 文件时同步登记到 `project.pbxproj`，并更新 README 的目录结构。

## 3. 配对与连接

当前扫码使用 `meerkat://pair#…` 紧凑邀请。客户端用码内的 EndpointId 和 Host 提供的 relay 或直连提示建立 Iroh 连接。握手时校验 Host 提供的 P-256 身份绑定与码内摘要，再发送设备持钥证明和 16 字节一次性邀请码。Host 返回认证结果及 MOBILE 会话信息，客户端保存已验证的配对记录后进入已连接状态。见[统一连接 v1](../../../docs/protocol/connectivity-v1.md)。

设备签名密钥由 Secure Enclave 保护。已配对主机与当前选择原子写入 Keychain，重连继续验证已保存的主机身份。存储错误和重新配对见[配置和凭据](../../../docs/protocol/connectivity-migration.md)。

### 平台权限

- 相机通过 `NSCameraUsageDescription` 声明，用于扫码。
- 局域网访问通过 `NSLocalNetworkUsageDescription` 声明，用于 Iroh LAN 直连。
- 打开扫码页时，`ConnectionController.prepareForPairing()` 只准备设备的 Iroh EndpointId。扫描邀请后才开始拨号，iOS 可在首次实际尝试访问局域网时提示授权。系统行为见 [Apple TN3179](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy?changes=_9_5&language=objc)。
- 仅有直连候选地址时，拨号失败通常显示主机不可达。当前 Iroh 路径没有独立的本地网络权限拒绝提示。
- 真机验证从权限尚未决定的安装开始。手机和 Host 加入同一局域网，扫描只含 LAN 地址的有效邀请，在系统弹窗点允许，然后确认同一次配对连上并能读取会话列表。

## 4. 会话控制的客户端约束

会话界面的状态与交互设计见 [会话输入与输出 UI](conversation-ui.md)。演示仅更新本地展示状态，不发送业务消息。

真实 UI 使用 Host 的 catalog 与 control 接口。创建、发送、审批、回答问题及停止按 Host 报告的能力开放。

- **幂等**通过请求 ID 和 Host 启动标识区分重试与新请求。Host 重启后未确认的旧发送请求需要核对记录。
- **会话更新**使用变化通知触发快照刷新。重连时重新订阅并读取快照。
- **能力声明**：按 Host 下发的 capabilities 隐藏或禁用不支持、未验证的操作，并说明原因。
- **审批展示**：呈现工具名、命令/参数、工作目录、文件改动或权限范围；缺失的信息明确标出，不用模型文字补造。手机选择允许不等于工具已经执行。Attach 链路中终端可能先答，收到撤销时标注“已在终端处理”。审批与用户问题是不同类型，普通回答不能当作执行许可。
- **会话已在终端停止**：Claude 会话在终端按 Esc 中断后，不接受插件发起的新一轮；手机显示“会话已在终端停止”并提供分叉，不当作失败重试。
- **用量**：缺失时显示 unknown，不用零补齐。
- **工作区**：新建 Session 只能选择桌面已授权的 workspace，手机不提交任意目录或启动命令。

## 5. 前后台与生命周期

- 进入后台时释放 Iroh 连接，任务继续在 Host 执行。
- `scenePhase` 回到 `active` 时重连并认证，重新订阅后刷新会话视图。
- 进入后台前已连接的，回前台时为 `resuming`：界面保持已连接的样子（列表不变暗、不出现离线提示），需要电脑应答的操作仍等真正连上；1.5 秒内没连上才显示「正在连接」，失败则照常显示断开原因。只显示状态时看 `ConnectionPhase.looksConnected`，发请求、订阅仍以 `.connected` 为准。
- 前台意外掉线后按 1、2、5 秒的间隔重试。仍失败时进入等待，在网络路径变化或上次失败 3 秒后静默重试。会话列表下拉可立即重试。身份不匹配、协议不兼容或凭据不可用时需要用户处理。
- 重连使用已保存的 peer 候选地址或 relay。若 Host 的旧地址已不可达，恢复取决于是否还有可达候选或 relay。只有失效地址时需取得包含当前地址的邀请重新配对。
- 手机离线期间的审批由 Host 按策略等待、过期或交给桌面处理，不会自动放行。
- 推送通知不作为首期承诺。

## 6. 开发与联调

- 统一连接的实际 MOBILE 业务示例见 [`crates/meerkat-host/tests/peer_mobile.rs`](../../../crates/meerkat-host/tests/peer_mobile.rs)；身份和邀请测试见 `peer_auth.rs` / `peer_session.rs`。
- [`scripts/test-against-desktop-host.sh`](../../scripts/test-against-desktop-host.sh) 运行隔离的 `peer-mobile-harness` 与 `PeerMobileInteropTests`。真机验收使用隔离配置。
- 配对邀请与签名内容使用[共享 fixtures](../../../proto/fixtures/connectivity/)逐字节校验。

## 7. 验收用例（iOS 侧）

| 场景 | 预期 |
|---|---|
| 扫码配对 | peer 认证和 MOBILE 会话校验通过，保存 Keychain 配对记录后进入已连接 |
| 扫过期或已用过的码 | 提示二维码已失效，请重新扫码 |
| 主机业务身份或 EndpointId binding 不匹配 | 拒绝认证及后续业务消息 |
| Host 地址变化 | 有可达候选或已配置 relay 时可恢复。仅剩失效直连地址时显示不可达，可用包含新地址的邀请重新配对 |
| Host 撤销在线手机 | 收到 `device_revoked` 时删除对应配对记录。有其他已配对 Host 时切换，否则提示已被移出 |
| Host 关闭远程控制 | 收到关闭通知时显示对方已关闭远程控制 |
| 本地网络权限被拒，仅提供 LAN 候选 | 显示主机不可达。真机验收另检查允许局域网访问后的直连 |
| 长时间停留前台 | 网络可达时仍能读取会话并收到更新 |
| 切后台再回前台 | 自动重连、重新订阅并刷新会话视图 |
| 停留前台时 Host 重新上线 | 具备可达路径时通过前台重试恢复 |

## 8. 待决定与待验证

| 类别 | 事项 |
|---|---|
| 配对与连接 | 真机验收范围包含首次权限提示、直连地址变化、撤销与关闭远程控制。 |
| 前后台 | 前后台恢复的时延与长会话展示 |
| 跨网络 | 已支持配置 HTTPS Iroh relay，正式平台验收见[连接验收矩阵](../../../tools/connectivity-validation/results/product-matrix.md) |
| 分发 | 分发方式待定 |
