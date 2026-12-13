# 跨端统一连接层设计

设计始于 2026-11-07。统一连接的开发期切换已完成。iOS 与 desktop 的公网 NAT 穿透仍是产品目标，首发范围与真机验收按 0→1 首发门禁确认。

## 1. 目标与取代关系

将远程控制和数据传输统一为经过身份认证的端到端连接。业务层不区分直连与中继，不长期维护“WSS 控制连接 + 另一套 P2P 数据连接”。连接层复用成熟实现，处理地址发现、NAT 穿透、路径选择、可靠 streams 和网络变化；不自研密码算法、QUIC、重传或拥塞控制。

本设计取代 11 月 5 日连接协调草案的目标方向：从 desktop 优先、有限自研协调、独立 bulk 通道，转为 iOS/desktop 同等支持、统一远程连接、优先复用 iroh。当前产品行为以 [通信架构](../../../architecture/communication.md) 为准。

范围：macOS/Windows desktop、iOS client 与 macOS/Windows/Linux Host 的远程通信，自部署基础设施，配对/撤销、多 Host、请求与事件恢复。保留本机 UDS/Named Pipe。不包含通用 VPN、任意公网端口分享、文件同步、屏幕/音视频控制，也不自动实现旧草案预留的 TCP 隧道或构建物下载功能。

2026-11-07 用户确认：Web client 首期走端到端加密 relay；iOS/desktop 直连优先、中继兜底。浏览器 P2P 不在首期范围；未来若成为硬需求，重新评估 WebRTC。

## 2. 两类路径与六种直连途径

P2P 描述通信关系；NAT 打洞是建立直接路径的方法之一；端到端加密在中继路径上也成立。实际数据路径只有 direct / relay 两类，不是七套传输协议。

| 直连途径 | 条件与边界 |
|---|---|
| 局域网 | 同网或路由可达，防火墙允许 |
| 公网 IPv6 | 地址可路由，入站防火墙允许；可能仍需协同探测 |
| 公网 IPv4 | Host 公网地址与端口可达 |
| 手工端口映射 | 公网端口映射至 Host 的 UDP listener；外层 CGNAT 不因内层映射自动解决 |
| 自动端口映射 | PCP / NAT-PMP / UPnP，依路由器支持、授权和租约续期 |
| NAT 打洞 | 双方通过实际使用的 UDP endpoint 协同探测，成功率依网络条件 |

这些途径重叠：映射产生一个公网地址，打洞也可能用于有状态 IPv6 防火墙。候选不以六种方式固定串行尝试；收集地址、并行有界探测、及时启用 relay。中继是一类兜底路径，可有多个节点与区域。

手工映射须支持固定 UDP 监听端口（冲突时显式失败，不偷偷换端口）和显式外部域名/IP/端口；旧 WSS 的 TCP 映射不能直接沿用。自动映射采用明确开关，建议默认关闭并由用户开启（设计建议，非用户已确认偏好）；停用、退出和续租失败释放/更新自身租约，不修改无关映射。显式地址、映射和直连都不能绕过身份验证。

## 3. 底层选型

首选验证 iroh + 自部署 iroh-relay：Host/desktop 使用 Rust，iOS 使用官方 Swift/UniFFI bindings，底层共用 Rust 网络实现。iroh 提供 QUIC streams、NAT 协调、密文中继和路径变化处理。不是让 iOS 另写一套打洞协议。

备选 WebRTC DataChannel + coturn：标准 ICE/STUN/TURN 和浏览器互通更有优势，但需承担 SDP、DTLS/SCTP、分片及跨语言库集成。自行组合 QUIC + ICE + 自研 relay 暂不优先；OpenTunnel 提供公网 TLS 入口，不是本目标所需的完整连接栈。借鉴 RustDesk 的职责分离，不移植其应用网络核心。

选型门槛：固定 Rust core、Swift bindings 和 relay 的兼容版本，验证平台矩阵、构建产物、可取消性、私有 relay/发现配置、准入扩展和网络表现。库的宣传穿透比例不作为验收依据。未通过门槛前不删除当前可用实现，也不称选型已落定。

## 4. 架构与归属

| 层 | 职责 |
|---|---|
| `meerkat-protocol` | protobuf 消息、能力/版本、公共 framing 与错误契约；不暴露 Host 内部类型 |
| 新 `meerkat-connectivity`（建议名） | endpoint/connection/stream 生命周期、地址配置、路径事件、背压与取消；无 GUI、业务资源、CLI 或全局 logger |
| `meerkat-host` | 配对、设备与角色授权、认证入口、命令和资源 handler；网络工作不依赖 UI |
| `meerkat-client` / iOS MeerkatKit | transport 适配、请求状态、事件恢复；业务层不依赖 relay framing |
| desktop / iOS UI | State/Action 或现有状态流接收连接事件，显示直连/中继与错误；无逐帧探测 |
| 控制基础设施 | 受认证的地址发现、基础设施准入、节点配置；不执行 Host 业务授权 |
| relay | 验证基础设施使用权、转发密文、限额与计量；无业务消息、历史或离线队列 |

连接协调与转发逻辑分离，不强制仿照 hbbs/hbbr 创建两个自研服务。iroh 已负责穿透协调，不重复建设一套候选交换协议。产品控制服务只补齐发现/准入需求。初期可同机部署，控制与 relay 可独立扩缩；一个包装 executable 不是硬性要求，优先采用上游可维护的独立 relay binary。

## 5. 地址发现与基础设施

初期配对信息携带 EndpointId 与自部署 relay URL，可另带直接地址。直接地址可变化，不能充当身份。禁止隐式启用第三方公共 relay、DNS/Pkarr 发布或遥测；使用明确配置的基础设施。已知地址可直连时，不因控制服务暂不可用而强制失败。

动态发现按需引入：EndpointId → home relay/候选地址，发布须验证 endpoint 持钥证明，查询须按配对/访问策略控制；设版本、过期和重放边界。控制服务给出的映射不赋予对端业务身份。初期固定 relay 的地址由配置/配对交换，relay 地址变化可人工更新，不假装已经拥有无缝发现与跨区迁移。

首发已实现的范围是配对与配置提供的直连候选和明确的 HTTPS relay。客户端用系统 DNS 解析已有候选中的域名。iroh 可以通过已知 relay 协调候选交换与打洞。按 EndpointId 查找未知 Host 路由的全局目录、自动寻找替代 relay，以及目录离线恢复留待独立规格。[连接验证范围](../../../../tools/connectivity-validation/results/product-matrix.md)

relay 准入优先验证上游 EndpointId allowlist 或授权回调；shared token 仅适合受控自部署，不把项目级秘密嵌入所有发布客户端。是否需要短期 endpoint-bound ticket 取决于已固定版本的扩展能力，不假定上游现有 ticket 就是 Meerkat 授权票据。准入检查失败默认拒绝新连接；活动连接撤销、限额和用量回调必须验证，不能只测试新连接认证。

自部署须提供 HTTPS/WebSocket relay 入口，以及所选版本要求的 UDP 地址观测能力；端口和反向代理要求以固定版本验证为准。UDP 被禁时验证 TCP 443 relay；仅开放 443 不保证代理允许 WebSocket。基础设施不保存业务 payload，日志不记私钥、票据、配对秘密或候选交换正文。

## 6. 身份、配对与授权

保留稳定的产品 HostId，网络身份采用独立 EndpointId；不把 IP、relay URL、stream ID 或 EndpointId 可查询性当作权限。现有 P-256 配对身份与 iroh Ed25519 网络身份不能直接等同。

首次配对通过扫码取得可信材料，将 EndpointId 绑定到业务身份，并使用 QUIC 自身加密。发现服务器返回的 key 只用于连接候选。密钥轮换须经当前可信身份授权并更新绑定。凭据丢失时经用户显式配对重新建立信任。各平台使用安全存储策略，原子保存公开配对记录并显式报告失败。

首次 relay 配对的准入顺序：首版自部署由部署者预授权新 client EndpointId，再使用 Host 邀请完成业务配对；邀请本身不授予 relay 使用权。未预授权时显示基础设施准入错误，可先局域网配对并登记 endpoint。未来云端可增加受限邀请兑换接口，但不是首版隐含依赖。

新配对由用户在 Host 明确开启，在有限时窗内用足够随机的单次邀请秘密和已固定的 Host EndpointId 完成；未通过邀请校验不开放业务接口。不继续依赖“来自直连所以允许配对”的旧假设。邀请可经 direct 或 relay 使用，路径不改变授权。格式、有效期与速率限额在 wire 设计中定值；禁止把长期 relay 凭据当作配对秘密。

已配对连接先验证预期 EndpointId，再完成业务设备认证；签名挑战绑定协议域、双方网络身份、随机 nonce 和当前连接（优先成熟 exporter/channel binding，须验证 Swift 能力）。认证前限制字节、时间与并发。网络身份绑定方案不通过验证时停止接入，不退回 insecure verifier。禁止在 0-RTT 执行配对、认证消费或有副作用命令。

撤销由 Host 权威执行：立即终止该设备所有连接与 streams，阻止重新认证；relay 准入撤销是额外资源措施，不能替代业务撤销。角色变化重新校验活动资源。relay 或发现服务作恶不应取得业务明文或伪造可信 Host；其仍能观察元数据、阻断通信。

## 7. 业务传输与多流

最终远程传输为专属 ALPN + QUIC streams + 长度前缀 protobuf，不长期保留内层 WebSocket/第二层 TLS。ALPN 建议 `meerkat/1`，正式值须在实施前登记；不将其混同现有 HTTP `/v1`。每帧 u32 big-endian 长度，读取长度后先校验上限再分配。起始沿用现有 128 MiB 消息硬上限，连接/流/全局缓冲另设更小可配置预算，不能按并发数无限乘大。

每条连接先建立唯一控制 stream，完成版本、能力和设备认证；会话命令、回复及有序事件走控制 stream。大块附件使用独立双向 stream，首帧带版本、用途、TransferId/request ID 和经认证控制流签发的资源授权；未认证或未声明能力的流立即拒绝。授权绑定当前连接与资源范围，不因知道 stream ID 获权。

控制 stream 关闭、协议失败或认证失效即关闭该连接的全部资源 streams，不保留孤立 bulk。建议同一 Host 与同一设备身份仅一个活动业务连接：新连接完整认证成功后原子取代旧连接，关闭旧流；未认证连接不得挤掉旧连接。路径迁移不创建新 session。多标签页共享连接 owner 或分别配对，不隐式竞争相同设备身份。

跨 stream 不假定顺序。业务资源 ID 独立于 QUIC stream ID；使用有界缓冲、并发上限、公平调度和独立取消，bulk 不能耗尽控制流预算。保留业务请求去重、NotSent/OutcomeUnknown、事件游标和 epoch 语义；传输写入成功不等于命令已执行。连接断开后不盲重试有副作用操作。

IPC 保留 UDS/Named Pipe 的 OS 用户认证和现有 framing，共用消息和 handler；远程流不能借 loopback 地址绕过认证。无需让本机 IPC 经过 iroh。

实施初值已冻结于[wire v1](../../../protocol/connectivity-v1.md)：ALPN `meerkat/1`；native/Web 帧 128 MiB/1 MiB；握手 64 KiB；bulk chunk 64 KiB、并发 4；发送队列 8 MiB（控制预留 1 MiB）、bulk 接收 8 MiB、完整控制帧全局 permit 256 MiB。邀请 32 随机字节、5 分钟单次消费；dial/auth/cancel 为 20/10/1 秒。签名域与确定性编码使用公共 fixtures；预算须在分配前取得且可取消。

## 8. 连接生命周期、移动端与可观测性

连接状态至少包括 idle、resolving、connecting、authenticating、ready、reconnecting、failed、closed；ready 路径状态独立为 direct / relay / unknown（必要时表达过渡或多路径）。未知状态不得猜测为直连。

已知地址、映射候选、打洞与 relay 在有界预算内协调，避免串行长超时；库内路径切换不产生第二个业务 session 或重复提交命令。具体探测节奏采用上游机制，拨号总期限、认证期限、取消传播和退避必须由适配层统一限定，参数由验证结果定值。路径质量选择能力以固定版本 API 为准，不承诺库没有提供的“永远最快路径”。

同一连接内迁移由底层负责；连接已经断开则按业务重连与恢复处理。iOS 沿用进入后台关闭业务连接、回前台重连的生命周期，不承诺后台常驻/打洞。Wi-Fi/蜂窝切换、权限被拒、设备休眠/恢复分别测试。Host 常驻 endpoint，客户端按连接需求持有；网络 timer 不轮询唤醒 egui。

UI 主显示直连/中继，诊断记录 IPv4/IPv6、候选来源（仅库可可靠提供时）、relay 节点、RTT、连接耗时、错误阶段与恢复结果。映射、打洞来源无法确定时只显示可确认的路径，不编造分类。分别计量直连与中继字节，不以“曾经打洞成功”推断当前流量未走 relay。

## 9. 开发期连接切换与首次发布

目标是一套远程连接架构。开发期已切换到统一 peer 入口，保留本机 IPC。

**2026-11-09 首发范围。** 用户确认项目尚未正式发布，按 0→1 处理。首发验收以全新安装、首次配对、凭据保存、核心业务及故障恢复为起点。不兼容的协议和凭据异常需显式提示并保留认证边界。旧格式、旧 WSS 和旧二进制仅用于开发期回归记录。现行首发门禁取代早先的旧版迁移与重新配对政策要求。

开发期移除旧远程 transport 与 relay framing 时保留业务协议、IPC 和历史数据，并在新通路保留对应的安全与恢复场景。

2026-11-08 调整的开发期执行顺序与 M1–M5 结果已归档；F/T 验收按实际首发范围分别记录，发布与部署单独授权。

## 10. 验证门槛

| 场景 | 验收证据 |
|---|---|
| iOS 与 desktop 分别连接 Host | 真机/真实 OS 全链路业务认证、命令、事件；Windows 不以交叉编译代替 |
| 同 LAN、公网 v4/v6、手工 UDP 映射 | 确认实际 direct 路径和业务正确性；映射占用、外部端口不同、DDNS 变化 |
| 自动映射 | 支持协议、续租、关闭清理与失败回退；不影响无关租约 |
| 不同 NAT、蜂窝 CGNAT、复杂 NAT | 记录真实拓扑、直连/中继结果，失败可解释且有兜底 |
| UDP 全禁、仅允许 WSS 的网络 | 自部署 relay 成功；代理阻断时有明确错误与有界退出 |
| relay → direct、路径失效 | 持续业务/大块传输正确；不重复命令，不错误宣称所有切换无断线 |
| iPhone 网络切换/后台/前台 | 清理、取消、重连、事件恢复及资源释放 |
| 错误身份、重放、撤销、旧绑定 | 拒绝越权；活动流关闭；发现/relay 不能授予业务身份 |
| 慢接收端、多流、大消息、断流 | 内存有界，控制流可用，取消可靠，长度越界提前拒绝 |
| relay 重启、准入不可用、版本错配 | 有界恢复或明确失败，不依赖未配置公共服务 |

度量：首条已认证业务消息延迟、连接成功率、直连字节比例、中继字节、恢复时间、内存/CPU/移动端功耗；注明网络、版本和样本数。不设未经测试的穿透率承诺。必须验证 Swift 与 Rust 的能力交集、私有基础设施配置和安全存储，不仅编译 demo。

实施检查沿用仓库 AGENTS：相关 Rust tests/clippy/fmt，协议改动运行生成与一致性检查，iOS 按本地约定验证；原生 diagnostics 仅用户要求时运行。实验使用隔离 config-dir，不碰正式 Host 服务或路由器配置，真实网络/映射操作另按实际授权执行。

## 11. Web client 的提前预留

用户已确认 Web client 首期经端到端加密 relay 访问 Host；本轮实施计划包含浏览器传输验证，不包含完整 Web 产品界面。浏览器直连留到后续需求重新评估。iroh 官方当前浏览器 Wasm 模式仅 relay，不具备原生 UDP 打洞；Node.js NAPI bindings 不能用于网页。浏览器也不能把现有自签名 WSS 当成可任意 SPKI pin 的原生 socket。

### 11.1 接口与协议

业务协议面向“可靠有序 streams + 能力”，不向上暴露 Tokio 类型、文件描述符或 QUIC 专属操作。原生实现使用 QUIC，浏览器先用 iroh Wasm 的相应 stream API；类型名/接口粒度由实现者决定。控制与 bulk framing、认证语义共用，协商接收帧上限、并发流与传输能力；浏览器使用有界分块、流式附件，不要求一次把 128 MiB protobuf 消息复制进 JS/Wasm 内存。Host 根据客户端能力拒绝不支持操作，不以 client profile 自动授予权限。

如果未来必须浏览器直接 P2P，重新评估 WebRTC DataChannel + coturn；DataChannel 是消息传输，须显式实现分片、背压、关闭和多流语义映射，不能假装等同原生 QUIC stream。WebTransport 是另一候选，但不能把它当成浏览器任意 NAT 打洞能力。避免为了未来可能性立即实现多套 transport。

### 11.2 配对、密钥与网页信任

Web 安装实例作为独立设备，由 Host 显式配对、命名与撤销。支持临时会话与明确选择的持久设备，清除站点数据/隐私模式可能导致重新配对；不把共享浏览器视为单一可信个人设备。

WebCrypto 的不可导出 key 与 Wasm 所需 Ed25519 私钥是否可兼容必须验证。不能承诺浏览器等价于 Keychain，也不把长期秘密放 localStorage。持久化优先评估 IndexedDB 中的受保护材料，说明同源脚本仍可能使用身份或读取 Wasm 内存；不把加密存储当作 XSS 解决方案。页面代码的发布方属于客户端可信计算边界：恶意前端更新能窃取明文，relay E2E 无法消除此风险。正式 Web 部署需明确可信 origin、依赖与 CSP 策略，并允许自部署前端。

邀请秘密只在显式配对流程消费，不进入日志、分析或 Referer；若使用 URL fragment 导入，读取后立即清除地址栏中的秘密并禁用配对页第三方脚本。多个标签页不得隐式创建无限 endpoint/连接；采用明确单 owner 或有界多会话设计，关闭页面/冻结恢复均按断线恢复语义处理。

### 11.3 部署与浏览器安全边界

Web 前端可作为 HTTPS 静态站点部署，Host 业务仍端到端抵达设备，不新增解密业务的云网关。Wasm relay、发现/授权 API 的 CORS 和 WebSocket Origin 检查分别配置；Origin 不是设备认证，非浏览器可伪造。若使用 cookies，单独处理 CSRF、SameSite 与跨站 WebSocket 劫持；不默认把网页登录 cookie 当 relay 使用凭据。浏览器 WebSocket API 的认证头限制须纳入 relay 准入验证，优先短期受限机制，避免长期 token 出现在 URL/访问日志。

不依赖后台标签页永久运行、Service Worker 长连接或浏览器能够访问本机任意端口。DNS、TLS、secure context、跨 origin、CSP/Wasm 加载和实际支持浏览器都属于端到端验收。仅监听 localhost 的 IPC/管理入口不向网页开放。

Web 门槛：Safari/Chrome/Firefox 的目标版本矩阵、Wasm 构建大小/加载成本、私有 relay 准入、配对与清除数据、大附件内存、页面冻结/恢复、多标签页、Origin/XSS 威胁边界。浏览器功能实现前定支持矩阵；本轮架构需验证不存在阻断性 API 缺口，不宣告已支持。

## 12. 待定与实施前决策

- 已确认：Web 首期仅 relay，iOS/desktop 直连优先、中继兜底。
- 首发前确认支持的平台与连接路径，完成对应的产品验收。
- 验证后决定：iroh 固定版本及 Swift API 覆盖、channel binding、准入/活动撤销/计量扩展。
- 实施者确定并写入协议：配对邀请格式/限额、framing/stream preface、能力协商、资源预算、超时、状态事件、自动映射默认策略的最终产品确认。
- 开发期实现与复审结果已归档。若技术验证推翻 iroh 选择，回到 WebRTC 对照。

## 13. 外部依据

以下为本次调研所查官方资料，API/支持范围需按锁定版本复核：

- [iroh Swift bindings](https://docs.iroh.computer/languages/swift)：UniFFI/XCFramework 与 iOS 接入。
- [iroh NAT traversal](https://docs.iroh.computer/concepts/nat-traversal)、[relay](https://docs.iroh.computer/concepts/relays)：协调、密文转发与直连路径。
- [网络配置](https://docs.iroh.computer/configuring-networks)、[地址发现](https://docs.iroh.computer/concepts/address-lookup)：WSS、UDP、端口映射和私有发现。
- [iroh-relay 源码](https://github.com/n0-computer/iroh/tree/main/iroh-relay)：自部署与准入。
- [浏览器限制](https://docs.iroh.computer/languages/wasm-browser)、[版本策略](https://docs.iroh.computer/about/release-policy)。
- [libdatachannel](https://github.com/paullouisageneau/libdatachannel)、[coturn](https://github.com/coturn/coturn)：备选 WebRTC/ICE/TURN 栈。
