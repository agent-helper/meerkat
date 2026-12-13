# 与原生客户端的能力差距

记录 Claude、Codex 原生客户端能显示、而 Meerkat 暂不支持的功能，以及暂不支持的原因和重新考虑的条件。新的差距按同样的结构追加。

## Claude Desktop 关联任务（由 Claude 启动的会话）

2026-10-30 记录，Claude Desktop 4.29.0，内置 Claude Code 2.1.309。

### 原生表现

Claude Desktop 里，一个会话可以通过 `mcp__ccd_session__start_session` 工具另开一个会话（可选在独立 worktree 里运行）。Claude Desktop 会：

- 在侧栏把子会话缩进挂在父会话下，父会话可以折叠；
- 在子会话页顶部显示「由 Claude 启动，来自 <父会话标题>」，点父会话标题可以跳过去。

Meerkat 把两者当作互不相关的会话，平铺在同一个项目下。

父会话这边，子会话每跑完一轮，Claude Desktop 都往父会话里塞一条用户消息（`promptSource`、`turnOrigin` 为 `sdk`）：一段 `<system-reminder>` 写明「The session "<标题>" you started (local_<id>) finished a turn (branch "<分支>"). It reported …: "<汇报>"」，另有给 Claude 的状态与 `<side-sessions-event>` 指令。Claude Desktop 把它显示成可展开的「收到的消息来自 <标题>」，标题可点击跳到子会话；Claude 回复里写的 `[<标题>](#local_<id>)` 也能跳转。

Meerkat 把这条消息显示为可展开的一行「收到的消息来自 <标题>」，展开是汇报与分支，给 Claude 的部分不显示；`#local_…` 链接显示为普通文字。不跳转：消息里只有 Desktop 的 `local_…` id，换成 CLI 会话 id 同样要读下面的索引。手机端暂时借用「后台任务」提示显示标题。

### 数据在哪

父子关系只记在 Claude Desktop 的私有索引里：`~/Library/Application Support/Claude/claude-code-sessions/<账号>/<组织>/local_<id>.json`，每个 Desktop 会话一个文件。

- 子会话文件的 `spawnedFrom` 是 `{sessionId, taskId, title, sideSession, name}`，其中 `sessionId` 是父会话的 Desktop id（`local_…`）。
- 每个文件的 `cliSessionId` 是 Claude Code 的会话 id，即 `~/.claude/projects/` 下 transcript 的文件名。要把子会话挂到父会话下，先用子会话的 `spawnedFrom.sessionId` 找到父会话的文件，再取它的 `cliSessionId`。

本机当时一共 218 个文件，约 350 KB，其中 1 个带 `spawnedFrom`。

### transcript 里为什么连不起来

Meerkat 读的 Claude Code transcript 里没有父会话的 CLI id：

- 父会话 transcript 里有 `start_session` 的调用，输入里有 `title`、`name`、`use_worktree`、`branch_name`、`prompt`；结果是一段文本 `Started session "<title>" (session_id: local_…, name: …)`，给出的是子会话的 Desktop id，不是 CLI id。
- 子会话 transcript 的 `entrypoint` 是 `claude-desktop`；`custom-title` 与 `agent-name` 等于父会话给它取的标题；第一条 prompt 以 `Background (from the session that started this one):` 开头；用了 worktree 时 `cwd` 在 `.claude/worktrees/<name>-<后缀>`。这些都不指向具体的父会话。

不读索引的话，只能按「父会话 `start_session` 的标题与时间」和「子会话的标题与创建时间」去配对。同名任务或同时开出的多个任务会挂错父会话。

### 为什么暂不支持

- 这是 Claude Desktop 自己记录的数据，不属于 Claude Code 的 transcript 或运行登记文件（`~/.claude/sessions/<pid>.json`）。Meerkat 目前只读后两者，这与[外部会话来源开关设计](../archive/superpowers/specs/2026-10-29-session-source-filter-design.md)里「不读 Claude Desktop 自己的索引」的约定一致。
- 索引是私有布局，Claude Desktop 升级时可能不经通知就改变。
- 按标题和时间配对的结果不可靠，挂错比不挂更容易误导。

### 什么时候重新考虑

- Claude Code 在 transcript 或运行登记文件里写入父会话的 CLI id：直接读它即可，不需要读 Desktop 索引。
- 或者决定接受读 Desktop 私有索引：只读 `spawnedFrom.sessionId` 与 `cliSessionId` 两个字段，读不到或格式变了就保持平铺、不报错。
