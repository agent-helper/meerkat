import MeerkatKit
import SwiftUI

/// Floating attention cards share the desktop's title/status/summary hierarchy.
struct AttentionToastOverlay: ViewModifier {
    @Environment(ConnectionController.self) private var connection
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let onOpen: (CatalogSession) -> Void

    func body(content: Content) -> some View {
        content
            .overlay(alignment: .top) {
                VStack(spacing: 8) {
                    ForEach(connection.notifications.items) { item in
                        Button {
                            connection.notifications.dismiss(item.id)
                            onOpen(item.session)
                        } label: {
                            AttentionToastCard(item: item)
                        }
                        .buttonStyle(.plain)
                        .accessibilityHint("打开会话详情")
                        .transition(reduceMotion ? .opacity : .move(edge: .top).combined(with: .opacity))
                    }
                }
                .frame(maxWidth: 420)
                .padding(.horizontal, 12)
                .padding(.top, 8)
                .animation(reduceMotion ? nil : .smooth(duration: 0.22), value: connection.notifications.items.map(\.id))
            }
            .task(id: connection.notifications.items.map(\.expires)) {
                guard let next = connection.notifications.items.map(\.expires).min() else { return }
                do {
                    try await Task.sleep(for: .seconds(max(0, next.timeIntervalSinceNow)))
                    try Task.checkCancellation()
                    connection.notifications.expire()
                } catch {}
            }
            .onChange(of: scenePhase, initial: true) { _, phase in
                connection.notifications.setVisible(phase == .active)
            }
            .onDisappear { connection.notifications.setVisible(false) }
    }
}

private struct AttentionToastCard: View {
    let item: AttentionToast
    @Environment(\.dynamicTypeSize) private var typeSize
    private var color: Color {
        switch item.kind {
        case .completed: InterfaceStyle.success
        case .approval, .input: InterfaceStyle.warning
        case .failed: InterfaceStyle.failure
        }
    }
    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: item.kind.symbol)
                .font(.body.weight(.medium)).foregroundStyle(color)
                .padding(.top, 2)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 5) {
                Text(item.session.title)
                    .font(.subheadline.weight(.semibold)).foregroundStyle(.primary)
                    .lineLimit(typeSize.isAccessibilitySize ? 3 : 1)
                Text(item.summary.isEmpty ? item.kind.label : "\(item.kind.label) · \(item.summary)")
                    .font(.caption).foregroundStyle(.secondary)
                    .lineLimit(typeSize.isAccessibilitySize ? 3 : 2)
                    .multilineTextAlignment(.leading)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Image(systemName: "chevron.right")
                .font(.caption2.weight(.semibold)).foregroundStyle(.tertiary)
                .padding(.top, 4).accessibilityHidden(true)
        }
        .padding(16)
        .frame(maxWidth: .infinity, minHeight: 60, alignment: .leading)
        .contentShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
        .modifier(FloatingGlassSurface(shape: RoundedRectangle(cornerRadius: 16, style: .continuous), interactive: true))
        .shadow(color: .black.opacity(0.10), radius: 12, y: 4)
        .accessibilityElement(children: .combine)
    }
}

/// Applied to both native and history details, including newly created and forked sessions.
struct ViewedConversation: ViewModifier {
    @Environment(ConnectionController.self) private var connection
    let id: String
    func body(content: Content) -> some View {
        content
            .onChange(of: id, initial: true) { _, id in connection.notifications.setViewedSession(id) }
            .onAppear { connection.notifications.setViewedSession(id) }
            .onDisappear {
                if connection.notifications.viewedSessionID == id { connection.notifications.setViewedSession(nil) }
            }
    }
}
