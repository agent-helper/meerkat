import MeerkatKit
import SwiftUI

/// Not paired: how to start, and once, why pairing ended.
struct PairingView: View {
    let notice: UnpairedNotice?
    let onScan: () -> Void

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 24) {
                VStack(alignment: .leading, spacing: 8) {
                    Text("扫描主机上的配对二维码")
                        .font(.title3.weight(.semibold))
                    Text("连接后，即可在这里查看和继续主机上的会话。")
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                }
                .fixedSize(horizontal: false, vertical: true)

                if let notice {
                    Label(notice.text, systemImage: "info.circle")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }

                VStack(alignment: .leading, spacing: 0) {
                    instruction("1", title: "打开主机上的 Meerkat", detail: "进入设置 → 远程控制。")
                    Divider().padding(.leading, 56)
                    instruction("2", title: "点击「配对远程设备」", detail: "在主机上显示配对二维码。")
                    Divider().padding(.leading, 56)
                    instruction("3", title: "用这台手机扫码", detail: "点击下方按钮，扫描主机上的二维码。")
                }
                .background(InterfaceStyle.contentSurface,
                    in: RoundedRectangle(cornerRadius: InterfaceStyle.Radius.group))
            }
            .padding(20)
            .frame(maxWidth: 480)
            .frame(maxWidth: .infinity, alignment: .top)
        }
        .background(InterfaceStyle.readingBackground)
        .safeAreaInset(edge: .bottom, spacing: 0) {
            VStack(spacing: 12) {
                NavigationLink("中继证书") { RelayTrustView() }
                Label("手机和主机需连接到同一网络", systemImage: "wifi")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
                Button(action: onScan) {
                    Label("扫描二维码", systemImage: "qrcode.viewfinder")
                        .font(.body.weight(.semibold))
                        .frame(maxWidth: .infinity, minHeight: 44)
                        .foregroundStyle(InterfaceStyle.readingBackground)
                }
                .buttonStyle(.borderedProminent)
                .buttonBorderShape(.capsule)
                .controlSize(.large)
                .tint(.primary)
            }
            .frame(maxWidth: 440)
            .padding(.horizontal, 20)
            .padding(.top, 16)
            .padding(.bottom, 12)
            .frame(maxWidth: .infinity)
            .background(InterfaceStyle.readingBackground)
        }
    }

    private func instruction(_ number: String, title: String, detail: String) -> some View {
        HStack(alignment: .top, spacing: 12) {
            Text(number)
                .font(.subheadline.weight(.medium).monospacedDigit())
                .foregroundStyle(.secondary)
                .frame(width: 28, height: 28)
                .background(InterfaceStyle.readingBackground, in: Circle())
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text(title).font(.subheadline.weight(.semibold))
                Text(detail).font(.subheadline).foregroundStyle(.secondary)
            }
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(16)
        .accessibilityElement(children: .combine)
    }
}

extension UnpairedNotice {
    var text: String {
        switch self {
        case let .revoked(hostName): "这台手机已被主机「\(hostName)」移出，需要重新扫码配对。"
        case .authFailed: "主机未能验证这台手机的身份，请重新扫码配对。"
        case .forgotten: "已忘记这台主机。主机的已配对列表里仍会保留这台手机，可在主机上踢出。"
        }
    }
}

#Preview("未配对") {
    PairingView(notice: nil, onScan: {})
}

#Preview("被移出") {
    PairingView(notice: .revoked(hostName: "测试用 MacBook Pro"), onScan: {})
}

#Preview("已忘记") {
    PairingView(notice: .forgotten, onScan: {})
}

#Preview("深色模式") {
    PairingView(notice: nil, onScan: {})
        .preferredColorScheme(.dark)
}

#Preview("大字体") {
    PairingView(notice: nil, onScan: {})
        .environment(\.dynamicTypeSize, .accessibility3)
}
