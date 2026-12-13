/// A pull gesture has no persistent layout/inset state. Releasing always resets it.
public struct PullRefreshState: Equatable, Sendable {
    public private(set) var distance: Double = 0
    public private(set) var dragging = false
    public var ready: Bool { dragging && distance >= 72 }

    public init() {}
    public mutating func beginDrag() {
        guard !dragging else { return }
        dragging = true
        distance = 0
    }
    public mutating func update(offset: Double) {
        distance = max(0, offset)
    }
    @discardableResult
    public mutating func release() -> Bool {
        let refresh = ready
        dragging = false
        distance = 0
        return refresh
    }
}
