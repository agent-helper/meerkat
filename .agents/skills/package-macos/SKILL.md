---
name: package-macos
description: 用 cargo-packager 构建正常 release binary 并打包 macOS arm64 的 dist/Meerkat.app 与 DMG（ad-hoc 签名）。
disable-model-invocation: true
---

打包 Meerkat macOS 版本。

1. 先跑检查，任一失败就停止并汇报：
   `cargo fmt --all --check`、`cargo test -p meerkat -p meerkat-host`、`cargo clippy -p meerkat -p meerkat-host --all-targets -- -D warnings`
2. 打包：`CI=true cargo packager --release`（未安装时先 `cargo install cargo-packager --locked --version 0.11.8`）。
   `before-packaging-command` 会先执行 `cargo build -p meerkat --release --locked`，重新构建正常 binary，
   不会复用可能是 `--features diagnostics` 产物的 `target/release/meerkat`。
   安装包只含 `meerkat`，不再携带 Host；Host 由 `host-v*` tag 触发的 Host 发布 workflow 单独构建、签名并发布到 GitHub Release，desktop 在线或从文件安装。
   `CI=true` 让 create-dmg 跳过用 AppleScript 排布 Finder 窗口；不加时终端需有控制 Finder 的自动化权限，否则打包失败。
3. 校验：`codesign --verify --deep --strict dist/Meerkat.app` 与 `hdiutil verify dist/Meerkat_<version>_aarch64.dmg`。
4. 汇报：`desktop/Cargo.toml` 中的版本号、`dist/Meerkat.app` 与 DMG 的路径和大小。
   说明这是 ad-hoc 签名（hardened runtime），未做 Developer ID 签名或 notarization，分发到其他机器会被 Gatekeeper 拦截。
