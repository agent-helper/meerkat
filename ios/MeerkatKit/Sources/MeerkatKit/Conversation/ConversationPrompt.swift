import Foundation

/// What a user prompt holds besides typed text, read by desktop's `agent_history::pasted` and
/// `agent_history::image_refs`: Claude Code stores each paste between `<pasted_content id="…">`
/// and `</pasted_content id="…">` lines, and `[Image #N]` where an image sent with the prompt
/// stands. `N` counts the images pasted in the session, so a message's images go with its
/// placeholders by ascending `N`.
public enum ConversationPrompt {
    public enum Part: Equatable, Sendable {
        /// What was typed around the pastes, without the whitespace at its ends.
        case typed(String)
        case pasted(String)
    }

    /// A paste with more line breaks or characters than these starts folded, as the Claude Code CLI
    /// folds it into `[Pasted text #1 +N lines]`.
    public static let foldBreaks = 2
    public static let foldCharacters = 800

    /// The typed and pasted parts of `text`, in order; blank typed parts are left out.
    public static func parts(_ text: String) -> [Part] {
        var parts: [Part] = []
        var rest = text[...]
        while let (before, pasted, after) = next(rest) {
            typed(before, into: &parts)
            parts.append(.pasted(String(pasted)))
            rest = after
        }
        typed(rest, into: &parts)
        return parts
    }

    public static func folds(_ paste: String) -> Bool {
        paste.utf8.filter { $0 == UInt8(ascii: "\n") }.count > foldBreaks || paste.unicodeScalars.count > foldCharacters
    }

    /// Each `[Image #N]` in `text`, with its `N`.
    public static func imageReferences(in text: String) -> [(range: Range<String.Index>, number: Int)] {
        var found: [(range: Range<String.Index>, number: Int)] = []
        var at = text.startIndex
        while let open = text.range(of: "[Image #", range: at..<text.endIndex) {
            let digits = text[open.upperBound...].prefix { ("0"..."9").contains($0) }
            if let number = Int(digits), digits.endIndex < text.endIndex, text[digits.endIndex] == "]" {
                let end = text.index(after: digits.endIndex)
                found.append((open.lowerBound..<end, number))
                at = end
            } else {
                at = open.upperBound
            }
        }
        return found
    }

    /// The `N`s that `text` names, ascending: the place of an `N` here is the place of its image among
    /// the message's.
    public static func imageNumbers(in text: String) -> [Int] {
        Array(Set(imageReferences(in: text).map(\.number))).sorted()
    }

    /// `text` without whitespace and placeholders at its ends, where they stand for the images shown
    /// with it.
    public static func trimmingImages(_ text: String) -> String {
        var text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        while true {
            let found = imageReferences(in: text)
            var start = text.startIndex
            var end = text.endIndex
            if let first = found.first, first.range.lowerBound == text.startIndex { start = first.range.upperBound }
            if let last = found.last, last.range.upperBound == text.endIndex, last.range.lowerBound >= start {
                end = last.range.lowerBound
            }
            if start == text.startIndex, end == text.endIndex { return text }
            text = String(text[start..<end]).trimmingCharacters(in: .whitespacesAndNewlines)
        }
    }

    private static func typed(_ text: Substring, into parts: inout [Part]) {
        let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if !text.isEmpty { parts.append(.typed(text)) }
    }

    /// The text before the first closed paste, the paste without the line breaks next to its tags, and
    /// the text after it.
    private static func next(_ text: Substring) -> (Substring, Substring, Substring)? {
        guard let open = text.range(of: "<pasted_content"),
              let opened = text[open.upperBound...].firstIndex(of: ">") else { return nil }
        // Only attributes may follow the name, as in `<pasted_content id="85c2">`.
        let attributes = text[open.upperBound..<opened]
        guard attributes.first.map(\.isWhitespace) ?? true else { return nil }
        let body = text.index(after: opened)
        guard let close = text[body...].range(of: "</pasted_content"),
              let closed = text[close.upperBound...].firstIndex(of: ">") else { return nil }
        var pasted = text[body..<close.lowerBound]
        if pasted.hasPrefix("\n") { pasted = pasted.dropFirst() }
        if pasted.hasSuffix("\n") { pasted = pasted.dropLast() }
        return (text[..<open.lowerBound], pasted, text[text.index(after: closed)...])
    }
}
