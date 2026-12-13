# Host 远程入口

desktop 和 iOS 通过 Iroh QUIC 连接独立运行的 Meerkat Host。直连和中继共用同一个 peer
入口、设备授权和业务 dispatcher。Host 提供会话、Agent、历史与设备管理，本机 client
通过 IPC 连接同一 Host。见[通信架构](../../../../docs/architecture/communication.md)和
[统一连接 v1](../../../../docs/protocol/connectivity-v1.md)。

## 配置与配对

1. 在 desktop 的「设置 → 主机 → 远程控制」启用远程控制，或按
   [Host CLI 使用说明](../../../../host/README.md#本机与远程连接)用 `meerkat-host pair --enable-remote`。
2. 在 Host 上生成邀请。在 desktop 粘贴配对链接，或在 iOS 扫描二维码。邀请有效期五分钟，由 Host
   在核验设备持钥证明后原子消费一次。配对时由 Host 决定设备角色。
3. 以后重连时，client 用已保存的 Host 绑定和候选地址建立 QUIC 连接，Host 核验设备公钥并读取
   该设备当前授权。可在 Host 的远程设备列表撤销授权。

Host 设置保存 UDP bind、外部地址、HTTPS 中继地址和自动端口映射策略。UDP 端口为零时由系统分配，
固定端口冲突会报告错误。两类候选地址都留空时，Host 将当前 LAN 地址和实际 UDP 端口写入邀请，
并附上发行构建可选的默认中继。仅监听 loopback 的实例需要显式配置路由。候选地址变化后，可在
client 可以编辑已配对 Host 的路由，仍用已固定的身份验证连接。

自部署使用 [`meerkat-connectivity-server`](../../../../connectivity-server/deploy/README.md)。
私有中继的部署者将 Host 和 client 的 EndpointId 加入准入列表，再使用带相应 HTTPS 根地址的
邀请配对。中继准入授予转发权限。设备的配对、角色与撤销由 Host 管理。Iroh 在网络可达时可
切到直连，业务仍使用同一个认证会话。

## 身份与设备记录

- `remote/host-key.pem` 保存 Host 的 P-256 业务私钥，用于签名绑定 HostId 与网络 EndpointId。
  `remote/endpoint-key` 保存独立的 Iroh 网络密钥。
- `remote/devices.json` 保存设备 ID、公钥、角色和时间。peer 握手使用 SEC1 公钥，Host
  以 SPKI 编码读写设备授权库。授权和备注原子保存。密钥缺失或损坏时报告错误，避免自动更换
  身份导致既有授权失效。
- `last_connected_at` 记录最近一次成功建立认证连接的时间。备注只改变设备的显示名称。
  desktop 和 iOS 可以为远程 Host 保存客户端本地别名，实际连接路径另行显示。

## 模块与验证

| 模块 | 职责 |
|---|---|
| `server.rs` | 管理 peer listener、邀请、设备授权与连接生命周期 |
| `identity.rs`、`devices.rs` | 持久化业务身份与设备授权 |
| `peer/auth.rs`、`peer/pairing.rs` | peer 认证、设备持钥证明与单次邀请 |
| `mobile.rs`、`catalog.rs`、`control.rs`、`updates.rs` | MOBILE 业务请求、读取与按需订阅 |

订阅在返回 ACK 前完成注册，客户端收到 ACK 后读取快照。后续通知使快照失效，客户端按需重读。
远程订阅的处理独立于 desktop UI 帧。协议约定见[远程控制协议](../protocol/README.md)。
Host 的 peer 配对与业务用例位于 `crates/meerkat-host/tests/`，隔离联调见
[连接验证工具](../../../../tools/connectivity-validation/README.md)。
