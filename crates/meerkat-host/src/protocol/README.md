# Host 业务协议

Host 与 desktop、iOS 共用仓库顶层 [`proto/meerkat/v1/`](../../../../proto/meerkat/v1/) 的
protobuf 定义。本机 desktop 和 CLI 经 UDS 或 Named Pipe 连接，远程 desktop 和 iOS 经
Iroh QUIC 直连或中继。连接与部署见[通信架构](../../../../docs/architecture/communication.md)和
[Host 远程入口](../remote/README.md)。

## Framing 与会话

- [`frame.proto`](../../../../proto/meerkat/v1/frame.proto) 的 `Frame` 封装
  `ClientMessage` 或 `HostMessage`。发送端使用 `COMPRESSION_NONE`。IPC 以 u32 big-endian
  长度前缀传输 Frame。本机身份由 OS peer 检查确定，业务首帧为 `ServiceHello`。
- 远程连接以 ALPN `meerkat/1` 进入 QUIC peer 控制流。完成 `PeerControl` 配对或认证后，
  client 发送业务 `ServiceHello`，Host 返回当前身份、epoch、profile 和权威角色。
  远程 framing、身份绑定、附件授权及资源预算见
  [统一连接 v1](../../../../docs/protocol/connectivity-v1.md)。
- IPC 与远程业务使用同一 Host dispatcher。DESKTOP profile 处理 `DesktopRequest`，
  MOBILE profile 处理 `Request`、`UpdatesUnsubscribe` 及获准的附件资源操作。
  profile 选择投影和操作范围，连接角色决定授权。

当前 Host 应用协议 revision 为 3，适用于本机和远程的 `ServiceHello` / `ServiceWelcome`。
Iroh 的 `PeerControl` 握手仍使用版本 1，ALPN 为 `meerkat/1`。revision 不匹配时 Host
返回 `revision_mismatch`，需配套更新 Host 和客户端。

## MOBILE 请求与订阅

- `Request` 携带 id 和一种操作。常用读取与修改见
  [`control.proto`](../../../../proto/meerkat/v1/control.proto)，项目、会话与历史读取见
  [`catalog.proto`](../../../../proto/meerkat/v1/catalog.proto)。`Reply` 携带相同 id 和
  `host_now_ms`。带有效 id 的未知请求分支收到 `unsupported` 回复。
- 修改类 control 请求带 epoch。epoch 不符返回 `host_restarted`，同一设备用相同 id 和内容重试
  时返回首个结果，改用不同内容则返回 `id_conflict`。
- Host 注册订阅后返回 `updates_subscribe` ACK，client 随即读取快照。之后
  `Updates { id }` 只使该订阅的快照失效，client 按需重读。刷新期间收到通知时保留 dirty，
  完成后再读一次。断线时会释放订阅。`UpdatesUnsubscribe` 没有回复。正文增量读取见
  [`conversation.proto`](../../../../proto/meerkat/v1/conversation.proto) 的 `Since` 和 `Append`。
- `SessionSourceFilter` 由 client 保存。目录、提醒和更新订阅携带相同的 `source_filter`。
  Host 按会话创建来源过滤，再计算项目预览、总数和分页。只有隐藏来源的条目发生变化时，
  相应的 catalog 订阅不会收到刷新通知。缺省过滤条件包含全部来源。
- 图片 payload 使用原始 bytes。Agent 的自由结构审批详情可作为 JSON 文本分块传输。

## 服务化公共类型

[`host.proto`](../../../../proto/meerkat/v1/host.proto) 定义 `ServiceHello` / `ServiceWelcome`、持久 HostId 与运行 epoch、协议 revision、profile、设备 role 和能力，以及配置 applied / restart_required 结果。本机 IPC 及已通过 peer 认证的远程连接均使用这些消息开始业务会话。

Rust `meerkat-protocol::handshake::negotiate` 是认证后的协商函数，不负责认证：调用者先从 OS peer 或已验证设备记录获得 role，desktop profile 不提升权限。`view` 中的身份与握手类型严格拒绝缺字段、未知 enum、revision 不匹配及矛盾的 role/capabilities。`SessionKey` 按 HostId + provider + 服务会话地址隔离 client 缓存；绑定或发现 native ID 不改变 client key。

[`desktop.proto`](../../../../proto/meerkat/v1/desktop.proto) 已定义根摘要页（项目、稳定服务会话地址、运行/等待状态、能力、错误、attention 和可选 owner 设置）。`HostSettingsSnapshot` 区分 effective / pending；patch 区分字段未修改与 runtime path 显式清除，写请求携带 expected_revision。配置结果 `applied` 与 `restart_required` 不混同。

Rust `view::ClientRequest` / `ClientOperation` 将 wire 转换成独立业务 DTO。修改请求需要 epoch，读取和连接状态查询可以省略。未知操作或模式会被拒绝。服务端通过 `required_role()` 检查授权门槛。`read_only` 表示会话不可控制。只读会话仍可声明 Fork 能力。摘要页最多 200 个会话，且受编码字节预算约束。正文、工具、usage 与审批详情独立分页。

Desktop 的根摘要、提醒和资源订阅也接受 `source_filter`。同一次分页须使用同样的条件。
更改偏好后，client 用新条件注册订阅并从第一页读取。过滤条件属于当前请求或订阅，
所有操作继续使用原有的设备授权。

Desktop 根摘要可附带历史查询。Host 先按会话来源和状态筛选，再按项目（含未关联项目）返回
最近 N 条或最近 N 天活跃的会话摘要。首批页携带各组的匹配总数与预览条数。桌面端展开分组、
聚焦或搜索时可附加项目与文本条件，已打开及可恢复的标签页可按服务地址或 native ID 取回摘要。
搜索中心首批按主机限制匹配条数，用户可加载更多。运行中及待处理会话的摘要仍随根摘要返回，
供桌面通知、标签状态及硬件伴侣使用。
这些条件只属于当前读取，分页游标绑定查询与快照版本。旧桌面请求缺省时仍读原有根摘要，
MOBILE 的 catalog 查询与缺省页长保持原有行为。

## Desktop 会话明细

[`conversation_detail.proto`](../../../../proto/meerkat/v1/conversation_detail.proto) 定义 `DesktopConversation` 与 `DesktopTranscriptPage`。每页至多 200 条正文消息，正文不套手机裁剪规则；`start` / `before` 按正文消息编号，不复用旧 `Item` 的消息/活动混合 index。活动与 usage 的 `after` 位于本页 `[start,end]`，更早页 cursor 为非零 start；空消息页不得带重复读取的早页 cursor。

独立手写 DTO 保留消息 body、图片元数据、diff、子代理指标、工具 input/output、原生调用/turn ID 与可选 usage。缺失指标保留未知，显式零值不丢弃。Host 工具资源 ID 不跨 turn/attempt 复用；原生 ID 独立保存。未知显示 enum 使用 fallback，不将未知状态编码成成功或批准。工具有输出、读到资源版本末尾或拿到 usage 都不等于执行已完成。

工具输出与审批原生 JSON 使用最大 64 KiB UTF-8 字节的分块；游标绑定 Host epoch / session / resource / version / 位置，过期返回 stale_cursor，不能拼接不同版本。审批 JSON 片段拼完后才解析，review token 只由完整版本的最终分块发出。图片引用与可用元数据先传，实际字节独立读取，返回字节长度必须与元数据一致。

`RespondChoice` 仅携带当前 pending 的 opaque choice ID（及必要 review token），不允许任意 Harness RPC；问题类 pending 的 `questions` 为 `PendingQuestion`（header、问题原文、选项 label / description、是否多选、能否自填 `other`、输入是否遮蔽 `secret`），与手机共用；`RespondAnswers` 以 pending ID 关联，每题一条 `QuestionAnswer { index, answers }`（index 为问题在 `questions` 中的位置，answers 为所选选项的 label 或自填文本），DTO 要求非空列表、每题至少一条答案、每条非空白且至多 16384 bytes、index 不重复；条数与是否在选项内（单选一条、`other` 才可自填）由 Host 对照问题检查。两者都要求 epoch；问题不给选择，空白答案也不当作跳过（DTO 即拒绝）。历史消息的空回答仍原样读取，不施加新提交规则。DTO 验证不替代 Host 的规则：Host 按连接角色授权，答案只交给 pending ID 所指的那一项（已撤回或已答过回 `stale_pending`），`RespondChoice` 与 `RespondAnswers` 都与手机的 `respond` 走同一条 Host 路径，按请求 ID 去重（重试回原回执，不再交给 Agent）；回执只在 Host 内存里，不落盘。

## 演进与生成

- `.proto` 由 `proto/buf.yaml` 管理，`buf lint` 用 `STANDARD`。enum 以 `*_UNSPECIFIED = 0` 开头（`COMPRESSION_NONE` 例外）。废弃的旧远程握手和中继管理字段使用 `reserved` 保留原编号和名称，避免误复用。
- 客户端须容忍未知的 oneof 分支、enum 值与字段：未知 `Step.kind`、`Message.body` 按 `summary` 或 `text` 兜底显示，未知的回复结果按 `unsupported` 处理。
- 生成代码提交入库：Rust 在 `crates/meerkat-protocol/src/gen/`，Swift 在 `ios/MeerkatKit/Sources/MeerkatKit/Protocol/Generated/`。改 `.proto` 后运行 `scripts/gen_proto.sh` 重新生成；`scripts/check_proto.sh` 跑 lint 并确认生成代码与 `.proto` 一致。日常 `cargo build` 与 Xcode 构建不运行生成器。
- `ProtocolRevision::CURRENT` 的升级规则：删除或改义字段、改变既有语义、新增对方必须支持的操作时升一；只新增可选字段（旧端按未知字段忽略）不升。`ServiceHello`、`ServiceWelcome` 与 `ConnectionError` 跨 revision 必须保持可解码，否则不兼容的两端无法互相报告不兼容。握手的 `service_version` 是 Host 可执行文件自报的版本（含 build ID），`meerkat-host version --json` 报告同一个 `protocol_revision`；`process_id` 是本次运行的进程号，与 `epoch` 一样随重启改变，只供显示与排查（desktop 设置页本机一行），不作为身份。`os_name` / `os_version` 是 Host 所在机器的操作系统及版本（如 macOS / 26.1、Ubuntu / 24.04、Windows / 11 24H2），进程内只读一次，读不到时缺省；只供显示，客户端不据此判断能力。`config_dir` 是 Host 实际使用的配置目录（显示字符串），供客户端显示与“拷贝路径”，不承诺其中的文件格式。
- 测试：`cargo test -p meerkat-protocol`（帧与各类消息的编解码往返），`host_core::tests::phone_wire`（Host 发给手机的每类条目、字段与 notice 都写进了 protobuf），`crates/meerkat-host/tests/` 中经真实连接的配对、读取与控制。

首期供 `meerkat-ios`（iPhone 优先，Swift + SwiftUI 原生实现）访问 Host，未来可扩展至独立 Android 与 Web 客户端。各端共享 `.proto` 契约和测试样例，不共享 UI 或客户端实现；不透传任意 Provider RPC，不复刻 Codex App Server 协议。远程传输与握手见[统一连接 v1](../../../../docs/protocol/connectivity-v1.md)。Claude Code stdio 控制协议归对应 adapter 管理，不对远程客户端直接暴露。

架构依据：[Remote Agent Host](../../../../docs/architecture/remote-agent-host.md)。

### 标准 client 队列契约（尚未接入 transport）

`desktop.proto` 的 `DesktopQueuePage` 是带 Host identity、会话和 queue revision 的有序待发页，
返回完整文本、图片引用、held-send 与暂停/条目错误；不复用手机端裁剪过的 `QueueItem`。
每页最多 200 项，并受 transport 的 encoded-byte budget 约束；cursor 必须绑定会话和 revision，
过期时拒绝并重读，不能拼接不同版本。缺席的条目可能已发送、已取消或正在 Steer，不能由缺席推断完成。

`DesktopEditQueued`、`DesktopCancelQueued`、`DesktopSteerQueued`、`DesktopResumeQueue`
要求 epoch 与 expected_revision；Host dispatcher 必须将 revision 校验和修改原子裁决。
编辑只原地替换文字，保持 ID、顺序与附件；client 可暂存编辑草稿，但不先移走服务队列条目，
不引入编辑 lease。条目已发送或被另一 client 修改时拒绝过期请求，client 保留未提交草稿。
空文字的编辑需要 Host 检查保留附件，不能清空成无输入项。
读取不暂停业务；开始编辑不阻止条目自动发送，取消编辑也不发送服务修改。
这些是新协议契约，当前 desktop 内部的取出编辑路径仍待切换；DTO 校验不替代真实并发/授权校验。

### 标准 client 会话配置契约（尚未接入 transport）

`DesktopSessionConfiguration` 保留独立的 current、pending、applies、可用选项和原生拒绝原因，
特别是 Codex 的下一 turn 生效与 Claude 的立即生效。配置读取不改变其他 client 的选中会话。
`DesktopModelOptions` 是 provider 共享探测缓存，未知、读取中、成功（包括空列表）与失败分别表达；
最多 200 个模型并受字节预算约束，超出需显式失败，不能裁剪后假称完整。
显示未知 enum 保留原值，不解释为配置已生效、模型读取成功或获得 FullAccess。

权限/模型/effort 写请求要求 epoch 与 session configuration expected_revision，
Host 后续必须原子校验 revision、provider、可用选项和 policy，再交给 Harness；
请求接受、请求拒绝、等待生效与实际生效分别返回或投影。权限写枚举只接受已知的非零值。
client 根据 risk 标志确认风险，选项列表本身不是授权；断开 client 也不撤销已经接受的配置修改。

### 标准 client worktree 与项目管理契约（尚未接入 transport）

`DesktopWorktreeRequest` 提供 catalog 分页、会话 worktree 读取、检查、删除及按 job ID 查询。
路径是 Host 机器的路径，client 不能用本机 filesystem 判断存在性；目录状态区分未知、检查中、
可用、缺失与不可访问。持久记录 owner 的 native_session_id 不冒充服务 SessionAddress。
会话状态独立表达 NotUsed、Creating、Ready、Failed，Ready 必须有实际路径/分支，失败保留原始错误。
未发送的 worktree 选择仍在 client 草稿里，只有首次创建提交才建立执行事实。

读取 catalog/会话状态供 controller；检查和删除、读取管理 job 要求 owner。
检查/删除是 epoch 绑定的操作，删除还带 worktree catalog expected_revision 和显式 force；
Host dispatcher 后续必须原子拒绝 busy/creating，包括 force=true 的请求，不隐含取消运行任务。
job 区分 Queued、Running、Succeeded、Rejected、Failed；物理删除完成才返回 branch_kept（false 也保留），
记录保存失败以 persistence_error 单独返回，不能把 Git 成功当作落盘成功。

`DesktopProjectRequest` 的分页有独立 project catalog revision，增删/导入要求 owner + epoch +
expected_revision。移除项目只移除列表记录，不删除目录。导入来源必须明确且非空、不重复；
异步完成时须检查并发修改，不能用旧快照覆盖其他请求。新增计数描述实际应用的新增项，
持久化失败另报，不伪装为保存成功。job 的每个来源有 counts 或 error，缺失不是“成功的零项”。
Succeeded 要求全部来源成功，部分失败用 Failed 并保留逐来源结果。关闭本机对话框只清 client 展示，
不会删除其他获权 client 可查询的 job。管理 job 读取须再次授权，不能从通用会话投影泄露管理结果。

两类 catalog 每页最多 200 项，并受字节预算约束；cursor 必须绑定 identity、catalog 和 revision，
并发变更后拒绝过期 cursor，不能混合不同版本。DTO 校验仅约束契约，尚未实现真实 Host 并发与授权。
