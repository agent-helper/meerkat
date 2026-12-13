# G0 决策：原生核心可进入实施，Web 与生产上线分别验收（2026-11-07）

**原生核心选型 G0：GO，允许进入原生连接层重构；不代表产品集成或生产上线已验收。** 按本次讨论调整门槛：Web 是新增能力，其验证缺口不作为 iOS/Desktop 原生重构的绝对阻塞点。现有证据未发现阻止采用 iroh 自部署 relay 的基础通信问题。原生直连优先、relay 兜底；Web 首期仅 relay。

这一调整改变验收范围，不改变测试结果：Safari 冻结/进程 RSS、iPhone 功耗仍未验证，Firefox 内存风险仍保留；不将 BLOCKED 改写为 PASS。完整证据见 [matrix.md](matrix.md)、[g0-evidence.json](g0-evidence.json)、[显式取消扩展](cancellation-fix.md)和[生命周期与性能补充](lifecycle-performance.md)。

## 已证实的架构可行性

- Rust macOS/Windows/Linux、Swift iPhone 和浏览器 Wasm 可以使用同一 iroh 1.4.1 协议与自部署 relay；Web 首期 relay、原生端直连优先/relay 兜底的方向没有被本次互通测试否定。
- 官方 FFI 1.2.0 的固定 commit 在 core 1.4.1 上可源码构建。实验补丁已验证 exporter 与显式禁用自动映射；不能把该补丁说成官方发行版自带能力。
- Rust pending dial 取消后，完全释放唯一 endpoint 所有权可以快速释放 UDP socket。**这不等于中断 graceful close，也不等于 Swift 能取消借用 endpoint 的 pending FFI future。**
- 私有 relay 允许在认证后的 EndpointId 上做准入，并访问 HTTP Origin；无需向浏览器 WebSocket 添加自定义 Authorization header。当前实验为静态 allowlist，非生产准入服务或活动连接撤销实现。

## 显式取消扩展的最新结论

当前实验新增 `CancellationHandle`，Swift cancellation handler 显式通知 Rust；connect/read/write 各在 macOS 与 iPhone 通过 3 次，取消和 socket 释放均在原 1 s 预算内。见[本轮记录](cancellation-fix.md)。这解决了**该适配方式和单 owner 拓扑下**的 API 缺口，不能直接把当前产品生命周期标记完成。

旧的 `Task.cancel()` 不传播、graceful close 约 3 s，以及中断 close 后无法及时释放的历史失败仍有效。采用的取消路径是先让操作结束，再释放所有 owner；没有修改上游 close，也没有一般性的 force-close API。

## 分离后的验收门槛与剩余风险

1. iPhone 本机 loopback 的真实 scenePhase 三轮取消/释放/重连已通过；跨网后台重连、产品游标恢复和更复杂所有权仍未验收。
2. 浏览器冻结/关闭已补充 Host stream/连接/任务与 relay 断开回调证据，见[生命周期与性能补充](lifecycle-performance.md)。Chrome 页面冻结与 Firefox OS 挂起各三轮通过；Safari 冻结结果因 PID 归属判据不足已撤销，仍 BLOCKED。三浏览器活跃页面关闭后 Host 资源各三轮归零。
3. iPhone CPU/RSS、优化包体与 Rust 共享 endpoint/watcher 对照已实测；功耗因 Instruments Offline 仍 BLOCKED。已测 Chrome/Firefox 进程 RSS；Firefox 九轮增长已补 idle/GC 对照，大部分可回收但容量预算/长期稳定性尚未关闭；Safari 进程 RSS 尚无可信归属。产品层复杂 ownership 回归仍待验证。

### 对实施与交付的影响

- **原生核心实施：可进入。** Rust/Swift 私有 relay、身份绑定、显式取消及故障恢复已有可行性证据；FFI 补丁需固定版本、源码构建并维护回归。产品层 ownership、背压与恢复语义在实施中验收，不宣称原型已替代集成测试。
- **Web 交付：单独验收。** Safari 冻结/可信进程 RSS、浏览器容量预算和长期稳定性是 Web 的剩余事项，不阻塞原生核心开始重构；不宣称 Safari 已完整支持。
- **原生性能风险：继续跟踪。** iPhone CPU/RSS 与优化包体已测，功耗采集工具不可用并非已发现功能故障；后续取得有效功耗观测，不以 CPU 秒数替代。
- **生产上线：尚未放行。** 动态准入与撤销、连接限额、背压、监控、容量与真实产品网络切换/后台恢复等仍须实现和验证。当前静态 allowlist 探针不能当生产准入服务。
- **NAT/端口映射：独立延期。** 不阻塞 relay 路线与原生核心实施，未经验证的路径不记 PASS；Windows LAN 防火墙对照不能解释家庭与蜂窝打洞问题。

此前整体 NO-GO 被上述分层决定取代。当前只更新决策和计划，产品实现尚未开始；进入实施不等于跳过后续交付或迁移门槛。

## 维护与替代方案

当前实验扩展包含 exporter、自动映射开关和显式取消接口，补丁 hash 在 [versions.json](../../../../tools/connectivity-validation/versions.json)。取消能力已经扩大需要维护的 FFI 接口面；应固定 core/relay/FFI、源码构建同套 static library 与 Swift binding，并保留 macOS/iPhone 回归。官方 XCFramework 校验和只是原始基线，不适用于扩展后产物。

若最小 FFI 扩展仍无法可靠取消，再做 WebRTC 对照：同样验证 iOS/Rust/Desktop 的数据通道、私有 TURN、身份绑定、取消和浏览器生命周期。它是备用评估路线，不是本次已验证的替代品，也不因浏览器 API 更常见就默认通过 G0。

当前产品的 IPC/WSS/relay 实现保持原状，未开始业务协议、配对或生产部署迁移。
