# 跨平台连接验证范围

以下结果汇总 2026 年 11 月的测试。它们记录当时的覆盖范围，不能证明当前版本已通过同样的验收。新版本应从全新安装和首次配对开始复测。参见[验证工具](../README.md)和[当前连接协议](../../../docs/protocol/connectivity-v1.md)。

| 客户端 | macOS Host | Linux Host | Windows Host |
|---|---|---|---|
| macOS 桌面 | 本机 IPC、打包安装、重启重连、同机直连与测试 relay | 局域网配对、测试 relay、重启重连、历史图片 | 未覆盖 |
| macOS Rust client | 同机直连与 relay | 跨机直连与私有 TLS relay 各 3 次 | 未覆盖 |
| Linux Rust client | 跨机直连与私有 TLS relay 各 3 次 | 同机 handler 测试 | 未覆盖 |
| macOS 上的 MeerkatKit | 同机 MOBILE 配对与私有 relay 重连 | 局域网 MOBILE 直连 3 次 | 未覆盖 |
| iPhone 真机 | 局域网配对、图片、后台恢复、重启重连及隔离 App 私有 relay | 局域网配对、图片、后台恢复及重启重连 | 未覆盖 |
| Windows 客户端 | 未覆盖 | 未覆盖 | 未覆盖 |

## 验证边界

- iPhone 的图片和恢复行为由真机观察，Host 记录用于核对设备类型和重连。尚未在手机上逐字节核验资源或独立确认实际网络路径。
- macOS 与 Linux 的跨机检查还覆盖撤销、身份不匹配、私有 relay 容量耗尽和不完整 TLS 连接期间的业务隔离。Apple SDK 的私有证书测试覆盖未知 CA 和主机名不匹配。
- 配对和配置提供已知候选地址或指定 relay。系统 DNS 解析已知域名，未验证通过全局目录查找未知 Host 或自动选择替代 relay。
- 公网 IPv6、CGNAT、物理网络切换、iPhone 经私有 relay 到 Linux，以及 Windows 跨机组合仍需独立验证。本表不评价 Windows 本地服务。
- Chrome 和 Firefox 实验客户端曾通过私有 relay 连接 Linux Host，Safari 自动化未完成。浏览器实验不代表发布了 Web 客户端。
