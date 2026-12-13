# Mobile 变化订阅与增量读取

MOBILE 客户端在已认证的 Iroh 控制流上订阅变化。通知用于触发读取，Host 返回的快照决定客户端展示的内容。消息定义见 [Host 业务协议](../../crates/meerkat-host/src/protocol/README.md#mobile-请求与订阅)。

Host 先注册订阅，再确认。客户端收到确认后读取快照。后续通知只表示快照可能失效。刷新期间收到通知时，刷新结束后至少再读一次。断线释放订阅，重连后重新订阅并取快照。

## 增量读取

快照条目带绝对位置 `index` 和版本标签 `v`。客户端用 `Since` 描述已有窗口，Host 从第一个变化项返回数据。若只有最后一条文本增长，Host 可用 `Append` 返回新增内容。窗口无法接续时客户端整页重读。字段见 [conversation.proto](../../proto/meerkat/v1/conversation.proto)。
