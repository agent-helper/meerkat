# Swift exporter、网络切换与故障兜底

日期：2026-11-07（Asia/Shanghai）。Rust core/relay 1.4.1，官方 FFI 基线 1.2.0 + 本实验 [FFI 补丁](../../../../tools/apple-iroh/patches/iroh-ffi.patch)。产品代码未接入，G0 仍未整体通过。

## Exporter

原版 Swift binding 对 `exportKeyingMaterial` 编译失败，确认接口缺失。最小扩展调用 established connection 的原生 exporter，限制输出长度，重新生成 UniFFI 和静态库。

macOS Swift ↔ Rust：loopback direct、私有 HTTP relay 各 3/3。iPhone ↔ Mac 经自部署公网 TLS relay：1 MiB 校验通过。每次比较双方同连接、同 label/context 的 32 字节导出值，同时验证不同 context 输出不同。没有输出 exporter 或私钥到日志。

这解决的是 FFI API 可用性与互通；P-256 业务身份签名、绑定重放防护和设备撤销尚未验证。官方 XCFramework 本身仍无此 API，采用方案需要维护最小上游扩展，不能把实验结果标作原版支持。

## 受控故障

Linux 独立 network namespace，真实 nft 丢弃 UDP；仅 namespace loopback，非 WAN/NAT。每次同一 client、同一 QUIC connection / stream 传输 4 MiB，逐字节校验、SHA-256 与 exporter 比较。三种场景各连续 3 次通过。结果由 `fault_oracle.py` 分阶段验收，不只看最终 echo PASS。

| 场景 | 首轮观察 |
|---|---|
| 初始 UDP 不可用，4 秒恢复 | 首先 relay，恢复后约 0.5 秒切 direct；完整校验通过 |
| 已 direct，阻断 UDP 20 秒 | 约 15 秒后开始 relay 数据进展；完整校验通过。恢复 UDP 后本轮结束仍 relay，不宣称立即升级 |
| relay 停止 4 秒再启动 | 同一 QUIC 连接恢复，完整校验通过 |

早期 4 秒短丢包只观察到停顿后 direct 恢复，不能证明 relay 兜底；该历史记录在新 oracle 下明确 FAIL。独立审查确认 false-PASS 风险已修复。恢复时延属于本机隔离网络观测，不是产品 SLO。

## 真机切换

持续测试发送 16 MiB，64 KiB 分块，每块间隔 1 秒；全程不重新调用 connect。用户操作蜂窝 → 家中 Wi-Fi → 蜂窝，并短暂回主屏幕约 15 秒后返回。

已记录实际 connection path 从公网 relay 切到家庭 LAN 直连，再回 relay；NWPathMonitor 同时记录系统默认网络由 cellular 到 wifi 再到 cellular。默认网络信息不是独立的 socket 接口证明，结论基于两类记录和用户操作共同判断。14:17:32 完成 16 MiB，SHA-256 为 `287507f403176f1f5b22b9a4d9cb49f7d7f88ac19e406b5ae87ce109564846bd`，独立重算一致，exporter MATCH、context separation PASS。这是一轮组合真机验证，不宣称达到三轮重复性门槛。

此测试不代表后台长期保活，不代表公网 NAT 打洞通过。旧探针版本没有记录 scenePhase，后台时长来自用户操作，不能推断系统是否实际挂起进程。
