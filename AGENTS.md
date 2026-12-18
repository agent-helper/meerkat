# Meerkat

Rust + GPUI Kit 桌面伴侣，原生托盘使用 tray-icon/muda，无 WebView。
支持目标为 macOS 与 Windows；目前主要在 macOS 验证。回复可使用中文，技术术语保留英文。

**当前支持的 Agent** 包括 Claude Code、Codex 和 Google Antigravity（通过 `agy acp`）。具体能力取决于各自的 runtime。
新增 Agent 时，须在同一改动中同步更新本清单、[英文 README](README.md) 和[中文 README](README.zh-CN.md)。对外介绍中枚举 Agent 时，中文以“等”收尾，英文用“& more”或“and other agents”。

单仓包含：desktop 在 `desktop/`（本文件其余条目针对 desktop 与 Host），Host 服务程序与管理 CLI 在 `host/`，自部署连接服务在 `connectivity-server/`，iOS 在 `ios/`（专属约定见 `ios/AGENTS.md`）。
根目录是 Cargo virtual workspace（members、共用依赖与 profiles），顶层目录是产品；
`crates/` 放被产品共用的 lib。Host（会话、adapters、history、远程入口与 `/v1` 协议）在 `crates/meerkat-host`，由 `host/` 的 `meerkat-host` 运行；desktop 不依赖它，经 `meerkat-client` 以协议访问。

- 原生托盘必须在主线程事件循环中创建与更新。托盘为静态图标，不换帧、不安排动画唤醒。
- 桌面隐藏或桌面动画停止后，不要通过轮询保持 UI 唤醒。
- 桌面性能排查须区分持续重绘与单帧成本；先记录实际运行的 binary、profile 和 package overrides。根 Cargo.toml 的 GPUI / taffy 开发构建优化须保留，改依赖名时同步检查。侧栏动画、标签切换与窗口拖拽应组合复测，不能仅以关闭动画后的改善判断根因，见 [Windows 卡顿调优记录](docs/archive/verification/2026-11-16-windows-tab-drag-performance.md)。
- 窗口移动/缩放等高频配置 Action 不应触发无关会话同步或 workspace 快照；循环动画应限制更新范围，并验证隐藏和 reduced-motion 行为。
- GPUI 中可随历史增长的列表必须虚拟化（使用 VirtualList），只为可见行计算时间、图标和文本排版；键盘选择跳到屏幕外时仍须滚入视野。导航和绘制共用筛选/排序结果，关联项目等批量查找先建索引，避免逐行线性扫描。性能回归用大量会话检查实际布局行数及跨屏键盘导航，不用少量样本或机器相关的耗时阈值代替。
- 配置采用原子保存，错误显式展示（读取失败时提示路径并可选择重置为默认配置或退出）；原生验证使用 `--config-dir` 隔离用户配置。
- 正常构建不启用 `diagnostics`。该 feature 仅供原生自动验证；它的构建会覆盖 `target/release/meerkat`，
  `cargo packager` 的 `before-packaging-command`（`scripts/build_desktop.sh`）会构建 Host 并重新构建正常 desktop binary，不要去掉；Win/Mac 安装包携带独立 Host，Windows 另含 hook。
- 原生验证（verify-native skill）只在用户要求时运行。裸 binary 降级 `Accessory` 时 Dock 会短暂显示终端样式的 exec 图标，打包的 `.app` 显示狐獴图标，属正常。
- 退出前须等 Dock 移除刚隐藏的 tile（`macos::exit_delay`），否则 Dock 残留一个“运行中”的幽灵图标；不要去掉这段等待。
- 桌面精灵素材为 `desktop/assets/desktop-sentry/sentry-atlas.png`：横向 25 帧、每帧 256×256 RGBA，显示为 128 logical points。
  历史占位素材与未采用的图标位于 `desktop/assets/archive/`，仅本地保留并由 Git 忽略；清单见该目录 README。
  当前素材及其重建源文件继续纳入 Git；`meerkat-icon-sentry-soft-fur.png` 用于非 macOS 平台，不要移入归档。
- 托盘共用设置「桌面宠物」的 GPUI Kit PawPrint SVG。App icon 与 Agent 图标（`desktop/assets/agents/`，`scripts/make_agent_icons.py` 从 `source/` 官方原图生成）由脚本生成，
  不要手改 PNG / `.icns` / `.ico` / `.res`：修改对应的生成脚本后，
  用 `uv run --with pillow python3 scripts/<script>.py` 重新生成（系统 python3 没有 Pillow）。
- Desktop 使用 GPUI Kit 图标时写成 `IconName::Variant`（可带完整模块路径），保留类型名以便标准测试发现引用。默认资源以外的图标须在 `desktop/src/gpui_dev.rs` 的 `WorkspaceIcons` 中注册。快速检查用 `cargo test -p meerkat --bin meerkat workspace_icons_are_available_to_the_svg_renderer`，会扫描 `desktop/src` 并通过实际资源加载器解析 SVG。
- 新增业务状态应通过 State/Action 接入，不要耦合到具体 UI 控件。
- 提交前按 [贡献指南](CONTRIBUTING.md) 检查改动。合并到主分支前，先将功能分支 rebase 到最新的 `main`，再用 `git merge --ff-only` 快进合并。通过 GitHub 合并 PR 时使用 Rebase and merge，保持线性历史。
- Commit 使用 Conventional Commits，描述使用英文，例如 `feat(tray): add tray status tooltip`。iOS 的提交用 scope `ios`，连接服务用 `relay`，跨端用 `monorepo` 或 `protocol`；所有端统一使用英文描述。
- 项目 skills 只在 `.agents/skills/` 维护；`.claude/skills/` 下是指向它们的符号链接，供 Claude Code 读取，新增 skill 时一并加链接。
  SKILL.md 写成两边通用：参数写“原样追加到命令末尾”而不用 `$ARGUMENTS`，不点名某一方的工具名；只许手动调用时，
  frontmatter 写 `disable-model-invocation: true`（Claude），同目录 `agents/openai.yaml` 写 `policy.allow_implicit_invocation: false`（Codex）。

## Host 与 Desktop 架构

- **Host 服务与随包分发**：`host/`（package `meerkat-host-cli`，bin `meerkat-host`，Windows 另含 hook 转发程序 `meerkat-hook`）提供前台 `serve`（实例锁、本地 IPC、`link.sock`、信号与维护 lease 触发的显式关闭）和 status / pair / devices / install-service / uninstall-service / start / stop / restart / upgrade。desktop 是本机 Host 服务的 client，不在进程内运行 Host、不持有 `host.lock`（只持有自己的 `instance.lock`），Host worker 经本地 IPC 连接 `--config-dir` 对应的实例（默认目录即默认实例，其余为隔离实例）。Win/Mac desktop 随包携带独立 Host executable（Windows 另带 `meerkat-hook.exe`）；正式版首次使用且启用本机 Host 时自动复制到稳定用户数据目录、注册并启动，成功连接后原子保存 `local_host_prepared`。已有正常 Host 复用，曾准备成功后丢失则显示“本机 Host 不可用 / 修复并启动 Host”。配置不存在加载默认值，空 / 损坏 / 不可读配置保留错误且禁止自动安装；debug / diagnostics 与仅用远程 Host 不自动安装，自动准备每次启动至多尝试一次。正常 release 的本机 Host 只取随包文件，不在线下载，也不提供任意文件入口；debug / diagnostics 保留 `MEERKAT_HOST_SOURCE` 和从文件更新入口。独立 Host CLI 由 `host-v*` 发布，包含 Linux x86_64、macOS arm64、Windows x64、Windows hook 与签名清单。
- **服务启停、更新与开发树**：只用本机 Host 且未连上时，对话窗口在欢迎页说明原因并给出操作，其余在 Settings → 主机，安装与启动经 service manager（macOS LaunchAgent，Windows 当前用户计划任务）。已安装但未运行的 Host 按设置 → 通用 → 本机 Host 的“启动 Meerkat 时启动本机 Host”拉起；退出只断开连接，服务继续运行，除非开启“退出 Meerkat 时停止本机 Host”。`scripts/build_host_service.sh` 只构建并签名 Host（独立 `host` profile；`--out` 供 Host 发布 workflow 产出资产）。debug 构建（desktop 与 Host CLI）不带 `--config-dir` 时使用开发树 `Meerkat Dev`（数据在 `<config>/Meerkat Dev`，Host 程序与服务定义在 `<data>/Meerkat Dev/host`），不碰正式版目录、服务注册与设备密钥，可与正式版并行运行；开发时双终端分别运行 `cargo run -p meerkat-host-cli -- serve` 与 `cargo run`，Host 出现后 desktop 自动连接；显式 `--config-dir` 指向正式目录时即操作正式默认实例，只在用户要求时这样做（见 [开发构建与正式版并行设计](docs/archive/superpowers/specs/2026-11-01-dev-tree-design.md) 与 [Host README](host/README.md#开发)）。只有正式版默认实例自动更新全局 Agent 插件。正式版连接本机 Host 后检查随包版本并提供显式更新（相同程序不更新，不降级）；启动发现待更新后弹窗提示，按随包 SHA-256 记入 `host_update_notices_seen`，跨重启只提醒一次；运行任务阻止普通升级，可经主窗口全局层二次确认“中止任务并更新”。debug 构建不自动检查（`ReleaseEnv::check_at_startup`），手动“检查随包版本”可用；原生验证的 diagnostics 自检将 Host 作为子进程运行、不装服务（见 `.agents/skills/verify-native`）。
- **多主机连接与远程控制**：远程 Host 在 Settings → 主机用配对链接配对，记录（不含密钥）存于 desktop config，设备密钥存于 macOS Keychain / Windows Credential Manager（临时凭据读写与并发创建设备密钥已实测）；配对记录存地址与可选 HTTPS relay，直连、打洞和中继由 Iroh 处理，界面标出实际路由，改地址即保存并重连。slot 以认证后的 HostId 为键，同一 Host 经 IPC 与网络只算一个；所用的全部 Host 同时连接，一个 Host 离线不阻塞其他。会话、草稿、通知、项目操作均带 HostId；远程 Host 的路径不调用本机打开/选择文件 API。设置侧栏主机分“主机”（这台电脑）与“远程主机”两组，主机菜单互斥展开，默认展开本机，依次为概览（“服务”与“文件夹”，含 `HostIdentity.config_dir` 及“登录后启动 Host 服务”）/ 远程控制（远程主机的开关置灰为开，设备列表首行是“这台电脑”）/ Agent 运行环境 / 用量 / Worktree；页头右侧为连接操作（断开 / 连接），远程主机另有 ⋯ 菜单（编辑连接… / 移除主机…）。
- **桌面工作区、标签分屏与通知**：
  - 侧栏（会话历史，默认不显示，设置 → 通用 → 显示侧边栏打开）支持工作区管理（跨主机项目关联）与本机项目文件浏览/预览；按主机切换（“全部主机”按 Host → 项目分组），⌘K 搜索侧栏（侧栏隐藏时打开搜索中心“历史”），⌘P 搜索中心分“最近 / 历史”两页（Tab 切换）。
  - 会话在标题栏标签中打开（单击预览、双击固定，跨主机/项目自动分组；默认开启“启动时恢复上次会话”），支持左右/上下多 pane 分屏、拖拽拆分与合并、⌘1–⌘9 / ⌘T / ⌘⇧T / ⌃Tab / ⌘W / ⌘⌥+方向键 / ⌃⌘+方向键导航。标题栏左上角 ☰ 为通用菜单。
  - 标题栏最右（Windows 在窗口按钮左侧）为 Mission Control（⌘⇧M / Ctrl+Shift+M 开关，Esc 返回），铺满内容区展示各标签卡片与标签外待处理/刚完成会话，支持键盘导航与“忽略全部”；当前标签已上屏的 pane 直接以高亮边框/跑马灯或绿线淡出提醒，未上屏会话弹顶部卡片（Mission Control 打开时不弹）。presence 线上的 `notifications_open` 字段表示 Mission Control 是否打开。
  - 系统通知：设置 → 通知提供“系统通知”（默认开）、“通知声音”（默认关）与权限入口；macOS 打包版（`.app`）已接入 `UNUserNotificationCenter`，为未显示在当前 pane 的待审批、待回答、完成和失败事件发送系统通知（开启声音时仅等待处理事件发声）；Windows 通过 WinRT Toast 发送同类通知，共用会话筛选、文案与声音规则。外部会话通知只作提醒；仅标记为 Meerkat 自有的通知卡片可打开会话。
  - Hey Buddy 硬件伴侣：macOS 与 Windows 桌面内置 BLE Bridge（`desktop/src/buddy.rs`、`buddy_protocol.rs`），汇总多 Host 会话状态并支持设备审批（Windows 尚待实机验证）。
  - Windows 本地 IPC（Named Pipe）与前台 Host 的停止和实例释放已实测；已实测带登录触发器的计划任务注册、启停和重启后桌面自动重连，真实登录触发仍待验证。见 [Windows 验证记录](docs/archive/verification/2026-11-23-windows-desktop-host.md)与 [Host README](host/README.md#windows)。设计见 [Host 服务化设计](docs/archive/superpowers/specs/2026-10-31-host-cli-execution-design.md)。
- **云账号与自部署边界**：开源版与公有云共用本仓同一套客户端代码（Desktop `desktop/src/cloud_account.rs` & `gpui_dev/cloud_account.rs`、Host `crates/meerkat-host/src/remote/cloud_claim.rs` & CLI `claim-endpoint`/`sign-claim`、iOS `CloudAccount` / `CloudAccountAPI` / `AppleAuthorization` / `WeChatAuthorization`）；服务端与同域 Web 前端独立维护在 `meerkat-cloud`。云账号入口默认关闭：Desktop 仅在编译期配置有效 HTTPS `MEERKAT_ACCOUNT_ORIGIN` 时显示入口，iOS 仅在配置 `MEERKAT_ACCOUNT_ORIGIN` 时显示设置项（微信 SDK 与 Sign in with Apple 默认关闭，由 `MEERKAT_WECHAT_ENABLED` / `MEERKAT_APPLE_SIGN_IN_ENABLED` 按需开启）。未配置时不得发起云端请求、不得引入私有依赖或额外 entitlements，且云账号退出/注销不得影响自托管 Host 的配对与连接。
- **架构边界与测试约束**：
  - `meerkat-host` 不依赖 GUI 库（`gpui-kit`、`gpui`、`tray-icon`、`muda`、`arboard`、`objc2-app-kit` 等），可用 Foundation 等非 GUI 系统 API。
  - Host 不读命令行参数、不初始化全局 logger（只用 `log` 宏）、不调用 `std::process::exit`、不持有单实例锁；这些属于包装它的 bin。
  - 手机请求与 catalog 发布不能依赖 UI 线程或 UI 帧；不为让桌面读到 Host 数据而引入轮询唤醒。
  - 本机业务走 UDS / Named Pipe，远程走 Iroh QUIC 直连 / 中继；不把 Host 内部类型作为 wire 契约。客户端退出不停止 Host。
  - Linux x86_64：desktop 不支持 Linux，Host 由 CLI 安装为 systemd 用户服务（`systemctl --user`，unit 在 `$XDG_CONFIG_HOME/systemd/user`，`Restart=on-failure`），从 macOS desktop / iOS 远程配对；不调用 sudo、不自动开启 lingering（见 `host/README.md`）。Host 测试、clippy 与真实 systemd smoke 已在 Rocky 9 x86_64 通过，lingering、开机恢复与 desktop / iOS 联调尚未验证。改 Linux 相关代码后用 `scripts/linux_host.sh check` / `smoke` 在局域网 Linux 机器上检查；另见 `.github/workflows/host-linux.yml`，本机也可对 `x86_64-unknown-linux-gnu` 做交叉 clippy，编译通过不等于 Linux 行为已验证。
  - desktop 与 CLI 直接复用 `meerkat-service-manager` 管理安装/启停/自启动，不解析 CLI stdout；Host 业务配置经协议由 Host 校验并原子保存，不由 UI 直接改文件后重启。默认实例与身份按用户共享，隔离实例必须显式配置。
  - `meerkat-link`（Claude 插件）开发阶段版本固定 `0.1.0`，改 mod 不递增 `plugin.json` 与 `integrations::CLAUDE_VERSION`。Claude Code 按版本目录缓存插件，改完须手动重装（`claude plugin uninstall meerkat-link@meerkat`，删 `~/.claude/plugins/cache/meerkat/meerkat-link/`，再从 Settings 安装）；调试用 `--plugin-dir`。正式发布后恢复递增。
  - 测 Host 模块（`agent_history`、`remote`、`adapters` 等）的集成测试放 `crates/meerkat-host/tests/`，经真实 `serve` 子进程的放 `host/tests/`（`support` 提供隔离 HOME/TMPDIR 与代跑 `serve` 的测试 backend）。
  - `desktop/tests/` 只能测 `desktop/src/lib.rs` 导出的模块（`animation`、`buddy_protocol`、`config`、`custom_sprite`、`instance`、`jump`、`logging`、`positions`）；`state`、`gpui_dev`、`ui_support`、`drafts`、`tray`、`macos` 等在 `desktop/src/main.rs` 里声明，属于 bin，测试写在模块内 `#[cfg(test)]`。Host 命令须带 `-p meerkat-host`；`fake-runtime` 测试 binary 需 `--features test-support`。

## 检查

desktop 与 Host：`cargo fmt --all --check`、`cargo test -p meerkat -p meerkat-host -p meerkat-protocol -p meerkat-presentation -p meerkat-service-manager -p meerkat-client -p meerkat-release`、`cargo clippy -p meerkat -p meerkat-host -p meerkat-protocol -p meerkat-presentation -p meerkat-service-manager -p meerkat-client -p meerkat-release --all-targets -- -D warnings`。
协议本地 framing 的可选 feature 另跑 `cargo test -p meerkat-protocol --features ipc` 和 `cargo clippy -p meerkat-protocol --features ipc --all-targets -- -D warnings`。
`diagnostics` 下的代码与测试正常构建不编译，另跑 `cargo clippy -p meerkat --features diagnostics --all-targets -- -D warnings`。
Host CLI：`cargo test -p meerkat-host-cli`、`cargo clippy -p meerkat-host-cli --all-targets -- -D warnings`；分发构建用 `cargo build -p meerkat-host-cli --profile host`（继承 release、`panic = "unwind"`），不用 desktop 的 release profile。其测试只用临时 HOME / TMPDIR / `--config-dir`、假或代跑 `serve` 的测试 backend，不运行 `launchctl`、不碰用户默认实例；代理手动运行 `serve` 做验证时同样带临时 `--config-dir` 与 `--no-login-env`（日常开发的 `cargo run -p meerkat-host-cli -- serve` 用开发树，见上）。
根目录是 virtual workspace，`default-members` 为 desktop、`meerkat-host`、`meerkat-protocol`、`meerkat-presentation`、`meerkat-service-manager`、`meerkat-client` 与 `meerkat-release`：不带 `-p` 的 `cargo run`（启动 desktop）、`build`、`test`、`clippy`、`packager` 都作用于这些成员；Host CLI、连接服务等其余成员用 `--workspace` 或 `-p`。
手机↔Host 协议定义在 `proto/meerkat/v1/`（`/v1` protobuf，约定见 `crates/meerkat-host/src/protocol/README.md`），生成代码提交入库（Rust `crates/meerkat-protocol/src/gen/`，Swift `ios/MeerkatKit/Sources/MeerkatKit/Protocol/Generated/`）：改 `.proto` 后运行 `scripts/gen_proto.sh`，再用 `scripts/check_proto.sh` 检查 lint 与生成代码一致；改了 `proto/` 时这是必跑检查。
改动文档后运行 `python3 scripts/check_doc_links.py`：仓库内相对链接必须有效，且不能指向仓库外。
打包：`cargo packager --release`（cargo-packager 0.11.8，配置见 `desktop/Cargo.toml` 的 `[package.metadata.packager]`，产物在根目录 `dist/`）。

## 单仓

跨端规范在 `docs/architecture/` 与 `docs/protocol/`，索引见 `docs/architecture/README.md`。

- 连接服务检查：`cargo test -p meerkat-connectivity-server`、`cargo clippy -p meerkat-connectivity-server --all-targets -- -D warnings`。
  构建用 `cargo build -p meerkat-connectivity-server --profile relay`（unwind），不用 release profile（那是 desktop 的 `panic = "abort"`）。
- 全量检查：`cargo fmt --all --check`、`cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings`。
- iOS 检查：见 `ios/AGENTS.md` 与 `ios/README.md`。
