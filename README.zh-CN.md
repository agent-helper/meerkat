# Meerkat

[English](README.md) | 简体中文

**Meerkat 是一个编程 Agent 客户端，通过快速、安全的对等网络（P2P），让你从桌面或 iPhone 管理自己电脑和服务器上的 Claude Code、Codex、Google Antigravity 等 Agent。**

同时跑几个任务时，你可以在桌面上并排查看进度，找到正在等你批准操作或回答问题的会话。离开电脑后，也可以用 iPhone 接着处理。Agent 始终在各自的主机上运行，会话历史也保存在那里。

## 功能

- **多 Agent 会话**：在同一界面创建、恢复和 Fork 会话，查看流式输出与工具调用，处理审批、回答问题或中断执行。当前接入 Claude Code、Codex 和 Google Antigravity（通过 `agy acp`）。具体能力取决于对应 Agent runtime。
- **关掉客户端，任务继续运行**：Agent 由独立的 **Meerkat Host** 运行，默认退出客户端时 Host 继续工作，重新连接即可查看进度。
- **集中处理需要关注的会话**：桌面 Mission Control 汇总等待处理和刚完成的会话，帮助你找到并打开对应会话。
- **并行工作与会话历史**：用标签和分屏并排查看会话，按项目浏览或搜索历史，也可以在 Git worktree 中开启新任务。
- **项目工作区**：在本机项目或会话 worktree 查看 Git 提交历史和逐文件 diff。在工作区的远程位置打开「文件与 Git」可按需展开目录、预览文本和查看改动。批量同步到另一台 Host 时，可为每个项目分别选择分支。
- **GitHub 项目**：项目列表显示仓库图标，支持在当前仓库或上游浏览 Issue 并创建会话草稿。
- **多主机连接**：桌面客户端可同时连接本机与远程 Host。iPhone 扫码配对后可查看和控制 Host 上的会话。
- **直连优先，端到端加密**：远程访问时，客户端通过 Iroh 优先与 Host 建立 QUIC 直连，省去中继转发带来的额外延迟。直连不可用时，可经自部署的中继连接。两种路径上的会话数据均端到端加密，中继只能转发密文。
- **原生桌面伴侣**：Rust + GPUI Kit，无 WebView；提供系统托盘、可隐藏的桌面精灵和动画开关。
- **硬件伴侣**：支持通过蓝牙连接 [Hey Buddy](https://github.com/agent-helper/hey-buddy)（ESP32 硬件伴侣），查看会话状态并处理审批。

Meerkat 复用 Agent 自身的模型、工具与权限机制。使用前需要在 **Host 所在机器** 安装并登录所选 Agent 的 CLI，相关账户与服务由对应提供方管理。

GitHub 查询使用项目所在 Host 上的 GitHub CLI（`gh`），支持 github.com 仓库。用运行 Host 的系统账号执行 `gh auth login`。远程设备访问仓库前，在 Host 上添加[受信任文件夹](host/README.md#工作区的受信任文件夹)。Host 所有者可在「设置 → 主机 → GitHub」查看该账号的 REST、Search 和 GraphQL 剩余额度与重置时间。

已有会话的操作方式取决于 Agent。例如，外部 Claude Code 终端会话运行时，可以在 Meerkat 中查看或 Fork；终端进程退出后，可以在 Meerkat 中继续原会话。详见 [Claude Code 终端会话说明](docs/architecture/claude-link-plugin.md)。

## 系统架构

[![Meerkat 系统通信架构。桌面 App 和移动端调用 Meerkat Host。同机用 IPC，远程用 QUIC 直连或经可选连接服务转发。](docs/architecture/communication-topology.png)](docs/architecture/communication-topology.svg)

**会话始终由运行 Agent 的 Host 本机管理，历史也保存在那台机器上。** 桌面 App 和 iPhone 是控制端，通过连接实时查看会话、进度和结果，并把提示词、审批和中断等指令发给 Host。无论从哪台设备操作，Agent 进程都在 Host 上运行，命令执行与项目文件修改也发生在 Host 机器上。

- **同机连接**使用 IPC（macOS 使用 Unix Domain Socket，Windows 使用 Named Pipe）。桌面 App 与独立运行的本机 Host 位于同一台电脑，IPC 直接在两者之间传输。
- **远程连接以 Iroh 为核心传输层**：移动端扫码或桌面端使用邀请链接与 Host 配对。Iroh 探测可用的网络路径，必要时尝试 UDP 打洞，优先让客户端与 Host 通过 QUIC 加密直连。同一 Wi-Fi 下的移动端也通过 Iroh 连接。
- **配置中继后**，两端可以通过 `connectivity-server` 建立连接。直连不可用时，服务经 WSS 转发端到端加密的 QUIC 数据，会话仍由 Host 本机保存。

### 连接示例

[![Meerkat 多主机连接示例。桌面 App 通过 IPC 连接本机 Host。桌面和移动端均可通过 Iroh 直连远程 Host，或经连接服务中继。远程 Host 分组包含 macOS、Windows 和 Linux。](docs/architecture/communication-example.png)](docs/architecture/communication-example.svg)

桌面 App 可以同时连接本机 Host 和多台远程 Host。移动端可保存多个 Host 的配对记录，在已配对主机之间切换控制。Iroh 根据客户端与每台 Host 之间的网络可达性选择直连或中继：

1. **① 接入中继**：控制端和 Host 分别通过 WSS 连接到中继服务。
2. **② 探测直连**：两端探测 UDP 路径，必要时尝试打洞。
3. **③a / ③b 选择路径**：直连可用时，业务流量切到 QUIC / UDP；直连不可用时，继续经 WSS 中继。

更多细节见 [通信架构](docs/architecture/communication.md) 和 [连接服务部署说明](connectivity-server/deploy/README.md)。

## 平台支持

| 平台 | 可用组件 | 状态 | 安装与说明 |
| --- | --- | --- | --- |
| macOS 15+ (Apple Silicon) | 桌面客户端、Host | 主要交付平台 | 使用 DMG 安装包（内含本机 Host）。 |
| Windows x64 | 桌面客户端、Host | Beta | 使用 `*-setup.exe`（内含 Host 与 hook）。核心桌面与本地 Host 测试已通过（见[验证记录](docs/archive/verification/2026-11-23-windows-desktop-host.md)），安装包首次安装、真实登录自启及蓝牙伴侣仍在完善验证中。 |
| Linux x86_64 | 独立 Host（无桌面端） | 可用 | 要求 glibc 2.34+，以 systemd 用户服务运行，通过一键脚本[安装或更新](docs/usage.md#linux-服务器)。 |
| iPhone (iOS 18+) | 移动客户端 | 源码构建 | 当前需使用 Xcode 自行构建并签名安装到真机，详见 [iOS README](ios/README.md#本地开发)。 |

桌面与 Host 安装包见 [GitHub Releases](https://github.com/agent-helper/meerkat/releases)。需要自建 Iroh 中继时，可单独部署[连接服务](connectivity-server/deploy/README.md)。目前未提供 Linux 桌面端、Android 或 Web 客户端。

## 快速开始

完整步骤见 [Meerkat 使用指南](docs/usage.md)，包括各平台安装、Linux Host 命令和桌面远程连接配置。

### 使用桌面客户端

1. 在 [GitHub Releases](https://github.com/agent-helper/meerkat/releases) 选择桌面版本，从 **Assets** 下载对应平台的安装包。macOS 打开 DMG 将 `Meerkat.app` 拖入 Applications；Windows 运行 `*-setup.exe`。也可以按下文从源码构建。
2. 打开 Meerkat。启用本机 Host 时，桌面正式版会在首次使用时安装并启动随包 Host。要在另一台机器上运行 Agent，请按[远程 Host 配对步骤](docs/usage.md#在桌面端连接远程-host)连接那台机器。
3. 在 Host 所在机器安装并登录需要使用的 Agent CLI，然后在 Meerkat 中选择项目与 Agent，开始会话。

说明：本地从源码打包的 macOS 产物默认使用 ad-hoc 签名；正式发布的 macOS 签名与公证流程见 [发布与打包指南](docs/releasing.md)。Host 的发布文件、安装方式与系统要求见 [Host 使用说明](host/README.md)。

macOS 上关闭主窗口或按 `⌘Q` 会保留托盘与桌面伴侣；彻底退出请使用托盘菜单 **Quit Meerkat**。退出客户端默认不停止 Host，相关行为可在设置中调整。

桌面精灵支持导入 PNG、APNG、GIF 和 PNG 序列，详见[自定义桌面精灵指南](docs/desktop-sprite.md)。

### 安装独立 Host

用运行 Agent 的账号执行安装命令。首次安装会注册、启动当前用户的 Host 服务并启用登录自启；再次执行会询问是否更新。

**macOS（Apple Silicon）和 Linux（x86_64）** 使用同一条命令，需要 `curl`、Python 3 和 OpenSSL 3+（macOS 可运行 `brew install openssl@3`）：

```sh
curl -fsSL https://raw.githubusercontent.com/agent-helper/meerkat/main/host/install.sh | sh
```

**Windows x64** 在 [GitHub Releases](https://github.com/agent-helper/meerkat/releases) 选择 Host 版本（`host-v*`），下载并运行 **`Meerkat-Host-<版本>-Windows-x64-Setup.exe`**（可离线安装，无需管理员权限），或在 PowerShell 中执行（需要 OpenSSL 3+，使用默认位置的 Git for Windows 或 PATH 中的 `openssl.exe`）：

```powershell
& ([scriptblock]::Create((Invoke-WebRequest -UseBasicParsing https://raw.githubusercontent.com/agent-helper/meerkat/main/host/install.ps1).Content))
```

安装脚本从最新稳定版 Host Release 下载对应平台的文件，先验证发布清单的 Ed25519 签名，再逐个对照清单和 GitHub 的 SHA-256，全部通过后才执行。服务管理和离线安装见 [Host 使用说明](host/README.md#发布与安装)。

### 连接远程 Host 或 iPhone

在运行 Agent 的主机上生成一次性邀请：Linux 用户按[安装与配对步骤](docs/usage.md#linux-服务器)启动 Host 并生成邀请；macOS 桌面端可在 **设置 → 主机 → 远程控制** 中点击 **配对远程设备**。

在另一台电脑上按[桌面配对步骤](docs/usage.md#在桌面端连接远程-host)粘贴邀请链接；使用 iPhone 时按 [iPhone 使用说明](docs/usage.md#iphone)安装客户端并扫描二维码。

跨网络访问可配置自托管连接服务，无需 Meerkat 账号。如果只有局域网 IP，可使用内置私有 CA，见[使用私有 CA 部署中继](docs/usage.md#使用私有-ca-部署中继)。

## 从源码运行

以下命令在仓库根目录执行。桌面开发建议使用 macOS，并安装 Rust 工具链（支持 Rust 2024 edition）、Cargo 和 Xcode Command Line Tools。Agent CLI 需要单独安装并完成登录。

```sh
git clone https://github.com/agent-helper/meerkat.git
cd meerkat
```

在两个终端分别启动 Host 和桌面客户端：

```sh
# 终端 1：前台运行 Host
cargo run -p meerkat-host-cli -- serve
```

```sh
# 终端 2：启动桌面客户端
cargo run
```

debug 构建默认使用独立的 **Meerkat Dev** 配置、Host 身份与本地连接，可与正式版同时运行。Host 启动后，客户端会自动连接。开发实例仍会读取同一账户的 Agent 历史，避免同时操作同一个会话。

如需显式隔离数据，两端使用相同的 `--config-dir`：

```sh
# 终端 1
cargo run -p meerkat-host-cli -- serve --config-dir /tmp/meerkat-dev --no-login-env

# 终端 2
cargo run -- --config-dir /tmp/meerkat-dev
```

打包安装包、macOS 签名公证与 Host/Relay 发布构建请见 [发布与打包指南](docs/releasing.md)。更多环境与服务调试说明见 [Host 开发指南](host/README.md#开发)，iOS 构建见 [iOS README](ios/README.md#本地开发)。

## 代码结构

| 路径 | 内容 |
| --- | --- |
| [`desktop/`](desktop/) | Rust 桌面客户端、托盘与桌面精灵 |
| [`host/`](host/) | Host 服务入口与管理 CLI |
| [`crates/`](crates/) | Host 核心、Agent adapters、客户端、协议和共享库 |
| [`ios/`](ios/) | SwiftUI iPhone 客户端与 MeerkatKit |
| [`connectivity-server/`](connectivity-server/) | 自部署 Iroh 连接服务与配置 |
| [`proto/meerkat/v1/`](proto/meerkat/v1/) | 客户端与 Host 的 protobuf 协议定义 |
| [`docs/`](docs/) | 架构、协议、使用指南与发布文档 |

## 参与贡献与安全

- 贡献流程、代码检查命令与提交规范见 [CONTRIBUTING.md](CONTRIBUTING.md)。
- 安全边界与漏洞报告方式见 [SECURITY.md](SECURITY.md)。
- 变更记录见 [CHANGELOG.md](CHANGELOG.md)。

## 更多文档

- [使用指南](docs/usage.md)
- [架构与协议索引](docs/architecture/README.md)
- [通信架构与加密边界](docs/architecture/communication.md)
- [Claude Code 终端通知插件](docs/architecture/claude-link-plugin.md)
- [功能路线图](docs/roadmap.md)
- [发布与打包指南](docs/releasing.md)

## 许可证

Meerkat 自有代码采用 [Sustainable Use License 1.0](LICENSE)（SPDX：`SUL-1.0`，**Source-Available / 源码可用** 许可，非 OSI 定义的传统开源许可证）。

个人、非商业及公司内部可以使用和修改 Meerkat；对外分发必须免费且用于非商业目的。第三方代码与素材适用各自的许可说明（见 [第三方声明](THIRD_PARTY_NOTICES.md)）。
