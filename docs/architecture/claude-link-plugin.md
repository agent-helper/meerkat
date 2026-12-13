# Claude 接入插件（meerkat-link）

`meerkat-link` 是随 Meerkat 分发的 Claude Code 插件，内含一个 mod（`hooks/register.ts`）。它只上报：终端里的 Claude 会话等审批、等回答、一轮结束或出错时告诉 Meerkat，Meerkat 据此通知。它不接收输入，不做审批决定；每个 handler 原样交还事件，上报失败直接丢弃，Meerkat 没在运行时终端感知不到。

终端里的会话在 Meerkat 中只读查看，可 Fork，进程退出后直接发消息即接着原会话写（Resume）。插件仅负责上报通知，不接管终端会话；只读、Fork、唤醒都不依赖插件。

## 安装与更新

Settings → Agent runtimes → Claude → Meerkat 接入点「安装」。Meerkat 把插件写入 `~/Library/Application Support/Meerkat/integrations/claude/`（本地 marketplace `meerkat`），再经官方 CLI 安装 `meerkat-link@meerkat`。启动后的插件检查会静默更新已启用的旧版本（只升不降：别处装的更新版本不动）。新开的 Claude 会话自动加载插件，已打开的会话执行 `/reload-plugins`。

## 版本

Claude Code 按版本目录缓存插件（`~/.claude/plugins/cache/meerkat/meerkat-link/<version>/`），版本不变时已安装的那份不会被替换。开发阶段版本固定为 `0.1.0`（`plugin.json` 与 `integrations::CLAUDE_VERSION`），改动 mod 不递增版本，改完手动重装：

```sh
claude plugin uninstall meerkat-link@meerkat
rm -rf ~/.claude/plugins/cache/meerkat/meerkat-link
# 再从 Settings 安装
```

调试时用 `claude --plugin-dir integrations/claude/meerkat-link` 直接加载仓库里的插件。正式发布后恢复按改动递增版本。

## 上报

每次上报是一个 `POST /v1/claude`，经 Unix socket（Windows 见下文）发到 `link.sock`（默认 `~/Library/Application Support/Meerkat/link.sock`；`MEERKAT_CONFIG_DIR` 改变所在目录，`MEERKAT_LINK_SOCKET` 直接指定），正文为 `{hook, interactive}`：

- `hook`：原 hook 事件，补上 `hook_event_name`。不发送 `tool_response`；序列化超过 16 KiB 的 `tool_input` 换成 `{truncated: true}`。
- `interactive`：`session.start` 时会话是否交互。

上报的事件：`PermissionRequest`、`Notification`、`Stop`、`StopFailure`、`PostToolUse`、`PermissionDenied`、`UserPromptSubmit`、`SubagentStop`、`SessionEnd`，以及由 `turn.complete` 转成的 `TurnComplete`（主轮次结束）与 `Interrupt`（被中止，含子 agent）。后两个是 settings hooks 看不到的：模型工作时按 Esc 中止轮次没有 `Stop`，在终端对权限对话框按 Esc 或选 No 结束主轮次时也没有。没有它们，「等审批」通知会残留到下一次输入。接收与通知逻辑见 `crates/meerkat-host/src/link.rs` 与 `crates/meerkat-host/src/attention.rs`。

## Windows

接收端是命名管道 `\\.\pipe\meerkat-link-<hash>`（按 `link.sock` 的路径哈希命名，见 `link::pipe_name`），只允许当前用户连接。Claude 的 `$.http.fetch` 不接受 Windows 设备路径，所以 mod 在 Windows 上对每次上报用 `$.process.run` 运行 `<配置目录>\bin\meerkat-hook.exe claude`（默认 `%APPDATA%\Meerkat`，`MEERKAT_CONFIG_DIR` 改变所在目录），正文经 stdin 交给它，由它写入管道；上报逐个排队，后一次等前一次的进程结束，免得乱序。`meerkat-hook.exe` 由 Host CLI 构建，随 Windows 桌面安装包分发。Host 安装插件和启动检查时把它从 Host executable 旁复制到 `bin\`。尚未在 Windows 上验证。

## 验证

```sh
node --test integrations/tests/claude_mod.test.mjs   # mod 的离线测试，Node.js 24+
cargo test --test link --test attention  # 接收端与通知
```
