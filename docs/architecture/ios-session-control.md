# iOS → Host 会话控制 v1

本文记录 Host 的会话控制语义。当前 `/v1` protobuf 消息走已认证的 Iroh 控制流，见[统一连接 v1](../protocol/connectivity-v1.md)与 [Host 业务协议](../../crates/meerkat-host/src/protocol/README.md#mobile-请求与订阅)。

示例用 JSON 简写表达操作语义。线上使用 protobuf，示例中的 `type` 表示 oneof 分支，错误对应 `Reply.error`，操作被拒对应 `ControlReply.failure`。字段定义见 [control.proto](../../proto/meerkat/v1/control.proto)。

## 封装与版本

所有控制请求通过 `Request.control` 发送；回复是同 `id` 的 `Reply`，外层 `Request.id` 只用于 RPC 关联，修改类请求内的 `id` 是 mutation ID。两者不要混用。

以查询选项为例，客户端发送 `Request { id, control: { options: {} } }`，Host 在相同 RPC ID 的 `Reply.control.options` 中返回 `control_version = 1`、epoch 和可用选项。下文示例省略 RPC 信封。

所有 mutation 都需要当前 epoch 和 1–128 bytes 的非空 mutation ID。`provider` 为 claude 或 codex。客户端忽略未知响应字段。对运行中的会话调用 `send` 会返回 `session_busy`，客户端可按能力显式选择排队或引导。

## 身份、能力与只读查询

catalog 与 conversation 使用相同 `(provider, session_id)`。尚无 native ID 的 Host 新会话使用 `remote:HOST_EPOCH:live-N`；获得 native ID 后使用 native ID，旧 remote alias 在同一 Host epoch 内继续有效。客户端应更新 canonical ID，不解析 opaque ID。

```json
{"type":"conversation","provider":"codex","session_id":"NATIVE_ID"}
```

```json
{"epoch":"HOST_EPOCH","revision":42,"session":{"provider":"codex","session_id":"NATIVE_ID","kind":"owned","status":"running","title":"Example","cwd":"/existing/project"},"running":true,"can_send":false,"capabilities":{"send":false,"resume":false,"steer":true,"enqueue":true,"interrupt":true,"approve":false,"answer":false,"reasons":{"send":"session_running","resume":"already_managed","steer":null,"enqueue":null,"interrupt":null,"approve":"no_pending_approval","answer":"no_pending_question"}},"states":{"running":true,"queued":true,"needs_approval":false,"needs_input":false,"read_only":false},"queue_paused":false,"queue":[{"id":"OPAQUE_MESSAGE_ID","text_truncated":false,"text":"next prompt","image_count":0,"status":"queued","error":null}],"queue_truncated":false,"pending":[],"approval_results":[],"messages":[],"truncated":false,"execution_error":null}
```

capabilities 中各操作为 bool，reasons 中 null 表示当前可用，否则是稳定原因码。catalog summary 也包含 capabilities 和 states；catalog 负责完整历史分页，conversation 的 messages 仅是有界实时快照。对未关联历史，conversation 返回 `messages_source: "catalog_detail"`，正文通过既有 catalog detail 读取。

**catalog/conversation/message 都不会启动模型。** 未关联的历史会话直接 send：Host 先关联它（同 resume），再发送这条消息，回执 accepted。iOS 从会话输入框发起该操作。这类会话的 capabilities 为 `send:true`、`images:true`、`resume:true`（`resume:true` 即「尚未关联，发送时关联」），设置权限/模型/思考强度仍为 `resume_required`，首条消息关联后可用。被占用或项目不可用时 `send`、`resume`、`images` 均为 false，三者的原因相同（`external_control_unsupported`、`project_unavailable`、`provider_unavailable`），send 也返回该原因。

显式 resume 仍可用，只关联不发送：

```json
{"type":"resume","id":"m-resume","epoch":"HOST_EPOCH","provider":"codex","session_id":"NATIVE_ID"}
```

```json
{"result":"accepted","epoch":"HOST_EPOCH","session":{"provider":"codex","session_id":"NATIVE_ID"},"running":false}
```

空闲历史关联后仅有本地 Conversation，不执行模型；首条消息才恢复执行。已管理会话复用同一 Conversation。共享 Codex daemon 上的会话关联即 attach；attach 期间 send 的消息进入队列（回执 queued），连上后发出；显式 resume 后 attach 期间的 send 返回 session_connecting。只有 Host 监测到的、已连接 daemon 的 thread 可以这样 attach；不会启动 daemon，也不会把 attach 失败退化为另起 writer/fork。Claude 外部进程、Codex 独立 writer 或占用状态不明确时返回 external_control_unsupported。

## Fork

会话可以整体 fork，也可以只保留到某一轮。catalog detail 与 conversation 快照里，每轮结束时的 assistant 消息可带 `fork_id`（opaque：Claude 为消息 uuid，Codex 为 turn id），手机在这些消息上显示「从这里 Fork」，原样传回：

```json
{"type":"fork","id":"m-fork","epoch":"HOST_EPOCH","provider":"claude","session_id":"NATIVE_ID","fork_id":"FORK_ID","text":"换个思路"}
```

```json
{"result":"accepted","message_id":"DEVICE:m-fork","session":{"provider":"claude","session_id":"remote:HOST_EPOCH:live-3"},"running":true}
```

与 create 一样，fork 带首条消息，新会话随之开始；不建空会话，也不选中桌面。返回的是新会话，session_id 在得到 native ID 前是 remote alias，消息状态与 send 相同。不带 `fork_id` 时 fork 整个会话。原会话不变；新会话先读取原会话的已保存记录，只显示到 `fork_id` 那一轮。

- `capabilities.fork` / `reasons.fork` 表示能否 fork；逐条可用性看消息上是否有 `fork_id`。运行中或等待审批的那一轮没有 `fork_id`，之前已结束的轮次仍可 fork。Claude 会话 compaction 之前的消息没有 `fork_id`。
- 拒绝：`session_running`（运行中不带 `fork_id`）、`fork_point_unavailable`（Host 管理的会话里找不到该 `fork_id`，刷新后重试）、`fork_unavailable`（会话尚无 native session）、`invalid_input`、`project_unavailable`、`session_not_found`、`history_unavailable`。未由 Host 管理的历史会话不在 Host 校验 `fork_id`，provider 不认时返回失败状态与 execution_error。
- 在别处运行的会话（终端、Codex App）也可以 fork：fork 只读取已保存的记录，不接管原会话。

## 空闲发送、运行中输入与结果追踪

```json
{"type":"send","id":"m-send","epoch":"HOST_EPOCH","provider":"codex","session_id":"NATIVE_ID","text":"继续检查测试"}
```

```json
{"result":"accepted","message_id":"OPAQUE_MESSAGE_ID","running":true,"epoch":"HOST_EPOCH","queue":[{"id":"OPAQUE_MESSAGE_ID","text_truncated":false,"text":"继续检查测试","image_count":0,"status":"accepted","error":null}]}
```

accepted 表示 Host 接受，**不代表 provider 已执行**。message_id 在设备间唯一，应原样保存。消息状态依次为 accepted（等待读取、worker 或命令确认）、sent（provider 已接受本轮输入）、completed / interrupted / failed；未发出的取消为 cancelled。provider 拒绝、连接断开、writer 争用均会留下失败状态，不自动以新 mutation 重发。失败时 error 为 `{code, message}`：code 是稳定原因码（`provider_execution_failed`、`send_failed`、`agent_error`、`worktree_failed`，或排队输入发出时被拒的原因如 `session_busy`，见 [`control.proto`](../../proto/meerkat/v1/control.proto) 的 `Failure`），message 是 Agent 或 Codex 的原话（英文），没有时为 null；conversation 的 `execution_error` 以同一结构说明会话上次为何失败（`agent_exited`、`daemon_lost`、`directory_missing` 等）。

运行中可显式排队，排的消息在当前轮结束后按顺序发出（想并入当前轮用下文的 steer）：

```json
{"type":"enqueue","id":"m-next","epoch":"HOST_EPOCH","provider":"codex","session_id":"NATIVE_ID","text":"下一轮只检查文档"}
```

```json
{"result":"queued","message_id":"OPAQUE_QUEUE_ID","queue_id":"OPAQUE_QUEUE_ID","queue":[{"id":"OPAQUE_QUEUE_ID","text_truncated":false,"text":"下一轮只检查文档","image_count":0,"status":"queued","error":null}]}
```

```json
{"type":"cancel_queued","id":"m-cancel","epoch":"HOST_EPOCH","provider":"codex","session_id":"NATIVE_ID","queue_id":"OPAQUE_QUEUE_ID"}
```

取消只处理仍 queued 的条目，返回 result=accepted 和 cancelled 状态。已发送、取消、已被引导或不存在时返回 queue_item_not_pending。每个会话最多 8 条尚未发送的队列项（桌面与手机共用同一条，见下文），每条 text 按 JSON 编码不超过 `MAX_CONTENT_BYTES`（128 MiB − 64 KiB），空白拒绝。每个 Host epoch 最多保留 256 条输入记录，容量耗尽返回 message_capacity，不驱逐未确认记录。队列只在内存里，Host 重启即丢。

队列 FIFO，一个会话一条，**桌面与手机共用**：任一端排的、改的、删的、引导的，另一端的快照都能看到，顺序即发出顺序。当前轮结束、没有审批/问题、且队列未暂停时发出队首一条，一轮一条，不合并。provider worker 释放的交接会保留原 message_id，等待 Closed 再恢复；已确认的 provider 拒绝不会静默重试，条目留在队首并带原因，队列暂停。

### 引导（steer）与编辑（edit_queued）

steer 引导**队列里的一条**待发消息，不再携带正文：

```json
{"type":"steer","id":"m-steer","epoch":"HOST_EPOCH","provider":"codex","session_id":"NATIVE_ID","queue_id":"OPAQUE_QUEUE_ID"}
```

- 轮在运行：该条离开队列并入当前轮，Agent 接着处理（Codex `turn/steer`；Claude 运行中写入 user 消息，下一个工具结果之后并入）。没有轮在运行：作为下一轮先发，不论队列是否暂停。
- 条目不在队列（已发出、已取消、已被引导）返回 queue_item_not_pending。
- 引导被 Agent 拒绝（Codex 当前轮是 review / compact、`expectedTurnId` 因这轮刚结束而不符等）：该条回到队列原位置，`error` 带 Agent 原话。若这轮已结束且队列未暂停，它按正常推进作为下一轮发出。
- 引导后用户停止：Claude 一律以 `cancel_queued: true` 中断，被引导、未并入的消息回到暂停队列的队首；已并入的保持原样。
- 不受队列暂停影响。capability `steer` 在可写会话上为 true；`steer_unsupported` 原因码已删除。

edit_queued 原位替换待发条目的正文，位置与图片不变，此前被拒的原因清除：

```json
{"type":"edit_queued","id":"m-edit","epoch":"HOST_EPOCH","provider":"codex","session_id":"NATIVE_ID","queue_id":"OPAQUE_QUEUE_ID","text":"改成只检查文档"}
```

条目已发出或已不在队列返回 queue_item_not_pending；没有图片的条目正文不能为空白，规则同 enqueue。手机只改文字，不能增删图片（图片在 Host 上，桌面编辑才可改图）。

### 队列快照字段

conversation 快照中：

| 字段 | 含义 |
|---|---|
| `queue` | 至多 16 条：先是全部待发消息（含桌面排的），按发出顺序，状态都是 queued；再是手机输入中已离开队列的记录，新的在前 |
| `queue[].text` | 待发条目裁到 4096 bytes，回执记录裁到 256 bytes |
| `queue[].text_truncated` | text 被裁剪；手机对这样的条目不提供编辑 |
| `queue[].image_count` | 条目带的图片数（取代原来的 `attachments`，快照不再带图片本身） |
| `queue[].error` | 待发条目上次被拒的原因，或 status 为 failed 时的原因 |
| `queue_truncated` | queue 被裁到 16 条 |
| `queue_paused` | 队列暂停，等 `resume_queue`；引导不受影响 |
| `queue_pause` | 暂停原因 `{code, message}`，未暂停为 null。code 为 `stopped`（用户停止了一轮），或 Agent 失败的稳定原因码（进程退出、daemon 断开、目录不存在、队首发送前被拒等），message 可能带 Agent 原话 |

停止时队列里有消息才会暂停，队列为空不暂停；队列被删空、引导空或编辑空时暂停随之解除。

快照只保留最近 16 条队列/消息记录，文本有界截断；queue_truncated=true 时旧记录仍保存在 Host，可以按 ID 精确查询：

```json
{"type":"message","provider":"codex","session_id":"NATIVE_ID","message_id":"OPAQUE_MESSAGE_ID"}
```

```json
{"epoch":"HOST_EPOCH","revision":51,"message":{"id":"OPAQUE_MESSAGE_ID","status":"failed","error":{"code":"provider_execution_failed","message":"Overloaded"}}}
```

## 停止当前执行

```json
{"type":"interrupt","id":"m-stop","epoch":"HOST_EPOCH","provider":"codex","session_id":"NATIVE_ID"}
```

返回 result=accepted 表示停止命令进入控制通道；running 可能仍为 true。随后查询 conversation，直到 running=false，或 execution_error/消息状态报告失败。会话与历史保留。空闲返回 not_running，控制通道不可用返回 control_unavailable。

Codex 0.163.0 可能在 ACK turn/start 后短暂拒绝 interrupt，原因是引擎尚无 active turn。SDK 仅对明确的该响应保留连接，worker 随后续 provider 事件重试；不新增 timer，不把其他拒绝视为成功。

停止（手机 interrupt 或桌面 Stop）时，若该会话队列里有消息就暂停整条队列（桌面与手机共用），避免停止后被下一条消息自动重新启动。未发出的队列项被取消时不会进入历史。恢复队列需显式操作：

```json
{"type":"resume_queue","id":"m-go","epoch":"HOST_EPOCH","provider":"codex","session_id":"NATIVE_ID"}
```

返回 accepted，queued 项会在可发送时继续；此时没有轮在跑就立刻发出队首。resume_queue 不启动新会话，resume 也不会隐式解除 stop 设置的队列暂停。

## 审批与问题

```json
{"pending":[{"id":"OPAQUE_PENDING_ID","kind":"approval","content":"Bash\n{\"command\":\"pwd\"}","detail":{"tool":"Bash","input":{"command":"pwd"}},"truncated":false,"operations":["approve","reject"],"reason":null}]}
```

```json
{"type":"respond","id":"m-approve","epoch":"HOST_EPOCH","provider":"claude","session_id":"NATIVE_ID","pending_id":"OPAQUE_PENDING_ID","operation":"approve"}
```

同样可提交 operation=reject。accepted 是提交回执；后续 approval_results 返回 `{pending_id,status:"resolved"|"failed",error}`。若 backend 响应失败且请求仍有效，pending 会重新出现以便重试。pending ID 包含 Host、会话和 attempt 身份，禁止解析或以列表下标替代。

手机或电脑首先成功提交的一方同步占有该 pending，后续不同 mutation 返回 stale_pending。已过期、已取消、旧 attempt 请求同样拒绝；相同 mutation 重试返回原回执。审批内容按 JSON 编码预算裁剪时，truncated=true，摘要 operations 仅允许 reject；未完成下述全文 review 的 approve 返回 pending_content_truncated。按 pending.operations 展示操作，不能只看 approve capability。

Agent 问用户的问题（Claude 的 AskUserQuestion、Codex 的 requestUserInput）为 kind=question，`questions` 按 Agent 的顺序列出每个问题，operations 为 `["answer"]`：

```json
{"pending":[{"id":"OPAQUE_PENDING_ID","kind":"question","content":"AskUserQuestion\n{…}","questions":[{"header":"Color","question":"Which color do you prefer?","options":[{"label":"Red","description":"Warm"},{"label":"Blue","description":""}],"multi_select":false,"other":true,"secret":false}],"truncated":false,"operations":["answer"],"reason":null}]}
```

每个问题带 `header`（小标题，可为空）、`question`（原文）、`options`（`label` 与可为空的 `description`；为空时要用户自己写答案）、`multi_select`（可选多个）、`other`（可写选项以外的答案；Claude 总是可以，Codex 看 isOther，没有选项时也可以）、`secret`（输入时遮蔽、不回显；Codex isSecret）。回答用 respond，operation=answer，带 `answers`，每题一条：

```json
{"type":"respond","id":"m-answer","epoch":"HOST_EPOCH","provider":"claude","session_id":"NATIVE_ID","pending_id":"OPAQUE_PENDING_ID","operation":"answer","answers":[{"index":0,"answers":["Blue"]}]}
```

`index` 是问题在 `questions` 中的位置，`answers` 是所选选项的 label 或自己写的文字，每条非空白、至多 16384 bytes；单选恰好一条（Codex 的问题都是单选），多选至少一条，选项以外的文字只在 `other` 为 true 时接受。缺题、多答、越界或重复的 index 返回 invalid_input；`answers` 只与 answer 同用，answer 也不带 review_token / feedback，否则 invalid_input。问题不能 approve / reject（operation_unsupported），answer 用于审批返回 not_a_question。答案不能伪装为普通消息或批准。Host 把答案交给 Agent：Claude 按问题原文，多选以 `", "` 连接（Claude Code 自己的约定；label 本身含逗号时有歧义，Host 原样连接、不转义）；Codex 按问题 id，`{"answers":[…]}`。与审批相同：先成功的一方占有该 pending，Agent 撤回问题（如共享 daemon 线程上 TUI 先答了）后 pending 随之消失，再答返回 stale_pending，不向 Agent 写任何内容；`capabilities.answer` 在有问题待答时为 true，否则 reasons.answer 为 `no_pending_question`（只读会话为 `external_control_unsupported`，未关联的历史会话为 `resume_required`）。`secret` 问题的答案不写日志、不进通知、不回显到 pending。问题的全文同样可用 pending_detail 读取，末页 operations 为 `["answer"]`，作答不需要 review_token。Host 取不到具体请求时（例如未关联的 daemon 会话在 waitingOnUserInput），states.needs_input 为 true、pending_unavailable_reason=provider_pending_unavailable。

## 并发、刷新与恢复

- State/Action 是唯一 mutation owner，定向操作不更改电脑 selected/hold，不覆盖桌面 draft。桌面与手机共用一条队列，按顺序发出；审批/问题未解决时不发下一轮。
- conversation 快照的消息带 `index` 与版本标记 `v`，快照带 `messages_start` / `messages_from`。再读时带 `since` 只取变化的部分，正在生成的回复只发新增文字，见 [增量读取](mobile-websocket-updates.md#增量读取)。
- iOS 前台查看会话时订阅变化，收到通知后读取 conversation 快照，并用 revision 避免重复绘制。重连后重新订阅和读取，后台任务由 Host 继续执行。
- mutation 去重键为认证设备 + id；同 epoch 同请求返回原回执，不同内容复用 id 返回 id_conflict。回执是提交时快照，最新状态用 conversation/message 读取。断线、control_timeout 都不代表未执行，重连后先以相同 id/epoch 重试。
- Host 内存保存 receipts、消息结果和队列；断线后继续执行。Host 重启生成新 epoch，旧 mutation 返回 host_restarted，队列及内存结果不自动恢复或重放。native 历史仍可重新查询，直接发送即重新关联。iOS 必须提示旧队列状态未知，不自动重发旧消息。
- Host 保留最新的 2048 条 receipt，满了先淘汰最早的一条；每条只存回执与请求编码的 SHA-256 摘要，不存请求本身（问题的答案不留在 Host）。失败的无副作用请求不占 receipt。重试预期在数秒内发生；已淘汰的 id 再发即当作新请求执行。

## 常见拒绝

| error | 处理 |
|---|---|
| host_restarted | 刷新 options/catalog；不要重放旧队列 |
| resume_required | 未关联的历史会话不接受此操作（send 除外，send 会关联它）；发送消息或 resume 后再试 |
| external_control_unsupported | 当前外部 writer 无受支持控制通道，不另起进程 |
| session_busy | 当前在运行；可询问用户 enqueue |
| session_connecting | 等待 attach/worker 关闭后刷新能力 |
| fork_point_unavailable | 刷新 detail/conversation，用新的 fork_id |
| pending_approval | 先处理 pending |
| stale_pending | 刷新 pending，旧按钮失效 |
| queue_item_not_pending | steer / edit_queued / cancel_queued 的条目已发出、已取消、已被引导或不存在；刷新快照 |
| not_a_question | answer 只用于 kind=question 的 pending；刷新 pending |
| operation_unsupported | 该 pending 不提供此操作（如对问题 approve / reject）；按 pending.operations 展示 |
| message_capacity / queue_full | 未接受本次输入，不自动换 ID 重试 |
| send_failed / provider_unavailable / project_unavailable | 显示失败原因，刷新状态后由用户决定 |
| policy_disallowed / config_unknown | set_permission 或 create.permission 选了此时不可选的审批方式；按 `permission.options[].reason` 显示，不重试 |
| not_a_git_repository | create.worktree 的项目不在 git 仓库里；不建会话。看 `options.projects[].git`，不为 false 的项目提供该选项 |
| models_loading | set_model 或 create.model 时 Host 还没读到该 Agent 的模型列表；稍后重新请求 options 再选 |
| invalid_input | 例如不属于该 Agent 的审批方式 id 或模型 id，或 feedback 随了非计划的 reject |

客户端同时处理 RPC 错误和控制操作的拒绝结果，按错误码决定是否刷新或重试。


## 审批全文 review（approval_detail_version=1）

Host 通过 `options.approval_detail_version = 1` 声明支持全文审阅。客户端须先读取全文才能批准被裁剪的请求。打开全文时发送：

```json
{"type":"pending_detail","epoch":"HOST_EPOCH","provider":"claude","session_id":"NATIVE_ID","pending_id":"OPAQUE_PENDING_ID","offset":0}
```

响应包含 `epoch,pending_id,review_token,offset,next_offset,total_bytes,chunk,complete,operations`。`chunk` 是完整 JSON 文本的一段，完整文本结构为 `{"content":"原始审批显示文本","detail":{...原始结构化审批...}}`。JSON decode 响应后按顺序拼接 chunk（不插入换行），最后再解析完整文本；`offset/next_offset/total_bytes` 都是该文本的 UTF-8 byte offset，不是 Swift Character 下标。每页 chunk 的 JSON 编码预算为 8192 bytes，UTF-8 不切断；全文上限为 262144 bytes。后续请求带相同 `review_token` 与前页 `next_offset`。可重试已读 offset，不可跳读；`operations` 只有 complete=true 时才给出，且仍尊重 provider availableDecisions。

用户看到重组后的完整 content 和 detail，且最后一页 complete=true 后，才显示该页 operations 中的批准按钮。批准仍发 respond，并增加 `review_token`（其他字段、idempotency 规则不变）。Token 不是批准授权或替代用户确认，只证明该配对设备获取了当前审批完整内容；客户端负责完整展示并等待用户明确批准。

Host 将 token 绑定认证 device、opaque pending_id、精确 content 和 detail；所有页面按当前审批重新验证。未读完、换设备、内容/detail 变化、token 超过 10 分钟均不能批准。长审批无有效 token 仍返回 pending_content_truncated；短审批附带失效 token 返回 stale_review，未裁剪的短审批可直接处理。审批已解决、取消、attempt 变化返回 stale_pending。reject 无需 review/token，始终按 provider 操作检查。重新打开全文时从 offset=0 不带 token 开始，会替换同一设备同一 pending 的旧 review；全 Host 最多 16 个未过期 review，读请求惰性清理（无 timer）。

错误：`pending_detail_too_large`（超过全文上限，手机保留拒绝并提示去电脑查看）、`review_capacity`（稍后重试或电脑处理）、`stale_review`（重新加载全文）、`invalid_offset`（从头重读）。Host 重启仍为 host_restarted。手机离开审批页面、切换 pending、epoch 改变或加载失败时，应丢弃本地 chunk/token，不显示批准按钮。服务端 receipt 仍允许相同 mutation 重试返回原 accepted；若 provider 后续失败令 pending 重新出现，必须重新获取全文/token。

## 审批方式（permission_version=1）

Host 通过 `options.permission_version = 1` 声明支持选择审批方式。设计与取舍见 [审批模式设计](../archive/superpowers/specs/2026-10-25-permission-mode-design.md)，字段以 [`control.proto`](../../proto/meerkat/v1/control.proto) 的 `Permission`、`SetPermission` 为准。

Host 管理且手机可操作的会话，conversation 快照与回执带 `permission`（只读会话没有）：

```json
{"permission":{"current":"config","pending":"auto_review","applies":"next_turn","options":[{"id":"ask","available":true,"reason":null,"risk":false},{"id":"auto_review","available":true,"reason":null,"risk":false},{"id":"full_access","available":true,"reason":null,"risk":true},{"id":"config","available":true,"reason":null,"risk":false}],"error":null}}
```

- 选项 id：Claude 为 `default`（手动）、`acceptEdits`（接受编辑）、`plan`（规划）、`auto`（自动）；Codex 为 `ask`（请求批准）、`auto_review`（替我批准）、`full_access`（完全访问）、`config`（自定义 config.toml）。线上为 `PermissionId` enum（如 `auto_review` 即 `PERMISSION_ID_AUTO_REVIEW`），`set_permission.option` 与 `create.permission` 同样用它。文案与图标由客户端按 id 本地化；`options` 的顺序即显示顺序，未知 id 不显示。
- `current`：正在使用的选项。未知或没有对应选项（如 Claude 的 `dontAsk`）时为 null；尚未启动的 Codex 会话为 `config`（启动时不带设置）。
- `pending`：已选、尚未生效的选项（发送第一条消息前、Claude 切换途中、Codex 下一轮之前）。
- `applies`：现在选择何时生效。`now`：Claude 立即，或尚未启动的会话随启动；`next_turn`：已启动的 Codex，随下一条消息。客户端在 `next_turn` 时说明「下一条消息起生效」。
- `available:false` 的选项附 `reason`：`policy_disallowed`（组织策略不允许）、`config_unknown`（这次运行还不知道 config.toml 的设置；发送前、不运行时或新会话里可选）。
- `risk:true`（完全访问）由客户端先请用户确认，Host 不再二次确认。
- `error`：最近一次选择为何没有生效 `{code, message}`，`code` 为上述原因码或 `permission_refused`（Agent 拒绝，`message` 为它的原因，英文）；再选一次时清除。
- `capabilities.set_permission` / `reasons.set_permission`：只读会话为 false 与 `external_control_unsupported`；未关联的历史会话为 false 与 `resume_required`。

切换：

```json
{"type":"set_permission","id":"m-mode","epoch":"HOST_EPOCH","provider":"codex","session_id":"NATIVE_ID","option":"auto_review"}
```

回执为该会话快照（`result:"accepted"`），之后以 `permission.current` / `pending` 为准。不属于该 Agent 的 id 返回 invalid_input；`available:false` 的返回它的 reason，不在桌面留下错误。

新建会话可带审批方式：`create` 增加可选的 `permission`（同上 id）。不带时由 Agent 自己的设置决定（Claude 的 settings、Codex 的 config.toml）。

Codex「替我批准」的自动审阅出现在 conversation 的 messages 里，与 catalog detail 相同：assistant 消息带 `review: {status, risk, rationale, kind, action}`，text 为英文整句，见 [Session Catalog](remote-session-catalog.md)。

## 模型

设计与取舍见 [模型切换设计](../archive/superpowers/specs/2026-10-26-model-switch-design.md)，字段以 [`control.proto`](../../proto/meerkat/v1/control.proto) 的 `ModelOption`、`Model`、`SetModel` 为准。

可选的模型按 Agent 列在 `options.agents[].models`（按显示顺序，至多 64 个），来自 Agent 自己：Claude 的列表含 `default`（Claude Code settings 决定的默认模型）和 `opus`、`sonnet` 这样的别名，Codex 的是 `model/list`。名称与说明是 Agent 给的英文，客户端原样显示。Host 还没读到时为 null，并同时开始读取；客户端稍后（`poll_after_ms`）再请求 `options`。

```json
{"agents":[{"id":"claude","name":"Claude Code","models":[{"id":"default","name":"Default (recommended)","description":"Opus 5.5 · Best for everyday, complex tasks"},{"id":"sonnet","name":"Sonnet 5.5","description":"Most efficient for simpler tasks"}]},{"id":"codex","name":"Codex","models":null}]}
```

Host 管理且手机可操作的会话，conversation 快照与回执带 `model`（只读会话没有）：

```json
{"model":{"current":"opus","name":"Opus 5.5","pending":null,"applies":"now","error":null}}
```

- `current`：正在使用的选项 id。Agent 报告的模型对不上任何选项、或还没报告时为 null。
- `name`：要显示的名称。对不上选项时为 Agent 报告的模型 id，未知时为 null（客户端显示「默认模型」）。
- `pending`：已选、尚未生效的选项 id；`applies` 同审批方式，`next_turn` 时说明「下一条消息起生效」。
- `error`：最近一次选择为何没有生效，`{code:"model_refused", message}`，`message` 为 Agent 的原因（英文）；再选一次时清除。
- `capabilities.set_model` / `reasons.set_model`：同 `set_permission`。

切换：

```json
{"type":"set_model","id":"m-model","epoch":"HOST_EPOCH","provider":"claude","session_id":"NATIVE_ID","option":"sonnet"}
```

回执为该会话快照（`result:"accepted"`），之后以 `model.current` / `pending` / `error` 为准。不在该 Agent 列表里的 id 返回 invalid_input，Host 还没读到列表返回 models_loading。

新建会话可带模型：`create` 增加可选的 `model`（同上 id），校验同上。不带时由 Agent 自己的设置决定。

### 推理强度

在模型列表里选：每个模型带 `efforts`（该模型可选的档，按 Agent 的顺序，不支持强度时为空）与 `default`（不选模型时 Agent 用的那个：Claude 的 `default` 行、Codex 的默认模型）。档名是 Agent 自己的（`low`、`medium`、`high`、`xhigh`、`max`、`ultra`…），客户端本地化认识的，其余原样显示。

```json
{"id":"default","name":"Default (recommended)","description":"Opus 5.5 · Best for everyday, complex tasks","efforts":["low","medium","high","xhigh","max"],"default":true}
```

快照与回执带 `effort`（只读会话没有）：

```json
{"effort":{"current":"high","pending":null,"applies":"now","options":["low","medium","high","xhigh","max"],"error":null}}
```

- `current`：Agent 报告的当前档；未知、或模型不支持强度时为 null。
- `options`：现在可选的档，取所选模型（否则在用的、尚未启动时 Agent 默认的模型）支持的那些；为空时不显示强度。选了另一个模型后，以下一次快照的 `options` 为准。
- `pending`、`applies` 同模型；`error` 为 `{code:"effort_refused", message}`。Claude 对它不接受的档也回成功，Host 读回核对，不同即报告失败，`message` 说它仍在用的档。
- `capabilities.set_effort` / `reasons.set_effort`：同 `set_model`。

切换：`{"type":"set_effort","id":"m-effort","epoch":"HOST_EPOCH","provider":"claude","session_id":"NATIVE_ID","option":"high"}`，不在 `effort.options` 里返回 invalid_input。选了不支持当前强度的模型时，所选与已生效的强度一起丢掉，由 Agent 按新模型决定。

`create` 增加可选的 `effort`，须是所带 `model`（不带时为 `default: true` 的模型）的 `efforts` 之一。

## 计划（规划模式结束）

Claude 在规划模式结束时请求批准计划（`ExitPlanMode`）。pending 使用 `kind:"approval"` 并携带 `plan:true`，计划正文在 `detail.input.plan`（detail 超过 1500 bytes 时列表只留精简字段、没有 plan，用 pending_detail 读全文）。

```json
{"pending":[{"id":"OPAQUE_PENDING_ID","kind":"approval","plan":true,"content":"ExitPlanMode\n{\"plan\":\"# Plan\\n- one step\",…}","detail":{"tool":"ExitPlanMode","input":{"plan":"# Plan\n- one step","planFilePath":"/plans/p.md"}},"truncated":false,"operations":["start_accept_edits","start","approve","reject"],"reason":null}]}
```

- `start_accept_edits`：批准并改为自动接受编辑；`start`：批准并逐项审批；`start_auto`：批准并用自动模式，只在进入规划前是自动模式时出现，且排在最前。第一个 start 是建议的。Host 先批准、批准成功后才切换模式；批准没有生效时模式不变，pending 重新出现。
- `approve`：批准并回到进入规划前的模式（Claude 自己的行为），给不认识 plan 的客户端。
- `reject`：继续规划，可带 `feedback`（要改什么，UTF-8 至多 16384 bytes），Host 原样交给 Claude。feedback 只能随计划的 reject，否则 invalid_input。
- 被裁剪的计划（`truncated:true`）与其他审批一样，读完全文、带 review_token 才能 start 或 approve。

```json
{"type":"respond","id":"m-start","epoch":"HOST_EPOCH","provider":"claude","session_id":"NATIVE_ID","pending_id":"OPAQUE_PENDING_ID","operation":"start_accept_edits"}
```

## Worktree

`create` 增加可选的 `worktree: bool`（缺省 false）：为 true 时在项目所在仓库的新 git worktree 里开会话，而不是项目目录。`options.projects[].git` 说明项目是否在 git 仓库里，只有为 true 的项目才提供这个选项。

- 项目不在 git 仓库里返回 `not_a_git_repository`，不建会话。其余校验与不带 `worktree` 时相同。
- 请求排上队即 `accepted`，不等 worktree 建好；等待期间消息状态保持 `accepted`。同一 id 重发得到原回执，不会建第二个 worktree。
- 第一条消息等 worktree 建好才发出，在 worktree 里运行；等待期间对该会话 send 返回 `session_busy`。分支为 `meerkat/<id>`，从项目当前 HEAD 创建。
- 会话快照增加 `worktree`（拥有的会话才有；没有 worktree 时为 `null`）：`{"state":"creating"|"ready"|"failed","branch":..,"path":..,"error":..}`。`ready` 时带 `branch` 与 `path`；`failed` 时 `error` 为 `{"code":"worktree_failed","message":git 的原话}`，其余为 null。
- 创建失败是快照里的 error，不是拒绝码：第一条消息没有发出，它的状态（`message` 与快照 `queue`）变为 `failed`，error 同为 `{"code":"worktree_failed","message":git 的原话}`。会话停在 `failed`：客户端显示错误，由用户另建会话。

## 账号用量

只读请求 `account_usage`（`ControlRequest` 的 `AccountUsageRequest { refresh }`，回复 `AccountUsageResult`，字段以 [`control.proto`](../../proto/meerkat/v1/control.proto) 为准），不要求 epoch。回复为每个 Agent 一项 `AgentAccountUsage`：`state`（未读 / 读取中 / 已读 / 失败）、`usage`（套餐名 `plan`；`plan_limits` 为 false 表示当前登录方式没有套餐额度；各额度窗口 `windows` 的已用比例、重置时间与长度；读取时间 `read_at_ms`）与 `error`（`account_usage_unavailable`，`message` 是 Agent 的原话）。读取中与失败后保留上次的 `usage`。

- 用量由主机上的 Agent 用它自己的登录读取（Claude Code 的 `get_usage`、Codex app-server 的 `account/rateLimits/read`），手机与 Host 都不接触凭据。Host 每个 Agent 共享一份结果，desktop 与手机读取同一份数据：查看时缓存满 10 分钟、请求带 `refresh` 或 Host 管理的会话结束一轮时，刷新对应 Agent 的用量。
- 手机没有订阅：只在显示用量时请求。回复带 `poll_after_ms`（有 Agent 正在读取时为 1500，否则为 0）时，隔这么久再请求一次以取得结果；为 0 即停止。下拉刷新发 `refresh: true`。
- iOS 在主机详情页（侧栏主机卡片的快切里点「主机详情」，或 设置 →「连接」→「主机」）「当前连接」分组下的「账号用量」分组里显示，只在已连接时请求，换主机时清空重读。

