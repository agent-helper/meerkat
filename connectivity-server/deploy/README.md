# Meerkat 连接服务

[meerkat-connectivity-server](../) 锁定 `iroh-relay =1.7.0`，使用上游 TLS、WebSocket、EndpointId 持钥证明和密文转发协议。EndpointId allowlist 只允许使用基础设施，Host 邀请、P-256 业务身份认证和角色授权仍须分别完成。

## 从源码构建

已有 Linux 可执行文件时，可直接按 [Linux systemd 安装](#linux-systemd-安装)部署。需要自行准备产物时，在与目标架构匹配的 Linux 构建机上，从仓库根目录执行以下命令。

```sh
cargo build --locked -p meerkat-connectivity-server --profile relay
```

将 `target/relay/meerkat-connectivity-server` 和 `connectivity-server/deploy/` 复制到目标机器的同一目录。下面的命令从这个目录执行。

## 使用已有 TLS 证书

```sh
./meerkat-connectivity-server --config /path/to/private-relay/config.toml
```

将 [config.example.toml](config.example.toml) 复制到部署目录，配置自己的域名和完整 TLS 证书链、私钥。示例域名不是可用服务。路径相对于配置文件解析。部署者自行管理证书续期、服务用户、端口和进程监管；普通用户监听非特权端口或使用明确配置的入口。更换 TLS 证书或静态配置后须重启进程。SIGTERM / Ctrl-C 会关闭 listener 与活动连接。

同目录创建 `admission.toml`，初始可以拒绝所有 EndpointId：

```toml
endpoint_ids = []
```

部署者经可信渠道取得 Host 和 client 的 EndpointId，将二者都加入数组，随后客户端才可经 relay 使用 Host 邀请配对。这里不保存任何私钥或共享 token。准入文件应仅由部署者可写、relay 用户可读，放在本地普通文件系统。更新时写入同目录临时文件并原子 rename，避免半写入造成临时拒绝。

## 使用内置私有 CA

只有 IP 地址的局域网可以直接指定 HTTPS origin。本次原生 WSS 验证使用 IPv4。IPv6 网络建议使用有 AAAA 记录的 DNS 名称，当前上游 WSS 客户端对带方括号的 IPv6 字面量存在限制。先在管理员控制的目录下创建实例。首次运行时目标目录必须尚未存在，父目录必须已存在。

```sh
relay=./meerkat-connectivity-server
"$relay" init --origin https://192.168.1.20:8443 --dir ./private-relay
"$relay" --config ./private-relay/config.toml
```

`init` 生成 10 年期私有 CA、90 天期 TLS 服务器证书、`config.toml` 和初始拒绝所有设备的 `admission.toml`。默认为对应端口的通配地址监听，证书 SAN 只包含指定的主机名或 IP。使用前将 Host 和客户端 EndpointId 都加入准入文件。相同 origin 可重复运行初始化并导出原有身份；更换 origin 或发现身份文件不完整会报错。已编辑的配置与准入列表会保留。

管理员目录 `admin/`（Unix 模式 `0700`）含 CA 私钥 `ca-key.pem`（`0600`）、公开证书 `ca.der`、origin 与签发锁。保护并备份该目录。TLS 服务进程只需读取顶层 `server-key.pem`、`server-cert.pem`、配置和准入文件。将公开信任包通过可信渠道交给设备管理员或让设备直接扫码。

```sh
"$relay" export-trust --dir ./private-relay > relay-trust.json
"$relay" export-trust --dir ./private-relay --qr
"$relay" renew --dir ./private-relay
```

JSON 与二维码包含同一份 version 1 数据：规范化的 HTTPS origin 和标准 Base64 编码的 CA DER。origin 包含非默认端口。导入只授权这个 origin；服务端地址与准入仍需按实际部署配置。`renew` 在剩余有效期不超过 30 天时，以原有 CA、服务器密钥签发新证书，原子替换叶证书，输出 `renewed`；证书尚新时输出 `current`。用 `--force` 可以提前换证。自行管理进程时须在换证后重启。CA 接近到期时须显式建立新身份并分发新信任包。

### 在 Host 和客户端导入

在可信终端执行 `openssl x509 -inform DER -in ./private-relay/admin/ca.der -noout -fingerprint -sha256` 可以核对 CA 指纹。

- **Host CLI**　运行 `meerkat-host relay-trust import /path/to/relay-trust.json`。隔离实例追加 `--config-dir /path/to/instance`。重启正在提供远程连接的 Host，使监听器采用新信任。替换同一 origin 的 CA 时，核对新证书后显式传入 `--replace`。
- **桌面端**　在「设置 → 主机 → 新增主机」选择「导入中继 CA…」，核对地址与 SHA-256 指纹并确认。替换现有 CA 后重连远程主机。桌面与同一配置目录的本机 Host 共用这一份信任；单独运行的远程 Host 需在自己的实例中导入。
- **iOS**　在配对页或连接设置进入「中继证书」，选择「扫描信任二维码」或「导入信任文件」，核对地址与指纹后确认。在此页也可以移除或替换已信任的 CA。

信任按完整 HTTPS origin 匹配，包含端口，保存在 Meerkat 实例内。初始化设备仍须按静态准入或托管接入流程取得权限。使用私有 CA 的原生 WSS 和 HTTPS 延迟探测直接连接 relay。可选 UDP QAD 仍采用上游默认证书验证，使用本地 CA 的部署请省略 QAD 端口。

### 为托管控制端口单独导出

同一主机可以用 `https://192.168.1.20:8443` 承载 WSS，并在 `config.toml` 的另一个 HTTPS 端口提供托管控制。以下示例中的凭据、状态目录与权限按下文「托管接入」准备。

```toml
[managed]
bind_addr = "0.0.0.0:9443"
public_origin = "https://192.168.1.20:9443"
deployment_id = "private-lan"
secret_file = "/var/lib/meerkat-private-relay/managed-access.key"
state_file = "/var/lib/meerkat-private-relay/managed-state.json"
```

```sh
"$relay" export-trust --dir ./private-relay --managed > control-trust.json
"$relay" export-trust --dir ./private-relay --managed --qr
```

在需要托管控制的设备上分别导入 relay 与 control 两个信任包。命令读取配置中的 `public_origin`，用实例 CA 验证当前配置的证书链、有效期与 DNS/IP SAN；输出只授权该控制端口。若控制入口由外部代理提供其他证书，须按实际入口管理其信任。

### Linux systemd 安装

将构建好的 **Linux** binary 与此 `deploy/` 目录复制到目标主机。以下安装命令需要 root、systemd、util-linux 与 shadow-utils（或发行版对应工具）。

```sh
sudo ./deploy/install-linux.sh ./meerkat-connectivity-server https://192.168.1.20:8443
systemctl status meerkat-private-relay.service
systemctl list-timers meerkat-private-relay-renew.timer
sudo /usr/local/libexec/meerkat-private-relay/meerkat-connectivity-server export-trust \
  --dir /etc/meerkat-private-relay --qr
```

安装器保留 `/etc/meerkat-private-relay` 中原有的同实例身份与配置，安装或升级专用 binary 并启动服务。第一次安装遇到同名目录、用户、组或既有 unit 时会停止。服务以独立的系统用户 `meerkat-relay` 运行，只能读取服务器私钥（`root:meerkat-relay 0640`）；systemd 也对该服务隐藏整个管理员目录。启用了 SELinux 工具的系统会按标准路径恢复文件标签。需要开放的 TCP 端口与防火墙范围由部署者决定。安装器的配置用于静态准入。如需启用托管接入，应为服务另设可写的状态目录（例如使用 systemd 的 `StateDirectory=`），并在 `[managed]` 中引用该目录。

root 的持久化 timer 每日检查证书，机器关机错过的任务将在下次开机补跑。证书发生变化时只重启活动的服务，并记录成功激活的证书摘要，操作失败会在以后再次检查。服务被手动停止时维持停止状态。可用以下命令提前演练续期与激活。

```sh
sudo /usr/local/libexec/meerkat-private-relay/meerkat-connectivity-server renew \
  --dir /etc/meerkat-private-relay --force
sudo systemctl start meerkat-private-relay-renew.service
journalctl -u meerkat-private-relay-renew.service -n 20
```

## 托管接入（可选）

部署方可启用示例配置中的 `[managed]`。在仅服务用户可访问的凭据文件里写入独立的随机密钥，例如用 `umask 077` 和 `uuidgen > managed-access.key` 生成 UUID v4。给同一部署的 Host 配置相同密钥、公开的 `deployment_id` 和 `public_origin`。`public_origin` 是客户端可访问的 HTTPS origin，不带尾部斜杠或路径，默认 443 端口不写入 origin。两种准入可同时使用，纯托管部署仍保留 `endpoint_ids = []` 文件。只有持有注册、已配对设备授权、临时兑换资格或静态 allowlist 授权的 EndpointId 才能建立 WSS 连接。

控制服务使用独立的 TLS 监听地址 `bind_addr` 并复用主配置的证书链和私钥。直连部署的证书须覆盖 WSS 域名与控制入口域名；经代理部署可监听 loopback，由入口提供受信任的公开 TLS 并把 `POST /v1/managed/*` 转发到控制 listener。保留 Authorization header，关闭请求体、认证头和完整请求的日志记录。控制端点无需公开其他路径。不同 WSS 域名可经同一进程的 WSS listener 共享授权和转发状态。首版每份状态只能由单个服务进程持有，不能把文件作为跨进程数据库。变更 WSS 地址时让新入口指向同一 relay 进程，保留稳定控制 origin 供已配对客户端查询。

`state_file` 的父目录须事先存在，并且仅向服务用户和受信任的管理员开放。Unix 上密钥和状态文件须为仅所有者可访问的普通文件，例如权限 `0600`。服务首次启动时创建状态文件，后续原子写入注册、授权版本与撤销记录、短期兑换状态和签名路由。只在服务停止时维护或恢复该文件，保护备份中的有效兑换票。状态文件绑定部署 ID 与控制 origin。文件不可读、遭外部修改或提交失败时，运行中的托管准入和查询关闭，修复后重启服务。静态准入继续按自己的文件刷新。服务同时锁定 `state_file` 旁的 `.lock` 文件，运行中不要删除它。

- **暂停一台 Host**。将它的 EndpointId 加入 `disabled_host_endpoint_ids` 后重启服务。该 Host 的注册、派生授权和路由查询随即停用。移除该设置后仍未到期的授权可再次生效。经其他 Host 授权或静态 allowlist 获准的 EndpointId 仍可使用 relay。
- **轮换密钥**。更换密钥文件并重启，再更新各 Host 的凭据。现有租期持续到期。后续 Host 控制请求须使用新密钥。
- **清理全部托管授权**。停止服务，将旧状态文件移出配置路径，再使用新密钥启动。服务创建空状态，Host 重新注册并同步仍有效的配对记录。静态 allowlist 独立保留；泄露处置时同时检查其中的 EndpointId。

**回收历史容量**。256 个 Host 和 4096 条设备记录的上限包含过期记录。永久退役一台 Host 时，先停止该 Host 和 relay，把它的旧 EndpointId 加入 `disabled_host_endpoint_ids`。备份状态文件后，从 JSON 的 `hosts` 对象中删除对应的十六进制 EndpointId 键，保留部署 ID、origin、版本和其他 Host 的完整记录。以原所有者和受限权限原子替换文件，再启动 relay。保留旧 EndpointId 的停用配置以阻止延迟确认；如果需要移除该停用项，先轮换部署密钥，确保退役的 Host 没有收到新密钥。对仍在使用的 Host 保留设备版本与撤销记录；需要回收它们时，通过永久退役旧 EndpointId、启用新身份并重新配对来更换授权域。

控制入口的上限为 64 条并发连接，每条从 TLS 握手起共 5 秒，只处理一个请求，请求体最多 16 KiB。挑战有效期 30 秒，每秒最多签发 128 个，同时最多保存 4096 个。服务最多保存 256 个 Host、4096 条设备授权或版本记录、4096 张有效期内的兑换票（每台 Host 最多 64 张）和 8 MiB 状态。设备和 Host 租期为 24 小时，邀请兑换和临时准入最多五分钟，签名路由有效期最多两分钟。保持各端系统时间同步。保留过期设备的版本记录和撤销记录，用于拒绝延迟的旧授权。静态与托管连接共用 WSS 连接和流量限额。

## 入口与代理

- HTTPS/WebSocket relay 入口必须有客户端信任的证书，原生与浏览器都使用显式配置的私有 relay URL。程序不连接公共 relay、发现或遥测服务。
- `quic_bind_addr` 可选，启用上游 QUIC Address Discovery（QAD）并复用该 TLS 配置。启用后，在每台使用该 relay 的 Host 远程设置里，把公网 UDP 端口填在对应的 relay URL 后，中间用空格分隔，例如 `https://relay.example/ 7842`。端口可以与 HTTPS 相同，但 UDP 入口需独立监听或保留源地址转发。控制端在认证后继承设置。省略端口会跳过探测，已有直连候选和 WSS 照常使用。QAD 只观测地址，目前不接入 EndpointId relay allowlist。UDP 入口的外围容量保护须独立配置。
- 上游要求的 HTTP captive portal listener 固定为 loopback 随机端口，不对公网暴露。业务 relay 必须经过 TLS listener。
- 反向代理必须允许 `/relay` WebSocket Upgrade、长连接和相应超时。TLS 透传保留原生 TLS exporter 认证；TLS 终止代理须删除 `x-iroh-relay-client-auth-v1`，让上游走签名 challenge 握手。测试已验证该 challenge 路径和 Origin 转发；生产代理/防火墙兼容性留到网络验收。
- 代理须保留单独的 Origin header，不合并重复字段、不改写成允许的 Origin。原生无 Origin 可用；浏览器必须提供一个与 `browser_origins` 字节相同的 HTTPS Origin。空列表拒绝带 Origin 的请求，`null`、通配符、不同大小写/端口和重复 Origin 均不匹配。Origin 是附加浏览器策略，不能替代持钥证明。此包装不提供浏览器发现/授权 API，也不宣称配置了这些 API 的 CORS。

## 失效、撤销与容量

启动前完整校验配置、准入源、证书和私钥；准入文件缺失、不可读、损坏、包含未知字段/非法或重复 EndpointId 会使启动失败。运行时每次新连接准入都重新读取文件，后台按 `reload_interval_ms` 再检查。读取或解析失败时立即清空静态允许集，拒绝仅依赖静态准入的新连接并撤销对应活动连接。修复有效文件后可以重新准入。

后台使用上游 `Server::relay_service().clients().disconnect(endpoint_id, Some(connection_id))` 关闭被撤销连接，并持续重试到收到 disconnect 回调，覆盖准入回调完成而 socket 尚未注册的竞态。撤销一旦被观察到，就按 `ConnectionId` 保留到 disconnect 回调；即使文件在注册完成前恢复，也继续关闭该旧连接。全部同 EndpointId 的活动/重复连接各自被撤销；恢复授权只允许新连接，不会错误撤销不同 `ConnectionId` 的新连接。正常本地文件系统和可调度 runtime 下，后台检测间隔默认为 250 ms（允许 50–5000 ms），随后断开为上游异步关闭；这不是网络环境下的严格 wall-clock SLO。

| 限额 | 实现与边界 |
|---|---|
| 配置 / 准入 / 每个 TLS 文件 | 分别最多 64 KiB / 256 KiB / 1 MiB；有界读取后解析；只接受普通文件 |
| EndpointId / Origin | 准入最多 4096 个且受文件字节上限约束；最多 16 个精确 Origin，每个最多 2048 bytes |
| `max_connections` | 1–4096；原子计入已准入但尚未注册、活动和重复连接；超额拒绝新连接，不挤掉旧连接 |
| `client_rx_bytes_per_second` | 1–1 GiB/s，传给上游已实现的 per-client receive rate limit；没有全局带宽或发送方向预算 |
| TLS/HTTP 半连接、QAD、入口连接速率 | 不由上述 authenticated connection 限额覆盖；由部署入口和 OS 管理 |

上游 `Limits.accept_conn_limit` / `accept_conn_burst` 在 1.4.1 仍为 TODO，设置无效，本包装没有暴露或宣称实现这些参数。静态准入全表解析按文件字节数与 EndpointId 数量设上限。生产入口的并发 TLS、握手速率、QAD 与慢连接压力需在目标部署环境实测。

## 计量与日志

可选 `metrics_addr` 暴露上游 OpenMetrics，只允许 loopback，省略即不启动。指标包括 relay 收发 bytes/packets、丢包、连接接受/断开、inactive duplicate 以及 QAD/HTTP 连接；不是按设备的计费账本，部分上游 `other_packets_*` / `unknown_frames` 当前未递增。当前包装没有额外输出准入拒绝原因计数或按设备授权统计。可由本机 Prometheus 采集；不要把这个无认证 HTTP endpoint 直接代理到公网。

binary 不安装 tracing subscriber，只输出监听地址和固定错误分类，不输出请求 URL、header、token、私钥、邀请或 payload。不要向 relay URL 放秘密，也不要在代理启用包含查询参数、认证头或原始请求的访问日志。lib 使用者如果自行安装 subscriber，须自行避免开启上游可能包含请求信息的 trace/debug 输出。

## 隔离验证和未验项

```sh
cargo test -p meerkat-connectivity-server
cargo clippy -p meerkat-connectivity-server --all-targets -- -D warnings
```

测试只使用临时目录、自签测试 CA、loopback TLS/UDP socket。真实 relay client 验证未列入准入拒绝、允许连接转发、活动撤销、准入文件缺失/损坏后的实际断开和恢复、连接容量、Origin（含重复 header）以及 QAD 端口冲突。另有受控测试在上游注册之前暂停准入回调，按“撤销 → 恢复 → 放行注册”的固定顺序验证实际 socket 仍被关闭且新连接可以准入；server 意外退出后的 cleanup 也有回归测试。Origin 测试使用隔离 TLS proxy 触发与浏览器相同的上游签名 challenge 握手。托管接入测试使用真实 HTTPS 控制请求和 WSS socket，覆盖签名范围、并发兑换、持久化、按 Host 查询、活动撤销及静态准入回退。

Linux 系统服务、自动续签和跨机转发的实机结果见[局域网私有 CA 验证记录](../../docs/archive/verification/2026-12-01-private-relay-ca.md)。公网吞吐、高并发、生产代理及 Windows 服务部署仍待验证。
