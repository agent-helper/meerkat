# 开发构建与正式版并行设计

日期：2026-11-01。状态：用户已确认。标为“工程选择”的是实施建议，实施者可在不改变行为的前提下调整。

本文修改 [Host 独立分发与 desktop 管理设计](2026-11-01-host-distribution-design.md) 中“debug 构建默认不对用户默认实例安装或启动服务，除非显式 opt-in（`MEERKAT_DEV_DEFAULT_HOST=1`）”一条（见文末“替代的旧决定”）。服务模型、安装布局、升级编排与协议不变。

## 意图

开发 Meerkat 的机器也是日常使用 Meerkat 的机器。现在 debug 构建与正式版共用同一套目录：`cargo run` 的 desktop 连的是用户真实的 Host 服务，按 Settings 操作会把 `target/debug` 的程序装进正式版的 `host/bin/`，单实例锁也让 debug desktop 与正式版 desktop 不能同时开。开发 Host 时还得先把正式 Host 停掉或替换掉。

目标是让 debug 构建自成一套：开发时在两个终端里分别前台运行 Host 与 desktop，各看各的日志；正式版的 Host 服务与 desktop 照常运行，两边互不影响。

## 决定（用户确认）

1. 开发时 Host 与 desktop 各自前台运行，各用一个终端看日志；不需要把两者合成一条命令或一个脚本。
2. 开发构建与正式版互相回避，本机可以同时运行；为此开发构建使用自己的一份数据（Host 身份、配对、项目与正式版分开），用户接受这份差异。
3. 开发目录放在系统推荐的应用数据位置，与正式版并排：macOS `~/Library/Application Support/`，Windows `%APPDATA%` / `%LOCALAPPDATA%`（与 creative-resolve-app 的 Tauri 目录一致）。
4. desktop 先于 Host 启动时，提示与正式版相同（本机没有 Host / Host 未运行），开发构建可在提示中附上启动 Host 的命令。

## 目标、非目标、反目标

目标：不带参数的 `cargo run -p meerkat-host-cli -- serve` 与 `cargo run` 互相连上，且不读写正式版的任何目录、服务注册或凭据；正式版 Host 服务与 desktop 同时运行时两边都正常；desktop 先启动、Host 后启动时自动连上。

非目标：一条命令同时启动两者；开发 Host 接收外部终端里 Agent 会话的 hook 报告（见“共用资源”）；dev desktop 的托盘或窗口标出“开发版”；迁移当前机器上已装的服务。

反目标：开发构建在不显式指定的情况下修改正式版的程序、服务注册、Keychain 设备密钥或全局 Agent 插件；为开发便利改变 release 构建的任何行为。

## 设计

### 开发树

构建模式决定一套目录（下称“树”）：debug 构建（`debug_assertions`）用开发树，release 与 `host` profile 构建用正式树。开发树与正式树结构相同，只是顶层目录名为 `Meerkat Dev`（工程选择）：

| | 正式树 | 开发树 |
|---|---|---|
| 不带 `--config-dir` 时的实例目录 | `<config>/Meerkat` | `<config>/Meerkat Dev` |
| 安装根（Host 程序、实例记录、服务定义、下载暂存） | `<data>/Meerkat/host` | `<data>/Meerkat Dev/host` |

`<config>` 是 `dirs::config_dir()`（macOS `~/Library/Application Support`，Windows `%APPDATA%`，Linux `$XDG_CONFIG_HOME`），`<data>` 是现有安装根所用的目录（macOS `~/Library/Application Support`，Windows `%LOCALAPPDATA%`，Linux `$XDG_DATA_HOME`）。

开发树的实例目录是一个隔离实例（`is_default = false`），不是开发树自己的“默认实例”。于是现有按实例区分的东西自动分开，不需要为开发树另起名字：

- 服务名：LaunchAgent `app.meerkat.host.<key>`、systemd `meerkat-host-<key>.service`、计划任务按 key 区分；
- 本地 IPC endpoint 与 `host.lock`：按 key；
- desktop 的设备密钥：Keychain / Credential Manager 账户 `device-key:<config_dir>`，不碰正式版的 `device-key`；
- `link.sock`：隔离实例不接管默认实例的 link。

安装根按树分开，是因为 Host 程序目录 `host/bin/` 由同一安装根的所有实例共用：开发树若用正式安装根，安装开发实例的服务会替换正式版正在用的程序。

工程选择：树的判断集中在 `meerkat-service-manager` 一处（例如 `InstanceSpec` 提供“本构建不带 `--config-dir` 时的实例”，`InstallRoot::default_root()` 按树返回），desktop 与 Host CLI 都经它取得，不各自判断 `debug_assertions`。`InstanceSpec::default_instance()` 仍指正式版默认实例，`select` 的语义不变。

### 显式 `--config-dir`

`--config-dir` 照旧选择实例。debug 构建显式指定正式版目录（`<config>/Meerkat`）时，它仍是正式版默认实例（`is_default = true`），这是有意保留的入口：`host/tests` 用它在临时 HOME 里测默认实例的 `serve` 行为，开发者也可借此用 debug 构建排查真实实例。这属于显式操作；文档写明：此时 debug 构建的服务管理仍用开发树的安装根，安装或升级会把正式版的服务注册改指开发树里的程序，管理正式版服务请用正式版自己的 `host/bin/meerkat-host`。

### desktop 单实例锁

现在 desktop 不论 `--config-dir` 为何都在正式目录持锁。改为：所选实例是正式版默认实例时在正式目录持锁（与现在相同），否则在本构建不带参数时的实例目录持锁。release 构建行为不变；debug 构建默认在 `Meerkat Dev` 持锁，因此能与正式版 desktop 同时运行，重复启动 debug desktop 仍激活已运行的那个。debug desktop 显式指向正式目录时与正式版 desktop 互斥，避免两个 desktop 同写一份 `settings.json`。

### desktop 的本机 Host

开发树里 debug desktop 的本机 Host 流程与正式版相同：

- 连接；未安装报“本机尚未安装 Host”，已安装未运行时按“启动 Meerkat 时启动本机 Host”启动开发树的服务；
- Settings → 主机 的在线安装、从文件安装、更新、启停与登录自启都可用，作用于开发树（“从文件安装”默认目录仍为 `dev_source()`，即 `target/debug/`）；
- 删除 `SetupEnv::allow_start_default` 与 `MEERKAT_DEV_DEFAULT_HOST`：debug desktop 不带参数时的实例不再是正式版默认实例，这道闸没有要保护的对象了。debug 构建启动时不查 GitHub 更新（`check_at_startup`）保持不变。

开发构建在“本机尚未安装 Host”与“本机 Host 服务未运行”提示后附一行启动命令：`cargo run -p meerkat-host-cli -- serve`；desktop 用了非默认的 `--config-dir` 时命令带上同一个 `--config-dir`。至少在 Settings → 主机 的本机状态处显示，命令可选中复制；其他显示同一状态文字的地方是否附带由实施者决定。release 构建不显示这一行。

### 等待 Host 出现

本机 Host 处于“未安装”或“未运行”时，desktop worker 在后台定时尝试连接本实例的 endpoint（工程选择：间隔约 1 秒，不超过 2 秒），连上即按已连接处理（`Ready`，`installed` 与 `started` 为 false），与 Host 由 CLI 或前台 `serve` 启动后已有的“以别的方式启动”处理一致。正式版同样受益（例如用户在终端执行 `meerkat-host start`）。尝试连接只在 worker runtime 的定时器上进行，失败不发事件、不唤醒 UI；用户在 Settings 发起安装、启动等操作期间暂停，操作结束后按结果决定是否继续等待；“仅使用远程 Host”时不等待。

### Host CLI

`meerkat-host` 不带 `--config-dir` 时用本构建的实例：`cargo run -p meerkat-host-cli -- serve` 即在前台以开发树实例运行（debug 构建日志本来就写 stderr），`status`、`pair`、`install-service` 等同理作用于开发树。改了 Host 代码后在该终端 Ctrl-C 再运行；desktop 已有的重连会连上新的 Host。

### 共用资源

两棵树仍共用以下资源，文档写明：

- 远程端口：Host 在 47615–47622 中取空闲端口，正式版占用后开发 Host 取下一个；手机在局域网发现中会看到两台 Host，开发 Host 需单独配对。
- Agent hook：外部终端中 Claude / Codex 会话的 hook 只报告给正式版默认实例的 `link.sock`（`meerkat-link` 的路径固定），开发 Host 收不到。调试 hook 相关功能时需停掉正式版，用 debug 构建显式指向正式目录运行（见“显式 `--config-dir`”）。
- Agent 会话历史：两边读同一份 `~/.claude`、`~/.codex`；同一会话不要两边同时操作。
- 全局 Agent 插件（`meerkat-link`）：Host 启动时检查到插件版本落后会自动更新，插件注册是全局的。改为只有正式版默认实例（`is_default`）自动更新，隔离实例只检查不自动更新（工程选择，同样适用于 release 的隔离实例，与“隔离实例不接管默认实例的 link”一致）。用户在开发 desktop 的 Settings 里手动安装或移除集成仍会改动全局插件，文档提示不要这样做。

### 文档

同步 `AGENTS.md`（Host crate 段落中 debug 构建与 `MEERKAT_DEV_DEFAULT_HOST` 的描述、“检查”一节手动运行 `serve` 的说明）、`host/README.md`（开发流程）、`docs/architecture/desktop-client-migration.md`、分发设计第 153、189 行，以及引用这些规则的 skill（如 `.claude/skills/verify-native`，diagnostics 自检自带临时安装根，行为不变）。

## 替代的旧决定

- 分发设计：“debug 构建默认不对用户默认实例安装或启动服务，除非显式 opt-in”与“debug 构建未显式 opt-in 时不触碰用户默认实例”。新做法是 debug 构建默认根本不在正式树里，不需要 opt-in。
- `AGENTS.md`：“debug 构建的 `cargo run` 启动时不会拉起默认实例，除非设置 `MEERKAT_DEV_DEFAULT_HOST=1`”。

## 验证与未验证

- 单元与集成测试照旧使用临时 HOME / TMPDIR / `--config-dir`；新增覆盖：树的目录选择、单实例锁位置、等待 Host 出现后连上、隔离实例不自动更新插件、debug 提示中的命令。`default_instance_keeps_existing_meerkat_directories` 一类断言改为按构建模式区分。
- macOS 手动验证：正式版 Host 服务运行时，两个终端分别 `cargo run -p meerkat-host-cli -- serve` 与 `cargo run`，确认 dev desktop 连上的是开发 Host（Host ID 不同）、正式版服务 pid 不变、`~/Library/Application Support/Meerkat/host/` 无改动。
- Windows 与 Linux 只做交叉 clippy，尚未在 Windows / Linux 上验证。

## 当前机器

本机正式树里目前装着一份 debug 构建的 Host（`Meerkat/host/bin/meerkat-host`，来源 desktop），作为正式版默认实例运行。本设计不迁移它：它继续运行，日后由正式发布的 Host 经“在线安装/更新”替换。

## 留给实施者

树判断的具体 API 形状；等待连接的间隔与退避；提示命令的展示控件；测试的组织方式。
