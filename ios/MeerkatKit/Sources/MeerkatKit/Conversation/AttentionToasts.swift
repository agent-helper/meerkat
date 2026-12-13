import Foundation
import Observation

public enum AttentionToastKind: Sendable {
    case approval, input, completed, failed
    public var label: String {
        switch self {
        case .approval: "等审批"
        case .input: "等回答"
        case .completed: "跑完一轮"
        case .failed: "出错中断"
        }
    }
    public var symbol: String {
        switch self {
        case .approval: "hand.raised.fill"
        case .input: "questionmark.bubble.fill"
        case .completed: "checkmark.circle.fill"
        case .failed: "exclamationmark.circle.fill"
        }
    }
}

public struct AttentionToast: Identifiable {
    public let id: String
    public let session: CatalogSession
    public let kind: AttentionToastKind
    public let summary: String
    public let expires: Date
}

/// Transient foreground UI, independent of the Host's handled/unhandled state.
@MainActor @Observable
public final class AttentionToasts {
    public static let limit = 3
    public static let lifetime: TimeInterval = 5
    public private(set) var items: [AttentionToast] = []
    public private(set) var viewedSessionID: String?
    @ObservationIgnored private var visible = false
    @ObservationIgnored private var seen: Set<String>?
    @ObservationIgnored private var identity: String?

    public init() {}
    public func setVisible(_ visible: Bool) {
        self.visible = visible
        if !visible { items.removeAll() }
    }
    public func setViewedSession(_ id: String?) {
        viewedSessionID = id
        items.removeAll { $0.session.id == id }
    }
    public func dismiss(_ id: String) { items.removeAll { $0.id == id } }
    public func expire(now: Date = Date()) { items.removeAll { $0.expires <= now } }
    func reset() {
        items.removeAll(); seen = nil; identity = nil
    }

    func receive(_ page: Meerkat_V1_DesktopAttentionPage, sessions: [CatalogSession], now: Date = Date()) {
        let incomingIdentity = "\(page.identity.hostID):\(page.identity.epoch)"
        if identity != incomingIdentity { reset(); identity = incomingIdentity }
        let previous = seen
        // IDs stay consumed even when a bounded snapshot temporarily omits them.
        seen = (previous ?? []).union(page.notices.map(\.id))
        let pending = Set(page.notices.filter { !$0.handled }.map(\.id))
        items.removeAll { !pending.contains($0.id) }
        defer { expire(now: now) }
        guard let previous else { return }
        // Stable order for notices sharing the Host's timestamp: page order is newest first.
        let incoming = page.notices.reversed().sorted { $0.atMs < $1.atMs }
        for notice in incoming where !previous.contains(notice.id) && !notice.handled {
            guard visible, !notice.id.isEmpty,
                  let provider = CatalogSession.provider(notice.session.provider),
                  !notice.session.sessionID.isEmpty else { continue }
            let key = "\(provider):\(notice.session.sessionID)"
            guard key != viewedSessionID else { continue }
            let kind: AttentionToastKind
            switch notice.kind {
            case .approval: kind = .approval
            case .input: kind = .input
            case .completed: kind = .completed
            case .failed: kind = .failed
            default: continue
            }
            let session = sessions.first { $0.id == key } ?? CatalogSession(
                provider: provider, sessionID: notice.session.sessionID, title: "", cwd: notice.cwd,
                status: "done", kind: "history", projectID: nil, projectName: nil, temporary: nil, updated: nil)
            items.append(AttentionToast(id: notice.id, session: session, kind: kind,
                summary: notice.summary, expires: now.addingTimeInterval(Self.lifetime)))
        }
        if items.count > Self.limit { items.removeFirst(items.count - Self.limit) }
    }

    func refresh(bridge: BridgeClient, sessions: [CatalogSession], sourceFilter: SessionSourceFilter = []) async {
        var request = Meerkat_V1_AttentionRequest()
        if !sourceFilter.isEmpty { request.sourceFilter = sourceFilter.wire }
        do {
            let reply = try await bridge.send(.attention(request), timeout: .seconds(8))
            try Task.checkCancellation()
            guard case let .attention(page) = reply else { return }
            receive(page, sessions: sessions)
        } catch is CancellationError {} catch {
            // Older Hosts may not implement this optional UI feed; the catalog stays usable.
            Log.connection.debug("Attention snapshot unavailable: \(error.localizedDescription, privacy: .public)")
        }
    }
}
