import Foundation
import Observation

/// One presentation's review. Partial pages and tokens never become reusable approval state.
@MainActor @Observable
public final class ApprovalReview: Identifiable {
    public let id = UUID()
    public let pending: SessionPendingRequest
    let epoch: String
    let provider: String
    let sessionID: String
    public private(set) var loading = false
    public private(set) var complete = false
    public private(set) var content = ""
    public private(set) var detail: JSONValue = .null
    public private(set) var error: String?
    public private(set) var loadedBytes: UInt64 = 0
    public private(set) var totalBytes: UInt64 = 0
    private var operations: [String] = []
    private(set) var token: String?
    private var startedAt: Date?
    private var active = true
    private var generation: UInt64 = 0
    @ObservationIgnored private let send: BridgeSendHandler
    @ObservationIgnored private let now: () -> Date

    public var expired: Bool { startedAt.map { now().timeIntervalSince($0) >= 600 } ?? false }
    public var invalidated: Bool { !active }
    public var canApprove: Bool { allows("approve") }
    /// Whether the full text, read and still current, may be answered by `operation`.
    public func allows(_ operation: String) -> Bool {
        active && complete && !loading && !expired && token != nil && operations.contains(operation)
    }
    /// Whether the full text's operations include approving at all.
    var offersApproval: Bool { operations.contains("approve") }
    /// The ways the full text's operations offer to start a plan, the suggested one first.
    public var planStarts: [String] { operations.filter(SessionPendingRequest.startsPlan) }
    /// The plan, once its full text is read.
    public var planText: String? { pending.plan ? detail["input"]["plan"].string : nil }
    /// What the full text asks, once read.
    public var prompt: ApprovalPrompt { ApprovalPrompt(detail: detail, content: content) }
    /// The detail as its technical view shows it: without `request` where it only repeats
    /// `input`, as Codex's does.
    public var technicalDetail: JSONValue {
        guard case var .object(fields) = detail, fields["request"] == fields["input"] else { return detail }
        fields["request"] = nil
        return .object(fields)
    }

    init(pending: SessionPendingRequest, epoch: String, provider: String, sessionID: String,
         now: @escaping () -> Date = Date.init, send: @escaping BridgeSendHandler) {
        self.pending = pending; self.epoch = epoch; self.provider = provider
        self.sessionID = sessionID; self.now = now; self.send = send
    }

    public func invalidate(message: String? = nil) {
        generation &+= 1; active = false; loading = false
        clear(); error = message
    }

    private func clear() {
        token = nil; complete = false; content = ""; detail = .null
        operations = []; loadedBytes = 0; totalBytes = 0; startedAt = nil
    }

    public func load() async {
        guard active, !loading else { return }
        generation &+= 1
        let current = generation
        clear(); error = nil; loading = true
        defer { if current == generation { loading = false } }
        do {
            startedAt = now()
            var data = Data()
            var expectedTotal: UInt64?
            guard let wire = Meerkat_V1_Provider(wire: provider) else { throw BridgeFailure.host("invalid_response") }
            while true {
                var read = Meerkat_V1_PendingDetail()
                read.epoch = epoch; read.provider = wire; read.sessionID = sessionID
                read.pendingID = pending.id; read.offset = loadedBytes
                if let token { read.reviewToken = token }
                guard case let .pendingDetail(page) = try await sendControl(send, .pendingDetail(read)) else {
                    throw BridgeFailure.host("invalid_response")
                }
                try Task.checkCancellation()
                guard current == generation, active else { return }
                guard page.epoch == epoch else { throw BridgeFailure.host("host_restarted") }
                let nextToken = page.reviewToken, next = page.nextOffset, total = page.totalBytes
                let chunk = page.chunk, done = page.complete
                guard page.pendingID == pending.id,
                      !nextToken.isEmpty, nextToken.utf8.count <= 4096,
                      token == nil || token == nextToken,
                      page.offset == loadedBytes,
                      total > 0, total <= 262_144, expectedTotal == nil || total == expectedTotal,
                      !chunk.isEmpty, chunk.utf8.count <= 8192,
                      next == loadedBytes + UInt64(chunk.utf8.count), next <= total,
                      done == (next == total) else { throw BridgeFailure.host("invalid_response") }
                token = nextToken; expectedTotal = total
                data.append(contentsOf: chunk.utf8)
                loadedBytes = next; totalBytes = total
                if done {
                    let payload = try JSONDecoder().decode(JSONValue.self, from: data)
                    guard let text = payload["content"].string,
                          case let .object(fields) = payload, fields["detail"] != nil else {
                        throw BridgeFailure.host("invalid_response")
                    }
                    content = text; detail = payload["detail"]
                    operations = page.operations.compactMap(SessionPendingRequest.name)
                    complete = true
                    return
                }
            }
        } catch {
            guard current == generation else { return }
            clear()
            if error is CancellationError { self.error = "读取已取消，请重新加载审批全文。" }
            else if error is DecodingError { self.error = BridgeFailure.host("invalid_response").localizedDescription }
            else { self.error = error.localizedDescription }
        }
    }
}
