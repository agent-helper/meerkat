import Foundation

/// Lexical color ranges only: source is never modified, including incomplete streaming input.
/// The rules follow desktop's `src/highlight.rs`, so a block colors the same on both ends.
public enum CodeSyntax {
    public enum Kind: Equatable, Sendable {
        case plain, keyword, string, comment, number
        /// A name right before `(`, or a Rust macro before `!(`.
        case function
        /// A capitalized name that is not all caps.
        case type
        /// `+` and `-` lines of a diff.
        case added, removed
    }
    public struct Token: Equatable, Sendable {
        public let text: String
        public let kind: Kind
        public init(text: String, kind: Kind) { self.text = text; self.kind = kind }
    }

    public static func tokens(_ source: String, language: String) -> [Token] {
        // A bound avoids expensive highlighting on huge tool output; copying always uses the full source.
        guard !source.isEmpty, source.utf16.count <= 100_000, let language = Language(language) else {
            return [.init(text: source, kind: .plain)]
        }
        let bytes = Array(source.utf8)
        let ranges: [(Range<Int>, Kind)]
        switch language {
        case let .code(syntax): ranges = scan(syntax, bytes)
        case .diff: ranges = diff(bytes)
        case .plain: ranges = []
        }
        // Ranges end on ASCII bytes or whole words, so every slice decodes to complete scalars.
        var result: [Token] = []
        var cursor = 0
        func append(_ range: Range<Int>, _ kind: Kind) {
            result.append(.init(text: String(decoding: bytes[range], as: UTF8.self), kind: kind))
        }
        for (range, kind) in ranges {
            if range.lowerBound > cursor { append(cursor..<range.lowerBound, .plain) }
            append(range, kind)
            cursor = range.upperBound
        }
        if cursor < bytes.count { append(cursor..<bytes.count, .plain) }
        return result
    }

    /// How one language family spells comments, strings and keywords.
    private struct Syntax {
        /// A `#` comment needs whitespace or a line start before it.
        var lineComments: [String] = []
        var blockComment: (open: String, close: String)?
        /// Opener, closer, and whether the string may span lines; longest openers first.
        var strings: [(open: String, close: String, multiline: Bool)] = []
        /// `'x'` is a character literal; any other `'` (a Rust lifetime) is plain.
        var charLiterals = false
        /// Markup: the name after `<` or `</` is colored like a keyword.
        var tags = false
        /// Lowercased when `ignoreCase`.
        var keywords: Set<String> = []
        var ignoreCase = false
        /// Calls color as functions and capitalized names as types.
        var names = false
    }

    private enum Language {
        case code(Syntax), diff
        /// Known, but left uncolored.
        case plain

        init?(_ fence: String) {
            // Fence info like `rust,ignore` or `ts:src/a.ts` names the language first.
            let name = fence.split(omittingEmptySubsequences: false, whereSeparator: { $0 == "," || $0 == ":" })
                .first.map { $0.trimmingCharacters(in: .whitespaces).lowercased() } ?? ""
            switch name {
            case "rust", "rs": self = .code(rust)
            case "js", "javascript", "mjs", "cjs", "jsx", "ts", "typescript", "mts", "cts", "tsx": self = .code(js)
            case "go", "golang": self = .code(go)
            case "c", "h", "cpp", "c++", "cc", "cxx", "hpp", "hh", "cuda", "objc", "objective-c": self = .code(c)
            case "swift": self = .code(swift)
            case "java", "kotlin", "kt", "kts", "scala", "cs", "csharp", "c#", "dart", "groovy", "gradle": self = .code(jvm)
            case "python", "py", "python3": self = .code(python)
            case "sh", "bash", "shell", "ksh", "zsh", "fish": self = .code(shell)
            case "ruby", "rb": self = .code(ruby)
            case "sql", "mysql", "postgres", "postgresql", "psql", "sqlite", "plsql": self = .code(sql)
            case "json", "jsonc", "json5": self = .code(json)
            case "yaml", "yml": self = .code(yaml)
            case "toml", "ini", "cfg": self = .code(toml)
            case "html", "htm", "xhtml", "xml", "plist", "svg", "vue", "svelte": self = .code(markup)
            case "lua": self = .code(lua)
            case "php": self = .code(php)
            case "dockerfile", "docker", "containerfile": self = .code(dockerfile)
            case "makefile", "make", "mk": self = .code(make)
            case "css", "scss", "sass", "less": self = .code(css)
            case "diff", "patch": self = .diff
            case "markdown", "md", "text", "txt", "plaintext", "console", "output", "log": self = .plain
            default: return nil
            }
        }
    }

    private static func words(_ list: String) -> Set<String> { Set(list.split(separator: " ").map(String.init)) }
    private static let doubleQuotes = [(open: "\"", close: "\"", multiline: false)]
    private static let quotes = doubleQuotes + [(open: "'", close: "'", multiline: false)]
    private static let tripleQuotes = [(open: "\"\"\"", close: "\"\"\"", multiline: true), (open: "'''", close: "'''", multiline: true)] + quotes

    private static let rust = Syntax(lineComments: ["//"], blockComment: ("/*", "*/"), strings: [("\"", "\"", true)], charLiterals: true,
                                     keywords: words("as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while"),
                                     names: true)
    private static let js = Syntax(lineComments: ["//"], blockComment: ("/*", "*/"), strings: [(open: "`", close: "`", multiline: true)] + quotes,
                                   keywords: words("abstract as async await break case catch class const continue debugger declare default delete do else enum export extends false finally for from function if implements import in instanceof interface keyof let new null of private protected public readonly return satisfies static super switch this throw true try type typeof undefined var void while yield"),
                                   names: true)
    private static let go = Syntax(lineComments: ["//"], blockComment: ("/*", "*/"), strings: [(open: "`", close: "`", multiline: true)] + doubleQuotes, charLiterals: true,
                                   keywords: words("break case chan const continue default defer else fallthrough false for func go goto if import interface iota map nil package range return select struct switch true type var"),
                                   names: true)
    private static let c = Syntax(lineComments: ["//"], blockComment: ("/*", "*/"), strings: doubleQuotes, charLiterals: true,
                                  keywords: words("auto bool break case char class const constexpr continue default define delete do double else endif enum extern false float for goto if ifdef ifndef include inline int long namespace new nullptr NULL private protected public register return short signed sizeof static struct switch template this true typedef typename union unsigned using virtual void volatile while"),
                                  names: true)
    /// Java, Kotlin, C#, Scala, Dart: one shared list is close enough for all of them.
    private static let jvm = Syntax(lineComments: ["//"], blockComment: ("/*", "*/"), strings: [(open: "\"\"\"", close: "\"\"\"", multiline: true)] + doubleQuotes, charLiterals: true,
                                    keywords: words("abstract as async await boolean break byte case catch char class companion const continue data default defer do double else enum extends extension false final finally float for fun func guard if implements import in init int interface internal is lateinit let long namespace new nil null object open override package private protected public readonly return sealed self short static struct super switch this throw throws true try typealias val var void when where while"),
                                    names: true)
    /// Desktop folds Swift into the JVM list; iOS keeps Swift's own words such as `protocol`, `actor` and `some`.
    private static let swift = Syntax(lineComments: jvm.lineComments, blockComment: jvm.blockComment, strings: jvm.strings, charLiterals: true,
                                      keywords: words("actor any as associatedtype async await break case catch class continue default defer deinit do else enum extension fallthrough false fileprivate final for func guard if import in init inout internal is isolated lazy let mutating nil nonisolated nonmutating open operator override private protocol public repeat required rethrows return self Self some static struct subscript super switch throw throws true try typealias var weak where while convenience"),
                                      names: true)
    private static let python = Syntax(lineComments: ["#"], strings: tripleQuotes,
                                       keywords: words("False None True and as assert async await break case class continue def del elif else except finally for from global if import in is lambda match nonlocal not or pass raise return self try while with yield"),
                                       names: true)
    private static let shell = Syntax(lineComments: ["#"], strings: quotes,
                                      keywords: words("alias break case cd continue declare do done echo elif else esac eval exec exit export fi for function if in local printf read readonly return set shift source sudo then trap unset until while"))
    private static let ruby = Syntax(lineComments: ["#"], strings: quotes,
                                     keywords: words("alias and begin break case class def defined do else elsif end ensure false for if in module next nil not or puts redo require rescue retry return self super then true undef unless until when while yield"),
                                     names: true)
    private static let sql = Syntax(lineComments: ["--"], blockComment: ("/*", "*/"), strings: quotes,
                                    keywords: words("add all alter and as asc begin between by case commit count create default delete desc distinct drop else end exists false foreign from group having if in index inner insert into is join key left like limit not null offset on or order outer primary references replace returning right rollback select set table then true union unique update values view when where with"),
                                    ignoreCase: true)
    private static let lua = Syntax(lineComments: ["--"], blockComment: ("--[[", "]]"), strings: [(open: "[[", close: "]]", multiline: true)] + quotes,
                                    keywords: words("and break do else elseif end false for function goto if in local nil not or repeat require return self then true until while"),
                                    names: true)
    private static let php = Syntax(lineComments: ["//", "#"], blockComment: ("/*", "*/"), strings: quotes,
                                    keywords: words("abstract and array as break case catch class const continue declare default do echo else elseif empty extends false final finally fn for foreach function global if implements include interface isset namespace new null or print private protected public readonly require require_once return static switch this throw trait true try unset use var while yield"),
                                    names: true)
    private static let dockerfile = Syntax(lineComments: ["#"], strings: quotes,
                                           keywords: words("add arg as cmd copy entrypoint env expose from healthcheck label maintainer onbuild run shell stopsignal user volume workdir"),
                                           ignoreCase: true)
    private static let make = Syntax(lineComments: ["#"], strings: quotes,
                                     keywords: words("define else endef endif export ifdef ifeq ifndef ifneq include override PHONY unexport vpath"))
    private static let json = Syntax(lineComments: ["//"], blockComment: ("/*", "*/"), strings: doubleQuotes, keywords: words("false null true"))
    private static let yaml = Syntax(lineComments: ["#"], strings: quotes, keywords: words("false no null true yes"))
    private static let toml = Syntax(lineComments: ["#", ";"], strings: tripleQuotes, keywords: words("false true"))
    /// Only double quotes: an apostrophe in markup text would otherwise color the rest of the line.
    private static let markup = Syntax(blockComment: ("<!--", "-->"), strings: doubleQuotes, tags: true)
    private static let css = Syntax(lineComments: ["//"], blockComment: ("/*", "*/"), strings: quotes)

    private static func scan(_ syntax: Syntax, _ bytes: [UInt8]) -> [(Range<Int>, Kind)] {
        func at(_ index: Int, _ text: String) -> Bool { bytes[index...].starts(with: text.utf8) }
        var tokens: [(Range<Int>, Kind)] = []
        var i = 0
        while i < bytes.count {
            let start = i
            let kind: Kind
            // Block comments first: Lua's `--[[` also starts a line comment.
            if let comment = syntax.blockComment, at(i, comment.open) {
                i = find(bytes, comment.close, from: i + comment.open.utf8.count).map { $0 + comment.close.utf8.count } ?? bytes.count
                kind = .comment
            } else if syntax.lineComments.contains(where: { at(i, $0) && (!$0.hasPrefix("#") || i == 0 || isSpace(bytes[i - 1])) }) {
                i = find(bytes, "\n", from: i) ?? bytes.count
                kind = .comment
            } else if let string = syntax.strings.first(where: { at(i, $0.open) }) {
                i = stringEnd(bytes, from: i + string.open.utf8.count, close: string.close, multiline: string.multiline)
                kind = .string
            } else if syntax.charLiterals, bytes[i] == UInt8(ascii: "'") {
                guard let end = charLiteralEnd(bytes, quote: i) else { i += 1; continue }
                i = end
                kind = .string
            } else if isDigit(bytes[i]) {
                while i < bytes.count, isAlphanumeric(bytes[i]) || bytes[i] == UInt8(ascii: "_")
                        || (bytes[i] == UInt8(ascii: ".") && i + 1 < bytes.count && isDigit(bytes[i + 1])) {
                    i += 1
                }
                kind = .number
            } else if isWord(bytes[i]) {
                while i < bytes.count, isWord(bytes[i]) { i += 1 }
                let word = String(decoding: bytes[start..<i], as: UTF8.self)
                let tag = syntax.tags && start > 0 && (bytes[start - 1] == UInt8(ascii: "<")
                    || (start > 1 && bytes[start - 1] == UInt8(ascii: "/") && bytes[start - 2] == UInt8(ascii: "<")))
                if tag || syntax.keywords.contains(syntax.ignoreCase ? word.lowercased() : word) {
                    kind = .keyword
                } else if !syntax.names {
                    continue
                } else if at(i, "(") || at(i, "!(") {
                    if bytes[i] == UInt8(ascii: "!") { i += 1 }
                    kind = .function
                } else if isUppercase(bytes[start]), bytes[start..<i].contains(where: isLowercase) {
                    kind = .type
                } else {
                    continue
                }
            } else {
                i += 1
                continue
            }
            tokens.append((start..<i, kind))
        }
        return tokens
    }

    private static func diff(_ bytes: [UInt8]) -> [(Range<Int>, Kind)] {
        var tokens: [(Range<Int>, Kind)] = []
        var start = 0
        while start < bytes.count {
            let next = bytes[start...].firstIndex(of: UInt8(ascii: "\n")).map { $0 + 1 } ?? bytes.count
            var end = next
            while end > start, bytes[end - 1] == UInt8(ascii: "\n") || bytes[end - 1] == UInt8(ascii: "\r") { end -= 1 }
            let line = bytes[start..<end]
            let kind: Kind? = line.starts(with: "@@".utf8) ? .keyword
                : line.first == UInt8(ascii: "+") ? .added
                : line.first == UInt8(ascii: "-") ? .removed : nil
            if let kind { tokens.append((start..<end, kind)) }
            start = next
        }
        return tokens
    }

    private static func find(_ bytes: [UInt8], _ needle: String, from: Int) -> Int? {
        let needle = Array(needle.utf8)
        guard bytes.count >= needle.count, from <= bytes.count - needle.count else { return nil }
        return (from...(bytes.count - needle.count)).first { bytes[$0..<$0 + needle.count].elementsEqual(needle) }
    }

    /// Past the closer; a single-line string stops before the line break.
    private static func stringEnd(_ bytes: [UInt8], from: Int, close: String, multiline: Bool) -> Int {
        var i = from
        while i < bytes.count {
            if bytes[i] == UInt8(ascii: "\\") {
                i += 2
            } else if bytes[i...].starts(with: close.utf8) {
                return i + close.utf8.count
            } else if bytes[i] == UInt8(ascii: "\n") && !multiline {
                return i
            } else {
                i += 1
            }
        }
        return bytes.count
    }

    /// `'x'`, `'中'` or an escape like `'\n'` and `'\u{1F600}'`; `nil` for a lifetime.
    private static func charLiteralEnd(_ bytes: [UInt8], quote: Int) -> Int? {
        var index = quote + 1
        // The next scalar's offset and lead byte; only ASCII lead bytes are ever compared.
        func next() -> (offset: Int, lead: UInt8)? {
            guard index < bytes.count else { return nil }
            let offset = index
            let lead = bytes[offset]
            index += lead >= 0xF0 ? 4 : lead >= 0xE0 ? 3 : lead >= 0xC0 ? 2 : 1
            return (offset, lead)
        }
        let apostrophe = UInt8(ascii: "'"), newline = UInt8(ascii: "\n")
        guard let first = next() else { return nil }
        let close: Int
        switch first.lead {
        case UInt8(ascii: "\\"):
            guard next() != nil else { return nil }
            var found: (offset: Int, lead: UInt8)?
            for _ in 0..<10 {
                guard let scalar = next() else { break }
                if scalar.lead == apostrophe || scalar.lead == newline { found = scalar; break }
            }
            guard let found, found.lead == apostrophe else { return nil }
            close = found.offset
        case apostrophe, newline:
            return nil
        default:
            guard let scalar = next(), scalar.lead == apostrophe else { return nil }
            close = scalar.offset
        }
        return close + 1
    }

    /// Identifier bytes; non-ASCII counts, so `变量1` stays one word.
    private static func isWord(_ byte: UInt8) -> Bool { isAlphanumeric(byte) || byte == UInt8(ascii: "_") || byte >= 0x80 }
    private static func isAlphanumeric(_ byte: UInt8) -> Bool { isDigit(byte) || isUppercase(byte) || isLowercase(byte) }
    private static func isDigit(_ byte: UInt8) -> Bool { (0x30...0x39).contains(byte) }
    private static func isUppercase(_ byte: UInt8) -> Bool { (0x41...0x5A).contains(byte) }
    private static func isLowercase(_ byte: UInt8) -> Bool { (0x61...0x7A).contains(byte) }
    private static func isSpace(_ byte: UInt8) -> Bool { [0x20, 0x09, 0x0A, 0x0C, 0x0D].contains(byte) }
}
