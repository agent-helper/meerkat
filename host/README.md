# Meerkat Host

`meerkat-host` 是独立服务和管理 CLI，desktop 经本地 IPC 连接它。退出 desktop 不停止服务。
macOS 是当前交付目标。
Linux x86_64 以 systemd 用户服务运行。Linux 实机已通过测试和 systemd smoke。常驻、开机恢复及完整跨端验收见[连接验收矩阵](../tools/connectivity-validation/results/product-matrix.md)。
Windows 已实测本地 IPC 和前台 Host 生命周期，已实测计划任务注册和重启后桌面重连，真实登录触发仍待验证（见下文 [Windows](#windows)）。

## 发布与安装

Windows / macOS：Meerkat desktop 安装包内含独立的 `meerkat` 与 `meerkat-host` executable；Windows 另含 `meerkat-hook.exe` 辅助程序。
正式版首次使用且启用本机 Host 时，desktop 自动将随包程序复制到稳定用户数据目录、注册并启动服务，已有正常 Host 直接复用；仅连接远程主机时不安装本机服务。
成功连接后在 desktop 配置中原子保存 `local_host_prepared`；之后服务或 executable 丢失时显示“本机 Host 不可用”，由用户选择“修复并启动 Host”，保留原有数据与自启动设置。
配置不存在加载默认值；空文件、无效 JSON 或读取失败属于错误，不视为首次使用，禁止自动安装和覆盖。自动准备每次启动最多一次，失败保留错误，可显式重试。debug / diagnostics 不自动安装系统服务。
服务独立运行，退出 desktop 默认不停止它。更新 desktop 后，运行中的 Host 保持原版本，在 Settings → 本机主机检查随包版本并点击更新。
发现待更新 Host 后，主窗口弹出“本机 Host 有可用更新”，每个随包构建只提醒一次（按 executable SHA-256 保存在 desktop 配置）。
“稍后”保留设置页更新入口；“更新 Host”接入普通升级流程。后台发现但未显示弹窗不计作已提醒。
有任务运行时升级不会中断任务；可以暂不更新，或选择“中止任务并更新…”并再次确认。新 Host 启动失败沿用回滚；不使用较旧随包版本降级。
正式版不提供 Host 在线下载或任意文件安装入口，组件缺失时提示重新安装 Meerkat；debug / diagnostics 保留文件入口。

独立 Host：推送 `host-v<version>` tag 触发 Host 发布 workflow，发布 Linux x86_64、macOS arm64、Windows x64 的独立 CLI、Windows hook、
签名清单 `meerkat-host-manifest.json` 与 `meerkat-host-manifest.json.sig`。
Windows 另附 `Meerkat-Host-<版本>-Windows-x64-Setup.exe`。安装向导解包同一版本的 Host 与 hook，再调用 `meerkat-host setup` 注册并启动当前用户的服务。更新复用 Host 的维护流程并保留已有登录自启设置。Windows「已安装的应用」中的 Meerkat Host 卸载项调用 `uninstall-service`，与 CLI 共用数据保留规则。
macOS 独立 Host 在发布时使用与桌面版相同的 Apple 凭据做 Developer ID Application 签名和公证。CI 收到 Apple 的 `Accepted` 后上传已签名的裸二进制，再生成 Release 校验清单。安装命令仍使用 `install.sh`。
Linux 文件在 `ubuntu-22.04` 上构建，需要 glibc ≥ 2.34（RHEL / Rocky 9、Ubuntu 22.04、Debian 12 及更新）。
2026-11-03 的发布构建已在 Rocky Linux 9.7 上运行通过；依赖变化仍可能抬高下限。

本地构建：`bash scripts/build_host_service.sh` 以 `host` profile（`panic = "unwind"`）构建 Host，macOS 上 ad-hoc 签名，产物 `target/host/meerkat-host`；
`--out <dir>` 另按资产名复制到 `<dir>`。版本号与 build ID 只作描述：安装器按程序内容判断是否替换，发布时不要重复使用 ID。

使用[在线安装或更新命令](../README.md#安装独立-host)即可获取最新稳定版。Linux 离线或指定版本安装时，将对应 Release 的 CLI、清单和签名复制到目标机器，按[离线验证步骤](#离线验证-linux-下载)校验后，把 CLI 改名为 `meerkat-host` 并执行 `chmod +x ./meerkat-host`，运行 `./meerkat-host install-service`，将程序复制到用户数据目录并注册服务，再运行 `./meerkat-host start` 启动。
Win/Mac desktop 同样安装到稳定目录（macOS 为 `~/Library/Application Support/Meerkat/host/bin/meerkat-host`），不会直接从 app 包运行服务。
因此通常有随包源文件与已安装文件两份；移动应用不影响服务，服务与 desktop 不合并进程。
CLI 与 desktop 共用安装清单、锁和默认实例；同一用户的所有实例共用一份已安装程序（不支持多版本并存）。
还有其他实例在运行时，替换程序会被拒绝，须先停止那些实例。

手动替换已安装的 Host：把新文件放在 `host/bin/` 同目录下的临时名，再 `mv` 覆盖 `host/bin/meerkat-host`，然后重启
（desktop 的 owner 设备用“重启”，或 `meerkat-host restart`）。不要原地覆盖正在运行的文件：Linux 报 `Text file busy`，
macOS 上运行中的 Host 会因签名失效被系统杀掉，Windows 须先把旧文件改名或先停止 Host。
运行已验证的新文件的 `meerkat-host setup` 可安装并启动该版本。

正式版默认实例的前台 `serve` 和手动 `start` 会检查 GitHub Releases 并提示新版。运行 `meerkat-host upgrade` 获取协议兼容的最新稳定版，验证签名清单及各文件 SHA-256 后升级。已安装服务沿用维护流程，停止的服务保持停止。未安装服务时更新当前 CLI 文件，已运行的前台进程需手动重启。

## 管理

```bash
meerkat-host status
meerkat-host install-service
meerkat-host auto-start on   # 或 off：开关登录自启动
meerkat-host start
meerkat-host stop
meerkat-host restart
meerkat-host upgrade
meerkat-host devices
meerkat-host pair --enable-remote
meerkat-host uninstall-service
```

默认远程入口关闭；配对时显式开启。`stop` 和 `upgrade` 遇到运行、排队或待审批工作会拒绝，
按 CLI 提示处理任务或显式选择取消/强制停服。协议不兼容时先显式停止，再离线安装新版。
`pair` 未指定 `--role` 时，由 Host 在发码时决定：没有 owner 的首台设备为 owner，已有 owner 后默认为 controller。
可显式 `meerkat-host pair --role owner --enable-remote` 或 `--role controller`；desktop 的远程设备配对入口显式请求 controller。
角色与设备种类保存在 `remote/devices.json`，两项均为必填字段。Host 将授权角色绑定到一次性邀请，客户端从认证后的 ServiceWelcome 读取角色。
网络 owner 不能降级或撤销最后一个 owner，本机同用户 IPC owner 可恢复角色；重新配对也不能悄悄降掉唯一 owner。
角色变化关闭该设备的已有网络连接，重连读取最新角色；撤销还会释放应用连接、订阅及等待中的读取。
角色写入预留 revision 并等待对应 worker 结果，期间网络管理请求返回 `device_change_busy`；保存失败在远程状态中显式展示，权限不会假装保存。
登录自启动默认关闭，可在 desktop Settings 或用 `meerkat-host auto-start on|off` 切换；它与当前服务的启动/停止相互独立。
卸载仅去服务注册与安装清单，保留已安装的程序和业务数据。

重启：本机的 `meerkat-host restart` 与 desktop 对本机 Host 的“重启”是先停止、再经服务管理器启动。owner 设备（含远程 owner）的“重启”
是协议操作：先走与停止相同的维护 lease 与忙碌确认，Host 随后以退出码 75 结束，由服务管理器重新拉起——macOS LaunchAgent 的
`KeepAlive.SuccessfulExit = false`（10 秒 `ThrottleInterval` 后），Linux `Restart=on-failure`（`RestartSec=10`）。只有服务管理器
启动的 Host（注册参数为 `serve --supervised`）接受协议重启与登录自启动的协议读写，前台 `serve` 拒绝（`not_supervised`）。
Windows 尚未验证：计划任务的 `RestartOnFailure` 可能不对非零退出重启，远程重启后 Host 可能停在已停止状态，需在那台机器上启动。

从已有会话的目录新建会话时，Host 会检查该目录属于当前用户。Windows 按目录所有者 SID 检查，遇到 junction 时检查目标目录；所有者无法读取或不匹配时，该目录不可作为来源。

### 工作区的受信任文件夹

在 Host 所在电脑上，用 desktop 设置 → 主机 → 本机 → 概览 → 受信任文件夹，或运行以下命令。每个条目授权远程 owner 在该目录及子目录内执行工作区 Git 操作。只添加你准备分享的目录。其他设备可以使用 owner 身份查看清单，添加和撤销授权都在本机完成。

```bash
meerkat-host trust add "/path/to/projects"
meerkat-host trust list
meerkat-host trust remove "/path/to/projects"
```

清单按 Host 实例保存，使用隔离实例时给上述命令传入与 `serve` 相同的 `--config-dir DIR`。撤销用于后续请求，Host 无需重启。目录已删除时，仍可用清单中显示的完整路径撤销。

在桌面端的工作区设置中，“关联已有位置”可以把各 Host 已登记的检出加入同一个项目。“同步到主机”使用目标 Host 的 Git 环境，从 HTTPS 或 SSH 远端克隆到所选受信任文件夹。需要同步尚未提交的改动时，在本机位置行尾选择“复制本地 Diff”，勾选文件和一个或多个目标位置。各目标必须与源检出具有相同的基准提交。所选文件在目标已有改动时，该目标会拒绝写入，并在工作区操作记录中显示原因。单次补丁上限为 4 MiB。行尾的验证按钮执行 `git diff --check` 检查暂存和未暂存改动。

## 本机与远程连接

本机客户端经 UDS 或 Named Pipe 连接 Host。远程客户端通过配对邀请验证 Host 身份，再通过 Iroh 直连或中继访问同一服务。服务重启后，客户端使用已保存的设备凭据重新认证。见[配置与恢复](../docs/protocol/connectivity-migration.md)。

Host、desktop 与 iOS 需配套使用支持应用协议 revision 3 的构建。更新 Host 时沿用原实例的配置目录和设备授权。

开启远程控制后，「外部地址」与「私有中继地址」都可留空。生成邀请时，Host 用当前 LAN 地址和实际 UDP 监听端口；如果发行版内置了中继，也把它写入邀请。两个地址栏中的任一栏有值时，使用保存的自托管路由。仅绑定 loopback 的 Host 须显式设置路由。

构建时可通过 `MEERKAT_DEFAULT_RELAY_URL` 内置一个 HTTPS 根地址，并可选通过 `MEERKAT_DEFAULT_RELAY_QAD_PORT` 内置对应的公网 QAD UDP 端口（1–65535），以便默认中继启用公网地址观测与 NAT 打洞。本地构建设置同名环境变量，desktop 打包和 Linux Host 发布读取同名 GitHub Actions repository variables。变量留空时使用 LAN 与可用 IPv6 地址。可在隔离环境用 `https://euc1-1.relay.n0.iroh.link/`（QAD UDP 端口 `7842`）联调，iroh 公共中继的使用边界见 [iroh 安全与隐私说明](https://docs.iroh.computer/deployment/security-privacy)。普通配对保存原邀请里的路由，换中继后需要更新配对路由。

### 托管中继

为自托管中继配置 [连接服务的托管准入](../connectivity-server/deploy/README.md) 后，在每台 Host 的配置目录创建 `remote/managed.json`，写入控制入口和部署标识：

```json
{"origin":"https://connect.example.com","deployment_id":"my-deployment"}
```

在同目录的 `managed-key` 中写入连接服务使用的长期访问密钥。将文件权限限制为当前 Host 用户（Unix 为 `0600`），再启动或重启 Host。在远程控制设置中填写同一部署的「私有中继地址」，例如 `https://relay.example.com/`。两者可使用同一 HTTPS 域名。启用远程控制后，Host 使用现有 EndpointId 注册并发布路由。轮换密钥时更新各 Host 的文件并重启。

控制入口暂时不可用时，Host 仍可生成带当前 UDP 地址的邀请，支持可达的设备直连配对。配对和撤销先由 Host 保存，托管授权在控制入口恢复后继续同步。

## 配置

每个 Host 实例在自己的配置目录使用 `host.sqlite3` 保存业务设置、项目列表、worktree 记录和会话标记。macOS 正式版默认目录为 `~/Library/Application Support/Meerkat`。首次启动会建立空库并使用默认设置。

备份时先停止 Host，再复制整个实例目录，包括数据库、`host-id`、`remote/` 和 Host 保存的 Antigravity 会话。Claude、Codex 等 Agent 自己的历史位于各自的数据目录，完整备份需另行包含这些目录。

### Hook 诊断和 Antigravity 接入

Windows 主机可在 Agent 卡片中「测试连接」或「修复转发器」。测试只检查共享的 `meerkat-hook.exe` 到本机 Named Pipe 的往返，不触发模型请求，也不算作实际 Agent 事件。修复只更新转发器，不改插件的信任记录。每个 Agent 在 Host 内存中保留最近五条事件的时间和类型，重启后只保留最后上报时间。

Codex CLI 0.179.0 在 Windows 使用 PowerShell 执行 Hook。曾安装旧 CMD 版本时，在设置页移除 Codex 接入，再安装并信任，重开会话后检查最近事件。仅修复转发器不会更新已缓存的命令。

桌面端在「设置 → 主机 → Agent 运行环境」选择「检测运行环境与 Hook」，可更新所选主机的接入状态、转发器版本状态和最近上报时间。时间按桌面端本地时区显示。已安装但暂无上报时，可以先在对应 Agent 里启动一次会话再重新检测。
Antigravity 卡片的安装、修复与移除作用于该主机当前用户的全局 `~/.gemini/config/hooks.json`，只管理 `meerkat-link` 条目。移除不会删除与其他 Agent 共用的转发器。

在 Windows、macOS 或 Linux 上，使用与目标 Host 同一版本和配置目录的 CLI。以下示例从项目根目录运行，使用项目级配置，支持已有的其他 Hook。

```bash
meerkat-host hooks install-antigravity --hooks-file .agents/hooks.json
meerkat-host hooks status --hooks-file .agents/hooks.json
meerkat-host hooks remove-antigravity --hooks-file .agents/hooks.json
```

仅在需要时执行卸载。安装写入本机转发器的绝对路径，不要将生成的配置提交到共享仓库。
隔离实例在 `hooks` 后添加 `--config-dir <目录>`。安装和卸载只改动 `meerkat-link` 条目，
遇到同名但内容不同的条目或无效 JSON 会停止。已有文件会按 JSON 重新排版。
安装后在 Antigravity 的 `/hooks` 中确认已加载。上报会话开始、提交消息与停止事件，
不会代替用户审批。支持 `rootConversationId` 的版本可以区分子会话。

`hooks status` 默认检查 `~/.gemini/config/hooks.json`，也可用上面的参数指定项目文件。
Claude 和 Codex 的插件信息来自当前 PATH 中的 CLI，Codex 信任信息来自 CODEX_HOME 或默认配置。
插件状态与实例分开检查，插件已启用不代表事件已送达这个实例。每个 Agent 的
`last_received_unix` 是本机最近一次收到有效上报的 Unix 秒数，未记录时为 null。
记录只使用配置目录下 `hook-health` 空文件的修改时间，不保存输入内容，重启后仍保留。
Windows 的转发器由三个客户端共用，macOS 和 Linux 上 Claude 直接连接 socket。
更新已有插件时，需重新安装以刷新缓存，并在 Codex 中核对新增子 Agent 事件的信任状态。

## 开发

debug 构建（desktop 与本 CLI）不带 `--config-dir` 时使用独立的开发树 `Meerkat Dev`：它是一个隔离实例，
服务名、本地 endpoint、Keychain 设备密钥与 `link.sock` 都与正式版分开，正式版的 Host 服务与 desktop 可以同时运行。
release 与 `host` profile 构建使用正式树，行为不变。

| | macOS | Windows | Linux |
|---|---|---|---|
| 实例数据 | `~/Library/Application Support/Meerkat Dev` | `%APPDATA%\Meerkat Dev` | `$XDG_CONFIG_HOME/Meerkat Dev` |
| Host 程序、实例记录、下载暂存 | `~/Library/Application Support/Meerkat Dev/host` | `%LOCALAPPDATA%\Meerkat Dev\host` | `$XDG_DATA_HOME/Meerkat Dev/host` |
| 服务注册（装成服务时） | LaunchAgent `app.meerkat.host.<key>` | 计划任务（按 key 命名） | `$XDG_CONFIG_HOME/systemd/user/meerkat-host-<key>.service` |

开发时两个终端各跑一个，各看各的日志：

```bash
cargo build-host                         # 更新转发器后执行。Windows 默认 cargo run 开发启动时也会补建缺失的 Hook
cargo run -p meerkat-host-cli -- serve   # 终端 1：前台 Host，debug 构建的日志写 stderr
cargo run                                # 终端 2：desktop
```

开发构建 desktop 先启动时显示本机 Host 不可用 / 本机 Host 服务未运行，不自动安装服务，Settings → 主机 附上终端 1 的命令；
Host 起来后约 1 秒内 desktop 自动连上（正式版同样会连上在终端里启动的 Host）。改了 Host 代码就在终端 1 Ctrl-C 再运行，desktop 自动重连。
开发树的 Host 有自己的 Host 身份、配对与项目，手机需单独配对。Windows 与 Linux 上的开发树尚未验证。

首次开启远程连接时，正式版默认监听 UDP `47615`，开发版默认监听 UDP `47616`。固定端口不可用时会报错。已有绑定端口继续按保存的值使用；显式设为 `0` 时由系统分配，纯直连配对在端口变化后需要更新。iPhone 使用对应实例的配对邀请。

两个实例还会共用以下资源。
- Agent hook：外部终端里 Claude / Codex 会话的 hook 只报告给正式版默认实例的 `link.sock`，开发 Host 收不到；
  调试 hook 时停掉正式版，用 debug 构建显式指向正式目录运行（见下）。
- 会话历史：两边读同一份 `~/.claude`、`~/.codex`，同一会话不要两边同时操作。
- 全局 Agent 插件（`meerkat-link`）：只有正式版默认实例在检查到过期时自动更新；不要在开发 desktop 的 Settings 里安装或移除集成。

debug 构建显式 `--config-dir` 指向正式目录（如 `~/Library/Application Support/Meerkat`）时，操作的就是正式默认实例；
此时 debug 构建的安装或升级会把正式服务的注册改指开发树里的程序，管理正式服务请用正式版自己的 `host/bin/meerkat-host`。
自动化测试与代理手动运行 `serve` 时仍带临时 `--config-dir` 与 `--no-login-env`。设计见
[开发构建与正式版并行设计](../docs/archive/superpowers/specs/2026-11-01-dev-tree-design.md)。

## Linux x86_64（systemd 用户服务）

desktop 不在 Linux 上运行：Linux Host 用本 CLI 安装与管理，由 macOS desktop（Settings → 主机）或 iPhone 远程配对连接。
**部分在实机验证**：2026-11-03 在 Rocky Linux 9.7 x86_64（glibc 2.34）上，Host / CLI 全部测试、clippy 与真实 systemd smoke（手动启动、enable/disable、崩溃后重启、协议停止与 OS 停止后不重启、卸载）通过（见下文 [Linux 实机检查](#linux-实机检查)）。
按发布命令在 ubuntu-22.04 中构建的文件也在该机运行通过（见上文 glibc 下限）。Lingering、断开 SSH 后常驻、开机恢复及 Linux Host 与 desktop / iOS 的完整联调仍待验收。支持范围为 x86_64。

```bash
cargo build -p meerkat-host-cli --profile host --locked   # 在 x86_64 Linux 上构建
target/host/meerkat-host install-service --auto-start on
meerkat-host start
meerkat-host pair --enable-remote    # 打印二维码与可粘贴到 desktop 的配对链接
journalctl --user -u meerkat-host
```

- 路径（遵循 XDG）：程序复制到 `$XDG_DATA_HOME/Meerkat/host/bin/`（默认 `~/.local/share`），默认实例配置在 `$XDG_CONFIG_HOME/Meerkat`（默认 `~/.config`），unit 为 `$XDG_CONFIG_HOME/systemd/user/meerkat-host.service`（隔离实例 `meerkat-host-<key>.service`）。本地 IPC 在 `$XDG_RUNTIME_DIR/meerkat-host-<uid>/<key>.sock`（目录 0700、socket 0600）；没有 `XDG_RUNTIME_DIR` 时退回 `/tmp` 下同样校验属主与权限的私有目录。
- 重启策略：`Restart=on-failure`、`RestartSec=10`，崩溃或非零退出 10 秒后重启；协议关闭（退出 0）和显式 `stop`（`systemctl --user stop`）不会被拉起。`KillMode=mixed`：停止时只向 Host 发 SIGTERM，由它在 15 秒预算内结束 Agent，`TimeoutStopSec=20` 后清理 cgroup 中剩余进程。输出进 journal，Host 日志另写在配置目录。
- 自启动即 `systemctl --user enable`（`WantedBy=default.target`）：随该用户的 systemd manager 启动，与当前启停相互独立；已安装后用 `meerkat-host auto-start on|off` 开关。
- **无人登录常驻需要部署者显式配置**：用户 manager 默认只在该用户有登录会话时运行，最后一个会话（包括 SSH）结束后 Host 随之停止。要断开 SSH 后继续运行、开机后无人登录也启动，需开启 lingering：`sudo loginctl enable-linger <user>`（polkit 允许时用户可自行 `loginctl enable-linger`）。Host 与 CLI 不调用 sudo，也不自动开启；lingering 关闭时 `status` 与 `install-service` 会提示。
- 在该用户的登录会话（SSH 或桌面终端）中运行 CLI：`systemctl --user` 依赖会话的 `XDG_RUNTIME_DIR` 连接用户 manager，`sudo -u`、未经 PAM 会话的 `su` 连接不上，也会算出不同的 endpoint。
- 环境：服务启动时读取账户登录 shell 的 `-l -i` 环境（`$SHELL`，缺省取密码库；`nologin`/`false` 改用 `/bin/sh` 读取 profile），Agent 使用其中的 PATH，另搜索 `~/.local/bin`、npm 前缀与 Homebrew on Linux。Agent CLI 须以服务账户安装并登录。
- 远程连接使用 Iroh QUIC。直连时按需在防火墙放行 Host 的 UDP 端口，也可配置 HTTPS Iroh relay。配对及候选地址规则见[通信架构](../docs/architecture/communication.md#统一远程连接)。
- Agent Hook：在 desktop 的「设置 → 主机」选中 Linux Host，进入「Agent 运行环境」安装 Claude Code、Codex 等插件或配置 Antigravity。Codex 选择「安装并信任」。新开会话后在该页检查最近事件，或运行 `meerkat-host hooks status`。卸载也在对应 Agent 卡片操作。
- Claude Code 直接连接安装时的 Host 配置目录下的 `link.sock`。Codex 从 `${XDG_CONFIG_HOME:-$HOME/.config}/Meerkat/bin/meerkat-hook` 启动转发器，需与默认 Host 使用同一用户及 XDG 配置。Antigravity 使用安装时写入的绝对路径。两者需要支持 Unix socket 的 curl 和 `/usr/bin/python3`（也可使用带 JSON::PP 的 Perl）。转发器会过滤工具输出并截断过大的工具输入。

在 Linux 上可显式运行真实 systemd smoke。测试使用独立 unit 和临时配置、安装与运行目录。

```bash
cargo test -p meerkat-host-cli --test systemd -- --ignored --nocapture
```

### Linux 实机检查

开发时在局域网的 Linux 机器上跑这些检查，不必换机器：`scripts/linux_host.sh` 经 SSH 把当前工作区
（tracked 与 untracked 文件，含未提交改动；不含 ignored 文件与 `ios/`）同步到显式指定的远端专用目录，保留远端 `target/` 增量编译，再在那里运行 cargo。
同步时打印本地 HEAD 与是否有未提交改动，结果对应到哪份代码一目了然。

```bash
export MEERKAT_LINUX_HOST=tester@linux.example
export MEERKAT_LINUX_DIR=meerkat-validation
scripts/linux_host.sh test                      # Linux CI 的那组 Host 测试；其后的参数接在 cargo 参数后，如 --test lifecycle
scripts/linux_host.sh check                     # 同 host-linux.yml：test、test-support 与两组 clippy
scripts/linux_host.sh smoke                     # 运行上述真实 systemd 检查
scripts/linux_host.sh cargo run -p meerkat-host-cli -- status
```

两个环境变量都必填。请将示例 SSH 目标替换为自己的测试机。目录名是远端 home 的单个子目录名，首次运行由脚本创建。已有的普通目录（即使为空）不能直接用作目标。每次同步和执行前都会校验目录所有者、私有权限及绑定该目录 inode 的标记。同步会替换其中的源码，保留 `target/`。
`MEERKAT_LINUX_JOBS` 控制 cargo 并行数（默认 2）。远端需要 Python 3、SSH 免密登录、用户级 rustup（stable，带 clippy）与 `gcc`。
不需要 GitHub 凭据；远端构建用 `CARGO_PROFILE_DEV_DEBUG=line-tables-only` 节省磁盘与链接内存，固定使用同步目录根 `target/`，并以 `CARGO_INCREMENTAL=0` 避免多组 feature 检查持续积累增量缓存。产物大小随依赖和检查组合增长，运行前应检查磁盘余量；旧增量缓存不会自动删除。
SSH 登录会话带 `XDG_RUNTIME_DIR`，macOS 与 CI runner 没有，这是实机能发现而 CI 发现不了的一类差异。
Smoke 覆盖 systemd 用户服务生命周期。跨设备 Iroh 连接与部署验收另见[连接验收矩阵](../tools/connectivity-validation/results/product-matrix.md)。

## Windows

Windows 已通过 Named Pipe、前台 `serve`、停止事件和 Credential Manager 测试。隔离实例已通过真实计划任务注册、CLI 启动、重启与卸载验证。桌面自动连到重启后的 Host，结束测试桌面进程后 Host 继续运行。安装包首次安装和真实登录触发仍待验证。见 [Windows 桌面端与 Host 验证记录](../docs/archive/verification/2026-11-23-windows-desktop-host.md)。

- 本地 IPC：Named Pipe `\\.\pipe\meerkat-host-<实例 key>`（key 由用户 SID 与规范化配置目录得出），帧与 UDS 相同。
  受保护 DACL 只允许当前用户 SID，`PIPE_REJECT_REMOTE_CLIENTS` 拒绝远程客户端，首个实例以 `FILE_FLAG_FIRST_PIPE_INSTANCE` 占名：
  名称已被任何进程占用（另一个 Host 或抢先占名者）时报告 endpoint 被占用，不接管；Host 校验客户端进程、client 校验服务端进程均属当前用户。
  与 desktop 只收激活指令的单向管道无关。
- 服务：当前用户计划任务 `\Meerkat Host <实例 key>`（`InteractiveToken`、`LeastPrivilege`：仅该用户登录时在其会话运行，不用 LocalSystem，注册不需管理员），
  经 `schtasks.exe` 参数数组注册；UTF-16 任务定义保存在 `%LOCALAPPDATA%\Meerkat\host\services`。
  程序安装到 `%LOCALAPPDATA%\Meerkat\host\bin\meerkat-host.exe`（安装源同目录有 `meerkat-hook.exe` 时一并安装）。
  登录自启动是只针对该用户的 LogonTrigger，默认关闭，可用 `meerkat-host auto-start on|off` 开关；任务无执行时限、无电池与空闲条件。不选 HKCU Run 值：它只管登录，desktop 自己拉起的 Host 会留在 desktop 的 Job Object 中。
  需要 Windows Service 账户或管理员安装时另写部署设计，desktop 不静默提权。
- 生命周期：Host 由任务计划程序启动，不是 desktop 的子进程、不在其 Job Object 中，退出 desktop 不结束 Host。
  显式停止先设置实例停止事件 `Local\meerkat-host-<key>-stop`，`serve` 走正常关闭（15 秒预算），20 秒内未退出才 `/End`；
  Host 的 Agent 都在 Host 自己的 kill-on-close Job 中，随 Host 结束。终端前台 `serve` 的 Ctrl+C、Ctrl+Break、关闭窗口同样触发正常关闭。
  `serve` 由计划任务启动时释放独占的控制台窗口（启动瞬间可能闪现），git、插件 CLI 等子进程不开窗口。
- 密钥：desktop 设备密钥存于 Windows Credential Manager（`app.meerkat.desktop/<account>`）；
  Host 的 `remote/host-key.pem`、relay 凭据与 `devices.json` 写入时设为只允许当前用户的受保护 DACL（对应 Unix 的 0600/0700）。
- 构建：`scripts/build_host_service.sh` 在 Git Bash 下构建 `target/host/meerkat-host.exe` 与 `meerkat-hook.exe`，不签名；
  desktop 安装包（`cargo packager -p meerkat --release --formats nsis`）包含 `meerkat.exe`、独立的 `meerkat-host.exe` 与 `meerkat-hook.exe`。
- 发布：Host 随 desktop 安装包一起分发；Windows 独立 Release 也提供 Host 与 hook。
- desktop 的随包安装 / 更新一起暂存并安装 hook；缺少 hook 时明确失败。开发文件入口仍只接收所选 Host 文件，Windows 开发建议用完整构建目录经 CLI 安装。
- 跨会话（如 SSH 登录）的 `stop --force` 找不到会话内的停止事件，直接 `/End`。

当前用户已成功注册带 LogonTrigger 的任务。运行中关闭登录自启后，系统任务移除了触发器，Host 的 run ID 保持不变。仍待验证的场景包括真实登录触发、
RestartOnFailure 是否覆盖非零退出（否则崩溃后要等下次启动或登录，协议重启的退出码 75 也不会被拉起）以及 `/End` 后是否被拉起；
浏览器下载文件的 Mark-of-the-Web 是否影响计划任务启动；
升级时通过 epoch 确认 Host 重启（任务计划程序不报告 PID），以及任务启动时控制台是否闪现。

Windows 检查（只在 Windows 上运行）：

```bash
cargo test -p meerkat-host --test local_ipc_windows
cargo test -p meerkat-host-cli --test serve_windows
cargo test -p meerkat-service-manager --test windows_platform --test task_scheduler
# 写入真实 Credential Manager 的临时条目，测试后删除
cargo test -p meerkat-client --test credentials_windows -- --ignored
```

`task_scheduler` 以假 `schtasks` 测任务 XML、参数数组、状态解析与停止顺序，在 macOS 上同样运行。

## 发布签名密钥

独立 Host 由 `host-v<version>` tag 经 `.github/workflows/host-release.yml` 发布，清单用 ed25519 签名，清单验证使用编译进去的公钥（`crates/meerkat-release/src/signature.rs` 的 `TRUSTED_KEYS`）。私钥由发布者保管，不进仓库：

1. 在仓库外生成：`cargo run -p meerkat-release --bin meerkat-release -- keygen --out <仓库外的路径>/meerkat-release`。命令把公钥以 64 位小写十六进制打印到 stdout，并写出 `.pk8`（私钥，base64）与 `.pub`。
2. 把打印的十六进制作为 `[u8; 32]` 写入 `TRUSTED_KEYS`。轮换时同步更新 `host/install.sh` 和 `host/install.ps1` 中固定的公钥（在 32 字节公钥前加 DER 前缀 `302a300506032b6570032100` 后做 Base64 编码）。两个脚本只信任当前固定的单个公钥，切换时需与稳定版清单签名保持一致。
3. 在仓库 Settings → Environments 使用 Desktop、Host 和 Relay 共用的 `release` 环境（发布 job 运行在其中），把 `.pk8` 的内容存为该环境的 secret
   `MEERKAT_RELEASE_KEY`。需要人工把关时，在该环境设 required reviewers（每次发布等待批准），部署仅允许 `desktop-v*`、`host-v*`、`relay-v*` 三类 tag，详见[发布指南](../docs/releasing.md#shared-release-signing)。
4. 用独立可信渠道提供公钥或含该公钥的验证工具。妥善离线备份私钥，清理用于配置 Secret 的临时副本。

发布 workflow 在普通构建 job 读取各平台 Host binary 的版本、协议 revision 和 build ID。签名 job 使用对应 tag、提交和 revision 生成清单，签名后以源码内置公钥执行 `meerkat-release verify`，校验签名、文件名、大小和 SHA-256，再上传 Host、清单和签名。公钥尚未配置或私钥不匹配都会阻止发布。

### 离线验证 Linux 下载

从独立信任的项目源码（已固定正式公钥）构建验证工具，或从受信任环境复制已构建的工具。在源码根目录执行 `cargo build --locked -p meerkat-release --bin meerkat-release`，将 `target/debug/meerkat-release` 放入 PATH。首次编译可能需要下载依赖；验签本身可完全离线。

将对应版本的 Linux binary、`meerkat-host-manifest.json` 与 `meerkat-host-manifest.json.sig` 放在同一目录，保留发行文件名。以下为首版文件名：

```sh
meerkat-release verify meerkat-host-manifest.json meerkat-host-0.1.0-x86_64-unknown-linux-gnu
```

命令成功才可改名或执行 binary。也可通过 `verify --public-key /trusted/meerkat-release.pub <manifest> <asset>` 使用经独立渠道核实的 32 字节原始 Ed25519 公钥。验证工具和可信公钥均须在执行下载文件前准备好。

## 验证

```bash
cargo test -p meerkat-host-cli -p meerkat-service-manager
python3 -m unittest discover -s scripts/tests -p test_build_host_service.py
# 显式运行真实 launchd smoke：唯一隔离 label、临时 HOME/配置/安装目录，无真实 Agent 请求。
cargo test -p meerkat-host-cli --test launchagent -- --ignored --nocapture
```

真实 launchd smoke 验证手动启动、登录 plist 开关、异常重启、协议/OS 显式停止和清理。
测试的登录 plist 位于临时目录；**真实退出并重新登录后的恢复必须另行实测**，不能由此测试代替。
原生 UI 验收使用仓库 `verify-native` skill；运行前将 `target/host/meerkat-host` 复制到 diagnostics binary 同目录。
自检使用只读 fake Codex app-server 与 Claude 历史 fixture，不调用真实 Agent；验收后恢复正常 release binary。
各平台的服务注册、启动方式与验证范围见上文的平台说明。
