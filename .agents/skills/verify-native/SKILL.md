---
name: verify-native
description: 在真实 macOS 事件循环中运行 diagnostics 自检（托盘、桌面宠物、主窗口的 Settings 与会话区、Agent 历史只读预览、配置落盘与跨启动恢复），检查截图与日志，然后恢复正常 release binary。
disable-model-invocation: true
---

运行 Meerkat 原生验证。会弹出真实窗口并切换 Dock policy；配置与 Codex / Claude 历史 fixture 都放在临时目录
（`CODEX_HOME`、`CLAUDE_CONFIG_DIR` 指向那里），不触碰用户配置和真实会话。自检的 Host 不是系统服务：
desktop 把同目录的 `meerkat-host` 装进临时配置目录的 `host-install/`，作为自己的子进程运行
`serve --no-login-env`（继承上述环境变量），退出时一并停止；不写 LaunchAgent。

1. 构建诊断版本与同目录的 Host：`cargo build -p meerkat --release --features diagnostics`、
   `cargo build -p meerkat-host-cli --profile host`，再把 `target/host/meerkat-host` 复制到 `target/release/meerkat-host`（与 `meerkat` 同目录；
   自检把相邻的 Host 装进临时配置目录并作为子进程运行）
2. 运行验证：`python3 scripts/verify_native.py target/release/meerkat`
   - 调用本 skill 时附带的参数原样追加到命令末尾，例如附带 `--appearance Dark` 强制深色主题截图；
     可选 `--appearance System|Light|Dark`（默认 System，跟随 macOS 外观）、`--language Auto|Chinese|English`、`--animation Meerkat|Otter`。
   - 脚本用同一份临时配置启动两次，第二次检查桌面精灵与主窗口位置跨启动恢复。
   - 成功标志：输出包含 `SELF_TEST_PASS` 与 `Native integration verified; no real user config touched.`
   - 失败时看 `verification/` 下的日志：`native.log` 是第一次启动的 stdout/stderr，按 `CHECK ...` 行定位
     `desktop/src/gpui_dev/diagnostics.rs` 里的步骤；`native-app.log` 是 app 自己的日志，进程非零退出时先看它；
     `native-restart.log` 是第二次启动。
3. 逐张打开 `verification/` 下的截图查看，确认渲染正常，而不只是尺寸正确（尺寸脚本已断言；
   physical 像素 = logical × 显示器缩放，Retina 下是 2 倍）：
   - `desktop.png`：桌面精灵，128×128。
   - `settings.png`：嵌在主窗口里的 Settings，1040×720。
   - `chat-empty.png` / `chat-messages.png`：会话区空状态与选中历史会话后，1040×720。
   - `chat-codex-history.png` / `chat-claude-history.png`：Codex 与 Claude 历史的只读预览，1040×720；
     fixture 回复含标题、列表、任务项、表格、引用和代码块，顺带检查 Markdown 渲染。
   - `chat-panes.png`：同一个标签左右两个 pane（Claude 与 Codex 历史），1040×720；两边都读出消息，右侧选中（顶部 accent 线）。
   - `chat-pane-alert.png`：左侧未选中的 pane 显示失败提醒（红色色框与沿边框的跑马灯），1040×720。
   - `mission-control.png`：Mission Control，一张卡片里按拆分排出两个 pane，标签条隐藏，1040×720。
4. 恢复正常 binary：`cargo build -p meerkat --release --locked`。诊断构建覆盖了同名 binary，不恢复就不能打包。
5. 汇报：每个 `CHECK` 的结果、截图观察、是否已恢复正常 binary。
   过程中 Dock 图标会多次出现/消失，裸 binary 降级时短暂显示终端样式图标属正常；
   若退出后 Dock 仍残留图标，说明 `macos::exit_delay` 的等待失效，需如实汇报。
   不要用 `killall Dock` 清理：会连带影响用户其他 dev 环境 app 的 Dock 图标。

验证入口使用 GPUI 的真实窗口与 `render_to_image` 捕获已绘制场景。diagnostics feature 启用 GPUI test-support；普通构建不启用。有限步骤通过正常 dispatch 驱动窗口、历史、分屏与 Mission Control，每步最长等待 15 秒，脚本每次启动最多等待 90 秒。第二次启动传 `--self-test-restart`，检查当前主窗口与桌面精灵原生位置对应已保存配置。Settings 与会话共用主窗口，不再验证退役的独立 Settings viewport。暂停检查断言 GPUI pet 没有 scheduled animation task；隐藏检查确认 pet window/entity 已移除。截图不代表 OS 合成器遮挡或系统菜单的截图，仍需逐张视觉检查。
