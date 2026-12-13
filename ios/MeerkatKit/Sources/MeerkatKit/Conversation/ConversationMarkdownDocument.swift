import CoreGraphics
import Foundation

/// A small, streaming-safe block parser. Inline formatting stays with the platform's Markdown parser.
public struct ConversationMarkdownDocument: Equatable, Sendable {
    public enum Block: Equatable, Sendable {
        case paragraph(String)
        case heading(String, level: Int)
        case listItem(String, marker: String, depth: Int)
        case task(String, checked: Bool, depth: Int)
        /// Quoted lines parse as a document of their own, so quotes hold lists, code, tables and quotes.
        case quote([Block], callout: Callout?)
        case code(String, language: String)
        case table(Table)
        case divider

        public var isListItem: Bool {
            switch self {
            case .listItem, .task: true
            default: false
            }
        }
    }

    /// A GitHub alert: a quote whose first line is `[!NOTE]` and the like.
    public enum Callout: String, Equatable, Sendable { case note, tip, important, warning, caution }

    public struct Table: Equatable, Sendable {
        /// GFM's unmarked columns are leading.
        public enum Alignment: Equatable, Sendable { case leading, center, trailing }
        public let header: [String]
        public let alignments: [Alignment]
        /// Exactly one cell per header cell.
        public let rows: [[String]]
        public init(header: [String], alignments: [Alignment], rows: [[String]]) {
            self.header = header; self.alignments = alignments; self.rows = rows
        }
    }

    public let blocks: [Block]

    public init(_ text: String) {
        let lines = text.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n")
        var result: [Block] = []
        var paragraph: [String] = []
        var quote: [String] = []
        var table: (header: [String], alignments: [Table.Alignment], rows: [[String]])?
        var fence: (character: Character, count: Int, indent: Int, language: String)?
        var code: [String] = []
        var blank = false
        func flushText() {
            if !paragraph.isEmpty { result.append(.paragraph(paragraph.joined(separator: "\n"))); paragraph = [] }
            if !quote.isEmpty { result.append(Self.quote(quote)); quote = [] }
            if let open = table { result.append(.table(Table(header: open.header, alignments: open.alignments, rows: open.rows))); table = nil }
        }
        for line in lines {
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            let indent = line.prefix(while: { $0 == " " }).count
            if let active = fence {
                let run = trimmed.prefix(while: { $0 == active.character }).count
                if indent <= active.indent + 3, run >= active.count, trimmed.dropFirst(run).isEmpty {
                    result.append(.code(code.joined(separator: "\n"), language: active.language))
                    code = []; fence = nil
                } else { code.append(String(line.dropFirst(min(indent, active.indent)))) }
                continue
            }
            let afterBlank = blank
            blank = trimmed.isEmpty
            // Lines under a list item continue it, and a fence there may sit deeper than three spaces.
            let inItem = paragraph.isEmpty && quote.isEmpty && table == nil && result.last?.isListItem == true
            if indent <= 3 || inItem, let first = trimmed.first, first == "`" || first == "~" {
                let run = trimmed.prefix(while: { $0 == first }).count
                let info = String(trimmed.dropFirst(run)).trimmingCharacters(in: .whitespaces)
                if run >= 3, first != "`" || !info.contains("`") {
                    flushText()
                    fence = (first, run, indent, String(info.split(whereSeparator: \.isWhitespace).first ?? ""))
                    continue
                }
            }
            if trimmed.isEmpty { flushText(); continue }
            if let columns = table?.header.count {
                if !Self.startsBlock(line, trimmed: trimmed, indent: indent) {
                    let cells = Self.cells(trimmed)
                    table?.rows.append(Array(cells.prefix(columns)) + Array(repeating: "", count: max(0, columns - cells.count)))
                    continue
                }
                flushText()
            }
            // Streaming keeps the header as text until a matching delimiter row arrives.
            if let header = paragraph.last, let alignments = Self.delimiterRow(trimmed), Self.cells(header).count == alignments.count {
                paragraph.removeLast(); flushText()
                table = (Self.cells(header), alignments, []); continue
            }
            if let level = Self.headingLevel(trimmed, indent: indent) {
                flushText()
                let title = String(trimmed.dropFirst(level + 1))
                result.append(.heading(title.replacingOccurrences(of: #"(^|\s+)#+\s*$"#, with: "", options: .regularExpression), level: level))
                continue
            }
            if Self.isDivider(trimmed) { flushText(); result.append(.divider); continue }
            if trimmed.hasPrefix(">") {
                if !paragraph.isEmpty { flushText() }
                let rest = trimmed.dropFirst()
                quote.append(String(rest.first == " " ? rest.dropFirst() : rest)); continue
            }
            if !quote.isEmpty { flushText() }
            if let item = Self.listItem(line, indent: indent) { flushText(); result.append(item); continue }
            let content = String(line.drop(while: { $0 == " " || $0 == "\t" }))
            if inItem, !afterBlank || indent >= 2 {
                result[result.count - 1] = result[result.count - 1].continued(with: content, afterBlank: afterBlank)
            } else { paragraph.append(content) }
        }
        if let fence { result.append(.code(code.joined(separator: "\n"), language: fence.language)) }
        else { flushText() }
        blocks = result
    }

    private static func quote(_ lines: [String]) -> Block {
        let marker = lines[0].trimmingCharacters(in: .whitespaces)
        if marker.hasPrefix("[!"), marker.hasSuffix("]"), let callout = Callout(rawValue: marker.dropFirst(2).dropLast().lowercased()) {
            return .quote(ConversationMarkdownDocument(lines.dropFirst().joined(separator: "\n")).blocks, callout: callout)
        }
        return .quote(ConversationMarkdownDocument(lines.joined(separator: "\n")).blocks, callout: nil)
    }

    private static func headingLevel(_ trimmed: String, indent: Int) -> Int? {
        let hashes = trimmed.prefix(while: { $0 == "#" }).count
        return indent <= 3 && (1...6).contains(hashes) && trimmed.dropFirst(hashes).first == " " ? hashes : nil
    }

    private static func isDivider(_ trimmed: String) -> Bool {
        let rule = trimmed.filter { !$0.isWhitespace }
        guard rule.count >= 3, let first = rule.first, ["-", "*", "_"].contains(first) else { return false }
        return rule.allSatisfy { $0 == first }
    }

    private static func listItem(_ line: String, indent: Int) -> Block? {
        guard let match = listPattern.firstMatch(in: line, range: NSRange(line.startIndex..., in: line)),
              let markerRange = Range(match.range(at: 2), in: line),
              let contentRange = Range(match.range(at: 3), in: line) else { return nil }
        let marker = String(line[markerRange]), content = String(line[contentRange])
        let depth = min(indent / 2, 6)
        for (box, checked) in [("[ ]", false), ("[x]", true), ("[X]", true)] where content == box || content.hasPrefix(box + " ") {
            return .task(String(content.dropFirst(box.count)).trimmingCharacters(in: .whitespaces), checked: checked, depth: depth)
        }
        return .listItem(content, marker: ["-", "*", "+"].contains(marker) ? "•" : marker, depth: depth)
    }

    /// Whether this line alone would open a heading, divider, quote or list item.
    static func startsBlock(_ line: String) -> Bool {
        startsBlock(line, trimmed: line.trimmingCharacters(in: .whitespaces), indent: line.prefix(while: { $0 == " " }).count)
    }

    /// GFM ends a table at a blank line or at the start of another block.
    private static func startsBlock(_ line: String, trimmed: String, indent: Int) -> Bool {
        headingLevel(trimmed, indent: indent) != nil || isDivider(trimmed) || trimmed.hasPrefix(">") || listItem(line, indent: indent) != nil
    }

    /// Splits a row on unescaped pipes; `\|` stays in the cell as `|`, and `<br>` breaks the line.
    private static func cells(_ row: String) -> [String] {
        var text = Substring(row.trimmingCharacters(in: .whitespaces))
        if text.hasPrefix("|") { text = text.dropFirst() }
        var cells: [String] = [], cell = "", escaped = false
        for character in text {
            if escaped {
                if character != "|" { cell.append("\\") }
                cell.append(character); escaped = false
            } else if character == "\\" { escaped = true }
            else if character == "|" { cells.append(cell); cell = "" }
            else { cell.append(character) }
        }
        if escaped { cell.append("\\") }
        // A closing pipe ends the last cell rather than opening an empty one.
        if cells.isEmpty || !cell.trimmingCharacters(in: .whitespaces).isEmpty { cells.append(cell) }
        return cells.map {
            $0.trimmingCharacters(in: .whitespaces)
                .replacingOccurrences(of: #"<br\s*/?>"#, with: "\n", options: [.regularExpression, .caseInsensitive])
        }
    }

    private static func delimiterRow(_ trimmed: String) -> [Table.Alignment]? {
        guard trimmed.contains("|") else { return nil }
        var alignments: [Table.Alignment] = []
        for cell in cells(trimmed) {
            let leading = cell.hasPrefix(":"), trailing = cell.count > 1 && cell.hasSuffix(":")
            let dashes = cell.dropFirst(leading ? 1 : 0).dropLast(trailing ? 1 : 0)
            guard !dashes.isEmpty, dashes.allSatisfy({ $0 == "-" }) else { return nil }
            alignments.append(leading && trailing ? .center : trailing ? .trailing : .leading)
        }
        return alignments
    }

    private static let listPattern = try! NSRegularExpression(pattern: #"^( *)([-*+]|[0-9]+[.)])\s+(.+)$"#)
}

extension ConversationMarkdownDocument.Table {
    /// Splits `width` by the columns' unwrapped widths, as desktop's `column_widths` does. With room to spare
    /// every column grows in proportion; without, columns narrower than an even share keep their width and
    /// the others split the rest in proportion. Whole points; the last column takes the rounding.
    public static func columnWidths(_ natural: [CGFloat], width: CGFloat, least: CGFloat) -> [CGFloat] {
        guard !natural.isEmpty else { return [] }
        let least = min(least, width / CGFloat(natural.count))
        let natural = natural.map { max($0, least) }
        let total = natural.reduce(0, +)
        var widths: [CGFloat]
        if total <= 0 {
            widths = natural.map { _ in width / CGFloat(natural.count) }
        } else if total <= width {
            widths = natural.map { $0 * width / total }
        } else {
            var whole = Array(repeating: false, count: natural.count)
            var left = width
            while true {
                let share = left / CGFloat(max(whole.filter { !$0 }.count, 1))
                var changed = false
                for index in natural.indices where !whole[index] && natural[index] <= share {
                    whole[index] = true; left -= natural[index]; changed = true
                }
                if !changed { break }
            }
            let rest = natural.indices.filter { !whole[$0] }.reduce(0) { $0 + natural[$1] }
            widths = natural.indices.map { whole[$0] ? natural[$0] : natural[$0] * left / rest }
        }
        widths = widths.map { $0.rounded(.down) }
        widths[widths.count - 1] = width - widths.dropLast().reduce(0, +)
        return widths
    }

    /// The narrowest width from which `columnWidths` leaves no column below `least`, at that width and every
    /// wider one. Columns wider than an even share shrink in proportion, so one can fall below `least` even when
    /// every minimum fits; and each column that turns whole squeezes the rest, so readability is not monotonic.
    public static func fittingWidth(_ natural: [CGFloat], least: CGFloat) -> CGFloat {
        let sorted = natural.map { max($0, least) }.sorted()
        let total = sorted.reduce(0, +)
        var fitting = CGFloat(sorted.count) * least
        var whole: CGFloat = 0, from = -CGFloat.infinity
        for (index, narrowest) in sorted.enumerated() {
            // From `from` the columns before `index` keep their width and `narrowest` is the narrowest one shrunk.
            // It stays below `least` short of `readable`, and turns whole itself at `until`.
            let until = whole + CGFloat(sorted.count - index) * narrowest
            let readable = whole + least * (total - whole) / narrowest
            if min(readable, until) > from { fitting = max(fitting, min(readable, until)) }
            whole += narrowest
            from = until
        }
        return fitting.rounded(.up)
    }
}

private extension ConversationMarkdownDocument.Block {
    func continued(with text: String, afterBlank: Bool) -> Self {
        let separator = afterBlank ? "\n\n" : "\n"
        switch self {
        case let .listItem(item, marker, depth): return .listItem(item + separator + text, marker: marker, depth: depth)
        case let .task(item, checked, depth): return .task(item + separator + text, checked: checked, depth: depth)
        default: return self
        }
    }
}
