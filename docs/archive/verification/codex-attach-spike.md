# Codex 官方会话接入验证记录（spike）

日期：2026-10-17。平台：macOS 27.0.1 arm64。Codex CLI：`codex-cli 0.163.0-alpha.10.2`，即
Codex 桌面 App 自带的 `/Applications/ChatGPT.app/Contents/Resources/codex-cli/bin/codex`（本机 PATH 上没有 `codex`）。
模型为用户配置的默认模型，审批与沙箱为 `-a on-request -s read-only`。对应设计见
[架构文档 4.5.4](../../architecture/remote-agent-host.md#454-codex官方支持--已-spike)。

## 目的

验证用户在终端里正常启动的 Codex TUI 会话，能否被 meerkat 作为第二个客户端接入：
实时收到输出、从外部发消息、steer 运行中的 turn、回答审批，并与 TUI 共存。

## 方法

代码当时在 `scripts/codex-attach-spike/driver.py`（2026-11-03 删除了整个目录，复现前用 `git checkout cba90e1 -- scripts/codex-attach-spike` 取回）：

- 在 PTY 中启动真实的交互式 `codex` TUI（pyte 渲染屏幕），不带任何 `-c` 参数，让它自动拉起或加入共享 daemon。
- 第二个客户端用 WebSocket 连接 daemon 的控制 socket `~/.codex/app-server-control/app-server-control.sock`，
  与 meerkat 将来的接法相同；`initialize` 时声明 `experimentalApi`。
- 通过 `thread/loaded/list` + `thread/read` 按 cwd 找到 TUI 的 thread，再 `thread/resume` 加入。

```sh
uv run --with pyte --with websockets python3 scripts/codex-attach-spike/driver.py <工作目录> [场景...]
```

运行前 daemon 未运行；脚本结束时 `codex app-server daemon stop`。测试会话使用真实账号，
会话记录（rollout）留在 `~/.codex/sessions/` 下。

## 结果

一轮完整运行全部通过：

| 场景 | 观察 |
|---|---|
| TUI 跑在共享 daemon 上 | `codex app-server daemon version` 返回 `running`。daemon 使用它复制到 `~/.codex/packages/app-server-daemon/releases/local-<hash>/` 的整套 CLI（约 325 MB，与 App 内二进制 SHA-256 相同） |
| 找到并加入 TUI 的 thread | `thread/loaded/list` 返回两个同 cwd 的 thread：TUI 的正式 thread（有 rollout 路径），以及一个 `ephemeral: true`、无 rollout 的辅助 thread。对后者 `thread/resume` 报 “no rollout found”，需过滤掉。对正式 thread `thread/resume` 成功，状态 `idle` |
| 客户端发消息 | 客户端 `turn/start`，TUI 里显示为普通的用户消息（“› Reply with exactly CLIENT-PONG…”），没有来源标记；客户端收到流式 `item/agentMessage/delta` 和 `turn/completed` |
| TUI 输入镜像 | 在 TUI 里输入的一轮，客户端完整收到 `turn/started`、delta、`item/completed`、`turn/completed` |
| 客户端审批 | `item/commandExecution/requestApproval` **同时**发给客户端和 TUI，TUI 弹出 “Would you like to run the following command?”。客户端回 `accept` 后收到 `serverRequest/resolved`，TUI 对话框消失，命令执行 |
| TUI 审批 | 同一请求到达客户端后，在 TUI 里按 `y`；客户端收到 `serverRequest/resolved`，不需要回答 |
| steer | 客户端在运行中的 turn 上 `turn/steer`（带 `expectedTurnId`），模型停止数数，回答 `STEERED` |
| TUI 中断后客户端发消息 | 在 TUI 按 Esc，turn 状态为 `interrupted`；之后客户端 `turn/start` 立即正常执行，**没有** Claude 那种“中断后插件不能发起新 turn”的限制 |
| `codex queue` | `codex queue --thread <id> --message …` 返回 “Queued message … for thread …”，客户端收到 `thread/queue/changed`，随后该消息作为新的一轮执行 |

审批请求里的 `availableDecisions` 为 `accept`、`acceptWithExecpolicyAmendment`（对应 TUI 的 “don't ask again”）、`cancel`，本例没有 `decline`。
客户端还收到 `thread/status/changed`、`thread/tokenUsage/updated`、`account/rateLimits/updated`、`remoteControl/status/changed` 等通知。

## 通知信号：hooks（2026-10-18）

代码：`scripts/codex-attach-spike/notify.py`（场景）与 `hook_log.py`（只记日志、不做决定的 hook）。

```sh
SPIKE_MODE=embedded uv run --with pyte --with websockets python3 scripts/codex-attach-spike/notify.py <工作目录>
uv run --with pyte --with websockets python3 scripts/codex-attach-spike/notify.py <工作目录> approval interrupt
```

运行期间在 `~/.codex/hooks.json` 为全部 12 个 hook 事件注册 `hook_log.py`，结束时删除；daemon 模式下脚本在 TUI 的
启动审核里选 “Trust all and continue”，结束时从 `config.toml` 删掉写入的信任条目。运行前后 `config.toml` 逐字节一致。

Codex 0.163 的 hook 事件：`SessionStart`、`SessionEnd`、`UserPromptSubmit`、`PreToolUse`、`PermissionRequest`、`PostToolUse`、
`PreCompact`、`PostCompact`、`SubagentStart`、`SubagentStop`、`Stop`、`Interrupt`。**没有** Claude 那样的 `Notification` 事件。

| 场景 | 嵌入模式 | daemon 模式（hook 与第二个客户端收到的通知按时间合并） |
|---|---|---|
| 审批（`mkdir`，TUI 按 `y`） | +3.5 s `PreToolUse` 与 `PermissionRequest`（Bash）→ +11.9 s `PostToolUse` → +13.5 s `Stop` | +4.8 s `PreToolUse`、`PermissionRequest`、`requestApproval`、状态 `waitingOnApproval` 同时出现 → +12.9 s `serverRequest/resolved` → +13.0 s `PostToolUse` → +14.5 s `Stop`、`turn/completed`、状态 `idle` |
| 提问（`request_user_input`，TUI 选 1） | +3.9 s `PreToolUse`（`request_user_input`，`tool_input` 含问题与选项）→ +12.4 s `PostToolUse` → +13.5 s `Stop`；**没有** `PermissionRequest` | 未测（见下） |
| Esc 中断 | 按键后 0.0 s `Interrupt`，没有 `Stop` | 按键后 0.0 s `Interrupt`，同时 `turn/completed`（`status: interrupted`），没有 `Stop` |

- hook 在实际跑 agent 的进程里执行：嵌入模式是 TUI 进程，daemon 模式是 `~/.codex/packages/app-server-daemon/` 下的 daemon 进程。
- daemon 模式下 hook 与 daemon 通知同一毫秒出现，两条来源可互为校验；hook 还能覆盖 daemon 之外的嵌入模式会话。
- 提问不走审批通道：只能从 `PreToolUse` 的工具名 `request_user_input` 判断，回答后有 `PostToolUse`。
  `request_user_input` 默认只在 plan 模式可用，嵌入模式用 `--enable default_mode_request_user_input` 打开；daemon 模式需要切到 plan 模式，未测。
- 输入字段与 Claude 的 hooks 基本一致：`session_id`（即 thread id）、`turn_id`、`cwd`、`transcript_path`、`model`、`permission_mode`，
  工具类事件带 `tool_name`、`tool_input`（`PermissionRequest` 没有 `tool_use_id`），`Stop` 带 `last_assistant_message`。
- `SessionEnd` 在 daemon 模式下 TUI 退出时出现；嵌入模式的 TUI 被 SIGTERM 结束时没有出现。
- `SessionEnd`、`Interrupt` 的 hook 超时被强制压到 3 s（`/hooks` 页显示 “clamping … hook timeout to 3s”）。
- **信任**：用户 hook 需要信任才会执行。
  - `--dangerously-bypass-hook-trust` 可以免信任运行，但会**静默**让 TUI 退回嵌入模式：不像 `-c` 那样提示，也不拉起 daemon。
  - daemon 模式的启动审核（“Hooks need review … 1. Review hooks / 2. Trust all and continue / 3. Continue without trusting”）
    在输入框出现之后、TUI 连上 daemon 时才弹出。
  - 信任后，每个 handler 在 `config.toml` 写一条 `[hooks.state."<hooks.json 路径>:<事件 snake_case>:0:0"]`，值为 `trusted_hash`，
    并且会多写一个空的 `[hooks.state]` 表头。
  - meerkat 安装 hooks 后，用户需要在下一次启动 Codex 时完成一次审核。

### 桌面 App（ChatGPT.app 内的 Codex，2026-10-18，用户配合手动操作）

同样的 `~/.codex/hooks.json`，用户在 App 里新建对话，让模型在沙箱外执行一条命令。共三轮：

| 轮次 | 信任 | 审批模式 | 结果 |
|---|---|---|---|
| 1 | 未信任 | 帮我审批 | 命令照常执行，hook 一条没跑，`config.toml` 无写入 |
| 2 | 借 TUI 启动审核写入 | 需要批准（用户在 App 中批准） | 0 s `SessionStart`、`UserPromptSubmit` → +4.1 s `PreToolUse`（Bash）→ +4.2 s `PermissionRequest` → +19.3 s `PostToolUse` → +21.2 s `Stop` |
| 3 | 在 App 中“全部信任” | 帮我审批（没有审批框） | 0 s `SessionStart`、`UserPromptSubmit` → +2.8 s `PreToolUse` 与 `PermissionRequest` → +6.5 s `PostToolUse` → +8.1 s `Stop` |

- **App 执行用户 hooks**：hook 的父进程是 App 自己的 `codex … app-server`。
- **未信任时跳过**：App 在聊天窗口给出不打断操作的提示。审核入口在 设置 → 编码 → 钩子 → 用户配置：入口显示“N 项待审核”，
  页内提示“Hook 在沙盒外运行，可能存在安全风险”，有“全部信任”，每个 handler 也有单独的“信任”按钮和开关（未信任时关闭），并显示命令与超时。
  App 中信任写入的 `config.toml` 条目与 TUI 相同，两边共享。
- 信任写入后**不用重启 App**，新对话里的 hooks 立即生效。
- **“帮我审批”模式下 `PermissionRequest` 照样触发**，随后由自动审批在约 3.7 s 内放行，用户界面没有审批框。
  hook 输入的 `permission_mode` 三轮都是 `default`，从 hook 本身无法区分是否需要人来批准。
  因此 `PermissionRequest` 只能当作“审批开始”，不能直接提醒用户；需要结合用户配置的审批方式，或等待一段时间仍未出现 `PostToolUse` 再提醒。

### 与官方文档对照

对照 [Codex Hooks](https://learn.chatgpt.com/docs/hooks)（2026-10-18 读取）：事件列表、配置位置、按 hash 记录的信任、
`--dangerously-bypass-hook-trust`、`PermissionRequest` 不做决定时走正常审批、`SessionEnd` / `Interrupt` 的 1–3 s 超时，均与实测一致。

文档未写、由本次实测补充：哪些界面执行 hooks（嵌入模式、daemon、桌面 App 都执行）；绕过信任的参数会静默退回嵌入模式；
“帮我审批”模式下 `PermissionRequest` 照样触发；`request_user_input` 只触发 `PreToolUse`。

对 meerkat 设计的约束：

- 信任按 hook 的 hash 记录，命令一变就要重新信任。meerkat 写入的命令必须稳定，例如固定指向
  `~/Library/Application Support/meerkat/bin/` 下的转发程序，不能包含 app 版本路径，否则每次升级都要用户重新信任。
- 可以作为 Codex 插件分发（插件自带 `hooks/hooks.json`），与 Claude 的 meerkat-link 形态一致；但插件 hook 安装或启用后也不会自动信任，仍需审核一次。
- `async: true` 让 hook 在后台运行、不阻塞当前轮（每个会话最多 8 个并发，`SessionEnd` 始终同步）；转发 hook 可考虑使用，对 `PermissionRequest` 是否生效待验证。
- `SessionEnd` 在归档或删除会话、正常关闭、空闲 30 分钟后触发，不等于进程退出；会话存活要另行判断。
  这也解释了嵌入模式 TUI 被 SIGTERM 结束时没有 `SessionEnd`。
- 副作用：App 会导入 Claude Code 的会话；spike 在 scratch 目录跑过的 Claude 会话让 App 弹出“信任这些文件夹吗？”，
  列出这些临时目录。这与 hooks 无关，应选不信任。

### 插件 hook：布局、信任键与卸载（2026-10-18，通知链路 Task 7）

Codex CLI：`codex-cli 0.163.0`（PATH 上的 `~/.local/bin/codex` → `~/.codex/packages/standalone/current/bin/codex`）。
用于实现 meerkat 的 Codex 插件（`integrations/codex/`）、安装 / 卸载与“待信任”判定。

方法：

- 对真实 `~/.codex`（不设 `CODEX_HOME`）只运行只读命令：`codex --version`、`codex --help`、`codex plugin --help` 及各子命令的 `--help`、
  `codex debug --help`、`codex doctor --help`、`codex plugin marketplace list --json`、`codex plugin list --json`。
  每次运行 codex 都会使用运行时临时目录 `~/.codex/tmp/arg0-macos`（运行前已存在）；除此之外没有写入：
  前后 `config.toml` 修改时间不变（12:39:00），其中没有 meerkat 条目。两条列表命令先在空的临时 `CODEX_HOME` 中试过，确认只建了 `tmp/arg0-macos`。
- `codex plugin …` 的写入类命令（`marketplace add` / `remove`、`plugin add` / `remove`）与 `codex features list`：只把 `CODEX_HOME` 指向
  scratchpad 下新建的空目录，`HOME` 仍是真实家目录。没有从 `~/.codex` 复制任何文件，不登录、不开会话、不启动 daemon。
  之后核对：`~/.agents`、`~/.cache/codex-runtimes` 下没有新文件，真实 `config.toml` 未变。
- 列出 hook 与写入信任用 stdio 模式的 `codex app-server`（不是 daemon，不开 thread），`CODEX_HOME` 与 `HOME` 都指向 scratchpad 下的临时目录、
  `PATH=/usr/bin:/bin`，发与 TUI `/hooks` 页相同的请求：`hooks/list`，再 `config/batchWrite`（`keyPath: "hooks.state"`、`upsert`，
  每个 key 写 `trusted_hash = currentHash`；对照源码 `codex-rs/tui/src/hooks_rpc.rs`，tag `rust-v0.163.0`）。脚本只在 scratchpad 中，未入库。
- 结束后删除所有临时目录。
- 插件文件先用草稿，最后用仓库里的 `integrations/codex/` 原样复制到临时 user_dir 再走一遍。

| 操作（均为临时 `CODEX_HOME`） | 结果 |
|---|---|
| `codex plugin marketplace add <user_dir>/integrations/codex` | 本地 marketplace 的布局被接受：`<根>/.agents/plugins/marketplace.json`（`name`、`plugins[].source = {"source": "local", "path": "./meerkat-link"}`、`policy.installation` / `policy.authentication`、`category`），插件清单 `<根>/meerkat-link/.codex-plugin/plugin.json`，hooks 按默认路径 `hooks/hooks.json` 发现。`config.toml` 写入 `[marketplaces.meerkat]`（`source_type = "local"`、`source = "<目录>"`）。同一目录再 add：exit 0（“already added”） |
| `codex plugin add meerkat-link@meerkat` | 复制到 `$CODEX_HOME/plugins/cache/meerkat/meerkat-link/<plugin.json 的 version>/`（文档说本地插件版本目录为 `local`，0.163 实际用清单版本），写入 `[plugins."meerkat-link@meerkat"] enabled = true`。已安装时再 add：exit 0 并刷新缓存（升级路径）；插件被禁用后再 add：恢复 `enabled = true` |
| `--json` 输出形状 | `marketplace list`：`{"marketplaces": [{"name", "root", "marketplaceSource"}]}`；`plugin list`：`{"installed": [{"pluginId", "name", "marketplaceName", "version", "installed", "enabled", …}], "available": []}`。真实 `~/.codex` 的只读输出形状相同（30 个已安装插件） |
| `hooks/list` | 8 个 handler，`source: "plugin"`、`pluginId: "meerkat-link@meerkat"`、命令即固定字符串、`timeoutSec: 3`，全部 `untrusted`。**信任键为 `meerkat-link@meerkat:hooks/hooks.json:<事件 snake_case>:0:0`**：插件 id + 插件内 hooks 文件的相对路径，不含缓存路径与版本 |
| 信任（同 TUI 的“全部信任”） | `config.toml` 多出空的 `[hooks.state]` 表头和 8 个 `[hooks.state."meerkat-link@meerkat:hooks/hooks.json:…:0:0"]`，各一行 `trusted_hash = "sha256:…"`；文件被改为 0600。再 `hooks/list`：全部 `trusted` |
| hash 的来源 | 两次安装（插件根目录、版本都不同）得到的 8 个 hash 完全相同：只取决于 hook 定义 |
| 升级（版本 0.1.0 → 0.1.1，`hooks.json` 不变，再 `plugin add`） | 缓存换到新版本目录，8 个 hook 仍为 `trusted` |
| `codex plugin remove meerkat-link@meerkat` | 删除 `[plugins."meerkat-link@meerkat"]` 与缓存目录，**信任条目与 `[hooks.state]` 表头保留**。插件已不在时再 remove：exit 0 |
| `codex plugin marketplace remove meerkat` | 删除 `[marketplaces.meerkat]`，信任条目仍保留。已删除后再 remove：exit 1，`marketplace \`meerkat\` is not configured or installed` |
| meerkat 的清理（删除以 `[hooks.state."meerkat-link@meerkat:hooks/hooks.json:` 开头的表和随之变空的 `[hooks.state]`） | 在 Codex 自己写出的文件上运行（当时为 `untrust_hooks` 的移植版；之后改为只删这些表的表头、`trusted_hash` / `enabled` 行及其后的空行，注释、其他表与多行字符串原样保留）：用户自己的 `hooks.state` 条目与后面的表保留，meerkat 的 8 条与空表头删除，文件保持 0600；之后 Codex 仍能正常读取（`marketplace list` exit 0） |

源码对照（tag `rust-v0.163.0`）：`codex-rs/hooks/src/declarations.rs` 的 `plugin_hook_key_source` 为 `{plugin_id}:{source_relative_path}`，
`codex-rs/hooks/src/lib.rs` 的 `hook_key` 为 `{key_source}:{事件 snake_case}:{group}:{handler}`，与实测一致。
插件 hook 命令里只替换 `${PLUGIN_ROOT}`、`${PLUGIN_DATA}`（及 `CLAUDE_` 前缀的同名变量），`$HOME` 留给 shell 展开。
官方文档（developers.openai.com/plugins/build/plugins，2026-10-18 读取）：手动安装的插件支持生命周期 hook；
“Installing or enabling a plugin doesn't automatically trust its hooks.”

对实现的结论：插件 hook 可用，不需要退回合并写入 `~/.codex/hooks.json`。meerkat 安装时先读两个列表再决定是否
`marketplace add`、`plugin add`（`plugin add` 同时负责重新启用）；卸载时 `plugin remove`、列表中仍有 marketplace 才 `marketplace remove`，
再自行删除信任条目；“待信任”按 8 个键是否都有 `trusted_hash` 判断。键格式只写在 `src/integrations.rs` 的 `trust_table` 一处，
事件名列在同文件的 `CODEX_EVENTS`。

仍未验证（通知链路 Task 8 用真实配置核对）：

- 真实 TUI 启动审核与 Codex App 设置 → 编码 → 钩子 是否列出插件 hook、写入的键是否与上表相同（本次用 app-server 的同一请求代替 TUI，App 未测）。
- 信任后插件 hook 在真实会话（嵌入、daemon、App）中执行，经 `meerkat-hook` 到达 `link.sock`；新装插件是否需要重启 App / daemon 才生效。
- `X-Meerkat-Parent`（转发脚本的 `$PPID`）是 Codex TUI / daemon / App 的 app-server 进程，而不是中间的 `sh -c`。
- 真实 `config.toml` 已有项目级 `[hooks.state."…/.codex/hooks.json:…"]` 条目且没有空 `[hooks.state]` 表头时，信任写入的位置与卸载清理后的内容。
- 在 `/hooks` 或 App 中关闭某个 hook（推测写 `enabled = false`）时条目的样子；meerkat 判定要求每条都有 `trusted_hash`。
- Codex 运行中写 `config.toml` 与 meerkat 清理同时发生时的竞争（未测，窗口很小）。

## 发现的限制与副作用

- **带 `-c`、`--enable`、`--disable` 或 `--search` 启动的 TUI 不走共享 daemon**。TUI 警告原文：“Running without the shared background server: command-line configuration overrides (-c, --enable, --disable, or --search) requires embedded mode.” 这类会话无法接入，只能 Resume 或 Fork。
- **控制 socket 是 WebSocket over Unix socket**（标准 HTTP Upgrade 握手，每条 JSON-RPC 一个 text frame），不是 stdio 的 JSONL。`codex app-server proxy` 只是原样转发字节，客户端仍需自己做 WebSocket 握手。
- **daemon 会在家目录复制一整套 CLI**（约 325 MB）并写入 `~/.codex/app-server-control/`、`~/.codex/app-server-daemon/`。本次 spike 结束后已停止 daemon 并删除这三处。
- **daemon 加载用户的完整 Codex 配置**：包括 MCP server、插件和 `notify`。本机配置的 `notify` 会在每轮结束时执行 Codex Computer Use 的客户端，spike 期间因此触发过一次 macOS 授权弹窗。meerkat 拉起或接入 daemon 时需要向用户说明这一点。
- **桌面 App 的会话仍不可接入**：Codex 桌面 App 自己以私有 stdio 运行 app-server，不使用共享 daemon。
- 审批同时发给所有订阅者，谁先答谁生效，其余客户端靠 `serverRequest/resolved` 清理。meerkat 需要按这个语义处理手机端的待审批项。

## 共享 daemon 补充（Session Link 3，2026-10-19）

在 `codex-cli 0.163.0`（`appServerVersion 0.163.0`）已运行的 daemon 上，用第二、第三个客户端（WebSocket 直连控制 socket）与 meerkat 自己的实现补测，
详见 [Session Link 3 验证记录](session-link-3-results.md)：

- **加入时重放待审批**：轮次停在 `item/commandExecution/requestApproval` 时另一个客户端 `thread/resume`，结果为 `active` + `waitingOnApproval`、
  最后一轮 `inProgress`；该客户端先收到 resume 的响应，随后收到同一请求 id 的审批请求。一方回答后其他方收到 `serverRequest/resolved`。
- **轮次中再 `turn/start`**：不报错，响应是进行中那一轮的 id，输入并入这一轮（效果同 `turn/steer`），只有一个 `turn/completed`。
- **回显自己的提问**：发起轮次的客户端自己也收到 `turn/started` 与 `userMessage` 的 `item/started` / `item/completed`。
- **中断已结束的轮次**：`turn/interrupt` 返回 `-32600 no active turn to interrupt`。
- **删除**：所有客户端退订后，经 daemon `thread/delete` 删除仍加载的 thread 会同时卸载它；TUI 的 ephemeral 辅助 thread 拒绝删除
  （`thread is not persisted and cannot be deleted`），TUI 退出后仍加载，直到 daemon 空闲回收。
- **终端加入 meerkat 的 thread**：不带 `-c` 等参数的 `codex resume <id>` 走共享 daemon，直接显示 meerkat 那一轮；TUI 里输入的一轮被 meerkat 跟随。

## 未验证

- 多个 meerkat 客户端同时在线时的背压；daemon 重启后 thread 的恢复（meerkat 的断线与重连只有假 daemon 测试）。
- `thread/queue/*` 的 experimental API（spike 只用了 `codex queue` 命令）。
- `item/fileChange/requestApproval`、`item/tool/requestUserInput`、MCP elicitation 等其他 server request。
- `codex --remote` 连接已有 daemon 的 TUI；daemon 升级到与 meerkat 测试过的协议（0.163.0）不同的版本时的行为（meerkat 连 daemon 时不启动自己的 CLI，只取决于 daemon 的版本）。
- daemon 模式与 plan 模式下的 `request_user_input` 与状态 `waitingOnUserInput`；终端拒绝审批时的 hook；子 agent 的 hook。
- Windows。
