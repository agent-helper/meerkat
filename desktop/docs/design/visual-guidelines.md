# Meerkat Desktop 视觉规范

版本：v1.0

更新日期：2026-11-20

适用范围：Meerkat 桌面端（Rust + GPUI Kit，目标平台 macOS / Windows）。

本文整理桌面端的颜色、排版、间距、圆角、控件、导航结构与核心页面视觉规则，作为 GPUI 原生实现的视觉基准。与 Web 交互原型（已移至独立项目 `meerkat-desktop-prototype`）的工程边界见 [GPUI 与 Web 原型设计约定](gpui-vs-html.md)。

---

## 1. 依据与规则等级

- **原生真源**：语义色板与对比度约束以 [theme.rs](../../src/theme.rs)（`Palette::LIGHT` / `Palette::DARK`）及 [gpui_dev.rs](../../src/gpui_dev.rs) 的 `install_theme` 为准。
- **项目规则**：本文规定的视觉层级、状态着色策略、圆角阶梯、导航分组与组件形态，是 Meerkat 桌面端的设计约定。
- **平台边界**：窗口控制按钮（macOS 红绿灯 / Windows 标题栏三键）、侧栏玻璃材质、托盘菜单与文件选择器遵循目标系统原生能力，不强制跨平台像素一致。

使用优先级：可读性与操作明确性 → 状态语义准确 → 平台原生惯例 → 项目视觉一致性 → 装饰细节。

---

## 2. 产品视觉方向与核心原则

Meerkat 桌面端是多主机、多分屏的 Agent 工作台。视觉设计的首要目标是让用户在多个并发会话、主机和项目文件之间快速定位状态、顺畅阅读与输入。

1. **中性底色优先，内容高于框架**：主内容区与侧栏以低饱和度中性灰阶建立层级，不以大面积品牌色铺底。强调色（`accent`）只用于主要动作、聚焦态、链接和选中指示。
2. **状态语义克制——“正常不显示，异常才显示”**：
   - 常规内容区域中，Host 已连接时仅显示普通文字，不额外画绿点；连接中/重连用橙色（`warn`），断开/不兼容用红色（`error`），未运行/未使用用弱灰（`faint`），悬停给出原因。
   - **唯一例外**：设置侧栏的主机列表始终在每台主机名右侧展示「圆点 + 状态文字」（已连接绿、连接中橙、断开/不兼容红、未运行/主动断开灰）；进入主机页后页头不再重复状态文案，而是以右侧动作按钮（断开 / 连接）表达当前连接态。
3. **四类状态色严格区分，绝不混用**：
   - **亮橙黄（`waiting` / `waiting-surface`）**：等你处理（待审批、待回答、待确认计划）——实心圆点、Mission Control 角标与黄框、pane 提醒跑马灯。
   - **绿色（`success`）**：正向完成与连接——已连接状态文字、会话完成扫线与 `✓ 已完成`、待审阅空心圈、Mission Control 已完成/待审阅边框（刻意与选中态的蓝色区分）。
   - **琥珀橙（`warn`）**：进行中/警告/中断——连接中、重连中、高风险权限模式、额度 ≤ 20% 剩余、非破坏性中断按钮（如「断开」）。
   - **红色（`error`）**：错误与破坏性操作——失败、断线、协议不兼容、额度耗尽（0% 剩余）、移除/强制退出按钮。
   - **蓝色（`accent`）**：交互焦点与选中——主按钮、输入框聚焦环、选中 pane 顶边 1pt 线、链接。
4. **对比度基线**：遵循 WCAG AA，普通文字与背景对比度 ≥ 4.5:1，大号文字（≥ 18pt）及必要非文字标识 ≥ 3:1。关键组合由 `theme.rs` 单元测试强制校验（`accent` on `bg`、`text`/`muted` on `composer`、深色 `row_active` 与常见表面、`inline_code_text` on `inline_code`）。
5. **浅阴影、清晰边框**：层级主要靠表面明度差与 1pt 边框区分；单层元素最多使用一层外阴影，浮层（菜单、弹窗、弹出面板）才使用阴影。

---

## 3. 颜色与深浅色主题

颜色 Token 在 `desktop/src/theme.rs` 与 `desktop/prototype/src/styles/tokens.css` 双向对应。**颜色变量与字号变量严禁同名**（如按钮背景色使用 `--button-bg`，按钮字号使用 `--fs-control`）。

### 3.1 表面与层级（Surface）

| 语义角色 | `theme.rs` 字段 | CSS Token | 浅色 Light | 深色 Dark | 用途 |
| --- | --- | --- | --- | --- | --- |
| 主内容背景 | `bg` | `--bg` | `#ffffff` | `#1f1f21` | 对话区、设置页正文、弹窗底色 |
| 侧栏底色 | `sidebar` | `--sidebar` | `#f5f5f4` | `#18181a` | 会话侧栏、设置侧栏、右侧抽屉面板 |
| 输入区表面 | `composer` | `--message-input` | `#f5f5f4` | `#2e2e32` | 聊天输入卡片、命令行提示条底色 |
| 浮层表面 | `popover` | `--popover` | `#ffffff` | `#28282b` | 下拉菜单、Tooltip、查找栏、审批卡片 |
| 设置分组卡片 | `group` | `--group` | `#f7f7f6` | `#28282b` | 设置页分组卡片、只读提示条 |
| 表单输入框 | `field` | `--field` | `#ffffff` | `#19191c` | 文本输入框、搜索框聚焦底、滑块数值框 |
| 卡片内按钮 | `button` | `--button-bg` | `#ffffff` | `#3a3a3e` | 设置卡片内次按钮、ComboBox、分段选中项、键帽 |
| 卡片内按钮悬停 | `button_hover` | `--button-hover` | `#f2f2f1` | `#444449` | 上述按钮悬停态 |
| 用户消息气泡 | `user_bubble` | `--user-bubble` | `#efefed` | `#2c2c30` | 聊天模式用户气泡、分段控件底槽、开关关态 |
| 代码块背景 | `code_bg` | `--code-bg` | `#f6f6f4` | `#19191c` | 代码块、文件源码预览、命令详情 |
| 代码块标题栏 | `code_header` | `--code-header` | `#ececea` | `#232327` | 代码块头、Markdown 表头、Diff 文件头 |
| Mission Control 底色 | `mission` | `--mission` | `#deded9` | `#0f0f11` | Mission Control 总览背景 |
| Mission Control 卡片 | `mission_pane` | `--mission-pane` | `#f6f6f6` | `#28282b` | Mission Control 缩略 pane 默认底色 |

### 3.2 文字与前景色（Foreground）

| 语义角色 | `theme.rs` 字段 | CSS Token | 浅色 Light | 深色 Dark | 用途 |
| --- | --- | --- | --- | --- | --- |
| 强调文字 | `strong` | `--strong` | `#0d0d10` | `#f7f7f8` | 页面标题、分组标题、选中项文字、Markdown 粗体 |
| 正文文字 | `text` | `--text` | `#26262a` | `#d2d2d5` | 对话正文、列表项、按钮文字 |
| 次要文字 | `muted` | `--muted` | `#6e6e74` | `#a0a0a6` | 说明文案、路径、时间、图标默认色 |
| 弱化文字 | `faint` | `--faint` | `#9a9aa0` | `#75757b` | 占位符、快捷键提示、未使用状态、代码行号 |
| 侧栏次要文字 | `glass_muted` | `--side-muted` | `#56565c` | `#a0a0a6` | 玻璃侧栏上的分组标题与辅助文字（浅色略加深） |
| 侧栏弱化文字 | `glass_faint` | `--side-faint` | `#747479` | `#85858b` | 玻璃侧栏上的弱提示与缺失目录 |
| Mission Control 文字 | `mission_text` | `--mission-text` | `#4a4a50` | `#b6b6bc` | Mission Control 卡片标签与底部提示 |
| 强调底上前景 | `on_accent` | `--on-accent` | `#ffffff` | `#ffffff` | Primary 按钮、选中复选框图标 |
| 警告底上前景 | — | `--on-warn` | `#ffffff` | `#16161a` | Warning 实色按钮（如「断开」） |
| 错误底上前景 | `on_error` | `--on-error` | `#ffffff` | `#ffffff` | Danger 实色按钮、Windows 关闭悬停 |
| 等待底上前景 | `on_waiting_surface` | `--on-waiting-surface` | `#16161a` | `#16161a` | Mission Control 黄色角标数字 |
| 分组色块上前景 | `on_group` | `--on-grp` | `#ffffff` | `#16161a` | 主机/项目分组色块文字与图标 |

### 3.3 边框、交互与状态色（Border, Interaction & Semantic）

| 语义角色 | `theme.rs` 字段 | CSS Token | 浅色 Light | 深色 Dark | 用途 |
| --- | --- | --- | --- | --- | --- |
| 结构分隔线 | `border` | `--border` | `#e4e4e1` | `#303034` | 标题栏底线、侧栏边线、卡片边线、行分隔线 |
| 控件描边 | `control_border` | `--control-border` | `#c9c9c6` | `#48484d` | 按钮、输入框、复选框、开关默认边框（强于 `border`） |
| 行悬停 | `row_hover` | `--row-hover` | `#e9e9e8` | `#242426` | 列表行、菜单项、标签悬停 |
| 行选中 | `row_active` | `--row-active` | `#d8d8d8` | `#505055` | 侧栏选中会话、当前标签高亮、搜索选中行 |
| 品牌强调 | `accent` | `--accent` | `#2f6fdb` | `#6aa1ff` | 主操作、聚焦环、选中 pane 顶线、链接 |
| 强调柔底 | — | `--accent-soft` | `rgba(47,111,219,0.14)` | `rgba(106,161,255,0.16)` | 聚焦项目徽章、标签、修改徽章、聚焦外圈 |
| 文本选区 | — | `--selection` | `rgba(47,111,219,0.30)` | `rgba(106,161,255,0.35)` | 文本选中高亮 |
| 遮罩 | `scrim` | `--scrim` | `rgba(20,20,24,0.28)` | `rgba(0,0,0,0.45)` | 弹窗背景压暗、分屏弹出面板后方遮罩 |
| 成功 / 已连接 | `success` | `--success` | `#28a745` | `#30d158` | 已连接、任务完成动画、待审阅空心圈 |
| 警告 / 连接中 | `warn` | `--warn` | `#b25e00` | `#ffb340` | 连接中、额度紧张、高风险提示、断开按钮 |
| 等待处理 | `waiting` / `waiting_surface` | `--waiting` / `--waiting-surface` | `#ffb340` | `#ffb340` | 待审批/待回答/待确认计划圆点、黄框、跑马灯 |
| 错误 / 危险 | `error` | `--error` | `#d92d20` | `#ff6961` | 断线、失败、不兼容、删除/移除确认 |

### 3.4 代码、Diff 与查找高亮

| 语义角色 | `theme.rs` 字段 | CSS Token | 浅色 Light | 深色 Dark |
| --- | --- | --- | --- | --- |
| 行内代码底 / 字 | `inline_code` / `inline_code_text` | `--inline-code` / `--inline-code-text` | `#e0f0ed` / `#295c59` | `#213333` / `#a8d6cf` |
| 代码增删文字 | `code_added` / `code_removed` | `--code-added` / `--code-removed` | `#087332` / `#b72a3b` | `#55df85` / `#ff777d` |
| Diff 行背景 | `diff_added_bg` / `diff_removed_bg` | `--diff-added-bg` / `--diff-removed-bg` | `#d0f3da` / `#ffdce1` | `#173724` / `#401f27` |
| 查找命中 / 当前 | `find_match` / `find_current` | `--find-match` / `--find-current` | `rgba(255,212,0,0.35)` / `rgba(255,150,0,0.67)` | `rgba(255,196,0,0.24)` / `rgba(255,150,0,0.59)` |
| 语法高亮 | `code_theme.rs` | `--code-keyword` / `string` / `number` / `function` / `type` | `#a626a4` / `#2e7d32` / `#986801` / `#4078f2` / `#c18401` | `#c678dd` / `#98c379` / `#d19a66` / `#61afef` / `#e5c07b` |

### 3.5 标签分组色板（Tab Groups）

主机分组按主机列表索引取色；项目分组按项目索引偏移 3 位并避开所属主机色；跨主机分屏标签固定使用中性 `grp-8`（「多主机」）。

| 槽位 | CSS Token | 浅色 Light | 深色 Dark | 备注 |
| --- | --- | --- | --- | --- |
| 1 | `--grp-1` | `#2f6fdb` | `#6aa1ff` | 蓝 |
| 2 | `--grp-2` | `#8250df` | `#b392f0` | 紫 |
| 3 | `--grp-3` | `#0f8b8d` | `#4fc1c1` | 青 |
| 4 | `--grp-4` | `#c4660a` | `#f0a050` | 橙 |
| 5 | `--grp-5` | `#c2407a` | `#f080b0` | 玫红 |
| 6 | `--grp-6` | `#2e8540` | `#6cc77a` | 绿 |
| 7 | `--grp-7` | `#a8800a` | `#e0c050` | 琥珀 |
| 8 | `--grp-8` | `#6b6b72` | `#a0a0a6` | 中性灰（保留给「多主机」） |

---

## 4. 字体与排版

### 4.1 字体族

- **界面与正文（`--font`）**：`"PingFang SC", -apple-system, BlinkMacSystemFont, "Helvetica Neue", "Microsoft YaHei", sans-serif`
- **等宽代码与路径（`--mono`）**：`"SF Mono", ui-monospace, Menlo, Consolas, "PingFang SC", monospace`
- **数字对齐**：计数角标、用量百分比、快捷键编号、查找计数、滑块数值、经过时间一律启用 `font-variant-numeric: tabular-nums`。

### 4.2 字号与行高阶梯

| 角色 | Token | 字号 | 字重 | 行高 | 使用场景 |
| --- | --- | --- | --- | --- | --- |
| 页面大标题 | `--fs-title` | `22px` | `600` | `1.25` | 设置页主标题、主机名、欢迎页标题 |
| Markdown H1 | — | `20px` | `600` | `1.3` | 回复 / 预览文档一级标题 |
| Markdown H2 | — | `17px` | `600` | `1.35` | 回复 / 预览文档二级标题 |
| 弹窗 / H3 标题 | — | `15px` | `600` | `1.4` | Dialog 标题、Markdown 三级标题、宠物名 |
| 正文 | `--fs-body` (`--body`) | `14px` | `400` | `1.5` | 对话正文、输入框、单标签标题 |
| 控件与列表 | `--fs-control` | `13px` | `400` / `600` | `1.35` | 按钮、标签、侧栏行、菜单项、设置行标题、分组标题（600） |
| 代码正文 | `--fs-code` (`--code`) | `13px` | `400` | `1.45` | 代码块；Diff 与文件源码使用 `12px` / `1.55–1.6` |
| 次要说明 | `--fs-small` (`--small`) | `12px` | `400` | `1.45` | 设置行副标题、分组页脚、用量窗口、状态行、Tooltip |
| 微标与元数据 | `--fs-tiny` (`--tiny`) | `11px` | `400` / `600` | `1.3` | 侧栏分区头、快捷键提示、分组芯片、来源徽标（`10px`） |

排版规则：
- 长标题在标签、侧栏、Mission Control 中单行省略（`text-overflow: ellipsis`），悬停卡片或详情页展示完整内容。
- 路径、EndpointId、长命令使用等宽字体并允许 `overflow-wrap: anywhere` 或块内横向滚动，不撑破外层布局。

---

## 5. 布局、间距、圆角与阴影

### 5.1 窗口与主要区域尺寸

| 区域 / 约束 | 规范值 | 说明 |
| --- | --- | --- |
| 标准窗口 / 窄窗口参考 | `1180 × 760` / `860 × 680` | 原型验收与响应式断点基准 |
| 标题栏高度（`--bar-h`） | `40px` | macOS 与 Windows 等高，切换平台不抖动 |
| 标签高度（`--tab-h`） | `28px` | 与标题栏工具按钮等高，上下各留约 `6px` |
| 标签自适应宽度 | `80px – 200px` | `< 120px` 时非当前标签隐藏关闭按钮，悬停显现；不足 `80px` 转横向滚动并带 `24px` 边缘渐隐 |
| 侧栏宽度 | `248px` | 会话历史、工作区、项目文件浏览、设置导航共用 |
| 对话阅读列宽 | `min(720px, 100% - 56px)` | 两侧各 `28px` 留白；pane 宽度 `≤ 775px` 时 28px 图标槽收进列内 |
| 设置正文列宽 | `min(600px, 100% - 48px)` | 居中单列分组卡片 |
| 最小 Pane 尺寸 | `240 × 160` | 分隔线拖动与键盘 `⌃⌘ + 方向键` 下限 |
| 紧凑 Pane 阈值 | `< 560px` 宽或 `< 420px` 高 | 触发紧凑状态栏与简化输入标签 |
| 分隔线几何 | `1px` 实线 / `6px` 命中热区 | 悬停或拖拽以 `accent 18%` 高亮 |
| 侧面板宽度（Diff / Agent / 预览） | `360px – 640px` | 单 pane 宽窗侧置，窄窗浮层覆盖，分屏时从选中 pane 对侧滑出 |

### 5.2 间距阶梯

基础网格以 `4px` 为基准，常用间距：`4 / 6 / 8 / 12 / 16 / 20 / 24 px`。
- 控件内部图文间距：`5px – 6px`；标题栏按钮组间距：`4px`。
- 列表行与表单项间距：`8px – 12px`。
- 设置行内边距：`9px 14px`（最小行高 `44px`），高行（如外观选择器）`12px 14px`。
- 设置分组间距：`22px`；对话轮次间隔：`24px`（同轮消息间距 `14px`，Agent 文字与紧随工具活动 `4px`）。

### 5.3 圆角阶梯

| Token | 数值 | 用途 |
| --- | --- | --- |
| `--r-xs` | `4px` | 复选框、微小徽标、行内代码、操作标签、Agent 图标 |
| `--r-sm` | `6px` | 迷你图标按钮、菜单项、分组主机芯片、键帽、搜索输入框 |
| `--r-control` | `7px` | 标准按钮、输入框、下拉框、分段容器、标签、列表行 |
| `--r-menu` | `8px` | 弹出菜单、代码块、表格容器、通知横幅、Windows 窗口、Mission Control 缩略卡片 |
| `--r-card` | `10px` | 设置分组卡片、审批卡片、分屏弹出面板、宠物预览卡 |
| `--r-window` | `12px` | macOS 主窗口、对话框、排队容器顶角 |
| `--r-bubble` | `14px` | 聊天模式用户气泡、设备示意弹窗 |
| `--r-composer` | `20px` | 聊天模式复合输入卡片 |
| `--r-pill` | `999px` | 开关轨道、发送圆按钮、状态圆点、回到底部胶囊 |

### 5.4 阴影与图层顺序

- **浮层阴影（`--shadow`）**：
  - Light: `0 1px 2px rgba(15, 15, 20, 0.06), 0 8px 24px rgba(15, 15, 20, 0.10)`
  - Dark: `0 1px 2px rgba(0, 0, 0, 0.30), 0 10px 28px rgba(0, 0, 0, 0.40)`
- **窗口阴影（`--window-shadow`）**：`0.5px` 细描边 + 大柔影，仅用于窗口与模态对话框。
- **Z-Index 分层**：内容 `0` → 滚动大纲 `5` → 分隔线/提醒环 `13–15` → 侧栏/查找栏/弹出面板 `20–30` → 悬浮侧栏 `40–45` → 模态遮罩与搜索中心 `80` → 窗口级 Portal 浮层 `1000+`。

---

## 6. 核心控件规范

### 6.1 按钮（Button）

| 变体 | 背景 | 边框 | 文字 | 用途 |
| --- | --- | --- | --- | --- |
| `default`（常规） | `--user-bubble`（分组卡内用 `--button-bg`） | `--control-border` | `--text` | 次要动作、对话框取消 |
| `primary` | `--accent` | `--accent` | `--on-accent` | 局部唯一主动作（允许本次、发送、保存、更新） |
| `warn` | `--warn` | `--warn` | `--on-warn` | 中断但不破坏数据的动作（断开主机） |
| `danger` | 同 `default` | `--control-border` | `--error` | 列表行内危险触发（拒绝、删除、踢出） |
| `danger-fill` | `--error` | `--error` | `--on-error` | 破坏性二次确认（移除、强制退出、中止任务并更新） |
| `ghost` / `ghost-danger` | `transparent` | `transparent` | `--muted` / `--error` | 轻量操作、卡片内低权重动作 |
| `bar-btn` | `transparent`，悬停 `--row-hover` | 无 | `--side-muted` | 标题栏 `28×28` 图标按钮 |
| `mini-btn` | `transparent`，悬停 `--row-active` | 无 | `--side-muted` | 行内 `22×22` 或面板头 `28×28` 图标按钮 |

尺寸与反馈：
- 标准高度 `24px`（`--control-h`），紧凑高度 `22px`，审批/欢迎区主操作 `28px`。
- 禁用态统一 `opacity: 0.45`；键盘聚焦态统一 `outline: 2px solid var(--accent); outline-offset: 1px`。

### 6.2 表单与选择控件

- **TextField / Textarea**：高度 `24px`（表单弹窗内可为 `28px`），圆角 `--r-control`，底色 `--field`，描边 `--control-border`；聚焦时边框变 `--accent` 并叠加 `0 0 0 2px var(--accent-soft)` 外圈。
- **ComboBox**：与按钮等高，底色 `--button-bg`，右置 `chevronDown`，展开为标准 `Popover` 菜单。
- **Switch**：`32 × 18px` 胶囊轨道，关态 `--user-bubble` + `--control-border`，开态 `--accent`，内部 `14 × 14px` 白色滑块，过渡 `120ms ease-out`。
- **Checkbox**：`16 × 16px`，圆角 `4px`，勾选态 `--accent` + 白色对勾。
- **Segmented**：外槽 `2px` 内边距、`--user-bubble` 底 + `1px --border`；选项 `22px` 高、圆角 `5px`；选中态 `--button-bg` + `1px --control-border` 阴影 + `--strong` 文字。**禁止脱离 `.segmented` 外槽单独排布 `.segment` 按钮。**
- **Kbd**：最小宽 `24px`、高 `22px`、底部 `2px` 描边模拟键帽立体感，`--button-bg` 底色。

### 6.3 设置分组卡片（Group + Row）

所有设置页（包括通用、工作区、桌面宠物、快捷键、各主机页与关于页）统一采用「分组标题 + 圆角卡片 + 1px 行分隔线 + 可选页脚说明」结构：
- 标题与可选右侧操作（如「刷新」「配对远程设备」）位于卡片上方 `group-head`。
- 每行左列为可选 `28×28` 图标 + 标题（`13px --text`）+ 副标题（`12px --muted`），右列为对齐控件（`max-width: 64%`）。
- 卡片内标准按钮自动切换为 `--button-bg` 底色，与 `--group` 卡片表面形成清晰分层。

---

## 7. 导航架构与页面视觉规则

### 7.1 应用内导航体系

```
主窗口标题栏 (40px)
├── 左侧控制区
│   ├── 平台窗口按钮 (macOS 左侧红绿灯 / Windows 右侧三键)
│   ├── ⊟ 侧边栏折叠/展开 (仅在开启“显示侧边栏”且非项目详情页时出现，⌘B / Ctrl+B；折叠悬停 0.25s 浮出)
│   └── ☰ 通用菜单（可选 Cloud 账号、用量 ›、外观 ›、显示侧边栏、设置… ⌘,）
├── 中部标签栏
│   ├── ⌄ 搜索标签 (⌘⇧A，涵盖已打开的会话标签与项目详情标签)
│   ├── 标签序列 (按 主机 → 项目 自动分组，2px 同色底线；跨主机分屏归入中性“多主机”组；单击预览斜体、双击固定)
│   └── + 新会话标签 (⌘T)
└── 右侧快捷区
    ├── 🕒 最近会话 / 搜索中心 (⌘P：最近 / 历史 / 工作区 / 命令 四个页签，Tab 切换，输入 > 直达命令)
    └── ⊞ Mission Control (⌘⇧M：所有标签与分屏总览 + 标签外待处理会话；右上角黄色角标计数)

可选左侧边栏 (248px，默认关闭)
├── 视图切换 Segmented：项目 | 工作区
├── 「项目」视图：斜杠搜索框 (⌘K，/project /host /filter) + 主机/项目/会话树 + 底部主机分页器 (≤5 圆点，>5 编号，末位全部主机方格)
├── 「工作区」视图：工作区下拉切换 + 操作菜单（新增项目 / 编辑工作区 / 管理工作区与 Git…）+ 项目 → 主机 → 会话树
└── 「项目详情」视图（从项目/工作区文件夹入口打开）：文件 / Git 分段切换 + 目录浏览/变更列表 + 右侧只读源码/Diff 预览

设置模式（全窗口切换，左侧 248px 设置导航 + 右侧 600px 分组内容）
├── 顶部：← 返回会话
├── 应用：通用 | 界面 | 通知 | 工作区 | 桌面宠物 | Hey Buddy | 快捷键
├── 主机：本机（状态点+文字，默认展开）
├── 远程主机：各已配对主机（状态点+文字） + 新增主机…
└── 分隔线 → 关于
```

「通用」按窗口、会话、本机 Host 和启动分组。主机子菜单同时最多展开一台，顺序为概览、远程控制、Agent 运行环境、用量和 Worktree。点击已展开的主机收起子菜单，正文保留当前页面。

用量页在卡片上方显示主机说明和刷新按钮。每个 Agent 占一行，左右内边距为 14px，上下为 10px。名称和套餐靠左，更新时间靠右，账号状态和额度窗口排在下方。

### 7.2 关键页面视觉细则

- **会话输入样式（聊天 vs 命令行）**：
  - **聊天模式**：用户消息右对齐气泡（最大宽 `85%`，圆角 `14px`，`--user-bubble`）；底部为固定 `20px` 圆角复合卡片（`--message-input`），卡片上方放置新会话的项目/运行位置/Agent 控件，底部集成权限、模型、附件与圆形发送按钮。
  - **命令行模式**：用户消息与回复统一左对齐（`28px` 左侧图标槽）；输入区紧随最后一条消息以极轻的上下 `1px` 分隔条（`--message-input`）呈现，参数与实时运行状态（悬停可停止）固定在 pane 底部 `36px` 状态栏。
- **分屏与提醒**：
  - 选中 pane 顶部 `1px --accent` 线；未选中 pane 内容与标题行降低至 `0.65` 不透明度（卡片分屏模式下改以 `1px --accent` 完整边框标识）。
  - 窗口内 pane 等你处理（黄）或出错（红）：两次状态色脉冲 + `50%` 透明 `2px` 常驻内框 + 标题行 `6%` 着色 + `3px` 边框跑马灯，任意点击/滚动/按键即清除。
  - 窗口内 pane 正常完成（绿）：顶边 `2px` 绿线从左扫过 + 弹出 `✓ 已完成` + 一次淡出脉冲，约 `2.6s` 后自动恢复无痕。
- **Mission Control**：
  - 卡片按当前窗口内容区真实宽高比等比缩放，内部按拆分树精确排布子 pane。
  - 等你处理：`--waiting-surface` `2px` 内框 + `8%` 底色 + 黄色状态文字。
  - 已完成 / 待审阅：`--success` `2px` 内框 + `8%` 底色 + 绿色状态文字（不与选中态蓝色混淆）。
  - 键盘方向键聚焦：`2px solid var(--text)` 中性内框，避免被误读为业务状态。

---

## 8. 动效、无障碍与平台差异

- **动效时长**：微交互（开关、浮层渐显）`100–150ms`；标签高亮滑块、主机列表切换 `180ms`；分屏弹出面板与遮罩 `280ms`；等待呼吸 `2.4s`；跑马灯 `4s`。
- **减弱动态效果（`prefers-reduced-motion: reduce`）**：停止所有循环动画（跑马灯、扫光、呼吸、完成扫线），切为静态边框/文字状态；过渡动画降为瞬时切换。
- **键盘可达性**：所有交互控件支持 Tab 聚焦与 `:focus-visible` 强调环；弹窗、搜索中心、菜单与 Mission Control 统一支持 `Esc` 关闭/返回并恢复焦点。
- **macOS vs Windows**：
  - macOS：窗口圆角 `12px`，左上红绿灯，快捷键 `⌘ / ⌥ / ⌃ / ⇧`，文件夹文案「在 Finder 中显示」。
  - Windows：窗口圆角 `8px`，无红绿灯，标题栏最右三键（每键 `46px` 宽、撑满 `40px` 栏高，关闭悬停 `#c42b1c` 白图标），快捷键 `Ctrl / Alt / Shift`。

---

## 9. 实现映射与核对清单

| 模块 | 原生 GPUI 实现 |
| --- | --- |
| 颜色与主题 | [theme.rs](../../src/theme.rs)、[gpui_dev.rs](../../src/gpui_dev.rs) |
| 基础控件与分组卡片 | `gpui-kit` + [settings.rs](../../src/gpui_dev/settings.rs) |
| 标题栏、标签与侧栏 | [topbar.rs](../../src/gpui_dev/topbar.rs)、[history.rs](../../src/gpui_dev/history.rs) |
| 对话、输入与侧面板 | [transcript.rs](../../src/gpui_dev/transcript.rs)、[composer_bar.rs](../../src/gpui_dev/composer_bar.rs)、[panel.rs](../../src/gpui_dev/panel.rs) |
| 工作区与项目浏览 | [project_workspaces.rs](../../src/gpui_dev/project_workspaces.rs)、[project_files.rs](../../src/gpui_dev/project_files.rs) |
| Mission Control 与提醒 | [mission.rs](../../src/gpui_dev/mission.rs)、[attention.rs](../../src/gpui_dev/attention.rs) |
| 设置与多主机管理 | [settings.rs](../../src/gpui_dev/settings.rs)、[host_settings.rs](../../src/gpui_dev/host_settings.rs) |

### 视觉验收核对项

- [ ] 浅色 / 深色 / 跟随系统下，正文、次要文字、卡片内按钮、输入框、选中行和角标对比度均清晰可读。
- [ ] macOS 与 Windows 窗口装饰切换后标题栏高度与标签位置不跳动。
- [ ] 窄窗口（`860px`）与紧凑分屏（`< 560×420`）下，无文字重叠、无按钮被截断、无整窗横向溢出。
- [ ] 所有设置页（含「工作区」）统一使用分组卡片 + 控件规范；导航入口双向可达、无孤立页面。
- [ ] `prefers-reduced-motion` 下无循环动画残留，所有状态仍以静态视觉与文字清晰传达。
