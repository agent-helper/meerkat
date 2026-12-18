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

## 待验证

- Windows 实机检查设置页安装、卸载、修复、测试连接和事件刷新，补测缺失转发器的首次启动。
- 登录后验证 Claude Code 交互会话和 Antigravity 真实事件，检查多 Host 切换时记录隔离。
- macOS 和 Linux 分别验证各自的安装、卸载及事件传输。Windows 转发器探测不覆盖这些平台。
