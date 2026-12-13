# 公网测试进展（2026-11-07）

本记录属于隔离验证，不表示 Tasks 1–3 或 G0 已验收。

| 检查 | 观测 |
|---|---|
| 自部署 TLS relay，TCP 18443 | 公网 TLS 请求通过；Rust 1 MiB echo 和 exporter 比较通过 |
| QAD，UDP 18443 | 服务监听成功；Mac net report 的 udp_v4=true，取得公网 IPv4 映射 |
| iPhone 公网 relay | 用户关闭 Wi-Fi 后，经 USB 重装/运行两次，均完成 1 MiB echo；实际选中 relay，RTT 112/89 ms |
| iPhone 开启 QAD，短传输 | 1 MiB echo 通过，实际仍为 relay；不视为打洞成功 |
| iPhone 开启 QAD，等待 15 秒 | 05:45:31 UTC 完成，起止均 relay；1 MiB 校验通过，最终 RTT 54 ms；未观察到直连 |
| Rust 本地回归 | 直连、禁用 IP transport 后 relay 各 3 次通过 |

蜂窝网络依据用户操作，探针尚未独立记录系统接口类型。USB 用于安装与取日志，不作为 relay 流量路径的证据。初次用户报告的错误没有保存下来，不能仅凭重跑成功确定原始根因。

QAD 成功只证明 UDP 探测及映射发现；不等于两端打洞成功，也不足以判断 NAT 类型（报告 mapping_varies_by_dest_ipv4=None）。仅有单个 QAD 服务，没有完成多目标映射行为测量。

Swift 官方 FFI 未暴露 TLS exporter；探针仅读取 Rust exporter，不能验证 Swift 同值。G0 仍未通过。Windows、三浏览器全矩阵、故障/取消、长期稳定性与其他计划验收项仍需验证。

原始测试日志保存在本地 results/raw（忽略入库）；测试身份为临时密钥，不纳入版本控制。公网 relay 仅允许四个测试 EndpointId；QAD 是独立的 UDP 地址探测服务，不宣称其使用同一 allowlist。

## 公网直连对照

固定公网端点、关闭 relay 后，Mac 与蜂窝网络上的 iPhone 各完成三次 1 MiB QUIC echo，载荷校验通过。iPhone 的 RTT 为 26–30 ms。该结果覆盖可达公网端点的直连；两端均位于 NAT 后的打洞仍待验证。

## 外部实现对照

在同一组网络条件下，另一种传输实现的 50 次探测均经中继完成。仅记录路径选择；本轮未验证 NAT 限制的具体来源。Swift exporter 和网络恢复测试见[专项验证](exporter-recovery.md)。
