# 私有 CA 在局域网开发机的部署验收

2026-12-01 在 Rocky Linux 9.7（SELinux Enforcing）上将 `<relay-ip>:8443` 从用户级开发 relay 切换到系统服务。操作端为同网段的 macOS 开发机。本次使用静态 EndpointId 准入。

| 验收项 | 实测结果 |
|---|---|
| 开机启动与权限 | `meerkat-private-relay.service` 与 `meerkat-private-relay-renew.timer` 已启用且活动。三个 unit 通过 `systemd-analyze verify`。服务以 `meerkat-relay` 身份读取服务器密钥，读取管理员 CA 私钥失败。 |
| 可信导入 | Host CLI 将安装实例导出的 JSON 导入隔离配置目录。macOS 原生二维码识别器解码的内容与 JSON 一致。 |
| 跨机 TLS 与数据转发 | Python 的严格 X.509 验证通过。两个临时 EndpointId 加入准入文件后，Rust 客户端与 Host endpoint 建立 QUIC 连接，实际选中 Relay 路径，双向应用数据一致。 |
| 原地升级 | 再次运行安装器后，原有 CA、监听地址和准入表都保留。安装 binary 与最终 Linux 构建的 SHA-256 均为 `f7eeb6a1f96c0f2e8721e3f71becea7785768270c2d40282ec08d2848e1be226`。 |
| 续签 | 强制换发叶证书后启动 timer 对应的 oneshot 服务，确认 relay PID 与线上叶证书摘要均变化。原信任文件仍有效，重新建立 Relay 连接并再次双向传输成功。再次运行 oneshot 时，PID 与已加载证书保持一致。 |
| 错误信任与清理 | 默认信任与另一部署的 CA 都拒绝了正式端口的 TLS 连接。将另一部署的 CA 导入隔离的 Rust 客户端后，即使临时 EndpointId 已获准，该客户端仍无法建立连接。测试后准入文件恢复为 `endpoint_ids = []`。监听地址保持在 `<relay-ip>:8443`，已移除临时测试端口的放行规则。 |

安装目录为 `/usr/local/libexec/meerkat-private-relay` 和 `/etc/meerkat-private-relay`。签发实例的 CA SHA-256 为 `2ef65cf0fb7638a0eb35fe69da34e54271d8e5fe5a862abe878e92ff25854102`。客户端接入和重新导出二维码见[部署说明](../../../connectivity-server/deploy/README.md)。

## 回退到原开发实例

旧用户服务的 unit、binary、TLS 身份与准入配置仍保存在测试账号 `<user>` 的用户目录。需要回退时，在验证机上以 `<user>` 登录后执行：

```sh
sudo systemctl disable --now meerkat-private-relay-renew.timer
sudo systemctl stop meerkat-private-relay-renew.service
sudo systemctl disable --now meerkat-private-relay.service
systemctl --user enable --now meerkat-connectivity-dev.service
systemctl --user is-active meerkat-connectivity-dev.service
```

旧实例使用原先的自签服务器证书，连接它的客户端需要原先的信任配置。重新切回系统服务时先以 `<user>` 执行 `systemctl --user disable --now meerkat-connectivity-dev.service`，再执行 `sudo systemctl enable --now meerkat-private-relay.service meerkat-private-relay-renew.timer`。实际验收包含服务重启，未重启整机。
