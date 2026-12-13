# Session Link 3 共享 daemon 真实环境验证记录

日期：2026-10-19。平台：macOS 27.0.1（arm64）。分支 `main`（计划 3 的 Task 1–6 之上）。

## 版本

- Codex CLI：`codex-cli 0.163.0`（PATH 上的 `~/.local/bin/codex`，已登录）。TUI 显示的模型为用户配置的默认模型（GPT-6.1-Sol medium）。
- 共享 daemon：运行前已在运行，由用户的 Codex 启动。`codex app-server daemon version`（只读）：

  ```
  {"status":"running","backend":"pid","managedCodexPath":"/Users/developer/.codex/packages/app-server-daemon/current/bin/codex","managedCodexVersion":"0.163.0","socketPath":"/Users/developer/.codex/app-server-control/app-server-control.sock","cliVersion":"0.163.0","appServerVersion":"0.163.0"}
  ```

  进程 `~/.codex/packages/app-server-daemon/releases/0.163.0-aarch64-apple-darwin/bin/codex app-server --listen unix:// --analytics-default-enabled --managed-daemon`；
  控制 socket `~/.codex/app-server-control/app-server-control.sock` 是指向 `/private/tmp/codex-daemon-501/<hash>` 的符号链接。

## 依据（计划开头，2026-10-18 对本机运行中的 daemon 实测，`appServerVersion 0.163.0`）

- 只 `initialize` 而不订阅任何 thread 的连接，也收到所有 thread 的 `thread/started` 与 `thread/status/changed`（`active` → `active, ["waitingOnApproval"]` → `active` → `idle`）。
- `ThreadStatus` 为 `{type:"notLoaded"} | {type:"idle"} | {type:"systemError"} | {type:"active", activeFlags:("waitingOnApproval"|"waitingOnUserInput")[]}`；
  `Thread` 含 `id`、`cwd`、`path`、`preview`、`ephemeral`、`parentThreadId`、`status`、`turns`；`thread/resume` 的结果带 `thread.turns`。
- `thread/unsubscribe` 返回 `{status:"unsubscribed"}`；最后一个客户端退订并断开后，thread 仍加载在 daemon 上并持有写锁（观察 4 分钟以上；Codex 文档称空闲 30 分钟结束会话）。
- 没有过轮次的 thread 有 `path` 但还没有 rollout 文件，其他客户端 `thread/resume` 报 `no rollout found`。
- `availableDecisions` 里可能出现对象项（`{"acceptWithExecpolicyAmendment": …}`）；回答 `cancel` 后该轮立即 `turn/completed`。

本次运行与以上各条一致（退订后仍加载、`cancel` 后该轮以 `interrupted` 结束、对象项 `acceptWithExecpolicyAmendment` 再次出现）。

## 方法

- **不碰 daemon 本身**：测试与脚本从不启动、停止、重启或更新 daemon。live 测试先调用 `live_test::require_daemon()`：控制 socket 上连不上已运行的 daemon
  时测试失败，信息为 “this test needs a running Codex daemon (需要已运行的 daemon), which it never starts …”；脚本在 socket 不存在时同样失败退出。
- **不留痕**：每个 thread 都建在临时项目目录里（`live_test::Project`，`tempfile` 的 `.tmpXXXXXX`）。`Project` 结束时先经 daemon
  （WebSocket over 控制 socket，`thread/list` 按 cwd、含归档 → `thread/delete`）删除该目录的 thread，daemon 删除时一并卸载它们；
  再用私有 `codex app-server` 删除剩余的并复查，输出一行 `live test: deleted Codex threads in <cwd>: on the daemon [...], privately [...]; saved after: [...]`。
  daemon 在最后一个客户端离开后仍加载 thread 并持有写锁，所以先走 daemon，而不是在它下面用私有 app-server 删除文件。
- 提示词极短（`Reply with the single word: ok` / `pong`）；live 测试与终端加入脚本都不触发工具或审批。
  回答下文开放问题的探测脚本（未入库，Python + `websockets` 直连控制 socket）另跑了两次需要审批的 `mkdir` 轮次，都以 `cancel` 回答，命令没有执行。
- meerkat 的 Codex 插件 hook 已安装并信任，测试轮次在 daemon 上会触发它们；meerkat 当时没有运行，转发脚本直接退出。

代码：

- `src/session_list.rs` `mod live`：`live_daemon_thread_is_listed_as_shared_with_status`。
- `src/agent_chat.rs` `mod live`：`live_owned_codex_runs_on_the_daemon`（仅 Unix）。设置 `MEERKAT_LIVE_JOIN_DONE` 时，打印 `THREAD` / `CWD` 后继续留在 thread 上，
  等终端发起的一轮并打印 `FOLLOWED …`，再等该文件出现（终端已关闭）后结束。
- `src/live_test.rs`：`require_daemon`、`daemon::Daemon`（测试用的 daemon 客户端：`initialize`、任意请求、`thread/loaded/list`）、`Project` 的先经 daemon 删除。
- `scripts/join_meerkat_thread.py`（原在 `scripts/codex-attach-spike/`，2026-11-03 移出）：验收 6a。运行上面的 live 测试，在 PTY 里于该目录启动 `codex resume <id>`（不带 `-c`、`--enable`、`--disable`、`--search`），
  处理可能的首次运行界面，输入一轮，检查 TUI 没有退回嵌入模式、meerkat 侧收到该轮，然后 `/quit` 关闭 TUI。TUI 会把输入写进 `~/.codex/history.jsonl`，
  接受信任提示会在 `config.toml` 写入该目录的表；脚本结束时只删除属于测试 thread / 测试目录的这些内容，且仅当删除后与运行前逐字节一致时才写回。
- `scripts/session-link-check.py --daemon`：依次运行两项 live 测试与上面的脚本，逐项 PASS / FAIL；不带 `--live` 时只打印版本与 daemon 状态。

命令：

```
cargo test --bin meerkat -- --ignored live_daemon --nocapture                      # 计划中的命令，按名称只匹配第一项
cargo test --bin meerkat -- --ignored live_daemon runs_on_the_daemon --nocapture   # 两项，并行
uv run python3 scripts/session-link-check.py --live --daemon                        # 两项 + 终端加入
uv run --with pyte python3 scripts/join_meerkat_thread.py [工作目录]  # 只跑终端加入
```

## 结果

| 测试 | 验证内容 | 结果 |
|---|---|---|
| `live_daemon_thread_is_listed_as_shared_with_status` | `watch_daemon` 跟随真实 daemon；另一个 daemon 客户端（crate 的 `Client`，`Transport::Daemon`）在临时目录 `thread/start` 并跑一轮。按每个快照经 `session_list::rows`（真实 `scan` 的活动信息、空 `Chat` / `Marks`）取该 thread 的行：第一轮结束后列出，`RowKind::Shared`、已完成、cwd 为临时目录；第二轮中为运行中，之后为已完成；客户端 `close`（`thread/unsubscribe`）后 daemon 仍加载它，行仍为 Shared / 已完成 | PASS |
| `live_owned_codex_runs_on_the_daemon` | meerkat 的新 Codex 会话，测试手动把它的 job 设为走 daemon 的控制 socket（`job.daemon`；派发时按连接状态选 daemon 的规则由单元测试 `new_codex_conversations_run_on_the_daemon_when_connected` 覆盖，本项不验证；配置的 Codex CLI 指向不存在的路径，证明没有启动任何进程），在 daemon 上新建 thread 并完成一轮，回答 `ok`；transcript 恰为 2 条（daemon 回显的提问只显示一次）；该 thread 在 `thread/loaded/list` 中 | PASS |
| `join_meerkat_thread.py`（验收 6a） | 上一项保持在 thread 上；`codex resume <id>` 在 PTY 中直接显示 meerkat 那一轮与输入框，屏幕上没有 “Running without the shared background server”；在 TUI 里输入一轮，meerkat 侧会话 `following` 为真，显示终端的提问与回答；TUI 中也显示回答；`/quit` 正常退出 | PASS |

脚本汇总输出（`uv run python3 scripts/session-link-check.py --live --daemon`，节选）：

```
codex:  /Users/developer/.local/bin/codex -> codex-cli 0.163.0
daemon: {"status": "running", ..., "cliVersion": "0.163.0", "appServerVersion": "0.163.0"}
THREAD 01a15096-41be-7bc3-8165-bbf198a65066
first turn completed; the row in each snapshot: [Some((Shared, Running)), Some((Shared, Done))]
second turn completed; the row in each snapshot: [Some((Shared, Running)), Some((Shared, Done))]
after the client left: Some((Shared, Done))
live test: deleted Codex threads in /private/var/folders/xx/example/T/.tmpedNX9m: on the daemon ["01a15096-41be-7bc3-8165-bbf198a65066"], privately []; saved after: []
test session_list::live::live_daemon_thread_is_listed_as_shared_with_status ... ok
PASS  live_daemon_thread_is_listed_as_shared_with_status
codex reply on the daemon "ok"
THREAD 01a15096-83bd-7f83-b6c3-97e72b423930
CWD /private/var/folders/xx/example/T/.tmpdo2C0m
live test: deleted Codex threads in /private/var/folders/xx/example/T/.tmpdo2C0m: on the daemon ["01a15096-83bd-7f83-b6c3-97e72b423930"], privately []; saved after: []
test agent_chat::live::live_owned_codex_runs_on_the_daemon ... ok
PASS  live_owned_codex_runs_on_the_daemon
[PASS] meerkat's conversation runs on the daemon: thread=01a15096-95fd-7122-b663-9ff3699a6793 cwd=/private/var/folders/xx/example/T/.tmpncQ8ot
[PASS] TUI resumed on the shared daemon: composer=True embedded_warning=False
  | FOLLOWED following=true user="Reply with the single word: pong" reply="pong"
[PASS] the TUI's turn reached meerkat's conversation: FOLLOWED following=true user="Reply with the single word: pong" reply="pong" reply_in_tui=True
TUI closed: quit
  | live test: deleted Codex threads in /private/var/folders/xx/example/T/.tmpncQ8ot: on the daemon ["01a15096-95fd-7122-b663-9ff3699a6793"], privately []; saved after: []
[PASS] live test: exit=0
config.toml unchanged
history.jsonl: removed 1 line(s) of the test thread
PASS  join_meerkat_thread (codex resume in a PTY, 6a)
```

两项并行（`-- --ignored live_daemon runs_on_the_daemon`）：`test result: ok. 2 passed; 0 failed`，用时 11.5 s。

TUI 加入后的屏幕（节选）：

```
  >_ OpenAI Codex (v0.163.0)
     /private/var/folders/xx/example/T/.tmpS1UCxr
› Reply with the single word: ok
• ok
  Worked for 5s • 03:54
› Reply with the single word: pong
• pong
› Ask Codex to do anything
```

观察：

- 新 thread 的第一轮：daemon 报告 `active` 时 rollout 已写出，所以第一轮中就显示为运行中（各次运行一致）。测试不依赖这一点，运行中 → 已完成在第二轮断言。
- 快照在任何 thread 变化时都会重报，同一行状态可能连续出现多次（两项并行时第二轮出现了 3 次运行中）。
- `thread/status/changed` 的 `idle` 先于该轮的 `turn/completed` 到达。
- 轮次中客户端还会收到 `mcpServer/startupStatus/updated`、`hook/started` / `hook/completed`、`turn/moderationMetadata`、`thread/readState/changed`、
  `thread/goal/cleared`、`deprecationNotice` 等通知，meerkat 都忽略，没有协议错误。
- `codex resume <id>` 没有出现信任提示或其他首次运行界面（`config.toml` 前后逐字节一致）；TUI 把输入的一行写进 `history.jsonl`，脚本已删除。
- TUI 在同一目录另开一个 `ephemeral: true`、无 rollout 的辅助 thread（spike 已见过）。TUI 退出后它仍加载在 daemon 上，
  `thread/delete` 拒绝：`thread is not persisted and cannot be deleted`。它不在历史中、也不进侧栏（monitor 过滤 ephemeral），留待 daemon 空闲回收。

## 开放问题（任务审查中提出，真实 daemon 的回答）

| 问题 | 结果 |
|---|---|
| `thread/resume` 是否重放加入前已在等待的审批 | **重放**。A 的轮次停在 `item/commandExecution/requestApproval` 时 B 加入：`thread/resume` 结果为 `status: {type: active, activeFlags: [waitingOnApproval]}`、最后一轮 `inProgress`；B 先收到 resume 的响应，随后收到同一请求 id 的 `requestApproval`（`availableDecisions` 相同：`accept`、`{"acceptWithExecpolicyAmendment": …}`、`cancel`）。A 回答 `cancel` 后 B 收到 `serverRequest/resolved`，该轮 `interrupted`，命令未执行。meerkat 的 crate 先按 resume 结果跟随该轮、再收到请求，因此加入后会显示这条审批，与 Task 6 修复（`37b2ff4`，加入后通知转到 meerkat）的前提一致 |
| 轮次进行中再 `turn/start` | **不报错，并入当前轮**：响应里是进行中那一轮的 id，该轮出现第二个 `userMessage`，只回答了后一条（`two`），只有一个 `turn/completed`，效果同 steer。meerkat 在轮次中发送会排队到本轮结束后，正常路径不会这样发送；竞争情形见“已知遗留” |
| 是否回显本客户端自己轮次的 `userMessage` | **回显**：自己发起的轮次也收到 `turn/started`，以及 `item/started` / `item/completed`（`type: userMessage`，content 为原文）。meerkat 只显示一次（live 测试断言 transcript 恰为 2 条） |
| 对已结束的轮次 `turn/interrupt` | **报错**：`{"code": -32600, "message": "no active turn to interrupt"}`。crate 映射为 `ControlRejected`，不断开连接 |
| 经 daemon 删除仍加载的 thread | 所有客户端退订后 `thread/delete` 返回 `{}`：thread 从 `thread/loaded/list` 消失，rollout 与写锁文件删除，`thread/list`（含归档）为空 |

## 创建的 thread 与清理

全部建在临时目录，均已删除（除下面两个无法删除、也不持久化的 TUI 辅助 thread）：

| thread | 来源 | 清理 |
|---|---|---|
| `01a1508c-45f3-7a31-b82e-c3a13e71b213` | 开放问题探测 | 经 daemon 删除 |
| `01a15091-7e92-7fd0-9f50-0f7ab01aea8e`、`01a15095-cee0-7723-ae69-5602b0d80da8`、`01a15096-05d4-7053-8ac6-916b5bcd3d38`、`01a15096-41be-7bc3-8165-bbf198a65066` | `live_daemon_thread_is_listed_as_shared_with_status` | `Project` 经 daemon 删除 |
| `01a15092-0e5c-7dd3-9ed0-687295e19be2`、`01a15096-0530-7222-b456-a742a0ed427f`、`01a15096-83bd-7f83-b6c3-97e72b423930`、`01a15097-c870-7453-8f23-1eace2033e6a`，另有一次未记录 id 的运行 | `live_owned_codex_runs_on_the_daemon` | `Project` 经 daemon 删除 |
| `01a15094-1aeb-78c1-9669-269801a8b757`、`01a15096-95fd-7122-b663-9ff3699a6793` | 终端加入脚本 | `Project` 经 daemon 删除；`history.jsonl` 中各 1 行已删除 |
| `01a15094-41d4-7d30-a8c6-fdc4225049f8`、`01a15096-b8e0-7d53-8d87-8f688fea7537` | 上面两次 TUI 的 ephemeral 辅助 thread | 不持久化，`thread/delete` 拒绝；仍加载时由 daemon 空闲回收 |
| `01a15097-7817-70b2-a4e3-5672c573dd07` | 审批重放顺序探测 | 经 daemon 删除 |

复查（全部运行之后）：经 daemon 的 `thread/list`（全部来源、含归档）共 658 个 thread，与运行前相同，没有 cwd 为 `…/T/.tmp…` 的；
`state_5.sqlite` 只读查询中 `threads`、`project_roots` 没有临时目录，`thread_read_receipts`、`thread_attachments`、`thread_dynamic_tools`
没有这些 id；`~/.codex/sessions/2026/10/19/` 下没有这些 rollout，`thread-writer-locks/` 下没有对应锁；`session_index.jsonl` 无这些 id；
`config.toml` 与 `history.jsonl` 与运行前的备份逐字节一致；没有残留的 `codex resume` 进程；`thread/loaded/list` 只剩上述两个 ephemeral thread。
（历史中另有 2026-10-17 / 18 其他会话在 scratchpad 目录留下的已归档 thread，不是本次产生的，未动。）

## 检查

`cargo fmt --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`、`cargo check --features diagnostics`
通过；`cargo check --target x86_64-pc-windows-msvc --all-targets` 通过，只有 3 个既有警告。

## 未验证项

- **Codex 桌面 App 仍不可接入**：App 以私有 stdio 运行 app-server，不使用共享 daemon；其会话仍按计划 2 的写锁判定为别处运行，只读查看 / Fork。
- **daemon 停止、重启、升级期间的行为**：按规则不对真实 daemon 做这些操作。只有假 daemon 的测试（`disconnect_reports_empty_and_reconnects_when_the_socket_returns`、
  `daemon_disconnect_ends_attached_conversation`）；升级时 daemon 会换版本目录、可能中断正在进行的工作（`codex app-server daemon update` 的说明）。
- **多个 meerkat 客户端**同时连接同一 daemon（两个 meerkat 实例、或将来的手机端）：未测。
- **Windows**：未运行。非 Unix 上 daemon 传输返回 `Unsupported`，`watch_daemon` 不启动；Windows 目标能编译。
- meerkat 加入正在等审批的会话、在 meerkat 中作答的全链路：协议层已确认重放（上表），meerkat 侧只有假 daemon 测试。
- 终端 TUI 里回答审批或按 Esc 中断 meerkat 跟随的轮次、轮次中排队发送：只有假 daemon 测试。
- `waitingOnUserInput`（plan 模式的 `request_user_input`）在 daemon 上的状态与“需要输入”：未测。
- 原生界面（侧栏的可共享行、排队提示与按钮布局）：未运行 `/verify-native`。

## 已知遗留

- **终端与 meerkat 同时开始一轮**：终端的一轮恰在 meerkat 的 `turn/start` 在途时开始，daemon 会把 meerkat 的输入并入终端那一轮，并以那一轮的 id 响应。
  crate 不会因此断开（`Starting` 记下的 id 与响应一致），但会把这一轮当作 meerkat 自己的：不发 `Followed`，结束后计为待审阅，退出 meerkat 时会中断它。
  窗口很小（两边几乎同时发送），未修。
- 终端 TUI 的 ephemeral 辅助 thread 在 TUI 退出后仍加载在 daemon 上，直到 daemon 空闲回收；它不持久化，不影响历史与侧栏。
