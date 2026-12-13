# G0：冻结、资源与性能补充验证（2026-11-07）

数据见 [lifecycle-performance.json](lifecycle-performance.json)。仅实验探针；没有改产品连接实现，没有重测 NAT 或端口映射。

## 浏览器生命周期与资源

固定 core/relay 1.4.1，同一台 Mac 上运行私有 TLS relay 与 relay-only Host，禁用 port mapping。原生 Host 显式信任实验 CA，浏览器仅独立自动化 context 接受实验自签证书，不改系统信任库。此拓扑验证生命周期，不代表公网质量。

- Chrome：CDP `Page.setWebLifecycleState(frozen)` 15 秒，恢复、取消、1 MiB 重连，3/3。
- Firefox：独立 profile 的唯一进程树 `SIGSTOP/SIGCONT` 15 秒，恢复、取消、重连，3/3。这是 OS 进程挂起对照，不声称调用了 Firefox 页面生命周期 API。
- Safari 冻结仍 **BLOCKED**：最初三轮暂停了“导航后新增的唯一 WebContent PID”，但最终审查指出这不证明该 PID 属于测试页。已撤销三轮通过结论，禁用此信号路径。系统进程归属查询需要管理员权限，当前不可用；不会仅凭 PID 差集暂停进程。该反例已加入测试，先在旧选择器上 RED，再以拒绝缺少归属证明的选择器 GREEN（2/2）。
- Chrome/Firefox 活跃页面关闭各 3/3：Host 回收约 30.0–30.2 秒。这是远端 QUIC idle timeout 的实测量级，不是即时销毁；不能套用主动 FFI 取消的 1 秒预算。
- Safari 活跃标签页关闭独立三轮通过，Host 回收 30.06–30.08 秒。此测试不发送进程信号，结果不受冻结 PID 归属问题影响。

新增资源证据由两端组成：relay 的 `AccessControl::on_connect/on_disconnect` 按 connection ID 成对记录（认证后的临时 EndpointId）；Host 的作用域 guard 记录处理任务、连接和 bi-stream 所有权退出。`host_task=0` 时，该任务持有的 stream/connection 已销毁。每轮关闭/取消等待 Host 三项计数全部归零；全部浏览器结束后核对 relay 仅剩常驻 Host。关闭 Host 后再核对 relay 为零。

这是实验所有权和实际 relay 连接释放证据，**不是整个 Tokio/QUIC runtime 的 task census，也不是证明任意产品层引用都不会泄漏**。冻结期间是否保留连接有实现差异；恢复时应按断线处理，重建会话并做业务恢复，不能依赖冻结期间持续在线。

Rust 新增共享 owner 对照：endpoint clone 被 pending task 持有时 UDP 必须仍不可重新 bind；abort 并 join 该任务后，仍保留 `watch_addr()` handle 的情况下 UDP 在 1 秒内可重新 bind。内部连续三轮通过。它验证这一 ownership 拓扑，不替代将来产品 registry/watcher 的集成测试。

## 性能与内存

使用 64 KiB stop-and-wait chunk，不预分配整份 128 MiB。浏览器保留逐字节、SHA-256 与 exporter 校验；iPhone loopback 性能探针逐 chunk 比较完整回传内容。没有用这些小样本声明 SLO。

| 平台/拓扑 | 每轮 128 MiB 耗时（默认三轮） | 内存观测 |
|---|---:|---|
| iPhone 13、双 endpoint 在同一进程、loopback、优化构建 | 2.18–2.96 s | 每 chunk 采样 RSS 峰值 40.2–42.0 MiB；进程 CPU 2.25–2.83 s/轮 |
| Chrome、本机 TLS relay，带 RSS 采样 | 15.8–19.7 s | Wasm 3.44 MiB；独立实例 RSS 合计基线 0.987 GiB、峰值 1.054 GiB、末轮结束 0.805 GiB |
| Firefox、本机 TLS relay，延长至九轮 | 19.5–38.4 s | Wasm 11.25 → 13.56 MiB；RSS 合计基线 1.244 GiB、峰值 1.829 GiB、末轮结束 1.792 GiB |
| Safari、本机 TLS relay | 32.6–37.1 s | Wasm 2.625/2.75/2.75 MiB；WebContent RSS 因 PID 归属未证明而撤销 |

浏览器 Wasm memory 不包含 JS heap、WebSocket、浏览器网络进程与渲染器 RSS。Chrome 从该 CDP 实例获取 PID，Firefox 按独立 profile 及子进程获取 PID，RSS 合计包含浏览器基线和共享页重复计数，不能作为 iroh 的独占内存或物理 footprint。250 ms 采样不保证捕获瞬时峰值，且采样有开销。三浏览器用不同身份并行，耗时不适合跨浏览器排名；页面加载各一个本机样本约 104–188 ms，不是网络冷启动基准。

**Firefox 高峰值主要可回收，但不能声明长期内存稳定。** 后续独立三轮 + idle/GC 对照：RSS 合计由传输后 2,032,648,192 bytes，经 idle 30 秒降至 1,466,318,848，再请求 GC 后降至 1,427,030,016；本轮初始基线 1,335,476,224，剩余增量约 87.3 MiB。Wasm 13 MiB 不收缩。观测说明大部分增长可回收，不能直接判定泄漏，也不能用强制 GC 当生产解决方案；峰值、残余增长与更长期行为仍需容量预算/heap profiling。Safari 未取得可信进程 RSS。

iPhone 计时包含两端 FFI、QUIC、payload 校验，不包含公网 RTT；两端 CPU 都计入同一进程。末尾追加诊断 watchdog（60 秒超时关闭连接，并 join echo/watchdog）后重新构建和真机运行；JSON 保留最终三轮，早期数值不混入。

**功耗仍 BLOCKED。** `xctrace` 的 Power Profiler 将物理 iPhone 列为 Offline，录制报找不到 PeerProbe。用户重新插拔并复查后仍如此；同时 CoreDevice 可列出运行进程、安装、读取结果，DDI `isUsable=true/contentIsCompatible=true`。没有获得有效 power trace，不能用 CPU 秒数或 USB 供电下的电池百分比代替无线电/整机功耗。没有重置设备或修改系统开发服务。

## 构建包体

Rust `--release --locked --target aarch64-apple-ios`；Swift `-O`、dead stripping；设备 arm64、iOS deployment target 17.5，显式链接 Network/SystemConfiguration。临时 Xcode project 的 configuration 名仍为 Debug，但优化与 Rust 库均由命令覆盖；这是开发签名的优化构建，不是 App Store archive。

同设置 SwiftUI 空壳与完整探针比较：app 107,920 → 15,985,968 bytes，增量 **15,878,048 bytes（15.14 MiB）**。包含全部生成 binding 与实验 UI/探针，不能当成产品最终集成增量。未把 100+ MiB static archive 大小当成安装包大小；没有 IPA/App Store 压缩或 thinning 数值。

Wasm 5,037,358 bytes，gzip 1,510,054 bytes；生成 JS 47,071 bytes，gzip 8,531 bytes。gzip 数值为固定 mtime 的本地压缩，不代表当前测试 HTTP server 已启用压缩。

## 本轮测试时的判定与后续调整

Chrome/Firefox 挂起恢复、三浏览器关闭后的服务端所有权释放、Rust 共享 owner 对照、iPhone CPU/RSS 与优化包体已获得实测数据。**测试当时按全平台统一门槛记为 NO-GO**：Safari 真冻结/进程 RSS 缺少可信 PID 归属；iPhone 功耗采集阻塞。Firefox 已补 idle/GC 对照，大部分 RSS 可回收，但峰值预算与长期稳定性仍是未关闭风险。既有跨网后台恢复重复性/产品所有权边界仍不能自动标为通过。NAT/端口映射继续按用户要求延期，不因其延期推断 iroh 不可用。

## 本轮检查与清理

Rust 实验测试 7 passed、2 个既有已知失败诊断继续显式 ignored；clippy `-D warnings`、fmt、Python 编译、Safari PID 归属回归 2/2 和文档链接检查通过。relay 58 个 open 对应 58 个 drop，关闭 Host 后 active=0；本轮临时 Host/relay/HTTPS、Safari driver 与 iPhone 探针进程已结束。未操作公网机器、路由器或防火墙。

随后讨论已将门槛分层：原生核心可进入实施，Web 与生产上线分别验收，见[当前决策](decision.md)。本页测试数值、Safari 撤销记录及功耗 BLOCKED 均保持不变。
