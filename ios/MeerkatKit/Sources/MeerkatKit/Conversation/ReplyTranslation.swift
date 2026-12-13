import Foundation

/// Marks text a translation must carry over unchanged: code, URLs, paths and file names.
public enum KeepOriginalAttribute: AttributedStringKey {
    public typealias Value = Bool
    public static let name = "MeerkatKit.keepOriginal"
}

/// A reply split into the inline text a translator sees, and rebuilt as Markdown from what comes back.
public struct ReplyTranslation: Sendable {
    public struct Segment: Equatable, Sendable {
        public let id: String
        public let text: AttributedString
    }

    /// Only inline text with letters outside kept runs: the translator fails a whole batch on one empty request.
    public let segments: [Segment]
    private let blocks: [ConversationMarkdownDocument.Block]
    /// One entry per inline string in document order: its segment's index, or nil when it isn't sent.
    private let slots: [Int?]

    public init(_ markdown: String) {
        blocks = ConversationMarkdownDocument(markdown).blocks
        var segments: [Segment] = [], slots: [Int?] = []
        _ = Self.mapInline(blocks) { inline in
            let text = Self.marked(inline)
            if Self.unkept(text).contains(where: \.isLetter) {
                slots.append(segments.count)
                segments.append(Segment(id: String(segments.count), text: text))
            } else {
                slots.append(nil)
            }
            return inline
        }
        self.segments = segments
        self.slots = slots
    }

    /// The text outside kept runs, for telling which language the reply is in.
    public var detectableText: String {
        segments.map { Self.unkept($0.text) }.joined(separator: "\n")
    }

    /// A segment without a translation, or whose translation lost a kept run, stays as it was.
    public func markdown(translated: [String: AttributedString]) -> String {
        var visit = 0
        let rebuilt = Self.mapInline(blocks) { inline in
            defer { visit += 1 }
            guard let slot = slots[visit], let translation = translated[segments[slot].id],
                  let restored = Self.restoringKept(of: segments[slot].text, in: translation) else { return inline }
            return InlineMarkdown.markdown(restored)
        }
        return ConversationMarkdownDocument.markdown(rebuilt)
    }

    // MARK: - Walking blocks

    private static func unkept(_ text: AttributedString) -> String {
        text.runs[KeepOriginalAttribute.self].map { value, range in value == true ? "" : String(text[range].characters) }.joined()
    }

    /// Every inline string in document order; code and dividers have none.
    private static func mapInline(_ blocks: [ConversationMarkdownDocument.Block],
                                  _ transform: (String) -> String) -> [ConversationMarkdownDocument.Block] {
        blocks.map { block in
            switch block {
            case let .paragraph(text): .paragraph(transform(text))
            case let .heading(text, level): .heading(transform(text), level: level)
            case let .listItem(text, marker, depth): .listItem(transform(text), marker: marker, depth: depth)
            case let .task(text, checked, depth): .task(transform(text), checked: checked, depth: depth)
            case let .quote(inner, callout): .quote(mapInline(inner, transform), callout: callout)
            case let .table(table):
                .table(.init(header: table.header.map(transform), alignments: table.alignments,
                             rows: table.rows.map { $0.map(transform) }))
            case .code, .divider: block
            }
        }
    }

    // MARK: - Kept text

    private static func marked(_ inline: String) -> AttributedString {
        var text = InlineMarkdown.parse(inline)
        for run in text.runs where run.inlinePresentationIntent?.contains(.code) == true {
            text[run.range][KeepOriginalAttribute.self] = true
        }
        // Traditional models return plain text, so a link can only come back on text the translator leaves alone.
        for (link, range) in text.runs[\.link] where link != nil {
            text[range][KeepOriginalAttribute.self] = true
        }
        let plain = String(text.characters)
        for range in addresses(in: plain) {
            let lower = text.characters.index(text.startIndex, offsetBy: plain.distance(from: plain.startIndex, to: range.lowerBound))
            let upper = text.characters.index(lower, offsetBy: plain.distance(from: range.lowerBound, to: range.upperBound))
            text[lower..<upper][KeepOriginalAttribute.self] = true
        }
        return text
    }

    private static let url = try! NSRegularExpression(pattern: #"[A-Za-z][A-Za-z0-9+.\-]*://[!-~]+"#)
    private static let pathCharacters = try! NSRegularExpression(pattern: #"[A-Za-z0-9_.~\-/\\:@]+"#)
    private static let fileName = try! NSRegularExpression(
        pattern: #"^[A-Za-z0-9_.~\-@]*[A-Za-z0-9_\-]\.[A-Za-z][A-Za-z0-9]{0,7}(:\d+(:\d+)?)?$"#)
    private static let trailingPunctuation = Set(".,;:!?)'\"")

    /// Bare URLs, then path-like words that don't overlap them.
    private static func addresses(in text: String) -> [Range<String.Index>] {
        let whole = NSRange(text.startIndex..., in: text)
        var found = url.matches(in: text, range: whole).compactMap { Range($0.range, in: text) }.map { trimmed($0, in: text) }
        for match in pathCharacters.matches(in: text, range: whole) {
            guard let range = Range(match.range, in: text).map({ trimmed($0, in: text) }), !range.isEmpty,
                  isPathLike(String(text[range])), !found.contains(where: { $0.overlaps(range) }) else { continue }
            found.append(range)
        }
        return found.sorted { $0.lowerBound < $1.lowerBound }
    }

    private static func trimmed(_ range: Range<String.Index>, in text: String) -> Range<String.Index> {
        var upper = range.upperBound
        while upper > range.lowerBound, trailingPunctuation.contains(text[text.index(before: upper)]) {
            upper = text.index(before: upper)
        }
        return range.lowerBound..<upper
    }

    /// No whitespace, and a separator or a file extension: `docs/design`, `C:\x`, `a.swift:20`.
    static func isPathLike(_ word: String) -> Bool {
        let whole = NSRange(word.startIndex..., in: word)
        guard pathCharacters.firstMatch(in: word, range: whole)?.range == whole else { return false }
        return word.contains("/") || word.contains("\\") || fileName.firstMatch(in: word, range: whole) != nil
    }

    // MARK: - Checking a translation

    /// Every kept run goes back exactly as it was, with its code formatting and link, onto the translator's copy:
    /// the same text first, then the same text in another case (traditional models ignore `skipsTranslation`
    /// and turned `swift test` into "Swift test"); whole words before parts of words. Nil when one is missing.
    static func restoringKept(of source: AttributedString, in translation: AttributedString) -> AttributedString? {
        var result = translation
        result[result.startIndex..<result.endIndex][KeepOriginalAttribute.self] = nil
        for (value, range) in source.runs[KeepOriginalAttribute.self] where value == true {
            let kept = source[range], text = String(source[range].characters)
            var restored = false
            search: for (options, wholeWord) in [(String.CompareOptions(), true), ([], false), (.caseInsensitive, true), (.caseInsensitive, false)] {
                var start = result.startIndex
                while let found = result[start...].range(of: text, options: options) {
                    start = found.upperBound
                    // Runs restored earlier carry the attribute, so a second equal run takes the next copy.
                    guard result[found].runs.allSatisfy({ $0[KeepOriginalAttribute.self] != true }),
                          !wholeWord || isWholeWord(found, in: result) else { continue }
                    result.replaceSubrange(found, with: kept)
                    restored = true
                    break search
                }
            }
            if !restored { return nil }
        }
        return result
    }

    private static func isWholeWord(_ range: Range<AttributedString.Index>, in text: AttributedString) -> Bool {
        // Chinese next to a code name doesn't make it part of a word.
        let wordy: (Character) -> Bool = { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "_") }
        let before = range.lowerBound > text.startIndex ? text.characters[text.characters.index(before: range.lowerBound)] : nil
        let after = range.upperBound < text.endIndex ? text.characters[range.upperBound] : nil
        return !(before.map(wordy) ?? false) && !(after.map(wordy) ?? false)
    }
}
