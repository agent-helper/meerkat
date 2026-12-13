# 新建会话可选 worktree 设计

日期：2026-10-29。状态：设计已确认，已实施。依赖已实施的 [Meerkat 项目列表](2026-10-29-meerkat-projects-design.md)。

## 背景

同一项目里同时跑几个 Agent 时，它们共用一个工作目录，改动会互相覆盖。ChatGPT App（Codex）新建会话时可以选在 worktree 里运行；Claude 移动端做不到，因为 `claude rc` 的进程在启动时就定死了 cwd。Meerkat 的 Host 为每个会话单独启动 Agent 进程，桌面与手机新建会话都经过 Host，所以每次新建都能选。

现状：

- 新建会话：桌面 `HostCommand::NewConversation` / `NewConversationIn(cwd)` → `AgentChat::open_new`（复用未发送的会话）；手机 `control` 的 `create`（带 `project` 与首条消息，`project` 不在项目列表里时拒绝为 `project_unavailable`）。Agent 直接在项目目录启动。
- 项目来自 Host 自己的项目列表 `projects.json`（见 [Meerkat 项目列表](2026-10-29-meerkat-projects-design.md)，已实施）。会话归属由 `projects::owner` 一个函数决定：`…/worktrees/<id>/<名称>` 并入列表里唯一同名的项目，其余按路径前缀归最深的项目，都不匹配的归「未关联项目」。桌面侧栏（`desktop/src/session_list.rs::groups`）与手机 catalog（`remote/catalog.rs`）都经 `projects::group_by_list` 调用它。归属先于「目录是否存在」判断。
- 新建会话的项目选择：手机严格等于列表（`listed_project_choices`，去掉目录已删除的项目）；桌面 `project_choices` 在列表之外，当前会话所在目录不在列表里时临时显示在最前面。
- Agent 自己的 worktree（2026-10-29，codex-cli 0.164.0、Claude Code 2.1.312）：
  - Codex CLI 有 managed worktree：`codex --worktree`、TUI 的 `/worktree`，位于 `$CODEX_HOME/worktrees/<桶>/<仓库名>`，detached HEAD，所属会话记在 git 元数据的 `codex-thread.json`；Codex App 默认保留最近 15 个并自动清理。但 Meerkat 使用的 `codex app-server`（含实验接口）没有任何 worktree 方法或参数。
  - Claude 有 `claude -w`（`<repo>/.claude/worktrees/<名称>`），与 Meerkat 使用的 `-p` + stream-json 组合未验证。

## 已确认的决定

1. worktree 由 Meerkat（Host）统一创建，Claude 与 Codex 行为一致，不使用各 Agent 的原生 worktree。
2. 交互照 ChatGPT App：新建会话时选「本地 / Worktree」，不额外打扰。
3. 会话统一管理：worktree 会话在桌面侧栏与手机里显示在原项目下，不成为单独的项目。
4. Meerkat 不合并，也不自动删除 worktree。提交、合并回主分支、删除 worktree 由用户在对话里让 Agent 做；也可以在管理页里手动删除。
7. 本期在桌面 Settings 里做 worktree 管理页（列表 + 删除），参照 Codex App 设置页的「Managed worktrees」。建了但没用过的 worktree（例如 Agent 一直没启动成功，用户改选了本地）不自动清理，留在列表里由用户删除。
8. worktree 记录放在 Host 的配置目录里（`worktrees.json`）。
5. Host 启动 Agent 时用**英文**告诉它所在的 worktree、分支、主仓库以及删除方法，使「删除当前 worktree」没有歧义。
6. 每个 worktree 是被跟踪文件的完整 checkout，`.git` 历史与主仓库共用；被 ignore 的构建产物（如 Rust 的 `target/`）在各 worktree 里重新生成。这是 worktree 本身的代价，功能不做共享或复制。

## 目标、非目标与反目标

**目标**

- 桌面与 iOS 新建会话时可选在新的 git worktree 中运行，Claude 与 Codex 都支持。
- 创建过程不阻塞 Host 线程，失败显式展示。
- worktree 会话并入原项目显示；会话里能看出它在 worktree 中及其分支。
- 桌面能看到 Meerkat 建的全部 worktree，并手动删除。

**非目标（本期不做）**

- Fork 到新 worktree；把已有会话移进或移出 worktree（Codex App 的 Handoff）。
- `.worktreeinclude` 或复制被 ignore 的文件；带上主目录未提交的改动。
- Codex 设置页的其余选项：自动删除旧 worktree、保留数量、删除前快照、worktree 根目录设置、创建前 fetch 上游。
- 删除会话时连带删除 worktree；手机端的 worktree 管理。
- 与 Codex App、`codex /worktree`、`claude -w` 建的 worktree 互认（不写 `codex-thread.json`）。
- Codex App、`claude -w` 建的 worktree 按 `.git` 文件精确归并。它们沿用 `projects::owner` 按名称并入的规则，两个漏洞（项目列表里有同名项目、原项目不在项目列表里）留待以后。Meerkat 自己的 worktree 用 worktree 记录精确归并（见「侧栏与项目」）。
- 合并按钮、diff 视图。

**反目标（出现即算失败，即使测试通过）**

- 选了 Worktree，Agent 却在主目录运行（创建失败时悄悄退回本地）。
- 没有用户的明确操作，Meerkat 就删除、改写 worktree 或分支，或替用户合并。
- 管理页删除时丢掉未提交的改动或未合并的提交而用户不知情。
- 删除一个 git 不认得的目录（只删 git 登记过的 worktree）。
- git 操作卡住 Host 线程，手机请求或桌面快照停止更新。
- 点了新建但没发送，留下空 worktree。
- worktree 会话在侧栏或手机里显示成单独的项目。

## 流程

1. 新建会话（桌面 `NewConversation*`，手机 `create`）。项目 cwd 位于 git 仓库内时，提供「本地 / Worktree」选择，默认本地。
2. 选了 Worktree 的未发送会话，在**首条消息发出时**创建 worktree（手机的 `create` 本来就带首条消息）。创建期间会话显示「正在创建 worktree…」，首条消息保持待发。
3. 创建成功：会话 cwd 改为 worktree 内对应的目录，再启动 Agent，首条消息照常发出。
4. 创建失败：会话显示错误（附 git 原文），首条消息不发送。不退回本地。桌面可改选本地后重发；手机上该会话停在错误状态，用户另建会话。
   worktree 已建好、但 Agent 启动失败时（缺 runtime、daemon 连不上等）：与现有启动失败一样，会话已算开始，首条消息留在会话里，cwd 已是 worktree，之后重发就在这个 worktree 里，不再新建。它在拿到原生会话 id 之前，在管理页里标为「未使用」。
5. 之后它就是普通会话：resume、空闲关闭进程照常。Fork 出的会话继承同一 cwd，即共用这个 worktree（现有行为，不改）。
6. 从 worktree 会话所在的项目再新建会话，项目指主仓库（`<main>/<sub>`），不是这个 worktree：选本地就在主目录运行，选 Worktree 从主目录的 HEAD 拉新分支。

## 创建 worktree

- **主仓库**：`git -C <项目 cwd> rev-parse --show-toplevel`。项目 cwd 是仓库子目录时，记下相对路径 `<sub>`。
- **位置**：`~/.meerkat/worktrees/<id>/<仓库目录名>`，`<id>` 为 4 位小写十六进制，目录已存在则重取。会话 cwd 为 `<位置>/<sub>`。不放在 `~/Library/Application Support/Meerkat`：路径带空格，Agent 拼 shell 命令容易出错。Windows 对应 `%USERPROFILE%\.meerkat\worktrees\…`，尚未验证。
- **分支**：`git -C <主仓库> worktree add -b meerkat/<id> <位置> HEAD`，从主目录当前 HEAD 拉新分支。不用 Codex 的 detached HEAD：用户会让 Agent 提交再合并，提交落在分支上，删除 worktree 后也不会成为悬空对象。分支名已存在时重取 `<id>`。
- **worktree 记录**：Host 数据目录下的 `worktrees.json`（与 `session-marks.json` 同目录、同样原子保存，`--config-dir` 时随之隔离）。每条记录：`id`、worktree 绝对路径、主仓库绝对路径、`<sub>`、分支、创建时间、状态（`creating` / `ready` / `removed`）、所属会话（拿到原生 id 后写入 provider 与 session id；没有所属会话即「未使用」）。
  - `git worktree add` 之前先写 `creating`，成功后改为 `ready`。App 中途退出留下的 `creating` 记录因此可识别。
  - worktree 被删除（Agent 删或在管理页删）后记录仍保留，历史会话靠它归回原项目。只有在管理页删除一个从未使用、没有所属会话的 worktree 时，才连记录一起删。
  - Host 判定「Meerkat 的 worktree」、把 cwd 映射回 `<main>/<sub>`、生成英文说明都查这份记录（启动时载入内存，按路径前缀匹配）。
  - 记录存绝对路径，以后 worktree 根目录做成设置项时旧记录不受影响。
- 主目录未提交的改动、被 ignore 的文件都不带过去。
- `git` 使用 Host 为 Agent 准备的同一份登录环境（`runtime::login_env`）查找与运行；找不到 `git` 时显式报错。
- 在 Host 线程之外执行，结果作为事件回到 Host。
- worktree 根目录由 Host 构造时传入（默认 `~/.meerkat/worktrees`），测试与原生验证（`--config-dir`）可指向临时目录。

## 告知 Agent（英文）

Host 每次为 worktree 会话启动 Agent 进程（包括 resume）时附加一段英文说明：Claude 用 `--append-system-prompt`，Codex 用 `thread/start` 的 `developerInstructions`（`thread/resume` 是否需要重传、是否已随线程保存，实现时验证）。内容大致如下，措辞由实现定：

```text
This session runs in a git worktree at <worktree>, on branch meerkat/<id>, created from the repository at <main>.
Commit your work on this branch. To bring it into the main checkout, run git there (git -C <main> ...).
To delete this worktree, run `git -C <main> worktree remove <worktree>`, then `git -C <main> branch -d meerkat/<id>`: git deletes the branch only if it is merged, and otherwise keeps it with its commits.
Deleting the worktree removes this session's working directory; the session cannot continue afterwards.
```

- 「Meerkat 的 worktree」的判定：会话 cwd 落在某条 worktree 记录的路径之下。`<main>`、分支取自记录，因此重启后从历史会话 resume 也适用。
- worktree 已不存在时不附加：现有的「工作目录不存在」检查已经阻止启动。

## 权限

worktree 会话与本地会话权限相同，不额外放开任何目录。

- **Codex**：workspace-write 沙箱在普通 checkout 里也把 `.git` 设为只读，本地会话 commit 本来就要走提权审批；worktree 里同样如此（Codex 会顺着 `.git` 文件保护该 worktree 的 gitdir）。2026-10-29 用 codex-cli 0.164.0 的 `codex sandbox` 实测：即使把 `<main>/.git` 加进 `writable_roots` 也无效，而真要放开就等于让 worktree 会话可写主仓库的 `hooks`、`config`，比本地会话权限更大。Ask / AutoReview 模式下 commit 照常请求审批，FullAccess 下没有限制。
- **Claude**：git 命令走 Bash 审批，按现有审批模式处理。

## 侧栏与项目

`~/.meerkat/worktrees/<id>/<仓库名>` 不在任何项目路径之下。`projects::owner` 只靠名称并入时，同名项目、主仓库子目录（`…/<仓库名>/<sub>` 的最后一级是 `<sub>`）都会失败，落进「未关联项目」。

因此 Meerkat worktree 的 cwd 先按 worktree 记录映射回 `<main>/<sub>`（查内存中的记录，不读磁盘），再走 `projects::owner` 的前缀规则。[Meerkat 项目列表](2026-10-29-meerkat-projects-design.md)的「会话归属」第 1 步已为此预留位置。用到映射的地方：

- `projects::owner`，经 `group_by_list` 覆盖桌面侧栏、手机 catalog 与 `listed_project_choices` 的排序。`owner` 现在是只看 `(cwd, projects)` 的纯函数，记录怎么传进去由实现定。
- 桌面 `project_choices` 的临时项：当前会话在 worktree 中时，用映射后的目录判断「是否已在列表里」，worktree 路径不作为单独的项目选项出现。
- `HostCommand::NewConversation` 取当前会话（或选中的历史会话）的 cwd 时。

记录在 worktree 被删除后仍保留，加上「归属先于目录是否存在判断」，被 Agent 删掉 worktree 的历史会话仍归在原项目下。主仓库目录不在项目列表里时，worktree 会话和该目录的本地会话一样归「未关联项目」。其他来源的 `…/worktrees/<id>/<名称>` 沿用 `owner` 现有的按名称并入。会话自己的 cwd 不改，Agent 仍在 worktree 中运行。

## Host 状态与命令

沿用审批模式、模型选择的做法（见[模型切换](2026-10-26-model-switch-design.md)）：

- 未发送的会话增加「运行位置」选择：本地 / Worktree。`open_new` 复用未发送的会话时重置为本地；worktree 创建失败的会话例外：新的 cwd 仍在 git 仓库内时保留 Worktree 与失败原因，免得退回的首条消息被悄悄发到主目录。新增一条 `HostCommand` 设置它（命名由实现定）。
- 会话的 worktree 状态：无 / 创建中 / 就绪（worktree 根目录、分支、主仓库）/ 失败（错误原文），进入 `HostView` 快照。就绪状态由 cwd 与 worktree 记录推断，因此重启后、从历史打开的会话也有。
- 「项目是否在 git 仓库内」：Host 从项目 cwd 向上查找 `.git`（目录或文件），只读磁盘、不运行 git。未发送会话的快照与手机 `options.projects` 都带这个标志（iOS 新建会话读的是 `options`，不是 catalog）。

## 桌面界面

- 未发送会话的 composer 底部，在审批方式、模型按钮旁加「本地 / Worktree」切换（图标 + 文字）。项目不在 git 仓库内或无项目时不显示。
- 创建中：输入框上方一行「正在创建 worktree…」；失败时在同一位置显示错误文字（与审批模式、模型的错误展示一致）。
- 在 Meerkat worktree 中的会话：会话内容顶部的 header（`transcript::header`，始终可见）在标题下显示 worktree 图标与分支名。

## 管理页（桌面 Settings）

Settings 新增「Worktrees」一页，只管 Meerkat 建的 worktree（即 `worktrees.json` 里的记录）。

- **列表**：只列目录仍存在的 worktree，以及 `creating` 状态的残留。被删除的记录不显示（仍保留在文件里用于归属）。每行：项目名（主仓库目录名）、分支、所属会话标题（没有时显示「未使用」，`creating` 残留显示「创建未完成」）、创建时间。点所属会话可打开它。
- **刷新**：打开这一页时 Host 在线程外检查一次各记录的目录是否存在，另有一个手动刷新按钮。不轮询。
- **删除**：先弹确认。Host 在线程外执行：
  1. 所属会话有正在执行的轮次或待审批时，不允许删除，说明原因。有空闲的 Agent 进程时，先关闭它，与空闲关闭的做法相同。
  2. `git -C <main> worktree remove <path>`，不加 `--force`。git 因为未提交或未跟踪的改动拒绝时，显示 git 原文，并提供「仍然删除」（`--force`），需要再确认一次。
  3. `git -C <main> branch -d meerkat/<id>`。分支未合并、git 拒绝时保留分支，并提示「分支 meerkat/<id> 有未合并的提交，已保留」。不用 `-D`。
  4. 只删 git 登记过的 worktree。git 不认得这个目录时（例如 `creating` 残留里 `worktree add` 没执行完），先 `git worktree prune`；目录仍在就报错，并给出路径让用户手动处理，不直接删除目录。
  5. 成功后记录标为已删除；从未使用、没有所属会话的记录直接从 `worktrees.json` 移除。
- 列表为空时显示「尚无 worktree」。
- 文案中英双语，与现有风格一致。
- `HostView` 提供这份列表与每项的删除状态（进行中 / 失败原文），新增删除与刷新的 `HostCommand`，命名由实现定。

## 手机协议（control 增量）

内部开发阶段 Host 与 iOS 同步修改，直接加字段，不加版本号。

- `options.projects[]` 增加 `git: bool`。
- `create` 增加可选 `worktree: bool`，缺省为 false。
  - 同步拒绝只有 `not_a_git_repository`（项目不在 git 仓库内，查 `.git` 即可判定，不运行 git）。
  - 其余沿用 `create` 现有语义：排上队即回 `accepted`，回执照常进 `remote_receipts`，同一 mutation id 重试不会再建会话或 worktree。`git worktree add` 在回执之后执行，不受 6 秒 control 超时限制。
  - 创建失败不是拒绝码，而是会话快照里的错误：`worktree.error` 为 `{code:"worktree_failed", message}`（message 为 git 原文），首条消息不发送。
- conversation 快照增加 `worktree: {state, branch, path, error}`（`state` 为 `creating` / `ready` / `failed`），不在 Meerkat worktree 中时为 null。
- 同步更新 `crates/meerkat-host/src/protocol/` 的 README 与 JSON Schema，以及 [iOS 会话控制](../../../architecture/ios-session-control.md)。

## iOS

- `SessionComposerSheet`：项目 `git` 为真时增加一行「运行位置：本地 / Worktree」，随 `create.worktree` 发出，默认本地。
- 会话页顶部的标题菜单在有 `worktree` 时显示分支。
- `creating` 时会话页显示「正在创建 worktree…」；`failed` 时显示错误文字，用户另建会话。`not_a_git_repository` 按 `create` 现有的拒绝展示。

## 实现顺序

1. Host：git 仓库判定、worktree 创建（Host 线程外执行）与 `worktrees.json` 记录、未发送会话的选择与 worktree 状态、启动时的 cwd 与英文说明。集成测试放 `crates/meerkat-host/tests/`，使用临时 git 仓库与 fake runtime。
2. worktree cwd 映射回 `<main>/<sub>`：`projects::owner`（桌面侧栏、catalog、`listed_project_choices` 共用）、桌面 `project_choices` 的临时项、`NewConversation`。
3. 桌面 composer 切换、状态与标题区标识；Settings 的 worktree 管理页。
4. control 协议、Schema、文档。
5. iOS。

## 待实测

2026-10-29 已用真实 Agent 实测（Claude Code 2.1.312、codex-cli 0.164.0 私有 app-server），结果见 [worktree 会话实测](../../verification/2026-10-29-worktree-sessions-results.md)：

- Codex：`thread/resume` 时重传的 `developerInstructions` 生效；在 worktree 中 commit 与 `codex sandbox` 实测一致，「请求批准」下直接请求提权，「完全访问」下无审批、提交落在 `meerkat/<id>`。daemon 共享会话上的表现未测。
- Claude：`--append-system-prompt` 与 `--resume` 同用正常；commit 走 Bash 审批。
- 「删除当前 worktree」：说明原为「…`branch -d` once the branch is merged」，两个 Agent 都只删 worktree、保留已合并的分支；改为上文「告知 Agent」的写法后，两者都在主仓库删掉 worktree 与已合并分支。删除后再发送，会话报现有的「工作目录不存在」，不启动 Agent。
- 另见实测记录的「发现」：Claude Code 的 auto memory 按主仓库归档；Codex 会在 `config.toml` 把主仓库记为受信任。

## 设计中由 Claude 决定的事项

以下是讨论中用户没有明确表态、由 Claude 选定的，可推翻：

- 桌面与 iOS 本期一起做，顺序 Host → 桌面 → iOS。
- 默认本地，不记住上次的选择。
- 位置 `~/.meerkat/worktrees/<id>/<仓库名>`。
- 新分支 `meerkat/<id>`，不用 detached HEAD。
- 不带主目录未提交的改动。
- 首条消息发出时才创建 worktree。
- 只有 Meerkat 建的 worktree 显示标识、附加英文说明。
- 用 Host 数据目录下的 `worktrees.json` 记录 worktree（用户提议放在 Host 配置文件里，具体字段由 Claude 定），在 `projects::owner` 的前缀规则之前把 worktree cwd 映射回主仓库，供分组、catalog、项目选择、新建会话使用。
- 从 worktree 会话的项目新建会话时，项目指主仓库。
- worktree 会话权限与本地会话相同，不为 commit 放开主仓库 `.git`。
- 手机 `create` 只同步拒绝 `not_a_git_repository`；git 创建失败作为会话快照里的错误，该会话不能改选本地重发，用户另建会话。
- 管理页只在桌面，放在 Settings 里；只列目录仍存在的 worktree 与 `creating` 残留。
- 删除不加 `--force`，git 拒绝时再确认一次才强制；分支只用 `-d`，未合并时保留。
- 所属会话正在执行或待审批时不能删除；空闲进程先关闭。
- Agent 启动失败时会话已算开始，worktree 留作它的 cwd，重发时复用。
