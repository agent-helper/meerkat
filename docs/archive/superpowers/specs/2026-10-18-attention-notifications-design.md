# 通知链路设计（Attention Notifications）

日期：2026-10-18。状态：已实施（2026-10-18，分支 `feat/attention-notifications`；真实环境验证见
[通知链路验证记录](../../verification/attention-notifications-results.md)）。
关联：[Session Link 设计](2026-10-17-session-link-design.md)（§7.1 Host socket 与 meerkat-link、§9 插件安装）。
依据的实测：[Claude 接入验证](../../verification/claude-attach-spike.md)「D. 通知信号」、
[Codex 接入验证](../../verification/codex-attach-spike.md)「通知信号：hooks」及其桌面 App、官方文档对照两小节。

## 1. 目标与背景

用户在 WezTerm 里同时开着多个 agent，切到别的应用做事；其中一个停下来等审批，回来才发现，还要逐个标签找是哪一个。

本期把“哪个会话在等我、在等什么、在哪里”实时汇总进 meerkat：
Claude 与 Codex 的会话（终端里的、Codex App 里的、meerkat 自己创建的）停下来需要人时，meerkat 立即知道，
在主窗口的**通知列表**里列出来，能定位的一键跳回原会话处理。

通知列表是过渡展示：核心的提醒方式以后由桌面精灵承担（本期不做）。因此本期的重点是**链路与状态**，
列表界面从简；状态要设计成精灵、系统通知、手机推送以后都能直接消费。

## 2. 用户已确认的决定

1. 先做 meerkat 窗口内的通知列表；不做 macOS 系统通知、托盘提示、精灵提醒。
2. 进列表的四类：**等审批**、**等回答提问**、**跑完一轮**、**出错中断**。
3. 点通知**默认跳回会话最初创建的位置**（即使是可共享会话，也优先回原会话处理）；meerkat 自己创建的会话跳 meerkat。
   跳转是加分项：能定位的跳，定位不了的只显示文字。
4. 通知只在 meerkat 运行期间实时接收，只存内存；退出即清空，重启不恢复，不做历史通知。
5. 通知链路先于 Session Link 计划 3（Codex 共享 daemon）与计划 4（Claude meerkat-link 插件）实施：
   本期做 Host 接收端、只上报的精简版 meerkat-link 插件、Codex hook 转发；计划 3、4 在其上增加发消息与审批。
6. 列表放置采用方案 A：侧栏顶部「通知」入口（带未处理数），点开后主区域整页显示通知列表。
7. 覆盖范围：终端里的 Claude 与 Codex（Codex 含嵌入模式与共享 daemon）、Codex 桌面 App、meerkat 自己创建的会话。
8. Codex 的等审批接受误判（§5.2、§12）：审批后执行较久的命令，在执行期间可能显示为等审批，命令结束即变为已处理。

## 3. 非目标与反目标

**非目标（本期不做）**：系统通知、托盘、精灵；通知持久化与历史；在通知里直接审批或回复（Session Link 计划 3、4）；
Claude 的 settings hooks 兜底（不装插件的 Claude 会话本期没有通知，我的选择）；Windows（接收端用 Unix socket，
代码需能在 Windows 编译，功能以 `cfg` 关闭）；Terminal.app、iTerm2 等其他终端的跳转（只显示文字）；
用户自己按 Esc 停下的中断（用户当时在场，不通知）。

**反目标（即使能跑也算失败）**：

- 上报改变了 agent 的行为：hook 或插件做出了审批决定、输出了会被解析的内容、以非 0 退出、拖慢了会话，
  或 meerkat 未运行时让会话变慢、报错。
- 未经用户确认修改其 Claude / Codex 配置；覆盖用户已有的 `hooks.json` 或插件配置。
- 自动批准任何审批。
- 等审批、等回答的条目在对应工具执行完、新一轮开始或会话结束后仍停留在待处理（Codex 执行期间的误判见 §12，属已接受的限制）。
- 为计时或刷新而轮询并保持 UI 唤醒（违反项目规则）。
- 抓取终端画面或模拟键盘来定位、跳转。

## 4. 依据（已验证事实，摘要）

详见两份验证记录。对本设计关键的事实：

| | Claude（meerkat-link mod，`classic.*` 无需 settings hook 也触发） | Codex（hooks，嵌入 / daemon / 桌面 App 都执行） |
|---|---|---|
| 等审批 | `PermissionRequest` 立即；`Notification(permission_prompt)` 在对话框出现约 6 s 后 | `PermissionRequest` 立即；**“帮我审批”模式下也触发**，约 3.7 s 后被自动放行；hook 输入看不出审批模式 |
| 等回答 | AskUserQuestion 走审批：`PermissionRequest` 的 `tool_name = AskUserQuestion`，随后 `permission_prompt` | `request_user_input` 只触发 `PreToolUse`（`tool_input` 含问题与选项），不触发 `PermissionRequest` |
| 已处理 | `PostToolUse`、`turn.start`、`prompt.submit` | `PostToolUse`、`UserPromptSubmit` |
| 跑完一轮 | `Stop` / `turn.complete` | `Stop`（带 `last_assistant_message`） |
| 出错 | `StopFailure`（类型定义有，未实测） | **无专门 hook，未验证**（见 §13） |
| 用户中断 | `turn.complete` 的 `reason: aborted`（无 `Stop`）；在审批对话框按 Esc 或选 No：只有主循环的 `turn.complete`（`reason: answer`），无 `Stop` | `Interrupt`（无 `Stop`） |
| 会话结束 | `session.end` / `classic.SessionEnd` | `SessionEnd`：归档或删除、正常关闭、空闲 30 分钟；不等于进程退出 |

- Codex 用户 hook 必须先信任才执行；信任按 hook 定义的 hash 记录在 `config.toml`，命令一变需重新信任。
  TUI 启动时有审核对话框；桌面 App 在 设置 → 编码 → 钩子 里审核（“全部信任”），两边共享信任记录，信任后无需重启即生效。
- Codex 支持插件自带 `hooks/hooks.json`，本地 marketplace：`codex plugin marketplace add <目录>`、`codex plugin add <名>@<市场>`；
  插件 hook 安装后同样需要信任（官方文档）。
- 定位：WezTerm 中每个进程带 `WEZTERM_PANE`；Claude 活动登记 `~/.claude/sessions/<pid>.json` 的 pid → 终端设备 →
  `wezterm cli list --format json` 的 `tty_name`，可得到窗口 / 标签 / pane（本机已验证对应正确）。
  Codex App 注册 `codex://`，支持 `codex://threads/<thread id>`；hook 的 `session_id` 即 thread id（跳转本身未实测）。

## 5. 通知模型

### 5.1 一条通知

| 字段 | 说明 |
|---|---|
| 会话 | (provider, 原生 session / thread id) |
| 类型 | 等审批 / 等回答 / 跑完一轮 / 出错中断 |
| 摘要 | 等审批：工具名与命令或路径摘要；等回答：问题文本；跑完一轮：最后回复的开头；出错：错误信息 |
| 时间 | 事件到达时间，列表显示为相对时间 |
| 位置 | WezTerm（窗口 / 标签 / pane）、Codex App、meerkat、终端（未知具体位置）、未知 |
| 状态 | 待处理 / 已处理 |

列表按时间倒序；内存中最多保留 200 条，超出丢弃最旧的已处理项（我的选择）。

### 5.2 判定规则

- **等审批**
  - Claude：收到 `Notification(permission_prompt)` 时列出（Claude 只在真正弹出对话框、约 6 s 无人处理后才发）；
    类型与摘要取自同一会话最近一次 `PermissionRequest` 的工具名与输入。
  - Codex：收到 `PermissionRequest` 后计时 6 s（我的选择，参照 Claude 的 6 s）；期间该会话出现 `PostToolUse`、`Stop`、
    `Interrupt`、`UserPromptSubmit` 或 `SessionEnd` 则不列出，否则列为等审批。计时由后台定时器到点送 Action，不轮询。
    Codex 在审批之后、命令执行之前没有任何 hook，会话记录（rollout）里也没有审批结果或开始执行的记录（2026-10-18 核对三次实测的 rollout），
    因此审批后执行超过约 2 s 的命令（自动放行或用户 6 s 内批准）会在执行期间显示为等审批，`PostToolUse` 到达后变为已处理。用户已接受（决定 8）。
- **等回答**
  - Claude：同上，`PermissionRequest` 的工具为 `AskUserQuestion` 时类型为等回答；`Notification(elicitation_dialog)` 也算等回答。
  - Codex：`PreToolUse` 且 `tool_name = request_user_input` 时立即列出（总是需要人，不计时）。
- **跑完一轮**：主 agent 的 `Stop`（子 agent 的忽略）。用户正在 meerkat 里查看的那个会话不记（沿用 Session Link 2 的“正在查看”判定）。
- **出错中断**：Claude `StopFailure`；Codex 见 §13。
- **用户中断**（Claude `aborted`、Codex `Interrupt`）：不新增通知，只把该会话的待处理项标为已处理。
  子 agent 的轮次被中断时（mod 带上 `agent_id`）只处理该 agent 的项。
- **在终端拒绝审批**（Claude 对话框按 Esc 或选 No）：没有 `Stop`、`PostToolUse`、`PermissionDenied`，只有主循环的
  `turn.complete`（`reason: answer`）；mod 把主循环每轮的 `turn.complete` 上报为 `TurnComplete`，不新增通知，
  只把主 agent 的等审批 / 等回答标为已处理（跑完一轮 / 出错中断与子 agent 的项不动）。
- 其余 Claude `Notification` 类型（如 `idle_prompt`、`auth_success`）本期忽略。

### 5.3 生命周期

- 同一会话出现新通知时，同一 agent 之前的待处理项与该会话的跑完一轮 / 出错中断标为已处理（会话状态已经前进）；
  另一个 agent 仍在等的审批 / 提问保留（见下文子 agent）。
- 等审批 / 等回答：该会话（该 agent）出现 `PostToolUse`、新一轮开始、`Stop`、轮次结束（Claude `TurnComplete`）、中断、
  会话结束时标为已处理。
- 跑完一轮 / 出错中断：该会话开始新一轮，或用户点击这条通知、在 meerkat 中打开该会话时标为已处理。
- 已处理项变灰保留在列表中，直到 meerkat 退出。未处理数显示在侧栏入口上。
- Claude 子 agent（Claude Code 2.1.302 中子 agent 在后台运行，主轮次启动它们后随即 `Stop`；实测见验证记录 §D）：
  每条通知与记住的 `PermissionRequest` 记下发起的 agent（hook 的 `agent_id`，主 agent 为空）。
  `PermissionRequest`、`PostToolUse`、`PermissionDenied`、`SubagentStop` 带 `agent_id`；`Notification(permission_prompt)` 不带，
  取该会话最近一次记住的请求（任一 agent）及其 agent。子 agent 的 `PostToolUse`、`PermissionDenied`、`SubagentStop`
  与带 `agent_id` 的 `StopFailure`（是否出现未实测，出现时不列出错中断）只处理该 agent 的项与记住的请求；主 agent 的 `Stop`、`StopFailure`、`UserPromptSubmit`（子 agent 跑完后主 agent
  收到其汇报也会触发）与新列出的跑完一轮只处理主 agent 的项与跑完一轮 / 出错中断，子 agent 仍在等的审批 / 提问保留。
  中断、会话结束与进程消失照旧处理全部 agent 的项。Codex 不区分 agent。

### 5.4 状态的位置

通知与“每个会话当前是否在等人”放进 State，经 Action 更新；UI 只读。精灵、系统通知、手机推送以后读同一份状态。
Session Link 的“需要输入”状态以后也应以此为来源之一（本期不改 Session Link 的状态计算）。

## 6. 链路

```
Claude 会话进程 ── meerkat-link mod（上报）──┐
Codex（TUI / daemon / 桌面 App）── hook → meerkat-hook 转发 ──┤ HTTP over UDS
                                                              ▼
                       meerkat Host：~/Library/Application Support/Meerkat/link.sock
                                                              │ Action
meerkat 自有会话（agent_chat 已有事件）─────────────────────────┤
                                                              ▼
                                         State（通知 + 每会话等待状态）→ 通知列表 UI
```

### 6.1 Host 接收端

- 路径与协议沿用 Session Link §7.1：`~/Library/Application Support/Meerkat/link.sock`，HTTP over UDS，权限 0600，仅当前用户可访问。
  本期只实现事件上报接口；会话注册、收件箱、审批决定等留给计划 3、4。
- 随 app 启动在后台线程监听；单实例（`instance.rs`）保证只有一个监听者；启动时清理残留 socket 文件。
- 每个请求解析为事件，经 Action 进入 State 并请求重绘。请求体损坏或未知事件记录日志后丢弃，不影响其他事件。
- meerkat 退出时关闭监听并删除 socket 文件。

### 6.2 Claude：精简版 meerkat-link

- 以 spike 插件为基础，本期只保留：`session.start` 注册信息随事件携带（sessionId、cwd、`WEZTERM_PANE`、`TERM_PROGRAM`）、
  `classic.PermissionRequest`（仅观察，不做决定）、`classic.Notification`、`classic.Stop`、`classic.StopFailure`、`classic.PostToolUse`、
  `classic.PermissionDenied`、`classic.UserPromptSubmit`、`classic.SubagentStop`、`turn.complete`（主循环每轮为 `TurnComplete`，
  中断为 `Interrupt`）、`classic.SessionEnd` 的上报。去掉收件箱与审批。
- socket 路径默认由 `HOME` 推导，可由环境变量覆盖；meerkat 未运行时上报静默失败，不重试积压（通知只要实时）。
- 每次 `fetch` 带短超时；任何失败都不得影响会话。
- 计划 4 以后在同一插件上增加收件箱与审批，插件版本号递增。

### 6.3 Codex：插件 + 稳定的转发程序

- 做成 Codex 插件（本地 marketplace），插件的 `hooks/hooks.json` 为 `SessionStart`、`UserPromptSubmit`、`PreToolUse`、
  `PermissionRequest`、`PostToolUse`、`Stop`、`Interrupt`、`SessionEnd` 注册同一个转发命令，不改用户自己的 `hooks.json`。
  若实施时验证插件 hook 不可用，退回为合并写入 `~/.codex/hooks.json`（保留用户原有内容、原子写入、写前备份），需再经用户确认。
- 转发命令字符串**固定不变**，指向 `~/Library/Application Support/Meerkat/bin/meerkat-hook`；meerkat 升级只替换该文件内容，
  不改 hook 定义，避免触发重新信任。该文件不存在时（插件仍在而 meerkat 目录已删），命令读掉输入后无输出地以 0 退出。
- `meerkat-hook` 的约束：只用 macOS 自带工具（`sh`、`curl` 等），不依赖 Python；把 hook 的 stdin 原样转发，
  附带 provider、`WEZTERM_PANE`、`TERM_PROGRAM`、父进程 pid；**不向 stdout 输出任何内容，始终以 0 退出**，
  总耗时不超过 1 s；socket 不存在或连接失败时立即退出。
- 位置判定（在 Host 侧做），按以下顺序：
  1. 父进程为共享 daemon（`~/.codex/packages/app-server-daemon/` 下）：daemon 可能继承拉起它的 TUI 的 `WEZTERM_PANE`，**忽略该变量**。
     若 WezTerm 中恰好只有一个 pane 运行着 cwd 与该 thread 相同的 `codex` 进程，定位到该 pane（我的选择，尽力而为，未实测）；
     否则为“终端”，不提供跳转。
  2. 父进程为桌面 App 的 app-server（`ChatGPT.app` 内的 `codex … app-server`）：Codex App。
  3. 有 `WEZTERM_PANE`：WezTerm 的该 pane（嵌入模式 TUI）。
  4. 其余：未知。

### 6.4 meerkat 自有会话

直接使用 `agent_chat` 已有的事件（审批请求、轮次结束、错误）。同一会话同时有几个审批时，在 meerkat 里回答或 Agent 撤回其中一个，
会话仍在等：改列剩下最近的一个；最后一个回答送达（或轮次结束）时才标为已处理。
用户的插件与 hooks 也会在这些会话里运行（Session Link 决定 10），
Host 按原生 session id 识别为自有会话，忽略来自 link.sock 的重复事件。
只在 meerkat 正为该会话运行进程时忽略：自有会话已在别处继续（终端里 resume，meerkat 只读实时查看）时，
等人的是那个进程，它的上报照常处理，位置按 §6.3 判定（我的选择）。

## 7. 定位与跳转

| 位置 | 显示 | 跳转 |
|---|---|---|
| WezTerm | “WezTerm 窗口 N / 标签 M” | `wezterm cli activate-pane --pane-id <id>`，macOS 上再经辅助功能把该窗口取消最小化、置前，并把 WezTerm 切到前台 |
| Codex App | “Codex App” | 打开 `codex://threads/<thread id>` |
| meerkat | “meerkat” | 在主窗口打开该会话 |
| 终端（未知具体位置）/ 未知 | 文字 | 无跳转按钮 |

- WezTerm pane 来源：插件或转发程序上报的 `WEZTERM_PANE`；Claude 另可由活动登记 pid → 终端设备 → `wezterm cli list` 补全。
  窗口 / 标签编号在事件到达时查询并缓存在通知上，是用户数得出的序号而非 WezTerm 内部 id：标签 M 为该标签在所在窗口标签栏中的位置，
  窗口 N 为该窗口在 WezTerm 各窗口中按打开先后（window id；`wezterm cli list` 列出窗口的顺序不固定）排的位置，均从 1 起；跳转仍按 pane id。
- `wezterm` 可执行文件与环境按 Session Link 决定 12 的登录 shell 环境查找；找不到时不显示跳转按钮。
- 只切到前台不会恢复最小化的窗口（用户决定用辅助功能补上）。macOS 上切换 pane 后，经 Accessibility（AX）在 WezTerm
  （`com.github.wez.wezterm`）的窗口里找标题等于该 pane 所在窗口标题的窗口：取消最小化、`AXRaise`、设为主窗口，再切到前台。
  窗口标题按 WezTerm GUI 的默认 `format-window-title` 由 `wezterm cli list` 算出（缩放时 `[Z] `，多个标签时 `[M/标签数] `，
  再接该 pane 的标题）；list 里的 `window_title` 是程序用转义序列设的标题，与 GUI 显示的不同，不用它。同标题的多个窗口都会被恢复。
  meerkat 未获辅助功能授权时，每次运行请求一次（系统自己的对话框），本次退回只切前台，不在通知上报错。
- 跳转失败（pane 已关闭、链接未响应）时在该条通知上显示原因，不弹窗。

## 8. 安装与信任

- 沿用 Session Link §9 的流程：启动后的 agent 检测确认 Claude / Codex 可用时，检查对应插件是否已安装、启用、版本匹配；
  未安装时在主窗口给出非模态提示（安装 / 稍后 / 不再提示，选择持久化）。安装前说明会写入用户的插件配置、可随时卸载。
- 安装同时写入 `meerkat-hook` 到固定路径（Codex 需要）。
- Codex 安装后提示用户信任一次：下次启动 Codex TUI 时的审核对话框，或 Codex App 的 设置 → 编码 → 钩子 →「全部信任」；
  能检测到未信任时（例如 `config.toml` 中没有对应的 `hooks.state` 条目）在设置里显示“待信任”。
- 用户决定（2026-10-18）：Codex 改为「安装并信任」。用户明确点击「安装并信任」（或“待信任”时的「信任」）后，meerkat 按
  Codex 0.163 的算法（hook 规范化定义的 JSON 的 SHA-256）算出 8 个 hook 的哈希，自己写入 `config.toml` 的
  `[hooks.state."<key>"] trusted_hash`，等同于在 Codex 中点「全部信任」；其余内容逐字节保留。
  **已有的 `trusted_hash` 一律不覆盖**（不论是谁写的）：只补缺失的表，或给没有 `trusted_hash` 的表补上。
  状态：8 个条目都是算出的哈希为已信任；有条目缺失或缺 `trusted_hash` 为“待信任”（「信任」只补这些）；
  都有哈希但至少一个与算出的不同为“无法判断”（Codex 的算法可能与本 meerkat 所知不同，或 hook 已变）：
  显示“已安装”，不声称已信任，也不提供「信任」，需要时由用户在 Codex 中信任。
- Claude 安装后提示已打开的 Claude 会话执行 `/reload-plugins`。
- 设置窗口提供两个插件的卸载入口；卸载 Codex 插件时一并清理其信任条目。

## 9. 界面（方案 A）

- 侧栏顶部「通知 / Notifications」入口，右侧显示未处理数（0 时不显示）。
- 点开后主区域整页显示通知列表，像打开一个会话；列表页标题栏显示“通知 · N 条待处理”。
- 每条：agent 图标、类型（等审批 / 等回答 / 跑完一轮 / 出错中断，各有颜色）、会话标题、摘要、位置、相对时间；
  可跳转时显示「跳转」，meerkat 自有会话显示「打开」；已处理项变灰。
- 会话标题优先取 Session Link 合并列表中的标题，取不到时用工作目录名。
- 文案中英双语，跟随现有语言设置。视觉细节留给实现。

## 10. 验收

1. WezTerm 中开两个 Claude 会话（已装插件）与一个 Codex TUI 会话（已装插件并信任），切到其他应用：
   任一会话等审批，约 6 s 内 meerkat 通知列表出现对应条目。Claude 会话与嵌入模式的 Codex TUI 位置为正确的 WezTerm 窗口 / 标签，
   点「跳转」切到该 pane；共享 daemon 上的 Codex TUI 在同目录只有它一个时同样可跳转，否则显示“终端”且无跳转按钮。
2. 在终端里批准后，该条变为已处理，未处理数减一。
3. Claude AskUserQuestion、Codex `request_user_input` 列为等回答。
4. 每轮结束列出跑完一轮；在 meerkat 中正查看的自有会话不列。
5. Codex App 中“需要批准”模式的审批列出且可通过 `codex://threads/…` 跳转；“帮我审批”模式下自动放行的短命令（如 `mkdir`）不出现，
   长命令在执行期间出现的等审批条目于命令结束后变为已处理。
6. 用户在终端按 Esc 中断不产生通知，且该会话的待处理项变为已处理。
7. meerkat 未运行时 Claude、Codex 会话行为与未安装时无差别（无报错、无可感知延迟）；meerkat 启动后的新事件正常上报。
8. 退出 meerkat 后再启动，通知列表为空。
9. `cargo fmt --check`、`cargo test`、`cargo clippy --all-targets -- -D warnings` 通过；判定规则以单元测试覆盖
   （可用验证记录中的事件序列作为输入）。

## 11. 依赖与范围补充

- **依赖 Session Link 2 合并**：本设计使用它的“正在查看”判定、合并列表的会话标题、侧栏布局与活动会话监听。实施计划排在 Session Link 2 之后。
- 进程直接退出、没有发出会话结束事件时（例如 TUI 被杀、Codex `SessionEnd` 只在正常关闭等情况触发），
  由 Session Link 2 的活动会话监听发现进程消失，把该会话还在等的项（等审批 / 等回答）标为已处理，与会话结束相同；
  跑完一轮 / 出错中断仍按 §5.3 处理（进程关闭或 Codex 空闲 30 分钟后的 `SessionEnd` 不代表用户已看到结果）。
- 非交互会话（`claude -p`、`codex exec` 等）不产生通知（我的选择）；meerkat 自有会话按 §6.4 处理。
- 目录：Host 的 `link.sock` 与 `bin/meerkat-hook` 放在单实例使用的每用户目录 `~/Library/Application Support/Meerkat/`
  （`dirs::config_dir()` 下的 `Meerkat`），不随 `--config-dir` 改变。Session Link §7.1 写的小写 `meerkat` 以此为准。

## 12. 已知限制

- Codex 等审批的误判（§5.2）：嵌入模式与 Codex App 在 Codex 提供“审批已决定”的信号之前一直存在。
  共享 daemon 上的会话已不受影响（Session Link 计划 3，2026-10-19）：meerkat 连接 daemon 时，其上的会话改用 daemon 的
  `waitingOnApproval` / `waitingOnUserInput` 状态判定，标志出现即列出、清除即结算，不再等 6 s；meerkat 自己在 daemon 上运行的会话以它收到的审批为准，
  加入正在等审批的会话后通知转到 meerkat（daemon 在 `thread/resume` 后重放待审批请求，见 [Session Link 3 验证记录](../../verification/session-link-3-results.md)）。
- 共享 daemon 上的 Codex TUI 通常无法定位到 pane（§6.3）。
- 不装 meerkat-link 插件的 Claude 会话、未信任 hook 的 Codex 会话没有通知。
- meerkat 未运行期间发生的事件、启动时已处于等待中的会话不会出现在列表中（决定 4）。

## 13. 留给实现者（含待验证项）

- **Codex 出错的信号**：hooks 没有 `StopFailure`。需实测接口出错、额度用尽时 Codex 是否仍触发 `Stop`、`Stop` 输入能否区分出错；
  若无法区分，本期 Codex 只对 meerkat 自有会话报出错，并在验证记录中写明。
- Claude `StopFailure` 的实际触发与字段。
- Codex 插件 hook 的安装、信任与升级后信任是否保留；不可行时按 §6.3 退回。
- `wezterm cli activate-pane` 是否同时切换标签、窗口并把 WezTerm 带到前台；如需额外步骤由实现决定。
- `codex://threads/<id>` 在 App 未运行、对话已归档时的行为。
- Host 接口的路径与报文格式、socket 的 HTTP 实现方式（需与计划 4 的会话注册、收件箱兼容）。
- 6 s 计时的实现方式（满足“不轮询、到点送 Action”）。
- 列表的具体视觉、颜色与空状态文案。
