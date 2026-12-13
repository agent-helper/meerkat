# Agent Bridge 能力验证结果

日期：2026-10-20（04:12–05:30，本机时间）。对应计划：[Agent Bridge 能力验证计划](2026-10-20-agent-bridge-capability-validation.md)。
本文只记录本轮实测与据此得出的判定；计划文档保持不变。凡写「旧证据」的，只引用已有记录，不算本轮结论。

**边界**：所有链路都由「第二个本地客户端」扮演手机，**没有经过真实 Meerkat Bridge**。原因是 `src/remote` 目前只实现了配对，会话控制协议尚未实现；真实的 meerkat-link Claude 插件也只做观察。
**也没有做真实手机端到端联调**。下文的 PASS 只表示「原生桥接通过」。

## 1. 结论摘要

| 入口 | 判定（§7 分级） | 一句话 |
| --- | --- | --- |
| C1 Codex CLI，共享 daemon | **完整桥接候选** | 查看、输入、审批（含竞争与断线重放）、问题回答、中断后继续都作用在原 runtime 上；限制：拒绝只有 `cancel`、中断不停正在执行的命令、幂等要 Bridge 自己做、需要 daemon 在运行 |
| A1 Claude Code CLI + mod 插件 | **完整桥接候选** | 输入、流式、审批、问题回答、子 agent、重连补发、冷恢复都通过；限制：原端 Esc 后手机不能继续、远端中断不停正在执行的命令、组织托管环境下 `classic.*` 不运行 |
| A4 Claude Code VS Code 扩展 | 完整桥接候选（部分用例复核） | 与 A1 同一机制，核心用例在扩展 2.1.301 上成立；扩展默认 Auto 权限模式，审批多数不会到达手机 |
| C2 Codex CLI，embedded | 有限桥接 | 只有 hooks：远端 allow/deny（与终端串行）、轮次结束时续写；无空闲输入、无流式、无中断 |
| C3 Codex 桌面 App（ChatGPT.app） | 有限桥接 | 与 C2 相同：项目级 hooks 的远端 allow/deny 与 Stop 续写可用；无空闲输入、无流式、无中断 |
| A2 Claude CLI，仅 settings hooks | 有限桥接（降级对照） | 审批与有限唤醒可用；无流式，原端 Esc 后收件箱断开 |
| A3 Claude Desktop Code tab | 未支持 / 未验证 | 本机未安装，NOT RUN |

对计划 §7 四个问题的回答：

1. **保持原有启动习惯时满足手机核心功能的入口**：C1（用户不带 `-c` / `--enable` / `--disable` / `--search` 启动，且共享 daemon 在运行）、A1（一次性安装插件）。A4 的核心用例也成立，但要求用户把扩展的权限模式从 Auto 改成 Manual。
2. **离开电脑后无法继续的限制**：
   - Claude 原端按 Esc 或点停止后，手机输入会被明确拒绝，直到原端再输入一轮。
   - C2 / C3 根本没有空闲输入通道，一轮结束后手机无法再发起。
   - 两个 provider 的「停止」都不保证正在执行的命令停下：Codex 需要再调 `thread/backgroundTerminals/terminate`；Claude 没找到对应接口。

   这些都能被准确识别并告知用户（有明确的返回值或事件），但要在手机端如实显示，不能当作发送失败重试。
3. **桌面 App 与 CLI 的覆盖**：CLI（Codex daemon、Claude mod）和 VS Code 扩展足以支撑「桌面精灵 + Bridge」。桌面 GUI 应用不足：Codex App 只能做审批和轮次结束续写；Claude Desktop 未验证。
4. **建议**：**收窄首期支持范围**。首期热桥接只开放 C1 与 A1，A4 作为 beta；C2 / C3 / A2 只提供观察、提醒和审批，不显示输入与停止按钮；A3 待验证。暂不需要「托管启动」或自研 harness。唯一接近启动方式变化的是 Codex daemon 未运行时是否由 Meerkat 拉起，这需要用户决定（见 §8）。

## 2. 环境与版本

| 项 | 值 |
| --- | --- |
| 操作系统 | macOS 27.0.1（26A434）arm64 |
| Claude Code CLI | `~/.local/bin/claude` → `~/.local/share/claude/versions/2.1.303`，`2.1.303 (Claude Code)` |
| VS Code / Claude 扩展 | VS Code 1.142.0；`anthropic.claude-code-2.1.301-darwin-arm64`，运行扩展自带的 `resources/native-binary/claude` **2.1.301**（不是 PATH 上的 2.1.303） |
| Claude Desktop | 未安装 |
| Codex CLI | `~/.local/bin/codex` → `~/.codex/packages/standalone/current/bin/codex`，`codex-cli 0.163.0` |
| Codex 共享 daemon | 运行前**未运行**；按用户决定，由本轮普通 `codex` TUI 自动拉起真实 daemon，结束时停止。`managedCodexVersion` = `appServerVersion` = `cliVersion` = 0.163.0 |
| Codex 桌面 App | `/Applications/ChatGPT.app` 26.1013.40934（bundle `com.openai.codex`），内置 `codex-cli 0.163.0-alpha.10.2`，私有 stdio app-server PID 28897 |
| 已安装的真实 meerkat-link | Claude：`meerkat-link@meerkat`（user scope，观察型）；Codex：`meerkat-link@meerkat` 0.1.0，8 个 hook 已信任。测试期间 Meerkat 未运行，转发直接退出 |
| 模拟手机 | Claude：`scripts/claude-attach-spike/fake_host.py`（Unix socket 上的 HTTP）+ 驱动脚本 / `phone.py`。Codex daemon：Python `websockets` 直连控制 socket。Codex embedded / App：`bridge_hook.py` 文件桥 |

本地证据（仓库根的 `verification/2026-10-20-agent-bridge/`，被 `.gitignore` 忽略，只保留在本机）：`claude/` 下是各次运行的 `events.jsonl`、`screens.txt` 和 `results.json`；`codex/` 下是每个客户端的收发帧 `frames-*.jsonl`、`screens.txt`、`results.json`、`logs/`，以及 C3 的 hook 日志 `c3-app/events.jsonl`。下文路径都相对这个目录。

## 3. 汇总

非「未执行」的格均为本轮复核；「旧」表示只有旧证据。

| 用例 | C1 Codex daemon | C2 Codex embedded | C3 Codex App | A1 Claude CLI mod | A2 Claude hooks | A3 Desktop | A4 VS Code |
| --- | --- | --- | --- | --- | --- | --- | --- |
| B01 身份与发现 | PASS（thread 无 TUI PID） | PASS（hook ppid = TUI） | PASS（按 session_id；所有会话共用 App 的 runtime PID） | PASS | 未执行 | 未执行 | 未执行 |
| B02 热接入历史 | PASS | 未执行 | 未执行 | PASS | 未执行 | 未执行 | 未执行 |
| B03 实时输出 | PARTIAL（中途加入缺前缀） | PARTIAL（无增量） | PARTIAL（无增量） | PASS | PARTIAL（无增量） | 未执行 | PARTIAL（流式通过，中途加入未测） |
| B04 空闲补充输入 | PASS | FAIL | 未执行（无通道，同 C2） | PASS | PARTIAL（以 hook 反馈进入） | 未执行 | PASS |
| B05 忙碌补充输入 | PASS（并入当前轮） | PARTIAL（Stop 续写） | PARTIAL（Stop 续写） | PASS（排队） | PASS（排队） | 未执行 | 未执行 |
| B06 远端允许/拒绝 | PASS（拒绝 = cancel 中断整轮） | PASS | PASS（拒绝只拒这一条） | PASS | PASS | 未执行 | PARTIAL（allow 通过，deny 未测） |
| B07 双端审批竞争 | PASS | PARTIAL（串行回落） | PARTIAL（串行回落） | PASS | PARTIAL（未测近同时） | 未执行 | PARTIAL（未测近同时） |
| B08 问题回答 | PASS（plan 模式；单选 + Other，无多选） | 旧：无通道 | 未执行 | PASS | 未执行 | 未执行 | PARTIAL（仅单选） |
| B09 远端中断 | PARTIAL（工具执行中 FAIL） | FAIL | 未执行（无通道，同 C2） | PARTIAL（工具执行中 FAIL） | 未执行 | 未执行 | PARTIAL（仅生成中） |
| B10 原端中断后继续 | PASS | FAIL | 未执行 | PASS（明确拒绝，需原端输入） | FAIL（收件箱断开） | 未执行 | PASS（同 A1） |
| B11 控制端断线 | PASS | 不适用 | 未执行 | PASS | 未执行 | 未执行 | 未执行 |
| B12 Bridge 重启 | PASS | 未执行 | 未执行 | PASS（mod 自行重连） | 未执行 | 未执行 | 未执行 |
| B13 原端生命周期 | PASS（UI 关闭 ≠ runtime 结束；冷恢复未测） | 观察：UI 关闭即结束 | 未执行 | PASS（含冷恢复） | 未执行 | 未执行 | PASS（关标签页即进程退出） |
| B14 runtime/daemon 故障 | BLOCKED | 不适用 | 未执行 | 未执行 | 未执行 | 未执行 | 未执行 |
| B15 插件安装与加载 | 不适用（无需插件） | PARTIAL（项目级 hooks 信任） | PARTIAL（项目级 hooks 在 App 中信任） | PASS | 未执行 | 未执行 | PARTIAL（project scope，新会话加载） |
| B16 事件身份与多 agent | PARTIAL（协议 PASS；TUI 残留审批框） | 未执行 | 未执行 | PASS | 未执行 | 未执行 | 未执行 |

## 4. Claude Code

共同条件：测试会话都在本会话 scratchpad 下的临时 workspace 中运行，模型 haiku（Haiku 5.5），permission mode `default`（VS Code 中为 Manual），子进程去掉 `CLAUDE*` 环境变量。

所用 spike mod 为本轮扩展后的 `scripts/claude-attach-spike/meerkat-link`（审批走 `classic.PermissionRequest`，下称 classic）。相对 10-17 版本新增：

- 事件先进 outbox，按 `seq` 顺序发送；Bridge 不可达时缓存（上限 2000 条），恢复后补发；
- 收件箱长轮询失败后按退避一直重试（原版连续失败 5 次即永久停止），重连后先发 `link.hello`；
- 命令带 `id`，新增 `abort`（`$.turn.abort`）与 `history`（`$.session.messages()`）；
- classic 审批也转发子 agent 的请求（带 `agentId`），Bridge 重启后按 `unknown` 重新登记；Bridge 报告已在别处处理时（`settled`）立即退出等待；
- allow 可以带 `answers`（填 AskUserQuestion），也可以带改写后的工具输入。

fake host 相应增加：命令 id 去重与状态查询、对端 PID（`LOCAL_PEERPID`）、按 `PostToolUse` / `turn.complete` / `SubagentStop` / `SessionEnd` 撤销待审批（按 agent 区分）、迟到决定拒收、投递写失败时重新入队。

### 4.1 A1 Claude Code CLI，mod

```text
入口编号 / 产品与版本 / 操作系统：A1 / Claude Code CLI 2.1.303 / macOS 27.0.1 arm64
CLI 路径 / runtime 版本 / 模式：~/.local/bin/claude → versions/2.1.303；交互式 TUI（PTY + pyte）
Plugin 版本与加载、信任状态：spike meerkat-link 0.1.0（本轮扩展版），--plugin-dir；B15 另用官方命令装到 project scope
Workspace / 原 session id / 原 runtime 身份：
  基线 a1/baseline：ff77776b-50f3-47bb-8ce7-756f9cb19d23
  补测 a1/probe：724d1784-b4a0-44c5-a1dc-dd786cf03201，PID 22139（mod 连接的对端 PID = claude 进程 PID）；
    同目录第二会话 5105657a-c344-490a-af63-5733c9611dc9，PID 22466；冷恢复后 PID 26777；唯一标记后缀 e39611
  补测 a1/probe2：dc46c221-04f9-4832-9884-cddce8e8af31，PID 28838，冷恢复后 PID 29815，后缀 01989a
  B15 a1/b15：后缀 901e5f；回归 a1/regress：91ce1306-b0c0-4496-9e47-32d1cedb140b
模拟手机使用的接口 / 是否经过真实 Meerkat Bridge：fake_host.py HTTP over Unix socket / 否
证据：claude/a1-*/
```

计划第二阶段的原有覆盖（`driver.py … idle allow fallback race-remote race-local busy typed deny interrupt`，classic）在 2.1.303 上 10/10 通过，与 2.1.302 的旧结论一致。
覆盖内容：空闲注入、远端 allow / deny、超时回落终端、远端先答、终端先答、忙时排队、终端输入镜像（`origin: composer`），以及终端 Esc 后注入被拒、直到终端输入一轮。
终端先答时，classic 处理函数仍**收不到** `next.signal` abort：`+3.9 s PostToolUse` 之后，`+11.7 s` 到达的远端 deny 仍被处理函数照常返回，引擎忽略了它，目录照常创建。
用扩展后的 mod 再跑同一组场景，仍是 10/10（`claude/a1-regress`）。区别是终端先答后，处理函数会因为 Bridge 回报 `settled` 而提前退出（`approval.closed`）。

| 用例 | 步骤与唯一标记 | 实际 | 结果 |
| --- | --- | --- | --- |
| B01 身份与发现 | 同一 workspace 再开第二个 claude（S2），只给 S2 发 `B01-e39611` | 两个 session id 不同；mod 连接的对端 PID 分别等于两个 claude 进程的 PID（22139 / 22466）；`claude agents --json --cwd` 列出相同的 pid / sessionId，kind 为 `interactive`；只有 S2 跑了这一轮 | PASS |
| B02 热接入历史 | 停掉 Bridge，在终端输入 `B02-e39611` 并完成；8.7 s 后 Bridge 恢复，再发 `history` | 重连后 mod 先发 `link.hello`（failures 6、dropped 0），离线期间的 `prompt.submit` / `turn.start` / `turn.delta` / `turn.complete` 从 outbox 补齐；`$.session.messages()` 返回 5 条，含该轮；`seq` 无缺口、无重复 | PASS |
| B03 实时输出 | 600 词故事，收到首个增量后停 Bridge 4 s 再启动 | 45 个增量批次中 22 个在离线期间产生，恢复后按序补发；拼接文本与 `turn.complete` 的 answer 完全一致（3859 字符）；无缺口、无重复 | PASS |
| B04 空闲补充输入 | `B04-e39611`，同一命令 id 连发两次（模拟手机丢失响应后重发） | Bridge 按 id 去重（第二次返回 `duplicate`），只开始一轮，命令状态为 `started`；终端显示 "Prompt from the meerkat-link plugin" 加一条用户消息 | PASS |
| B05 忙碌补充输入 | 基线 `busy` | 排队，等当前轮结束后开始；不 steer、不丢、不重复 | PASS |
| B06 远端允许/拒绝 | 基线 allow / deny；补测记录请求内容 | allow 后命令执行，deny 后无副作用，模型如实说明。classic 可返回的决定是 `allow`（可带 `updatedInput` / `updatedPermissions`）与 `deny`（可带 `message` / `interrupt`）；请求中的 `permission_suggestions` 实测为 `addRules`、`addDirectories`、`setMode(acceptEdits)` | PASS |
| B07 双端审批竞争 | 远端先答、终端先答（基线）；近同时：远端 allow 并把命令改写成 `echo phone >> b07-e39611.txt`，同时终端回车（原命令为 `echo terminal >> …`） | 近同时：文件只有一行 `terminal`，终端的决定生效、只执行一次；mod 仍上报了 `approval.resolved`，但远端的改写被引擎忽略。终端先答：Bridge 依据 `PostToolUse` 撤销该项，迟到的手机回答被拒（`late`），处理函数随即退出 | PASS（附限制，见 §7） |
| B08 问题回答 | AskUserQuestion：单选 Red/Blue 答 Blue；多选 Apple/Banana/Cherry 答 `Apple, Cherry`；自由文本答 `Lisbon` | 三次都由 classic allow 带 `updatedInput.answers` 回答，回复分别是 `BLUE`、`APPLE, CHERRY`、`LISBON`；终端的问题框随之关闭 | PASS |
| B09 远端中断：生成中 | 1500 词故事，增量开始后执行 `$.turn.abort` | `abort.returned` 先于 `turn.complete(reason: aborted)` 到达，之后没有增量 | PASS |
| B09 远端中断：等待审批时 | `mkdir` 的审批框出现后执行 `$.turn.abort` | `turn.complete(aborted)`；classic 处理函数收到 `next.signal` abort（`approval.abandoned`）；终端对话框消失；目录未创建 | PASS |
| B09 远端中断：工具执行中 | 远端允许 `python3 -c "…sleep(40)…"`，2 s 后执行 `$.turn.abort` | turn 立即 `aborted`，但命令**没有停止**：它被转成后台 shell（状态栏显示 "1 shell"），40 s 后照样写出文件，并以 `task-notification`（`Background command … completed`）自动开始新的一轮。对照（`b09esc`）：同样的命令在终端按 Esc，进程被杀，文件未生成，也没有后续轮次。类型文档写的是 "its running tools stopped"，与实测不符；mod API 里也没有找到停止后台 shell 的接口 | **FAIL** |
| B10 原端中断后继续 | 基线 `interrupt`；补测在三次远端中断之后各发一条 | 终端 Esc 后，`$.prompt.submit` 返回 `drop: "the session was stopped and nobody has sent input since"`，两次重试都被拒，终端输入一轮后恢复。远端 `$.turn.abort` 之后，下一条手机输入立即执行 | PASS（限制可如实报告） |
| B11 控制端断线 | 审批等待中手机 30 s 不答，再回来 allow；另一条审批在手机离开期间由终端处理 | 前者：30 s 后仍在待审批列表，终端框仍在，回来 allow 后执行。后者：Bridge 依据 `PostToolUse` 撤销，手机回来时看不到它，补发的 deny 被拒，处理函数收到 `settled` 后退出 | PASS |
| B12 Bridge 重启 | 审批等待中停 Bridge 5 s，再启动 | mod 重连后发 `link.hello`，重新登记同一审批 id；allow 后只执行一次；`seq` 无缺口、无重复；终端对话框全程可用 | PASS（依赖本轮 mod 的重连改动） |
| B13 原端生命周期 | SIGTERM 第二会话与主会话；在新进程里 `claude --resume <id>` | SIGTERM 后收到 `classic.SessionEnd(reason: other)`。冷恢复：session id 不变、PID 换新，mod 重新 `session.start`，历史 7 条可读，手机输入可执行。首次运行时冷恢复后的 `history` 命令丢了：旧进程留在 Bridge 上的长轮询（同一 session id）取走了命令，写回时 BrokenPipe；fake host 改成写失败即重新入队后，重跑通过 | PASS（冷恢复，不是热桥接） |
| B14 runtime 故障 | — | 未做 SIGKILL 等异常退出 | NOT RUN |
| B15 插件安装与加载 | 打开不带 spike 的会话 → `claude plugin marketplace add <dir> --scope project`、`claude plugin install meerkat-bridge-spike@meerkat-spike --scope project` → 终端 `/reload-plugins` → 手机发 `B15-LOADED-901e5f` → `plugin disable` 后再 `/reload-plugins` → 手机发、终端输入 | reload 后新插件收到 `session.start`，手机输入执行；禁用并 reload 后模块卸载，手机输入不再被取走，终端输入照常。link 的环境变量只来自 project settings 的 `env`（进程环境里没有）。卸载后 `~/.claude/settings.json`、`known_marketplaces.json`、`installed_plugins.json` 与运行前逐字节一致；残留的 `~/.claude/plugins/cache/meerkat-spike`（带 `.orphaned_at`）已删除 | PASS |
| B16 事件身份与多 agent | 主 agent 启动一个后台子 agent 执行 `mkdir b16-sub-e39611` | 子 agent 的审批带 `agentId`；主 agent 这一轮先结束，Bridge 只撤销主 agent 的待审批，子 agent 的审批保留；手机 allow 后目录创建，`SubagentStop` 到达；子 agent 完成后以 `task-notification` 唤醒主 agent 再跑一轮 | PASS |

其他记录：

- mod 自己用 `$.prompt.submit` 发起的输入**不会**经过同一 mod 的 `prompt.submit` hook，与手机命令的对应只能靠 `submit` 的返回值（本轮以带命令 id 的 `inbox.turn_started` 上报）。
- 远端中断生成中的一轮时，终端只留下被截断的文字，没有 "Interrupted" 之类的标记（类型文档写明 `$.turn.abort` 不留中断标记），原端用户看不出是手机中断的。
- `claude plugin validate` 对本 mod 的提示：**组织用 managed settings 管理 Claude Code 时，用户自装插件的 `classic.*` 钩子不运行**，只有组织在 managed settings 中列出的插件才会运行。远端审批、问题回答和通知都依赖 `classic.PermissionRequest` / `classic.Notification`，在这类环境中只剩 `prompt.submit` / `turn.*` 等能力。本轮没有在受管环境中实测。

### 4.2 A2 Claude Code CLI，仅 settings hooks（对照）

```text
入口编号 / 产品与版本：A2 / Claude Code CLI 2.1.303
模式：交互式 TUI，--settings 加载 hook_link.py（SessionStart / Stop 的 asyncRewake 等待进程 + PermissionRequest），不用 mod
Workspace / session id：a2/hooks，b4e4fa33-7370-4753-82fe-69989999e69e
模拟手机 / 真实 Bridge：fake_host.py / 否
证据：claude/a2-hooks/
```

原有场景 10/10 与旧结论一致：

| 用例 | 实际 | 结果 |
| --- | --- | --- |
| B03 实时输出 | 没有增量（`deltas=0`），只有 `Stop` 时的 `last_assistant_message` | PARTIAL（无流式接口） |
| B04 空闲补充输入 | `asyncRewake` 等待进程以 exit 2 唤醒会话，内容以 "Stop hook feedback" 进入会话，不是用户消息 | PARTIAL |
| B05 忙碌补充输入 | 要等当前轮 `Stop` 重新挂起后才取走 | PASS |
| B06 远端允许/拒绝 | `PermissionRequest` hook 返回的 allow / deny 生效 | PASS |
| B07 双端审批竞争 | 远端先答、终端先答都只有一个决定生效；终端已答后 hook 进程不会结束 | PARTIAL（未测近同时） |
| B10 原端中断后继续 | 终端 Esc 不触发 `Stop`，等待进程已退出又没有新的挂起，手机消息根本取不走（`delivered=False`），终端输入一轮后才恢复 | FAIL |

### 4.3 A3 Claude Desktop Code tab

本机未安装 Claude Desktop（`/Applications`、`~/Applications` 和 Spotlight 中都没有 `com.anthropic.claudefordesktop`），**NOT RUN**。
下一轮的做法：安装 Desktop 后，在 Code tab 打开一个临时 workspace，沿用 A4 的 project settings 与 project scope 插件安装，由用户在 Desktop 里发起对话、点审批和停止。

### 4.4 A4 Claude Code VS Code 扩展

```text
入口编号 / 产品与版本：A4 / VS Code 1.142.0，扩展 anthropic.claude-code 2.1.301（darwin-arm64）
runtime：扩展自带的 resources/native-binary/claude 2.1.301，以 SDK 方式启动：
  --output-format stream-json --input-format stream-json --permission-prompt-tool=stdio
  --setting-sources=user,project,local --include-partial-messages --replay-user-messages …
Plugin：spike 的副本 meerkat-bridge-spike@meerkat-spike，用 `claude plugin marketplace add … --scope project` 与
  `claude plugin install … --scope project` 装到临时 workspace；link 的环境变量写在 project settings 的 env
Workspace / session id / runtime：a4/ws，f71a46b1-048e-4417-b77f-7c8f31d44dc8，PID 43123（父进程为 VS Code 扩展宿主）
模拟手机 / 真实 Bridge：fake_host.py + phone.py / 否
用户配合：信任文件夹；打开 Claude 面板发首条消息；把权限模式从 Auto 切到 Manual；点一次 Yes；点一次停止；
  在面板里输入一轮；关闭对话标签页。其余步骤由脚本发出，界面状态用截图核对（computer-use 的点击被系统拒绝，只能截图）
证据：claude/a4-vscode/
```

| 用例 | 实际 | 结果 |
| --- | --- | --- |
| 接入 | 打开 Claude 面板时（首条消息之前）mod 即收到 `session.start`，`surface` 为空、`isInteractive: false`；面板中输入的一轮以 `origin: composer` 镜像 | — |
| B03 实时输出 | 长故事的流式增量和终态正常到达 | PARTIAL（中途加入未测） |
| B04 空闲补充输入 | 手机发 `A4-PHONE-1`：面板显示 "Prompt from the meerkat-bridge-spike plugin" 加一条用户消息，回复同步 | PASS |
| B06 远端允许 | 面板弹出 "Allow this bash command?"，手机同时收到待审批项；手机 allow 后面板对话框消失，命令执行 | PARTIAL（deny 未测） |
| B07 原端先答 | 用户在面板点 Yes：`PostToolUse` → Bridge 撤销 → 处理函数 `approval.closed`；迟到的手机 deny 被拒 | PARTIAL（远端先答见 B06；近同时未测） |
| B08 问题回答 | 面板显示问题卡片（Red / Blue / Other）；手机答 Blue 后卡片变成 "Answered"、选中 Blue，回复 `BLUE` | PARTIAL（仅单选） |
| B09 远端中断（生成中） | `turn.complete(aborted)`，面板里文字停在半句，没有中断标记；之后手机输入正常执行 | PARTIAL（仅生成中） |
| B10 原端停止后继续 | 用户在面板点停止后，手机输入被拒（原因同 A1 的 `drop`）；用户在面板输入一轮后，手机输入恢复 | PASS |
| B13 原端生命周期 | 关闭对话标签页即结束 claude 进程，收到 `SessionEnd(reason: other)`；之后的手机输入投给已退出进程的长轮询，被重新入队，无人取走 | PASS（Bridge 需据 `SessionEnd` 标记为不可控制） |
| B15 插件加载 | project scope 安装后，新开的面板会话直接加载；未测已打开面板的 reload | PARTIAL |

扩展新会话的权限模式显示为 **Auto**，没有采用 project settings 的 `defaultMode: default`。Auto 下审批由分类器决定，手机端多数时候收不到审批；要用户手动切到 Manual 才会出现审批框。

## 5. Codex

由并行的子会话执行。脚本均在 `scripts/codex-attach-spike/`：

- `bridge_probe.py`：C1，多个 WebSocket 客户端扮演手机；
- `embedded_hooks_probe.py`：C2；
- `bridge_hook.py`：C2 / C3 共用的文件桥 hook。

hook 的输出格式按源码确认（tag `rust-v0.163.0`）：

- `codex-rs/hooks/src/schema.rs` 的 `PermissionRequestCommandOutputWire`：`hookSpecificOutput.decision.behavior` 为 `allow` / `deny`；`updatedInput` / `updatedPermissions` / `interrupt: true` 目前一律 fail closed；
- `StopCommandOutputWire`；
- 审批顺序见 `codex-rs/core/src/tools/approvals.rs`：先跑 PermissionRequest hooks，hook 没有给出决定才进入 Guardian / 用户审批。

C1 的参数名以 `codex app-server generate-json-schema --experimental` 的输出为准。
运行批次：`smoke`、`c1`（全量）、`c1b`、`c1c`（复跑）、`c2b`（C2 有效结果；`c2-attempt2` 失败，见 §9）。

### 5.1 C1 Codex CLI，共享 daemon

```text
入口编号 / 产品与版本 / 操作系统：C1 / codex-cli 0.163.0 / macOS 27.0.1 arm64
CLI 路径 / daemon 版本 / 模式：~/.local/bin/codex / daemon 0.163.0（由本轮 TUI 自动拉起，每批运行一次：PID 18044、20401、37328、45412）/
  `codex -a on-request -s read-only`，屏幕上没有 "Running without the shared background server"
Plugin：控制链路不需要插件；meerkat-link 已装且信任（仅观察）
Workspace / thread id / runtime：codex/<批次>/ws；见下表；runtime = daemon 进程
模拟手机使用的接口 / 是否经过真实 Meerkat Bridge：WebSocket 直连 ~/.codex/app-server-control/app-server-control.sock，initialize 声明 experimentalApi / 否
证据：codex/<批次>/run/frames-*.jsonl、screens.txt、results.json
```

| 用例 | 步骤与唯一标记 | 实际 | 结果 |
| --- | --- | --- | --- |
| B01 身份与发现 | 同一 ws 起 TUI-1（`TUI-ONE-EB6EB0`）与 TUI-2（`TUI-TWO-54F355`），客户端 `thread/loaded/list` + `thread/read` | c1：TUI PID 20364 / 20666，daemon 20401，thread `01a155dd-1d89-76c1-b9d2-3f8c1e6011e4` / `01a155dd-3274-7870-9727-7a727def549e`；同 cwd 共 4 个 loaded thread，另 2 个是 `ephemeral: true`、无 path 的辅助 thread。thread 字段有 `id`、`sessionId`、`path`、`preview`、`originator: "codex-tui"`，**没有 TUI PID**：只能靠 thread id 区分，无法对应到具体终端窗口 | PASS |
| B02 热接入历史 | TUI 完成一轮后，客户端 `thread/resume`（`excludeTurns: true` + `initialTurnsPage {itemsView: "full"}`） | 返回该轮的 agentMessage，状态 idle，带 `model`、`approvalPolicy`、`sandbox` | PASS |
| B03 中途加入 | TUI 输入 "1..160 + END"，客户端 A 收到 ≥15 个 delta 后客户端 B 再 `thread/resume` | B 的快照里进行中的轮次只有 userMessage，**不含已流出的那部分 agentMessage**；之后 B 收到 299 个 delta（511 字符），而 final 有 535 字符：**缺少加入前的 24 字符，但没有重复**；B 收不到该 item 的 `item/started`，但会收到带全文的 `item/completed`，可以据此补齐。全程订阅的 A 拼接出的增量等于 final | PARTIAL |
| B04 空闲补充输入 | 客户端 `turn/start`（`CLIENT-B04-…`，带 `clientUserMessageId`） | 1 个 `turn/started`、1 个 userMessage（回显 `clientId`），TUI 显示这条提问和回答，**没有来源标记** | PASS |
| B04 补充：ACK 前断开 | (1)(2) 发出 `turn/start` 后不发 close 帧直接断开；(3) 收到 `turn/started` 后、读到响应前断开；随后新客户端按 `clientUserMessageId` 查 `thread/turns/list`，再用同一 id 重发 | (1)(2) 两次都**没有执行**，daemon 随连接丢弃了请求，按 clientId 查不到；(3) 执行了一次，能按 `clientId` 找到所在轮次和状态。**用同一 `clientUserMessageId` 重发会再执行一轮**（c1b：两轮带同一 clientId），daemon 不去重 | PASS（可查询）/ 不去重是已知限制 |
| B05 忙碌补充输入 | 客户端起 "1..250" 的长轮，中途客户端再 `turn/start`，随后 TUI 也输入 | 第二个 `turn/start` 不报错，响应即进行中轮次的 id，**并入当前轮**（效果同 steer）；TUI 回车同样并入；全程只有 1 个 turn、3 个 userMessage | PASS |
| B06 远端允许 | `mkdir codex-b06-allow` | `item/commandExecution/requestApproval`，**`availableDecisions = ["accept", {"acceptWithExecpolicyAmendment": …}, "cancel"]`，没有 `decline`**；TUI 同时显示审批框，客户端 accept 后收到 `serverRequest/resolved`，TUI 的框消失，目录存在 | PASS |
| B06 远端拒绝 | `mkdir codex-b06-deny` | 只有 `cancel` 可用：整轮立即 `interrupted`，目录不存在，TUI 显示 "Conversation interrupted"。**远端没有"拒绝这条命令、任务继续"的选项** | PASS（语义为中断） |
| B07 双端竞争 | (a) 远端先答见 B06；(b) TUI 先按 y，随后客户端对同一 id 发迟到的 `cancel`；(c) 客户端 `cancel` 与 TUI `y` 同时发出 | (b) 客户端收到 `serverRequest/resolved`，迟到的 `cancel` 没有任何返回或错误帧，命令已执行，daemon 静默忽略；(c) cancel 先到：轮次 interrupted、目录不存在，`serverRequest/resolved` 只有 1 次 | PASS |
| B08 问题回答 | `turn/start` 带 `collaborationMode {mode: "plan", …}`，让模型用 `request_user_input` 问颜色 | 收到 `item/tool/requestUserInput`（`isBlocking: true`，选项 Red/Blue，`isOther: true`），线程状态 `waitingOnUserInput`；TUI 同时显示问题；客户端回 `{"answers": {"colour": {"answers": ["Blue"]}}}` 后收到 `serverRequest/resolved`，TUI 的问题消失，回答 "Blue"。schema 只有单选、"Other" 文本和 secret，**没有多选**；切换的 collaborationMode 粘在线程上，TUI 底栏随之显示 "Plan mode" | PASS |
| B09 远端中断：生成中 | 长故事输出中 `turn/interrupt` | 响应 `{}` 后 0.03 s 收到 `turn/completed status=interrupted`，之后没有 delta | PASS |
| B09 远端中断：工具执行中 | `sleep 37; echo SLEPT` 运行中 `turn/interrupt`；对照：TUI Esc | **轮次立即 `interrupted`，但命令进程继续运行**，`thread/backgroundTerminals/list` 能列出它；调用 `thread/backgroundTerminals/terminate` 返回 `{"terminated": true}` 后进程才消失。**TUI Esc 同样不停命令**：33 s 后该 item `completed, exitCode 0` | FAIL（需额外 terminate） |
| B09 远端中断：等待审批 | 审批框出现后 `turn/interrupt` | `interrupted`，同一 requestId 的 `serverRequest/resolved`，TUI 框消失，目录不存在 | PASS |
| B10 原端中断后继续 | 客户端的长轮中 TUI 按 Esc，再由客户端 `turn/start` | Esc 的那一轮 `interrupted`，新的一轮正常完成；没有 Claude 那样的限制 | PASS |
| B11 控制端断线（输出中） | 客户端 E 起长轮，收到首个 delta 后关闭；空闲后客户端 F 重连 | 轮次照常完成；F 的 `thread/resume` 拿到全文。**断线期间的 delta 不会作为事件重放**，只能从持久化的 item 补齐 | PASS |
| B11/B12 断线（待审批） | 客户端 G 收到审批后不发 close 直接断开，新客户端 H `thread/resume` | H 的 resume 结果为 `active + waitingOnApproval`，随后收到**同一 JSON-RPC id** 的 `requestApproval` 重放；H accept 后执行 | PASS |
| B12 已结束的审批不复活 | 客户端 I 断开后在 TUI 按 y，新客户端 J 重连 | c1c：J 加入时线程已 idle，没有重放，目录存在。c1、c1b 两次 FAIL，原因是前面 B16 留下的子 agent 残留框吃掉了 TUI 的 y | PASS |
| B12 Bridge 重启 | C1 的 Bridge 就是客户端进程，重启即断开再连接；身份以 thread id 恢复 | 同上两行；不需要插件重连 | PASS |
| B13 原端生命周期 | TUI-2 `/quit` 后看 `thread/loaded/list`，客户端在该 thread 上 `turn/start` | **TUI 退出后 thread 仍加载在 daemon 上（idle），客户端可以继续发起轮次并完成**，所以 UI 关闭 ≠ runtime 结束。session 结束发生在 daemon 卸载线程时（空闲 30 分钟、归档或删除），本轮没有等；冷恢复未单独测 | PASS（冷恢复 NOT RUN） |
| B14 daemon 故障 | — | 真实 daemon，用户没有选隔离实例 | BLOCKED |
| B15 插件安装与加载 | — | C1 控制链路不需要插件；meerkat-link 的安装与信任见旧证据 | 不适用 |
| B16 子 agent | 让主 agent 起一个子 agent 执行 `mkdir codex-b16-sub` | 父线程的订阅者收到子线程的 `requestApproval`（`threadId` 为子线程；子线程 `turn/started` 的 `rootTurnId` 为父轮次）；`thread/read` 子线程可见 `parentThreadId`、`source.subAgent`；**等待审批的 flag 只出现在子线程，父线程显示为 `active, []`**；父 agent 一直等到子 agent 完成才结束；客户端 accept 后子线程执行完成。**TUI 缺陷**：TUI 也显示子 agent 的审批框，但客户端答复后不撤销这个框，之后 TUI 里按 y 会被它吃掉，按 Esc 只显示 "Not available in TUI yet for thread <子线程>" | PARTIAL（协议 PASS / TUI 残留框 FAIL） |

### 5.2 C2 Codex CLI，embedded（只靠 hooks）

```text
入口编号 / 产品与版本：C2 / codex-cli 0.163.0
模式：TUI 内嵌 app-server，`codex -a on-request -s read-only -c model_reasoning_effort="low"`（-c 即让它进入 embedded）
Plugin / 信任：workspace 的 .codex/hooks.json 共 8 个 handler；经 TUI 的正式审核信任（目录 "Trust and continue"，再在
  "Hooks need review" 选 "Trust all and continue"），未用 --dangerously-bypass-hook-trust
Workspace / thread id / runtime：codex/c2b/ws / 01a155fb-5205-73b0-8afd-ec9923545b66 / TUI 进程 PID 65294（hook 的 ppid 即此 PID）
模拟手机 / 真实 Bridge：bridge_hook.py 文件桥 / 否
证据：codex/c2b/bridge/events.jsonl、codex/c2b/run/screens.txt
```

| 用例 | 实际 | 结果 |
| --- | --- | --- |
| B01 身份 | hook 输入带 `session_id`（即 thread id）和 `transcript_path`；**hook 进程的父进程就是 TUI**，embedded 下可以把会话对应到具体 TUI 进程（daemon 模式下 hook 跑在 daemon 里，做不到） | PASS |
| B03 实时输出 | 没有增量，只有 Stop 的 `last_assistant_message` | PARTIAL |
| B04 空闲补充输入 | 空闲时往 inbox 投递，20 s 内没有任何 hook 触发，会话不动。变通办法是让 Stop hook 挂着等 inbox，但这会让轮次一直处于运行中，不能当作空闲注入 | FAIL |
| B05 忙碌补充输入 | 先投递的消息在下一次 Stop 被取走，`{"decision": "block", "reason": …}` 让模型立刻续写；TUI 显示为 "• Blocked by hook └ <消息>"，不是用户消息 | PARTIAL |
| B06 远端允许/拒绝 | PermissionRequest hook 等待远端时，**TUI 不显示审批框**（只显示 "Running hooks"）；allow 后执行；deny（带 message）后命令未执行，模型转述被手机拒绝。hook 输入没有 tool_use_id 和决定列表，输出只有 allow / deny | PASS |
| B07 双端竞争 | 没有并行：hook 先跑，`perm_wait=6` 超时不答，6.1 s 后 TUI 才弹框，此时在 TUI 按 y 生效；之后写入的远端决定没人读。手机等待期间终端无法审批，超时后手机也无法审批 | PARTIAL（串行回落） |
| B08 问题回答 | 未测；旧证据：`request_user_input` 只触发 PreToolUse，hook 没有回答字段 | 旧：无通道 |
| B09 远端中断 | 无通道：hook 输出不能停止轮次（`interrupt: true` fail closed）；TUI Esc 只产生 `Interrupt` hook，没有 Stop | FAIL |
| B10 原端中断后继续 | Esc 后没有 Stop，inbox 要等到终端下一轮结束才会被取走 | FAIL |
| B11/B12 | 每个事件一个 hook 进程，没有持久连接可断开重连；桥不在线时 perm hook 超时回落到 TUI 审批 | 不适用 |
| B13 生命周期 | `/quit` 后 TUI 进程退出，`SessionEnd` hook 触发；thread 不再加载在任何进程里，只能冷恢复 | 观察 |
| B15 安装与加载 | 项目级 hooks 先要目录信任，再要 "Hooks need review" 选 "Trust all and continue" 并回车确认；信任后本次会话立即生效，写入 `config.toml` 的 `[hooks.state."<ws>/.codex/hooks.json:<事件>:0:0"]` 与 `[projects."<ws>"]` | PARTIAL |

### 5.3 C3 Codex 桌面 App（ChatGPT.app）

```text
入口编号 / 产品与版本：C3 / ChatGPT.app 26.1013.40934（com.openai.codex），内置 codex-cli 0.163.0-alpha.10.2
runtime：App 私有的 stdio app-server（PID 28897，2026-10-19 14:12 启动），不使用共享 daemon
Plugin / 信任：临时 workspace 的项目级 .codex/hooks.json（bridge_hook.py：PermissionRequest 等远端决定，Stop 取 inbox，其余只记录）；
  `codex app <ws>` 打开，用户在 App 中信任文件夹与 hooks，审批模式选「需要批准」
Workspace / thread id：c3/ws / 01a15605-84e1-7351-93e3-d7307eaee8fb（用户在 App 中发起）
模拟手机 / 真实 Bridge：文件桥 / 否
用户配合：信任、选择审批模式、发 4 条消息、在 App 中批准一次、最后在 App 中永久删除该对话
证据：codex/c3-app/events.jsonl、requests/、decisions/
```

| 用例 | 步骤 | 实际 | 结果 |
| --- | --- | --- | --- |
| 接入 | 发 `Reply with exactly C3-READY …` | `SessionStart` / `UserPromptSubmit` / `Stop` 都执行，hook 的 ppid 是 App 的 app-server（28897），所有 App 会话共用这一个 runtime 进程；`permission_mode: default`。**用户发消息前，App 已在该项目里自动跑了一个后台线程**（`01a15604-ac75…`，`permission_mode: bypassPermissions`，结尾 `{"suggestions":[]}`），它同样触发用户 hooks | — |
| B01 身份 | — | 用 `session_id` 能区分会话，但无法对应到窗口或进程；App 的后台线程需要另行过滤 | PASS |
| B06 远端允许 | 让模型以提升权限执行 `mkdir c3-allow` | hook 等待期间 App 只显示「正在思考」，**没有审批框**；远端 allow 后执行，回复 DONE | PASS |
| B06 远端拒绝 | 同上，`mkdir c3-deny` | 远端 deny（带 message）后目录未创建，**这一轮没有中断**，模型说明 "declined from your phone"：只拒这一条命令 | PASS |
| B07 原端处理 | `perm_wait` 改为 8 s，`mkdir c3-local` | hook 8 s 超时后 App 弹出自己的审批框，用户批准后执行；与 C2 一样串行 | PARTIAL（串行回落） |
| B05 补充输入 | 同一轮前把 `Reply with exactly C3-STOP-INJECT …` 放进 inbox | 这一轮 `Stop` 时 hook 返回 block，模型立刻续写，回复 `C3-STOP-INJECT`；第二次 Stop 带 `stop_hook_active: true`。App 把它显示成一条用户消息气泡，下方标注「钩子反馈」 | PARTIAL（只在轮次结束时） |
| B15 信任与加载 | — | App 中信任后写入 `config.toml`：`[projects."<ws>"]` 与 8 条 `[hooks.state."<ws>/.codex/hooks.json:…"]`；新对话立即生效 | PARTIAL |
| 其余 | — | 空闲输入、远端中断、问题回答在结构上与 C2 相同（没有通道），本轮未单独测 | 未执行 |

旧证据（2026-10-18）：App 在信任后执行用户 hooks；「帮我审批」模式下 `PermissionRequest` 照样触发，随后被自动审批放行。所以 `PermissionRequest` 只表示「审批开始」，不能直接据此提醒用户。

## 6. 旧证据与本轮复核

| 项 | 旧证据（版本） | 本轮 |
| --- | --- | --- |
| Claude mod：注入、流式、classic 审批与竞争、终端 Esc 后被拒 | claude-attach-spike（2.1.302） | 2.1.303 复核一致 |
| Claude：终端先答时处理函数收不到 abort | claude-attach-spike（2.1.302） | 2.1.303 仍然如此 |
| Claude settings hooks 降级 | claude-attach-spike（2.1.302） | 2.1.303 复核一致 |
| Claude：远端中断、AskUserQuestion、VS Code、`/reload-plugins` | 未验证 | 首次实测（见 §4） |
| Codex 客户端加入、双向输入、审批竞争、steer、Esc 后继续、加入时重放待审批、轮中 `turn/start` 并入 | codex-attach-spike（0.163.0-alpha.10.2）、Session Link 3（0.163.0） | 0.163.0 复核一致 |
| Codex embedded / App 的 hooks | codex-attach-spike（观察为主） | 首次实测双向：allow / deny、Stop 续写可用；无空闲注入、无中断 |
| Codex `request_user_input` | 只在 embedded + `--enable` 下观察到 PreToolUse | 首次在 daemon 上走通远端回答（plan 模式） |

## 7. 跨链路发现与 Bridge 设计要求

1. **「停止」不等于正在执行的命令已停止**（两个 provider 都是）。
   - Codex：`turn/interrupt` 与 TUI Esc 都把命令转为后台终端继续执行，需要再调 `thread/backgroundTerminals/terminate`。
   - Claude：`$.turn.abort` 把 Bash 转为后台 shell，完成后还会唤醒会话再跑一轮，而终端 Esc 会杀掉进程。

   手机端的停止要么分成两步（停止轮次 + 终止后台命令），要么在工具执行中如实提示「命令仍在运行」。Claude 侧在找到停止接口之前，工具执行中不应提供看似完整的停止。
2. **审批结果以 runtime 的事件为准**。
   - Claude classic 处理函数在终端已答后仍可能返回远端决定，引擎会忽略它，所以 mod 报的 resolved 不等于已生效，Bridge 要用 `PostToolUse`、主循环 `turn.complete` 和子 agent 的 `SubagentStop` 来撤销。
   - Codex 以 `serverRequest/resolved` 为准，迟到的回答被静默忽略。
   - 两边都要按 agent / 子线程撤销：主 agent 结束不能清掉子 agent 的待审批。Codex 父线程不带等待标志，要按子线程判断。
3. **拒绝语义不同**。Codex daemon 的命令审批只有 `cancel`（中断整轮）；Claude classic、Codex hooks（C2/C3）的 deny 是只拒这一条。手机按钮要按实际可用的决定渲染。
4. **幂等和投递由 Bridge 负责**。
   - Codex daemon 不对 `clientUserMessageId` 去重，连接在响应前断开时，请求可能被丢弃也可能已执行，只能先查 `thread/turns/list` 再决定是否重发。
   - Claude 的 mod 自己发起的输入不经过 `prompt.submit` hook，对应关系要靠 mod 上报。
   - 投递要按连接 / 进程区分：Claude 冷恢复沿用同一 session id，旧进程的长轮询可能吞掉命令。投递失败要重新入队，最好由 mod 确认收到。
5. **重连与补发**。
   - Claude 侧要由 mod 自己缓存与重连（spike 已证明可行：outbox + `seq`，重连后重新登记待审批）。
   - Codex 侧 daemon 会在 resume 时重放待审批，但断线期间的 delta 不会重放，中途加入也缺少加入前的文字，要用 `item/completed` 或 `thread/turns/list` 补齐。
6. **会话归属与过滤**。
   - Codex daemon 的 thread 不带 TUI PID，Claude 的 mod 连接可以拿到对端 PID。
   - Codex App 会在项目里自行跑后台线程（`bypassPermissions`），这类线程同样触发 hooks，Bridge 必须过滤，不能当成用户会话。
   - 收到 `SessionEnd` 后要把会话标为不可控制。
7. **原端可见性**。
   - Claude 的远端输入显示为 "Prompt from the … plugin"，远端中断没有标记。
   - Codex 的远端输入没有来源标记，App 中的 Stop 续写标为「钩子反馈」。
8. **前提条件要在 UI 中说明**：
   - Codex：daemon 必须在运行，且用户启动 TUI 时不带 `-c` / `--enable` / `--disable` / `--search`。
   - VS Code：权限模式默认是 Auto。
   - Claude：组织托管时用户自装插件的 `classic.*` 不运行；mod API 标注 EARLY ACCESS，需要按已验证版本做健康检查。

## 8. 首期支持建议

- **热桥接首期只开放 C1 与 A1**，按 §7 落实停止、拒绝、幂等、撤销与补发的处理，并把这些限制如实显示：原端停止后需要回到原端继续；停止可能不会终止正在执行的命令；Codex 拒绝会中断整轮。
- **A4 作为 beta**：机制与 A1 相同，但要提示把权限模式切到 Manual，并补测 deny、多选问题、Bridge 重启与 reload。
- **C2 / C3 / A2 只提供观察、提醒和审批**（审批与终端串行，hook 等待期间原端没有审批框，等待时长要短），不显示输入和停止按钮。
- **A3** 待安装 Claude Desktop 后再测。
- 需要用户决定：**Codex daemon 未运行时，是否允许 Meerkat 拉起它**。拉起后用户自己的 `codex` 也会自动加入，但 daemon 会加载完整的用户配置（MCP、插件、`notify`），还会附带启动一个 `daemon stop` 停不掉的更新进程（见 §9）。不拉起的话，C1 只在用户的 Codex 已经启动过 daemon 时可用。
- 暂不需要「托管启动」方案，也不需要自研 harness。

## 9. 复现命令与清理

> 2026-11-03：`scripts/claude-attach-spike/` 与 `scripts/codex-attach-spike/` 已删除，复现前用
> `git checkout cba90e1 -- scripts/claude-attach-spike scripts/codex-attach-spike` 取回。

```sh
# A1：原有覆盖（计划第二阶段）与本轮补测
SPIKE_APPROVAL_VIA=classic uv run --with pyte python3 scripts/claude-attach-spike/driver.py <临时目录> idle allow fallback race-remote race-local busy typed deny interrupt
uv run --with pyte python3 scripts/claude-attach-spike/bridge_probe.py <临时目录>             # B01–B13、B16 与 Esc 对照
uv run --with pyte python3 scripts/claude-attach-spike/bridge_probe.py <临时目录> b15         # 官方安装与 reload（会短暂写入插件登记）
# A2
SPIKE_MODE=hooks uv run --with pyte python3 scripts/claude-attach-spike/driver.py <临时目录> idle allow fallback race-remote race-local busy typed deny interrupt
# A4 / A3：在 GUI 中操作，手机一侧用 phone.py 驱动已运行的 fake_host.py
uv run python3 scripts/claude-attach-spike/fake_host.py <socket> <events.jsonl>
uv run python3 scripts/claude-attach-spike/phone.py <socket> <events.jsonl> sessions|prompt|abort|history|pending|allow|deny|tail
# C1（会自动拉起共享 daemon）、C2
uv run --with pyte --with websockets python3 scripts/codex-attach-spike/bridge_probe.py <临时目录> [用例 …]
uv run --with pyte python3 scripts/codex-attach-spike/embedded_hooks_probe.py <临时目录>
```

清理与复查：

- Claude：本轮 16 个会话目录（`~/.claude/projects/` 与 `/private/tmp/claude-501/` 下各 8 个）和 `~/.claude/history.jsonl` 中的 10 行测试输入，由用户用清理脚本删除（auto mode 不允许本会话直接改动 transcript）。复查 `~/.claude/projects` 中已没有本轮目录。插件登记文件见 §4.1 B15 与 §4.4。
- Codex thread：本轮持久化的 thread 已经全部删除，C1 经 daemon `thread/delete`，C2 经私有 stdio app-server，C3 由用户在 App 中永久删除。按 cwd 的 `thread/list`（含归档）为空，`state_5.sqlite` 的 `threads` 运行前后都是 725。子 agent thread 与 TUI 的 ephemeral 辅助 thread 没有持久化，daemon 停止后消失。App 的后台建议线程在 sessions、`state_5.sqlite`、`session_index.jsonl` 中都没有记录。Codex App 没有导入本轮的 Claude 会话。
- `~/.codex/config.toml`：embedded TUI 除了写入临时目录的信任条目，还把 `[tui]` 挪到了文件末尾，把 `model_availability_nux` 计数从 1 改为 3。
  C2 第一次尝试在 hooks 审核页只按了 "2" 没有回车，之后的输入落进审核页，多写了一行 meerkat-link `pre_tool_use` 的 `enabled = true`（与默认值相同）。
  经用户同意，用运行前的备份整体恢复。C3 写入的信任条目也同样恢复，最终与本轮开始前逐字节一致。`~/.codex/history.jsonl` 前后一致。
- Codex daemon：运行前未运行，本轮每次结束时确认没有其他客户端和外部 thread，再执行 `daemon stop`。
  **遗留**：拉起 daemon 时同时启动的 `codex app-server daemon pid-update-loop`，`daemon stop` 不会停止它（0.163.0，也没有命令能停）。经用户同意，对本轮启动的 PID 18099 发送了 SIGTERM。
- 未运行 Meerkat；没有动 ChatGPT.app 的私有 app-server，也没有用户已有的会话参与测试。

## 10. 未执行与下一轮

- A3 Claude Desktop：需要先安装。
- B14：Codex 需要隔离的 daemon 实例（例如独立的 `CODEX_HOME`，由用户单独登录）；Claude 需要做 SIGKILL 等异常退出。
- A4：deny、多选与自由文本问题、Bridge 重启、已打开面板的 `/reload-plugins`。
- C1：冷恢复（daemon 卸载线程后 `thread/resume`）、`item/fileChange/requestApproval`、MCP elicitation。
- Claude 组织托管环境下 `classic.*` 的实际表现；寻找停止后台 shell 的受支持方式。
- 真实 Meerkat Bridge（会话控制协议）实现后，按本文用例重跑，并做真实手机与网络联调。
