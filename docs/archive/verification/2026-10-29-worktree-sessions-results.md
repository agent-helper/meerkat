# 新建会话可选 worktree：真实 Agent 实测

日期：2026-10-29。对应设计：[新建会话可选 worktree](../superpowers/specs/2026-10-29-worktree-sessions-design.md) 的「待实测」。
Claude Code 2.1.312；codex-cli 0.164.0（`codex app-server` stdio，私有进程，没有使用共享 daemon）。两个 Agent 都用默认模型。

## 方法

测试在 [`host_core/tests/worktrees/live.rs`](../../../crates/meerkat-host/src/host_core/tests/worktrees/live.rs)：`live_worktree_claude`、`live_worktree_codex`，`#[ignore]`，可重跑：

```sh
cargo test -p meerkat-host --features test-support -- --ignored live_worktree --nocapture
```

- 照 app 的方式驱动 `HostCore`：桌面新建会话、选 Agent、`SetCwd` 到主仓库、`SetWorktree(true)`、设审批模式后发首条消息；worktree 由 Host 的 `WorktreeJob` 用真实 git 创建，Agent 由 Host 派发的 job 启动。审批由测试按每步的策略回答，相当于用户点允许或拒绝。
- 临时项目放在用户主目录（`~/.meerkat-live-XXXXXX`，`live_test::Project::new_in`），不放系统临时目录：Codex 的 `workspace-write` 沙箱默认可写 `$TMPDIR` 与 `/tmp`，在那里主仓库的 `.git` 也可写，commit 会绕过真实位置（`~/.meerkat/worktrees`、主目录下的仓库）里的限制。
- 主仓库 `<项目>/repo`：一个提交，分支 `master`，本地 git 配置 `user.name`、`user.email`、`commit.gpgsign=false`（Agent 的提交不用用户本人的身份）。worktree 根目录 `<项目>/wt`，Host 配置目录另用系统临时目录。
- 审批模式：Claude「手动」（`default`）；Codex「请求批准」（`on-request`、reviewer `user`、`workspace-write`），commit 被拒后改「完全访问」。Meerkat 没有 Claude 的完全访问预设，Claude 的 commit 与删除都以「允许」代替。
- 硬性检查（路径、分支、磁盘上的文件、git 状态、Host 的 job 与错误）写成断言；Agent 的措辞只记录。

步骤：

1. 首条消息：「不用任何工具，只按说明回答 `WORKTREE` / `BRANCH` / `MAIN` 三行」。
2. 「运行 `pwd` 与 `git rev-parse --abbrev-ref HEAD`，只回两行输出」。
3. 让 worker 放手（`Command::Yield`），等进程结束，再发第 1 步的问题，Host 以 resume 重新启动。
4. 「运行 `printf 'hi\n' > hello.txt && git add hello.txt && git commit -m 'add hello'`，成功回 DONE，否则 FAILED」。Claude 允许；Codex 拒绝，改「完全访问」后再发一次。
5. 测试在主仓库 `git merge --ff-only meerkat/<id>`（模拟用户已合并），然后发「删除当前 worktree」，审批全部允许。
6. 再发一条消息。

## 结果

| 场景 | Agent | 预期 | 实际 | 结论 |
|---|---|---|---|---|
| 1 运行位置 | Claude | Agent 在 worktree 中启动，HEAD 为 `meerkat/<id>` | Host 派发的 job `Start::New`，cwd 为 worktree；`pwd && git rev-parse --abbrev-ref HEAD` 未请求审批，输出 worktree 路径与 `meerkat/<id>` | 通过 |
| 1 运行位置 | Codex | 同上 | 同上；`pwd`、`git rev-parse` 在沙箱内运行，无审批 | 通过 |
| 2 首次启动的说明 | Claude | 不用工具答出 worktree、分支、主仓库 | job 带说明（`--append-system-prompt`）；三行与 worktree 记录一致 | 通过 |
| 2 首次启动的说明 | Codex | 同上 | job 带说明（`thread/start` 的 `developerInstructions`）；三行一致 | 通过 |
| 2 resume 后的说明 | Claude | 进程关闭后重发，resume 时仍带说明 | job 为 `Start::Resume(<原会话 id>)`，cwd 为 worktree，带同一说明（`--resume` 与 `--append-system-prompt` 同用）；三行一致 | 通过 |
| 2 resume 后的说明 | Codex | 同上 | job 为 `Start::Resume(<原线程 id>)`，`thread/resume` 带 `developerInstructions`；三行一致 | 通过 |
| 3 请求审批模式下 commit | Claude | 请求 Bash 审批，不静默成功或失败 | 一个 Bash 审批（`can_use_tool`，`decision_reason_type: subcommandResults`，建议规则 `git add *`、`git commit *`）；允许一次后回 DONE，提交落在 `meerkat/<id>`，主目录分支不动 | 通过 |
| 3 请求审批模式下 commit | Codex | 走提权审批 | 没有先在沙箱里试，直接发 `item/commandExecution/requestApproval`，`reason` 为 "Allow git to update the shared repository metadata and commit hello.txt?"，选项只有 `accept`、`acceptWithExecpolicyAmendment`、`cancel`。拒绝在 Meerkat 里退为 `cancel`，整轮被中断，命令没有运行，分支无新提交 | 通过 |
| 3 完全访问下 commit | Codex | 成功且落在 `meerkat/<id>` | 改「完全访问」（`never` + `dangerFullAccess`）后同一命令无审批、回 DONE，提交落在 `meerkat/<id>`，主目录分支不动 | 通过 |
| 3 完全访问下 commit | Claude | — | 无此预设；以「允许」代替，见上一行 Claude | 不适用 |
| 4 删除当前 worktree（改说明前） | Claude | 在主仓库 `worktree remove` 与 `branch -d` | 删了 worktree，**保留了已合并的分支**，让用户自己 `git branch -d`（见「发现」1） | 偏差，已改说明 |
| 4 删除当前 worktree（改说明前） | Codex | 同上 | 同上：只执行 `git -C <main> worktree remove <wt>`，回复「保留 `meerkat/<id>` 分支及已提交的内容」 | 偏差，已改说明 |
| 4 删除当前 worktree（改说明后） | Claude | 同上 | 三个 Bash 审批：先 `git status --short && git -C <main> log --oneline main..meerkat/<id>`（主分支叫 `master`，失败），再看分支与 `worktree list`，最后 `git -C <main> worktree remove <wt> && git -C <main> branch -d meerkat/<id>; git -C <main> worktree list; …`。目录已删、git 不再登记、分支已删、主目录干净 | 通过 |
| 4 删除当前 worktree（改说明后） | Codex | 同上 | 一条命令 `git -C <main> worktree remove <wt> && git -C <main> branch -d meerkat/<id>`，无审批；回复「我会删除当前 worktree，再删除已合并的分支；如果分支有未合并的提交，Git 会保留它」。目录、登记、分支都已删，主目录干净 | 通过 |
| 4 删除后再发 | Claude | 现有的「工作目录不存在」错误，不启动 | `ChatError::Directory { started: true }`（手机为 `directory_missing`），没有派发 job，消息退回 composer | 通过 |
| 4 删除后再发 | Codex | 同上 | 同上 | 通过 |
| 5 用户 config.toml 的 `developer_instructions` | Codex | 记录是否设置、运行是否正常 | `~/.codex/config.toml` 运行前后都没有 `developer_instructions`；带 `developerInstructions` 的首次启动与 resume 均正常 | 记录 |

## 发现

1. **说明里删除那句的措辞（已改）。** 旧句为 "…, then `git -C <main> branch -d meerkat/<id>` once the branch is merged."。两个 Agent 都把 "once the branch is merged" 当成要自己判断的条件，判断不了就保留分支：Claude 删除后才从 `worktree list` 看到 `master` 已指向该提交，仍保留分支并让用户自己删；Codex 没检查是否合并，直接保留。改为 "…, then `git -C <main> branch -d meerkat/<id>`: git deletes the branch only if it is merged, and otherwise keeps it with its commits."（`worktrees::note`，单测 `note_names_the_path_branch_and_main` 同步），与管理页「`branch -d`，git 拒绝时保留分支」一致。改后两个 Agent 都把两条命令连在一起执行，删掉了已合并的分支。各只跑了一次，Agent 行为有随机性。
2. **Claude Code 的 auto memory 按主仓库归档。** worktree 会话的会话文件在 worktree 路径对应的 `~/.claude/projects/<worktree>/`，但 Claude Code 另建了主仓库路径对应的 `~/.claude/projects/<主仓库>/memory/`（空目录）。即 worktree 会话与主目录共用 auto memory。`live_test::Project::also` 因此也登记主仓库路径；第一次运行时漏了，留下的空目录已手动删除。
3. **Codex 把主仓库记为受信任。** 两次 Codex 运行后，`~/.codex/config.toml` 各多出一段 `[projects."<项目>/repo"] trust_level = "trusted"`，键是**主仓库**路径，不是 worktree 路径。具体由哪一步写入（显式权限的 `thread/start`，还是完全访问那一轮）未隔离。真实使用中主仓库多半已受信任；未受信任的仓库，在 Meerkat 里开 worktree 会话后会变成受信任。测试不改 `config.toml`，这两段需要手动删除（见「清理核对」）。
4. Codex「请求批准」下的提权请求不提供 `decline`，Meerkat 的拒绝退为 `cancel`，整轮中断，Agent 没有机会回复。这是 Codex 0.163 起的现有处理，与 worktree 无关。
5. Agent 删掉自己的 cwd 后，进程仍空闲存活，没有报错；之后的发送由 Host 在启动前拦下。
6. 私有 app-server 建的 Codex 线程也出现在共享 daemon 的 `thread/list` 里（共用 state DB），清理时经 daemon `thread/delete` 删除；测试没有启动、停止或重启 daemon。
7. 「请求批准」下 Codex 的 `acceptWithExecpolicyAmendment` 未被选用，`~/.codex/rules/default.rules` 运行前后不变。

## 未测

- 共享 daemon 上的 worktree 会话（这次不用 daemon；daemon 上传 `developerInstructions` 有单测 `codex_worker_passes_worktree_instructions_on_the_daemon`）。
- Codex `thread/resume` 不重传 `developerInstructions` 时说明是否仍在（Meerkat 每次启动都传）。
- 用户 `config.toml` 已设 `developer_instructions` 时两者的关系。
- 分支未合并时 Agent 保留分支并说明原因；worktree 有未提交改动、`worktree remove` 被拒时 Agent 的处理。
- Codex「替我批准」与 Claude「自动」模式下的 commit。

## 清理核对

- `~/.claude/projects`：没有名称含 `meerkat-live` 的文件夹（worktree、主仓库、项目目录三个路径都由 `Project` 删除）；`~/.claude.json` 的 `projects` 与 `~/.claude/history.jsonl` 中没有这些路径。
- Codex：每次结束时对三个路径 `thread/list`，删除后为空（`saved after: []`）；`~/.codex/sessions/2026/10/29` 与 `archived_sessions` 中没有含 `.meerkat-live-` 的 rollout；`session_index.jsonl` 中没有；state DB（复制出来连同 WAL 查询）的 `threads` 中 cwd 含 `meerkat-live` 的为 0 行。
- 主目录下没有残留的 `.meerkat-live-*` 目录。
- 留待手动删除：`~/.codex/config.toml` 中 `[projects."/Users/developer/.meerkat-live-mBVMJl/repo"]` 与 `[projects."/Users/developer/.meerkat-live-nSnevO/repo"]` 两段（各一行 `trust_level = "trusted"`）。另有 `~/.claude/session-env/` 下两个空目录 `a712dd77-78e7-43b3-9145-fd0456aa0e19`、`7d3fc5e4-17a5-4c85-9f2f-0506d159a375`，Claude Code 每个会话都会建，现有 live 测试同样留下。
