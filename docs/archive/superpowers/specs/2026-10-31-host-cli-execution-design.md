# Host 服务化与标准客户端设计

> 2026-11-06 分发更新：Win/Mac 固定由 desktop 随包提供和管理独立 Host，Linux 保留独立 CLI。desktop 更新与 Host 服务更新分开，任务运行时需明确确认中止才更新，详见 [随包分发设计](2026-11-06-bundled-host-design.md)。


日期：2026-10-31。状态：用户已确认产品架构与通信方向；下文标为工程选择的细节是实施建议。macOS 本机服务与 desktop 切换已实施，随包分发已落地；真实重新登录恢复待验；远程 desktop（配对、LAN/relay 连接）与 desktop 同时使用多个 Host 已实施，其他平台仍为后续任务。2026-11-01 起 Host 改为独立分发（desktop 不再随包携带，在线或从文件安装）、退出时可配置停止 Host、远程 owner 可停止 / 重启 / 开关自启动，见 [Host 独立分发设计](2026-11-01-host-distribution-design.md)；冲突处以该文为准。

## 意图与决定

Host 是 server，作为独立 service 运行；desktop 与 mobile 都是标准 client。客户端可以随时连接、断开和退出，Host 持续处理业务。desktop 自带 Host 服务程序用于首次本机初始化，独立 host-cli 负责安装与管理同一种服务。两种分发方式不产生两套默认执行中心。

本文替代早期的“desktop 进程内通信”“本机 Host 随 desktop 运行”以及早期版本的“CLI 另起配置目录、首轮不做系统服务”。吸收状态 owner、执行权与恢复原则，不引入自有 Agent loop。

## server、service 与进程

| 名称 | 定义 |
|---|---|
| Host server | 接收客户端协议、拥有业务状态并调用 Harness 的服务端程序 |
| Host service | 安装在一台机器上、由系统服务管理器监督的 Host server 实例 |
| Host core | `crates/meerkat-host` library：会话、队列、审批、执行与持久化；可继续在服务进程内使用线程和内部 channel |
| host-cli | 顶层 `host/` 产品；可前台 `serve`，也可安装、启停、查询服务及管理设备 |
| desktop / mobile client | 保存客户端偏好、连接与呈现投影、发送协议操作，不拥有执行生命周期 |
| Harness | Host 所在机器上的 Claude Code / Codex，管理其原生 Agent loop 与工具执行 |

分发的“包含 Host”不表示进程内调用：desktop 包携带 Host executable。独立 CLI 安装也提供该程序。Host 默认按宿主用户权限运行，不默认 root / LocalSystem。

## 当前实现与目标分开

当前 `host/` 提供独立 `meerkat-host` executable，macOS 由 LaunchAgent 管理；desktop 经 `meerkat-client` 以本地 IPC 连接，不依赖 Host 执行实现，退出只断开连接。macOS app 随包携带 Host，安装到稳定用户目录；CLI 与 desktop 共用 service-manager。iOS 沿用 `/v1` protobuf。真实 launchd 手动生命周期与原生 diagnostics 已验证，真实重新登录恢复尚未验证。desktop 可经配对链接配对远程 Host，经 LAN 地址或 relay 以固定证书 TLS 与设备密钥（macOS Keychain）连接，认证后核对 HostId；窗口同时列出所用的全部 Host，以 `(HostId, session)` 路由操作、草稿、通知与缓存，一个 Host 离线不影响其他，可断开本机 client 而不停服务。Linux x86_64 的 systemd 用户服务后端（CLI 安装管理、Avahi 广告）已实现，测试与真实 systemd smoke 已在 Linux 实机通过，Avahi、常驻与开机恢复、desktop / iOS 联调尚未验证；Windows 的 Named Pipe 本地 IPC 与当前用户计划任务后端已实现，尚未在 Windows 上验证。

目标：desktop 不依赖 Host 执行实现，只依赖 client、protocol 与展示用的纯类型/工具。内部 `HostCommand`、`HostEvent`、`HostView` 可以保留在 Host 内，不序列化为公共契约。移除 desktop 对 Host 的直接调用后，不保留运行时“本机回退进程内”的第二条业务路径。

## 拓扑与职责

```text
本机 desktop ── local IPC ── 本机 Host service ── 本机 Harness / 项目
     │                            ↑
     ├── WSS / relay ── 远程 Host service A ← mobile
     └── WSS / relay ── 远程 Host service B ← 其他 client

host-cli / desktop 本机安装入口 → 共用 service manager → 系统服务管理器
```

- Host 统一拥有项目、runtime 路径与探测、插件、会话、队列、审批、worktree、设备身份、relay 配置与持久化。Agent 凭据使用 Host 服务账户的环境，客户端不上传自己的登录凭据。
- 请求目标 Host 的项目路径属于该机器，远程路径不能交给客户端本机文件 API。Host 返回文件预览内容；本机打开文件、复制、选择图片、系统通知、窗口、托盘与精灵属于 client。
- 不透传任意 Harness RPC，不对未运行的 Host 直接写业务文件。服务安装配置与 Host 业务配置分别管理。
- `HostCommand` 是服务内部机制。网络与本地入口都经过解码、身份校验、应用授权和同一业务规则。

## 产品目录与共享范围

顶层产品目录采用 `desktop/`、`host/`、`relay/`、`ios/`。`host/` 交付 Host server executable 和管理 CLI，不以 CLI 交互形式命名产品；原 `server` 目录改名为 `relay/`，避免与 Host server 混淆。`crates/meerkat-host` 继续是业务 library，Rust package/bin 名称不因目录名变化而自动更改。

## 安装、发现与默认实例

以“当前 OS 用户 + 规范化 Host 配置目录”为实例键。默认实例沿用既有 Host 配置与密钥位置，保留项目、设备和身份；不因安装来源不同创建新默认实例。显式 `--config-dir` 可以创建测试/高级实例，使用独立锁、endpoint、服务标识，不自动认领默认 `meerkat-link`。

1. desktop 启动先查服务注册与本地 endpoint，完成身份和协议握手后连接。
2. 已安装但停止：通过共用 service manager 启动，等待就绪；启动失败展示原因，不另起副本。
3. 尚未安装：由 desktop 随包程序初始化用户级服务，再启动并连接；不要求另装 CLI。已配置为只连接远程时跳过本机安装/启动。
4. desktop 和 host-cli 并发初始化由安装锁与实例锁串行化；记录安装来源与受管 executable 版本，但客户端不拥有进程生命周期。
5. desktop 退出仅断连；停止/重启 Host 为独立显式管理动作，并说明运行任务受影响。

工程选择：安装程序复制到稳定的用户数据目录下唯一的程序目录（`Meerkat/host/bin/`），服务注册不指向 DMG、下载目录或易被移动的 app bundle。不支持多版本并存：同一用户的各实例共用这一份程序，程序路径固定，升级不改服务注册里的路径。版本号与安装来源只作描述，记在程序旁的 `program.json`；是否需要替换按程序内容判断，不按版本号，同一版本号的不同构建（如开发构建）照常替换。替换会影响共用程序的所有实例：还有其他实例在运行时拒绝替换，需先停止它们。desktop 与 CLI 使用同一安装清单和管理实现。移除桌面包不自动卸载服务；卸载服务不默认删除业务数据。首轮自动登录启动默认关闭，由用户配置；会话期间启动的服务仍独立于 UI 存活。

## desktop 如何管理本机 Host 与配置

共用 `meerkat-service-manager` library，desktop 与 host-cli 都直接调用；desktop 不 shell-out CLI、不解析 stdout。library 只管理安装清单、受管 executable 与 OS 服务，不链接 Host core、不执行会话业务。desktop 管理远程 Host 的业务配置仍走协议，不能通过本机 service manager 操作远程 OS。

| 内容 | 权威 owner | 修改路径 |
|---|---|---|
| Host 业务配置：runtime、项目、设备、relay、worktree 等 | 运行中的 Host | 本地/远程统一请求 → 授权与校验 → Host 原子保存 → 应用或返回待重启 |
| 安装配置：executable 版本、配置目录、服务注册、自启动 | service manager | desktop/CLI 调 library；服务停止时也能操作 |
| 客户端配置：窗口、外观、连接列表、草稿 | 各 client | 各自保存，不写 Host 文件 |

保留独立 `host.json` 及现有 devices、projects、relay 等专用文件，不强行合并成一个大文件。协议变更携带 `expected_revision`，Host 串行裁决；过期返回 conflict 并要求重读，避免两个客户端覆盖配置。回复区分 `applied` / `restart_required` / error；保存失败明确上报，不声称已生效，不用内存成功掩盖落盘失败。能热更新的字段直接应用；需要重启的字段保存为 pending，回复生效时点，不自动中断任务。

正常设置操作不采用“desktop 编辑 host.json 然后重启”的流程。Host 不运行时先启动再通过协议修改；启动失败导致无法请求时，可由用户停服并手工修复配置，修复前备份，禁止 UI 在后台覆盖。Host 启动遇到配置损坏须报告失败/受限状态，不能静默以空配置覆盖原文件。

重启是明确的管理动作，desktop/CLI 共用相同流程：Host 在自身线程内关闭准入并检查 busy，空闲时发出绑定 epoch/generation 的 30 秒维护 lease；调用者准备好安装步骤后，用 lease 提交 commit_shutdown，由 Host 自行进入不可逆关闭并返回确认。准备失败/调用者断连可 cancel；未 commit 的 lease 到期自动恢复准入。过期或跨 epoch 的 commit 被拒绝，不能继续向 OS 发 stop。commit 后不恢复准入，等待清理完成；清理失败按退出状态报告，不能假装仍可接收业务。显式停止活动任务需用户明确选择取消任务，不能由升级预检隐含授权。第一轮远程 client 不提供远程 OS 服务安装/升级，远程业务配置与配对管理由 owner 协议处理。

## service 管理与自启动

| 平台 | 目标 | 验收边界 |
|---|---|---|
| macOS | 当前用户 LaunchAgent | 第一阶段真实验证；用户登录后运行，不能声称无人登录的系统开机服务 |
| Linux x86_64 | systemd user service | 后续实机验证；无人登录常驻需部署者显式配置 lingering 等宿主策略，不自动提权 |
| Windows | Named Pipe + 当前用户计划任务（登录触发、LeastPrivilege） | 已实现，后续实机验证；不默认用 LocalSystem 运行用户 Agent，服务账户/管理员安装另写部署设计 |

自动启动是 Host 实例的安装设置，desktop 与 CLI 显示同一结果。注册、手动 start/stop、异常重启和自动启动策略须区分。显式 stop 不得被监督器立即拉起；异常退出按退避策略重启，业务不确定输入不因进程重启重发。`serve` 前台调试不自我 daemonize，也不自行再套一层重启循环。

## 统一应用协议，多种传输

| 连接 | 传输 | 身份 |
|---|---|---|
| macOS / Linux 本机 | UDS byte stream | 私有 endpoint + OS peer 用户校验，本机 owner |
| Windows 本机 | Named Pipe byte stream | 限定用户 SID 的 ACL + 对端校验，拒绝远程 pipe client |
| 远程直连 | `/v1` WSS | 主机证书固定 + 配对设备认证 |
| relay | 既有中继 payload | 既有 Host/device 身份，应用协议不另造一套 |

UDS / Named Pipe 统称 local IPC，不用 localhost TCP 代替，也不在其上强制套 WebSocket。本地和远程共享 `ClientMessage` / `HostMessage`、请求关联、错误与业务处理；握手的身份凭据按 transport 区分，profile 与权限分别协商。local-only Host 无需开启 WSS、Bonjour 或配对才能供本机 desktop 使用。

工程选择：local IPC 使用 `u32 big-endian length + protobuf Frame`；长度 1..=128 MiB，与现有 `MAX_MESSAGE` 上限一致，读取前验证长度，限制连接数与并发缓冲，不能按声称长度无界分配。UDS 放短私有运行目录，目录 0700、socket 0600；实例持锁后才清理自己遗留的 endpoint，不能通过符号链接误删其他路径。Windows 后端不得复用只接收激活指令的 desktop pipe。

握手报告持久 Host ID、每次运行 epoch、协议 revision、服务版本、profile、权限与能力。Host ID 不以机器名、PID 或 endpoint 替代；同一个 Host 经 IPC/LAN/relay 连接不能变成三个逻辑 Host。不兼容明确报错，不回退内部 API、不自动覆盖服务、不复制实例。产品未发布仍同步修改各端，不承担旧 wire 格式兼容。

profile 决定投影，role 决定权限，desktop profile 不等于 owner。沿用远程 Host 设计的 controller / owner 规则：本地同用户 IPC 为 owner，首次 CLI 配对缺少 owner 时默认 owner，之后默认 controller，可显式指定。撤销/降级对在线连接立即生效，网络 owner 不能降级最后一个 owner，本机管理可兜底。旧设备迁移默认 controller，不悄悄提权。

## 客户端读模型与多连接

`meerkat-client` 是 Rust 协议客户端，供 desktop、Host 管理 CLI 与 Rust 集成测试复用。iOS 使用 Swift、未来 Android 使用 Kotlin 实现，各端只共享 `proto/` 契约与生成类型，不通过 FFI 复用 Rust client。

新增 `meerkat-client`，负责 transport、握手、请求 ID、超时、断连、重连及订阅读取。desktop 通过 State/Action 应用 client events，收到变化才 request_repaint，断连保留只读缓存并提示数据陈旧，不安排 UI 轮询。

protobuf 定义独立的 desktop 投影、操作与管理请求，覆盖当前 desktop 的实际功能，不发送 `HostView` 内存结构。大历史/工具输出按页或按需读取；流式使用 revision 与有界增量，丢失或不连续重新读取。客户端可以在自己的读模型内使用 Arc 结构共享，跨进程不承诺零拷贝。

当前 Host 中全局 `Presence`、shown history、locale、读取游标等须分类：查看对象、分页、语言和订阅归连接/客户端；会话执行与待审批归 Host。客户端 A 切会话或退出，不得修改 B 的查看对象、取消 B 的配对流程、打断 Agent 或丢弃审批。断连只释放该连接的临时读取/订阅资源。客户端离线时 Host 挂起需要审批的操作，遵循原生 Harness 的超时/失败契约，不自动同意或拒绝。

desktop 保存多个 Host 的连接信息，以 `(HostId, session identity)` 路由动作、草稿、attention、通知和缓存；单 Host 场景保持简洁。Host 离线不影响其他 Host。client locale 不再作为全局 `SetLocale` 修改另一客户端看到的状态。

## Agent 执行权与 OpenClaw 参考落实

单 Host 为真实原生会话身份的执行 owner：provider + native session ID；未绑定 native ID 时使用稳定内部 ID，绑定时检查冲突。Resume/Join 不绕过占用裁决，Fork 为新身份。外部 CLI / 其他 Host 的占用仍遵循 Harness 能力，不宣称跨进程全局互斥。

发送、排队、Steer、撤回、取消、审批在一个应用层裁决，不在 IPC / WSS 入口重复实现。Input ID、queue item、native turn 与 worker generation 保持关联；旧 generation 不得终结新执行。accepted、排队、执行终态与资源释放是不同事实，原生完成事件决定终态。

Host 断线不等于 Harness 完成。回复丢失先查询状态；同 epoch 按既有去重契约重试。Host 重启更换 epoch，旧请求返回 host_restarted；不对结果未知的输入自动重发。首轮不增加完整事件重放、SQLite 或跨重启去重库。

## 关闭、恢复与升级

显式 shutdown 返回结果：停止准入与队列派发，拒绝待处理请求，按 adapter 契约取消并等待执行清理，关闭 watchers、网络和 link，flush 后释放锁。Drop 只兜底；bin 按清理失败退出，信号 handler 只通知正常控制流程。工程默认清理预算 15 秒，超时报告未确认终态并进行已有进程监督范围内的强制清理，不假装原生成功。

宿主重启后服务重新启动，保留身份、设备与持久化配置，重读可恢复事实；这不是恢复原内存执行或自动重跑任务。不能因控制客户端超时、退出或失联触发 Host shutdown。

升级由 desktop/CLI 的共用管理流程显式执行：先检查兼容性与活动任务；有运行/排队/待审批工作则拒绝自动切换，用户先处理或显式停止。新版先完整复制并验证到暂存目录，经维护 lease 提交关闭，确认进程正常退出后把程序目录整体换成新版（旧程序暂留为 `bin.previous`）、启动、就绪校验；失败换回旧程序与注册信息，成功后才删除旧程序。换目录中途中断时，下一次取得安装锁的管理操作先补完或撤回：程序目录缺失则换回旧程序，两者都在则保留新版并删除旧程序。服务监督采用失败重启，正常的协议关闭不触发自动拉起；若清理失败发生异常重启，升级流程检测到 epoch/PID 变化就中止，不能覆盖正在运行的实例。未 commit 的失败撤销 lease，已停止后的失败恢复旧程序并启动。仅支持本文未引入不可逆数据迁移的版本回退，不承诺任意数据格式降级。desktop 更新本身不触发 Host 强制重启。协议不兼容且无法排空时停止自动升级：提供用户显式停服后的离线升级流程，不能猜测 idle 或自动强杀；管理器可通过 OS 检查安装/进程状态，但不能把该状态当作任务空闲证明。

## 三个独立 IPC 与迁移

- desktop activation endpoint：仍属于 UI 单实例锁，只负责打开已有窗口。
- Host 业务 endpoint：服务实例锁保护，供 desktop 与 CLI 使用统一协议。
- `meerkat-link` endpoint：由默认本机 Host service 持有，接入官方会话；desktop 不再创建或删除。额外隔离实例显式禁用默认 link 接入，避免争用。

迁移 Host 配置沿用现有文件与原子保存，不并发读写两份权威文件。升级过渡期检测旧 desktop 是否仍持有原单实例/link 资源，提示先退出旧版，不能运行新旧两个 Host。桌面语言、外观、窗口与精灵仍是 desktop 配置。共享纯类型/渲染工具按依赖方向搬出 Host，最终 desktop 不链接 adapters/runtime/effects 等执行实现。

## 范围、顺序与验收

第一阶段：macOS 服务生命周期、本地统一协议与完整 desktop 客户端迁移；既有 iOS 协议联调不退化。第二阶段：远程 desktop、多 Host、角色与手填配对、完整远程管理。第三阶段：Linux x86_64 部署与 Windows IPC/后台启动真实验收。第一阶段仅交付 macOS；Windows 在本地 IPC 与服务迁移完成前暂停新架构发布，保持编译不代表运行行为已验收。执行语义与故障测试随各阶段落地，不单独进行无边界大重构。

必验：desktop 退出任务继续；新 client 重连读取同一执行；desktop/CLI 同时初始化仅一个 Host；服务版本不匹配不另起副本；默认 link 只由 Host 持有；客户端查看状态互不覆盖；无客户端审批保持等待；同会话输入/取消/审批竞争；回执丢失与重启；服务停止和自动启动策略；正常 idle 无轮询 UI 唤醒。

不做：自有 Agent loop、通用设备能力、复杂全局调度、完整事件重放、relay E2E（仍按现有状态另项处理）、ARM64 Linux。平台尚未验证必须保持未验证标记。

## 实施时检查

遵循根 AGENTS.md 与 iOS 专属约定。新增包加入定向 test/clippy；改 proto 运行 `scripts/gen_proto.sh`、`scripts/check_proto.sh`，Rust/Swift 生成代码提交。正常构建不启用 diagnostics，其 clippy 单独检查；原生 UI 验证按用户请求使用隔离配置。文档运行 `python3 scripts/check_doc_links.py`。
