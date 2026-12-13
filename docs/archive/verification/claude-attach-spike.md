# Claude 官方会话接入验证记录（spike）

日期：2026-10-17。平台：macOS 27.0.1 arm64。Claude Code：2.1.302（`~/.local/bin/claude`），
模型 haiku，permission mode `default`。对应设计见
[架构文档 4.5](../../architecture/remote-agent-host.md#45-官方会话接力session-handoff)。

## 目的

验证不改变用户启动 Claude Code 的方式，只靠一次性安装的官方扩展点，能否让 meerkat 接入
**正在运行的交互式会话**：从外部发消息、实时拿到输出、在手机上审批，并和终端共存。

## 方法

代码当时在 `scripts/claude-attach-spike/`（2026-11-03 已删除，复现前用 `git checkout cba90e1 -- scripts/claude-attach-spike` 取回）：

| 文件 | 作用 |
|---|---|
| `meerkat-link/` | spike 用的 Claude Code plugin，内含 mod（`hooks/register.ts`） |
| `hook_link.py` | 不用 mod 的降级方案：settings hooks（`PermissionRequest`，加上 `asyncRewake` 的 `SessionStart` / `Stop`） |
| `fake_host.py` | 假的 meerkat host：Unix socket 上的 HTTP，长轮询收件箱与审批决定 |
| `driver.py` | 在 PTY 中启动真实的交互式 `claude`，用 pyte 渲染屏幕，按场景驱动并断言 |

```sh
D=scripts/claude-attach-spike/driver.py
uv run --with pyte python3 $D <工作目录> idle allow fallback busy typed deny interrupt
SPIKE_APPROVAL_VIA=classic uv run --with pyte python3 $D <工作目录> idle allow fallback race-remote race-local busy typed deny interrupt
SPIKE_MODE=hooks uv run --with pyte python3 $D <工作目录> idle allow fallback race-remote race-local busy typed deny interrupt
SPIKE_APPROVAL_VIA=classic uv run --with pyte python3 $D <工作目录> notify-approval notify-question notify-idle notify-interrupt
```

- 链路只通过 `--plugin-dir` 或 `--settings` 加载到测试会话，不修改用户的 Claude Code 设置。
- macOS 的 Unix socket 路径上限是 104 字节，mod 的 `socketPath` 又要求绝对路径，所以 host socket 放在 `SPIKE_SOCK_DIR` 指定的短目录里（默认在 `/tmp` 下新建）。
- 子进程去掉了所有 `CLAUDE*` 环境变量，否则会继承父会话的 `CLAUDE_CODE_CHILD_SESSION` 并关闭 transcript 保存。
- 测试会话使用真实账号登录，每组跑十来个很短的 haiku turn。会话记录会留在 `~/.claude/projects/` 下工作目录对应的项目里。
- 场景顺序有讲究：deny 放在最后，超时回落改为在终端批准。原因是同一会话里出现过一次拒绝（远程 deny 或终端 Esc）后，模型有时会把后续相似的 mkdir 当作“绕过拒绝”而不执行。mod 和 hooks 两种注入方式下都出现过，与注入方式无关。

## 结果

三组配置的最终一轮全部通过。中断场景验证的是“中断后被挡住，终端输入一轮后恢复”这一行为。

### A. mod，审批用 `tool.check`（默认）

| 场景 | 观察 |
|---|---|
| 连接与注册 | `session.start` 中读取 `MEERKAT_LINK_SOCKET`，`$.session.id()` 拿到 session id，surface 为 `terminal` |
| 空闲时注入 | `$.prompt.submit({ text, asUser: true })`，host 投递后约 30–40 ms 开始 turn。终端显示 “› Prompt from the meerkat-link plugin” 和一条用户消息 |
| 远程批准 / 拒绝 | 等待期间终端只显示 spinner 和状态行 “meerkat: waiting for remote approval of Bash”，没有原生对话框，本地无法审批。拒绝后模型收到 “Denied from meerkat” 并如实说明 |
| 远程超时回落 | 20 s 内没有决定，`tool.check` 返回原 verdict（`ask`），终端弹出原生对话框，在终端批准后命令执行 |
| 忙时注入 | 第二条消息在第一轮进行中到达，`$.prompt.submit` 等第一轮结束才开始第二轮 |
| 终端输入镜像 | `prompt.submit` 观察到 `origin = { kind: 'composer' }`，turn 事件照常上报 |
| 终端中断后注入 | `$.prompt.submit` 返回 `{ drop: "the session was stopped and nobody has sent input since" }`，不开始 turn。终端有人输入一轮后，插件注入恢复正常 |

流式输出来自 `turn.step` 的 async generator：text chunk 按约 80 字符合批上报，tool chunk 带 `tool_use_id` 与工具名，stop chunk 带 `stopReason`。

### B. mod，审批用 `classic.PermissionRequest`

| 场景 | 观察 |
|---|---|
| 远程先答 | 终端原生对话框和远程等待同时存在；远程 allow 后对话框消失，命令执行 |
| 终端先答 | 终端选 “Yes” 后命令执行。处理函数没有收到 `next.signal` abort，继续轮询并拿到迟到的远程 deny；Claude Code 忽略了这个迟到的决定 |
| 其余场景 | 与 A 相同，区别是远程等待期间终端也能答 |

### C. settings hooks（不用 mod）

| 场景 | 观察 |
|---|---|
| 空闲时注入 | `asyncRewake` 的等待进程以 exit 2 退出，空闲会话被唤醒。终端显示为 “Stop hook feedback”，不是用户消息 |
| 远程批准 / 拒绝、两种先后顺序 | `PermissionRequest` hook 等待期间，终端原生对话框同时显示；远程 allow 后显示 “Allowed by PermissionRequest hook”。终端先答时，hook 进程同样继续运行，迟到的决定被忽略 |
| 远程超时回落 | hook 不返回决定时，终端对话框继续生效 |
| 忙时注入 | 等待进程在当前轮结束、`Stop` 重新挂起后才取走消息 |
| 终端中断后注入 | 官方文档写明用户中断时不触发 `Stop`。等待进程投递完上一条后已退出，又没有 `Stop` 重新挂起，收件箱断开，消息根本取不走；终端有人输入一轮后才恢复 |
| 实时输出 | 不支持：只能在 `Stop` 时拿到 `last_assistant_message`，或另行 tail `transcript_path` |

每个 `Stop` 都会新起一个 `asyncRewake` 等待进程。spike 中 host 记录每个会话最新的等待者，让旧的返回 `superseded` 后退出。

### D. 通知信号（mod 观察 `classic.*`，2026-10-18）

mod 另外注册 `classic.Notification`、`Stop`、`StopFailure`、`PermissionDenied`、`PostToolUse`、`SessionEnd`，只上报不改结果；
测试会话没有任何 settings hook。时间相对于本轮开始。

| 场景 | 事件时间线 |
|---|---|
| 审批（Bash `mkdir`，终端批准） | +2.8 s `PermissionRequest`（Bash）→ +8.8 s `Notification`（`permission_prompt`）→ +10.3 s `PostToolUse` → +12.4 s `Stop` 与 `turn.complete` |
| 提问（AskUserQuestion，终端作答） | +3.0 s `PermissionRequest`（AskUserQuestion）→ +9.0 s `Notification`（`permission_prompt`）→ +11.1 s `PostToolUse` → +12.9 s `Stop` |
| 空闲（终端输入一轮后不动） | +4.6 s `Stop` → +64.6 s `Notification`（`idle_prompt`） |
| Esc 中断 | +4.4 s `turn.complete`（`reason: aborted`）；没有 `Stop`，也没有 `Notification` |

- `classic.*` 在没有配置 settings hook 时照常触发，mod 拿通知信号不需要改用户 settings。
- `permission_prompt` 两次都比 `PermissionRequest` 晚 6.0 s，消息固定为 “Claude needs your permission”，不带工具名。
  即时信号用 `PermissionRequest`（带 `tool_name` / `tool_input`），`Notification` 相当于“6 秒没人处理”的升级信号。
- AskUserQuestion 走审批通道：`PermissionRequest` 的工具名为 `AskUserQuestion`，通知类型也是 `permission_prompt`，没有出现 `elicitation_dialog`。
- `idle_prompt` 在上一轮结束 60 s 后触发（`messageIdleNotifThresholdMs` 默认值），消息 “Claude is waiting for your input”。
  前提是本会话至少有一次终端输入：第一次运行时所有轮次都由插件注入，结束后 90 s 内没有收到。
  Claude Code 2.1.302 中 composer 提交次数为 0 时不启动空闲计时；屏幕上有对话框、有后台 agent 时也不发。
- Esc 中断只能从 `turn.complete` 的 `reason: aborted` 得知，settings hooks 拿不到。
- 审批或提问被回答后有 `PostToolUse`，可作为“已处理”的清除信号。
- 进程收到 SIGTERM 时触发 `SessionEnd`（`reason: other`）。

#### 子 agent 与 `agent_id`（2026-10-18 补测）

Claude Code 2.1.302，haiku，permission mode `default`；临时 mod 用 `on('classic.*')` 与 `turn.start` / `turn.complete`
记下每个事件，经 `--plugin-dir` 加载，`MEERKAT_LINK_SOCKET` 指向临时 socket。提示让主 agent 在一条消息里启动两个子 agent：
A 依次 Read 三个文件，B 用 Bash 执行 `mkdir probe-sub`。子 agent 一律在后台运行，主轮次启动它们后立即结束。
时间相对于提交提示。

| 时间 | 事件 | `agent_id` |
|---|---|---|
| +4.7 / +5.2 s | `PostToolUse`（Agent）×2、`SubagentStart` ×2 | 主 agent 的 `PostToolUse` 无；`SubagentStart` 为 A / B |
| +6.9 s | `Stop`（“two subagents started.”，`background_tasks` 列出 A、B）、`turn.complete`（`answer`） | 无 |
| +7.3 s | `PermissionRequest`（Bash `mkdir probe-sub`） | B |
| +8.0–10.9 s | A 的 `PostToolUse`（Read）×3、`PostToolBatch` | A |
| +12.9 s | `SubagentStop`（带 `last_assistant_message`）、`turn.complete`（`agentId` = A） | A |
| +12.9 s | 主 agent 收到 A 的汇报（`<task-notification>`）：`prompt.submit`、`UserPromptSubmit`、`turn.start` | 无 |
| +13.3 s | `Notification`（`permission_prompt`，B 的对话框 6.0 s 未处理） | **无** |
| +14.8 s | `Stop`、`turn.complete`（主 agent 的这一轮） | 无 |
| 终端 Esc 拒绝 B | B 的 `PostToolBatch`，约 2 s 后 `SubagentStop` 与 `turn.complete`（`agentId` = B）；主 agent 再收到汇报（`UserPromptSubmit` … `Stop`） | B |

- `PermissionRequest`、`PostToolUse`、`PostToolBatch`、`SubagentStop` 在子 agent 内带 `agent_id`；`Notification` 不带，
  无法从它得知是哪个 agent 的对话框。
- 子 agent 的审批在终端被拒绝时没有 `PermissionDenied`；子 agent 收到拒绝结果后继续并结束，以 `SubagentStop` 收尾。
- 还会出现 `agent_type` 为空、id 不在任何 agent 列表里的 `SubagentStop`（引擎自己的分叉，例如生成提示建议），可忽略。
- 因此按 agent 处理（spec §5.3）：子 agent 的 `PostToolUse` / `SubagentStop` 只处理它自己的项；主 agent 的 `Stop`、
  `UserPromptSubmit` 不再处理子 agent 仍在等的审批；`permission_prompt` 取最近一次记住的请求及其 agent。

#### 在终端拒绝审批（2026-10-18 补测）

同一临时 mod，主 agent 用 Bash 执行 `mkdir`，对话框出现后在终端操作（时间相对于提交提示）：

| 场景 | 事件时间线 | 屏幕 |
|---|---|---|
| 对话框按 Esc | +5.2 s `PermissionRequest` → +11.2 s `Notification`（`permission_prompt`）→ 按 Esc 即 `turn.complete`（`reason: answer`，`isAborted: false`，`answer` 为空） | “Interrupted · What should Claude do instead?” |
| 对话框选 “4. No” | +2.2 s `PermissionRequest` → +8.2 s `Notification`（`permission_prompt`）→ 选中即 `turn.complete`（`reason: answer`，`answer` 为空） | 同上 |
| 生成中按 Esc（对照） | +5.0 s `turn.complete`（`reason: aborted`，`isAborted: true`） | 同上 |
| 子 agent 的对话框按 Esc / 选 No | 该子 agent 的 `PostToolBatch`，随后 `SubagentStop` 与 `turn.complete`（`agentId` 为它，`reason: answer`） | 子 agent 收到拒绝后自行结束 |

- 主 agent 的审批被拒绝时没有 `Stop`、`PostToolUse`、`PostToolUseFailure`、`PermissionDenied`，`turn.complete` 的
  `reason` 也不是 `aborted`，所以原先只认 `aborted` 的 mod 什么也没报，等审批一直挂着。
- 结论：mod 把主循环每轮的 `turn.complete`（非 `aborted`）上报为 `TurnComplete`；Host 收到后只把主 agent 的
  等审批 / 等回答标为已处理，不新增通知。正常一轮的 `Stop` 与 `turn.complete` 同时到达，`Stop` 列出的跑完一轮不受影响。
  子 agent 的拒绝以它的 `SubagentStop` 处理。用改后的插件重跑以上场景，Host 收到 `TurnComplete`（`reason: answer`），
  回放这些上报得到预期的列表。

## 结论

- 不改变启动方式、一次性安装插件即可热接入运行中的交互式 CLI 会话：发消息、流式输出、审批都可行。
- 审批推荐 `classic.PermissionRequest`：终端与手机并行，谁先答谁生效。需要补上“终端已处理”的回报，让 Host 撤销手机端的待审批项。
- 用户在终端中断后，Claude Code 有意不让插件重新发起 turn，直到终端有人输入。手机端要把这种状态显示出来（例如“会话已在终端停止，请在终端继续，或改用 Fork”），不能当作发送失败重试。
- settings hooks 能做审批和唤醒，但注入内容不是用户消息、没有流式输出、终端中断后收件箱会断开，只作为 mod 不可用时的降级。
- 通知链路可完全由 mod 提供：需要处理用 `PermissionRequest`（按工具名区分审批与提问），升级提醒用 `Notification`
  （`permission_prompt` 6 s、`idle_prompt` 60 s），回合结束用 `Stop`，中断用 `turn.complete` 的 `aborted`，
  清除用 `PostToolUse`、`turn.start`、`prompt.submit`；终端拒绝审批只留下主循环的 `turn.complete`（`reason: answer`），
  也用它清除；子 agent 的事件带 `agent_id`，按 agent 清除（见 §D 补测）。

## 未验证

- 从手机中断运行中的 turn（`$.turn.abort`）。
- AskUserQuestion、plan 审批等需要用户本人回答的对话。
- Desktop App Code tab、VS Code 扩展中的 mod 行为；`/reload-plugins` 后已打开会话的接入。
- 通过 marketplace 安装（spike 只用了 `--plugin-dir`）。
- 组织策略禁用 mod 时的表现；Claude Code 升级后的 API 兼容性（类型文件标注 EARLY ACCESS）。
- Cross-session inbox socket 的消息帧格式（文档未公开，未测试）。
- 6 s 内作答时是否仍发 `permission_prompt`；`agent_needs_input`、`agent_completed` 何时出现（终端拒绝审批、子 agent 的审批已于 §D 补测）。
- Windows。
