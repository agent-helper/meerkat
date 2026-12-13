# 会话图片：桌面发图，桌面与手机回看历史图片

日期：2026-10-26。状态：设计待审。涉及仓库：`meerkat-desktop`（桌面界面、Host、协议）、`meerkat-ios`（显示与读取）。

## 背景

用户要在会话历史里回看发过的图片，桌面和手机都要能看；桌面还要能发图。图片直接从 agent 的会话文件里取，Meerkat 不另存。

现状（2026-10-26 读代码与本机会话文件得出）：

- 桌面输入框只能发文字：`Command::Send(text)`，没有拖拽或粘贴图片的处理。只有手机走的 `Command::RemoteSend` 带图，由 `photo_content`（`src/agent_chat/worker.rs:492`）转成 provider 的 image 块。
- 手机上传的图暂存在 Host 内存（`src/remote/attachments.rs`，24 小时过期，重启清空，只有上传设备能读）。桌面 transcript 里只显示文字，纯图片消息显示占位 `[Photo]`（`src/state_control.rs:1058`）。
- 历史解析只取文字块（`src/agent_history.rs:707` 的 `text()`），图片被丢掉；纯图片消息因文字为空整条消失（`claude_message`、`codex_text` 的空文本判断）。
- 手机端把当前 epoch 内经 Host 发出的图单独列成「最近发送的照片」（快照字段 `attachment_messages`），不挂在对应的消息上。
- 会话文件里有图片的完整字节：

| 来源 | 位置 | 图片块 |
|---|---|---|
| Claude JSONL | `type == "user"` 行的 `message.content[]` | `{"type":"image","source":{"type":"base64","media_type":…,"data":…}}`；终端里粘贴的图，文字中另有 `[Image #1]` |
| Codex rollout | `response_item` / `message` 的 `content[]` | `{"type":"input_image","image_url":"data:<mime>;base64,…"}` |
| Codex rollout | `event_msg` / `item_completed` 的 `UserMessage.content[]` | `{"type":"image","image_url":"data:…"}`；Codex Desktop 与终端（codex-tui）发的图是 `{"type":"local_image","path":…}`，字节只在同一 turn 的 `response_item` user 消息里（`input_image`，顺序与这些块一致） |
| Codex app-server `thread/read`（codex-cli 0.164.0 v2 schema 的 `UserInput`） | `userMessage.content[]` | `{"type":"image","url":…}`、`{"type":"image","fileId":…}`、`{"type":"localImage","path":…}` |

- 发送帧上限：Meerkat 自己的 SDK 是 Claude 64 MiB（`crates/claude-code-sdk/src/options.rs`）、Codex 128 MiB（`crates/codex-app-server/src/options.rs`）。`docs/protocol/photos-v1.md` 说的「1 MiB 帧上限」是 Claude Python SDK 的默认值，不是 Meerkat 的约束。真正的限制在模型 API 侧，要实测。

## 目标

1. 桌面和手机打开任何会话，user 消息里的图片都能看到，不论图是从 Meerkat 桌面、手机，还是终端里的 Claude Code / Codex 发的。
2. 纯图片消息不再从历史里消失。
3. 桌面能把图片文件拖进对话窗口，也能用 ⌘V 粘贴剪贴板里的图片；一次最多 4 张，可以只发图。
4. 手机按需拉取：先拉缩略图，点开再拉原图。

## 非目标

- agent 一侧的图片：工具结果里的截图、Read 读到的图片、assistant 输出的图片。（我的选择）
- Markdown 里的远程图片 `![](https://…)`。
- PNG / JPEG 以外的格式（HEIC、GIF、WebP、PDF 等）。拖入或粘贴时提示不支持。（我的选择）
- Windows 上的验证：拖拽与剪贴板（arboard、egui 的 `PasteImage`）在 Windows 上走同一份代码，但尚未在 Windows 上验证。
- 改手机的压缩方式。（我的选择）手机上传的上限原为单张与每条消息 524 288 字节，现改为与桌面发图相同的 512 000 字节：超过它的图 Claude Code 会重新编码后再存进会话文件，`id` 与手机发出的那份不同（重拉、闪烁、短暂的 `image_not_found`）。手机的预算取自 `options` 里 Host 公布的 `max_image_bytes` / `max_message_bytes`，不写死。
- 图片编辑、标注、在 Finder / 预览中打开。

## 反目标（能跑也算失败）

- Meerkat 自己再存一份图片：不建图库，不写磁盘缓存，不写临时文件。来源只有会话文件；刚发出、agent 还没写进会话文件的那段时间，用内存里正在发送的那份。
- 打开长会话时一次解码全部图片，或把解码后的 RGBA 长期留在内存，导致滚动卡顿、内存暴涨。
- 读不出的图片被悄悄略过（base64 损坏、`localImage` 指向的文件已删、`fileId` 或 http 链接）。要显示「图片不可用」占位。
- 拖进不支持的文件，界面没有任何反应。
- 在 Finder 里复制一个图片文件后粘贴，贴上的却是文件图标，而不是图片本身。
- 图片元数据让 catalog 的 `v` 标签在内容没变时也跟着变，导致手机反复刷新。

## 已定的做法

讨论中用户确认了：从会话文件取图、桌面与手机都做、桌面支持拖拽与剪贴板、内部开发阶段不做兼容（协议与 iOS 一起改，旧字段直接删）。标「我的选择」的是写设计时定的，审阅时可以推翻。

### 1. 历史解析（Host 与桌面共用）

- `agent_history::Message` 增加 `images: Vec<Image>`，只出现在 user 消息上，顺序与内容块顺序一致。
- 一张图记录：`media_type`、编码后的字节（PNG/JPEG 原样，从 base64 解码而来，用 `Arc<[u8]>` 共享）或 `localImage` 路径、`width`、`height`、`id`。读不出时记为不可用，并保留原因。
  我的选择：内存里存编码后的字节，不存 base64 字符串（省约 25%），也不存解码后的像素。总量受现有 `MAX_TRANSCRIPT`（128 MiB）约束。
- 各来源的处理：
  - Claude `image`，`source.type == "base64"` 时取 `data`；其他 `source.type` 记为不可用。
  - Codex `input_image.image_url`、`image.image_url`、`image.url`：`data:` URL 解码；http(s) 链接记为不可用，不联网下载（我的选择）。
  - Codex `image.fileId`：记为不可用。
  - Codex `localImage.path`（app-server）与 `local_image.path`（rollout 的 `item_completed`）：这个文件常是临时的（剪贴板的 `codex-clipboard-*.png`、`/tmp/codex-remote-attachments/…`），之后被删或移走，字节却存在 rollout 里同一 turn 的 `response_item` user 消息中（`input_image`）。所以先取 rollout 里同一 turn、按顺序对应的那份字节；没有对应的，再读文件（不超过 32 MiB）；都没有就记为不可用。经 app-server 读历史时，rollout 的位置取自 `thread/read` 返回的 `path`，没有就在 sessions 目录下找 `rollout-*-<thread id>.jsonl`。
- 只有 PNG / JPEG 算可显示，按文件头判断，不按 `media_type` 判断。
- 宽高在解析时只读文件头得到，不整图解码；按 EXIF 方向转正（方向 5–8 宽高互换）。解码（缩略图、发图前的缩放、桌面显示）一律先按 EXIF 方向转正；带非默认方向的图发图前重新编码，因为 agent 不认 EXIF 方向。
- `id` 是对图片字节的快速内容哈希，用于缓存与校验，不要求密码学强度（我的选择）。同一张图每次解析得到同一个 `id`，`v` 标签因此保持稳定。
- 有图没字的 user 消息保留下来。
- Codex rollout 里同一条 user 消息在 `response_item` 和 `item_completed` 各有一份：沿用现有逻辑选用哪一份，图片取自被选中的那份，不重复（`item_completed` 里 `local_image` 的字节取自 `response_item`，见上）。
- Claude 文字里的 `[Image #1]` 原样保留（我的选择）。

### 2. 桌面查看

- user 气泡里，图片排在文字上方，按原比例显示成缩略图，最大高度约 160 pt；多张一行排开，放不下就换行（我的选择）。
- 解码：缩略图所在区域进入可见范围时（`src/chat_ui/transcript.rs` 现有的 `is_rect_visible` 判断），在后台线程解码，按显示尺寸乘像素比缩小后生成 texture。texture 放进有总量上限的 LRU（我的选择：64 MiB），离开可见范围不立即释放。解码期间显示同尺寸的占位。
- 点击缩略图：在对话窗口内铺一层遮罩，按窗口大小显示大图；Esc 或点击遮罩关闭，关闭即释放大图 texture。不做缩放和平移（我的选择）。
- 读不出的图：同尺寸灰色占位，写「图片不可用」。宽高也拿不到时，用固定尺寸。
- 刚发出的图：桌面自己发的、手机发来的（`remote_photos`），在 transcript 里立即用内存里那份显示。会话文件写入、历史重读后，换成文件里的同一张图。`[Photo]` 占位文字去掉。
  内存里这份图的 `id` 与解析会话文件得到的 `id` 用同一种算法，从内存换到文件时，显示不闪也不重拉。控制快照（`control_state()`）和 Host 自己运行的会话的 catalog 数据（`Source::Owned`）都由这份 transcript 生成，所以手机也能立即看到这些图，`image` 请求在这段时间里从内存取。

### 3. 桌面发图

- **拖拽**：文件拖到对话窗口上方时，整个窗口盖一层高亮遮罩，提示「松开以添加图片」；松开后读入。当前会话不能发图时，遮罩改为说明原因，松开也不添加。
- **粘贴**：输入框获得焦点时按 ⌘V，依次判断：
  1. 剪贴板里有文件 URL（Finder 里复制的文件）：按拖入的文件处理；
  2. 有图片数据（截图、浏览器里复制的图）：编码成 PNG 后加入；
  3. 都没有：交给输入框正常粘贴文字。
  Finder 复制文件时，剪贴板里还会带文件图标的图片数据，所以必须先判断文件 URL。
- **格式**：按文件头识别 PNG / JPEG，不看扩展名。其他格式提示「只支持 PNG 和 JPEG」，并列出没加入的文件名。
- **待发区**：输入框上方一行缩略图，每张带 × 可以移除。最多 4 张（与手机一致），超出的不加入并给出提示。图片与文字同属该会话的草稿：切换会话后仍在；发送失败、草稿被放回时，图片也一起回到待发区。
- **体积**：在后台线程把超限的图缩小或重新编码，处理期间缩略图显示进行中，发送按钮暂不可用。在限内的 PNG 保持 PNG，超限才转 JPEG。
  - 上限：长边 ≤ 2000 px，单张 ≤ 512 000 字节，所有 provider 共用。
  - 为什么是 512 000 字节：这是 Claude Code（2.1.310）的字节预算。超过它的图，Claude Code 会重新编码成 JPEG 再发送，会话文件里存的也是这份 JPEG，`id` 就与 Meerkat 显示的那份不同，违背 §2「从内存换到文件时 `id` 不变」。限内的图原样发送、原样保存。Codex 原样保存，接受这个上限。
  - 超限时：先缩到长边 2000 px；仍是 PNG 且超限就转 JPEG，依次试质量 85、75、60；还放不下，就每次把边长缩到 3/4，再试这三档，直到放得下。
  - 实测记录：`docs/archive/verification/2026-10-26-image-send-limits.md`。
- **发送**：`Command::Send` 带上图片，与 `RemoteSend` 用同一个结构；worker 照旧用 `photo_content` 生成 image 块。Codex 运行中排队的消息也带图。只有图、没有文字时，文字部分为空，和手机发图一致。
- **何时能发**：能发文字的会话就能发图（我的选择）。两个 provider 的受控会话都支持图片；别的进程占用、不能发文字的会话，同样不能发图。

### 4. 协议（手机）

- catalog `Message` 与 control `SnapshotMessage` 增加 `images`，没有图时省略：

  ```json
  "images": [{"id": "…", "media_type": "image/png", "bytes": 123456, "width": 1920, "height": 1080}]
  ```

  读不出的图也列出，形如 `{"id":"…","unavailable":true}`，以便手机显示占位。

- 新增 catalog 请求 `image`，任何已认证设备都能读，与 `detail` 一致：

  ```json
  {"type":"image","provider":"codex","session_id":"…","index":42,"image_id":"…","variant":"thumbnail","offset":0}
  ```

  回复 `ImageResult`：`image_id`、`variant`、`media_type`、`bytes`（该 variant 的总字节数）、`width`、`height`、`offset`、`next_offset`、`complete`、`data`（每块不超过 24576 字节，base64）。
  - Host 读出 `(provider, session_id)` 的历史，按 `image_id` 找图。`index` 只是提示：先查这一条消息，没找到再查整个会话。`detail` 带 `activity` 时的 index 与快照的 index 编号方式不同，所以不能只靠 `index` 定位。还找不到时返回 `image_not_found`，手机重新拉 `detail`。图片不可用时返回 `image_unavailable`。
  - `thumbnail`：长边 1024 px 的 JPEG（质量 80）。原图本身不超过这个尺寸时直接给原图。`original`：原样字节。（我的选择）
  - Host 用有上限的 LRU 在内存里缓存生成好的缩略图和最近读过的原图（我的选择：合计 32 MiB），避免每读一块都重读会话文件或重新生成缩略图。缓存只在内存里，Host 重启即清空。
  - 一张图没命中而读了会话时，同一会话其他图的原图也放进缓存（从最新的起，最多占缓存的一半），手机接着读下一张就不必再读整个会话；缩略图没命中时先用缓存里的原图生成。`image` 请求只看这一个会话，不复制 catalog、不刷新标题。
  - 每块 24 KiB，沿用附件分块的大小（我的选择）。

- 删除（不做兼容）：
  - 快照字段 `attachment_messages`；
  - 附件的 `read` 操作：现在只有「最近发送的照片」在用，改完后由历史图片取代；
  - `photos-v1.md` 中所有面向旧客户端或旧 Host 的规则，包括「先查 `attachments.version` 才带附件」。
  - 附件的 `put`、`delete`，以及队列行里的 `attachments` 元数据保留。
- 同步更新 `src/protocol/schema/*.json`、`src/protocol/schema_tests.rs`、`docs/protocol/photos-v1.md`（或换成覆盖上传与历史图片的新文档）。

### 5. iOS（`../meerkat-ios`）

- 历史与快照里的 user 消息带上图片：`ConversationItem.Content.user`（`Conversation/ConversationTimeline.swift:66-78`）和 `ControlledMessage`（`Conversation/SessionControl.swift:74-83`）。读法与 `notice` 相同，经 `BridgeValue` 读出。所有对 `.user` 的 switch 都要更新（`LiveSessionsView.swift:376,496`、`ConversationView.swift:28,132`、`ConversationDemo.swift:31,61`）。
- user 气泡（`ConversationComponents.swift:218-310`）里，图片排在文字上方。在 `.task(id:)` 里拉缩略图，进程内共享缓存，按 `image_id` 和 `variant` 存，行视图重建时不重复拉取。点开全屏显示，先放缩略图，同时拉原图。
- 失败沿用现有「照片不可用 / 轻点重试」。读图得到 `image_not_found` 时，让显示这条消息的 store（catalog 的 `detail`，或受控会话）重新读一次（每张图一次），行里就换成这张图现在的 `id`，不拿旧 `id` 重试。
- 删掉：「最近发送的照片」组（`ConversationPhotoMessages` 及它在 `LiveSessionsView.swift:429`、`SessionComposerSheet.swift:327` 的位置）、`photoMessages`、`readPhoto` 与 `PhotoTransfer` 的 read、`options` 中对 `attachments.version` / `max_message_bytes` 的旧 Host 判断。
- 手机发出、agent 还没写进会话文件时：与其他设备一样，显示快照里的 `images`，通过 `image` 请求向 Host 拉取（Host 此时从内存给，见 §2）。草稿照片在 Host 接受后照旧清掉，不另建本地副本和发送中的行（我的选择：iOS 目前没有发送中的行，草稿在 Host 接受时就清掉了，用快照最简单）。
- 排队中的消息：保持现在的「N 张照片」计数，不显示缩略图（我的选择）。
- 按 `meerkat-ios/AGENTS.md`，改完编译并安装到连接的 iPhone，由用户在真机上验证。

## 留给实现者

- 解析时取宽高的方式和用哪种哈希，在「不整图解码、`id` 稳定」的前提下自定。
- 剪贴板：截图等图片数据由 egui-winit 的 `Event::PasteImage` 送来；Finder 复制的文件用 arboard 3.7 的 `file_list()` 读。arboard 已经由 eframe 带进依赖树，只是改为直接依赖，不新增 crate（见 lean deps 的偏好）。
- 发图体积上限和压缩参数：先实测 Claude CLI 与 Codex app-server 对大图的实际行为（拒绝、静默缩小还是报错），再定。
- catalog 读图时如何复用已有的 transcript 读取或缓存（`src/remote/catalog.rs:878` 的 `read_source`），避免同一会话在内存里有两份图片字节。
- 缩略图、遮罩、提示文案的具体视觉，参照桌面和 iOS 各自现有的风格。

## 验证

- `cargo fmt --check`、`cargo test`、`cargo clippy --all-targets -- -D warnings`。
- 单元测试：上表每种来源的图片块解析，包括纯图片消息、坏 base64、`localImage` 文件缺失、http / `fileId`、rollout 两份去重；协议 schema 测试覆盖新字段和 `image` 请求；缩略图与分块读取；拖拽与粘贴的格式判断（Finder 文件 URL 优先于图标图片）。
- iOS：`swift test --package-path MeerkatKit`；装到 iPhone 由用户验证。
- 用真实 agent 实测发图时，会话会出现在侧栏，测完按现有方式清理（`live_test::Project` / `thread/delete`）。
- 桌面原生验证（`/verify-native`）只在用户要求时运行。
