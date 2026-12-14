# Meerkat 使用指南

**Host** 是运行 Agent 和保存会话的机器。桌面客户端和 iPhone 可以连接 Host、启动会话、查看输出和处理审批。使用前，在 **Host 上用运行服务的同一个系统账号**安装并登录所选 Agent 的 CLI。选择的项目目录也必须在 Host 上可访问。

使用 **Google Antigravity** 时，在 Host 的终端运行 `agy acp --help` 确认 CLI 支持 ACP，再运行 `agy` 完成登录。新建会话时选择 **Antigravity**。Host 会在项目目录启动 `agy acp`。桌面和 iPhone 可以发送消息、查看回复、处理一次性工具审批和中断执行。Host 保存由 Meerkat 创建的会话，重启后可以继续对话。模型沿用 CLI 的设置。会话显示 AGY 上报的当前模型、计划进度、工具操作和文件 diff。每轮结束后显示耗时，AGY 返回 token 明细时也显示用量。详见 [Google 的 ACP 接入指南](https://antigravity.google/docs/cli/acp/)。

在桌面「设置 → 主机 → 用量」或 iPhone 的主机用量页，可以查看 AGY 账号各模型组的额度、已用比例与重置时间。桌面 ☰ 菜单显示对应的剩余比例。Host 使用已登录的 AGY CLI 读取配额，按主机和 Agent 共享缓存。桌面启动后，会在各 Host 首次连上时后台预读各 Agent 的用量。左上角 ☰ 菜单和历史会话输入框旁的 Agent 悬浮面板共用预读结果。缓存满 10 分钟后，下次查看时刷新；Host 管理的会话每轮结束时也会刷新，设置页支持手动刷新。这个操作不会发送模型请求。

## macOS 桌面端

1. 在 [GitHub Releases](https://github.com/agent-helper/meerkat/releases) 选择桌面版本，从 **Assets** 下载适用于 Apple Silicon 的 `.dmg`。打开 DMG，把 `Meerkat.app` 拖到 Applications。安装包要求 macOS 15 或更新版本。
2. 打开 Meerkat。启用本机 Host 时，正式版首次启动会安装并启动随包的 Host。在 **设置 → 主机 → 这台电脑** 查看连接状态和 **Agent 运行环境**。已安装过但服务丢失时，使用 **修复并启动 Host**。
3. 在新会话中选择主机、项目和 Agent，输入任务。使用历史搜索查找已有会话，用 **Mission Control** 查看等待处理或刚完成的会话。

关闭窗口后可从托盘重新打开 Meerkat。托盘菜单的 **Quit Meerkat** 会退出客户端，默认保留 Host 和运行中的任务。

## Windows 桌面端

在 [GitHub Releases](https://github.com/agent-helper/meerkat/releases) 选择桌面版本，从 **Assets** 下载 Windows x64 安装程序（`*-setup.exe`），双击运行。安装包内含桌面客户端和 Host。可在 **设置 → 主机** 管理本机 Host，或用 **新增主机…** 配对远程 Host。实际安装、Host 登录自启及客户端重连仍待 Windows 实机验证。详见 [Windows Host 说明](../host/README.md#windows)。

在 **设置 → 通知** 开启系统通知后，后台会话的待审批、待回答、完成和失败事件会通过 Windows 通知中心提醒。开启通知声音时，仅待审批和待回答事件请求播放声音。可在 Windows 的 **设置 → 系统 → 通知** 中管理 Meerkat 的横幅和声音。

外部会话的通知只显示提醒，可在 Mission Control 中忽略。Meerkat 自有会话的通知卡片可打开对应会话。

Agent 自动发现未覆盖的安装位置可在 **设置 → 主机 → Agent 运行环境** 指定原生 CLI 的 `.exe` 路径。

macOS 和 Windows 也可以单独安装 Host，见[各平台安装命令](../README.md#安装独立-host)。

## 桌面自动更新

macOS 与 Windows 正式版使用默认配置启动时，会在后台检查 GitHub Releases，下载并验证新版桌面安装包。选择「立即重启」可马上更新。选择「下次启动时更新」或关闭提示后，完整退出再启动即可离线安装已下载的版本。仅关闭主窗口会保留托盘进程。随包 Host 仍需单独确认更新。

## Linux 服务器

Linux x86_64 运行无图形界面的 Host，使用 macOS 桌面端或 iPhone 操作会话。发布文件要求 glibc 2.34 或更新版本，服务由 systemd 用户实例管理。

用运行 Agent 的账号登录服务器，执行以下命令安装并启动 Host。脚本使用 curl 和 Python 3 查找最新发布的稳定版 Host，从 GitHub Releases 下载程序，使用 sha256sum 核对 GitHub 为该附件记录的 SHA-256 后安装为当前用户的服务。

```bash
curl -fsSL https://raw.githubusercontent.com/agent-helper/meerkat/main/host/install.sh | sh
```

首次运行会注册并启动当前用户的 `meerkat-host.service`，并启用登录自启。更新可直接运行下表中的 `upgrade` 命令。

更新沿用 Host 自带的升级流程。有任务运行、排队或等待审批时，请等任务结束后重试。目标机器无法联网时，可在其他机器上下载对应 Release 的 Host、清单和签名，复制到目标机器后按[手动安装说明](../host/README.md#发布与安装)验证并安装。

安装后可使用以下命令查看状态并生成配对邀请：

```bash
host_cli="${XDG_DATA_HOME:-$HOME/.local/share}/Meerkat/host/bin/meerkat-host"
"$host_cli" status
"$host_cli" pair --enable-remote
```

桌面端使用终端显示的配对链接，iPhone 扫描二维码。保持配对命令运行，直到另一端完成配对。每新增一台设备时重新生成邀请。

| 命令 | 用途 |
| --- | --- |
| `"$host_cli" upgrade` | 从 GitHub Releases 下载并验证协议兼容的最新稳定版，升级 Host |
| `"$host_cli" start` / `stop` / `restart` | 启动、停止或重启服务 |
| `"$host_cli" auto-start on` / `auto-start off` | 开关用户登录自启动 |
| `"$host_cli" devices` | 查看已配对设备 |
| `"$host_cli" devices revoke <设备 ID>` | 撤销指定设备的访问 |
| `journalctl --user -u meerkat-host -f` | 查看默认实例的实时服务日志，按 Ctrl+C 退出查看 |

如果希望断开最后一个 SSH 会话后 Host 继续运行，并在开机后无人登录时启动，请开启 `auto-start on`，再由管理员执行 `sudo loginctl enable-linger <运行 Host 的用户名>`。

### 直接编辑 Linux Host 配置

`"$host_cli" pair --enable-remote` 会启用远程控制并生成邀请，`auto-start on|off` 管理 systemd 用户服务的自启动。要修改 Host 的 UDP 监听端口、对外公布的地址或中继地址，可编辑 `host.json`。

1. 等当前任务结束后运行 `"$host_cli" stop`，确认服务已停止。
2. 默认配置文件是 `${XDG_CONFIG_HOME:-$HOME/.config}/Meerkat/host.json`。如果服务用 `--config-dir` 安装，就编辑该目录下的 `host.json`，并给下文的 `stop`、`start`、`status` 和 `pair` 都传入同一个 `--config-dir`。已有文件先备份，只合并要改的字段。如果文件尚未创建，可创建目录和文件，使用下面的完整 JSON。

   ```json
   {
     "remote": {
       "enabled": true,
       "peer": {
         "bind_address": "0.0.0.0:47615",
         "advertised_addresses": [
           { "host": "192.168.50.20", "port": 47615 }
         ],
         "relay_urls": []
       }
     }
   }
   ```

   - `remote.enabled` 设为 `true` 开启远程控制，设为 `false` 关闭。
   - `bind_address` 是 Host 本机监听的 IP 和 UDP 端口。示例监听所有 IPv4 网卡。
   - `advertised_addresses` 是客户端可访问的地址和端口。将示例 IP 换成服务器的实际地址。留空数组可让 Host 在生成直连邀请时自动选取本机地址。
   - `relay_urls` 可填已部署的 Iroh 中继 HTTPS 根地址，例如 `["https://relay.example.com/"]`。上面示例显式指定了直连地址，且中继列表为空。
3. 保存后执行 `"$host_cli" start` 和 `"$host_cli" status`。如有配置或监听错误，查看服务日志并修正配置，或恢复备份。
4. 远程入口已开启时，运行 `"$host_cli" pair` 生成新邀请。已配对的桌面端如果还保存着旧地址，可用 **编辑连接…** 更新。

## 在桌面端连接远程 Host

首次使用时，由 Host 为每台客户端生成单次邀请。直连和自建中继都可免 Meerkat 账号配对。更换网络后，已配对设备可用原凭据重连。配置读取失败、凭据缺失或需要重置桌面配置时，见[连接配置与恢复](protocol/connectivity-migration.md)。

1. **在运行任务的机器上**启动 Host，然后运行 `meerkat-host pair --enable-remote`。macOS 正式版可在终端运行 `"$HOME/Library/Application Support/Meerkat/host/bin/meerkat-host" pair --enable-remote`。复制输出的完整配对链接。
2. **在操作端桌面客户端**打开 **设置 → 主机 → 新增主机…**，粘贴链接。先试用邀请自带的连接信息。需要指定直连目标时，在 **Host 地址**填操作端可达的 `IP:UDP端口`，例如 `192.168.50.20:47615`。已部署中继时，可在 **中继地址**填 HTTPS 根地址，例如 `https://relay.example.com/`。
3. 点击配对，等待远程主机显示已连接。新建会话时选择这台主机，再选择它上面的项目和 Agent。桌面可以同时连接本机和多台远程 Host。
4. Host 换 IP、端口或中继后，在 **设置 → 主机**选中该远程主机，打开右上角 **⋯ → 编辑连接…**。保存后客户端会按新地址重连。

同一局域网内可先测试 UDP 直连。若无法连接，检查 Host 是否运行、邀请是否仍有效，以及防火墙是否放行 Host 实际监听的 UDP 端口。跨网络时可使用可达的直连地址，或部署 Iroh 连接服务并给 Host 和客户端配置同一中继。客户端的中继设置可随邀请带入，也可在配对或编辑连接时填写。Linux Host 的中继地址填在 `relay_urls` 中，见[编辑 Host 配置](#直接编辑-linux-host-配置)。只有局域网 IP 时，可以按下文部署私有 CA；已有域名和 TLS 证书时，见[使用已有证书部署](../connectivity-server/deploy/README.md#使用已有-tls-证书)。

## 使用私有 CA 部署中继

以局域网地址 `https://192.168.1.20:8443` 为例。选择一个 Host 和客户端都能访问的稳定 IPv4 地址，替换示例中的 IP。中继机器可以同时承担签发和转发两个角色，设备只需在 Meerkat 内信任该地址的 CA。

### 安装并导出信任包

请准备与目标 Linux 架构匹配的 `meerkat-connectivity-server` 可执行文件，以及同一版本的完整 [deploy 目录](../connectivity-server/deploy/)。将两者复制到使用 systemd 的中继机器上，放在同一目录。只有源码时，可先在构建机上按[源码构建说明](../connectivity-server/deploy/README.md#从源码构建)准备程序。

在中继机器上进入上述目录，执行安装命令。安装器会创建私有 CA、服务器证书、独立服务账号和自动续签 timer。按需要在防火墙放行来自设备所在网段的 TCP 8443。

```sh
sudo ./deploy/install-linux.sh \
  ./meerkat-connectivity-server https://192.168.1.20:8443
systemctl is-active meerkat-private-relay.service meerkat-private-relay-renew.timer
```

两个单元均应显示 `active`。在中继机器的本地终端或可信 SSH 会话导出公开信任文件，也可直接显示二维码供 iPhone 扫描。

```sh
relay=/usr/local/libexec/meerkat-private-relay/meerkat-connectivity-server
sudo "$relay" export-trust --dir /etc/meerkat-private-relay > relay-trust.json
sudo "$relay" export-trust --dir /etc/meerkat-private-relay --qr
sudo openssl x509 -inform DER -in /etc/meerkat-private-relay/admin/ca.der -noout -fingerprint -sha256
```

### 接入 Host 和客户端

| 设备 | 首次接入 |
| --- | --- |
| 运行 Agent 的 Host | 将信任文件复制到 Host，以运行 Host 的账号执行 `meerkat-host relay-trust import ./relay-trust.json`。Linux 默认安装可使用[上文的 Host CLI 路径](#linux-服务器)。隔离实例追加相同的 `--config-dir`。重启正在运行的 Host，并将私有中继地址设为 `https://192.168.1.20:8443/`。 |
| 桌面客户端 | 在「设置 → 主机 → 新增主机…」点「导入中继 CA…」，选择信任文件，核对地址和 SHA-256 指纹后确认。 |
| iPhone | 在配对页或「设置 → 连接 → 中继证书」扫描管理员终端的信任二维码，也可导入信任文件。核对地址和指纹后确认。 |

默认安装采用静态准入。在中继机器上将 **Host 和客户端各自的 EndpointId** 加入 `/etc/meerkat-private-relay/admission.toml` 的 `endpoint_ids` 数组。保留已准入的设备，写入同目录临时文件后原子替换，运行中的中继会重新读取。随后由 Host 生成一次性配对邀请，桌面端粘贴链接，iPhone 扫描 **Host 的配对二维码**。前一步的 CA 二维码只用于确认中继身份。

timer 每日检查 90 天期的服务器证书，在剩余有效期不超过 30 天时续签。同一 CA 签发的新证书可沿用设备现有信任。请备份并保护中继机器上的 `/etc/meerkat-private-relay/admin/`，只向设备分发公开信任包。更换 CA 后要重新核对指纹并导入；托管控制入口使用独立端口时，还需为该入口单独导出信任包。详见[部署手册](../connectivity-server/deploy/README.md#使用内置私有-ca)和[局域网部署验收记录](archive/verification/2026-12-01-private-relay-ca.md)。

## Hey Buddy 硬件伴侣

固件与设备资料见 [agent-helper/hey-buddy](https://github.com/agent-helper/hey-buddy)。macOS 和 Windows 桌面端可连接运行 Hey Buddy Meerkat BLE v1 固件的 M5Stack StickS3 和 Waveshare ESP32-S3-Touch-AMOLED-2.16。Windows 的配对和连接流程尚待实机验证。

1. 打开设备。如果设备之前连过另一台电脑，长按 B 键 5 秒进入配对模式（Waveshare 上为 KEY3）。
2. 在目标电脑的 **Settings → Hey Buddy** 中点「扫描设备」，选择设备广播的名称，按系统提示完成配对。

下次启动 Meerkat 时，桌面端会尝试重连上次保存的设备。隐藏主窗口后，设备仍会显示已连接的本机和远程 Host 的会话状态。

设备显示审批请求时，按 **A** 批准一次，按 **B** 拒绝，设备随后会显示处理结果。Waveshare 上的 A、B 键分别对应 **KEY2（BOOT）** 和 **KEY3（IO18）**，也可以通过触屏查看 Agent 用量。需要阅读全文的审批请在桌面端处理。

## iPhone

1. 按 [iOS 构建说明](../ios/README.md#本地开发)用 Xcode 签名并安装 Meerkat 到 iPhone，手机需运行 iOS 18 或更新版本。
2. macOS Host 可在 **设置 → 主机 → 远程控制**开启远程控制，按页面提示保存连接设置，再点 **配对远程设备**显示二维码。Linux Host 按 [Linux 服务器配对步骤](#linux-服务器)显示终端二维码。
3. 在 iPhone 的 Meerkat 内打开连接管理，添加主机并扫描二维码。连接后可打开历史会话、处理审批或新建会话，任务继续在 Host 上运行。
