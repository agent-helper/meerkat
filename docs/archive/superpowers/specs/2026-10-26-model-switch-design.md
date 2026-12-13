# 模型切换（Model switch）设计

日期：2026-10-26。状态：已实现，待真机验收。涉及仓库：`meerkat-desktop`（主体）、`meerkat-ios`（选择界面）。
依据：本机 Claude Code 2.1.310 binary 中的控制协议 schema 与一次隔离实测（`initialize`、`set_model`），codex-cli 0.164.0 `app-server generate-json-schema` 与一次 `model/list` 实测。形态照搬 [审批模式](2026-10-25-permission-mode-design.md)。

## 背景

两个 Agent 都能在会话中途切换模型，接口都已公开：

| | Claude Code（stream-json 控制协议） | Codex app-server |
|---|---|---|
| 可选模型 | `initialize` 响应的 `models`：`value`、`resolvedModel`、`displayName`、`description`（另有 effort 等能力） | `model/list`：`model`、`displayName`、`description`、`isDefault`、`supportedReasoningEfforts`；分页 `nextCursor` |
| 启动时指定 | `--model <value>` | `thread/start|resume|fork` 的 `model` |
| 中途切换 | 控制请求 `set_model {model}`，立即生效；成功回 `{model: 解析后的 id}`，失败回 `error` 与 `error_code`（如 `not_found`）；`null` / `"default"` 回到会话默认 | `turn/start` 的 `model`，「本轮及之后」 |
| 当前值 | `system/init` 的 `model`（解析后的 id，如 `claude-opus-5-5`）；`set_model` 的回答 | start/resume/fork 响应的 `model`；`thread/settings/updated` 的 `threadSettings.model` |

实测（2026-10-26，Claude 隔离配置）：`models` 13 行，首行 `{"value":"default","resolvedModel":"claude-opus-5-5","displayName":"Default (recommended)"}`，其后为 `opus`、`fable`、`sonnet`、`haiku` 别名与若干完整 id；`current_model` 缺省。`set_model "sonnet"` → `{"model":"claude-sonnet-5-5"}`；未知模型 → `error: "Model 'x' not found"`、`error_code: "not_found"`。Codex `model/list` 7 行，无分页，`isDefault` 标出默认模型。

Meerkat 现状：两个 SDK crate 只有启动参数 `model: Option<String>`，一直为 `None`；没有模型列表、没有中途切换，手机协议没有模型字段。

## 目标

1. 桌面对话框与手机都能看到会话当前的模型，并从 Agent 自己给出的列表中切换。
2. 新建会话（桌面与手机 `create`）可以选模型；不选时与现在相同（跟随 Agent 自己的设置）。
3. 切换失败时显示 Agent 给的原因，不假装已切换。
4. 选过的模型在 worker 释放后重新 Resume 时保持。

## 非目标

- Claude fast mode、Codex service tier、Claude ultracode：不做。推理强度见文末「推理强度」一节（第二步加入）。
- 终端里的 Claude 会话、Codex 独立 writer 会话：只读，不显示、不切换（同审批模式）。
- 改写用户的 `settings.json` / `config.toml`：选择只作用于会话。
- 自行维护模型清单或别名表：列表一律来自 Agent。

## 反目标

- 界面显示已切换，而 Agent 实际仍在旧模型（Codex 要到下一轮才生效却显示为已生效；Claude 拒绝了却显示新模型）。
- 为了读模型列表在 GUI 启动时拉起 Agent 进程，或轮询。
- 手机快照因为模型列表明显变大。

## 模型列表（catalog）

统一为 `ModelOption { id, name, description, resolved }`（`host::domain`）：

- Claude：`id` = `value`，`name` = `displayName`，`resolved` = `resolvedModel`；`disabled: true` 的行不列出。
- Codex：`id` = `model`，`name` = `displayName`，`resolved` 为空；`hidden` 的不列出（`model/list` 默认已排除）。分页最多读 5 页。

列表按 Agent 存在 `AgentChat`（不是每个会话一份）。Claude 每次有 worker 连上就用它 `initialize` 的回答替换（用户自己的配置，最准确，不多一次请求）。Codex 不在会话连接上调 `model/list`：SDK 在 RPC 超时时会关闭连接，一次慢的列表请求会拖垮会话；改为 worker 连上（`Bound`）后若列表未知，另起只读读取。

按需读取（**我的取舍**）：桌面打开模型列表、Codex worker 连上、手机请求 `options` 时，若该 Agent 的列表未知且没有在读，就在后台读一次：

- Claude：隔离启动（`ConfigScope::Isolated`，即 `--setting-sources=` 与 `--strict-mcp-config`）加 `--no-session-persistence`，只做 `initialize`，读到列表即关闭；不发消息，不留会话文件。隔离配置读到的列表可能与用户 settings 里的 `availableModels` 限制不同，之后第一个 worker 连上就会替换。
- Codex：只读的 `codex_app_server::Query` 调 `model/list`。

读取失败只记日志，列表保持未知；下次需要时再读。

## 会话状态

与审批模式对应，`Conversation` 增加：

- `model: Option<String>`：Agent 最后报告的模型（原生 id，Claude 为解析后的 id）。
- `model_choice: Option<String>`：用户选了、尚未生效的选项 id。
- `model_applied: Option<String>`：最后生效的选项 id，用来在多个选项解析为同一模型时（Claude 的 `default` 与 `opus`）显示用户选的那个。
- `model_error: Option<String>`：最近一次选择为何没有生效（Agent 原文），再选时清除。
- `model_launched`：worker 启动时带的选项，第一次报告时结算（同 `launched_with`）。

当前选项：`model_applied` 仍与报告一致时取它；否则取 `id == 报告` 的行，再否则取 `resolved == 报告` 的非 `default` 行，最后才是 `default` 行；都对不上时只显示原始 id。

何时生效：Claude 立即（`set_model`，成功即 `ModelApplied`，回答里的模型即报告值）；已启动的 Codex 随下一轮（`turn/start` 带 `model`，被接受后 `ModelApplied`，被拒绝时丢掉覆盖并报告失败，与审批模式相同）。尚未启动的会话随启动。

启动：带「已选的，否则已生效的」选项。Claude 的 `default` 不传 `--model`（会话默认即 settings）。Codex daemon 上的共享会话同样只在用户选过时才带。

`Action::SetAgentModel(String)`、`Command::SetModel(String)`、`Update::{Models, ModelApplied, ModelFailed}`、`ProviderEvent::ModelChanged`。

## 桌面界面

- composer 底部审批方式按钮右侧一个模型按钮：图标 + 当前模型名。尚未启动且未选择时显示「默认模型」。
- 点开为列表：每行名称 + 一行说明，勾选当前项（已选未生效时勾选所选）。列表未知时显示「正在读取模型…」并开始读取。
- Codex 待生效时按钮显示「下一条消息起：<名称>」，列表底部说明「从下一条消息起生效」。
- 切换失败：输入框上方一行错误文字（同审批模式）。
- 只读会话不显示按钮。

## 手机协议（control v1 增量）

内部开发阶段 Host 与 iOS 同步修改，直接加字段，不加版本号。

读：

- `options.agents[]` 增加 `models`：`[{id, name, description}]`；Host 还没读到时为 null（并开始读取），客户端稍后再请求 `options`。
- conversation 快照与回执（Host 管理、手机可操作的会话）增加：

```json
"model":{"current":"opus","name":"Opus 5.5","pending":null,"applies":"now","error":null}
```

`current` 为选项 id（对不上任何选项时为 null），`name` 为要显示的名称（对不上时是原始 id，未知时为 null），`pending`、`applies` 同审批模式，`error` 为 `{code:"model_refused", message}`。列表不放进快照，用 `options` 的。

- `capabilities.set_model` / `reasons.set_model`：同 `set_permission`（`external_control_unsupported`、`resume_required`）。

写：

```json
{"type":"set_model","id":"m-1","epoch":"HOST_EPOCH","provider":"claude","session_id":"NATIVE_ID","option":"sonnet"}
```

- 回执 `accepted` 后以快照的 `model.current` / `pending` / `error` 为准。
- 拒绝：`invalid_input`（不在该 Agent 列表里的 id）、`models_loading`（Host 还没读到列表，稍后重试）、只读与未关联的历史会话同 `set_permission`。
- `create` 增加可选 `model`（选项 id），校验同上；不带时由 Agent 自己的设置决定。

## iOS（meerkat-ios）

- `ConversationInputBar`：审批方式按钮旁的模型按钮，点开为 sheet（列表来自 `options`），Codex `next_turn` 时 sheet 底部说明「下一条消息起生效」。
- `SessionComposerSheet`：新增一行模型选择，随 `create.model` 发出。
- `models` 为 null 时 sheet 显示读取中，并在 `poll_after_ms` 后重新请求 `options`。

## 实现顺序

1. SDK：Claude 保存 `initialize` 响应、`Client::set_model`、`no_session_persistence`；Codex `turn/start` 的模型覆盖、`model/list`（Client 与 Query）、线程响应里的模型。离线测试用 fake CLI / `peer.py`。（已完成）
2. Domain / adapter / worker / `Conversation` 与桌面 composer 按钮、后台读取列表。（已完成）
3. control 协议、JSON Schema、`docs/architecture/ios-session-control.md`。（已完成）
4. meerkat-ios。（已完成，meerkat-ios `909abfd`：「+」里的「模型」一项与列表页、新建会话的模型选择。已装到 iPhone，界面待真机验收。）

## 推理强度（2026-10-26 加入）

用户要求：强度放在模型列表里，选完模型接着选强度。状态：已完成。desktop `de75442`（控制回答无 response 的修复）、`a32b025`、`1493e72`、`37f213e`；meerkat-ios `582e376`，已装到 iPhone，界面待真机验收。

接口（本机实测，Claude 隔离配置、不发消息）：

| | Claude Code 2.1.310 | Codex app-server 0.164 |
|---|---|---|
| 每个模型可选的档 | `initialize` 的 `models[].supportedEffortLevels`（`supportsEffort` 为 false 时没有） | `model/list` 的 `supportedReasoningEfforts[].reasoningEffort` |
| 启动时指定 | `--effort <level>` | 线程请求没有这个参数：随第一条消息的 `turn/start` 带上 |
| 中途切换 | `apply_flag_settings {settings:{effortLevel}}`，立即生效（官方 Remote Control 也用它） | `turn/start` 的 `effort`，本轮及之后 |
| 当前值 | `system/init` 的 `effort`（不支持强度的模型为 null）；`get_settings` 的 `applied.effort` | 线程回答的 `reasoningEffort`；`thread/settings/updated` 的 `effort` |

实测的坑：`apply_flag_settings` 对不认识的档（`turbo`）、对不支持强度的模型（Haiku 4.5）都回 `success` 却不生效。所以 Claude 设完后读 `get_settings` 核对，与所选不同即报告失败。切换模型后强度可能随模型变，Claude 在 `set_model` 成功后也读一次 `get_settings` 上报。

- `ModelOption` 增加 `efforts`（该模型可选的档，按 Agent 给的顺序；不支持时为空）与 `default`（Claude 的 `default` 行；Codex 见下）。
- 可选的档取「目标模型」：已选未生效的模型，否则在用的模型，否则（尚未启动）Agent 的默认模型。目标模型不支持强度时不显示强度。
- Codex 的默认模型是不选模型时线程实际跑的那个：读模型时顺带 `config/read`（不带 `cwd`，即用户级 config.toml），`model` 有值时标它为 `default`，没有才用 `isDefault`；config.toml 写的模型不在列表里时没有默认模型，不显示强度。实测（2026-10-27，Codex 0.164，隔离 `CODEX_HOME`，不发消息）：`isDefault` 不随 config.toml 变（设 `model = "gpt-5.5"` 后仍标 `gpt-6.1-sol`），`thread/start` 却跑 `gpt-5.5`；两者可选的档不同（`gpt-5.5` 最高 `xhigh`，`gpt-6.1-sol` 到 `ultra`）。`model_reasoning_effort` 写了模型不支持的档（`gpt-5.5` + `max`）时 `thread/start` 照样报告 `max`，不校验。旧式 `profile = "…"` 在 0.164 里让 `config/read` 直接报错，无需处理。
- 已知限制：已信任（`trust_level = "trusted"`）的项目自带 `.codex/config.toml` 写了别的 `model` 时，线程跑项目的模型（实测），而模型列表不分项目，默认模型与可选的档仍按用户级 config.toml。未信任的项目不覆盖。
- `Conversation` 增加 `effort`、`effort_choice`、`effort_error`、`effort_applied`、`effort_launched`，语义同模型；何时生效同模型。选了不支持所选强度的模型时，所选与已生效的强度一起丢掉，由 Agent 按新模型决定。
- 桌面：模型按钮显示「模型名 · 强度」；列表下方一行「推理强度」，每档一个按钮，勾选当前档。
- 协议：`options.agents[].models[]` 增加 `efforts`、`default`；快照增加 `effort: {current, pending, applies, options, error}`（`options` 为目标模型可选的档）；新增 `set_effort`，`create` 可带 `effort`；`capabilities.set_effort` 同 `set_model`。不在可选档里返回 invalid_input。
- iOS：模型列表页下方一节「推理强度」。档名本地化：low 低、medium 中、high 高、xhigh 超高、max 最高、ultra 极限，其他原样显示。

## 待实测

- Claude `system/init` 在每轮都发出还是只在首轮；`set_model` 后下一轮 init 的 `model` 是否为新值。
- Claude 用户 settings 设了 `model` 时，`default` 行（「Default (recommended)」）与不传 `--model` 是否一致。
- Codex `turn/start` 带 `model` 后是否发 `thread/settings/updated`；daemon 上终端 TUI 是否显示新模型。
- Codex 切到不支持当前 effort 的模型时的行为。
