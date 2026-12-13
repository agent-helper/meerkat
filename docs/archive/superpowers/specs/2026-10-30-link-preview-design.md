# 正文链接：文件预览面板与链接判定

日期：2026-10-30。状态：已实现（2026-10-30）。涉及：`crates/meerkat-host`、`desktop`；不改 iOS、relay，不改 `/v1` 协议。

## 背景

Claude desktop 里，回复正文中的文件链接（如 `[2026-10-30-protocol-protobuf-design.md](docs/superpowers/specs/2026-10-30-protocol-protobuf-design.md)`）点击后在右侧展开文件预览，Markdown 渲染显示，可切源码。用户希望 meerkat 也能这样。

现状（`crates/meerkat-host/src/markdown.rs`，pulldown-cmark 0.13，开了 tables、strikethrough、tasklists、GFM alert）：

| 写法 | 现在的表现 |
|---|---|
| `[文字](https://…)`、`http`、`mailto:`；引用式 `[文字][ref]`；`<https://…>` | 可点，系统默认浏览器 / 邮件打开 |
| 相对路径 `[x.md](docs/x.md)`（Claude 最常用） | 链接样式 + 悬停提示，点击无反应 |
| 带行号 `[…](src/a.rs:42)`、`#L42`、`#L42-L51` | 同上 |
| 绝对路径 `[app.py](/abs/path/app.py:12)`（Codex 系统提示词要求的格式） | 同上 |
| `file:///…`、`#anchor`、其他 scheme | 同上 |
| `<user@example.com>` | 同上：pulldown-cmark 给的目标不带 `mailto:`，被 `openable()` 拦下（bug） |
| 正文裸网址 `https://…`、`www.…` | 不识别为链接 |
| 纯文本 / 行内代码 `src/a.rs:42` | 不识别为链接 |
| 图片 `![alt](…)` | 显示为 `[image: alt]` 文字 |

点击只放行 `http://`、`https://`、`mailto:`（`desktop/src/chat_ui/markdown.rs` `openable()`）。

右侧已有面板（`state::Panel`：`Files` 显示一轮的 diff，`Agents` 显示后台 Agent，见[运行详情设计](2026-10-27-desktop-run-details-design.md)），文件预览作为它的第三种内容。

## 目标

1. 正文里指向文件的链接可点，点后在右侧面板预览：Markdown 渲染、代码着色带行号；带行号的滚到该行并高亮。
2. 面板内可一键在代码编辑器中打开该文件（带行号时跳到该行）。
3. 文件由 Host 读取，desktop 只发命令、收结果。这是为分层后远程客户端读取扫清技术障碍；是否向远程开放是以后的决策。
4. 网页链接加一个纯判定：指向本机回环、局域网还是公网，以及几种可疑特征。本次只计算、有测试，不接 UI。
5. 修复 `<user@example.com>` 点击无反应。

## 非目标

- 不做内置浏览器 / WebView（AGENTS.md：无 WebView）。网页链接一律交给系统默认浏览器。
- 不做外部链接的安全提示弹窗。
- 不识别正文裸网址、`www.…`，也不识别纯文本 / 行内代码里的 `path:line`：用户可自行复制。
- 不预览图片，不渲染 HTML。
- 不监听文件变化，不自动刷新。
- 不改 iOS，不给 `/v1` 加读文件接口（协议正在改 protobuf，见[协议设计](2026-10-30-protocol-protobuf-design.md)）。
- 不处理「链接指向 Host 本机、客户端却不在本机」：那是客户端结合自身连接方式的判定，留待远程 Host 落地后处理。已记入功能路线图 [RM-001](../../../roadmap.md#rm-001)（端口转发）。
- Host 读文件不设路径范围限制（本次只有进程内的 desktop 会用）。

## 反目标（能跑也算失败）

- 点链接时 UI 线程读盘、解析或着色，大文件卡住窗口。
- 长文件每帧对全部行排版。
- 为预览引入轮询或定时唤醒。
- 用户已点了别的链接，先前那次读取的结果晚到，覆盖了当前预览。
- 网页、`mailto:` 链接的现有行为变了；或 `vscode://`、`codex://` 这类其他 scheme 被当成文件。
- desktop 绕过 Host 自己读文件。
- 预览面板的按钮启动了可执行文件、`.command` 脚本、`.app` 或安装包。

## 用户已定的

1. 不做内置浏览器；网页走默认浏览器；暂不做安全提示，但要有判定能力。
2. 「本机地址 + 客户端非本机」由客户端判定，现在不做。
3. 裸网址识别不做。
4. 文件链接（含带行号的代码链接）默认在右侧面板打开；面板内提供「在编辑器打开」作二次跳转。
5. 文件读取放在 Host。读取范围不设限，开放与否以后决策。

## 做法

### 一、链接分类（Host，纯函数）

在 `meerkat-host` 新增一个纯模块（名字避开已有的 `link.rs`，那是 `link.sock` 接收器），给出：

**目标分类**，输入是链接目标原文：

- `http://`、`https://`（不分大小写）→ 网页。
- `mailto:` → 邮件。
- `file://` URL、绝对路径（`/…`；Windows 盘符 `C:\…`、`C:/…`）、`~/…`、不带 scheme 的相对路径 → 文件。
- `#…` 纯锚点、其他 scheme（`vscode:`、`codex:`、`app:` 等）→ 其他：保持现状，只有悬停提示。

文件目标再拆出**行号**，支持 `:42`、`:42:5`、`:42-51`、`#L42`、`#L42-L51`、`#L42C5`；`%XX` 转义先解码。Claude 正文里偶尔出现 `[x](crate::state::ImageJob)`、`Self::reread` 这类非路径目标：实现时按 scheme 形状归为「其他」，点击无动作（原设想是归为文件、显示找不到文件）。

**网页可达范围**（目标 4，本次不接 UI）：

- 本机回环：`localhost`、`*.localhost`、`127.0.0.0/8`、`::1`。
- 局域网：`10/8`、`172.16/12`、`192.168/16`、`169.254/16`、`fc00::/7`、`fe80::/10`、`*.local`。
- 公网：其余。

**可疑特征**（同样只计算）：主机名含 punycode（`xn--`）；公网裸 IP；链接文字本身像网址或域名，但与目标主机不一致（如 `[github.com/foo](https://evil.example)`）。最后一条需要链接文字，接口要能接收它。

### 二、Markdown 解析

- `LinkType::Email` 的目标补 `mailto:` 前缀（目标 5）。
- 其余解析不变。分类在解析时做、存进 `Span`，还是点击时现算，留给实现者。

### 三、Host 读文件

新增一对请求 / 回复，参照 `HostCommand::WantModels` → `Input::ModelsRead` 的写法，在 Host 的工作线程外读：

- `HostCommand` 读文件：带请求 id、链接目标原文、解析相对路径用的基准目录。由 Host 解析路径，不由 desktop 拼好再发，因为分层后 Host 和客户端可能不在同一种操作系统上。
- Host 解析：`~` 展开为 Host 用户目录；相对路径接基准目录；先按去掉行号后缀的路径找，找不到再按原文找（文件名里本身带 `:` 的情况）。
- 读取结果作为 `HostEvent` 回给 desktop，带同一请求 id。结果是以下之一：
  - **Markdown**（`.md`、`.markdown`）：原文 + 已解析的 blocks。
  - **代码 / 文本**：原文 + `highlight` 着色结果。语言按扩展名取（`highlight` 已接受 `rs`、`py`、`ts` 等扩展名作语言名）；`Dockerfile`、`Makefile` 按文件名；未知扩展名按纯文本。
  - **图片**：只报类型，不读内容。
  - **目录**、**二进制**（前 8 KiB 含 NUL）、**不存在**、**无权限 / 其他错误**：各自说明。
  - 文本按 UTF-8 宽松解码。
- 解析与着色都在 Host 侧完成，desktop 拿到即可画；这与正文消息现在的做法一致（`agent_history.rs` `body()`）。分层后远程协议按 protobuf 设计「Markdown 传原文、客户端解析」，那是协议层的事，这次不管。
- 结果里带上解析出的绝对路径和行号区间，供面板标题与「在编辑器打开」使用。

### 四、desktop：点击

- `chat_ui/markdown.rs` 点击链接时：网页、邮件照旧 `open_url`；文件链接通过 `Cx.action` 发一个预览动作，带目标原文和基准目录；其他保持只有悬停提示。悬停时文件链接同样显示手形光标和目标。
- 正文链接的基准目录是当前会话的 cwd（`progress::cwd`，已覆盖 meerkat 自己的会话和只读查看的历史会话）；cwd 为空时，相对路径的预览显示「找不到文件」。
- 所有用 `markdown::blocks` 渲染的地方（回复正文、计划卡片等）都走同一套点击逻辑。

### 五、desktop：面板

`Panel` 新增预览变体，状态由 State/Action 管理：

- 点链接 → 面板切到预览、状态为「读取中」，发出 Host 命令。收到对应请求 id 的结果才填入；id 不符的结果丢弃。
- 再次点同一链接 = 重新读取（这是刷新的唯一途径），不切换开关。与 `Files` 的「再点关闭」不同，因为预览需要一个刷新入口。
- **标题行**：文件名，下方是相对 cwd 的路径（`progress::shown_path`）；右侧依次是返回（有历史时）、渲染 / 源码切换（仅 Markdown）、在编辑器打开、关闭。
- **Markdown**：默认渲染，复用 `chat_ui::markdown::blocks`；可切到源码。源码视图**折行**（文档常是一段一整行，面板只有 360–640 px）。链接带行号时直接以源码显示并定位。预览里的相对链接以**该文件所在目录**为基准，点了在面板内切换，原文件压入返回栈；`x.md#section` 去掉 fragment 打开文件顶部；网页链接照旧走浏览器。
- **大 Markdown**：`blocks()` 不做视口裁剪，每帧排版全部 block（消息列表的视口裁剪也未实现）。所以只有不超过 128 KiB 的 Markdown 提供渲染视图与折行源码；更大的按代码视图显示（不折行、只排版可见行），顶部说明「文件较大，以源码显示」。
- **代码 / 文本**：带行号，着色，**不折行**、横向滚动，只排版可见行（照抄 diff 面板 `ScrollArea::both` + `show_rows`）。有行号时滚到该行，所在行或区间加底色高亮。单行超长（压缩文件）按字符截断该行。
- **截断**：文件超过 1 MiB 只读前 1 MiB（截在行边界），顶部提示已截断；行号落在截断之外时提示一句。
- **图片、目录、二进制**：一句说明，加一个按钮。图片（按扩展名识别）「用默认应用打开」；目录、二进制「在 Finder 中显示」，即在 Finder 里**选中**它（`NSWorkspace activateFileViewerSelectingURLs`；Windows 为 `explorer /select,`，尚未验证），不打开它。不能复用 `system::open_folder`：它走 `openURL`，对 `.app` 会直接启动、对 `.xcodeproj` 这类包目录会打开关联应用，还会先 `create_dir_all`。链接来自 Agent 输出，可能被注入操控，预览面板的任何按钮都不能运行或安装文件。
- **不存在 / 读取失败**：说明原因，并显示解析出的完整路径，便于判断是路径写错还是 cwd 不对。
- 关闭、Escape、窄窗口覆盖消息区：与现有面板一致。宽度沿用 `panel::width()`。

### 六、在编辑器打开

- 编辑器选择复用 `system.rs` 的 `EDITORS` 顺序（VS Code → Cursor → Zed → Sublime → TextEdit），在后台线程打开，参照代码块「在编辑器打开」（`take_editor_opens`）的写法。
- 有行号时按编辑器支持的方式跳行。VS Code、Cursor 调用 app 内自带的命令行工具（`Contents/Resources/app/bin/code`、`…/cursor`）`--goto <path>:<line>`。不用 `vscode://file` URL：VS Code 每次打开这种链接都会先弹确认框（`security.promptForLocalFileProtocolHandling`）。其他编辑器只打开文件。
- Windows 上现在用 notepad 打开代码片段，跳行尚未实现，保留现有路径。
- 打开的是 desktop 本机的文件；远程 Host 场景下的本地打开是分层时的事。

## 测试与检查

- `crates/meerkat-host/tests/`：
  - 链接分类：各种写法、行号后缀、`%XX`、`~`、Windows 盘符、其他 scheme 不算文件。
  - 可达范围与可疑特征的边界。
  - Markdown 的 `mailto:` 补全。
  - 读文件命令：用临时目录覆盖 Markdown、代码、截断、二进制、目录、图片、不存在、带 `:` 的文件名。
- desktop：
  - `markdown.rs` 现有的 `only_web_and_mail_links_open_on_click` 改为覆盖文件链接发出预览动作。
  - `state.rs` 测：迟到结果丢弃、返回栈、再点同一链接重读。
- 按 AGENTS.md「检查」一节跑 fmt、test、clippy；改了文档跑 `scripts/check_doc_links.py`。

## 我的决定（审阅时可推翻）

- 行号格式清单、`~` 展开、带 `:` 文件名的回退查找。
- 再点同一链接是重读而不是关闭。
- 1 MiB 截断上限；NUL 判二进制。
- 带行号的 Markdown 以源码显示定位。
- 预览内导航带返回栈；页内 `#anchor` 不跳转。
- 编辑器沿用代码块的选择顺序，而不只限 VS Code。
- 图片、目录、二进制只给说明加外部打开按钮；只有图片用默认应用打开，目录和二进制只在 Finder 里选中。
- Markdown 渲染上限 128 KiB，超过按代码视图显示。
- 代码视图不折行，Markdown 源码视图折行。

## 留给实现者

- 分类模块的名字与类型形状；分类在解析时还是点击时做。
- Host 命令 / 事件 / 面板变体的命名与字段。
- 面板标题行的具体视觉，跟随现有 `Files` 面板。
- Zed、Sublime 的跳行方式是否可用。
