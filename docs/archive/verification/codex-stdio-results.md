# Codex App Server stdio 验证记录

日期：2026-10-15。平台：macOS。实现为 `crates/codex-app-server` 和
`src/adapters/codex`，与 desktop 同仓构建。正常构建未启用 diagnostics。

## 协议基线

- CLI：`codex-cli 0.162.0-alpha.17.2`。
- 参考：[官方 App Server 文档](https://learn.chatgpt.com/docs/app-server)。
- 使用该二进制 `app-server generate-json-schema --out <临时目录>` 导出稳定 schema，
  核对 initialize、thread/start、thread/resume、turn/start、turn/interrupt、
  command/file requestApproval 与 serverRequest/resolved。
- JSONL 样本、支持的字段和返回格式保存在 `crates/codex-app-server/tests/peer.py`，
  包括数字与字符串请求 ID、原生 ID 重用和 availableDecisions。
- 这不是任意 CLI 版本的兼容保证。

## 实际执行

| 检查 | 结果 |
|---|---|
| 隔离快照 `cargo fmt --check` | 通过 |
| 隔离快照 `cargo test --workspace --offline` | 通过，65 passed / 0 failed / 7 ignored |
| 隔离快照 `cargo clippy --workspace --all-targets --offline -- -D warnings` | 通过 |
| `git diff --check` | 通过 |
| Codex crate 离线测试 | 23 passed；真实 CLI 测试默认 ignored |
| Codex Host 映射测试 | 3 passed |
| 显式启用真实 CLI 测试 | 1 passed：隔离初始化、thread 创建及关闭 |

隔离快照以提交 `1e109c8` 为基线，仅叠加本次 client/adapter 和共享审批 ID 改动，
排除并行 Runtime Resolver 的设置/UI/发现代码及其 adapter convenience constructor。
快照目录 `/private/tmp/meerkat-codex-verify-8b7wdeqr`。

共享工作区曾有一轮 workspace 71 passed / 0 failed / 7 ignored，并通过 workspace clippy；
随后并行任务继续新增 interpreter 查找用例，该用例曾失败，fmt 也曾因该任务的新文件失败。
最终共享工作区复查：`cargo fmt --check`、`cargo test --workspace`（72 passed /
0 failed / 8 ignored）和 `cargo clippy --workspace --all-targets -- -D warnings` 均通过。
同时保留隔离快照作为本次接入独立于并行工作的验证证据。

真实 CLI 测试命令：

```sh
MEERKAT_CODEX_TEST_EXE=/absolute/path/to/codex cargo test -p codex-app-server real_cli_handshake_opt_in -- --ignored
```

测试以临时目录作为 cwd 和 CODEX_HOME，不复制用户认证、不发送模型请求。
仅通过 initialize ACK 后发 initialized，再创建 thread；关闭后等待进程回收。

## 离线覆盖

- 分块 UTF-8、CRLF、空行、EOF、非法 JSON、残缺/超大帧。
- 结构化 stdio 启动、受限环境、CODEX_HOME 固定及无效参数拒绝。
- 初始化顺序、初始化拒绝/超时、显式恢复 ID 核对。
- 文本多轮、流式增量、完成通知早于 ACK、并发请求响应乱序。
- turn 拒绝后重试；completed/failed/interrupted 保留原生状态。
- command/file 单次审批、availableDecisions 校验、原生 ID 重用、数字/字符串 ID 区分。
- 真正并发的重复回答只接受一个；旧 generation、旧 attempt 和迟到回答拒绝。
- 原生撤销、审批到期、到期与回答竞争，以及到期不自动放行。
- 未知 server request 显式错误；未知 notification 保留。
- 响应超时后关闭不确定连接、caller future 取消、接收器/最后 client drop。
- 背压后仍可读取最终 fault/exit，EOF 到达后排空已缓冲通知。
- 进程异常、幂等 close、独立进程组及后代进程清理。
- Host context、TurnResult/ProcessExited 分离和不同 Provider 的审批 ID 不冲突。

EOF 通知排空、底层错误向 pending caller 传播、跨 Provider 审批 ID 冲突、
accept/cancel 审批集合的回归测试均先观察到失败，再修复至通过。
独立静态代码审查发现的审批集合问题已修复；并发审批覆盖建议也已补充测试。

## 行为决定与限制

- 审批超时优先回传 decline；服务端不提供 decline 但提供 cancel 时使用 cancel。
  这是对设计中“超时 decline”的兼容补充，始终不授予权限。
- 仅文本、单 thread、单在途 turn。未知交互请求不会转换为普通批准。
- RPC 超时不重发；Host 应核对原生状态。进程退出不表示任务成功。
- 真实模型推理、真实工具审批及中断、跨进程持久化恢复尚未验证。
- Windows 启动被拒绝，需 Job Object 清理及实机验证后开放。
- 完整 Host 调度、数据库、远程入口和聊天 UI 不在本次范围内。
