# 通知链路真实环境验证

日期：2026-10-18。设计：`docs/superpowers/specs/2026-10-18-attention-notifications-design.md`；计划：`docs/superpowers/plans/2026-10-18-attention-notifications.md` Task 8。

## 环境

| 项 | 版本 |
|----|------|
| macOS | 27.0.1 |
| Claude Code | 2.1.302（用户默认权限模式为 auto） |
| Codex CLI | 0.163.0（共享 daemon 已在运行） |
| Codex App（ChatGPT.app） | 26.1013.40934 |
| WezTerm | 20240203-110809-5046fc22 |
| Meerkat | `feat/attention-notifications` 打包的 `dist/Meerkat.app`，`--config-dir` 指向临时目录；`link.sock` 在真实的 `~/Library/Application Support/Meerkat/` |

验证前备份了 `~/.codex/config.toml`、`~/.claude/settings.json`、`~/.claude/plugins/{known_marketplaces,installed_plugins}.json`。
测试会话在 WezTerm 的一个新窗口中用 `wezterm cli spawn … -- claude|codex "<提示>"` 启动，工作目录都是临时目录；
审批、回答与 Esc 由用户在终端或 App 中操作（不代用户批准）。会话内容用只读的 `wezterm cli get-text` 查看，
Meerkat 界面用截图查看（Meerkat 窗口不接受自动点击，界面操作由用户完成）。

## 安装

在 Meerkat 主区域顶部的提示中点「安装」（Claude Code、Codex 各一次）。

| 项 | 结果 |
|----|------|
| Claude Code | `settings.json` 增加 `enabledPlugins."meerkat-link@meerkat"` 与 `extraKnownMarketplaces.meerkat`（directory 源指向 `…/Meerkat/integrations/claude`），其余不变 |
| Codex | `config.toml` 增加 `[marketplaces.meerkat]`（local 源）、`[plugins."meerkat-link@meerkat"] enabled = true`，以及 8 条 `[hooks.state."meerkat-link@meerkat:hooks/hooks.json:<event>:0:0"] trusted_hash`，其余内容不变 |
| 转发脚本 | `…/Meerkat/bin/meerkat-hook`，0755 |
| 信任 | 用户在 Codex 中点「全部信任」，8 条信任条目在安装后 25 s 写入（之后改为“安装并信任”，见 F6） |
| 新会话加载 | 新起的 Claude、Codex TUI（嵌入与共享 daemon）与 Codex App 对话都立即上报，daemon 与 App 不需要重启 |

## 验收（spec §10）

| # | 场景 | 结果 |
|---|------|------|
| 1 | Codex TUI（共享 daemon）等审批 | 约 6 s 后列出「等审批」，摘要 `Bash: mkdir codex-notify`，位置为 WezTerm 窗口 / 标签（同目录只有它一个 Codex 时按 cwd 定位成功）；同目录有两个 Codex 会话时位置为「终端」且无跳转按钮 |
| 1 | Claude 等审批（`--permission-mode default`） | 列出「等审批」，摘要 `Bash: mkdir approved2`，位置正确，「跳转」切到该标签 |
| 1 | 跳转 | 窗口可见时切换窗口与标签并把 WezTerm 带到前台；**窗口最小化时不会恢复**（见“发现与修复”） |
| 2 | 在终端批准 | Claude、Codex 都变为已处理，随后出现「跑完一轮」 |
| 3 | Claude `AskUserQuestion`、Codex `request_user_input` | 都列为「等回答」；回答后变为已处理并出现「跑完一轮：Red」。Codex 的问题无人回答约 2 分钟后自行结束本轮：等回答变为已处理，出现无摘要的「跑完一轮」 |
| 4 | 跑完一轮 | 终端会话、Codex App 与 meerkat 自有会话都列出；在 meerkat 中正查看的自有会话不列，离开后结束的一轮列出（位置 Meerkat，按钮「打开」） |
| 5 | Codex App | 「需要批准」：工作区内的 `mkdir` 不需要审批；`curl -sI https://example.com` 列为「等审批 · Codex App」，「跳转」打开对应对话，批准后变为已处理。「帮我审批」：短命令自动放行，不出现；`sleep 20 && curl …` 在执行期间出现等审批，结束后变为已处理（已知误判） |
| 6 | Esc | Codex：审批时按 Esc，等审批变为已处理，无新条目。Claude：审批时按 Esc，等审批**未**变为已处理（见“发现与修复”） |
| 7 | Meerkat 未运行 | 正常退出后 `link.sock` 被删除；hook 命令 10 次平均 8.2 ms、均 exit 0；Claude 与 Codex 会话正常完成，无与 hook 相关的报错（Codex 状态栏的警告来自 MCP 凭据存储与其他插件的图标路径） |
| 8 | 重启 | 重启后列表为空；之后的新事件正常上报 |
| — | 深色模式 | 各类型颜色可读 |

## 发现与修复

| # | 发现 | 处理 | 修复后复验 |
|---|------|------|------------|
| F1 | 跳转不会恢复最小化的 WezTerm 窗口（`wezterm cli` 没有对应命令，`open -a` 只带出未最小化的窗口） | 用户决定使用 macOS 辅助功能：activate-pane 后按 WezTerm 实际显示的窗口标题找到目标窗口，取消最小化、置前并激活；未授权时请求一次授权并退回原行为 | 首次跳转弹出辅助功能授权；授权后最小化的窗口恢复并带到前台 |
| F2 | 位置文案用的是 WezTerm 内部的窗口 / 标签 id（“窗口 5 / 标签 7”），与用户看到的第 3 个标签对不上 | 改为窗口内的标签序号与窗口序号（从 1 开始，在判定位置时计算；跳转仍用 pane id） | 新窗口的两个标签显示为“窗口 4 / 标签 1、2”，与实际一致 |
| F3 | 以内联提示启动、提示中含单词 `exec` / `e` 的 Codex TUI 会被当成 `codex exec` | 只看第一个非选项参数，跳过带值的全局选项（与 `codex --help` 0.163.0 的 20 个选项一致） | 单元测试 |
| F4 | Claude 后台子代理：主代理结束本轮后的新一轮会把子代理仍在等的审批标为已处理；兄弟子代理的工具事件清掉了记住的审批内容 | 等待项与记住的审批按 `agent_id` 归属；子代理的等待只由它自己的工具事件、`SubagentStop`、Esc、会话结束或进程消失清除；插件增加上报 `SubagentStop`（0.3.0）。实测 `Notification` 不带 `agent_id` | 子代理的等待项摘要为具体命令（`Bash: mkdir sub-approved2`）；主代理在子代理等待期间又结束了一轮（17:21:25），用户约两分钟后作答，最终状态正确。中间两分钟内该项保持未处理这一点由按真实事件顺序回放的测试覆盖，现场未截图 |
| F5 | Claude 在审批框按 Esc 后等审批不变为已处理（会话记录为 “[Request interrupted by user for tool use]”，没有 Stop） | 实测：在审批框按 Esc 或选 No 时只有主代理的 `turn.complete`（reason `answer`），没有 Stop；插件把它作为 `TurnComplete` 上报，只处理主代理的等待项 | 按 Esc 后等审批变为已处理，无新条目 |
| F6 | （用户决定）Codex 安装后还要到 Codex 中信任一次 | 改为“安装并信任”：经用户点击，按 Codex 0.163.0 的算法（hook 规范化身份 JSON 的 SHA-256）写入 8 条信任条目，从不覆盖已有条目；哈希与 Codex 自己写入的 8 个逐字一致 | 见下节 |

### 修复后的安装与卸载复验

| 步骤 | 结果 |
|------|------|
| Claude「移除」→「安装」 | 插件更新为 0.3.0（`~/.claude/plugins/cache/meerkat/meerkat-link/0.3.0`） |
| Codex「移除」 | `~/.codex/config.toml` 与安装前的备份逐字节一致，权限 0600 |
| Codex「安装并信任」 | 新增 `[marketplaces.meerkat]`、`[plugins."meerkat-link@meerkat"]`，文件末尾追加 8 条信任条目（与 Codex 写入的哈希相同），其余不变，0600；提示“已安装并信任” |
| Codex 是否认可 | 新开的 Codex TUI 没有出现 hook 审核框，本轮结束后列出「跑完一轮：READY」 |

## 其他观察

- 以 `.app` 运行的 Meerkat 启动 ChatGPT.app 内置的 `codex` 作为自有会话时，macOS 请求「App 管理」权限，允许后系统要求重启 Meerkat（重启时不带原参数）。与本功能无关，记录在此。
- `wezterm cli spawn` 会把调用方（本会话）的 `CLAUDE_CODE_*` 环境变量带进新 pane，导致那两个测试会话不保存记录；之后的测试会话启动前先清除这些变量。只影响测试方式。
- 尝试临时在转发脚本外包一层日志被权限策略拒绝（用户共享文件），改用只读的 rollout 记录与会话文本判断事件顺序。

## 仍未验证

- Claude `StopFailure` 的实际触发与字段；Codex 接口出错、额度用尽时的信号（spec §13）。本次未能触发。
- `codex://threads/<id>` 在 App 未运行、对话已归档时的表现。
- 多个代理的审批在 6 s 内先后弹出时，Claude 先显示哪一个（目前取最近一次记住的审批）。
- 同标题的多个 WezTerm 窗口时辅助功能恢复的窗口是否正确；WezTerm 无响应时跳转线程的等待时长。

验证结束时两个插件保留安装（用户决定），Codex 的信任条目为 meerkat 写入。

## 已知遗留（审查后搁置，留待后续）

开发过程中审查记下、当时决定暂不处理的问题。2026-10-18 按 main（`e6103f9`）逐条核对过，后续修复中已解决的不再列出。
现场未能验证的场景见上一节。

### 行为

- [x] `src/state.rs` `AgentApproval`：在 meerkat 里回答或取消一个审批，就把整个会话的「等审批」标为已处理，
  即使同一会话还有别的审批没答。已修复：改列剩下最近的一个，最后一个回答送达时才标为已处理（spec §6.4）。
- [ ] `src/host/attention.rs`：多个代理的审批重叠时，不带 `agent_id` 的 `Notification` 取最近记住的审批，
  而 Claude 可能先显示最早的那个，摘要会对不上。
- [ ] `src/host/attention.rs`：子代理的 `SubagentStop` 丢失（旧版 0.2.0 插件、上报失败）时没有兜底，它的等审批一直待处理；
  可在主代理 `Stop` / `SubagentStop` 时按 `background_tasks` 清理。
- [ ] `src/host/attention.rs`：Codex `request_user_input` 没有 `questions[0].question` 时摘要为空。
- [x] `src/host/attention.rs`：带 `agent_id` 的 `StopFailure` 按主代理处理，会把主代理仍在等的审批标为已处理。
  已修复：只处理该子代理的项，不列出错中断（spec §5.3）。
- [ ] `src/host/attention.rs`：`PermissionDenied` 是否带 `agent_id` 未实测（spec §5.3 写的是带）。
- [ ] `src/host/attention.rs`：超过 200 条上限时只淘汰最旧的已处理项；全部待处理时不淘汰，列表继续增长。
- [ ] `src/host/attention.rs`：meerkat 自有 Codex 会话的文件修改审批只有 `grantRoot` / `reason`（app-server 0.163.0），摘要说不出改哪个文件。
- [ ] `src/host/locate/ax.rs` `raise_windows`：多个同标题窗口按从前到后的顺序依次置前，结果最靠后的那个落在最前面。
  不能简单倒序：最小化的目标窗口排在后面，倒序后反而会被另一个同标题的可见窗口盖住；要先能分辨哪个窗口装着该 pane。
- [ ] `src/host/locate/ax.rs`：没有调用 `AXUIElementSetMessagingTimeout`，WezTerm 无响应时跳转线程每次调用都要等到默认超时（约 6 s），
  按窗口数和重试次数累计。
- [ ] `src/host/locate.rs`：共享 daemon 按 cwd 字符串精确匹配 pane，经 symlink 或带末尾斜杠的路径匹配不上，位置退回「终端」。
- [ ] `src/host/locate.rs`：daemon 路径对每个 pane 跑一次 `ps -t`（各自 3 s 截止），没有总时间预算；
  `src/host/link.rs` 只有一个 dispatch 线程，一次慢的定位会推迟之后所有上报。
- [ ] `src/host/locate.rs` `CODEX_VALUE_OPTIONS`：带值选项按 Codex 0.163.0 的 `--help` 写死，以后新增的带值选项会让 exec 判断出错。
- [ ] `integrations/claude/meerkat-link/hooks/register.ts`：上报不等待完成，事件到达顺序可能错乱（风险低）；按会话递增的序号推迟到计划 4。
- [ ] 插件版本：没有实现 spec §8 的已安装版本比对，旧版插件会一直运行到用户重装（计划 4）；
  Codex 插件的行为改过，`plugin.json` 仍是 0.1.0。
- [ ] `src/state.rs`：「待信任」只在下次检测运行时时刷新，在 Codex 里信任后 meerkat 不会自己更新；
  状态为不可用时，除「检测运行时」外没有重试入口。
- [x] `src/integrations.rs`：`trusted_hash` 不是字符串时状态一直是「待信任」，而点「信任」不会覆盖已有条目，什么也不写，无法脱出。
  已修复：按「已有条目但不是 meerkat 算出的哈希」处理，显示已安装，不再提供「信任」。
- [ ] `src/integrations.rs`：不读 hook 的 `enabled`，用户在 Codex 里关掉某个 hook 后仍显示「已信任」，对应的通知不会来。
- [ ] `src/integrations.rs` `Process`：调用 CLI 时没有 `launch_env` 的 PATH 补全，登录环境取不到时 npm 安装的 `claude` 可能找不到 `node`。
- [ ] `src/integrations.rs`：`marketplace list --json` 严格按数组解析，输出格式一变安装就中止；
  同一插件在多个 scope 都有记录时，只要一条启用就算已启用。
- [ ] `src/chat_ui/mod.rs`：标题栏的「通知」标题没有限宽，窗口很窄时可能与左侧内容重叠。
- [ ] 待定（spec 未规定）：已处理的行仍显示「跳转 / 打开」；安装提示条在通知列表和错误页上方也会显示；
  自有会话的「出错中断」只在未读时列出，外部会话的 `StopFailure` 总会列出。

### 健壮性

- [ ] `src/state.rs` `JumpToNotification`：没有发起任何跳转时也会把「跑完一轮 / 出错中断」标为已处理。
  界面只在能跳转时显示按钮，所以只有点击时 WezTerm 恰好变成找不到才会出现。
- [ ] `src/host/link.rs`：每次读有 2 s 超时，但没有整个请求的截止时间，也不限制连接线程数。
- [ ] `src/host/link.rs`：超长或非 UTF-8 的请求头行直接断开，不回 400；`reply` 的原因短语用 `_ => "Payload Too Large"` 兜底；
  `json["hook"]` 整体 clone（最多 1 MiB）。
- [ ] `src/host/link.rs`：socket 先 bind 再 chmod 0600，中间短暂是 umask 权限（所在目录只有本用户能进）；`Drop` 先比对 dev/ino 再删除，不是原子操作。
- [ ] `src/host/link.rs`：debug 构建里 dispatch 线程 panic 后不再分发，之后的上报静默丢失（release 是 `panic = "abort"`）。
- [ ] `integrations/codex/meerkat-link/hooks/hooks.json`：`exec "$f"` 本身失败时（极端情况）命令以非零状态退出。
- [ ] `src/host/locate.rs` `wezterm_binary`：只检查是文件，不检查可执行位。
- [ ] `src/integrations.rs`：`refresh_forwarder` 只比较内容，不比较 0755 权限；
  config.toml 里用内联表写的 `hooks` / `hooks.state` 检测不到，此时追加信任条目会破坏 TOML（Codex 自己不这样写）。
- [ ] `src/host/attention.rs`：`PermissionDenied` 对 Codex 也会处理等待项（目前无害）。

### 代码与测试

- [ ] `src/state.rs`：`apply_action` 里 `AgentEvent`、`JumpToNotification` 两段内联较长，可抽成 helper；
  `integration_runtime` 的下标顺序（Codex 0 / Claude 1）与 `Agent::index()` 相反；`has_dispatchable_jobs` 的文档注释过长。
- [ ] `src/chat_ui`：`notifications.rs` 与 `sidebar.rs` 各有一份 `single_line`；通知类型颜色是常量，没有接入 `Palette`（深色模式实测可读）。
- [ ] `integrations/claude/meerkat-link/hooks/register.ts`：`.catch(($, e, next) => …)` 的参数没有类型，编辑器报隐式 any。
- [ ] 测试：没有 meerkat 自有 Codex 会话的完整通知流程测试；`link_starts_once_the_login_environment_is_known` 里的 wezterm 断言是同义反复；
  `State::session_title` 的原生会话分支没有测试，「无徽标」断言偏弱。
- [ ] 测试：`tests/attention.rs` 的回放测试里 `Notification` 排在 `SubagentStop` / `UserPromptSubmit` 之前，与真实日志的顺序相反。
- [ ] 测试：`tests/link.rs` 的 curl 用例断言耗时小于 1 s，机器忙时可能偶发失败，没有 curl 时直接 panic；「body 不缓冲」的注释没有断言；
  `tests/locate.rs` 没有覆盖 `proc::run` 的超时与 kill，`wezterm_binary` 的回退断言在没装 WezTerm 时等于没断言。
