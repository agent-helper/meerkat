# 会话列表按需更新与侧栏静默刷新设计

日期：2026-10-24。状态：已实现（2026-10-24，计划 `docs/superpowers/plans/2026-10-24-session-list-on-demand.md`）。

## 1. 背景

### 1.1 现象

有会话在运行时挂着主界面，侧栏「项目」下方会反复出现一行「正在加载历史…」，把整个列表往下推，
加载完又弹回；同一时间外部会话行和项目标题点了没反应。

### 1.2 原因链

`6cea0c4 Implement mobile WebSocket update subscriptions`（2026-10-23）为手机订阅加了
`HistoryWatch`（`src/remote/updates/history.rs`），之后：

1. FSEvents 递归监听 `~/.claude`、`~/.codex`、`~/.claude.json`。任意 `.jsonl` 的
   Create / Modify / Remove 都算变化（`relevant()`，不比较内容）；只有 Codex
   `state_*.sqlite(-wal)` 做了内容 hash 去重。Agent 每写一条消息 / 工具调用都会 append
   session jsonl，所以会话运行期间几乎持续触发。
2. 75ms 合并后：`catalog.invalidate_history()` 发 `Change::All`（手机所有订阅全部标脏，
   不论变的是哪个会话），同时发 `Action::RemoteHistoryChanged`。
3. State 置 `remote_history_dirty`；下一次 `apply` 若不在加载就调
   `agent_history.refresh_background()`（`src/state.rs:1425`），重列两个 Agent 的全部历史。
   加载期间又来的变化保留 dirty，加载一结束立刻再来一轮——运行期间基本连续不断。
4. `refresh_background()` 复用了首次加载 / 手动刷新的 `loading` 语义：
   - 侧栏在 ScrollArea 顶部插入「正在加载历史…」+ 6pt（`src/chat_ui/sidebar.rs:434`）→ 跳动；
   - 非自有会话行、项目标题、Show more、↻ 在 loading 期间禁用（`sidebar.rs:433`、`:508`）；
   - 先清空 `list_error`，有错误时错误行闪烁；
   - 手机目录也发布同一个 `loading`（`State::publish_remote_catalog`），每轮刷新目录至少
     true / false 翻转两次，手机至少多收两次目录通知。
5. 不看有没有人在看：手机没连、桌面主窗口关着也照样跑。

### 1.3 重列开销

每轮重列：Claude 对最多 1000 个 `projects/*/*.jsonl` 各读头尾 sample；Codex 启动一次
`codex app-server` 进程走 `thread/list` + `project/list`（init 超时 15s）。本机现状：Claude 顶层会话
260 个、子 Agent 文件 516 个（也在递归监听范围内）、Codex rollout 199 个。

### 1.4 目录投影的重建

`src/app.rs:1146` 在 `remote_catalog_revision` 变化后无条件调用 `State::publish_remote_catalog`。
该 revision 在几乎所有会话相关 Action 后递增，包括流式输出的每个 delta（`item/agentMessage/delta`
→ `Action::AgentEvent`）。每次重建会把所有自有会话的完整 transcript 克隆进 `Source::Owned`
（`src/state.rs` `publish_remote_catalog` 中 `RowKind::Owned` 分支），再由 `Catalog::commit` 与上一份整体比较。
没开远程、没有手机连接时也照做。具体开销未测，会话越长、输出越快越明显。

## 2. 意图

会话数据只有一份，在 `State` 里：侧栏读 `session_rows`，手机目录也由同一个 `session_rows` 发布；
精灵将来要的状态也直接读 `State`。各消费方不同的只是"怎么得知数据变了"：

| 消费方 | 读数据 | 得知变化 |
|---|---|---|
| 桌面主窗口 | 重绘时直接读 `State` | egui immediate mode：每个 Action 后已 `request_repaint_of`，重绘即重读 |
| 桌面精灵 | 同上 | 同上 |
| 手机 | 读发布出去的 `Catalog` 快照 / 按需读会话文件 | `Hub` → 每连接 dirty → 75ms 合并 → `updates {id}`（订阅表已有） |

因此不引入统一的订阅框架。用户要的"判定订阅"落到底层只有一个事实：**会话列表有没有人在看**。
没人看时不做重列，有人看时只做受影响的工作，后台更新对桌面 UI 静默。

将来若决定桌面只保留伴侣功能、砍掉桌面会话展示：删除 `chat_ui` 后，"有人在看"判断里"主窗口打开"这一项
自然消失，底层继续服务手机；精灵作为伴侣继续读常驻输入带来的状态。

托盘按 `AGENTS.md` 保持静态图标，不是消费方。

## 3. 目标 / 非目标 / 反目标

目标：

1. 侧栏后台更新静默：不插行、不改变布局、不禁用点击、不闪错误。
2. 按需重列：没人看列表时不重列历史，只记录哪个 Agent 脏了；有人看时按 Agent、节流地重列。
3. 通知精度：某会话的文件变化只通知订阅了这个会话的手机订阅；目录订阅只在已发布目录实际变化时收到通知。
4. 目录投影按需发布：没有手机连接时，不在每个 Agent 事件后重建目录。
5. 可裁剪：主窗口从不打开时，手机全部行为与测试不变；主窗口关闭且无手机时，不产生任何历史重列（启动那一次除外）。

非目标：

- 不改 WebSocket wire 协议：仍为 `updates_version: 1`，通知仍只是失效信号，不推数据。
- 不引入统一订阅框架，桌面不作为正式订阅者注册范围。
- 不把会话业务从 `State` 拆成独立模块 / crate（见 §7 剥离清单）。
- 精灵的状态展示（等待审批等的动画 / 样式）本次不做，另行设计。
- 不改 `transcript_watch`（桌面只读查看会话的单文件监听）。
- bridge runtime 变化（`src/remote/server/connection.rs:136`）仍发 `Change::All`。
- 不做 Windows 验证（项目目前只在 macOS 验证）。

反目标（技术上能跑也算失败）：

- 引入任何定时轮询，或为"有人在看"保持 UI 唤醒。
- 手机漏掉最后一次变化（违反 `docs/architecture/mobile-websocket-updates.md` 时序第 5 条）。
- 手机在线却读到连接建立前的旧目录且之后收不到通知。
- 与现在相比，手机多出 `not_found` 等拒绝（例如历史会话因为列表没加载而不在目录里）。
- 加载提示换了位置但仍改变列表布局；或者首次加载时空列表没有任何提示。

## 4. "有人在看列表"

`列表有人看 = 主窗口打开 || 手机在线`

- 主窗口打开：`chat_open`。最小化、被遮挡、切到 Settings 页、切到通知页都不影响（用户决定）。
  最小化时 eframe 仍会在收到重绘请求时跑 UI（限到每 100ms 一次、不上屏），数据照常在内存里更新。
- 手机在线：存在已认证的手机连接（LAN 与 relay 都算；用户决定"App 在就是订阅列表"，不再细分到是否持有
  catalog 订阅）。连接数由 `Catalog`（跨线程共享）维护：认证成功后计入，连接结束时移除（Drop 保证，
  覆盖断线、revoke、remote disable、主机切换）。
- 对端离线沿用现有机制，不新增：每 30s ping，90s 内无任何入站（含 pong）断开（`src/remote/server.rs:88`）；
  单次发送超过 1s 断开（`connection.rs:26`）。iOS 退到后台被挂起时，最坏在 90s 内仍算在线，开销有界，接受。
- iOS 侧调整（桌面不依赖；已在 `meerkat-ios` 实现）：连接（`ConnectionController`）建立期间持有一个 catalog
  订阅，不随页面切换（包括设置页）取消；退到后台时连接断开、订阅随之结束（inactive 时连接不断，订阅保持），
  回前台重连后重新订阅并重新拉全量快照。
- 手机在线数从 0 变 1 时，State 可能没有任何事件要处理（桌面窗口全关）：必须唤醒 State
  （发 Action 并 `request_repaint_of(ROOT)`）。

## 5. 行为

### 5.1 列表数据的生命周期

每个 Agent 的列表数据：未加载 / 最新 / 脏。

- 启动：无条件全量加载一次两个 Agent（保留现有行为，保证历史会话从一开始就在目录里）。启动加载期间
  手机订阅历史会话得到 `not_found` 的窗口与现在相同，接受。
- 列表没人看：输入照常到达，只把受影响的 Agent 标脏；不读会话文件、不启动 app-server。
- 变为有人看（打开主窗口、手机 0→1）：只对脏的 Agent 后台重列（静默）；最新的不动。
- 有人看期间：按 §5.2 处理输入，按 §5.3 节流。
- 变为没人看：进行中的重列允许完成并接受结果；之后的变化只标脏。
- 后台重列失败：保留该 Agent 上次的行，显示错误（现在 `Browser::accept` 在结果回来时先删掉该 Agent 的行，
  失败时行会消失，需改）。首次加载失败无旧行可保留。

### 5.2 输入分类

| 输入 | 列表 | 手机会话通知 |
|---|---|---|
| Claude `projects/<dir>/<id>.jsonl` 创建 / 修改 / 删除 | Claude 标脏（有人看则按节流重列） | 该会话 |
| Claude `projects/<dir>/<id>/**` 下更深的文件（子 Agent） | 无关 | 不通知；实现者确认会话读取不包含它们，若包含则通知父会话 |
| Codex `sessions/**/rollout-*.jsonl`，已知线程追加 | 不变（Codex 的排序和时间来自 app-server 的 recency，不是文件时间） | 该线程 |
| Codex 新 rollout 文件 / `archived_sessions/**` 变化 | Codex 标脏 | 若能解析出身份则该线程 |
| Codex `state_*.sqlite(-wal)` 内容变化（已有 hash 去重） | Codex 标脏 | 不单独通知（重列后经目录比较得出） |
| Codex `session_index.jsonl` | 不标脏；标题已由 title watcher → `CodexTitlesChanged` 处理 | 经目录比较得出 |
| `.codex-global-state.json` | Codex 标脏（项目归属） | 经目录比较得出 |
| `~/.claude.json` | 不标脏；只需重新发布目录（`registered_projects()` 每次发布时读取） | 经目录比较得出 |
| `~/.claude/history.jsonl`、`~/.codex/history.jsonl`（输入历史） | 无关 | 无关 |
| `need_rescan`、无法归类 | 两个 Agent 都标脏 | `Change::All`（保持现有保守语义） |

连接侧 `Hub` lag 仍由连接自行把全部订阅标脏，不影响 State。

会话身份解析：路径 → (provider, native id)。可用来源：已列出会话的 `Origin::File`、`live.codex` 的
rollout、daemon 线程的 path、文件名（Claude 文件名 stem；Codex rollout 文件名的 uuid 后缀）。
比较前统一规范化路径（FSEvents 报物理路径，watcher 已 `canonical_root`）。解析不到按"无法归类"处理。

手机会话通知不依赖"列表有人看"：手机订阅的会话文件变化总是通知。

watcher 不再对每次变化调 `invalidate_history()`；列表层面的手机通知全部经 State 重列后
`Catalog::commit` 比较得出（已有：只在实际变化时发目录及对应会话范围）。

### 5.3 重列节流

- 每个 Agent 同时最多一个重列在进行；进行中又变脏 → 结束后再来一次（保留现有语义）。
- 同一 Agent 相邻两次后台重列的开始时间至少间隔 2s（我的决定）。间隔内的变化合并为间隔结束后的一次；
  最后一次变化一定会被处理，不依赖后续新事件。
- 实现约束：等待只能是"有待处理工作时的一次性截止唤醒"，不能是周期轮询；不能在 UI 线程读文件。
  实现位置由实现者决定。
- 启动加载和手动刷新（↻）不受节流。

### 5.4 侧栏 UI

- 拆开两种含义：内部的"有重列在进行"，和展示用的"首次加载未完成"。
- 「正在加载历史…」只在首次加载未完成且列表没有任何行时显示（与现在首次加载一致）。
- 后台重列：不显示任何提示；行、项目标题、Show more、筛选、右键菜单全部可用。
- ↻：点击 = 两个 Agent 立即重列（不受节流）。只有手动刷新进行中 ↻ 图标原位旋转（尺寸不变，不占额外布局），
  期间不能再次点击；旋转只在进行中时按现有 `SPIN` 请求重绘。点击 ↻ 不再清空当前选中
  （现在会清空，我的决定；`src/state.rs:3160` 附近的测试需相应修改）。
- 错误：某 Agent 的 listing 错误保留到该 Agent 下一次结果回来再更新；后台重列开始时不再清空。
- 打开主窗口（`OpenChat`）：不再调用 `refresh()`；按 §5.1 只对脏的 Agent 后台重列。保留现有的
  "打开时清空只读历史预览选中"行为（我的决定，避免顺带改选中语义）。
- 手机目录的 `loading` 字段改为同一"首次加载未完成"语义；后台重列不再让它翻转。

### 5.5 目录投影按需发布

- 手机在线数为 0 时，`State::publish_remote_catalog`（含 `publish_controls`）不执行；revision 变化照常记录，
  上线后的第一次发布覆盖期间全部变化。
- 0→1 时按 §4 唤醒 State，在该轮发布。
- 新鲜度约束：连接认证后读到的目录与 control 快照不得早于该连接上线后的第一次发布。建议实现：
  `Catalog` 在无人在线期间标记为过期，读取（catalog / control 请求）在过期时等待下一次发布，等待有上限，
  超时按现有 `loading` / 错误语义返回。具体机制与上限由实现者决定。
- "注册先于 ACK"等时序不变；订阅 ACK 后客户端读到的必须是新鲜快照（受上一条约束保证）。

### 5.6 精灵（约束，不做实现）

精灵将来要显示进行中会话的状态（运行中、等待审批、等待回答、刚完成待查看、失败停止；用户决定）。
这些状态只能来自常驻输入：hooks、自有会话进程事件、Codex daemon、`LiveWatcher`、`attention`
（`src/host/attention.rs`）；不得依赖历史列表加载，也不得因此让"列表有人看"成立。现状已满足，本次只需不破坏。

## 6. 约束

- 遵守 `AGENTS.md`：业务状态经 State/Action；桌面隐藏或动画停止后不轮询保持唤醒；托盘在主线程。
- 保持 `docs/architecture/mobile-websocket-updates.md` 的全部时序要求：注册先于 ACK、最后一次变化必达、
  读取快照不产生通知、lag 保守刷新、慢消费者有界。
- 不在 UI 线程读会话文件。
- 其他读取历史列表的业务逻辑（如 `continued_session`）在没人看时可能读到脏数据（不会是未加载，因为启动会加载）。
  实现者需逐个确认没有依赖"列表始终最新"的逻辑；若有，改为触发对应 Agent 重列或在文档中记录为已知限制。

## 7. 边界与命名

- `Action::RemoteHistoryChanged` 改为中性命名，携带分类结果（受影响的 Agent、会话身份、是否只需重新发布），
  不再是无参数 ping；`remote_history_dirty` 改为按 Agent 的脏状态，放在历史数据层。
- "主窗口打开"由 `State` 现有的 `chat_open` 提供；"手机在线"由 `Catalog` 的连接计数提供；判断写在一处。
- 剥离清单（记录，本次不搬）：`agent_history::Browser` 的 `selected` / `transcript` / `reading` / `stale` /
  `read_error` 是桌面只读预览状态（`state.rs` 约 25 处、`diagnostics.rs` 9 处引用）。将来砍桌面展示时随
  `chat_ui` 一起删除或迁出。本次需保证手机路径不读这些字段。

## 8. 验收

自动测试（`tests/` 只能测 `src/lib.rs` 导出的模块；bin 内模块写模块内 `#[cfg(test)]`）：

1. 后台重列期间侧栏没有「Loading history…」，行与项目标题可点击（替换
   `rows_and_headers_ignore_clicks_while_the_list_is_loading`）；首次加载且无行时显示提示。
2. 手动刷新进行中 ↻ 旋转，列表第一行的 y 坐标与非加载时相同；后台重列时 ↻ 不旋转。
3. 主窗口关闭、无手机：启动加载之后，历史变化不产生 `Job::List`；打开主窗口后只对脏的 Agent 各重列一次。
4. 主窗口最小化、切到 Settings 页不改变"有人看"。
5. Codex rollout 追加 → 无 Codex 重列；sqlite 内容变化 → 只重列 Codex；Claude 会话文件变化 → 只重列 Claude。
6. 持续变化时每个 Agent 每 2s 至多一次后台重列，且最后一次变化被处理。
7. 手机：会话 A 的文件变化只标脏 A 的订阅，不标脏 B 的订阅和目录订阅；目录订阅只在 commit 实际变化时标脏。
8. 手机 0→1（桌面窗口全关）：State 被唤醒，目录发布，脏的 Agent 重列，完成后目录订阅收到通知；连接断开后在线数归零。
9. 无手机连接时 Agent 事件不触发目录发布；上线后首次读取得到最新目录。
10. 后台重列期间 listing 错误不消失；后台重列失败保留旧行；目录 `loading` 不翻转。
11. 裁剪检验：主窗口从不打开时，现有手机 updates 测试（`tests/remote_pairing.rs`、`src/state_control_tests.rs` 等）全部通过。
12. 主窗口关闭、无手机：hook 带来的审批照常进入 `attention`，不产生 `Job::List`。
13. `cargo fmt --check`、`cargo test`、`cargo clippy --all-targets -- -D warnings`。

原生验证（仅在用户要求时运行 `/verify-native`）：会话运行中挂着主界面，侧栏不跳动、外部会话行可点击。

## 9. 留给实现者

- 名称、模块位置、Action 形状。
- 会话身份解析在哪个线程做（约束见 §5.2、§5.3）。
- 节流与目录新鲜度等待的实现位置与上限。
- 实现前后各测一次 §1.4 的目录重建开销（release），记录在提交说明里。

## 10. 我的决定（请复核）

- 节流间隔 2s。
- 点击 ↻ 不再清空当前选中；打开主窗口仍清空只读历史预览选中。
- `Browser` 的桌面预览状态本次不搬，只记录。
- `~/.claude.json` 变化只重新发布目录、不重列。
- 目录新鲜度用"过期标记 + 读取等待下一次发布（有上限）"实现。

## 11. 后续（不在本次）

- Claude 已列出会话的单文件增量更新（`inspect_session_file`），替代整个 Claude 重列：先看节流后的实际开销再定。
- 精灵状态展示的设计。
- `transcript_watch` 是否并入 `HistoryWatch`。
- bridge runtime 变化的精确路由。
