import Foundation

/// A reply that sends a window of items: the absolute index of the window's first, and of
/// the first item it sends.
protocol IncrementalWindow {
    /// The reply says where its window starts; one that doesn't has no window to merge into.
    var hasMessagesStart: Bool { get }
    var messagesStart: UInt64 { get }
    var messagesFrom: UInt64 { get }
    var messages: [Meerkat_V1_Item] { get }
}

extension Meerkat_V1_DetailResult: IncrementalWindow {
    /// A detail page always says where it starts.
    var hasMessagesStart: Bool { true }
}
extension Meerkat_V1_Snapshot: IncrementalWindow {}

/// Reading a window of items again for only what changed. The Host tags each item it
/// sends (`v`, with its absolute `index`); the phone names what it holds by those tags in
/// `since`, and the reply sends the items from `messages_from` on.
enum IncrementalRead {
    /// The `since` naming the items of `held` from index `start`, or nil when one of them
    /// carries no tag (an incomplete cached window), so the window is read whole.
    static func since(_ held: [Meerkat_V1_Item], from start: UInt64) -> Meerkat_V1_Since? {
        let window = held.filter { $0.index >= start }
        guard window.allSatisfy({ !$0.v.isEmpty }) else { return nil }
        var since = Meerkat_V1_Since()
        since.start = start
        since.tags = window.map(\.v)
        if let last = window.last, case let .message(message)? = last.kind {
            since.length = UInt64(message.text.utf8.count)
        }
        return since
    }

    /// `held` with `reply` applied: what it holds before `messages_from`, then the reply's
    /// items, the first grown by its `append`. Items before the reply's window are kept only
    /// when `keepingEarlier` (older pages read separately). Nil when the reply does not
    /// continue `held` (or does not say where its window starts), and the window is to be read whole.
    static func merge(held: [Meerkat_V1_Item], reply: some IncrementalWindow, keepingEarlier: Bool) -> [Meerkat_V1_Item]? {
        let start = reply.messagesStart, from = reply.messagesFrom
        guard reply.hasMessagesStart, from >= start else { return nil }
        let kept = held.filter { $0.index < from && (keepingEarlier || $0.index >= start) }
        // The Host sends from `from` only to a phone holding everything in its window before it.
        guard kept.filter({ $0.index >= start }).count == from - start else { return nil }
        var incoming = reply.messages
        if let first = incoming.first, case let .append(append)? = first.kind {
            guard first.index == from, var grown = held.first(where: { $0.index == from }),
                  case var .message(message)? = grown.kind else { return nil }
            message.text += append.text
            grown.kind = .message(message)
            grown.v = first.v
            incoming[0] = grown
        }
        return kept + incoming
    }
}
