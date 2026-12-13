import MeerkatKit
import SwiftUI

/// The quick switch the sidebar's host card opens: the paired hosts, the current one ticked,
/// a tap switching to another; below them the way to the host's details, and adding another.
/// Forgetting a host is left to the details, away from a quick tap.
struct HostSwitcher: View {
    let phase: ConnectionPhase
    let hosts: [PairingRecord]
    let activeID: String?
    let onDismiss: () -> Void
    let onSwitch: (String) -> Void
    let onShowDetails: () -> Void
    let onAddHost: () -> Void
    let onCancelPairing: () -> Void
    /// Saves the alias for this HostId; blank clears it.
    let onRename: (String, String) throws -> Void
    @State private var renaming: PairingRecord?

    var body: some View {
        ZStack {
            Color.black.opacity(0.24)
                .ignoresSafeArea()
                .contentShape(Rectangle())
                .onTapGesture(perform: onDismiss)
                .accessibilityLabel("关闭主机切换")

            card
                .padding(.horizontal, 24)
                .transition(.scale(scale: 0.94).combined(with: .opacity))
        }
        .hostAliasAlert(for: $renaming, onSave: onRename)
    }

    private var card: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .top, spacing: 12) {
                VStack(alignment: .leading, spacing: 5) {
                    Text("切换主机")
                        .font(.headline)
                    ConnectionStatusLabel(indicator: indicator)
                        .font(.subheadline)
                }
                Spacer(minLength: 0)
                Button(action: onDismiss) {
                    Image(systemName: "xmark")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                        .frame(width: 32, height: 32)
                        .background(Color.primary.opacity(0.07), in: Circle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("关闭主机切换")
            }
            .padding(.bottom, 14)

            if hosts.isEmpty {
                Text("还没有已配对的主机")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, minHeight: 64, alignment: .leading)
            } else {
                ScrollView {
                    VStack(spacing: 2) {
                        ForEach(hosts, id: \.id) { host in
                            hostRow(host)
                        }
                    }
                }
                .frame(height: min(CGFloat(hosts.count) * 56, 220))
            }

            Rectangle()
                .fill(Color.primary.opacity(0.08))
                .frame(height: 1)
                .padding(.vertical, 10)

            if activeID != nil {
                detailsRow
            }
            actions
        }
        .padding(18)
        .frame(maxWidth: 360)
        .background {
            if #available(iOS 26.0, *) {
                RoundedRectangle(cornerRadius: 24, style: .continuous)
                    .fill(.clear)
                    .glassEffect(.regular, in: RoundedRectangle(cornerRadius: 24, style: .continuous))
                    .overlay {
                        RoundedRectangle(cornerRadius: 24, style: .continuous)
                            .strokeBorder(Color.primary.opacity(0.09), lineWidth: 0.75)
                    }
                    .shadow(color: .black.opacity(0.24), radius: 28, x: 0, y: 14)
            } else {
                RoundedRectangle(cornerRadius: 24, style: .continuous)
                    .fill(.regularMaterial)
                    .overlay {
                        RoundedRectangle(cornerRadius: 24, style: .continuous)
                            .strokeBorder(Color.primary.opacity(0.09), lineWidth: 0.75)
                    }
                    .shadow(color: .black.opacity(0.24), radius: 28, x: 0, y: 14)
            }
        }
        .accessibilityAddTraits(.isModal)
        .accessibilityAction(.escape, onDismiss)
    }

    private func hostRow(_ host: PairingRecord) -> some View {
        let isActive = host.id == activeID
        return HStack(spacing: 0) {
            Button {
                onDismiss()
                if !isActive { onSwitch(host.id) }
            } label: {
                HStack(spacing: 12) {
                    Image(systemName: "desktopcomputer")
                        .foregroundStyle(isActive ? InterfaceStyle.accent : .secondary)
                        .frame(width: 22)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(host.displayName)
                            .font(.subheadline.weight(isActive ? .semibold : .regular))
                            .foregroundStyle(.primary)
                        Text(host.subtitle)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                    Spacer(minLength: 8)
                    if isActive {
                        Image(systemName: "checkmark")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(InterfaceStyle.accent)
                    }
                }
                .padding(.leading, 10)
                .frame(minHeight: 54)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(isPairing)
            .accessibilityValue(isActive ? "当前主机，\(indicator.title)" : "")
            .accessibilityAction(named: "备注") { renaming = host }
            HostAliasButton(host: host) { renaming = host }
        }
        .padding(.trailing, 2)
        .background {
            if isActive {
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .fill(InterfaceStyle.accent.opacity(0.24))
                    .overlay {
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .strokeBorder(InterfaceStyle.accent.opacity(0.68), lineWidth: 1)
                    }
            }
        }
        .contentShape(.contextMenuPreview, RoundedRectangle(cornerRadius: 12, style: .continuous))
        .contextMenu {
            Button { renaming = host } label: { Label("备注", systemImage: "pencil") }
        }
    }

    /// Into the current host's page: its connection, relay, account usage and forgetting it.
    private var detailsRow: some View {
        Button(action: onShowDetails) {
            HStack(spacing: 12) {
                Image(systemName: "info.circle")
                    .foregroundStyle(.secondary)
                    .frame(width: 22)
                    .accessibilityHidden(true)
                Text("主机详情")
                    .font(.subheadline)
                    .foregroundStyle(.primary)
                Spacer(minLength: 8)
                Image(systemName: "chevron.right")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.tertiary)
                    .accessibilityHidden(true)
            }
            .padding(.leading, 10)
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityHint("连接状态、中继与账号用量")
        .padding(.bottom, 6)
    }

    @ViewBuilder
    private var actions: some View {
        switch phase {
        case .connected, .resuming:
            Button(action: onAddHost) {
                Label("添加另一台主机", systemImage: "qrcode.viewfinder")
                    .frame(maxWidth: .infinity, minHeight: 42)
            }
            .buttonStyle(.bordered)
        case .connecting:
            HStack(spacing: 10) {
                ProgressView()
                Text("正在连接主机…")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                Spacer()
            }
            .frame(minHeight: 42)
        case .disconnected(_, let reason):
            VStack(alignment: .leading, spacing: 4) {
                Text(reason.title).font(.subheadline.weight(.medium))
                Text(reason.detail).font(.footnote).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.bottom, 6)
            Button("重新扫码配对", systemImage: "qrcode.viewfinder", action: onAddHost)
                .frame(maxWidth: .infinity, minHeight: 38)
        case .pairing:
            Button("取消配对", action: onCancelPairing)
                .frame(maxWidth: .infinity, minHeight: 42)
        case .unpaired:
            Button(action: onAddHost) {
                Label("扫描二维码配对", systemImage: "qrcode.viewfinder")
                    .frame(maxWidth: .infinity, minHeight: 42)
            }
            .buttonStyle(.borderedProminent)
            .tint(InterfaceStyle.accent)
        }
    }

    private var isPairing: Bool {
        if case .pairing = phase { return true }
        return false
    }

    private var indicator: ConnectionIndicator { ConnectionIndicator(phase) }
}
