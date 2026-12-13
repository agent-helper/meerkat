# 本地历史素材归档

此目录保留未被当前代码、打包流程或有效素材生成流程使用的设计尝试。
除本说明外，目录内容由 `.gitignore` 排除，不进入首次 Git 提交。
这些文件仅保存在本地；clone 仓库不会包含它们。需要跨机器保留时，请单独备份。

旧托盘、桌面动画 v1–v3 和未采用的 App icon 用于设计对比；`pet.png` 是最初的占位动画。
旧动画目录整体移动，保留版本之间的相对路径；相关脚本仅供历史参考。
生成 `pet.png` 的 `scripts/make_assets.py` 已于 2026-11-03 删除，可用 `git checkout cba90e1 -- scripts/make_assets.py` 取回。

## 首次归档清单

| 原 assets/ 路径（现位于本目录） | 文件数 | 大小 MiB |
| --- | ---: | ---: |
| `desktop-sentry-v1` | 27 | 4.57 |
| `desktop-sentry-v2` | 60 | 7.08 |
| `desktop-sentry-v3` | 4 | 0.50 |
| `meerkat-app-icon-concept.png` | 1 | 1.24 |
| `meerkat-app-icon-sage.png` | 1 | 1.23 |
| `meerkat-icon-burrow.png` | 1 | 1.12 |
| `meerkat-icon-lineart-v2.png` | 1 | 1.28 |
| `meerkat-icon-minimal.png` | 1 | 1.15 |
| `meerkat-icon-naturalistic.png` | 1 | 1.96 |
| `meerkat-icon-outline.png` | 1 | 1.19 |
| `meerkat-icon-sentry.png` | 1 | 2.04 |
| `meerkat-icon-shapes-v2.png` | 1 | 1.27 |
| `meerkat-icon-silhouette-v2.png` | 1 | 1.20 |
| `pet.png` | 1 | 0.00 |
| `tray-sentry` | 24 | 0.58 |
| `tray-sentry-cartoon` | 25 | 2.67 |
| `tray-sentry-cutout` | 24 | 1.04 |
| `tray-sentry-head` | 24 | 0.59 |
| `tray-static` | 19 | 1.95 |

## 继续纳入 Git 的素材

- `../desktop-sentry/sentry-atlas.png`：运行时桌面动画。
- `../desktop-sentry/source-anatomy-v2.png` 与 `build.cjs`：重建当前动画所需的源图和脚本。
- `../desktop-otter/`：已选用的正面仰浮海獭原画、动画底图、分层脚本、运行 atlas 与预览。
- `../tray/`：当前托盘图标、vector 源文件与预览。
- `../meerkat-icon-sentry-soft-fur.png`：非 macOS 平台使用的 App icon。
- `../meerkat-icon-sentry-ivory.png`：macOS App icon 原画。
- `../meerkat-app-icon-macos.png` 与 `../meerkat-app-icon.icns`：当前 macOS 运行及打包素材。

选用归档素材时，先将所需文件移回受 Git 管理的位置，再更新引用和本清单。

2026-10-15：`desktop-otter-side-20261015/` 保留被正面仰浮造型替代的侧身 8 帧源图和生成 prompt；仅本地保留。

2026-10-16：`agents-chatgpt-20261016/` 保留原 Codex 侧栏使用的 ChatGPT 结形标（`chatgpt.png` / `chatgpt.webp`，ChatGPT 官网 favicon）；
已改用官方 Codex App 的云朵标志，见 `../agents/README.md`。仅本地保留。

2026-10-28：`tray-head-20261014/` 保留被脚印替代的狐獴侧面头颈托盘图标（PNG、SVG、预览、README 与当时的
`make_tray_icon.py`）；仅本地保留。
