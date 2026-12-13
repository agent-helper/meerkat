# Runtime discovery

Codex 与 Claude 均复用系统已安装的 CLI 或 desktop 提供的 CLI engine；Host 启动并监督自己的进程，不接管已有会话。

Settings 检测选择顺序：设置了自定义绝对 executable 路径时只用它；否则独立安装的 CLI 优先（PATH，与终端找到的一致 → 常见安装目录），其次是上次自动发现的缓存路径（仅当它是已不在上述目录中的独立 CLI），最后才是 desktop App 内置的 CLI。缓存的若是 App 内置 CLI，只在 App 候选中按原顺序参与，装了独立 CLI 后自动换回独立版本。自定义路径错误直接返回，不静默回退。macOS 支持 Homebrew、用户 .local/bin、npm prefix，以及 /Applications、~/Applications 下的 Codex / ChatGPT / Claude 候选；Claude Desktop 在 `~/Library/Application Support/Claude/claude-code/<版本>/` 下的 engine（`claude` 或 `<hash>/claude.app/Contents/MacOS/claude`）按版本号从新到旧作为候选。Desktop 私有布局变化时可使用自定义 executable 路径。Linux 没有 desktop App 候选，另搜索 Homebrew on Linux（`/home/linuxbrew/.linuxbrew/bin`、`~/.linuxbrew/bin`）；作为 systemd 用户服务时读取的登录 shell 取 `$SHELL`，缺省取密码库，`nologin`/`false` 改用 `/bin/sh` 读取 profile（尚未在 Linux 实机验证）。

Windows 支持用户 `.local/bin`、APPDATA/LOCALAPPDATA 下的 npm 目录及 NPM_CONFIG_PREFIX；npm 安装查找原生 Claude executable、Codex vendor executable（含独立平台包），不执行 `.cmd` shim。Codex 桌面引擎额外搜索 `%LOCALAPPDATA%/OpenAI/Codex/bin/codex.exe` 及其直接版本子目录，即使 GUI PATH 未包含引擎也可发现。版本目录可能是 hash，按目录修改时间优先探测，缺失或不可运行的候选继续回退；最终仍通过 `--version` 校验。未覆盖的 Windows Store 私有安装布局可使用自定义路径。

Settings 的 Agent runtimes 区域每个 Agent 一张卡片，分别配置两个路径，留空或 Use automatic 恢复自动发现；Detect runtimes 在后台探测并显示路径、来源、版本与失败原因。手动路径 runtime_paths 与自动发现缓存 runtime_cache 分开，通过 State/Action 和 Config 原子保存；旧配置默认自动发现。启动时在后台按上述顺序探测一次并更新缓存；全部失败则清除自动缓存并显示错误。手动路径失败直接显示错误，保留手动设置，不回退缓存或其他候选。版本号只保存在内存，每次探测刷新。用户仍可手动触发检测，不定时轮询。

每个版本探测只执行 --version，限制输出、超时并清理进程。版本成功不表示协议兼容：两个 adapter 的 connect_installed 在每次启动前重新发现，随后走各自初始化握手；低层 connect(CliOptions, ...) 仍支持显式配置。调用方继续显式提供 cwd 和配置目录，原生验证应使用隔离目录。不下载、更新 runtime，不读取或复制认证文件。启动环境取自登录 shell 环境（`login_env`，启动时捕获，失败退回 meerkat 进程环境），与终端中运行一致，不再只透传白名单键，也不落盘；PATH 与 npm prefix 同样读自该环境。SDK 掌管的保留键会被剔除（Claude：`CLAUDE_CONFIG_DIR`、`CLAUDE_CODE_ENTRYPOINT`、`CLAUDE_CODE_SDK_READS_SESSION_STATE`；Codex：`CODEX_HOME`）；`CLAUDE_CODE_ENTRYPOINT` 不设，CLI 把会话记为 `sdk-cli`，Claude 的交互 `/resume` 不列出这类会话，继承自父 Claude 进程的会话标记（`CLAUDECODE`、`CLAUDE_CODE_SESSION_ID` 等）在安装环境时统一去掉，否则会关闭 transcript 保存。Claude 使用用户配置（`ConfigScope::User`），Codex 不传 sandbox / approvalPolicy，跟随用户 config.toml。

Claude 的配置目录可以省略，且使用用户默认配置时必须省略：显式设置 `CLAUDE_CONFIG_DIR`（即使值就是 `~/.claude`）会让 Claude Code 改读 `<dir>/.claude.json` 和另一个钥匙串条目，表现为 “Not logged in”。因此启动环境（登录 shell 环境剔除 provider 保留键与 Claude 会话标记）不含 `CLAUDE_CONFIG_DIR`，只有用户在登录环境里自己设置了它时，调用方才显式传入该目录；原生验证仍显式传隔离目录。macOS 钥匙串按 `USER` 查找登录，现由完整的登录环境提供，不再单独透传。2026-10-17 在 Claude Code 2.1.302 上实测。

Windows 通过 Job Object 管理原生 CLI 及其子进程。Codex 和 Claude 已在 Windows 实机完成版本探测、隔离配置下的初始化与关闭，验证范围及 CLI 版本见 [Windows Agent 运行适配](../../../../docs/archive/verification/2026-10-21-windows-agent-runtime.md)。
