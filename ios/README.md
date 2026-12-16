# Meerkat iOS

Meerkat 的 iPhone 原生控制客户端，位于 Meerkat 单仓的 `ios/` 目录，App 显示名称为 **Meerkat**。

通过网络连接运行在用户电脑或服务器上的 Meerkat Host（`host/`），发起任务、查看 agent 执行进度、补充输入、审批及中断。
推理接入、工具执行、工作区访问与任务生命周期由 Host 及各 agent runtime 负责。

## 技术选型

- **iPhone 优先**：首期只满足 iPhone 场景，iPad 适配后续按需评估。
- **Swift + SwiftUI 原生实现**：客户端轻量，优先系统输入、导航、文本交互及平台集成体验。
- **统一 peer**：经 MeerkatKit 与 Rust FFI 的 iroh QUIC 连接 Host，使用版本化应用协议。
- **Keychain**：保存设备访问凭据；Provider 的模型认证凭据由 Host 上的 runtime 管理。
- **原生客户端**：按界面、会话状态、连接与协议划分职责；网络核心复用 Rust FFI，不共享 UI。

已排除跨平台及共享 UI 方案，不采用 React Native、Flutter、Capacitor 或 Tauri Mobile。
desktop 使用 Rust + GPUI Kit，iOS 无需沿用其 UI 技术栈。

## 首期功能方向

- 扫码配对、Host 连接及状态展示。首次配对使用 `meerkat://pair#…` 邀请并验证业务身份与签名的 EndpointId binding，候选地址仅用于拨号。协议见[统一连接 v1](../docs/protocol/connectivity-v1.md)。
- 会话列表、创建或恢复会话、发送消息。
- 流式输出、工具调用状态与任务结果展示。
- 审批允许或拒绝、回答问题、中断任务。
- 断线与前后台切换后的重连、重新订阅及刷新会话视图。

手机断开或进入后台后，任务继续在 Host 执行。App 回到前台后重连并恢复会话视图。

## 项目边界

| 目录 | 职责 | 技术方向 |
|---|---|---|
| `desktop/` | 桌面控制客户端 | Rust + GPUI Kit |
| `host/`、`crates/meerkat-host/` | 独立 Host 服务、会话与 agent adapters | Rust |
| `ios/` | iPhone 控制客户端 | Swift + SwiftUI |
| `connectivity-server/` | 自部署连接服务 | Rust + Iroh |
| `android/` | Android 控制客户端，需求明确后再创建 | Kotlin + Jetpack Compose |
| `web/` | 可选 Web 客户端，另行规划 | 待定 |

各端共享协议契约与测试样例，不共享 UI 或客户端实现。iOS 只访问 Host 的产品级协议，不直接连接各 agent runtime，也不透传 Provider RPC。
iOS 端的模块划分、配对与连接实现、会话控制约束及待验证项见 [iOS 客户端架构](docs/architecture/ios-client.md)；
Host 与客户端的通信见[通信架构](../docs/architecture/communication.md)，业务消息见[远程控制协议](../crates/meerkat-host/src/protocol/README.md)。

界面设计与验收遵循 [Meerkat iOS 视觉规范](docs/design/visual-guidelines.md)，以 Apple HIG 为依据，包含项目颜色、排版、布局、组件与真机检查要求。

## 当前状态

首次安装从空配对配置开始。Keychain 将配对记录和选中 Host 原子保存。读取配对配置失败时保留原记录并提供重试。重连发现设备密钥缺失时，保留已配对 Host 和缓存，并提示从 Host 获取新配对码。若密钥暂时读不到，可先解锁手机并重启 App 重试。

连接后直接显示与桌面侧栏共用数据源的 Claude / Codex 会话，包含历史、正在外部运行的会话、daemon 与 Meerkat 自有会话，无需 Claude mod。支持按标题、目录、provider 与 ID 搜索，支持加载更早消息、复制与阅读时暂停跟随；历史截断和读取失败明确提示。会话列表左上角打开设置抽屉（含连接管理），右上角打开搜索，底部输入入口展开新会话页，可选择电脑上已有的项目与 Claude Code / Codex，真实创建并提交首条消息。Meerkat 自有会话可在手机继续发送，外部会话发送即加入（被终端或其他 App 独占的只读）；审批、停止与回答 Agent 的问题（Claude `AskUserQuestion`、Codex `requestUserInput`）也在手机上操作。发送带去重 ID 和 Host 启动标识，断线重试不会重复提交；若电脑已重启，未确认的旧请求会明确报错，需先核对电脑会话记录。实现与开源参考见 [会话 UI](docs/architecture/conversation-ui.md)。

当前配对、权限与重连行为见 [iOS 客户端架构](docs/architecture/ios-client.md)。

每次认证由 Host 返回当前权威 role；`ConnectionController.canManageHost` 只在已连接
owner 会话为 true，不使用本地记录授予权限。配置与恢复契约见
[统一连接配置与恢复](../docs/protocol/connectivity-migration.md)。

## 跨网络连接

iPhone 使用 Iroh QUIC，可通过配对记录中的地址直连，或使用已配置的 HTTPS relay。
服务端部署见[连接服务部署说明](../connectivity-server/deploy/README.md)。

## 本地开发

- 开发环境：Xcode 26.4 或更高版本（代码用到 iOS 26.4 SDK 的 API）；仅真机调试时无需安装 Simulator runtime（SwiftUI 画布预览依赖它）。
- 最低系统：iOS 18.0；当前仅支持 iPhone。
- 工程与 Scheme：`Meerkat.xcodeproj` / `Meerkat`。
- Bundle ID：`com.agent-meerkat.meerkat`，使用官网 `agent-meerkat.com` 的反向域名。
- App 版本：`0.1.0`，Build `1`。

在 Apple Silicon Mac 上安装完整 Xcode、Rust（含 rustup）和 Python 3.12 或更高版本。从仓库根目录准备本地 SwiftPM 依赖：

```sh
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
rustup target add aarch64-apple-ios
python3 tools/apple-iroh/build.py --bootstrap
cd ios
```

构建脚本下载固定的 iroh-ffi 提交，校验并应用仓库补丁，生成 Swift bindings 和 XCFramework。更新 SDK 输入后重新运行。离线构建见 [Apple SDK 说明](../tools/apple-iroh/README.md)。以下命令在 `ios/` 目录执行。

真机运行前，先复制签名模板并填入自己的 Apple Developer Team ID（`Config/Local.xcconfig` 已被 `.gitignore` 忽略，无需改动 `project.pbxproj`；若使用其他开发者账号，可在同一文件中覆盖 `PRODUCT_BUNDLE_IDENTIFIER`）：

```sh
cp Config/Local.xcconfig.example Config/Local.xcconfig
```

然后打开工程，选择 `Meerkat` Scheme 和已连接的 iPhone 后运行（不要在 Signing & Capabilities 界面手动点选 Team，否则 Xcode 会把 Team ID 写回 `project.pbxproj`）：

```sh
open Meerkat.xcodeproj
```

命令行构建（需要完整 Xcode；可通过 `DEVELOPER_DIR` 指定安装路径）：

```sh
DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer \
  xcodebuild -project Meerkat.xcodeproj -scheme Meerkat \
  -configuration Debug -sdk iphoneos \
  -destination 'generic/platform=iOS' \
  -derivedDataPath /tmp/meerkat-ios-derived-data \
  CODE_SIGNING_ALLOWED=NO build
```

### Xcode Cloud 构建与分发

iOS 的持续构建、测试与 TestFlight / App Store Archive 使用 **Xcode Cloud**，生命周期脚本位于 `ios/ci_scripts/`：

- **`ci_post_clone.sh`**（在 SwiftPM 依赖解析前执行）：
  1. 根据 `tools/apple-iroh/versions.json` 的内容哈希，从 GitHub Release `apple-iroh-artifacts` 下载预构建的 `apple-iroh-<hash>.tar.gz` 并校验 SHA-256 与 `build-manifest.json`，解压至 `tools/apple-iroh/Artifacts/`（通常耗时数秒，避免每次在 Xcode Cloud 重编 Rust）。若远端尚无对应哈希的预构建包，默认自动回退为源码构建（可设 `MEERKAT_APPLE_IROH_ALLOW_SOURCE_BUILD=0` 禁止回退）。
  2. 根据 Xcode Cloud 环境变量生成 `ios/Config/Local.xcconfig`：自动写入 `CURRENT_PROJECT_VERSION = $CI_BUILD_NUMBER`，并按需应用可选的签名/云账号/微信 SDK 配置（未配置时保持开源默认构建）。
- **`ci_pre_xcodebuild.sh`**：在 macOS 上运行 `swift test --package-path ios/MeerkatKit`（因 `MeerkatIroh` 仅含 macOS arm64 与 iOS 真机 arm64 slice，不含 Simulator slice，可设 `MEERKAT_RUN_KIT_TESTS=0` 跳过）。

**预构建 Apple Iroh SDK**：[Apple Iroh SDK Artifacts](../.github/workflows/apple-iroh.yml) 在 `tools/apple-iroh/` 或 `vendor/iroh/` 合入 `main` 时（或手动触发）自动构建 `Iroh.xcframework` 与 Swift bindings，通过 ABI 单元测试后上传至滚动 prerelease `apple-iroh-artifacts`。未修改 SDK 输入时不重复构建。Protobuf 跨端一致性检查由 [PR CI](../.github/workflows/pr-ci.yml) 执行。

**Xcode Cloud Workflow 配置要点**：
- 工程：`ios/Meerkat.xcodeproj`，Scheme：`Meerkat`，Xcode 版本：26.4 或更高。
- Action：配置 **Archive**（Deployment Preparation 按需选择 TestFlight / App Store），无需配置 iOS Simulator Test action（单元测试由 `ci_pre_xcodebuild.sh` 执行）。
- 可选环境变量（全部留空即为默认开源构建）：
  - `MEERKAT_DEVELOPMENT_TEAM` / `MEERKAT_BUNDLE_ID`：如需覆盖默认团队或 Bundle ID 时设置。
  - `MEERKAT_GITHUB_TOKEN`：仓库私有或需避免 GitHub 下载限流时设置为只读 PAT（标记为 Secret）。
  - `MEERKAT_ACCOUNT_ORIGIN`、`MEERKAT_APPLE_SIGN_IN_ENABLED=YES`：启用公有云账号与 Sign in with Apple。
  - `MEERKAT_WECHAT_ENABLED=YES`、`MEERKAT_WECHAT_APP_ID`、`MEERKAT_WECHAT_UNIVERSAL_LINK`、`MEERKAT_WECHAT_ASSOCIATED_DOMAIN`、`MEERKAT_WECHAT_SDK_URL`（及可选 `MEERKAT_WECHAT_SDK_SHA256`）：按需下载并链接微信 OpenSDK。

扫码、Secure Enclave、Keychain 与交互仍需在 iPhone 真机验证。

### 本地测试

协议、邀请解析、身份校验、握手与连接状态机位于本地 Swift Package `MeerkatKit`。在 Mac 上可直接运行测试。

```sh
DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer swift test --package-path MeerkatKit
```

真实 Host 的 peer interop 用 `PeerMobileInteropTests` 与专用 test-support harness；需显式准备
匹配当前源码的 binary，缺环境的 cases 在全测中明确 skipped，不能算真实设备通过。
从 `ios/` 运行 `scripts/test-against-desktop-host.sh` 可构建专用 Host harness 并执行这组测试。
[iOS 回归检查](docs/verification/README.md)涵盖会话交互与导航。跨平台验证入口见[验证工具](../tools/connectivity-validation/README.md)。

Secure Enclave、Keychain、扫码与界面交互的最终验收使用真机。真机联调时运行 Meerkat 本体并用 `--config-dir` 指向临时目录，避免改动真实配置。

真机运行前需在本地 `Config/Local.xcconfig` 中配置自己的 Development Team，并根据签名账户调整 Bundle ID。AppIcon 复用 desktop 项目的 `assets/meerkat-icon-sentry-ivory.png` 原图，缩放为 1024×1024，不包含 macOS 专用的透明边距与阴影。分发方式待后续确定。

```text
ci_scripts/                 # Xcode Cloud 钩子（ci_post_clone.sh、ci_pre_xcodebuild.sh）
Config/                     # 签名配置模板（Signing.xcconfig、Local.xcconfig.example）
docs/architecture/          # iOS 客户端架构
docs/design/                # 视觉规范与设备适配
docs/verification/          # 回归检查
MeerkatKit/                 # 本地 Swift Package：协议、配对邀请、握手、连接状态机与 Iroh 拨号
Meerkat/
├── App/                    # SwiftUI App 入口，组装 ConnectionController
├── Features/Conversation/  # 会话列表、时间线、输入栏与明确标注的本地演示
├── Features/Connection/    # 连接状态页
├── Features/Pairing/       # 未配对引导页、扫码页
├── Resources/              # Assets.xcassets、Info.plist
├── Security/               # Secure Enclave 设备密钥、Keychain 配对记录
└── Support/                # 设备信息
scripts/                    # 对 desktop Host 的联调脚本
```

### 调试日志

使用系统 `os.Logger`，入口为 `MeerkatKit` 中的 `Log`（App 与包共用）：subsystem 为 Bundle ID，按 category 区分模块（`app`、`connection`、`pairing`）。
记录启动信息（版本、Build、系统版本）、`scenePhase` 前后台切换、配对与连接的阶段和失败原因。配对码、二维码内容、签名与私钥句柄从不记录。

- Xcode 运行时在 Console（⇧⌘C）查看，可按 subsystem / category 过滤。
- 不连 Xcode 时，用 Mac「控制台」App 选中 iPhone 并搜索 `subsystem:com.agent-meerkat.meerkat`；`info` 级别需在「操作」菜单勾选包含信息消息。
- 插值参数默认按隐私数据脱敏为 `<private>`，确认无敏感信息的字段才标 `privacy: .public`；设备凭据、证书指纹等不得标为 public。

远程直连和中继共用本地 MeerkatIroh SDK。工程格式为 objectVersion 60（Xcode 15 起可打开），以 `XCLocalSwiftPackageReference` 引用 `MeerkatKit`；
新增 App 源文件仍需登记到 `project.pbxproj`。
