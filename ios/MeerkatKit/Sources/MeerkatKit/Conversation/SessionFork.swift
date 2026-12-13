import Foundation
import Observation

/// A new session branched off another, which its first message starts: through the reply
/// `forkID` names, else all of it. The original stays as it is.
@MainActor @Observable
public final class SessionFork: Identifiable {
    public let id = UUID()
    public let forkID: String?
    public var text = ""
    public private(set) var sending = false
    public private(set) var error: String?
    public var valid: Bool { !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && text.utf8.count <= 16_000 }
    @ObservationIgnored private let provider: String
    @ObservationIgnored private let sessionID: String
    @ObservationIgnored private let epoch: String
    @ObservationIgnored private let send: BridgeSendHandler
    /// Kept until the Host takes it, so a retry of the same text can't fork twice.
    @ObservationIgnored private var pending: Meerkat_V1_Fork?

    init(provider: String, sessionID: String, forkID: String?, epoch: String, send: @escaping BridgeSendHandler) {
        self.provider = provider; self.sessionID = sessionID; self.forkID = forkID
        self.epoch = epoch; self.send = send
    }
    /// The new session, or nil with `error` saying why.
    public func submit() async -> CatalogSession? {
        guard valid, !sending else { return nil }
        var fork = Meerkat_V1_Fork()
        fork.epoch = epoch; fork.provider = Meerkat_V1_Provider(wire: provider) ?? .unspecified
        fork.sessionID = sessionID; fork.text = text
        if let forkID { fork.forkID = forkID }
        // Sent again unchanged, it keeps its id: the Host answers with the first receipt.
        if let pending, pending.text == fork.text, pending.forkID == fork.forkID, pending.hasForkID == fork.hasForkID {
            fork = pending
        } else {
            fork.id = UUID().uuidString
        }
        pending = fork
        sending = true; defer { sending = false }
        do {
            let receipt = try await sendChange(send, .fork(fork))
            guard receipt.snapshot.hasSession, let session = CatalogSession(receipt.snapshot.session) else {
                throw BridgeFailure.host("invalid_response")
            }
            text = ""; pending = nil; error = nil
            return session
        } catch {
            // Only whole-session Forks are refused for a running turn.
            self.error = error as? BridgeFailure == .host("session_running")
                ? "会话正在执行，等这一轮结束后再分叉，或从已结束的回复分叉"
                : error.localizedDescription
            return nil
        }
    }
}
