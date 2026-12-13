# iOS 开发约定

## UI 查看与验证

- 编译与单元测试见 [iOS README](README.md)。可用 Simulator 或 SwiftUI Preview 检查布局。
- 手势、键盘、滚动、相机与网络切换应记录实际验证设备和系统版本。真机安装由开发者选择设备并明确发起。

## UI 设计与适配规范

- UI 改动参照 `docs/design/visual-guidelines.md`；Duo 的内屏横竖屏、外屏、深色、安全区与系统应用观察见 `docs/design/duo-adaptation.md`。
- 区分 Apple 官方建议、系统应用实测与项目约定；未覆盖场景不能记录为已验收。
