# 统一远程连接 wire v1

desktop 和 iOS 通过 Iroh QUIC 连接 Host。连接协议负责协商能力、验证双方身份，并将控制消息和附件流绑定到同一条已认证连接。

## framing 与握手

ALPN 为 ASCII `meerkat/1`，不是 HTTP `/v1`。每条消息前缀为四字节 u32 big-endian 长度，不含前缀自身。零长度、截断、超过协商值或 128 MiB 硬上限均关闭连接；先校验，再取得内存 permit，最后分配。取消中的半帧不可重用。

控制流每个长度前缀后的 payload 始终是 PeerControl envelope，以 oneof tag 区分消息；缺失/未知 body 或当前阶段不允许的 body 均拒绝，不通过尝试解码猜类型。client 首先打开唯一双向控制流：PeerHello → PeerChallenge → PeerAuthenticate（或 PeerPair）→ PeerAuthenticated。版本必须为 1，未知版本返回 incompatible；认证前每帧至多 64 KiB，整个握手有 10 秒期限。0-RTT 禁用。认证前仅允许上述顺序及 PeerError；认证成功后业务只使用 Frame8；附件 Prepare/Cancel 也是其中的 DesktopRequest，授权经 DesktopReply 返回，不另开 grant 控制消息泵。现有业务 Frame 保留在 envelope 的 frame 字段内。接收帧上限包含 envelope 开销。未知枚举拒绝。

PeerHello/Challenge 各带本端能力；两端 max_frame_bytes/max_bulk_streams 分别取 min。非法零帧上限或超过硬上限拒绝；bulk 上限 0 表示禁用，超过 4 非法。Profile 不授予权限。Attachment stream 的第一帧是 PeerStreamPreface，kind=2；kind=0 或未知值拒绝；控制流 kind=1。认证前不接收 bulk。

## 已认证 mobile service

Peer 认证后先发送 `Frame(ClientMessage.service_hello)`，明确 `profile=MOBILE`。Host 返回匹配 request ID、profile、当前 HostIdentity/epoch 与权威 role 的 `ServiceWelcome`。可选 `host_name=6` 仅供显示。profile 选择业务投影，设备授权来自认证结果。

远程认证后的 Welcome 可通过 `relay_qad=7` 提供当前生效的 QAD 配置，最多四项。每项包含明确的 HTTPS relay URL 和非零 UDP 端口。控制端只接受与已知 relay URL 精确匹配的单一有效提示。缺省时跳过探测。首次配对在记录持久化后应用配置，探测和打洞均不影响业务认证与 WSS 连接。

启用托管接入的 Host 可通过 `managed_connection=8` 提供 HTTPS 控制入口、部署标识、relay 地址和握手时的授权同步状态。控制端在完成身份验证后保存配置。客户端可忽略 Welcome 中的可选托管配置。托管邀请在紧凑邀请之后追加一个点和 base64url 编码的 JSON，字段为 `origin`、`deployment_id` 及可选的 `ticket`。控制端先进行有时限的 UDP 直连尝试，在路由不可达时才兑换票。[托管接入设计](../archive/superpowers/specs/2026-11-11-managed-connectivity-design.md)

本机与远程应用会话共用 Host 协议 revision 3。
Iroh `PeerControl` 握手仍为版本 1。应用 revision 不匹配时 Host 返回 `revision_mismatch`。

MOBILE 接收 `Request` 与 `UpdatesUnsubscribe`，直连和 Iroh 中继共用 catalog/control/订阅 handler
与 75 ms 合并通知。唯一允许的 `DesktopRequest` operation 为 `resource_transfer`，仍经同一已注册应用连接校验 id/epoch、签发 grant。Host 拒绝其他桌面操作。控制流与附件 worker 共用该连接的 Arc/ResourceContext，关闭、替换、撤销同时释放在线 guard 与资源，不另开业务 reader。

Mobile 请求同样在 prost 前检查 repeated metadata 的 4096-field 上限，包括 answers、Since tags 和附件 metadata；opaque text/chunk 不递归解码。catalog 在锁内汇总借用源并取得构建 allowance 后才克隆 published 状态，control 单 owner Job 持有实际 exchange lease，复用 owner 的 source preflight 后才执行修改/构建回复。网络取消不释放排队或 blocking-read owner 尚持有的 payload；超时回复使用从原 exchange 切出的 2 KiB 小 envelope，不重复申请大额额度。主动 updates 在复制 dirty UUID/构建 DTO 前取得 64 KiB 有界 batch reservation，并持有到排队完成，每帧编码另遵守协商长度。

关闭前的明确拒绝回复通过原 control bridge 排空完整 frame，再发 FIN 并等待传输确认，Host 最多给 shutdown 1 s。半 prefix/body 失败或取消仍直接 abort 并释放。普通 flush 只表示写入本地 bridge，QUIC 送达须等传输确认。

## Host peer 配置与 owner 配对

`HostSettings.peer_connectivity` 与 `HostSettingsPatch.peer_connectivity`（tag 5）保存独立 UDP bind、typed `host` / `port` 直连输入、显式 HTTPS root relay URL 和默认关闭的 `automatic_port_mapping`。patch presence 替换完整 peer 配置，absence 保持原值。缺少 peer 配置的旧设置需要显式配置，UDP 端口由 peer 配置独立决定。

owner、当前 epoch 和 expected settings revision 仍由统一 dispatcher 校验。地址、数量、重复值和 relay URL 等完整验证后原子保存，保存失败不发任何网络 effect。损坏或不可读配置不启动网络、不覆盖原文件。零 UDP port 由系统分配。固定端口冲突时，Host 发布 FAILED。保存成功但启动失败保留配置，供编辑或重试。Host 有可用 relay 时，邀请携带它的实际 HTTPS 地址，由 Iroh 协调打洞并在需要时中继。没有 relay 时，邀请携带显式直连地址，或 Host 当前 LAN 地址和实际 UDP port。仅绑定 loopback 的实例须显式配置路由。

**显式重试**：提交当前完整、相同值的 `peer_connectivity` patch 会重配 endpoint；没有配置内容变化时 settings revision 不增加。仅提交相同值的 `remote_enabled=true` 不重试。异步 endpoint 结果通过既有 `GlobalResource::Remote` 订阅发布（remote status revision 增加），客户端按变更通知重读；不需要 UI 轮询。

`DesktopRemoteStatus.peer`（tag 10）报告 peer listener state、实际 UDP bound address、公开 EndpointId、有限 direct/relay 输入和 Failure。字段编号 4–8 保留。私钥继续使用既有 `remote/endpoint-key` 存储；状态和日志不携带私钥或 invitation。重配取消旧 accept、会话、资源流和邀请，保留 500 ms close grace 后释放旧 socket，再绑定新配置；关闭 remote 停止 peer，IPC 继续提供管理服务。

Owner-only `StartPairing` / `ReadPairing` / `CancelPairing` 管理同一个 tracked flow（request ID、holder、pairing revision）。有 peer 配置且 listener 已运行时，payload 使用[紧凑配对码](../../proto/fixtures/connectivity/pairing.md)的 `meerkat://pair#...` 格式。二维码携带 EndpointId、身份绑定摘要、16 字节邀请码和 Host 当前发布的路由。Host InvitationBook 在五分钟内允许原子单次消费，取消、重配或关闭远程控制会使邀请失效。只有发起者能读取或取消该 flow。过期读取为 EXPIRED 且无 payload，设备保存后才发布 PAIRED。codec 位于 `meerkat-connectivity::pairing_link`，`meerkat-client::pairing_link` re-export 同一 codec。

## 预算与期限

| 项目 | 初值 |
|---|---|
| native / Web 单帧 | 128 MiB / 1 MiB |
| 握手单帧 | 64 KiB |
| bulk chunk / 并发 | 64 KiB / 4 |
| 每连接发送排队 | 8 MiB，内含控制专用 1 MiB |
| 每连接 bulk 接收 | 8 MiB |
| 全局完整控制帧 | 独立 256 MiB permit |
| dial / auth / cancel | 20 s / 10 s / 1 s |
| 邀请 | CSPRNG 32 bytes，5 min，单次原子消费 |

队列额度不要求完整控制帧小于 8 MiB：完整帧持全局 permit，发送按 chunk 使用队列预算。等待任何 permit 都可取消，不能先分配再等待。控制关闭/撤销立即关闭全部子流。grant 为 Host 签发的随机不透明令牌，服务端记录 device、connection、resource、range、expiry；不能跨连接使用，stream ID 不作为业务身份。

## 附件授权与流

`max_bulk_streams > 0` 表示安装了此附件协议；没有附件 handler 的端点必须协商为 0。`resource.proto` 定义的 `PeerResourceGrant` 包含 request ID、epoch、direction、32-byte SHA-256 与 total bytes。`DesktopRequest.resource_transfer` 使用 tag 56，`DesktopReply.resource_prepared` 使用 tag 49。

Prepare 只接受上传 metadata 或已有 ReadImage 的 session/image ID，没有任意文件路径。显式 `DesktopAttachmentRequest.begin=4` 初始化 staging；空 Put 仍非法。上传复用现有 Store：同一 principal/upload ID、完全相同 metadata 才能恢复，grant 从 Store 已提交的 next offset 开始，已验证完成则直接返回已有 upload result。重连不自动重放未知结果的上传。下载经过原 ReadImage 的授权与 deferred history 读取，固定不可变 snapshot；文件后来变化不改变此 grant 的内容。

grant 是 CSPRNG 32 bytes，绑定当前 device、网络 connection ID、应用 ConnectionId、epoch、方向、resource、范围和 monotonic 60 秒期限；Unix expiry 仅用于展示。每连接最多 32 个 grant/pending 与 64 个 request memo。相同 request ID/内容返回同一 descriptor，改内容或把 transfer ID 绑定到另一请求返回 `id_conflict`。claim 在 owner 内原子执行且仅一次；角色变化、撤销、连接关闭使授权失效。Host 网络任务每秒清理已到期状态，所有 claim/chunk/终止检查仍按精确 monotonic deadline 拒绝过期权限。

bulk 首帧 `PeerStreamPreface` 必须逐项匹配 grant 的 resource/range/direction/epoch，未知用途拒绝。之后的 `PeerAttachmentFrame` 是 Chunk(offset,data)、Ack(next_offset)、Host-authored Result(total_bytes,sha256,upload) 或 Error；encoded envelope 最多 64 KiB + 1 KiB，Chunk 非空且最多 64 KiB。上传每个 chunk 等待 Store 的 ack，完整范围、图片校验与 FIN 后才有成功 Result；下载校验连续 offset、精确总量、SHA-256、terminal Result 与 FIN。截断、尾随数据与 reset 不能成功。取消一条 stream 不关闭控制流；控制流结束关闭所有资源任务及 budget 等待。

## 原生内存 ownership

Frame body 借用原始 buffer，编码直接写入一个 destination，避免中间完整副本。Host 在读取长度后原子保留 `max(2*N, N+2*R)`，N 为已验证帧长、R 为现有 16 MiB desktop reply 契约。该 lease 随 request 进入 Host inbox/Responder，deferred/service 工作也持有它；网络 runtime 停止不能提前退还 owner 尚在使用的额度。reply 编码复用同一 lease，不在持有 request 时排队申请另一份额度；编码完成后缩至实际 buffer capacity，随 outbox 保留到写完。IPC 保留原兼容路径。

这些计数约束 control byte buffers、reply 构建/编码重叠与附件网络 snapshot/chunk，不宣称限制全部 Rust metadata 或进程 heap。已有 Store staging、history/business cache、图片解码另有自己的限制。请求的已知 repeated metadata 路径在 prost 解码前最多 4096 个 wire fields；附件准备 metadata 最多 64 KiB，不把任意图片/text bytes 递归解释成 protobuf。

snapshot 在 owner 复制前 nonblocking reserve；8 MiB bulk receive pool 中 snapshot 至多占 7 MiB，为四条 stream 的 envelope/decode 保留至少 1 MiB。send pool 的固定 control bridge（两向 duplex 与两个 chunk，共 256 KiB）也先取得 reservation；完整帧仍由全局 lease 而非 8 MiB chunk queue 持有。底层 QUIC 另显式限制为 5 条 bidirectional streams（控制 + 四条附件）、无 uni stream、单 stream receive window 1 MiB、connection receive/send window 各 8 MiB，避免隐藏的无限 transport buffering。

验证包括真实授权上传/历史图片下载、截断与恢复、grant 滥用及撤销。普通照片不足以填满 bulk pool，因此 7 MiB 压力用明确标注的 synthetic transport backlog，每个 owner 都持实际分配的 64 KiB buffer 与 permit；另用真实 128 MiB raw/decoded buffers 验证全局峰值与 cancellation。它们不是生产照片吞吐 benchmark，也不替代 iOS/Web 验收。

## 签名编码

P-256 ECDSA SHA-256，签名固定 64-byte r||s，公钥固定 SEC1 uncompressed 65-byte；网络 EndpointId 固定 32-byte。签名不使用不稳定的 protobuf 序列化。文本为 UTF-8，变长字段为 u32 big-endian 字节数加原字节，不做 Unicode normalization。下文 `length(X)` 表示这个长度前缀与 X 的完整字节；签名域末尾的 `\0` 表示单个 NUL byte（0x00），不是反斜杠与数字字符。

绑定输入：`meerkat/1/identity-binding\0` + length(HostId) + length(SEC1 key) + EndpointId + u64 big-endian revision。revision 非零且单调增加；HostId 非空、最多 1024 UTF-8 bytes。必须用已可信业务公钥验证，不能从未可信绑定本身建立信任。

认证输入：`meerkat/1/device-auth\0` + u32 version + Host EndpointId + client EndpointId + server nonce(32) + TLS exporter(32) + server connection ID(32) + length(device ID) + u32 negotiated max_frame_bytes + u32 negotiated max_bulk_streams。exporter label 为 `EXPORTER-Meerkat-peer-v1`，context 为空。nonce 和 connection ID 均为每连接新生成随机值。正常认证的 device ID 非空、最多 256 UTF-8 bytes。

配对输入：`meerkat/1/device-pair\0` + length(pair context) + invitation(16) + SEC1 device public key(65) + length(device name)。pair context 是上述完整 device-auth transcript，但 device ID 必须为空（仍编码四字节零长度）；version 固定为 1，其余 endpoint、nonce、exporter、connection ID 与协商能力都取本次连接。invitation 和公钥直接追加固定长度字节，不加长度前缀；device name 非空、最多 256 UTF-8 bytes。使用待配对 device 私钥对整个配对输入签名；该独立域的持钥证明不能替代 invitation 校验。Host 在验证证明后原子消费仍有效的单次邀请，才建立设备授权。纯 Rust transcript formatter 依赖调用方先校验文本、版本与 revision；Swift encoder 同时执行这些形状校验。

[共享 fixtures](../../proto/fixtures/connectivity/) 的 lengths.tsv 跨 Rust/Swift 校验分配前长度检查；binding.bin 使用 HostId `host-test`、65 个 0x04、32 个 0x07、revision=42；auth.bin 使用五个分别填充 0x01..0x05 的 32-byte 字段、device ID `device-test`、1 MiB/2 能力。pair.bin 使用同样的五个固定字段与 1 MiB/2 能力，但 pair context 的 device ID 为空；invitation 为 16 个 0x06，公钥为 65 个 0x04，device name 为 `device-test`。signature.json 提供对 auth.bin 的真实 P-256 公钥（SEC1）、消息与 64-byte P1363 签名，供跨语言验证 SHA-256 与 raw r||s 编码，不含私钥。control.tsv 固定 oneof tag，确保 Rust/Swift 区分 authenticate/pair/error/frame。fixtures 是公开编码判据，不是可用身份、私钥或邀请。

## Desktop peer 接入

Desktop 的远程 Host 记录包含经外部可信配对链接导入的签名 binding、minimum revision、原始 typed host/UDP-port 和 HTTPS relay hints。编辑地址只替换 hints，HostId、业务公钥和 EndpointId pin 继续用于验证。每次重连重新解析 DNS，DNS 最多 2 秒，与 QUIC 共用一个 20 秒 deadline。

每个 desktop instance 使用独立 credential account：P-256 为 `device-key[:config-dir]`，32-byte network secret 为 `endpoint-key[:config-dir]`。两者在消费 invitation 前通过 blocking pool 安全持久化；重连遇到缺失、损坏或不可读的 key 会显式失败，不自动替换。客户端先校验 PeerChallenge 的 EndpointId、签名和扫码取得的绑定摘要，重配时同时校验现有身份 pin 与 revision。通过后才发送邀请码。配对继续使用同一条已认证控制流完成 DESKTOP ServiceHello/ServiceWelcome，核对 HostId，并从 welcome 取得主机名与授权角色。客户端随后原子保存完整签名绑定与路由；保存失败不加入内存或启动连接。

同一 instance 的所有 Host 与配对共享一个活 Endpoint。客户端使用空的 explicit relay transport 起步，之后仅添加明确配置的私有 HTTPS relays，不启用默认公共服务。单个 Host 最多 4 个 relay，活 Endpoint 的累计 union 最多 32 个；重复项不占新额度，超限整次拒绝并保留已有连接。Weak cache 在最后一个连接/配对释放后不保留 socket 或 relay map；单独关闭一台 Host 不关闭其余 Host。路线来自 selected-path subscription，经 worker generation 与连接 generation 校验后进入 State/Action；默认、断开与关闭后为 Unknown，没有 UI polling。

现有 Settings → Host → Remote Control 提供 UDP bind（0 允许 OS 分配，非零冲突显式失败）、外部地址、private relay、默认关闭的 automatic port mapping，以及 owner-protocol status/error。保存与“按已保存设置重试”发送完整 `peer_connectivity` patch；重试不发送未保存 draft，也不以 `remote_enabled=true` 代替重配。失败保留 draft 与保存错误。配对按钮以 peer listener 状态为准。

新增 Host 的配对 sheet 可先准备并复制稳定的公开 client EndpointId，交给私有 relay 运营者预授权，再使用 Host 的 `meerkat://pair#...` 邀请。Relay 准入由运营者单独授权。DNS/QUIC 失败与业务身份拒绝分别展示；普通 timeout 不被推断为已确认的 relay admission refusal，失败不删除业务或 network credentials。

## Swift 产品资源接入

Swift 的 MOBILE service 使用同一认证连接、唯一 Controller 控制读取循环和最多四条资源流；原图与上传走 bulk，缩略图保留 MOBILE variant。grant 的 Unix expiry 只供展示，授权期限由 Host monotonic clock 执行。每条资源独立取消，检查范围、摘要、终止结果及 clean FIN；资源错误不隐式回退到控制上传。

应用网络 byte buffer 使用全局 256 MiB 配额；每连接发送 chunk 共享 8 MiB（控制预留 1 MiB），在途 bulk 接收另限 8 MiB。最终组装和 Kit 图片缓存计入全局配额，不计入在途接收限额。分配前准入失败返回 `resource_limit`；流名额等待可取消且有界。源 chunk、排队编码、解码回复及交付 Data 的配额跟随实际 owner，调用方取消不提前释放 writer 仍持有的字节。调用方原始照片、Swift 对象/字符串、平台解码图片及运行时内部内存不属于此 byte-buffer 上限。

当前 Swift 控制接收为原始帧与解码副本保守预留 `3 * payload + 64 KiB`。因此宣告的 128 MiB framing ceiling 不代表已验证能接收任意该大小控制帧：约 85 MiB 以上帧即使全局预算空闲也无法准入，拒绝会关闭控制连接。真实 12 MiB bulk 传输、背压下控制存活和合法大小 Host 图片业务已测试；它们不替代最大控制帧、真机切网或实际 TLS relay 故障切换验收。
