import Foundation

extension ConversationMarkdownDocument {
    /// Markdown that this parser reads back to the same blocks; a translation and its copy are built from it.
    public static func markdown(_ blocks: [Block]) -> String {
        blocks.map(markdown(of:)).joined(separator: "\n\n")
    }

    private static func markdown(of block: Block) -> String {
        switch block {
        case let .paragraph(text): return text
        case let .heading(text, level): return String(repeating: "#", count: level) + " " + text
        case let .listItem(text, marker, depth): return item(text, marker: marker == "•" ? "-" : marker, depth: depth)
        case let .task(text, checked, depth): return item(text, marker: checked ? "- [x]" : "- [ ]", depth: depth)
        case let .quote(blocks, callout):
            var inner = markdown(blocks)
            if let callout { inner = "[!\(callout.rawValue.uppercased())]" + (inner.isEmpty ? "" : "\n" + inner) }
            return inner.components(separatedBy: "\n").map { $0.isEmpty ? ">" : "> " + $0 }.joined(separator: "\n")
        case let .code(code, language):
            let fence = String(repeating: "`", count: max(3, longestRun(of: "`", in: code) + 1))
            return fence + language + "\n" + code + "\n" + fence
        case let .table(table):
            func row(_ cells: [String]) -> String {
                "| " + cells.map {
                    $0.replacingOccurrences(of: "|", with: "\\|").replacingOccurrences(of: "\n", with: "<br>")
                }.joined(separator: " | ") + " |"
            }
            let delimiters = table.alignments.map {
                switch $0 {
                case .leading: ":---"
                case .center: ":---:"
                case .trailing: "---:"
                }
            }
            return ([row(table.header), "| " + delimiters.joined(separator: " | ") + " |"] + table.rows.map(row))
                .joined(separator: "\n")
        case .divider: return "---"
        }
    }

    /// Continuation lines hang under the item's text, which is where the parser looks for them.
    private static func item(_ text: String, marker: String, depth: Int) -> String {
        let indent = String(repeating: " ", count: depth * 2)
        let hang = indent + String(repeating: " ", count: marker.count + 1)
        let lines = text.components(separatedBy: "\n")
        let first = indent + marker + (lines[0].isEmpty ? "" : " " + lines[0])
        return first + lines.dropFirst().map { $0.isEmpty ? "\n" : "\n" + hang + $0 }.joined()
    }
}

/// The inline Markdown of one block: the same parse the conversation renders with, and its inverse.
public enum InlineMarkdown {
    public static func parse(_ string: String) -> AttributedString {
        (try? AttributedString(markdown: string, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace)))
            ?? AttributedString(string)
    }

    /// Writes code, emphasis, strikethrough and links; other attributes are dropped.
    public static func markdown(_ text: AttributedString) -> String {
        var result = ""
        for (link, range) in text.runs[\.link] {
            let inner = spans(text[range])
            result += link.map { "[" + inner + "](" + $0.absoluteString + ")" } ?? inner
        }
        return result.components(separatedBy: "\n").map(escapingBlockStart).joined(separator: "\n")
    }

    /// `1. x` becomes `1\. x` and `- x` becomes `\- x`, so a translated line never opens a list, heading or quote.
    private static func escapingBlockStart(_ line: String) -> String {
        guard ConversationMarkdownDocument.startsBlock(line) else { return line }
        let indent = line.prefix { $0 == " " }
        let rest = line.dropFirst(indent.count)
        let digits = rest.prefix(while: \.isNumber)
        return indent + digits + "\\" + rest.dropFirst(digits.count)
    }

    private static func spans(_ text: AttributedSubstring) -> String {
        var result = ""
        for (intent, range) in text.runs[\.inlinePresentationIntent] {
            let content = String(text[range].characters)
            let intent = intent ?? []
            if intent.contains(.code) {
                let fence = String(repeating: "`", count: longestRun(of: "`", in: content) + 1)
                let pad = content.hasPrefix("`") || content.hasSuffix("`") ? " " : ""
                result += fence + pad + content + pad + fence
                continue
            }
            // Delimiters next to whitespace, or between punctuation and a letter (`**注意：**运行`), don't open or
            // close, so edge whitespace and punctuation stay outside them.
            let edge: (Character) -> Bool = { $0.isWhitespace || $0.isPunctuation }
            let leading = String(content.prefix(while: edge))
            let rest = content.dropFirst(leading.count)
            let trailing = String(rest.reversed().prefix(while: edge).reversed())
            var piece = escaped(String(rest.dropLast(trailing.count)))
            if !piece.isEmpty {
                if intent.contains(.strikethrough) { piece = "~~" + piece + "~~" }
                if intent.contains(.emphasized) { piece = "*" + piece + "*" }
                if intent.contains(.stronglyEmphasized) { piece = "**" + piece + "**" }
            }
            result += escaped(leading) + piece + escaped(trailing)
        }
        return result
    }

    private static func escaped(_ text: String) -> String {
        var result = ""
        let characters = Array(text)
        for (index, character) in characters.enumerated() {
            switch character {
            case "\\", "`", "*", "[", "]", "~", "<": result.append("\\")
            case "_":
                let inWord = index > 0 && index + 1 < characters.count
                    && characters[index - 1].isLetterOrDigit && characters[index + 1].isLetterOrDigit
                if !inWord { result.append("\\") }
            default: break
            }
            result.append(character)
        }
        return result
    }
}

private func longestRun(of character: Character, in text: String) -> Int {
    var longest = 0, current = 0
    for each in text {
        current = each == character ? current + 1 : 0
        longest = max(longest, current)
    }
    return longest
}

private extension Character {
    var isLetterOrDigit: Bool { isLetter || isNumber }
}
