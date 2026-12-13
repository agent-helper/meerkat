# GPUI 与 Web 原型设计约定

本文约定 React 原型如何对应当前 Meerkat desktop。桌面实现使用 Rust + GPUI Kit，不嵌入 WebView；Web 原型用于沟通布局、文案和状态，不是产品运行时。依据为仓库当前源码与锁定的 [GPUI Kit 依赖](../../Cargo.toml)，更新于 2026-11-15。

此前的 egui 对照文档已由本文替换。历史设计中引用的 egui 限制不再作为当前原型规则；历史测试结果仍只证明当时被测实现。

## 1. 状态与更新

React 原型通过组件 state / reducer 表达交互。桌面业务状态由 [State](../../src/state.rs) 和 [Action](../../src/tray.rs) 管理，GPUI Entity 保有输入、焦点、滚动等界面状态，事件驱动相应 view 更新。原型中的状态组合应能映射到实际业务动作，不把后台操作写成只改变按钮外观的模拟。

Host 是独立服务。桌面经 `meerkat-client` 访问本机或远程 Host；UI 能直接读桌面 State，但不能直接读 Host 内部状态、修改远程文件或调用远端机器的本机文件选择器。

## 2. 布局与组件

| 原型表达 | 当前桌面对应 | 设计约束 |
| --- | --- | --- |
| Flex 行、列、剩余空间和收缩 | GPUI `div`、flex 布局和尺寸约束 | 根据真实组件的布局能力实现，不沿用旧版“所有列必须固定宽度”的限制；窄 pane 要检查收缩、换行和溢出。 |
| 搜索框、多行编辑 | Kit `InputState`、`TextareaState` 与 `Textarea` | 焦点、IME、选区、粘贴和快捷键由实际输入组件验证，不能从浏览器表现推定。 |
| 长会话列表、消息流 | Kit `VirtualList` 与稳定条目身份 | 只布局可见范围；筛选、键盘导航、滚动定位共用结果。原型的全量 DOM 不代表生产实现。 |
| 菜单、Tooltip、弹窗和详情面板 | Kit 菜单/overlay 组件及应用的 pane 面板 | 说明打开、关闭、Esc、焦点返回和多 pane 归属；不要只画悬浮层。 |
| 图标、图片、Markdown 和 diff | Kit 图标资源、图片和文本组件，以及 transcript/activity 展示 | 使用已有组件和素材；CSS、DOM 或浏览器插件的效果需要找到对应 API 后才能承诺。 |

实现入口见 [GPUI 工作区](../../src/gpui_dev.rs)、[历史列表](../../src/gpui_dev/history.rs)、[消息流](../../src/gpui_dev/transcript.rs)、[设置](../../src/gpui_dev/settings.rs) 与 [面板布局](../../src/gpui_dev/panel_layout.rs)。优先使用 Kit 的行为实现，应用负责业务动作和视觉呈现。

## 3. 视觉与动画

主题颜色与字号以 [theme.rs](../../src/theme.rs) 为准，完整桌面端视觉规则见 [Meerkat Desktop 视觉规范](visual-guidelines.md)，Kit theme 的安装见 `gpui_dev::install_theme`。原型 CSS 应表达相同的角色和层级；不能把浏览器截图中的像素值直接当成所有平台的最终几何。

发送、pane 提醒和桌面精灵有各自的动画生命周期，见 [发送动画](../../src/gpui_dev/send_motion.rs)、[pane 提醒](../../src/gpui_dev/attention.rs) 和 [精灵窗口](../../src/gpui_dev/pet.rs)。动画必须有停止条件，并遵守减少动态效果设置；窗口隐藏、精灵动画暂停后不通过轮询保持 UI 唤醒。托盘始终是静态图标。

玻璃背景属于平台集成：macOS 侧栏通过 [AppKit helper](../../src/macos.rs) 设置原生背景。原型可以标注预期效果，但不能据此推定任意组件支持 `backdrop-filter`，也不能推定 Windows 呈现相同效果。

## 4. 原生边界与验证

托盘和精灵右键菜单由 `tray-icon` / `muda` 管理，文件选择使用 GPUI 或平台 API；主窗口与精灵是独立原生窗口。多显示器位置和缩放见 [窗口 placement](../../src/gpui_dev/placement.rs)。这些行为不能在网页预览中验收。

HTML 可访问性、系统文本服务、跨应用拖放、IME 和系统通知都需要平台验证。原型可表达预期交互，但不能替代 macOS / Windows 的实际验收，也不能把某个平台结果推广到另一平台。

纯计算与 State 行为通过 Rust tests 验证；输入、焦点、几何和事件需要针对实际 GPUI view 验证，已有覆盖范围以测试与源码为准。原生验证仅在明确要求时运行，使用隔离配置。

## 5. 原型交付清单

- 展示正常、加载、空、失败、离线、单/多 Host 与远程 Host 状态。
- 为交互控件明确 hover、pressed、focus、disabled，以及键盘入口和取消方式。
- 检查窄 pane、长标题、大量条目和分屏；标出滚动归属与虚拟化需求。
- 将原生菜单、文件选择、通知和窗口背景标注为平台行为。
- 组件与动作名称对应当前 GPUI / State 实现；新增能力先核对实际 API。
- Web 原型可交互和 GPUI 原生验收分别记录，不互相代替通过结论。

跨端通信架构见 [通信架构](../../../docs/architecture/communication.md)。早期交互原型已移至独立项目 `meerkat-desktop-prototype` 维护。
