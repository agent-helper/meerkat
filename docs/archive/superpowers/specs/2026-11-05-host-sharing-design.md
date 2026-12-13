# 向远程设备分享主机（P3）

日期：2026-11-05。状态：用户已确认（2026-11-05）。

## 意图与已确认行为

本文记录向已配对的远程设备分享其他主机的早期设计。

用户已确认：**设备离线时保留分享，下一次连接再提示**。

在 desktop 设置 → 某台主机 → 远程控制中，对已配对设备点“分享主机…”，勾选当前 desktop 以 Owner 身份连接的其他主机。接收设备看到“要添加 <主机> 吗？”，接受后才获得目标主机的 Controller 权限。拒绝或不处理不添加主机。来源与目标主机都显示等待状态并可撤回；拒绝后保留说明并可清除。接受后的设备可以在目标主机上单独踢出，不影响它与其他主机的配对。

术语：A 是投递邀请的来源 Host；B 是被分享的目标 Host；D 是接收设备；M 是发起分享的 desktop。M 必须拥有 A 和 B 的管理权限，D 已与 A 配对。

## 范围与约束

- 修改 protobuf、Host、Rust client、desktop、MeerkatKit 与 iOS UI。desktop 也可作为接收设备，不把 mobile 类型视作权限依据。
- 复用现有设备 P-256 密钥、指纹固定的 TLS、直连优先与 relay 兜底、State/Action、原子保存和资源订阅。不引入账号、云端通知服务或 Host 间常驻连接。
- 分享只授予 Controller，不转移 Owner。来源、目标、接收设备的标识都绑定完整公钥/HostId，不能用名称、地址或短编号替代。
- 接受前不写入 B 的正式设备名单，不允许读取 catalog、会话或管理资源。
- M 退出不丢失已投递邀请；A、B 重启不丢失状态。iOS 后台不维持 socket，重新进入前台连接后补读。
- 不改动其他会话正在编辑的图片、照片协议与 iOS 工程配置；如果实施确实需要修改共享文件，只提交自己的具体改动。
- 不在这一项目实现系统通知发送。接收提示出现在应用内。

## 持久化与状态权威

以下是实施者提出的技术选择，尚非用户单独指定。

B 持有授权的唯一权威；A 保存待投递的通知与设备回答，不能代 B 授权。两台 Host 的本地记录均原子保存。跨主机没有原子事务，界面必须表达部分完成与重试，不能用 optimistic success 掩盖失败。

B 的 share 记录包括：不可猜测的 256-bit share_id、创建请求 mutation_id、创建 Owner 的主体、A 的身份和显示名、D 的完整公钥与初始设备信息、Controller 角色、revision、状态、创建时间，以及接受后的 device_id。A 的 inbox 记录包括同一个 share_id、B 的指纹/HostId、名称、可达地址和可选 relay、接收者在 A 的 device_id/完整公钥、创建 Owner、revision 和投递状态。不复制私钥、pairing code 或 relay Host token。

B 的状态：prepared → offered → accepted / rejected / cancelled；prepared 也可取消。prepared 只表示已登记、不可兑换，直连与 relay 均只允许 offered 兑换。下文 pending grant 泛指尚未完成的准备/投递记录，兑换门槛始终是 offered。accepted 的记录保留来源信息，普通设备撤销后额外记为 revoked，防止旧接受请求重新授权。终态不可回到 pending；重新分享必须用新的 share_id。普通设备移除也要使该公钥未完成的相关邀请失效，不能通过旧邀请重新添加。已有正式配对时返回 already_paired，不降级/覆盖原有角色、别名与来源。

A 的投递状态区分 staged（仅创建者可见）、pending（可提示设备）、accepting、accepted、rejecting、rejected、cancelling、cancelled；最终授权状态以 B 为准。来源取消/设备拒绝但暂时连不上 B 时，保留操作进度，不假称 B 已撤销。创建过程未完成的条目不会提示设备。

待接受邀请不因离线或重启自动过期。为防止无限积累，建议每台 Host 最多 256 条未完成邀请、每台设备最多 32 条；同一 A/B/D 的 pending 分享去重。到上限显式拒绝新增，不能淘汰未处理邀请。终态清理不删除防重放所需的 tombstone；存储格式带版本，损坏不覆盖。

## 创建、投递与恢复

1. M 从 A 的 Owner 设备列表取得 D 的公钥；再次由 A 校验设备仍存在、调用者仍是 Owner。
2. M 用同一个 mutation_id 在 B 创建 prepared grant。B 校验 Owner、revision、远程入口可用、设备公钥与重复请求；保存成功才返回 share_id 和描述。
3. M 在 A 保存 staged 投递，再将 B 的 grant 激活为 offered，最后将 A 的条目标为 pending。B 激活后 A 发布仍可能失败：此时 B 留在 offered，A 保持 staged、不会向设备显示，也不能向用户报告分享成功；重试继续发布或取消。这些动作均幂等。M 保存未完成操作的 journal；应用重启且相关 Host 连接恢复时重试，不依赖 UI 帧驱动。
4. 最后一步失败时显示“分享尚未完成”，提供重试/撤回。B 已登记但 A 尚未投递的记录可由 B 的 Owner 撤回。只有 A pending 保存成功才显示“已向它分享 … · 等待接受”。
5. A 仅向已认证的 D 返回它自己的 pending 邀请。先建立订阅再读快照，带 revision；断线、缺口和重连触发补读。新增专用 shares 订阅，不把邀请细节广播到 catalog 或其他设备。
6. A/B 对 Owner 投影发布 shares 资源变更，desktop 更新来源行与目标的灰色待接受行。资源订阅不可用时显示功能不可用，不以 UI 轮询补齐。

M 的本地 journal 只存恢复所需引用，不存私钥。创建者失去 Owner 权限时，未完成管理动作失败并显示原因，不绕过授权。

## 接受与首次连接

D 在用户作出接受或拒绝决定之前不连接 B。用户点“接受”后，D 先原子保存本地接受意图（share_id、来源、目标描述），再使用现有设备密钥连接 B，固定 B 的指纹。B 不信任客户端自行声明已接受：新增一个仅限分享兑换的握手入口，以 B 生成的单次随机 challenge 验证 D 的持钥证明。

签名使用单独的 domain（`meerkat-share-accept-v1`），绑定 B 指纹、share_id、D 完整公钥、操作（accept 或 reject，签名不可互换）与该连接的 nonce。字段采用长度前缀的 UTF-8/bytes 编码，Rust/Swift 共用测试向量，不能直接拼接未转义的名称或任意字符串。nonce 单次使用，失败后重试取得新 nonce。

B 串行处理兑换与撤回，重新检查 offered、D 公钥、B 上创建该 grant 的 Owner 主体仍有管理权限、远程入口开启；不通过客户端声明推断 A 上权限仍有效，也不增加 Host-to-Host 同步查询；将 accepted 状态、来源与正式设备记录作为同一持久化事务保存。**不能分别写 share 文件和 devices.json 后宣称原子成功**：实施时将 grants 与设备纳入一个版本化原子存储，兼容读取旧 devices.json；迁移失败不覆盖旧数据。返回稳定 device_id，然后进入现有认证后的连接流程。

若 B 已接受但回复丢失，D 用相同分享和公钥重新证明持钥后取得相同 device_id；不新增第二份记录。被撤销/踢出后相同请求不能恢复配对。

D 将正式 PairingRecord 与待回报 A 的 outbox 作为一个本地事务持久化（outbox 可并入接受意图日志，直到回报确认才清除）后，才在列表加入 B，并向 A 回报结果。回报失败由持久 outbox 在连接恢复后重试，不要求用户重新接受；A 确认保存后才清除 outbox 和接受意图。保存失败显示“已获授权，保存失败”，保留恢复信息，不能重新弹一个会导致重复授权的普通邀请。A 的回报仅作投递状态，设备报告后即停止重复弹出。Owner 投影区分“设备已报告接受，待核实”与 B 已验证的 accepted；M 对 B 的读取结果覆盖过时回报，包括 cancelled/revoked。设备报告不能替代 B 的授权结果。

### relay bootstrap

接受前 D 不在 B 的正式设备名单，但经 relay 联系 B 需要 allow。B 将 pending grant 的公钥加入 relay allow 的并集，**这只允许把加密 TLS 流路由到 B，不赋予 Host 业务权限**。B 的正常 Hello/Auth 仍只查正式设备；待接受设备只能走受限分享握手，不能借此打开 catalog 或管理请求。

B 仅对 offered grant 加入临时 allow（直连兑换同样检查 offered）。撤回/拒绝后从并集移除，若该公钥因其他正式配对或有效邀请仍需要路由则保留。relay 不可用时显示连接失败并保留接受意图，不能回退到不固定指纹的连接。无需修改 relay wire 协议；实现和测试必须验证此判断，若现有 relay 限制不兼容则记录具体差异再调整方案。

## 拒绝、撤回与失联

- D 点“拒绝”立即在 A 持久化回答，不添加本机 PairingRecord；A 仍保留向 B 同步拒绝的工作状态。D 可用同样的受限持钥证明向 B 交付 reject；不能因此获得正式连接。M 下次连接 A/B 时也可代同步，B 对来自 Owner 的拒绝/取消动作校验权限。
- 来源侧撤回：先让 A 原子进入 cancelling 并推送变更，接收端隐藏接受按钮；再请求 B 取消，收到 B 确认后 A 才进入 cancelled。目标侧撤回先取消 B，再同步 A。B 不可达时显示“撤回中”，保持 journal 并重试；此时不能承诺已下载邀请或已发出的接受一定失败。B 是最终仲裁者。
- 接受与撤回竞争由 B 的原子状态转换决定。若接受先成功，撤回返回 already_accepted，界面明确提示“已接受，可在目标主机踢出”，不静默撤销已经建立的配对。
- A 中的拒绝状态显示“拒绝了 <主机>”，可清除展示；清除不产生 B 的授权变更，不清除防重放记录。
- 删除来源的正式设备使其 inbox 不再可读，M 恢复协调时取消相应未完成目标 grant。来源删除、目标断网之间无法保证瞬时跨主机撤销，界面保留同步状态。已经接受的 B 配对继续独立存在，符合按 Host 踢出的约定。
- 停用远程入口拒绝兑换；B 不删除已保存的邀请。重新启用后可以继续处理。

## 协议与能力协商

在 `/v1` protobuf 中增加独立的分享消息定义；生成 Rust / Swift 并提交。Owner 管理操作沿用 DesktopRequest 的 epoch、mutation_id、expected_revision 与服务端主体授权；设备 inbox 与结果回报走已认证 Request；兑换走受限握手。未知字段/操作按现有 unsupported 处理。

服务端显式报告 shares 能力。旧 Host / 旧客户端不出现可用分享按钮，不把没有能力解释为没有邀请。bootstrap 仅允许 challenge 与对应 accept/reject 请求，限制消息大小、并发与握手时限，错误不泄露其他设备的邀请。签名 nonce 不持久化；长期邀请与已接受回执持久化。

Host 负责校验字符串、完整公钥、HostId/指纹一致性、地址、relay URL、列表与帧尺寸。邀请内容只出现在授权的 Owner 与接收设备连接中；普通日志不记录完整邀请、signature 或 nonce。

## 界面

desktop 发起流程沿用原型：设备行“分享主机…”，复选当前以 Owner 连接的其他 Host；已有配对和已有 pending 项不可重复选。每台目标独立显示结果，多选部分失败不回滚已投递成功的邀请。目标灰色行只表示等待，不是正式配对设备。

接收端 desktop / iOS 共用文案和状态：提示显示来源主机、目标主机及 Controller 权限，提供“接受”“拒绝”“稍后”。稍后保留 inbox，可在主机列表的“收到的主机分享”入口再次查看；同一 share_id 不反复自动弹出，重连也不抢占正在进行的审批、对话框或输入。多条邀请逐条处理，不堆叠 modal。接受失败保留重试；只有本地 PairingRecord 保存成功才显示已添加。

iOS UI 遵守 [iOS 约定](../../../../ios/AGENTS.md)，完成后编译并安装到连接的 iPhone；无设备时明确记录真机验证未完成，不使用 Simulator 替代。desktop 原生验证只在用户要求时运行。

## 验证与验收

- 离线 D、M 退出、A/B 重启后邀请仍在，D 重连一次看到且可稍后找回。
- 未接受的 key 即使通过 relay 建立 TLS，也不能认证/访问普通业务；错 key、错 Host、错 share、复用 nonce 均失败。
- pending、accepting、accepted 等状态的保存失败、回包丢失、重试与重启不产生半授权或第二份配对。
- A/B Owner 权限变化、来源设备撤销、B 关闭远程入口、重复分享、已有配对、Owner 角色已有设备均正确处理。
- 撤回与接受竞争、B 离线时撤回、拒绝与撤回重复提交；终态和 revoked 不可重放为 accepted。
- relay allow 是正式设备与有效 pending grant 的并集，删其中一个引用不误删其他配对；无私钥/Host token 穿过分享 DTO。
- inbox 分页/订阅、断线与 revision 缺口、并发多设备隔离、旧版本 capability、安全边界和队列容量。
- desktop State/Action、iOS/Swift 单元测试覆盖接受意图恢复、Keychain 保存失败、同指纹去重与不覆盖已有别名；Host/transport 集成测试覆盖真实握手。
- 检查按根 AGENTS.md 与 iOS README 执行；改 proto 必跑 gen/check_proto，改文档必跑链接检查。真正跨端和 relay 行为不能仅凭编译通过声称已验收。

## 待设计评审确认的实施者选择

1. 无自动过期、容量上限显式拒绝；用户只明确要求离线保留，上限数值由实施者提出。
2. B 保存权威 grant、A 保存 inbox、M 负责跨主机恢复协调；不要求 Host 自建 Host-to-Host 连接。M 不运行时，已投递邀请仍可接受；部分撤回的同步可能延后。
3. 使用受限持钥握手和临时 relay allow；接受前允许 TLS 路由但绝无 Host 业务访问权。
4. 默认授予 Controller，接收端同时覆盖 desktop 与 iOS；与现有“远程设备”概念一致。
5. 设备与 grant 用一个版本化原子存储，避免双文件提交的半授权；需要旧数据迁移与故障测试。

## 设计检查记录

独立 builder check 已完成：补齐 B 的 prepared/offered 兑换门槛、来源撤回顺序与接受回报的持久 outbox；明确设备自报和 B 验证状态的区别。以上均为实施者对已有需求的技术补全，没有新增用户决策。文档链接检查通过；产品代码与协议尚未修改。
