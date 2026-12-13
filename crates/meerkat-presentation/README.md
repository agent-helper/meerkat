# Meerkat presentation

Host 与 Rust desktop 共用的纯展示工具，不依赖 Host core、GUI 或 Agent SDK。

- `markdown`：Markdown → render-neutral blocks。
- `highlight`：代码片段的 token/range 与文件扩展名。
- `links`：纯字符串链接分类、目标范围与可疑链接提示，不做文件读取或网络访问。
- `images`：内存中的 PNG/JPEG 校验、缩放、方向修正、缩略图与图片 ID。

这些实现与 highlight/markdown/links 集成测试从 `meerkat-host` 原样迁入；images 的单元测试随源码迁移。Host 暂时 re-export 原模块路径，确保迁移中数据类型一致；desktop 逐步直接依赖本 crate。语言的系统探测与 Host 文件预览尚未迁入这里。

检查：`cargo test -p meerkat-presentation`、`cargo clippy -p meerkat-presentation --all-targets -- -D warnings`。
