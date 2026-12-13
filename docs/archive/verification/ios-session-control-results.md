# iOS Host 会话控制验证（2026-10-22）

## 代码与协议范围

- `src/remote/control.rs`：control mutations 与只读 message 状态查询、统一 epoch 访问。
- `src/state_control.rs`、`src/state.rs`：定向 resume/send/interrupt/queue/approval，设备隔离消息 ID、receipt、状态与 catalog 发布。
- `src/agent_chat.rs`、`src/agent_chat/worker.rs`：独立手机发送、delivery ACK、无 UI selection 的 daemon attach、释放交接、审批同步占有。
- `crates/codex-app-server`：明确区分启动中的 `no active turn to interrupt` 与其他控制拒绝；worker 随 provider 事件重试停止。
- 回归测试覆盖 epoch、去重、桌面 draft/selection、多设备同 mutation ID、审批竞态与转义截断、队列取消、desktop after_turn ID、取消等待历史读取的输入，以及 daemon thread 尚未进入历史列表的 attach。
- `tests/codex_history_peer.py` 补充现有 history 查询使用的 `project/list` 空响应；此前全量测试在该旧 fixture 上失败。

协议和请求/响应示例见 [ios-session-control.md](../../architecture/ios-session-control.md)。

## 真实 provider

环境：macOS arm64，Codex CLI **0.163.0**，Claude Code **2.1.306**。使用用户现有登录，所有模型请求在专用临时 project/session 中运行；测试退出清理测试会话，未操作已有用户会话。未启动或重启共享 daemon。

| 能力 | Claude Code | Codex |
|---|---|---|
| 手机创建与空闲后续发送 | 已实现；真实模型请求被组织策略拒绝 | **实测通过** ALPHA / BETA 两轮 |
| 历史显式 resume 后续发 | 已实现；真实执行未验证 | **实测通过** 新 State 显式 resume，无模型启动；send 后收到 RESUMED |
| 停止当前执行 | 控制通道已实现；真实执行未验证 | **实测通过** 当前轮结束，保留历史 |
| 运行中 enqueue / 停止后暂停 / 恢复 | 已实现；自动测试通过，真实未验证 | **实测通过** 停止后 queue 保持 queued，resume_queue 后收到 QUEUED |
| 外部运行进程 attach/control | **不支持**；external_control_unsupported，拒绝另起 writer | **实测通过共享 daemon thread attach + interrupt**；独立 writer 不支持 |
| 当前轮 steer | 已实现（按队列条目，`turn/steer`）；自动测试通过，Agent 实测见 [排队与引导实测](2026-10-27-queue-steer-spike.md)，手机真机未验证 | 已实现（按队列条目，运行中写入 user 消息）；自动测试通过，Agent 实测见同上，手机真机未验证 |
| approve / reject | 已实现，自动测试覆盖；真实未验证 | 已实现，SDK fake provider 测试覆盖；真实未验证 |
| 结构化问题回答 | 已实现（2026-11-03，`AskUserQuestion` 经 `respond` 的 `answer` / desktop `RespondAnswers`）；**实测通过** Claude Code 2.1.317 haiku 经 Host 作答后回 Blue；手机真机未验证 | 已实现（2026-11-03，`item/tool/requestUserInput`，只在 Plan 协作模式或打开 `default_mode_request_user_input` 时出现）；SDK 假 app-server 测试覆盖，线协议经 Codex 0.166.0 实测，Host 级真实未验证 |

### 实测命令与结果

```sh
cargo test --bin meerkat live_remote_controls -- --ignored --nocapture --test-threads=1
```

sandbox 内首试：Claude 报 Not logged in，Codex 报 client is closed；不计为通过。sandbox 外使用本机登录重试：Codex 通过两轮；Claude 返回：

> Your organization has disabled Claude subscription access for Claude Code · Use an Anthropic API key instead, or ask your admin to enable access

这是实际 provider 阻断，未标记为功能通过，也未尝试更改组织、登录或凭据。

```sh
cargo test --bin meerkat live_remote_codex_stop_queue_and_historical_resume -- --ignored --nocapture --test-threads=1
```

最终输出：

```text
Codex: initial input delivered
Codex: interrupt ended current turn, queue stayed paused
Codex: queued input sent after explicit queue resume
Codex: explicit historical resume and idle follow-up succeeded
1 passed; 0 failed
```

该测试实际发现并修复两种竞态：

1. CLI 先 ACK turn/start，但原始 interrupt 响应为 `-32600: no active turn to interrupt`。SDK 新增 TurnStarting（非 fatal），worker 仅针对该响应随下一次 provider 事件重试，无 timer。
2. 当前轮结束后 idle worker 已在释放，而手机下一条已进入 channel。旧代码误报最终失败；现在原 message ID 随 Released → Rejected → Closed 交接到新 worker，不重复提交或写入桌面草稿。

```sh
cargo test --bin meerkat live_remote_codex_attaches_and_stops_external_daemon_turn -- --ignored --nocapture --test-threads=1
```

最终输出：

```text
Codex: attached external daemon turn by native ID, followed it and interrupted it without desktop selection
1 passed; 0 failed
```

测试先通过真实只读 monitor 确认现有共享 daemon，再在那里创建专用运行中 thread。第二个 Host State 没有该会话历史和 selected，显式 resume attach 后跟随当前轮并 interrupt；第一个 State 同样收到停止终态。初次用独立 stdio 会话测试时，monitor 未列出该 thread；修正测试前置条件为真实 daemon 后通过，没有给独立 writer 增加不安全回退。

## 自动验证

最终验证命令：

```sh
cargo fmt --check
cargo test
cargo test --workspace
cargo clippy --all-targets -- -D warnings
```

socket、file watcher、controlling terminal 测试需要 sandbox 外执行；sandbox 内失败包括 permission denied 和 watcher timeout，不能据此声称全量通过。最终完整测试统计在本文件收尾记录。真实 provider smoke 为显式 ignored tests，不包含在默认全量测试的通过计数中。

## 明确限制

- 内存队列和 receipts 不跨 Host 重启持久化；epoch 变更后拒绝旧 mutation，客户端不得自动重放。
- 通过前台 conversation/message 查询及时刷新，当前没有新的控制状态 push；Host 不新增定时 UI 唤醒。
- 每会话 8 个 queued 项、每 epoch 256 条消息记录、2048 个 receipts，达到上限明确拒绝。
- unsupported steer/question 不以 enqueue、普通消息或 bool approval 偷换语义。
- 真实审批与 Claude 执行仍未完成验证；不得向 iOS 描述为已实测支持。

## 最终检查结果

- `cargo fmt --check`：通过。
- `cargo test`：完整通过（此前 root 全量 627 passed，0 failed；最后新增项也由 workspace 全量覆盖）。
- `cargo test --workspace`：681 passed，0 failed，23 ignored。ignored 包括需显式运行的真实 provider/native 验证。
- `cargo clippy --all-targets -- -D warnings`：通过。
- `git diff --check`：通过。
- 单独真实 Codex smoke：创建/续发、stop/queue/history resume、daemon attach/stop 均通过；Claude smoke 因组织策略失败，如上记录。
