# 桌面端运行详情：状态行计时与当前步骤、工具活动、后台 Agent

日期：2026-10-27。状态：已实现（2026-10-27）。涉及仓库：`meerkat-desktop`（只改这里；iOS 不改，但会顺带受益，见「对手机的影响」）。

## 背景

用户的原话：桌面端「太简单，都不知道是不是在运行，没有运行时间显示，都不知道是不是卡住了」。追问后确认，「卡住」指的是**看不出它还在推进**，不是进程挂了。

桌面端现在运行中只显示：

- 标题下的信息行写「正在回复…」（`src/chat_ui/transcript.rs` `header()`）；
- 消息列表底部一个 spinner 加扫光文字「正在回复…」或「运行中」（`activity()` / `working()`，`src/chat_ui/transcript.rs:371`）。等待审批时这一行直接隐藏。

iOS 同一个会话能多看到三样东西，而且数据都是桌面端解析好再发过去的，桌面自己没画：

| iOS 有 | 数据在桌面端哪里 |
|---|---|
| 带计时的状态行「正在思考 · 1m 05s」「等待审批 · 45s」 | `Conversation::running_since()` / `waiting_since()`（`src/agent_chat.rs:2282`）；别处运行的会话是 `LiveSnapshot::turn_since()` / 等待开始时间（`src/host/live.rs:82`），见 `2026-10-25-turn-timer-design.md` |
| 消息之间的工具活动行，点开看逐文件 diff、命令、subagent | `Transcript::activity`（`src/agent_history.rs:460`，类型在 `src/agent_history/activity.rs`） |
| 输入框旁的「N 个正在运行的任务」，点开看 subagent 列表 | `Step::Subagent`（`src/agent_history/subagents.rs`） |

`src/chat_ui/` 目前没有任何地方读 `transcript.activity`。

## 目标

1. 一眼看出会话在运行、这一轮跑了多久、此刻在做哪一步。
2. 不离开桌面就能看到这一轮改了哪些文件（含 diff）、跑了哪些命令。
3. 能看到后台 Agent（subagent）有几个、哪些还在跑、各自跑了多久、结果是什么。
4. 以上对三种会话都成立：meerkat 自己运行的、终端里的 Claude（仅查看）、别的进程持有的 Codex（仅查看）。数据拿不到的部分少显示，不编造。

## 非目标

- 不显示 thinking 内容、命令输出、todo 列表。这些需要新的数据来源，另做。
- 不判断「卡死」，也不提示「已 N 秒无新动静」。mockup 里给过这个方案（C），用户选了不带它的 B。
- 侧边栏会话行不加计时。
- 不改 iOS，不改 Host↔手机协议的形状。
- 不做 Windows 专门适配；egui 代码两个平台通用，只在 macOS 验证。

## 反目标（能跑也算失败）

- 拿不到开始时间时自己从「看到在运行」开始数，冒充真实耗时。拿不到就只显示文字。
- 运行中消息列表上下跳动：活动行自动展开、上方内容高度变化把正在读的位置顶走。
- 窗口隐藏、最小化，或状态行和面板都不在视野内时，还按秒重绘。
- 状态行文字一秒内闪好几次（连续的快速 Read / Grep），读不清。
- 为了显示这些，改变 busy、审批、排队、发送、Fork 的现有行为。

## 已定的做法

用户在 mockup 中确认了三处选择：状态行用「计时 + 当前在做什么」（B）；工具活动的步骤原位展开、diff 开在右侧面板；后台 Agent 的入口放在输入框上方。标「我的选择」的是写设计时定的，审阅时可以推翻。

### 一、状态行

位置不变：消息列表最下方，即现在 `working()` 画的那一行。spinner、扫光动画照旧。

**内容** = 动作 + 对象 + 时长，例如：

- `正在运行 cargo test --workspace · 3m 42s`
- `正在编辑 src/agent_chat.rs · 48s`
- `正在思考 · 12s`

**时长**

- 起点：meerkat 自己运行的会话用 `Conversation::running_since()`，别处运行的用 `LiveSnapshot::turn_since()`。都是 Host 已经在给手机用的同一个时间。
- 拿不到起点时（`None`）只显示文字，不显示数字。
- 格式与 iOS 的 `ActivityClock.text` 一致：`12s`、`1m 05s`、`1h 02m`；数字用等宽字体，扫光只扫文字、不扫数字。我的选择：mockup 画的是 `3:42`，改用手机的格式，两端看到的数字写法一致。
- 每秒刷新一次。只在窗口可见、未最小化、且这一行在视野内时请求重绘；现有 `working()` 已经有「不可见就不画、最小化不动画」的判断，沿用。

**当前步骤**：取这一轮里**已开始、尚未结束**的工具调用，按开始时间最新的那一个。

| 来源 | 动作 + 对象（对象用代码字体，单行，过长截断，悬停看全文） |
|---|---|
| Claude `Bash`；Codex `commandExecution` | 正在运行 + 命令首行 |
| Claude `Edit` / `MultiEdit` / `NotebookEdit`；Codex `fileChange`（update） | 正在编辑 + 文件路径 |
| Claude `Write`（文件原本不存在时）；Codex `fileChange`（add） | 正在创建 + 文件路径 |
| Claude `Read` | 正在读取 + 文件路径 |
| Claude `Grep` / `Glob` | 正在搜索 + pattern |
| Claude `WebSearch` / `WebFetch`；Codex `webSearch` | 正在搜索网页 / 正在打开网页 + 关键词或网址 |
| Claude `Task` / `Agent` | 正在启动后台 Agent（Claude Code 2.1 的 Agent 调用都是异步启动，工具结果立即返回，所以这一项通常一闪而过；之后的状态见「后台 Agent 运行而本轮已结束」） |
| 其他工具、MCP 工具 | 正在调用 + 工具名 |

- 文件路径显示为相对会话 cwd 的路径，在 cwd 外的显示完整路径；过长时中间截断。
- 同时有多项进行中（并行工具调用）：显示最新的一项，后面加「等 N 项」。我的选择。
- **没有进行中的工具调用**时：
  - meerkat 自己运行的会话：模型在输出 thinking / reasoning 时显示「正在思考」，在输出正文时显示「正在回复」，刚发出还没收到任何事件时显示「正在思考」；
  - 别处运行的会话：显示「运行中」（即现在的文字）。从会话文件分辨不出它在想还是在写。我的选择。
- 防闪烁：一个步骤显示后至少停留约 0.5 秒再换下一个，具体由实现者定。

**等待时**（这一轮在等用户）：

- 现在等待审批时这一行是隐藏的。改为显示 `等待审批 · 45s` 或 `等待回答 · 45s`，不带 spinner 和扫光，时长从 `waiting_since()` 起算。我的选择：审批卡片说明了在等什么，这一行补上已经等了多久；终端里等审批的 Claude 会话在桌面上只能靠这一行看出它不是在跑，而是在等。
- 别处运行、在终端里等审批的 Claude 会话：显示「等待终端里的审批 · 45s」。

**后台 Agent 运行而本轮已结束**（用户确认）：

Claude Code 2.1 的 Agent 调用都是异步启动，主模型派出 Agent 后常常先结束本轮（`busy = false`），等 Agent 回报后 CLI 再开一轮（`TurnFollowed`）。中间这段时间，现在的桌面写「就绪」、状态行隐藏，看起来像是停了。改为：

- 条件：本轮不在运行，但会话有存活进程，且至少一个后台 Agent 是 Running。存活进程指：meerkat 自己的会话不是 `ended()`；别处的会话在 `LiveSnapshot` 里。
- 状态行：照常显示 spinner 和扫光，文字为 `2 个后台 Agent 正在运行 · 1m 34s`。时长从仍在运行的 Agent 中最早的 `started_at` 算起；都没有 `started_at` 时只显示文字。
- 标题下的信息行：不写「就绪」，改写「后台 Agent 运行中」，后面带同一个时长。
- 输入框照常可以发消息，`busy`、发送、停止按钮的行为都不变。
- 主模型被唤醒、新一轮开始后，回到普通的运行显示，计时从新一轮的开始时间算。
- 终端里的 Claude 在 Agent 收尾期间，registry 仍是 busy（`2026-10-25-turn-timer-design.md`），这时它本来就显示为运行中，不需要特殊处理。
- 侧边栏会话行不变（见非目标）。

**标题下的信息行**：现在写「正在回复…」，改为在后面带上同一个时长，例如「正在回复 · 3m 42s」，不带步骤。我的选择：用户往上翻看旧消息时，底部的状态行不在视野里，信息行也能说明还在跑、跑了多久。别处运行的会话信息行照旧不写运行状态。

### 二、工具活动

**位置**：每个 `Activity` 画在 `messages[after]` 之前，`after == messages.len()` 时画在最后一条消息之后、状态行之前。与 `src/remote/catalog.rs` 合并消息与活动的规则一致。

**折叠状态**（默认）：一行摘要，字号、颜色与现有的 chip / 次要文字一致：

```
☰  已编辑 2 个文件，新建 1 个文件，运行了 2 条命令          +120 −30  ›
```

- 摘要措辞沿用 iOS `ToolActivity.summary`：同一文件只按首次的改动类型算一次；顺序是创建、编辑、删除、命令、后台 Agent。我的选择：iOS 写「智能体」，桌面写「后台 Agent」。不叫「后台任务」，因为消息里现有的「后台任务」chip（`Notice::Task`）也包括后台 Bash，而这里只算 subagent，同一个词不能指两组东西。
- 只有命令、没有文件改动时不显示 `+/−`。
- 需要英文文案（`Locale::English`），措辞由实现者定。
- 悬停整行高亮，点击展开或收起。

**展开状态**：摘要行下方原位列出每一步，按发生顺序，左侧一条细竖线表示从属：

- 文件：图标区分编辑、新建、删除；文件名 + 灰色目录；`+N −M`。重命名显示「旧名 → 新名」。点击后 diff 显示在右侧面板，被打开的那一项保持选中高亮。
- 命令：`$` + 命令（单行，过长截断）；有 description 时灰色跟在后面；失败的标红「失败」。点击后原位展开成完整的多行命令；右键菜单可以复制命令。
- 后台 Agent：图标 + 标题 + 状态。点击打开右侧面板的后台 Agent 列表，并滚动到这一项。

**运行中的这一轮**：活动行随新步骤实时出现，摘要里的数字实时增长，但不自动展开，免得消息跳动（mockup 中已向用户说明）。展开状态只是界面状态，不持久化，切换会话后重置。

### 三、右侧面板

右侧面板是新增的一块区域，同一时间只显示一种内容：**某个文件的 diff**，或者**后台 Agent 列表**。

**布局**

- 位于对话区（侧边栏右边那一块）的右侧，从标题栏下方一直到底部。消息列、标题、输入框都在面板左边剩下的宽度里，仍按现有规则居中、最宽 720。
- 宽度：我的选择，取对话区宽度的 45%，限制在 360–640 之间；不可拖动调整，与侧边栏一致。
- 窗口窄到「消息列至少 360 + 面板 360」放不下时，面板改为盖在消息列上，不再挤压。最小窗口 640 宽减去侧边栏 248，只剩 392，这时一定是盖上去的。
- 顶部是标题行：文件面板是「文件名 `+N −M`」，下一行是灰色目录；任务面板是「后台 Agent」。右边有关闭按钮。按 Esc 也能关闭（输入框有焦点时 Esc 的现有行为优先）。
- 切换到别的会话、打开设置时，面板关闭。
- 面板开关状态按 AGENTS.md 的要求走 State / Action（例如 `Action::ShowFileChange`、`Action::ShowTasks`、`Action::ClosePanel`），不放在 egui 控件的临时状态里。

**diff 内容**

- 按 hunk 显示，多个 hunk 之间用「第 x–y 行」分隔，与 iOS 一致。
- 每行：行号、`+` / `−` / 空格标记、代码。新增行和删除行用 `code_added` / `code_removed` 的淡底色。代码用现有 `src/highlight.rs` 按扩展名做语法高亮。
- 面板里不折叠，整体滚动。我的选择：iOS 超过 80 行先折叠是因为在 sheet 里；桌面面板本身就是专门看 diff 的地方。`FileChange::truncated` 时末尾写「内容过长，仅显示前 2000 行」。
- 删除的文件写「已删除整个文件（N 行）」；新建的文件全部是新增行。
- 文字可以选择、复制。
- 同一文件在同一轮里改了好几次，就是活动列表里的好几项，各自打开各自的 diff。不合并。

**后台 Agent 列表**

- 分组：运行中 / 已结束 / 状态未知，每组可折叠，组名带数量。没有任务的组不显示。
- 每张卡片：
  - 状态图标：运行中是 spinner；完成 ✓、失败、已停止、未知各用一个图标，失败用红色；
  - 标题：`title`，没有时用 `agent_type`；
  - 元信息一行（灰色，数字等宽）：类型 · 状态 · 耗时 · tokens · 工具调用次数。运行中的耗时从 `started_at` 每秒走表；结束的用 `duration_ms`。拿不到的字段不显示。
  - 结果摘要：默认收起成「结果摘要 ›」，点开显示全文，可选择复制。
- 数据取全部 `Step::Subagent`，排序同 `subagents::snapshot`：运行中的在前，然后是最新结束的。桌面不需要 snapshot 的 100 个、16 KB 上限。
- **会话没有存活进程时**：记录里仍是 Running 的任务归入「状态未知」，不走表，也不算进入口和状态行的「正在运行」数。没有存活进程指：meerkat 自己的会话 `ended()`，别处的会话不在 `LiveSnapshot` 里。我的选择：进程退出后历史里会残留 `running`（`docs/protocol/subagents-v1.md` 已说明），照原样显示会出现一个从几天前一直走到现在的计时。读 `subagents/agent-<id>.meta.json` 的 `finished` 可以拿到准确状态，但那是新数据来源，不在本次范围。
- **实时事件里的 subagent 没有 `started_at`**：`started_at` 只取自会话文件那一行的 `timestamp`（`subagents.rs:183`），SDK 的 `task_started` 也不设它。meerkat 自己运行的会话，实时收到 Agent 的 `tool_use` 时，用收到的时刻（Host 时钟）填 `started_at`；回放或加入时读到的旧事件不这样填。我的选择：实时事件就是发生的那一刻，这个时间是准的，不属于反目标里「从看到在运行开始数」的估算。这个值也会照常发给手机。实现前先确认 stream-json 的 assistant 事件确实不带 `timestamp`；带的话直接用它。
- 有运行中的任务、且面板可见时，每秒重绘一次。

### 四、后台 Agent 入口

- 位置：输入框卡片上方，作为输入框那一组控件里最上面的一行，在提示、审批卡片、排队消息之上。我的选择：审批卡片要操作，留在贴近输入框的位置。
- 只要当前会话出现过后台 Agent 就显示，任务全部结束后也保留，直到切换会话。
- 文案：有运行中的任务时写「2 个后台 Agent 正在运行」，同时有已结束的再加「，1 个已结束」；没有运行中的写「3 个后台 Agent」。左侧 ◇ 图标，右侧 ›。
- 点击打开右侧面板的任务列表；面板已经开着任务列表时，再点就关闭。
- 别处运行（仅查看）的会话也显示，数据随会话文件重读更新。

### 五、数据：需要补的部分

**1. meerkat 自己运行的会话，文件与命令步骤要实时记录。**

现在运行中只有 subagent 会实时进入 `transcript.activity`（`Conversation::message()`，`src/agent_chat.rs`）。文件改动和命令要等下次重读会话文件才出现；meerkat 自己运行的会话只在 `ended()` 后才重读（进程已释放，例如用户切走后再回来），轮次结束时并不重读。所以运行中、甚至刚跑完的这一轮都没有活动行。需要从实时事件里记录：

- Claude stream-json：assistant 事件里的 `tool_use` 块记下 id、name、input；user 事件里的 `tool_result` 与 `tool_use_result` 产出步骤。复用 `claude_steps()`（`src/agent_history.rs:1068`）。注意它现在只读文件里的 `toolUseResult`，stream 里这个字段叫 `tool_use_result`；`subagents.rs:196` 已经两个都认，照做。
- Codex app-server：`item/completed` 的 `commandExecution` / `fileChange` 交给 `codex_steps()`。
- 步骤的 `after` 取记录时的 `messages.len()`，与读文件时的规则一致。
- 不新增「轮次结束时重读」，这会改变现有行为（还会重置 `outputs` / `turn_start`）。要求的是：以后重读会话文件时，`show()` 整体替换 transcript，得到的活动在位置（`after`）和内容上与实时记录的一致，不出现活动行跳到别的消息之间的情况。整体替换本来就不会让步骤重复。我的选择。

**2. 当前步骤（进行中的工具调用）是新状态。**

- meerkat 自己运行的会话：Claude 收到 `tool_use` 时开始，收到对应的 `tool_result` 时结束；Codex 是 `item/started` 到 `item/completed`。thinking / 正文的区分来自 Claude 的 `content_block_start` 类型，以及 Codex 的 reasoning / agentMessage item。
- 别处运行的会话：会话文件里已经写出、但还没有对应结果的最后一个工具调用。Claude 是没有 `tool_result` 的 `tool_use`；Codex rollout 里对应的开始和结束记录由实现者确认。读文件的现有代码已经在维护 `tool_use` id → (name, input) 的表（`src/agent_history.rs` 读 Claude 的部分），可以顺带得出「还没有结果的」那些。
- 一轮结束、被中断、进程退出时清空。

**3. 别处运行的会话的开始与等待时间。** `ExternalView`（`src/state.rs:28`）现在只有 `running: bool`，需要带上 `LiveSnapshot::turn_since()` 和等待开始时间（或者在画的时候查 `state.live`）。

## 对手机的影响

上面第 1 点让 meerkat 自己运行的会话在运行中就有文件和命令活动。catalog 发给手机的正是 `transcript.activity`，所以 iOS 不改代码，运行中也能看到活动行。catalog 按条目是否相等决定是否推送，每多一步就推送一次，这是预期行为；不能每秒推送，计时不进入 catalog。

## 约束

- 原生托盘、桌面精灵不受影响；这里只改聊天窗口。
- `chat_ui`、`state`、`agent_chat` 属于 bin，测试写在模块内 `#[cfg(test)]`；`agent_history` 是 lib，可以在 `tests/` 里测。
- 检查：`cargo fmt --check`、`cargo test`、`cargo clippy --all-targets -- -D warnings`。原生验证只在用户要求时做。
- 已知风险，不在本次范围：worker 空闲且用户不在这个会话时立即释放 CLI（`RELEASE_AFTER = Duration::ZERO`，`src/agent_chat.rs:39`；判断见 `src/agent_chat/worker.rs` 的 `now_idle`），判断时不看 subagent 是否还在跑。subagent 跑在 CLI 进程里，切走会话很可能会让它们一起结束（未验证）。本设计按「没有存活进程 → 状态未知」显示，不修这个行为。
- 同一 checkout 可能有别的会话在改（写本文时 `Cargo.toml`、`Cargo.lock`、`tests/claude_adapter.rs`、`tests/codex_adapter.rs` 有未提交改动），动手前先看 `git status`。

## 留给实现者

- 「当前步骤」状态放在哪（`Conversation` 上、`Transcript` 上，还是单独的结构），以及 Claude / Codex 两边事件怎么喂给它。
- 工具名到动作文案的完整映射，以及表里没列到的边界情况（如 `Write` 覆盖已有文件、Codex 的其他 item 类型）。
- 防闪烁的具体做法。
- 面板的 egui 实现方式（嵌套 `Panel::right` 还是手动分割 rect），以及盖在消息列上时的样式。
- diff 长时的渲染性能（2000 行时是否需要 `ScrollArea::show_rows`）。
- 英文文案。
- 测试：
  - 实时记录的步骤与读同一会话文件得到的结果一致（Claude、Codex 各一组）。现有 fake CLI（`tests/support/fake_runtime.rs`）不写会话文件，需要手写同一轮的 stream 事件和会话文件两份 fixture；
  - 当前步骤在开始、结束、并行、中断时的取值；
  - 状态行文案：有步骤、无步骤、等待、拿不到开始时间、本轮已结束但后台 Agent 仍在运行（有进程 / 无进程两种）；
  - 活动行插在正确的消息之间；
  - 面板开关的 Action：切换会话、打开设置时关闭；
  - 任务入口的文案和显示条件。
