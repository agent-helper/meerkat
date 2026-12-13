# Windows 基础适配

本轮完成 Windows 桌面基础能力的本机验证。Agent 全功能适配和安装包尚未完成。

后续原生 Agent 启动与进程树管理的实现及验证见 [Windows Agent 运行适配](2026-10-21-windows-agent-runtime.md)。以下剩余范围记录本轮完成时的状态。

## 实现

- Windows 使用 eframe/glow 渲染透明窗口，macOS 保持 wgpu。当前 wgpu 30 的普通 HWND surface 不提供透明 alpha 模式；本机默认 Vulkan surface 会明确报告不支持透明。
- Windows 使用彩色静态托盘图标，左键通过 Action 打开主窗口，右键打开原生菜单。未增加动画或轮询唤醒。
- 修复单实例激活：客户端关闭前刷新命名管道数据；接收端在读取完整请求后接受 BrokenPipe 断开结果。
- 使用 Windows 进程查询检查 Claude 会话 PID，避免崩溃后残留记录永久占用会话。查询权限不足时保守视为占用。
- 根目录错误信息显示实际工作目录，测试使用本机临时目录、盘符根目录和平台路径拼接。
- 清理 Windows 条件编译下的未使用代码告警。

## 原生验证

使用独立临时配置及 CLI 历史 fixtures：

```text
cargo build --features diagnostics
python -X utf8 scripts/verify_native.py target/debug/meerkat.exe --language Chinese
```

首次启动与保存配置后的第二次启动均输出 `SELF_TEST_PASS`，脚本输出 `Native integration verified; no real user config touched.`。

覆盖隐藏与暂停时不推进动画、恢复动画、窗口最小化恢复及焦点、窗口移动后原子保存、关闭重开及进程重启后位置恢复、两种 Agent 的只读历史预览、关闭主窗口后保留桌面伴侣。截图人工检查：宠物背景透明，中文与 Windows 窗口按钮正常。

Windows 验证窗口使用 800×500，避免固定的 macOS 测试窗口坐标越出屏幕。恢复窗口后分步移动；截图完成后再最小化，避免捕获 Windows 的 160px 最小化 surface。

输出在 Git 忽略的 `verification/`，构建与回归日志在 `target/windows-*.log`。

回归检查通过：`cargo fmt --check`、`cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings`。命名管道用例在正常用户权限下执行，包含重复激活、端点重建及跨进程互斥；未运行消耗模型额度的忽略用例。

## 仍待适配

- Claude/Codex SDK 仍明确禁用 Windows 启动；需要实现进程树所有权及退出清理，再开放 CLI 版本探测与会话启动。
- CLI 安装发现（含 npm shim）、Windows 原生文件/目录选择。
- Hook、Claude Bridge、Codex daemon 的 Unix socket 通信及会话定位。
- Windows 局域网服务发现已在后续补齐，见 [Windows DNS-SD 验证](2026-10-21-windows-discovery.md)；手机端和 IP 切换仍待跨设备验证。
- 登录启动的 StartupApproved 状态读取、Windows 安装包、程序资源图标。
- 多显示器混合 DPI、任务栏交互与多种 GPU 的进一步实机验证。本轮自检并不代表这些场景已覆盖。
