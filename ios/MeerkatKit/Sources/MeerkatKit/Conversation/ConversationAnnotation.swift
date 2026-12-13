import Foundation

/// Text the user picked out of an earlier reply for their message to address (Codex's response
/// annotations), with what they said about it. The Host reads them off the message's text; a later
/// reply names the `N`th as `:codex-annotation{index="N"}`, which shows as its label, as on desktop.
public struct ConversationAnnotation: Equatable, Sendable {
    public var text: String
    public var comment: String?

    public init(text: String, comment: String? = nil) {
        self.text = text
        self.comment = comment
    }

    init(_ annotation: Meerkat_V1_Annotation) {
        self.init(text: annotation.text, comment: annotation.hasComment ? annotation.comment : nil)
    }

    /// What a reply's `:codex-annotation{index="N"}` reads as.
    public static func label(_ index: Int) -> String { "注释 \(index)" }

    /// What a message says of how many it has.
    public static func count(_ count: Int) -> String { "\(count) 条注释" }

    /// Each `:codex-annotation{index="N"}` in `text` outside code and links becomes its label, with the
    /// attributes the directive had; returns where the labels are. An index Codex would not write, as
    /// `0` or `01`, stays as written.
    @discardableResult
    public static func label(in text: inout AttributedString) -> [Range<AttributedString.Index>] {
        let plain = String(text.characters)
        guard plain.contains(":codex-annotation{") else { return [] }
        let directive = #/:codex-annotation\{\s*index=(?:"([1-9][0-9]*)"|'([1-9][0-9]*)'|([1-9][0-9]*))\s*\}/#
        // In characters, which a label changes the count of for those after it.
        var shift = 0
        var labels: [(start: Int, count: Int)] = []
        for match in plain.matches(of: directive) {
            guard let digits = match.1 ?? match.2 ?? match.3, let index = Int(digits) else { continue }
            let start = plain.distance(from: plain.startIndex, to: match.range.lowerBound) + shift
            let length = plain[match.range].count
            let lower = text.index(text.startIndex, offsetByCharacters: start)
            let upper = text.index(lower, offsetByCharacters: length)
            guard let attributes = text[lower..<upper].runs.first?.attributes,
                  text[lower..<upper].runs.allSatisfy({
                      $0.link == nil && $0.inlinePresentationIntent?.contains(.code) != true
                  }) else { continue }
            let label = label(index)
            text.replaceSubrange(lower..<upper, with: AttributedString(label, attributes: attributes))
            labels.append((start, label.count))
            shift += label.count - length
        }
        return labels.map { label in
            let lower = text.index(text.startIndex, offsetByCharacters: label.start)
            return lower..<text.index(lower, offsetByCharacters: label.count)
        }
    }
}
