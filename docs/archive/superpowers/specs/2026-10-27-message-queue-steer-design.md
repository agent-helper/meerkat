# 消息排队与引导（Queue & Steer）设计

日期：2026-10-27。状态：已实现，待真机验收（实测：[排队与引导实测](../../verification/2026-10-27-queue-steer-spike.md)）。涉及仓库：`meerkat-desktop`（主体：SDK crate、State、对话框、Host 协议）、`meerkat-ios`（队列行的引导与编辑）。
依据：本机 codex-cli 0.164.0 `app-server generate-ts` 导出的协议；本机 Claude Code 2.1.310 binary 中的 stream-json schema 与命令队列代码（静态阅读，**未实测**，见「先做的实测」）；用户提供的 Codex 桌面版排队界面截图两张（运行中、停止后）。

## 背景

Agent 运行中，用户常想追加话：要么「这轮做完再说」（排队），要么「现在就改方向」（引导，steer）。现状：

| | 桌面 | 手机（Host 协议 control v1） |
|---|---|---|
| Codex 运行中发送 | 只能存一条 `Conversation::after_turn`，以 notice 显示在输入框上方，可取消回草稿；本轮怎么结束都会发出 | `enqueue` 进 `State::remote_inputs`，每会话最多 8 条，可 `cancel_queued` |
| Claude 运行中发送 | 不能，只有停止按钮 | 同 Codex（Host 自己排队） |
| 停止后 | `after_turn` 照样发出 | 队列暂停（`remote_paused`），`resume_queue` 恢复 |
| 引导 | 无 | `steer` 请求存在，两个 Agent 都返回 `steer_unsupported`（backlog LAN-024） |

两套队列互不相通：桌面排的手机看不到，反之亦然。两个 SDK crate 在运行中收到文本都直接回 `SdkError::Busy`。

### 两个 Agent 的引导能力

| | Codex app-server 0.164.0 | Claude Code 2.1.310（stream-json） |
|---|---|---|
| 引导 | `turn/steer {threadId, input: UserInput[], expectedTurnId, clientUserMessageId?}` → `{turnId}`；`expectedTurnId` 与当前活动轮不符即失败 | 运行中直接写入 `{"type":"user",...}`。消息带可选 `priority: "now" \| "next" \| "later"`，缺省 `next` |
| 生效时机 | 并入当前活动轮 | `next`：进 CLI 命令队列，在下一次工具结果之后并入当前轮（`command_lifecycle` 原因 `absorbed_mid_turn`）；本轮已不再调用工具时，本轮结束后作为下一轮执行，`result.queued_turn_count > 0` 表示还有后续轮。`later`：等本轮结束。`now`：先中断当前轮再执行 |
| 不可引导 | 当前轮是 review / compact：错误 `activeTurnNotSteerable {turnKind}` | 未见 |
| 相关事件 | — | `system/command_lifecycle`（queued / 已处理 / cancelled）、`result.queued_turn_count`、`result.user_message_uuids`、`system/turn_preempted`；`interrupt` 控制请求有 `cancel_queued` |

引导在两边都不是「立刻打断模型」，而是「在下一个检查点并入当前轮」；Claude 要等到工具调用之间。

另：`docs/archive/verification/session-link-3-results.md` 记录过 Codex 轮中再发 `turn/start` 会并入当前轮。本设计不用这条副作用，引导一律用 `turn/steer`。

## 目标

1. 运行中输入框按 Enter（或点发送）把消息排进队列，不打断当前轮；队列显示在输入框上方，样式照 Codex 桌面版。
2. 队列里每条消息都能：**引导**（立即并入当前轮）、**删除**、**编辑**。
3. 桌面输入框可用快捷键跳过队列直接引导。
4. 一个会话一条队列，桌面和手机看到同一条、同一顺序；任一端排的、改的、删的、引导的，另一端都能看到。
5. 停止当前轮后队列暂停，需用户「继续」。
6. Claude 与 Codex 行为一致；某一轮不能引导时明确说明原因，消息不丢。

## 非目标

- 队列持久化：只在内存里，Host 重启即丢（手机端已有「Host 重启提示旧队列未知」）。
- 拖动排序、合并多条为一条。
- 运行中用 Claude 的 `priority: "now"`（先打断再发）：停止 + 发送已能做到。
- 终端里的 Claude 会话、Codex 独立 writer 会话等只读会话：不排队、不引导（同审批模式）。
- 把队列交给 CLI 自己管（Claude `later`、Codex 轮中 `turn/start`）：队列由 meerkat 管，Agent 只在真正发出时才收到消息。

## 反目标

- 消息丢失：排队、引导失败、编辑、停止、worker 释放的任何组合下，用户写的字和图片都不能悄悄消失。
- 界面说「已引导」而 Agent 实际没收到，或同一条消息被 Agent 收到两次。
- 桌面和手机显示的队列内容或顺序不一致。
- 用户按了停止，Agent 却因为之前引导或排队的消息又自己跑起来。
- 为了刷新队列状态而轮询或保持 UI 唤醒。

## 行为

### 桌面输入框

- **运行中**：
  - 右下角是停止按钮。草稿非空时，停止按钮左侧另有发送按钮，点它等同 Enter，进队列（沿用现在 Codex 的 `Control::Queue` 形态，Claude 也一样）。
  - Enter 进队列。
  - Cmd+Enter 直接引导：草稿不进队列，直接出现在当前轮里并交给 Agent。macOS 上 Ctrl+Enter 也算引导，照顾 CLI 习惯（我的选择）。Windows 上用 Ctrl+Enter。
  - 发送按钮旁的快捷键提示改为「Enter 排队 · Ctrl+Enter 引导」，各平台一致（我的选择，放不下时照旧省略）。加载的字体都没有 ⌘ 字形，写 ⌘ 会显示成空白。
- **未运行**：与现在相同，Enter / Cmd+Enter 发送。队列暂停时直接发送新消息，队列仍保持暂停（我的选择）。
- 队列已满（每会话 8 条，与手机端现有上限一致）时 Enter 不清空草稿，在输入框上方提示队列已满（我的选择）。

### 队列（输入框上方）

照截图：

- 队列像从输入框卡片上沿伸出来的一层，比卡片略窄，顶部圆角，行间细分隔线；最早排进来的在最上面。
- 每行：左侧排队小图标；单行消息正文，过长截断，带图片时后缀「· N 张图片」；右侧依次「↪ 引导」文字按钮、垃圾桶（删除）、「···」菜单（内含「编辑」）。
- 暂停时队列顶部多一行：左侧暂停图标与「由于你中断了当前响应，队列已暂停」，右侧「▶ 继续」。英文界面文案由实现者定。
- 替代现在的 `after_turn` notice（「当前这一轮结束后发送」+ 取消）。
- 队列为空时整层不显示。

### 队列的推进

- 当前轮结束且队列未暂停时，队首一条作为下一轮发出，一轮一条，不合并。现有的「有待审批时不发」「worker 正在关闭 / 连接时等待」等条件保留。
- 停止（桌面停止按钮、手机 `interrupt`）时队列里有消息，该会话队列暂停；队列为空则不暂停（我的选择）。「继续」解除暂停，此时若没有轮在跑，立刻发出队首。队列被删空、引导空或编辑空时，暂停随之解除。
- Codex 共享 daemon 上「直接发送时发现别人的轮在跑」的消息（现为 `Update::Deferred` → `after_turn`）放进队首，但它是一次发送而非排队，不受暂停约束，该轮结束即发（我的选择）。
- 各种结束方式（我的选择，原则是消息不丢、不连续送进注定失败的轮次）：
  - Agent 正常给出结果，或以错误结果结束一轮（如模型报错）：照常推进，不暂停（与现在一致）。
  - worker 没了：进程退出、daemon 断开、加入失败、目录不存在、Agent 不可用等。队列暂停，暂停行写明原因（代替「由于你中断了当前响应」），「继续」时按现有路径重新起 worker 再发。现在桌面 `after_turn` 遇到进程退出会退回草稿，这个行为由此取代。
  - 队首在送达 Agent 之前就被拒（现在 `remote_send` 返回 Err 时条目被标为 failed，正文只留在回执里）：条目留在队首并标出原因，队列暂停。

### 引导

- 运行中点某行「引导」：该行离开队列，作为用户消息立即出现在当前轮的对话里（与普通用户消息同样的样子，位置在当时已有输出之后），并交给 Agent 引导。
- 未运行（例如暂停后）点「引导」：该行离开队列，作为新的一轮立即发出。
- 引导失败（Codex 当前轮是 review / compact、`expectedTurnId` 不符因为这轮刚好结束、Agent 拒绝等）：消息从对话里撤回，回到队列原位置，该行显示失败原因（Agent 原话）。如果这轮已经结束且队列未暂停，它会按正常推进作为下一轮发出。
- 输入框 Cmd+Enter 直接引导的消息从没进过队列（我的选择）：
  - 失败是因为这轮刚好结束：直接作为新的一轮发出，排在队列之前，因为用户要的就是「现在」。
  - 其他拒绝：退回草稿，并在输入框上方显示原因。
- Claude 引导的消息若本轮没有再调用工具，CLI 会在本轮结束后自动拿它开新一轮。meerkat 不得把这当作本轮结束、会话空闲，也不得再从队列发下一条去跟它抢；它是被引导的那条消息的轮次。
- 引导后用户按停止：被引导但 Agent 还没并入的消息，不能在停止后自己跑起来（反目标）。能确认它没被并入时（Claude 的 `command_lifecycle` cancelled），把它放回暂停队列的队首并从对话里撤回；已并入的保持原样。

### 编辑

- 「···」→「编辑」：该行离开队列，内容（文字和图片）放进输入框，排在已有草稿之前（同现在取消 `after_turn` 的放回方式），并记住它原来在队列里的位置。
- 编辑后按 Enter：运行中则回到原位置（期间前面的条目已发出的，相应前移；超出队尾就放队尾）；未运行则直接发送。Cmd+Enter 运行中直接引导。
- 编辑中的消息不在队列里，所以不会在编辑期间被发出。

### 删除

- 垃圾桶直接删除，不确认（我的选择；与 Codex 截图一致，没有确认框）。

## 手机端

### Host 协议（control v1）

开发阶段，Host 与 iOS 同步改，不保留旧字段、不加版本门槛。

- 队列合一：快照的 `queue` 列出该会话的全部待发条目（桌面排的也在内），顺序即发出顺序；每条有稳定 `id`。现有 `remote_inputs` 的回执（accepted / sent / completed / failed / cancelled）、mutation 幂等与 `queue_full`、`queue_item_not_pending` 语义保留。
- `steer`：不再带 `text`，改为 `queue_id`，引导队列中的那一条；行为同上文「引导」（运行中并入当前轮，未运行即作为新一轮发出）。引导失败回到队列并带原因；`steer_unsupported` 原因码删除。capability `steer` 在可写会话上为 true。
- 新增 `edit_queued {queue_id, text}`：原地替换待发条目的正文，位置和图片不变；条目已发出或已不在队列返回 `queue_item_not_pending`。图片带图时正文可为空，规则同 `enqueue`。
- 手机编辑需要条目全文，而快照里的 `text` 被截到 256 bytes。由实现者提供取全文的方式，例如按 `queue_id` 查询，或快照里附带未截断标记再按需取。
- `cancel_queued` 不变，即「删除」。
- `resume_queue`、`interrupt` 暂停队列的语义不变。
- 更新 `src/protocol/schema/`、`src/protocol/README.md`、`docs/architecture/ios-session-control.md`（删去「两个 Agent 都 steer_unsupported」）、`docs/lan-backlog.md` 的 LAN-024。

### iOS（`ConversationInputBar.queuedMessages`）

- 每行加「引导」，「取消排队」改为「删除」，并加「编辑」。
- 手机的编辑是**原地改文字**（我的选择）：手机草稿图片是本机数据，而队列条目的图片在 Host 上（桌面排的图片根本不在附件存储里），要在手机输入框里逐张显示、删除，就得新增取图接口和跨设备 owner 转移。
  - 编辑时输入框载入该条全文，标明「正在编辑排队消息 · N 张图片」，图片不可改。
  - 发送调用 `edit_queued`，条目留在原位。
  - 若条目在编辑期间已发出，提示「已发出，未修改」，文字留在输入框，用户可以另发。
  - 桌面的编辑仍是取回输入框，图片可改，见上文。
- 暂停文案与「继续」与桌面一致（替换现在的「恢复队列」）。
- 排版遵循 iOS 现有设计语言，不硬照搬桌面。
- 运行中输入框发送仍是「排入下一轮」，与现状一致；手机不加跳过队列直接引导的入口（用户要的是队列行上的引导）。

## Agent 接入

- **Codex**：`codex-app-server` crate 加引导命令，发 `turn/steer`，`expectedTurnId` 取当前活动轮（包括共享 daemon 上别的客户端起的、正在被跟随的轮）。输入同 `turn/start`（文字 + 图片）。`activeTurnNotSteerable` 等错误原话带回。现在 daemon 上「发送时发现别人在跑」走的 `Update::Deferred` → `after_turn`，改为放进统一队列的队首。
- **Claude**：`claude-code-sdk` crate 允许运行中写入 user 消息（不带 `priority`，即 `next`），而不是回 `Busy`。实测结果见 [排队与引导实测](../../verification/2026-10-27-queue-steer-spike.md)：
  - 每次写入都带自生成的 `uuid`，按 `command_lifecycle` 与 `result.user_message_uuids` 跟踪它是否已了结。`result` 时仍有未了结的写入，就说明 CLI 紧接着会自己开下一轮，会话保持运行中。`queued_turn_count` 不可靠，不用。
  - 停止一律发 `interrupt` 带 `cancel_queued: true`，否则已引导、未并入的消息会在停止后自己跑起来。被取消、且从未 `started` 的引导消息，按上文放回暂停队列的队首。
- **Claude 自己起的轮次算运行中**（用户确认）：后台子任务或后台 shell 完成后，CLI 会以 `task-notification` 自己唤醒再跑一轮。现在 `busy` 只在 meerkat 发出消息（`prompt()`）和 Codex 跟随轮（`follow()`）时置位，所以这类轮次显示为空闲。改为与 Codex 跟随轮一致：
  - SDK / adapter 识别这类轮次的开始和结束，期间会话 `busy`；
  - 桌面显示停止按钮，Enter 进队列，队列等它结束；
  - 手机快照的 `running` 和提醒也随之变化。

  这样排队或直接发送的消息就不会在这类轮次中途被 CLI 并入，造成没人要的引导；`queued_turn_count` 也不会把通知触发的后续轮误当成被引导消息的轮次。这类轮次能否停止、怎么停止，与普通轮相同，需要实测确认。
- **历史**：重新读取已保存会话时，被引导的消息要以用户消息出现在它所在的那一轮。Codex 线程里它是同一轮内的 `userMessage`；Claude 的会话文件里预计是 `queued_command` attachment（origin human），history 读取需把它显示为用户消息，同时保持子任务完成通知（`agent_history::subagents` 现在识别的 `queued_command`）的现有处理。

## 先做的实测（动手前）

2026-10-27 已完成 1、2、3、5 与 Codex 的前两项，结果见 [排队与引导实测](../../verification/2026-10-27-queue-steer-spike.md)，与上表一致，另有两处修正已写入「Agent 接入」。图片引导、review 与 daemon 跟随轮已在实现后补测（同一文档「实现后补测」）；compact 轮中引导仍未测。

Claude 的语义来自静态阅读 binary，必须先用隔离配置实测 2.1.310，结果记到 `docs/archive/verification/`：

1. 运行中写入一条 user 消息：stdout 上出现哪些帧（`command_lifecycle` 各状态、是否回显）；并入后模型是否看到；会话文件里怎么记。
2. 本轮不再调用工具时：本轮 `result` 的 `queued_turn_count`、随后自动开始的那一轮的帧序列。
3. 引导后、并入前发 `interrupt`（带与不带 `cancel_queued`）：那条消息的去向。
4. 带图片的引导。
5. CLI 自己起的轮次（例如让 Claude 起一个后台 shell 或子任务后结束本轮，等它完成）：开始和结束在 stdout 上的帧，用来识别；这类轮次中途 `interrupt` 的效果。

Codex 实测：`turn/steer` 正常并入（含图片）、`expectedTurnId` 不符、review / compact 中引导的错误形态，以及在共享 daemon 跟随轮上的引导。

实测若与上表不符（例如 Claude 运行中写入并不并入当前轮），停下回到设计，不要用别的语义冒充引导。

## 约束

- 新状态经 State / Action 接入，不耦合 egui 控件；队列状态的变化只在事件到来时重绘，不轮询。
- 测试位置遵守 CLAUDE.md：`state`、`chat_ui`、`agent_chat` 属 bin，测试写在模块内 `#[cfg(test)]`。
- 检查：`cargo fmt --check`、`cargo test`、`cargo clippy --all-targets -- -D warnings`；iOS 按其仓库约定。
- 不跑真实 Agent 时不得污染用户会话历史（实测用隔离配置，见 live_test 约定）。

## 交给实现者

- 统一队列的数据结构放在哪（`Conversation` 上还是 State 上）、条目 id 怎么生成、桌面条目与手机回执如何关联。
- 编辑时记住原位置的具体做法。
- 图标绘制（现有 `Icon` 没有排队、引导、垃圾桶、更多、暂停、播放图标，需新增）、英文文案、行高与配色。
- 引导失败原因的展示形式（行内小字或 tooltip）。
- capability 与 reason 码的细节，在满足上文语义的前提下自定。
