# Agent 任务列表（plan）显示设计

日期：2026-10-30。状态：已定，用户要求跳过提问、全部范围都支持；标「本文的判断」的是实现时替用户定的，可推翻。

## 背景

Claude Desktop 在最新消息下面显示 Agent 维护的任务列表（✓ 已完成、⋯ 进行中、◌ 待做）。用户希望 meerkat 的 desktop 与 iOS 也显示，Claude 与 Codex 都支持。

## 数据从哪来（2026-10-30 实测）

| 来源 | 工具 | 记录在哪 | 形状 |
|------|------|---------|------|
| Claude Desktop 会话 | `mcp__ccd_turn__update_plan`（Desktop 注入的 MCP，配 `wrap_up`） | 会话 JSONL 的 `tool_use` | `{"items":[{"content","status"}],"scope"}` 整表；`{"done":[n],"start":m}`、`{"advance":true}` 增量，步号从 1 起，最多 12 步 |
| Claude Code CLI 2.1.312 | `TaskCreate` / `TaskUpdate`（`TodoWrite` 只在 `CLAUDE_CODE_ENABLE_TASKS=0` 时） | JSONL 的 `tool_use` 与 `toolUseResult`；stream-json 的 `tool_use_result` | `TaskCreate {subject}` → `{"task":{"id","subject"}}`；`TaskUpdate {taskId,status,subject}`，`deleted` 删除，失败为 `success:false`；`TodoWrite {todos:[{content,status}]}` 整表 |
| Codex 0.164 | `update_plan` | live：app-server `turn/plan/updated`（`plan:[{step,status}]`，status 为 `inProgress`）；rollout 只有工具调用：code mode 下是 `exec` 的 JS 代码 `await tools.update_plan({...})`，否则是 `function_call` `update_plan` 的 JSON 参数 | 每次整表 |

两点开关：

- CLI 2.1.312 对当前模型（Opus 5.x 等）默认关闭任务工具，需 `CLAUDE_CODE_ENABLE_TODO_TOOLS=1`；开启后是延迟加载工具（Claude 先 ToolSearch 再用）。
- Codex 0.164 的 `update_plan` 默认关闭，`thread/start` / `resume` / `fork` 的 `config` 带 `{"tools.update_plan.enabled": true}` 打开。

Claude Desktop 自己不另存任务数据：步骤状态只在 app 主进程内存里，界面从 transcript 重建。所以 meerkat 读 transcript 就能得到同样的列表。

## 设计

### Host：`agent_history::plan`

- `Plan { steps: Vec<Step>, prompted: bool }` 存在 `Transcript.plan`，`Step { text, status }`，status 为 pending / in_progress / completed。
- 各来源统一成 `Update`：整表替换、Desktop 增量、TaskCreate、TaskUpdate、`wrap_up`。结果为错误（`is_error`、`success:false`）的调用不算。
- `wrap_up` 只记一个标记、不改步骤状态：Desktop 也只在显示时把它当作做完，之后的增量更新仍基于真实状态（跨 turn 编排时 Agent 每轮都 `wrap_up`）。
- 历史读取：Claude 在处理 tool_result 的位置（同 `claude_steps`）产生 `Update`；Codex 从 rollout 的 `exec` / `function_call` 解析；app-server 读取路径另扫 rollout。都作为 `Record::Plan` 按顺序并入，和消息一起在 `activity::split` 里归并。
- live：Claude 在 `claude_tools` 处理 tool_result 时应用；Codex 处理 `turn/plan/updated`。
- 用户亲自发的 prompt（非 notice 的用户消息）把 `prompted` 置位：旧列表可能已无关，先隐藏，直到 Agent 再更新它。子代理完成、其他会话的消息等唤醒不算 prompt（它们在 transcript 里不是用户消息）。
- 文本截到 200 字符，最多 50 步（本文的判断）。

### 什么时候显示（本文的判断）

`Plan::shown(running, alive, agents_running)`，Host 与 desktop 共用：

1. 没有步骤，或用户发过新 prompt → 不显示。
2. 正在跑 turn → 显示。
3. 没有进程（纯历史）→ 不显示。
4. turn 结束后：全部完成 → 不显示；最后一次改动之后有 `wrap_up`，或只剩最后一步进行中、其余完成，且没有后台 Agent 在跑 → 视为完成，不显示（Agent 常忘了勾最后一步）。否则显示：Agent 停在半路（提问、被中断、等后台 Agent）时，列表留着说明做到哪。

与 Claude Desktop 的差别：Desktop 在每个没调用 `update_plan` 的新 prompt（含子代理完成唤醒）里隐藏列表；meerkat 在唤醒时保持显示，只在用户亲自发 prompt 后隐藏。

### 协议 `/v1`

catalog detail（`DetailResult`）与 control snapshot（`Snapshot`）带 `optional Plan plan`（`conversation.proto`：`repeated PlanStep steps`，每步 `text` 与 `PlanStatus`），不显示时不带。是否显示由 Host 按上面的规则算好，客户端只渲染。最初在 `/v1` JSON 上实现，随 protobuf 迁移（[设计](2026-10-30-protocol-protobuf-design.md)）移植，字段见 [任务列表协议](../../../protocol/plan-v1.md)。

### desktop

最新消息与末尾活动行之下、状态行之上画一张卡片：每步一行，图标 + 文字。已完成为实心勾选圆、文字变淡；进行中为带三点的圆、文字加强；待做为虚线圆。无动画、不请求重绘。后台 Agent 数量已由状态行「N 个后台 Agent 正在运行」显示，卡片不重复。

### iOS

两个 store（历史 `CatalogStore`、自建会话 `SessionControl`）解析 `plan`，会话底部显示同样的卡片（SF Symbols：`checkmark.circle.fill`、`ellipsis.circle`、`circle.dashed`）。

### 启用

- Claude：Host 启动 CLI 时设 `CLAUDE_CODE_ENABLE_TODO_TOOLS=1`。
- Codex：meerkat 自己起的 app-server 上，thread 请求的 `config` 带 `tools.update_plan.enabled = true`。共享 daemon 上的 thread 也属于终端，按现有约定不发 meerkat 的覆盖项，跟随用户 `config.toml`（`[tools.update_plan]` 下 `enabled = true`）。

## 非目标

- 不读 Claude Desktop 的私有索引或 `~/.claude/tasks/` 的任务文件。
- 不显示 Codex 的 `explanation`、TaskCreate 的 `description` 与依赖关系。
- 不在卡片里做交互（勾选、展开）。
