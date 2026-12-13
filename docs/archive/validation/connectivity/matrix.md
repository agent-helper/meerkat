# G0 验证矩阵（2026-11-07）

范围仅为 Tasks 1–3 的隔离探针。数值证据见 [g0-evidence.json](g0-evidence.json)，最终判断见 [decision.md](decision.md)。此前的网络、故障和切网记录见 [network-check.md](network-check.md)、[exporter-recovery.md](exporter-recovery.md)。重复次数不是统计成功率。

后续更新：[显式取消扩展](cancellation-fix.md)已通过 macOS/iPhone 测试。下表保留初轮默认 API 的失败证据，不用新扩展覆盖历史结果。

## 本轮已获得的证据

| 项目 | 结果 | 边界 |
|---|---|---|
| Windows 10 19045、x86_64 MSVC 原生构建 | PASS | Rust 1.99.0；不是交叉编译替代实机 |
| Windows → Mac LAN | 3/3 PASS，1 MiB，350–359 ms | 显式 LAN IPv4，无 relay 候选 |
| Mac → Windows LAN | 放行前 3/3 超时；临时规则后 3/3 PASS，245–252 ms | 用户授权仅允许 Mac IP → 临时 exe 的 UDP；规则随后删除并检查不存在 |
| Windows → Mac 公网私有 relay | 3/3 PASS，2.437–2.545 s | 两端禁用 IP transport；使用公网测试 relay |
| Mac → Windows 公网私有 relay | 3/3 PASS，6.070–7.079 s | 每次逐字节、SHA-256、exporter 和 selected relay 检查 |
| Linux → Mac LAN | 3/3 PASS，271–302 ms | 先前 Mac → Linux 超时，未证明具体入站策略，不计反向通过 |
| Rust macOS / Windows / Linux 生命周期与准入 | 各 6 个测试 PASS | 错身份、端口冲突、read/write 取消、allowlist 缺失/未知拒绝、drop-only socket 释放；另有 2 个预期失败测试，不能把 ignored 算通过 |
| Rust 取消 pending dial 后直接 drop endpoint | Mac 11 ms / Windows 15 ms / Linux 11 ms | 实际重新 bind 同一 UDP 地址；只证明该单 owner 场景，不证明任意连接/clone/task 均清理 |
| Swift macOS 显式禁用自动映射后 | direct 3/3、relay 3/3 PASS | 同一源码构建 FFI/static library；官方二进制没有新接口 |
| iPhone 13 新 FFI 与 CryptoKit | relay 1 MiB 3/3 PASS；P-256 fixture 3/3 PASS | 实际 exporter 相等、context 不同值；P-256 为公开静态 API fixture，非完整业务认证 |
| Safari 27.2 / Chrome 156.0.8078.80 / Firefox 157.0 | 每种浏览器 1 MiB 3/3、128 MiB 3/3 PASS | Safari 为真实 Safari WebDriver；另两种为独立 headless 上下文 |
| 浏览器 128 MiB 耗时 | Chrome 328–348 s；Firefox 321–357 s；Safari 342–417 s | 64 KiB stop-and-wait echo；先前 180 s 预算超时，后用 600 s 完成；不是优化后的吞吐基准 |
| P-256 / SHA-256 互操作 | Rust 生成，macOS/iPhone CryptoKit、三浏览器 WebCrypto 验证；变更 exporter fixture 被拒 | 固定公开测试 key、P1363 signature；不宣称配对/重放防护已实现 |
| 30 分钟持续传输 | 1 次 PASS，1821.7 s、117,964,800 bytes | 本机 loopback relay，1800 个连续 64 KiB 块；不是公网 30 分钟稳定性或功耗结论 |
| 浏览器未准入 EndpointId | 三浏览器各 3 次拒绝；随后允许身份成功 | 逐轮匹配日志起点之后、该 EndpointId 的服务端拒绝决策；无需自定义 WebSocket Authorization header |
| WebSocket Origin | 无策略时非目标 Origin 可连；加入精确策略后三浏览器各 3 次拒绝，目标 Origin 可连 | `https://localhost:18766` 允许，`https://127.0.0.1:18766` 拒绝；native 无 Origin 仍需身份 allowlist；Origin 不代替认证 |
| WebSocket 握手被拒 | Chrome 3/3 有界失败 | 实际 CDP 错误包含 HTTP 404；本地 HTTPS 对照，不用客户端超时推断拒绝 |
| 浏览器传输中主动取消 | Chrome/Firefox 各一次、Safari 三次：实际回显 64 KiB 后取消，约 34–39 ms 返回；断言 1 s 预算并拒绝 deadline 错误 | 只证明操作终止与 JS registry 回零，完整资源 census 仍未验收 |
| 配置入口 / CSP / URL | 跨 Origin 配置请求及错误 Host 返回 403；严格 CSP 下 Wasm 可加载 | 本地页面自签名证书只在隔离自动化上下文忽略；公网 relay 使用有效 TLS，不代表生产页面信任链已测 |
| 双标签页 | Chrome/Firefox 各一次、Safari 三次双身份并行传输 PASS | 观察两页 active 区间重叠；一标签一临时身份，未实现永久 Web 身份 |
| 页面关闭后重连 | 三浏览器各 3 次 PASS | 证明页面关闭和新页面可用，不等于已证明服务端 task/socket 全释放 |
| Chrome 冻结 15 s → 恢复 → 取消 → 重连 | 1 次 PASS | CDP lifecycle freeze；JS active registry 回零。未证明所有 Rust task 或资源计数归零 |

所有 1 MiB 的 SHA-256 为 `631b84027d6b9e52b539c4e8373622d23032dfadc64d60af87339c9037e4f769`；128 MiB 为 `018d3c1e36e90f96662e9f84e5375d72fb9612bf320e0fea9d7dda2549bc1730`。

Chrome/Firefox 请求事件中只观察到本地 HTTPS 静态文件、配置/fixture 和显式私有 WSS relay；没有观察到第三方页面请求。CSP 限定这两类来源。没有做整台机器的 DNS/包级审计，因此不把页面事件升级成系统级“零第三方流量”证明。日志中扫描四个临时私钥的 hex/base64 编码未发现匹配。

## 失败和未验收项

| 项目 | 状态 | 已知原因 / 下一步 |
|---|---|---|
| Swift `Task.cancel()` 取消 pending Rust dial | **FAIL** | macOS 与 iPhone 均 3/3 未在 1 s 内结束。生成的 UniFFI async wrapper 没有把 Swift cancellation 转给 Rust future；显式 close 约 3 s 才结束 |
| `timeout(250 ms, endpoint.close())` 后 drop | **FAIL** | macOS/Windows 显式测试都在 1 s 后仍无法重新 bind UDP；上游 graceful close 已进入 closing 状态，不能当作强制中止 API |
| 默认 graceful close 的 1 s 预算 | **FAIL** | macOS 3000 ms、Windows 3006 ms；上游源码明确描述约 3 s drain，不是偶然网络卡顿 |
| Swift pending read/write 的独立取消、资源全量清理 | **BLOCKED** | 当前 Task.cancel 基础能力未通过；已有 Rust read/write 测试不能替代 Swift 真机 |
| iPhone 后台关闭、前台重连与全部任务释放 | **BLOCKED** | 先前只有一次短后台与同连接传输试验，不能替代设计要求的后台主动关闭生命周期 |
| Safari / Firefox 真正冻结、冻结后资源证明 | **BLOCKED** | 当前自动化接口未提供真实冻结控制；没有把后台标签页当作冻结 |
| 浏览器所有关闭路径的 task/socket census | **BLOCKED** | JS registry 和新页面成功不足以证明无泄漏，需 relay/endpoint 服务端活跃资源观测 |
| iPhone 电量/CPU、release 包体增量与大附件内存峰值 | **未验收** | 当前为 debug 静态链接实验；功能通过不替代性能与打包证据 |
| NAT 双端打洞、映射续租/清理、重拨、公网 IPv6 | **用户延期** | 后续独立验证计划已列出；本轮不修改路由器/PPPoE，Tailscale 不作为原生打洞证据 |

Windows 防火墙对照解决的是该 Windows 主机的 LAN 入站问题，不能据此归因家庭 ↔ 蜂窝 NAT 打洞失败。

## 清理与检查

Windows 临时 UDP 规则和测试 key 已确认不存在；临时 probe 进程已结束。本地测试服务、手机测试进程和临时公网 relay 已停止。

实验 Rust 默认测试在 macOS/Windows/Linux 各 6 PASS、2 ignored；其中 2 个已知取消失败在 macOS/Windows 显式运行并失败，报告如上。最终 macOS/Windows Rust clippy 与 Wasm clippy 通过，Swift/macOS 与 iPhone 构建通过，Python 编译检查、实验 fmt 和仓库文档链接检查通过。没有执行产品 workspace 全量回归，因为本次没有修改产品代码。
