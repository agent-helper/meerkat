# 客户端协议改用 protobuf 与统一会话模型设计

> 2026-10-31 架构更新：以 [Host 服务化与标准客户端设计](2026-10-31-host-cli-execution-design.md) 为后续实施依据。本文保留原阶段设计与已实施事实；其中 desktop 本地进程内 channel、共享内存快照与 UI 生命周期绑定不再是目标约束。本机与远程客户端都走统一 protobuf 应用协议，本机传输为 UDS / Named Pipe；desktop 与 CLI 共用 service-manager，业务配置仅由 Host 经协议保存。

日期：2026-10-30。状态：草稿，待用户审阅。

> 业务消息使用 protobuf package `meerkat.v1`，定义位于 `proto/meerkat/v1/`。

相关设计：[Host 服务化与标准客户端设计](2026-10-31-host-cli-execution-design.md)。

## 背景

远程 Host 架构让 desktop 成为与手机同级的远程客户端，`/v1` 因此要服务三种实现：Rust Host（发送）、Rust desktop（新增的解码端）、Swift iOS，以后还有 Kotlin Android。

现在 `/v1` 的契约分散在三处，各自手写：

- Host 在 `remote/catalog.rs`、`control.rs`、`updates.rs` 等处用 `json!` 手拼回复，只有发送一侧。
- iOS 在 `MeerkatKit` 里手写解析。
- `crates/meerkat-host/src/protocol/schema/` 下约 1.5k 行 JSON Schema 是事后写的说明，靠 `host_core/tests/schema.rs` 把 Host 真实发送的 JSON 与 schema 对上。

desktop profile 要传的数据（完整 tool 输出、diff、run details、subagents、usage、审批详情）比移动端投影多得多，再加一个 Rust 解码端，三处手写同步的成本会明显上升。多 Agent 接入后，结构化事件的种类也会继续增加。

数据量不是动机：会话以文本为主，protobuf 对字符串几乎不省体积，局域网带宽也不是瓶颈。

## 已确认的决定

以下为用户 2026-10-30 确定：

1. 改协议的主要目的是**多端数据格式对齐与开发效率**，不是数据量。
2. 采用 protobuf：`.proto` 作为唯一的协议定义，各端代码由它生成。
3. wire 使用 protobuf **二进制编码**，放在 WebSocket binary 帧里。
4. Markdown 不做 AST 传输：消息正文保持 Agent 原文 Markdown，作为 string 字段原样传输，各客户端本地解析。
5. 多 Agent 的差异在**结构化事件层**统一（文件改动、命令、subagent、提问、审批等），不在 Markdown 层统一。
6. **压缩**：relay 一定会做，但是否真正开启压缩待实测；数据结构先预留，局域网直连不压缩。

## 目标、非目标与反目标

**目标**

- 一份 `.proto` 定义 Host 与所有客户端之间的全部消息，含握手与配对；Rust 与 Swift 代码由它生成并提交入库。
- 新增 Agent 时，adapter 把原生事件映射到已有的统一类型，客户端不用改；映射不了的有兜底显示。
- desktop 本地（进程内）与远程（WSS）看到同一套视图类型。
- 为 relay 上的压缩预留协商与标记，默认不开启。

**非目标**

- 不改 relay 协议（旧 `relay-v1`，首发前退役）：relay 的控制消息仍是 JSON text 帧，业务 payload 仍是不透明二进制。
- 不实现端到端加密。
- 不改 Agent 原生数据的读取方式（JSONL、stdio、app-server），见「统一会话模型」。
- 不在本轮开启压缩。

**反目标**

- desktop 本地模式变卡，或为本地模式引入序列化。
- 编译 desktop、Host 或 iOS 时需要安装 protoc 或 Buf。
- 生成的 pb 类型直接充当 desktop UI 的读模型，UI 代码到处处理 `Option` 与默认值。
- 客户端遇到不认识的结构化内容时显示空白或报错。

## 统一会话模型：数据从哪来

这一节说明现状，本设计不改它，只在最后一步换输出格式。

Agent 的执行过程不在 Markdown 里，而是 Agent 自己记录的结构化 JSON 事件；Markdown 只出现在文本事件的内容里。Host 有两条读取路径，用同一组解析函数汇入同一个模型：

```mermaid
flowchart TB
    subgraph History["历史会话：读 Agent 写在磁盘上的记录"]
        CJ["Claude：~/.claude/projects/…/session.jsonl<br/>及 subagents/agent-id.jsonl"]
        XR["Codex：短时 app-server thread/read<br/>或 ~/.codex/sessions/…/rollout-*.jsonl"]
    end
    subgraph Live["自建会话：stdio 实时事件"]
        CS["Claude Code 子进程<br/>stream-json（crates/claude-code-sdk）"]
        XS["codex app-server<br/>JSON-RPC 通知（crates/codex-app-server）"]
    end
    Parse["同一组解析函数<br/>claude_message / claude_steps<br/>codex_steps / unified_diff"]
    T["Transcript<br/>messages：role + Markdown 原文 + Body<br/>activity：Step（File / Command / Subagent）"]

    CJ --> Parse
    XR --> Parse
    CS --> Parse
    XS --> Parse
    Parse --> T
```

- Claude 的 stream-json 每条消息与它写进 JSONL 的每一行格式基本相同，Codex 的 `item/completed` 与 rollout 的 item 也基本相同，所以两条路径能共用解析函数。
- 事件按类型分流：Claude `text` 块、Codex `agentMessage` 成为消息，正文原样保留；Claude `tool_use` + `toolUseResult.structuredPatch`、Codex `fileChange` 都成为 `Step::File { path, hunks }`；Claude `Bash`、Codex `commandExecution` 都成为 `Step::Command`。
- Host 对正文只做字符串层面的清理（例如去掉用户消息里 IDE 附带的上下文），不从 Markdown 里提取结构。

本设计要改的只是 `Transcript` 之后的部分：怎样变成客户端拿到的数据。

## 分层与 crate 【建议设计】

```mermaid
flowchart TB
    Proto["proto/meerkat/v1/*.proto<br/>唯一协议定义（Buf 管理）"]
    subgraph PC["crates/meerkat-protocol"]
        Gen["pb：生成的 wire 类型（prost）"]
        View["view：手写的视图类型<br/>desktop UI 的读模型"]
        Conv["转换：view → pb，pb → view"]
    end
    Host["crates/meerkat-host<br/>Transcript 等内部状态 → view；投影裁剪"]
    Client["crates/meerkat-client<br/>连接、配对、认证、relay device 侧"]
    Desk["desktop<br/>UI 只读 view"]
    Swift["ios/MeerkatKit<br/>生成的 Swift 类型（swift-protobuf）"]

    Proto --> Gen
    Proto --> Swift
    Host --> PC
    Client --> PC
    Desk --> PC
    Desk --> Host
    Desk --> Client
```

- **`.proto` 放在仓库顶层 `proto/`**，用 `buf.yaml` 管理。它被 Rust 与 Swift 共用，不属于某一个 crate（本文的判断）。
- **生成代码提交入库**：Rust 生成到 `crates/meerkat-protocol`，Swift 生成到 `ios/MeerkatKit`。日常编译不需要 protoc 或 Buf；改 `.proto` 后运行生成命令，检查脚本确认生成结果与提交一致。
- **`meerkat-protocol` 的三部分**：
  - `pb`：生成的 wire 类型，只用于编解码。
  - `view`：手写的视图类型，是 desktop UI 的读模型。字段有真实的约束（必填就不是 `Option`），大的部分用 `Arc` 共享。
  - 转换：`view → pb` 与 `pb → view` 写在一处，用往返测试保证一致。
- **数据流**：
  - desktop 本地（2026-10-31 更新后的目标）：Host 内部状态 → 客户端投影 → `pb` → UDS / Named Pipe → `pb` → client 读模型 → UI。`Arc` 仅用于各进程内部共享。
  - desktop 远程：Host 内部状态 → 客户端投影 → `pb` → WSS / relay → `pb` → client 读模型 → UI。与本地共用协议，不共享 Host 内部快照类型。
  - 手机：Host 内部状态 → `view` → 移动端裁剪 → `pb` → 二进制 → WSS → Swift 生成类型。
- **`meerkat-client`**：以 `crates/meerkat-host/tests/support/phone.rs` 为基础，负责证书固定、`pair` / `hello` / `auth`、设备密钥、Bonjour 浏览、relay device 侧、断线重连、请求与回复的对应。desktop RemoteClient、`host-cli` 和 Host 的集成测试共用它。
- **依赖**：Rust 侧新增 `prost`（`bytes` 已在依赖树中）；`meerkat-client` 用的 rustls、tokio-tungstenite 是 Host 已有的依赖。iOS 新增 `swift-protobuf`。体积增量在第 0 阶段实测后再定（见「分阶段」）。

## wire 格式

### 帧与信封

每个 WebSocket binary 帧是一个 `Frame`。WebSocket 自己划分消息边界，不另加长度前缀。

```proto
// proto/meerkat/v1/frame.proto（示意，字段名与编号由 builder 定）
enum Compression {
  COMPRESSION_NONE = 0;
  COMPRESSION_DEFLATE = 1;   // 预留，本轮不开启
}

message Frame {
  Compression compression = 1;   // body 是否压缩
  bytes body = 2;                // 编码后的 ClientMessage 或 HostMessage，按 compression 解压
}

message ClientMessage {
  oneof kind {
    Pair pair = 1;
    Hello hello = 2;
    Auth auth = 3;
    Request request = 4;          // 带 id，内含 control / catalog / updates_subscribe 等
    UpdatesUnsubscribe updates_unsubscribe = 5;
  }
}

message HostMessage {
  oneof kind {
    Paired paired = 1;
    Challenge challenge = 2;
    Ready ready = 3;
    Reply reply = 4;              // 对应 Request 的 id；成功结果或业务错误
    Updates updates = 5;
    Error error = 6;              // 连接层错误
    Bye bye = 7;
  }
}
```

- 现有消息语义整体保留，只换编码：握手（`pair` → `paired`；`hello` → `challenge` → `auth` → `ready`）、请求带 `id` 并以同 `id` 回复、`epoch` 与幂等 `id`、`updates` 失效通知加重新拉取与 `since` 增量、分页、连接层 `error` / `bye`。
- 签名内容（`meerkat-pair-v1` / `meerkat-auth-v1` 前缀加挑战等字节）与编码无关，保持不变。
- 协议版本为 v1，业务消息使用 protobuf 编码。
- 单条消息上限沿用 `MAX_MESSAGE`（现为 128 MiB）。relay 上的分块（64 KiB）由 relay 传输层负责，与这里无关。

### 演进规则

- 当前阶段未发布：`.proto` 可以整体重写，字段放在语义相近的位置，编号可以重排，不必追加在末尾，删掉的字段不留 `reserved`。发布后字段编号不再改，删掉的字段把编号写进 `reserved`。
- 不认识的字段与 oneof 分支由生成代码跳过；客户端须按「兜底显示」处理。
- enum 第一个值是 `*_UNSPECIFIED = 0`；客户端把不认识的值当作未知处理，不崩溃。
- 用 `buf lint` 与 `buf format` 检查风格。按「不做向后兼容」的约定，不跑 `buf breaking`。

### 二进制数据

图片上传与下载现在放在 JSON 里，base64 编码、按 256 KiB 分块。改为 `bytes` 字段直接传，不再 base64；分块大小与缓存策略不变。

## 会话内容的消息结构 【建议设计】

```proto
message Message {
  Role role = 1;
  string text = 2;                 // Agent 原文 Markdown，原样填入
  repeated ImageRef images = 3;
  oneof body {                     // 结构化的附加内容；客户端不认识时只显示 text
    Questions questions = 10;
    Answers answers = 11;
    Review review = 12;
    Notice notice = 13;
  }
}

message Step {
  string summary = 1;              // 兜底：一句话说明这一步，客户端不认识 kind 时显示它
  oneof kind {
    FileChange file = 10;          // path、from、change、hunks、added、removed、truncated
    Command command = 11;          // command、description、failed
    Subagent subagent = 12;
    ToolCall tool = 13;            // 通用：还没有专门类型的工具调用，只有 name 与 input 摘要
  }
}
```

**兜底规则**（沿用现在「text 说明一切」的做法，扩展到 Step）：

- `Message.text` 总是完整可读的；`body` 只是附加的结构化展示。
- 每个 `Step` 必须有 `summary`。客户端遇到不认识的 `kind`（新版本 Host 加的类型），就显示 `summary`。
- 新 Agent 的工具调用，能对上已有类型（文件改动、命令）就映射过去；对不上的先作为 `ToolCall`；等这类操作值得专门做卡片了，再新增一个 `kind`。

**Markdown 正文**：

- 方言声明为 CommonMark + GFM（表格、任务列表、删除线、自动链接、`> [!NOTE]` 类 alert）。
- Host 在发送前做各 Agent 特有的文本规范化：文件路径链接（如 Codex 的 `path:line`、绝对路径）改写为统一形式，去掉 Agent 内部标签，图片引用换成附件 id。规范化只做字符串处理，不建 AST。具体的规范化规则随实现逐条加，每条配测试样例。
- 各客户端本地解析 Markdown。现在 Host 读历史时把回复解析成 `markdown::Block` 只给本机 desktop 用；远程 desktop 只拿得到原文，所以 desktop 需要自己解析。本地与远程是否统一由 desktop 解析，留给 builder，约束是流式输出和长会话滚动不能变卡。
- 一套共享的样例：输入 Markdown 与期望的块结构，Rust 与 Swift 都跑，保证各端渲染一致。

**流式输出**：消息的流式更新沿用现有方式（文本整体替换或追加），不发 Markdown 片段的结构差异。desktop profile 是否改为推送增量由远程 Host 协议决定，消息结构对两种方式都适用。

### 结构化事件的词汇：参考 ACP 【建议设计】

[ACP](https://agentclientprotocol.com)（Agent Client Protocol，Zed 发起，现由 Zed 与 JetBrains 共同治理）是编辑器与 Agent 子进程之间的协议。它的层次对应 Host 与 Claude / Codex 之间，不是 Host 与客户端之间，所以不作为 `/v1` 的传输：

- 远程 transport 的 [RFD](https://agentclientprotocol.com/rfds/streamable-http-websocket-transport) 截至 2026-10-30 仍为 Active，只用 JSON text 帧（binary 帧被忽略）；v1 不补发断线期间的消息，也不覆盖多个客户端订阅同一会话。
- 没有配对与设备认证、catalog 与项目分组、移动端裁剪。Claude 与 Codex 不原生支持 ACP，Host 的映射工作不会因此减少。

ACP 的结构化事件词汇是多家 Agent 实际对齐过的。`.proto` 以后新增同类字段时，命名与语义按下表取 ACP 的；以后接入长尾 Agent 的 ACP Adapter 时，映射也能接近一对一。

这些字段不预先加：未发布阶段 `.proto` 随时可以重写，有生产方时再加到语义相近的位置；没有生产方的字段只会一直是空值。第 1 阶段落地时，Host 只产生 `FileChange`、`Command`、`Subagent` 三种 `Step`，`ToolCall` 还没有生产方（2026-10-30）。

| ACP | 何时加、怎么加 |
|---|---|
| ToolCall 的 `title` 必填 | 已一致：`Step.summary` 必填 |
| plan entry：`content`、`status`（`pending / in_progress / completed`）、`priority` | 已一致：`PlanStep` 的 `text` 与 `PlanStatus` 的三个值；`priority` 不需要 |
| `toolCallId`；`tool_call_update` 按 id 只发变化的字段 | `Step` 改为按 id 局部更新时，加会话内稳定的 `id`（Claude `tool_use_id`、Codex item id） |
| `ToolKind`：`read / edit / delete / move / search / execute / think / fetch / switch_mode / other` | Host 开始产生 `ToolCall` 时加 `kind`，取 ACP 的值；客户端没有专门卡片时按它选图标与分组 |
| `ToolCallStatus`：`pending / in_progress / completed / failed` | 客户端要显示进行中的 `Step` 时加统一状态：ACP 的四个值加 `interrupted`（oxi 的做法），`Command.failed` 由它代替 |
| `locations: {path, line}` | `ToolCall` 涉及文件时带位置，供链接预览按行打开 |
| 审批选项的 `kind`：`allow_once / allow_always / reject_once / reject_always`；回答为 `selected`（带 option id）或 `cancelled` | 现有 `Operation`（approve、reject、计划的 start_*）保留；以后加「总是允许」一类选项时按 ACP 的 kind 命名 |
| `StopReason`：`end_turn / max_tokens / max_turn_requests / refusal / cancelled` | 客户端要区分一轮为什么结束（token 上限、拒绝等）时加一个 enum，按这组值定义；用户中断已有 `Notice.Interrupted` |
| `usage_update {used, size, cost}` | 显示上下文占用时用 `used` / `size`。各家 input tokens 是否含 cache 口径不同，Host 统一后再下发 |

不借鉴：

- diff 用 `oldText` / `newText` 全文：现有 `hunks` 对手机更省。
- `_meta` 扩展：protobuf 跳过未知字段，加上 `summary` 兜底已经够用。oxi 的经验是各家往 `_meta` 里放大量私有内容，ACP 实际的统一程度有限。
- 正文按 chunk 流式推送：沿用上面「流式输出」的方式。

## 压缩（预留，不开启）

- **只在 relay 连接上考虑压缩**。Host 知道每条连接的来路：局域网直连是 Host 自己接受的 TLS 连接，relay 连接经 relay 通道而来。局域网直连永远不压缩。
- **协商**：客户端在 `Pair` / `Hello` 里声明 `repeated Compression accept`，Host 只用双方都支持的方式。本轮 Host 一律发 `COMPRESSION_NONE`，客户端也一律发 `NONE`，但两端都要能识别这个字段。
- **逐条判断**：开启后只压缩超过阈值（例如 4 KiB）的 body，在 `Frame.compression` 标记。
- **算法预留 deflate**：Rust 侧 `flate2`（纯 Rust 实现）已在 Host 与 desktop 的依赖树中（经 `image` → `png`）；iOS 系统 Compression 框架、Android `java.util.zip` 自带。Host 为读取 Codex 压缩的 rollout 引入 zstd，但 iOS Compression 框架（截至 iOS 27.1 SDK）和 `java.util.zip` 都不提供 zstd，用它要在客户端新增依赖。这个数据量下 zstd 也没有优势：在会话消息文本上实测，4 KiB 的 body 压到 45.4%（deflate-6）对 47.2%（zstd-3），64 KiB 为 36.9% 对 38.9%（2026-10-30）。
- **relay 不参与**：压缩与解压只在 Host 与客户端两端做，relay 仍只转发不透明字节。
- **开启条件**：relay 上线后实测。手机流量下打开长会话明显变慢，或自部署 relay 的流量成为实际成本时，再开启并定阈值。
- **与端到端加密的关系**：以后做 E2E 时，压缩后再加密可能通过长度泄露内容（CRIME / BREACH 一类）。届时在 E2E 设计里决定是否保留压缩，或把外部可控内容与敏感内容分开压缩。

## swift-protobuf 公开资料（2026-10-30 调研）

截至调研时最新版本为 1.39.0（2026-10-12），没有 2.x。没有发现阻碍采用的问题，以下几点影响实施：

- **体积**：运行时库只有一份个人实测，静态链接进生产 app 约 1.4 MB（1.25.2，[#1204](https://github.com/apple/swift-protobuf/issues/1204)）；生成代码按几份个人实测推算，几十到一百多个 message 约几百 KB。官方没有体积数字，需要我们自己测。
- **Swift 6 / iOS 26**：1.38.0 起生成代码带 `nonisolated`，修复了默认 MainActor 隔离下编译失败的问题；要求 Swift 6.1 以上。版本下限定为 1.38。
- **SwiftPM**：官方建议 plugin 只用在 leaf package，1.33 起还出过 build flags 与 resolve 变慢的问题。提交生成代码（与 Signal-iOS 做法相同）可以避开；protoc-gen-swift 与运行时版本必须锁一致。1.36 起可以关掉默认 traits，少链接不需要的功能。
- **性能**：官方没有和 `Codable` 对比的数据，唯一的对比是 2019 年的个人 benchmark，已过时。维护者确认二进制编码要先计算子消息大小，嵌套越深成本越高（[#713](https://github.com/apple/swift-protobuf/issues/713)）；超过 16 个字段或含 message 字段的类型放在堆上并做 copy-on-write。我们的会话页是文本较多、嵌套几层的结构，需要实测。
- **业界使用**：gRPC Swift 2、Connect-Swift、Signal-iOS 在用；Firebase 用的是 nanopb，不是 swift-protobuf。没有查到因体积或性能公开放弃的案例。
- **prost**：查不到二进制体积的公开数据。

## spike 结果（2026-10-30）

用一份代表性的 `session.proto`（24 个 message，对应会话详情页）和一份合成的 100 个 message 的 proto（每个 5–10 个字段，含嵌套与 oneof）测量；会话数据取本机一个真实的长 Claude 会话（458 条消息、352 个 Step，按 `/v1` detail 的形状导出）。scratch 代码不入库。

**体积**

| | 运行时 | 24 个会话 message | 每增加 1 个合成 message |
|---|---|---|---|
| Rust：prost 0.14.4，desktop 的 release profile | 与 24 个 message 合计约 +35 KB | 同左 | 约 3 KB |
| iOS：swift-protobuf 1.39.0，arm64、`-O`、wmo、dead strip、strip | 约 +1.66 MB | 约 +340 KB | 约 23 KB |
| iOS：同上但 `-Osize` | 约 +1.50 MB | 约 +310 KB | 约 17 KB |

- 对照：现在的 iOS Release 主程序 strip 后约 9.5 MB，app bundle 约 23.9 MB。
- 按完整协议约 100 个 message 估算，iOS 净增约 3–4 MB（运行时加生成代码，未扣除删掉的手写解析）；Rust 侧增量可以忽略。
- Swift 的协议一致性元数据不会被 dead strip 去掉，生成的类型即使没用到也会留在二进制里。
- `ExperimentalHiddenNames=All` 对体积几乎没有影响（实测 +1%），体积主要来自编解码代码，不是字段名表。

**耗时**（真实会话页；Host 侧为构建加编码，客户端侧为 MeerkatKit 现有 JSON 解析路径对比 pb 解码，均在 Apple M4 Mac 上测，不是真机）

| 页大小 | 大小 JSON / pb | Host 编码 JSON / pb | 客户端解码 JSON / pb |
|---|---|---|---|
| 50 项（iOS 默认一页） | 52.5 KB / 47.2 KB | 0.11 ms / 0.008 ms | 0.94 ms / 0.08 ms |
| 500 项 | 587 KB / 536 KB | 1.16 ms / 0.09 ms | 8.9 ms / 1.0 ms |
| 748 项（整个会话） | 804 KB / 728 KB | 1.70 ms / 0.13 ms | 13.2 ms / 1.4 ms |

- pb 约为 JSON 大小的 90%，与「文本为主，体积收益很小」的判断一致。
- 编解码快约 9–13 倍；但 JSON 本身在一页 50 项时也只要约 1 ms，两者都不是瓶颈。
- 另外：`buf lint` 默认要求 enum 零值以 `_UNSPECIFIED` 结尾，`COMPRESSION_NONE` 需要改名或在 lint 配置里豁免。

**结论**：没有发现阻碍；性能与 Rust 侧体积都不是问题。唯一的实际代价是 iOS 二进制增加约 3–4 MB，用户 2026-10-30 确认接受，按本设计推进。

## 分阶段

0. **spike（已完成，见上节）**：公开资料已排除硬伤，spike 只做两件事：
   - 体积：加 `prost` 与 `swift-protobuf`（1.38 以上，关闭默认 traits），生成一组消息，release 构建对比 desktop 与 iOS 的净增量（运行时加生成代码，减去删掉的手写解析）。
   - 性能：用一页真实的长会话（含长文本与多个 `Step`），在真机上测 iOS 解码与 Host 编码的耗时，并与现在的 JSON 解析比较。
   结果交用户确认后再继续。端到端打通一组消息并入第 1 阶段的第一个提交。
1. **proto 与 crate**：建 `proto/` 与 `meerkat-protocol`，覆盖现有 `/v1` 的全部消息；Host 投影从 `json!` 改为构造 `view` 再转 `pb`；Host 的测试改为往返与样例测试。
2. **`meerkat-client`**：从 `tests/support/phone.rs` 提升，Host 集成测试改用它。
3. **iOS 切换到 `/v1`**：引入 swift-protobuf 与生成代码，`BridgeClient` 改用 binary 帧，手写解析删除。iOS 与 Host 同一批合入。
4. **desktop**：UI 改读 `view`，配合远程 Host 的 RemoteClient。
5. **压缩**：relay 上线并实测后，按需开启。

## 验收

1. 全量检查通过（`cargo fmt --all --check`、`cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings`），iOS 检查按 `ios/AGENTS.md` 通过。
2. 生成代码检查：重新生成后与提交内容一致；`buf lint` 无报错。
3. 往返测试：每种 `view` 类型 `view → pb → 二进制 → pb → view` 前后相等。
4. 兜底测试：客户端收到不认识的 `Step.kind`、`Message.body` 分支与 enum 值时，显示 `summary` 或 `text`，不报错。
5. 无界面集成测试改用 `meerkat-client` 走 `/v1`：读 catalog、新建会话、发消息、收到 `updates` 并读到回复；图片上传与下载走 `bytes`。
6. 用户手动在真机上走一遍手机的主要流程：配对、会话列表、新建与继续会话、审批、图片、relay。

## 留给 builder

- `.proto` 的文件拆分、包名、字段名与编号；`Request` / `Reply` 内部的 oneof 组织。
- Rust 与 Swift 的生成方式（本地插件还是 Buf 远程插件），以及检查脚本的写法。
- `view` 类型的具体形状，以及与现有 `HostView`、`Transcript` 的关系和迁移顺序。
- Markdown 解析放在 desktop 后，缓存与线程的安排。
- 共享样例的存放位置与格式（二进制加 textproto 对照）。

## 本文的判断（未经用户逐项确认）

- `.proto` 放顶层 `proto/`，生成代码提交入库。
- 业务协议使用 `/v1`。
- `meerkat-protocol` 里手写 `view` 类型与生成的 `pb` 类型分开，转换集中在一处。
- `Step.summary` 作为必填的兜底字段。
- 握手与配对消息一起改为 protobuf，全协议只有一种编码。
- 压缩预留 deflate，协商字段放在 `Pair` / `Hello`，标记放在 `Frame`。
- 结构化事件的新字段按 ACP 命名，有生产方时再加，不预留；ACP 不作为传输。

## 文档同步（实施时）

- [远程控制协议](../../../../crates/meerkat-host/src/protocol/README.md)：改为描述 `/v1` 与 `.proto`；`schema/` 下的 JSON Schema 与 `host_core/tests/schema.rs` 删除，由 `.proto` 与往返测试代替。
- [通信架构](../../../architecture/communication.md)：§2 的「JSON → WebSocket text」改为 protobuf binary；「单条业务消息上限为 64 KiB」已过时（代码中为 128 MiB），一并修正。
- [Remote Agent Host](../../../architecture/remote-agent-host.md) §7：协议示例改为指向 `.proto`。
- iOS [客户端架构](../../../../ios/docs/architecture/ios-client.md)：协议层改为生成代码。
- `AGENTS.md`：补生成命令与 `buf lint`。
- [架构文档索引](../../../architecture/README.md)：加入本文。
