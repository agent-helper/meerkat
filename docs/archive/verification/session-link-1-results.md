# Session Link 1 真实 CLI 验证记录

日期：2026-10-18。平台：macOS（arm64）。分支 `feat/session-link-1`。

## 版本

- Claude Code：`2.1.302 (Claude Code)`（`~/.local/bin/claude`，订阅登录）
- Codex：`codex-cli 0.163.0-alpha.10.2`（`/Applications/ChatGPT.app/Contents/Resources/codex-cli/bin/codex`，已登录）

## 方法

测试在 `src/agent_chat.rs` 的 `mod live`，全部 `#[ignore]`，使用默认 `RuntimePaths` 的真实 runtime。
每个测试先按应用启动时的方式捕获并安装登录环境
（`login_env::capture($SHELL 或 /bin/zsh, 10s)` + `login_env::install`；继承自父 Claude 进程的会话标记由该模块剔除）。
每次提示只要求一个词，控制成本。

命令（两种等价）：

```
cargo test --bin meerkat -- --ignored live_ --nocapture
uv run python3 scripts/session-link-check.py --live      # 逐项运行并汇总；不加 --live 只打印版本与命令
```

> 2026-11-03：live 测试已随 Host 移到 `crates/meerkat-host`（`cargo test -p meerkat-host --lib -- --ignored live_ --nocapture`）；
> `live_fork_while_terminal_open_claude` 在 desktop 改读协议时（d7d8913）删除，尚无替代，脚本的计划 1 现只跑前两项。

## 结果

| 测试 | 验证内容 | 结果 |
|---|---|---|
| `live_owned_claude_reads_claude_md` | 自有 Claude 会话读取项目 `CLAUDE.md`（暗号 `MEERKAT-MD`） | PASS，回复 `"MEERKAT-MD"` |
| `live_resume_after_release_codex` | 一轮后 `release_after = 0` 释放 → 等 `Released`/`Closed` → 再发消息为 `Start::Resume(同一 thread id)` | PASS，回复 `"ALPHA"` / `"BETA"`，thread id 不变，Codex 保存的 transcript 恰为 2 个 user 回合 |
| `live_fork_while_terminal_open_claude` | `claude -p` 建会话；在临时 provider root 的 `sessions/<本进程 pid>.json` 模拟终端占用 → 发送得到 `fork_offer` 且不启动进程 → `ForkConversation` 后新 native id 不同、回复 `"FORKED"`、原会话 `~/.claude/projects/**/<id>.jsonl` 字节内容与大小不变 | PASS |

脚本汇总输出：

```
PASS  live_owned_claude_reads_claude_md
PASS  live_resume_after_release_codex
PASS  live_fork_while_terminal_open_claude
```

直接运行 `cargo test` 的输出（节选）：

```
running 3 tests
claude answer: "MEERKAT-MD"
original session 7ab81c16-318b-4f9f-8b34-e21151c782b2
codex thread 01a14ad2-3167-70f2-93be-978a8a13c4b1, first reply "ALPHA"
fork session b0897390-8003-4fbc-ac58-43140ebe2387, reply "FORKED"
codex second reply "BETA"
codex saved transcript: 2 user turns
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 91 filtered out; finished in 11.28s
```

这些真实回合与在终端里使用一样，会在真实的 `~/.claude/projects` 与 `~/.codex` 里留下正常的会话记录
（`claude -p` 建的原会话及其 Fork、读取 `CLAUDE.md` 的会话、Codex 的 thread）。
只有“终端占用”的模拟登记写在临时 provider root，没有写入真实的 `~/.claude/sessions`。
Claude 的启动只在用户设置了 `CLAUDE_CONFIG_DIR` 时才传它，因此 fork 实际使用真实配置，原会话文件的比对即对应真实 transcript。

### 需要从真实终端重跑

上面的 PASS 来自没有控制终端的运行环境。当时登录 shell 只放进新的进程组（`process_group(0)`）：
从终端运行时，交互式 shell 继承控制终端、抢前台而被 SIGTTOU 停住，`install_login_env()` 要等满 10 秒超时并失败；
同样的问题也让从终端启动的 meerkat 等待 10 秒并误报退回。`860355a` 改为在 `pre_exec` 中 `setsid()`，
回归测试 `capture_returns_promptly_under_a_controlling_terminal` 借 `script` 在伪终端下运行捕获。
此后 `e3addd9` 还改了 Resume / Fork：先重读磁盘上的会话再启动进程（`live_fork_while_terminal_open_claude` 的驱动也相应执行该读任务）。
因此本记录的实时验证需要从真实终端重新运行一次；本次修复后尚未重跑。

## 未验证项

- **Finder 启动的打包 app 中，通过 nvm 安装的 `npx` MCP server 在自有 Claude 会话里列出工具：not verified (manual GUI check)。**
  本次未打包也未启动 GUI。人工步骤：
  1. `cargo build --release --locked && python3 scripts/package.py` 生成 `.app`。
  2. 确认 `~/.claude.json`（或项目 `.mcp.json`）里配置了一个 `npx` 启动的 MCP server，且 `npx` 只在 nvm 的 PATH 下（登录 shell 的 rc 里初始化 nvm）。
  3. 在 Finder 里双击打开 `.app`（不要从终端启动）。
  4. 新建 Claude 会话，发送“列出可用的 MCP 工具”，应能看到该 server 的工具；失败则记录 app 日志中的 Claude 启动错误与设置窗口的登录环境提示。
- Windows：未验证。
- **Claude 普通 Resume（不加 `--fork-session`）对真实 CLI：not verified。** 实时测试只覆盖 Codex 的释放后 Resume 与 Claude 的 Fork；
  Claude `--resume <id>` 只由假 CLI 单元测试 `worker_resumes_and_forks_with_the_native_id` 覆盖。
- 释放时长的真实 10 分钟等待：只验证了 `release_after = 0` 的路径。
  常量等于 600 秒、且所有生产任务（含释放后的自动 Resume）都用它，由单元测试 `workers_release_their_process_after_ten_idle_minutes` 覆盖。
