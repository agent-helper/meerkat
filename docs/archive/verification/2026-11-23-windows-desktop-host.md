# Windows 桌面端与 Host 验证记录（2026-11-23）

Windows x64，修复版本 `861a2821`。桌面端 debug 与 release diagnostics 均通过首次启动和重启自检。每种构建使用独立临时配置，由桌面启动子进程 Host，通过 Named Pipe 读取 Codex 与 Claude 测试历史。验证结束后已恢复普通 debug 和 release 构建。

## 桌面端

| 验证项 | 实测结果 |
| --- | --- |
| 宠物与设置窗口 | 隐藏宠物后窗口被移除，暂停后无动画唤醒；最小化设置窗口后再次打开可恢复焦点。 |
| 会话与工作区 | 九张截图覆盖宠物、设置、空会话、已有消息、两种 Agent 历史、双 pane、未选中 pane 的失败提醒和 Mission Control。已核对 release 截图。 |
| 重启恢复 | 首次启动保存主窗口偏移 `[0, 0]`、宠物偏移 `[32, 48]`（逻辑点）。第二次启动分别检查原生窗口位置与保存值。两种构建均通过。 |
| Windows 回归 | MSVC 桌面程序预留 8 MiB 主线程栈后，debug 完成此前栈溢出的会话渲染步骤。Git diff 测试按 Git 的斜杠路径选中变更，再按 Windows 文件树路径定位嵌套文件，通过。 |

桌面主程序最终复跑 **631/631** 通过。并行编译期间，远程 Host 重试测试的 65 ms 时序断言曾失败一次；编译结束后用同一测试程序复跑通过。debug 自检日志仍出现 GPUI 无效窗口句柄 `0x80070578`，其后各项检查完成。

## Host 与打包

| 测试 | 通过 | 覆盖范围 |
| --- | ---: | --- |
| `local_ipc_windows` | 10/10 | Named Pipe 握手、双向收发、当前用户访问限制、拒绝远程管道客户端、实例占名与释放。 |
| `serve_windows` | 2/2 | 真实前台 Host 响应停止事件，正常退出并释放实例；重复启动同一实例返回退出码 3。 |
| `windows_platform` | 7/7 | 用户 SID、文件与目录访问控制、按实例隔离的停止事件。 |
| `task_scheduler` | 18/18 | 模拟 `schtasks`，检查任务 XML、命令行参数、状态解析与启停顺序。 |
| `credentials_windows` | 2/2 | 在当前用户的 Credential Manager 读写临时凭据，并发创建时取得同一设备密钥，测试后清理。 |
| `test_build_host_service.py` | 13/13 | 在 Git Bash 下使用模拟构建工具，覆盖带中文和空格的路径、Host 与桌面构建参数、Windows hook 暂存和失败退出。 |

复测入口见 [Host 的 Windows 检查命令](../../../host/README.md#windows)、[Host 打包脚本测试](../../../scripts/tests/test_build_host_service.py)和[原生自检脚本](../../../scripts/verify_native.py)。自检成功时，两次启动日志均有 `SELF_TEST_PASS`，脚本最终输出 `Native integration verified; no real user config touched.`。

## 真实 Windows 计划任务与桌面重连（同日补验）

使用现有普通 release 桌面和 host profile 的 Host 0.1.0，在独立 `--config-dir` 下运行。对应 SHA-256 分别为 `D3B137785658359FD9F473D8711F7FA4E2BE4448CA7B2E30FA9AD7822966AE13` 和 `F50F44F9D38699EDAA9BF67DB2DEADC84B30BB9AC5F18D4D59415B1905973003`。本节通过 Host CLI 安装服务。

| 操作 | 实际观察 |
| --- | --- |
| 注册并启动 | `install-service --auto-start on` 成功。用 `schtasks /Query /XML` 读回当前用户的 LogonTrigger、InteractiveToken 和带隔离目录的 `serve --supervised`。执行 `start` 后，`status` 同时报告系统任务运行和 Host 管道就绪。 |
| 重启与桌面重连 | `restart` 后 Host PID 从 24468 变为 8368，run ID 改变，Host 身份保持一致。普通桌面 PID 始终为 20704，未手动重连。在测试专属 Named Pipe 上，探针单独连接时实例数为 1，桌面启动后稳定为 2；重启后再次稳定为 2，结束测试桌面进程后回到 1。该检查覆盖本地传输重连。 |
| 更新与清理 | Host 运行期间执行 `auto-start off`，系统任务的 LogonTrigger 数变为 0，run ID 保持不变。`uninstall-service` 停止 Host 后，系统查询确认任务消失，CLI 报告 Host 未运行。测试新建的共享 Host 程序已核对哈希并清理。 |

## 仍待实机验收

本机已有 Meerkat 安装登记，开发版正在运行；现有 NSIS 安装器静默安装时会按进程名结束桌面程序。没有可用的干净 Windows 测试环境，本轮未执行安装包首次安装，也未注销当前会话。首次安装时自动准备 Host、真实登录后由 LogonTrigger 启动 Host，以及服务异常退出后的恢复仍待验证。Windows Toast 投递、Hey Buddy BLE 硬件和跨设备远程配对也未纳入本轮自检。
