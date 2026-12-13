# 审批模式（Permission mode）设计

日期：2026-10-25。状态：设计，未实现。涉及仓库：`meerkat-desktop`（主体）、`meerkat-ios`（选择界面）。
依据：本机 Claude Code 2.1.310、codex-cli 0.164.0 的 `--help`、`codex app-server generate-ts`（含 `--experimental`）生成的协议类型，以及两个 binary 中的字符串。未经原生实测的结论在文中标出。

## 背景

官方 Claude App 与 Codex App 的手机端都能为会话选择审批方式：

- Codex（新建任务时）：请求批准 / 替我批准 / 完全访问 / 自定义 (config.toml)。
- Claude（会话中）：手动 / 接受编辑 / 规划 / 自动。

两者背后都是公开的控制接口，正是 Meerkat 已经接入的两条协议：Claude 的 stream-json 控制请求 `set_permission_mode`（官方 SDK 的 `setPermissionMode()`；Remote Control 也发同一请求），Codex app-server 在 thread/turn 上的 `approvalPolicy`、`approvalsReviewer`、`sandbox`。

Meerkat 现状是「继承默认，不能看也不能切」：

- Claude 以 `ConfigScope::User` 启动，跟随用户 settings 的默认模式；`crates/claude-code-sdk` 只实现了 `initialize`、`interrupt` 两个控制请求。
- Codex 的 stdio 与 daemon 会话都不传 sandbox / approvalPolicy（`src/agent_chat/worker.rs`），跟随 `config.toml`；`crates/codex-app-server` 的 `Sandbox` 只有 ReadOnly / WorkspaceWrite，设置时 `approvalPolicy` 写死 `on-request`。
- 手机 control v1 没有模式字段。
- `ExitPlanMode` 与 Codex 的 `item/autoApprovalReview/*` 都没有处理。

## 目标

1. 桌面对话框与手机都能看到会话当前的审批模式，并切换到 provider 支持、且组织策略允许的选项。
2. 新建会话（桌面与手机 `create`）可以选择模式；不选时行为与现在相同。
3. 规划模式可用：退出规划时有专门的审批卡片，不显示原始 JSON。
4. 「替我批准」可用：Codex 自动审阅的过程与结论在 transcript 中可见。
5. 模式切换失败（不可用、被策略禁止）时显示原因，不假装已切换。

## 非目标

- 终端里运行的 Claude 会话（只读 + Fork，见 [Claude 接入插件](../../../architecture/claude-link-plugin.md)）与 Codex 独立 writer 会话：不显示、不切换模式。
- Claude 的 `bypassPermissions`、`dontAsk`：官方手机端不提供，本次不提供。
- 编辑 permission 规则（allow/deny 列表）、Codex 自定义 permission profile 的创建与编辑。
- 改写用户的 `settings.json` / `config.toml`：模式只作用于会话，不改默认值。
- 被自动审阅拒绝的动作人工放行（`thread/approveGuardianDeniedAction`）：留到第二期，见末节。

## 反目标

- 界面显示已切换，而 runtime 实际仍在旧模式（例如 `auto` 被拒、或 Codex 覆盖要到下一轮才生效却显示为已生效）。
- 手机一次点击就进入完全访问，没有确认。
- 为同步模式而轮询唤醒 UI。
- 抽象成统一枚举后丢失原生取值：Codex 的三项组合不能还原成单一值时，显示为「自定义」而不是就近套一个预设。

## 选项映射

### Codex

选项由三项组合而成。预设与 Codex 自带 `/permissions` 一致（binary 中文案：「Approve for me」= workspace 内仅在检测到可能不安全的操作时询问；「Full Access」= 可编辑工作区外文件并访问网络而无需批准）。

| id | 显示 | sandbox | approvalPolicy | approvalsReviewer |
|---|---|---|---|---|
| `ask` | 请求批准 | `workspace-write`（profile `:workspace`） | `on-request` | `user` |
| `auto_review` | 替我批准 | `workspace-write` | `on-request` | `auto_review` |
| `full_access` | 完全访问（风险较高） | `danger-full-access` | `never` | `user` |
| `config` | 自定义 (config.toml) | 不覆盖 | 不覆盖 | 不覆盖 |

- `thread/start|resume|fork` 收 `sandbox` 字符串（`SandboxMode`）；`turn/start` 收 `sandboxPolicy` 对象（`{"type":"workspaceWrite",writableRoots,networkAccess,excludeTmpdirEnvVar,excludeSlashTmp}` / `{"type":"dangerFullAccess"}`）。预设的 `workspaceWrite` 取 `writableRoots: []`、`networkAccess: false`、两个 exclude 为 `false`。
- 当前值：start/resume/fork 响应带 `approvalPolicy`、`approvalsReviewer`、`sandbox`（SandboxPolicy）与 `activePermissionProfile`；之后以 `thread/settings/updated`（稳定通知，带完整 `ThreadSettings`）为准。三项恰好等于某个预设时显示该预设，否则显示 `config`。
- 可用性：`configRequirements/read` 的 `allowedApprovalPolicies`、`allowedApprovalsReviewers`、`allowedSandboxModes`（为 null 表示不限制）。某预设任一项不在允许列表中即不可用，reason `policy_disallowed`。读取失败时不禁用任何项，切换失败照常报告。
- `config` 在会话中途选择时：发出「不带 meerkat 设置启动的 worker 首次报告的三项」。`config/read` 不能用：它返回 config.toml 原文，未设置的键为 `null`，默认值由 Codex 按项目信任等自行决定（本机 0.164 实测三项都是 `null`）。这个会话还没有这样的报告时（例如一开始就带预设启动），中途不能选 `config`（reason `config_unknown`）；发送前或不运行时仍可选，下次启动不带设置即可。

### Claude

| id | 显示 | 原生 mode |
|---|---|---|
| `default` | 手动 | `default`（2.1.310 `--help` 列为 `manual`，见「待实测」） |
| `acceptEdits` | 接受编辑 | `acceptEdits` |
| `plan` | 规划 | `plan` |
| `auto` | 自动（由 Claude 处理权限决策） | `auto` |

- 新建：`--permission-mode <mode>`。不选时不传，跟随 settings（现状）。
- 切换：控制请求 `{"subtype":"set_permission_mode","mode":…}`，成功即对后续权限判断生效（包括当前轮次）。
- 当前值：`system/init` 的 `permissionMode`；之后 `system` / `subtype:"status"` 消息带新的 `permissionMode`（Claude 自己退出规划、或审批附带 `setMode` 时也会发）。SDK 已把 `system` 消息原样作为 `Event::Message` 交出。
- 可用性：SDK 协议中没有 `auto` 是否可用的字段（`autoModeAvailable` 只出现在 telemetry 里）。`auto` 始终列出；切换被拒时显示「未能切换审批方式」，选择回到原值。SDK 的 `SdkError` 不携带 wire 文字，所以原因只有 `CLI rejected a control request`，没有 CLI 的具体说明。

## 各会话类型

| 会话 | 显示 | 切换 | 何时生效 |
|---|---|---|---|
| Meerkat 运行的 Claude | 是 | `set_permission_mode` | 立即（`applies: now`） |
| Meerkat 运行的 Codex（stdio） | 是 | 下一次 `turn/start` 带覆盖 | 下一轮（`applies: next_turn`） |
| Codex daemon 共享会话 | 是，含终端 TUI 的改动 | 同上 | 下一轮；改的是终端也在用的 thread |
| 终端里的 Claude | 否 | 否 | — |
| Codex 独立 writer、占用不明 | 否 | 否 | — |
| 已结束、未唤醒的历史会话 | 否 | 否；唤醒时可选 | 唤醒后 |

Codex 中途切换用稳定的 `turn/start` 覆盖：选择后记为「待生效」，随下一条消息发出；带着它的 `turn/start` 被接受（或 `thread/settings/updated` 报告了同样的设置）后转为当前值。带着它的 `turn/start` 被拒绝时，worker 丢掉这份覆盖并报告切换失败，消息照常回到输入框；不会让同一份设置拖着之后每条消息一起失败。实验接口 `thread/settings/update`（daemon 连接已声明 `experimentalApi`，stdio 没有）可以不开新轮直接改，本次不用；若实测 TUI 需要立即看到变化再考虑。

daemon 共享会话的提示文案：「会同时改变终端里这个会话的审批方式」。

## State / Action

模式是会话的业务状态，经 State/Action 接入，不耦合 composer 控件。

已实现（2026-10-25）。原生值放在 `host::domain`，预设在 `src/agent_chat/permission.rs`：

```rust
/// How a session's permission asks are decided, as its provider last reported it.
pub enum Permission {
    Claude(String),            // native mode
    Codex(CodexPermission),    // the three values, as last reported
}
pub struct CodexPermission {
    pub approval_policy: Value,   // AskForApproval: string or {granular}
    pub reviewer: String,
    pub sandbox: Value,           // SandboxPolicy
    pub profile: Option<String>,  // activePermissionProfile.id
}
/// A choice of the mode picker; `id()` is what the phone protocol will name it.
pub enum Preset { Manual, AcceptEdits, Plan, Auto, Ask, AutoReview, FullAccess, Config }
```

`Conversation` 增加：

- `permission: Option<Permission>`：runtime 最后报告的值；未知（尚未连接、只读会话）为 `None`。
- `permission_choice: Option<Preset>`：用户选择而尚未生效的预设。发送前选的随 worker 启动带上，首次报告后清除；Claude 在控制请求成功后清除；Codex 在带着它的一轮被接受后清除。
- `permission_error: Option<PermissionError>`：最近一次选择失败的原因（`Disallowed`、`ConfigUnknown`、`Refused`），下次选择时清除。
- `config_permission`：不带 meerkat 设置启动的 Codex worker 首次报告的三项，即 `config` 代表的设置。
- `permission_applied`：最后生效的预设，用来在 config.toml 恰好等于某个命名预设时仍显示用户选的那个。
- 每次启动 worker 都带上「已选的，否则当前在用的」预设（`config` 不带），所以进程被释放后重新 Resume 不会悄悄回到默认模式。

新增：

- `Action::SetAgentPermission(Preset)`：对当前对话调用 `Conversation::set_permission`。被组织策略排除或此时不能用 `config` 时只记下原因，不发命令；已在生效且没有待生效选择时不做事。别处占用（`elsewhere`、`fork_offer`）的对话不接受。
- `Command::SetPermission(Permission)`：Claude worker 发控制请求，成功回 `Update::PermissionApplied`，失败回 `Update::PermissionFailed`；Codex worker 交给 SDK 留给下一轮，那一轮被接受后回 `PermissionApplied`，被拒绝时 `clear_permission` 并回 `PermissionFailed`。
- `ProviderEvent::PermissionChanged`：来自 `system/init` / `system/status`、Codex start/resume/fork 响应与 `thread/settings/updated`。
- `Update::Requirements`：Codex worker 连接后读一次 `configRequirements/read`，不轮询；没有这个调用的旧服务器视为不限制。

底层改动：

- `claude-code-sdk`：`Client::set_permission_mode(&str)`，与 `interrupt` 同样经 router 注册、受 `control_timeout` 约束；`CliOptions.permission_mode: Option<String>`，`command::build` 拒绝空值与 `-` 开头的值。`ConfigScope::Isolated` 仍固定传 `default`。
- `codex-app-server`：`CliOptions` 的 `sandbox: Option<Sandbox>` 改为可选的三项 `Permission { approval_policy, reviewer, sandbox }`，`None` 仍表示全部不传；`Sandbox` 增加 `DangerFullAccess`；`turn/start` 支持可选覆盖。去掉 `approvalPolicy` 写死 `on-request`。

## 桌面界面

- composer 底部左侧一个模式按钮：图标 + 当前选项名，点开为列表（同手机两张截图的行：图标、标题、一行说明、勾选当前项）。只读会话不显示按钮。
- 待生效（Codex）时按钮显示「下一条消息起：替我批准」。
- 选「完全访问」要二次确认（对话框说明可编辑工作区外文件并联网而不询问）。
- 切换失败：按钮下方一行错误文字，按钮回到原值。
- 新建会话：在项目选择旁同样的按钮，默认显示「跟随设置」（Claude）/「自定义 (config.toml)」（Codex）。

## control v1：`set_permission`

已实现（2026-10-25），协议以 [iOS 会话控制](../../../architecture/ios-session-control.md) 的「审批方式」「计划」两节与 `src/protocol/schema/control.json` 为准。和下文原设计的差别：

- `current` 未知时为 null，但尚未启动的 Codex 会话为 `config`（它启动时不带设置），与桌面按钮一致；`pending` 对两个 Agent 都可能出现（Claude 切换途中、任何会话发送前）。
- `reasons.set_permission` 只有 `external_control_unsupported`（只读）与 `resume_required`（未关联的历史会话）：连接中也可以选，随启动或下一轮生效。
- 拒绝码不是笼统的 `permission_unavailable`，而是选项自己的 reason（`policy_disallowed`、`config_unknown`）；`error.code` 另有 `permission_refused`。被拒的 set_permission 不在桌面留下错误。
- 计划不是 `kind:"plan"`：当前 iOS 只对 `kind == "approval"` 显示按钮、只认 `approve` / `reject`，所以计划仍是 approval，另带 `plan:true` 与 `start_auto` / `start_accept_edits` / `start`，`approve` 保留给不认识计划的客户端；`reject` 可带 `feedback`。
- conversation 的 messages 也带 `review`，与 catalog detail 一致。

增量扩展，`control_version` 为 1。`options` 响应增加 `"permission_version":1`；旧客户端忽略新字段，行为不变。

### 读

`conversation` 响应增加：

```json
"permission":{
  "current":"auto_review",
  "pending":null,
  "applies":"next_turn",
  "options":[
    {"id":"ask","available":true,"reason":null,"risk":false},
    {"id":"auto_review","available":true,"reason":null,"risk":false},
    {"id":"full_access","available":true,"reason":null,"risk":true},
    {"id":"config","available":true,"reason":null,"risk":false}
  ],
  "error":null
}
```

- `current`：预设 id；三项不对应任何预设时为 `"config"`（Codex）；未知时为 null。
- `pending`：已选、尚未生效的 id（只会出现在 Codex）。
- `applies`：`now`（Claude）或 `next_turn`（Codex）。
- `options` 的顺序即显示顺序；`risk: true` 的项客户端须二次确认。文案与图标由 iOS 按 id 本地化，未知 id 不显示。
- 只读会话没有 `permission` 字段。`capabilities` 增加 `set_permission` 与 `reasons.set_permission`（`read_only`、`session_connecting`、`no_permission_info`）。

### 写

```json
{"type":"set_permission","id":"m-1","epoch":"HOST_EPOCH","provider":"codex","session_id":"NATIVE_ID","option":"auto_review"}
```

- 回执 `accepted` 只表示 Host 已接受；结果看下一次 `conversation` 的 `current` / `pending` / `error`。
- 拒绝：`stale_epoch`、`not_found`、`read_only`、`invalid_input`（未知 id）、`permission_unavailable`（`available: false` 的项，带该项 reason）。
- 幂等沿用 control 的 receipts：同 `id` 重试返回原回执。
- `create` 增加可选字段 `permission`（预设 id）；不带时与现在相同。`Request` 使用 `deny_unknown_fields`，新字段须同时加到枚举，旧客户端不受影响。

### iOS（meerkat-ios）

- `ConversationInputBar`：模式按钮，点开为 sheet（Claude 截图式）。`applies: next_turn` 时 sheet 底部说明「下一条消息起生效」。
- `SessionComposerSheet`：新增一行选择（Codex 截图式）。
- `risk: true` 的选项：橙色，选择时弹确认。
- 切换后按现有 `poll_after_ms` 刷新 conversation，不新增推送。

## 规划审批卡片

Claude 在 `plan` 模式下以工具 `ExitPlanMode` 请求结束规划，走普通 `can_use_tool`。

**2.1.310 实际行为**（读 binary 中 `ExitPlanModeV2Tool`）：

- `checkPermissions` 只返回 `{behavior:"ask", message:"Exit plan mode?"}`，**没有** `permission_suggestions`。原计划「回传 native 的 `setMode` 建议」无从实现。
- CLI 把计划文本注入交给 host 的 input：`{plan, planFilePath}`（从计划文件读；某些会话由 Claude 直接写在调用里），工具执行前再去掉。所以 `input.plan` 总在。
- 批准后工具把模式切回进入规划前的模式（`prePlanMode`，没有则 `default`；原来是 `auto` 而当前不能用时退回 `default`）。执行时如果模式已不是 `plan`，就不再改动。
- print 模式下 `set_permission_mode` 经过同一个模式切换函数处理离开规划，回复里带切换后的模式。

**已实现**（2026-10-25，桌面）：

- 识别：Claude 会话中 `tool == "ExitPlanMode"` 的审批（`Conversation::plan`）。
- 卡片：「计划已就绪 / 按这个计划执行？」，`input.plan` 按 transcript 的 Markdown 渲染（每个审批只解析一次），最高 320 pt 后滚动，不显示 JSON。
- 开始执行的方式（`Conversation::plan_starts`，第一个为主按钮）：进入规划前是 `auto` 时先给「开始执行（自动模式）」，然后是「开始执行，自动接受编辑」「开始执行，逐项审批」。
- 开始执行发一个 `Command::ApprovePlan(id, mode)`：worker 先以 `AllowOriginal` 回答审批，**只有审批成功**才发 `set_permission_mode`。两者先后到达 CLI 都得到所选模式：审批先到时工具切回规划前的模式、随后被切到所选模式；切换先到时模式已离开 `plan`，工具不再改动。审批失败（过期、已失效）时模式不变，审批重新出现。不需要放宽 SDK「只回传 native 建议」的约束。
- 「继续规划」：单行「要改什么（可选）」+ 按钮（或回车），以 `Deny` 回答，message 为「用户要继续规划，未批准」加上反馈原文。
- 之后的模式变化仍以 `system/status` 为准，按钮只在等待期间显示所选的模式。
- 手机（第 5 步）：pending 增加 `kind: "plan"`，`detail.plan` 为计划文本（超过 1500 bytes 时经现有 `pending_detail` 分页读取，批准仍需读完全文的 `review_token`），`operations` 为 `["start_auto","start_accept_edits","start","reject"]` 中 `plan_starts` 给出的那些，「继续规划」用 `reject` 带可选反馈。旧客户端只认识 `approve` / `reject`：`approve` 等同 `AllowOriginal`（回到规划前的模式），仍可用。在此之前手机把它当普通审批显示。

## 自动审阅显示

Codex 在 `approvalsReviewer: auto_review` 下发出 `item/autoApprovalReview/started` 与 `item/autoApprovalReview/completed`（payload 标为 UNSTABLE），并在需要人判断时照常发 `requestApproval`（现有审批流程已覆盖）。

已实现（2026-10-25）。和原设计的差别：

- 桌面 transcript 没有工具项（命令、文件改动不单独成行），所以不挂在 `targetItemId` 下，而是在审阅发生的位置插一条 notice 胶囊（`Notice::Review`），与「已中断」等同样式：「自动审阅中 · cargo test」→ 同一行原地换成「已自动批准 · 低风险 · cargo test」/「已自动拒绝 · 高风险 · rm -rf build」（警示色）/「自动审阅超时」/「自动审阅已中止」。动作按 `action.type` 摘成一行：命令原文、补丁的文件名、网络的 host、MCP 的工具名；`rationale` 在悬停时显示。`riskLevel`、`rationale` 缺失时只显示有的部分。
- 胶囊不算回复：它之后的第一条回复仍是这一轮的开头，带 Agent 图标。
- 解析容错：未知 `status` 显示为「自动审阅：<status>」；没有 `status` 的 payload 不显示，不影响该轮。
- 只在运行时可见：`ThreadItem` 没有审阅这一类，thread 历史不保存审阅，会话重新读取后就没有了。本机 rollout 中也没有可对照的样本（从未开过 auto_review），payload 以 0.164 的 schema 为准。
- 手机：不放在工具活动条目上（活动来自历史解析，而历史里没有审阅），而是像 `questions` 一样放在这条 assistant 消息上：`review: {status, risk, rationale, kind, action}`，`status` 用 Codex 原名；`text` 是英文的整句（`Auto-review denied (high risk): rm -rf build — <rationale>`），不认识该字段的客户端照常显示文字。见 [Session Catalog](../../../architecture/remote-session-catalog.md)。
- `guardianWarning` 显示为警示色的「审阅提示：<message>」胶囊（`Notice::Warning`）。`autoApprovalReview/strictReviewRequired` 未显示：它只带 `startedAtMs`，0.164 的 schema 说不出它要用户做什么。

## 实现顺序

1. SDK 与 adapter：Claude `set_permission_mode` 与启动参数；Codex 三项参数、`turn/start` 覆盖、`thread/settings/updated`、requirements 读取。离线测试用现有 fake CLI / `peer.py`。（已完成）
2. State/Action 与桌面 composer 按钮、新建会话选择。（已完成；「完全访问」的二次确认在弹出列表内完成，没有另开对话框。）
3. 规划审批卡片。（已完成桌面部分；手机部分随第 5 步。）
4. 自动审阅显示。（已完成，含手机消息上的 `review` 字段。）
5. control v1 `permission` / `set_permission` / `create.permission` 与 `docs/architecture/ios-session-control.md`。（已完成，含计划的 start_* 操作与 JSON Schema。）
6. meerkat-ios sheet 与新建会话选择。（已完成，meerkat-ios `8901558`：输入框的审批方式按钮与选择 Sheet、新建会话的选择、手机的计划卡片与全文页的开始执行。已装到 iPhone，界面待真机验收。）

## 待实测

- `set_permission_mode` 接受 `default` 还是只接受 `manual`；`system/status` 回报的是哪一个。两者都要能解析为「手动」。
- `auto` 不可用时 control error 的形状与文字。
- Codex daemon 上经 `turn/start` 覆盖后，终端 TUI 是否显示新模式；`thread/settings/updated` 是否在覆盖时发出。
- ~~`ExitPlanMode` 在 2.1.310 stream-json 下的 `permission_suggestions` 实际内容~~：读 binary 已确认没有（见「规划审批卡片」）。仍需真实 CLI 跑一轮规划，确认 `input.plan` 的注入与「批准后切换模式」两种先后顺序的结果。
- `item/autoApprovalReview/*` 的实际 payload 与 `requestApproval` 的先后顺序。

## 第二期

- 「自动审阅拒绝」列表与人工放行（`thread/approveGuardianDeniedAction`）。
- 用实验接口 `thread/settings/update` / `turn/settings/update` 让 Codex 切换立即生效。
- Codex 自定义 permission profile（`permissionProfile/list`）作为额外选项。
