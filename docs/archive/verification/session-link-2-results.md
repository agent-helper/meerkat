# Session Link 2 真实 CLI 验证记录

日期：2026-10-18。平台：macOS（arm64）。分支 `feat/session-link-2`。

## 版本

- Claude Code：`2.1.302 (Claude Code)`（`~/.local/bin/claude`，订阅登录）
- Codex：`codex-cli 0.163.0-alpha.10.2`（`/Applications/ChatGPT.app/Contents/Resources/codex-cli/bin/codex`，已登录）

## 方法

两个测试在 `src/session_list.rs` 的 `mod live`，均 `#[ignore]`，用真实 provider root（`agent_history::root`）。
先按应用启动时的方式捕获并安装登录环境，再启动独立的 CLI 进程（不属于测试里的 `Chat`），
轮询 `host::live::scan`（每 200 ms，有上限）并经 `session_list::rows`（空 `Chat`、空 `Marks`）取行。
Claude 子进程剔除所有 `CLAUDE*` 环境变量；全部只用临时项目目录，不发送或只发送极短提示；不修改用户的 Claude / Codex 配置。

命令：

```
cargo test --bin meerkat -- --ignored live_ --nocapture          # 含计划 1 的三项，共 5 项
uv run python3 scripts/session-link-check.py --live --discovery  # 只跑本计划两项，逐项 PASS/FAIL
```

> 2026-11-03：live 测试已移到 `crates/meerkat-host`；Codex 一项已由 `live_codex_unsent_held_thread_stays_hidden`
> 取代（13915ee：未发送消息的 Codex 会话不再列出），脚本随之更新。

## 结果

| 测试 | 验证内容 | 结果 |
|---|---|---|
| `live_discovers_a_running_claude_session_as_external` | 启动 `claude -p --input-format stream-json --output-format stream-json --verbose` 并保持 stdin 打开、不发消息；按该进程 pid 在 `scan` 中找到登记的 sessionId；其行为 `RowKind::External`、`RowStatus::Done`（空闲，非运行中）、cwd 为临时项目；关闭 stdin 后进程退出，该 id 不再出现 | PASS |
| `live_codex_held_thread_is_external` | 独立 `codex app-server`（stdio JSON-RPC）`initialize` → `initialized` → `thread/start`（cwd 为临时项目）；`scan` 发现该 thread 被持有，行为 `External`；终止进程后不再被持有 | PASS |

观察：

- Claude：不发消息，登记文件在数秒内就带着 sessionId 出现（`status: idle`），进程在 stdin 关闭后自行退出并移除登记。
- Codex：writer lock 在 `thread/start` 时就已持有，不需要发起一轮对话（实测）；测试在 `thread/start` 后至多等 10 秒，未持有则失败。
  被 `kill` 后锁释放（flock 随进程消失），`scan` 不再列出该 thread。
- 两个测试都会在真实的 `~/.claude` / `~/.codex` 下留下 CLI 自己的会话文件，与计划 1 的 live 测试一致。

脚本汇总输出：

```
PASS  live_discovers_a_running_claude_session_as_external
PASS  live_codex_held_thread_is_external
```

全部 live 测试（含计划 1，节选）：

```
running 5 tests
codex thread 01a14b65-5b04-79b3-b86c-b64eb984602e started
claude pid 61613 registered session ff88ecbf-3802-4b20-a423-0207abe72060
rows after the process was killed: 0
test session_list::live::live_codex_held_thread_is_external ... ok
exited on stdin close; rows after exit: 0
test session_list::live::live_discovers_a_running_claude_session_as_external ... ok
claude answer: "MEERKAT-MD"
test agent_chat::live::live_owned_claude_reads_claude_md ... ok
codex second reply "BETA"
test agent_chat::live::live_resume_after_release_codex ... ok
test agent_chat::live::live_fork_while_terminal_open_claude ... ok
test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 128 filtered out; finished in 13.02s
```

## 终审修复（2026-10-18）

整支分支终审后的修复，均由单元 / UI 测试覆盖。因为修改了 `scan` 与 rollout 运行判断，修复后重跑了本计划的两项 live 测试
（`cargo test --bin meerkat -- --ignored session_list::live::`），均 PASS；计划 1 的三项未重跑。

- 监听不越过 provider root：`~/.claude` 或 `~/.codex` 不存在时不再回退监听其上层目录（FSEvents 会推送整棵子树，
  原先会一直收到 `~` 下的所有文件事件），改为后台线程每 30 秒检查 root 是否出现；只读查看的 transcript 在 root 以内整条路径都不存在时每 2 秒检查一次。
  测试：`host::live::tests::missing_root_is_not_watched_above_itself`、`watch_file_never_watches_above_its_boundary`。
- Codex 长轮次：rollout 从末尾按 256 KiB 分块向前找最近的 task 事件，`task_started` 之后写入超过 256 KiB 的轮次仍为运行中。
  测试：`codex_running_survives_a_turn_longer_than_the_tail`。
- 自有会话在别处继续：meerkat 没有为其运行进程、而它出现在活动信息里时，按只读视图显示（监听其 transcript、运行中 / 空闲状态、
  Fork 占位与 Fork 提示），侧栏仍为自有行。测试：`owned_conversation_running_elsewhere_shows_live_view_and_forks`、
  `owned_conversation_wait_fork_fires_when_finished`、`owned_codex_conversation_running_elsewhere_reads_its_rollout`。
- 行标记：需要输入（警告色“!”）与待审阅（强调色圆点）画在转圈的位置，悬停与无障碍标签带文案。测试：`rows_show_needs_input_and_to_review_markers`。
- Claude 活动登记只在 Unix 上读取（见下方 Windows 一项）；登记文件解析失败时 20 ms 后重读一次。
- Fork 与登记：2026-10-18 在 Claude Code 2.1.302 上确认，`claude -p --resume K --fork-session` 从启动起就在 `sessions/<pid>.json`
  登记新会话 id 而非 K，所以 meerkat 自己的 Fork 不会让原会话显示为在别处运行。

## 未验证项

- Codex 桌面 App 的真实会话在 meerkat 里只读查看：需要有人打开 App 并产生会话后人工确认。
- 真实终端里的 Claude 会话在侧栏经历忙 → 运行中 → 空闲：需要人在终端操作（本测试只覆盖空闲会话的发现与退出）。
- 终端 Resume meerkat 自有会话后的只读视图与 Fork：只有单元 / UI 测试，未用真实终端验证。
- Windows：未验证。非 Unix 上无法检查进程存活，Claude 的活动登记在那里不读取，Windows 上不发现别处运行的 Claude 会话；
  Codex 写锁照常检测（`cargo check --target x86_64-pc-windows-msvc --all-targets` 通过，未运行）。
- 原生 diagnostics 自检（`/verify-native`）：任务 4 改了其中第 12 / 17 / 19 / 20 步，只在用户要求时运行，本次未运行。
- 计划 1 遗留：Finder 启动的打包 app 中 nvm `npx` MCP 的检查仍未做。

## 已知遗留（审查后搁置，留待后续）

- 自有会话处于只读外部视图时，记录被截断 / 轮转后的较短读取会直接替换视图且无提示；读取失败只记日志，不显示“暂时读不到”提示（浏览器侧的外部视图有提示）。
- meerkat 自己的进程退出后、活动快照更新前（Codex 释放写锁或 Claude 被强杀时最长约 5 秒），正在查看的自有会话会短暂显示为外部视图，此时发送会弹出 Fork 提示而不是 Resume。
- 查看未列出的自有 Claude 会话的外部视图时，每个 Action 都会在 UI 线程上 `read_dir(~/.claude/projects)` 定位记录文件；可改为仅在选中 / 活动信息变化时重算或缓存路径。
- 单个读取在途时若读取线程未应答，之后的文件变化只会标记待重读，直到切换会话。
- 侧栏行与分组每帧重建（最多 2 × 500 个会话，转圈时 10 帧 / 秒）。
- 未列出的活动会话：Claude 记录文件尚未写出时点击无内容；行标题 / 目录来自列表，与头部显示的 rollout 标题可能不一致；结束后的 Claude 行无标题。
- Claude 活动登记未比对 `procStart`，pid 复用时残留登记可能被当作存活。
- 列表错误前缀会重复 agent 名（如 “Claude: Cannot list Claude history…”）。
- `src/state.rs` 已超过 3000 行，外部视图逻辑可拆成独立模块。
- 测试缺口：`truncated()` 为真、最小化窗口不重绘、若干状态优先级组合、Failure / 进程退出各只产生一次待审阅、后台 Fork 不影响其他会话的草稿与浏览器选中、F2 中 `task_*` 行跨块边界。
