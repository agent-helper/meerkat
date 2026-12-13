# Windows Agent 运行适配

接续 Windows 桌面基础适配，本轮开放原生 `.exe` CLI 的版本探测及两种 SDK 的 stdio 启动。

## 实现

- 新增共享 `process-guard` crate，供 Claude SDK、Codex SDK 和版本探测使用。
- 使用 Windows Job Object 管理进程树：先创建挂起子进程，加入 Job 后恢复，避免启动与分配 Job 之间的后代逃逸窗口。
- Job 句柄不继承，关闭最后一个句柄时终止进程树；启动失败、中断后的强制关闭、主进程先退出、异步任务取消和宿主异常退出均有清理路径。
- 保持 stdin/stdout/stderr 管道和既有退出期限，隐藏新建控制台窗口。普通 Unix 进程组逻辑不变。
- 移除 Windows CLI 探测及 SDK 启动的硬禁用；拒绝 `.cmd` / `.ps1`，要求原生 `.exe`。
- 环境变量查询、会话标记移除、SDK 保留变量检查在 Windows 忽略大小写；构造 PATH 前移除原 `Path` 变体。

## 验证

`cargo test --workspace --all-features` 与 `cargo clippy --workspace --all-targets --all-features -- -D warnings` 通过；含 `test-support` 的测试均为本机协议 fixture，不调用模型。模型额度相关 live tests 保持忽略。

真实子进程测试覆盖 Job 释放杀死主进程及孙进程、主进程先退出后孙进程仍归 Job 管理、异步 owner 取消、宿主进程被终止。CLI 探测测试覆盖中文和空格路径、缓存重验、拒绝 shell shim、后代保留 stdout 时的超时与清理。

Claude fake CLI 覆盖初始化、多轮消息、审批、审批取消、中断、stderr 洪泛、队列压力、初始化失败及关闭。Codex 原生 fixture 覆盖初始化、多轮消息、审批、重复审批拒绝、中断、初始化超时和幂等关闭。

单独运行忽略的本机只读 smoke test：

```text
cargo test --features test-support --test windows_runtime installed_windows_clis_probe_and_codex_read_only_handshake -- --ignored --nocapture
```

实测 Codex `0.163.0-alpha.11`、Claude Code `2.1.302`：均完成版本探测、隔离配置下的初始化及关闭；Codex 另验证隔离 CODEX_HOME 的空历史列表。未发送用户消息或模型请求，不代表真实模型轮次、真实工具执行和审批已经实测。

测试日志位于 Git 忽略的 `target/windows-agent-*.log`。普通构建不启用 diagnostics 或 test-support。

## Windows 安装发现补充

- Codex 桌面引擎搜索 LOCALAPPDATA 下的 `OpenAI/Codex/bin` 及其直接版本子目录；按目录修改时间探测，不将 hash 名称误当版本号。缺失或损坏的候选继续回退。
- npm prefix（含 NPM_CONFIG_PREFIX）和 PATH 中的 npm 目录进一步解析 Codex vendor / 平台包、Claude 原生 executable，保持拒绝 shell shim。
- 新增候选路径、中文目录、损坏候选回退测试；`cargo test --workspace --all-features`、`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 通过。完整测试首次在沙箱中有两个单实例通信测试报访问拒绝，沙箱外复验通过。
- 显式运行 `installed_codex_desktop_without_path`，清空搜索 PATH 及普通安装目录后，实际发现 `OpenAI/Codex/bin/6257d9e8f63c0f2b/codex.exe`，版本为 `codex-cli 0.163.0-alpha.11`。只执行版本探测，未调用模型。

## 剩余范围

- Windows Store 私有安装布局的 engine 发现（可使用自定义 executable 路径）。
- Windows Hook、Claude Bridge、Codex daemon 的通信及会话定位。
- 原生目录/文件选择、安装包和混合 DPI 验证。
- 在明确的 live 验证范围下测试真实模型轮次和工具子进程。
