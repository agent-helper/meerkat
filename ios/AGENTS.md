# iOS 开发约定

## UI 查看与验证

- 编译与单元测试见 [iOS README](README.md)。可用 Simulator 或 SwiftUI Preview 检查布局。
- 手势、键盘、滚动、相机与网络切换应记录实际验证设备和系统版本。真机安装由开发者选择设备并明确发起。

## UI 设计与适配规范

- UI 改动参照 `docs/design/visual-guidelines.md`；Duo 的内屏横竖屏、外屏、深色、安全区与系统应用观察见 `docs/design/duo-adaptation.md`。
- 区分 Apple 官方建议、系统应用实测与项目约定；未覆盖场景不能记录为已验收。

## 云账号与自部署边界

- 开源版与公有云共用本仓 iOS 客户端代码（`CloudAccount.swift`、`AppleAuthorization.swift`、`WeChatAuthorization.swift`、`CloudAccountAPI.swift` 与 `WechatSDK.xcconfig`）。
- 默认构建（未配置 `MEERKAT_ACCOUNT_ORIGIN`、`MEERKAT_WECHAT_ENABLED=NO`、`MEERKAT_APPLE_SIGN_IN_ENABLED=NO`）必须无需微信 OpenSDK、无需 Associated Domains / Sign in with Apple entitlements 即可编译运行，且隐藏云账号设置入口，不影响自托管连接。
