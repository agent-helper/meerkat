# Meerkat 通信架构

## Client 与 Host

角色遵循[架构术语](README.md#术语与角色)。Host server 持有权威会话状态，会话历史保存在
运行 Agent 的 Host 机器上。Agent 进程、命令执行与项目文件修改均在 Host 机器上发生。
desktop、iOS 和 CLI 作为控制端，通过协议实时读取会话和执行结果，并向 Host 发送操作请求。

Host service 是由 OS service manager 监督的安装实例。客户端退出时默认断开连接，Host
和运行中的 Agent 可继续工作。UI 通过协议提交配置变更，由 Host 校验并原子保存。

| client → Host | transport | 业务边界 |
|---|---|---|
| 本机 macOS / Linux CLI，macOS desktop | UDS | OS 用户认证，u32 big-endian 长度 + protobuf Frame |
| 本机 Windows CLI / desktop | Named Pipe | 同一 framing；Windows 实机延期 |
| 远程 desktop / iOS | iroh QUIC peer，ALPN `meerkat/1` | P-256 业务身份 + 签名 EndpointId binding + 设备持钥证明；direct / iroh relay 共用 handler |

Linux 支持独立 Host CLI，不支持 desktop。Host 内部类型不是 wire 契约；profile 决定投影，
role 决定权限。DESKTOP profile 不自动获得 owner。desktop activation、Host endpoint、
`meerkat-link` 是三个独立入口；默认 link 属于 Host service。

## 统一远程连接

wire、签名域、握手、预算与附件授权以[统一连接 v1](../protocol/connectivity-v1.md)为准。
唯一 control stream 先完成 PeerHello / Challenge / Authenticate 或 Pair，再进行应用
ServiceHello / Welcome；MOBILE 与 DESKTOP 使用各自投影，Host 返回权威角色。
控制与资源 stream 共享已认证应用连接，关闭、撤销或角色变化使原资源 grant 失效。
本机与远程共用 Host 应用协议 revision 3，Iroh `PeerControl` 握手使用版本 1。

```text
Client ── iroh direct / relay ── Host peer endpoint
                                └─ 同一应用 dispatcher / catalog / session owner
Local Client ── UDS / Named Pipe ─┘
```

HostId 与业务 P-256 key 是授权身份；EndpointId 是独立网络身份；relay admission 只是
基础设施准入。发现、候选地址、relay 成功或自签名不能建立业务信任。缺失原密钥不自动换
身份继续使用旧授权。首次显式设置可准备网络身份，自动启动不能修复丢失身份。

Host 显式保存独立 UDP bind、direct candidates、HTTPS relay root 与默认关闭的自动端口映射。当 UDP bind 为通配地址（如 `0.0.0.0:47615`）时，Host 与原生桌面客户端会自动附加可选的另一地址族通配监听（双栈 IPv4/IPv6），在支持 IPv6 的环境下可直接利用公网 IPv6 与双栈 QAD 穿透防火墙；loopback 或单网卡绑定仍保持单 socket。
未填写 direct 或 relay 时，邀请使用 Host 当时的局域网 IPv4 / 可用 IPv6 地址和实际 UDP 端口，并附上发行构建可选的默认中继及默认 QAD 端口。
首次配对使用 Host 签发的 peer 邀请。

重连按已信任的 EndpointId 使用保存的直连候选和 relay URL。启用托管接入后，也会并行向已认证的控制入口查询
该 EndpointId 的签名路由。直连候选的系统 DNS 解析预算最多 2 秒，
与 QUIC 拨号共用最多 20 秒。某个域名查不到时，仍尝试已知数字 IP、已经收到的部分 DNS
结果或已配置的 relay。relay URL 本身使用域名时，仍需解析该域名。配置里没有可用路由时，连接失败，
可通过更新 Host 路由并使用新邀请恢复。

在线设备可由 iroh 交换候选地址并尝试 UDP 打洞。同一条业务连接支持双向数据，Host 在现有会话内发送更新，
路径由两端的网络可达性决定。部署开启 QUIC Address Discovery（QAD）并在 Host 配置 relay 公网 UDP 端口后，
原生端点可以把观测到的公网地址加入直连候选。控制端在认证后继承该端口，留空时跳过探测。
探测或打洞失败时仍可使用已知直连地址或经 WSS 中继。Iroh 对每次网络探测的 relay 数量设有上限。
动态地址目录是连接服务器的可选控制入口，与 WSS 转发共用部署授权。目录故障时仍可使用已保存路由。
跨运营商直连须验证地址观测和打洞。iOS 参与探测须保持在线，后台通知属于独立的系统推送能力。

## 首次安装、配置与恢复

首次远程配对从 Host 新生成的邀请开始。客户端在发送邀请前准备设备密钥并验证 Host 身份，
在业务认证通过后保存配对记录。链接无效或邀请被拒绝时可从 Host 获取新邀请。收到协议不兼容
错误时，先将 Meerkat 与 Host 更新到兼容版本。缺少设备密钥时可显式重新配对，配对记录继续保留。
托管邀请优先尝试局域网直连。直连不可达时，控制端使用一次性兑换票获得临时 WSS 准入。
Host 持久化业务配对后确认设备授权。部署的长期密钥仅由 Host 与连接服务器持有。
[托管接入设计](../archive/superpowers/specs/2026-11-11-managed-connectivity-design.md)

[配置与恢复契约](../protocol/connectivity-migration.md)定义当前格式的配置。首次安装创建当前配置。Desktop 读取配置失败时提示文件路径，可选择重置为默认配置或退出。iOS 配对配置读取失败时提供重试。HostId、设备授权、项目、历史与系统密钥各由原存储管理。

desktop 与管理 CLI 共用 `meerkat-service-manager` 安装、启动和更新本机 Host。各平台的服务管理方式见 [Host 使用说明](../../host/README.md)。

## 自部署连接服务

[`meerkat-connectivity-server`](../../connectivity-server/deploy/README.md) 通过 Iroh relay 协议协助建立
连接，并在直连不可用时转发密文。它负责 TLS 入口和 EndpointId 准入。业务身份、授权和会话由
两端管理，Host 执行 Agent 任务并保存历史。服务可观察路由、流量长度、时序和在线身份。
