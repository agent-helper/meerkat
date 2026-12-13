# Windows 局域网发现

日期：2026-10-21。本机 Windows 原生 DNS-SD 验证，无需安装 Apple Bonjour。

## 实现

- 使用 Windows 10 的 `DnsServiceRegister` / `DnsServiceDeRegister`，广播 `_meerkat._tcp.local`，TXT 保持 `v=1` 与原有证书指纹 `fp`。
- 以证书指纹前 16 个字符命名实例，系统 DNS hostname 作为 `.local` 主机名。端口由现有远程监听器提供；网卡索引为 0，由系统选择全部接口及当前地址。
- 专用后台线程保留请求、实例及 callback context，等待异步注册结果后才报告发现可用。注册失败保留原有扫码连接能力。
- Advertisement 释放时请求注销；外层注册及关闭等待限制为 5 秒。若系统回调延迟，后台线程继续保留原生请求内存；迟到的成功注册也会注销，避免超时导致悬空指针或遗留广播。
- macOS 保留现有 Bonjour 实现。未新增 UI 定时重绘。

## 本机验证

```text
cargo test --lib windows_registers_and_deregisters -- --ignored --nocapture
cargo test --lib windows_answers_mdns_queries -- --ignored --nocapture
```

两项均通过。第一项检查实际注册与注销完成状态；第二项加入 IPv4 mDNS 组、发送实际 TXT 查询并收到包含注册指纹的 DNS 响应。测试使用固定测试指纹，无用户配置或配对凭据。

回归检查通过：`cargo fmt --check`、`cargo test`、`cargo clippy --all-targets -- -D warnings`。全量测试在正常用户权限下执行；受限环境下两项已有命名管道测试会返回拒绝访问。日志在 Git 忽略的 `target/windows-discovery-tests.log`。

临时 UDP 端口的 legacy unicast 查询未收到本机系统 responder 响应，因此网络测试使用标准 UDP 5353 multicast 查询；未将前者作为可用能力。

仍待跨设备验证：手机浏览和解析、电脑 DHCP 地址切换后的重新发现、不同防火墙策略及多网卡环境。当前本机收包验证不代表这些场景已覆盖。

API 生命周期依据：[注册](https://learn.microsoft.com/en-us/windows/win32/api/windns/nf-windns-dnsserviceregister)、[注销](https://learn.microsoft.com/en-us/windows/win32/api/windns/nf-windns-dnsservicederegister)、[回调实例所有权](https://learn.microsoft.com/en-us/windows/win32/api/windns/nc-windns-dns_service_register_complete)。
