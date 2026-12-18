# Windows Hook 验证与换机交接

## Windows 调试

在仓库根目录运行 `cargo build-host` 构建 Host 和转发器。普通开发启动用 `cargo run -p meerkat-host-cli -- serve` 和 `cargo run`。自动补建仅覆盖 Cargo 开发树下的默认交互启动，本次未删除现有转发器来验证缺失分支。

已有 Codex 插件的用户需在「设置 → 主机 → Agent 运行环境」移除 Codex 接入，再「安装并信任」，然后新开会话。Windows 命令改用 PowerShell 语法，旧缓存和信任记录需要刷新。修复转发器只更新共享程序。

「测试连接」验证已部署的转发器能否通过 Named Pipe 联系 Host。探测不会写入真实事件记录。触发 Agent 操作后另查最近事件，每个 Agent 在内存中最多保留五条时间和事件类型。

## 已验证

- 隔离 Host 测试覆盖带空格路径的 PowerShell 转发、在线和离线探测、模拟事件及并发等待。
- Codex 0.179.0 在临时环境中识别并信任全部 10 个 Hook。启动会话、提交提示和中断后确认 Host 收到 Codex 事件。未调用真实模型。
- Claude Code 2.1.352 插件校验通过。离线打印模式触发 UserPromptSubmit，转发器退出码为 0。打印模式被过滤，未验证交互会话。
- Antigravity CLI 1.6.0 的 ACP 初始化成功，创建会话需要登录。仅通过模拟事件验证转发。

## macOS 与 Linux 补测

- macOS 上用临时目录安装 Antigravity Hook，交替执行两个 Host 各自生成的 SessionStart、UserPromptSubmit 和 Stop 命令。两个 Unix socket 分别收到对应的模拟事件。卸载后配置条目已移除，共享转发器保留。运行 `cargo test -p meerkat-host --test meerkat_hook` 可复测。
- macOS 上的 `cargo test -p meerkat-host --lib integrations::` 覆盖 Claude 和 Codex 插件的安装、卸载及 Codex 信任配置。这些测试使用模拟 CLI。另在临时 HOME 和 CODEX_HOME 中用 Codex CLI 0.172.0 添加本地 marketplace、安装插件并确认已启用，随后移除插件和 marketplace，确认列表为空。
- Linux x86_64 的 20 环境有 Perl，但缺少 JSON::PP，原脚本发送空请求体。改用系统 Python 3 后，临时 Unix socket 接收器在 `/v1/codex` 和 `/v1/antigravity` 均收到有效 JSON，且不含 tool_response。这一步只验证转发脚本。
- Linux x86_64 的 Host 测试用模拟 CLI 验证 Claude Code 插件写入和 Codex 信任哈希，执行 Codex 安装产物中的命令，验证默认目录及含空格的 XDG_CONFIG_HOME。Antigravity 另用真实 Host CLI 在隔离目录安装、卸载，执行生成的命令发送模拟 SessionStart，客户端读回对应 Agent 的事件类型和时间。
- 20 环境独立 systemd unit 的手动启停、自启动开关和崩溃重启通过。未改变用户默认服务或登录设置。

## 待验证

- Windows 实机检查设置页安装、卸载、修复、测试连接和事件刷新，补测缺失转发器的首次启动。
- 登录后验证 Claude Code 交互会话和 Antigravity 真实事件，检查多 Host 切换时记录隔离。
- macOS 补测 Claude Code 真实插件安装和卸载，以及登录后的 Agent 事件传输。
- Linux 使用已登录的真实 Agent CLI 验证插件加载和事件传输。20 环境的 SSH 会话未找到对应 CLI。
