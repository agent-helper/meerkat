import Foundation

/// Reading intent is separate from layout: growing output must not turn following off.
public struct ConversationReadingPosition: Equatable, Sendable {
    public private(set) var followsLatest = true
    public private(set) var hasUnreadOutput = false

    public init() {}

    public mutating func readHistory() { followsLatest = false }

    /// Reaching the bottom by hand has the same effect as the return button.
    /// Ignore unmeasured/offscreen geometry emitted during layout transitions.
    public mutating func viewportChanged(bottom: Double, height: Double) {
        guard bottom.isFinite, height.isFinite, bottom > 0, height > 0 else { return }
        if bottom <= height + 2 { reachLatest() }
    }

    public mutating func contentChanged() {
        if !followsLatest { hasUnreadOutput = true }
    }

    public mutating func reachLatest() {
        followsLatest = true
        hasUnreadOutput = false
    }
}

/// A request to scroll to the newest output. Requests made in one update arrive as one change.
public struct TranscriptBottomRequest: Equatable, Sendable {
    private var count = 0
    /// Kept apart from `count` so a follow-up request in the same update can't drop the animation.
    private var animatedCount = 0

    public init() {}

    public mutating func request(animated: Bool = false) {
        count += 1
        if animated { animatedCount = count }
    }

    /// Whether any request since `handled` asked for an animation.
    public func animates(since handled: TranscriptBottomRequest) -> Bool {
        animatedCount > handled.count
    }
}

/// What a transcript's scroll view shows, in points from the top of its content.
public struct TranscriptViewport: Equatable, Sendable {
    public var top: Double
    public var height: Double
    public var contentHeight: Double

    public init(top: Double, height: Double, contentHeight: Double) {
        self.top = top
        self.height = height
        self.contentHeight = contentHeight
    }

    /// Whether it moved up off the bottom while nothing changed size: a scroll no drag started, such
    /// as a status bar tap, which reports no scroll phase either. Resizes only clamp it to the bottom.
    public func scrolledUp(from old: TranscriptViewport) -> Bool {
        height == old.height && contentHeight == old.contentHeight
            && top < old.top - 0.5 && top + height < contentHeight - 1
    }
}

/// Presentation data, independent of any provider's wire format. The Host adapter will
/// map authoritative events to these rows once the session protocol is available.
public struct ConversationItem: Identifiable, Equatable, Sendable {
    public let id: UUID
    public var content: Content
    /// The completed turn whose actions belong below this row.
    public var replyTurn: ConversationReplyTurn? = nil
    /// What a `fork` names to keep the session through this reply; nil where unsupported.
    public var forkID: String?
    /// What the user picked out of earlier replies for this message to address; empty but on a user turn.
    public var annotations: [ConversationAnnotation] = []

    public enum Content: Equatable, Sendable {
        case user(String, [ConversationImage])
        /// A command, interruption, task or output stored as a user turn, shown as a chip.
        case marker(ConversationMarker)
        /// A user turn answering earlier `questions`.
        case answers(ConversationAnswers)
        case assistant(String)
        /// A reply that asks the user questions; a later `answers` turn may answer them.
        case questions(ConversationQuestions)
        case tool(ConversationTool)
        case toolActivity(ToolActivity)
        case notice(String)
    }

    public init(id: UUID = UUID(), content: Content, forkID: String? = nil) {
        self.id = id
        self.content = content
        self.forkID = forkID
    }
}

public struct ConversationTool: Equatable, Sendable {
    public var name: String
    public var summary: String
    public var input: String
    public var workingDirectory: String?
    public var output: String?
    public var state: State

    public enum State: String, Equatable, Sendable {
        case running, succeeded, failed, needsApproval, approved, denied, resolvedElsewhere, interrupted
    }

    public init(name: String, summary: String, input: String, workingDirectory: String? = nil,
                output: String? = nil, state: State) {
        self.name = name
        self.summary = summary
        self.input = input
        self.workingDirectory = workingDirectory
        self.output = output
        self.state = state
    }
}

public struct ConversationTimeline: Equatable, Sendable {
    public private(set) var items: [ConversationItem] = []
    public init() {}

    /// Streaming replaces a row in place, preserving scroll identity.
    public mutating func upsert(_ item: ConversationItem) {
        if let index = items.firstIndex(where: { $0.id == item.id }) {
            items[index] = item
        } else {
            items.append(item)
        }
    }

    /// Local presentation transition only. An actual transport must wait for the
    /// Host's acknowledgement before applying a decision to its authoritative state.
    @discardableResult
    public mutating func decideApproval(id: UUID, allow: Bool) -> Bool {
        guard let index = items.firstIndex(where: { $0.id == id }),
              case var .tool(tool) = items[index].content,
              tool.state == .needsApproval else { return false }
        tool.state = allow ? .approved : .denied
        items[index].content = .tool(tool)
        return true
    }
}

public struct ComposerAvailability: Equatable, Sendable {
    public let canSend: Bool
    public let canStop: Bool

    /// Busy sessions preserve the draft until the Host advertises steering/queueing.
    public init(text: String, connected: Bool, running: Bool) {
        canSend = connected && !running && !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        canStop = connected && running
    }
}

/// One action target for a completed turn, including its intermediate assistant replies.
public struct ConversationReplyTurn: Equatable, Sendable {
    public let text: String
    public let durationMilliseconds: UInt64?
    public var durationText: String? {
        durationMilliseconds.map { ActivityClock.text(Double($0) / 1000) }
    }

    /// The turns `items` end, by the index of the reply that ends each.
    static func collect(_ items: [Meerkat_V1_Item]) -> [UInt64: Self] {
        var result: [UInt64: Self] = [:]
        var parts: [String] = []
        for item in items {
            guard case let .message(message)? = item.kind else { continue }
            if message.turnStart { parts = [] }
            switch message.body {
            case .notice?, .review?: continue
            default: break
            }
            guard message.role == .assistant else { continue }
            if !message.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { parts.append(message.text) }
            if message.turnEnd {
                result[item.index] = Self(text: parts.joined(separator: "\n\n"),
                                          durationMilliseconds: message.hasDurationMs ? message.durationMs : nil)
                parts = []
            }
        }
        return result
    }
}
