import Foundation

/// What an approval asks, as its card and full text show it: a question naming the kind of
/// action, over the command, path or input it asks about, with where and why when given.
public struct ApprovalPrompt: Equatable, Sendable {
    public let title: String
    /// The command, path or input asked about; nil when none is known.
    public let subject: String?
    /// Whether `subject` is a command, path or input, shown in a monospaced font.
    public let code: Bool
    /// What `subject` is, as a label over it says: 命令, 文件, 参数 and so on.
    public let subjectLabel: String?
    /// The shell a command is handed to (`zsh -lc`), when `subject` is the script it is given.
    public let shell: String?
    /// The directory a command runs in.
    public let cwd: String?
    /// Why the agent asks, or what the command is for.
    public let note: String?

    public init(_ pending: SessionPendingRequest) {
        self.init(detail: pending.detail, content: pending.content)
    }

    /// From `detail` (`tool` and `input`), else from `content` as the Host writes it: the tool,
    /// a line break, then its input as JSON, of which a clipped content tells only the tool.
    public init(detail: JSONValue, content: String) {
        var tool = detail["tool"].string
        var input = detail["input"]
        if tool == nil, let newline = content.firstIndex(of: "\n") {
            tool = String(content[..<newline])
            let json = Data(content[content.index(after: newline)...].utf8)
            input = (try? JSONDecoder().decode(JSONValue.self, from: json)) ?? .null
        }
        let text = { (field: String) in input[field].string.flatMap { $0.isEmpty ? nil : $0 } }
        cwd = text("cwd")
        note = text("reason") ?? text("description")
        guard let raw = tool, !raw.isEmpty else {
            title = "需要你的批准"; subject = content.isEmpty ? nil : content; code = false; shell = nil
            subjectLabel = nil
            return
        }
        // Codex names the JSON-RPC method of its request; read it as the tool it stands for.
        let name = switch raw {
        case "item/commandExecution/requestApproval": "Bash"
        case "item/fileChange/requestApproval": "Edit"
        default: raw
        }
        // As desktop asks.
        title = switch name {
        case "Bash": "允许执行此命令？"
        case "Edit", "MultiEdit", "Write", "NotebookEdit": "允许修改文件？"
        case "Read": "允许读取文件？"
        case "Glob", "Grep": "允许搜索文件？"
        case "WebFetch", "WebSearch": "允许访问网络？"
        default: "允许使用 \(name)？"
        }
        let named = ["command", "file_path", "notebook_path", "grantRoot", "url", "query", "path", "pattern"]
            .lazy.compactMap { key in text(key).map { (key: key, value: $0) } }.first
        // Codex asks to apply a change by its item alone; the Host names the files it touches.
        let files = raw == "item/fileChange/requestApproval" ? Self.files(input["changes"]) : []
        if !files.isEmpty {
            subject = files.joined(separator: "\n"); shell = nil
        } else if let named, name == "Bash", let wrapped = Self.shellScript(named.value) {
            subject = wrapped.script; shell = wrapped.shell
        } else if let named {
            subject = named.value; shell = nil
        } else if case let .object(fields) = input, !fields.isEmpty, !Self.knownTools.contains(name) {
            // A tool without a field to name, such as an MCP tool's: its input as it is.
            subject = input.prettyText; shell = nil
        } else {
            subject = nil; shell = nil
        }
        subjectLabel = switch files.isEmpty ? named?.key : "file_path" {
        case "command": "命令"
        case "file_path", "notebook_path": "文件"
        case "grantRoot": "目录"
        case "url": "网址"
        case "query": "搜索内容"
        case "path": "路径"
        case "pattern": "匹配"
        default: subject == nil ? nil : "参数"
        }
        code = subject != nil
    }

    private static let knownTools: Set<String> = ["Bash", "Edit", "MultiEdit", "Write", "NotebookEdit",
                                                  "Read", "Glob", "Grep", "WebFetch", "WebSearch"]

    /// A Codex change's files, one a line with what it does to each: Codex's `changes`
    /// (`path`, and `kind` as `add`, `delete` or `update` with an optional `move_path`).
    private static func files(_ changes: JSONValue) -> [String] {
        changes.array.compactMap { change in
            guard let path = change["path"].string else { return nil }
            switch change["kind"]["type"].string {
            case "add": return "新增 \(path)"
            case "delete": return "删除 \(path)"
            default:
                guard let to = change["kind"]["move_path"].string else { return "修改 \(path)" }
                return "移动 \(path) → \(to)"
            }
        }
    }

    /// `command` as `{shell} -c {script}` or `-lc` (how Codex shows each command it runs): the
    /// shell and the script, unquoted. Nil for anything else, or for quoting that would leave
    /// the shell to expand something, so that what shows is exactly what runs.
    static func shellScript(_ command: String) -> (shell: String, script: String)? {
        let parts = command.split(separator: " ", maxSplits: 2, omittingEmptySubsequences: false)
        guard parts.count == 3, let name = parts[0].split(separator: "/").last,
              ["sh", "bash", "zsh"].contains(name), parts[1] == "-c" || parts[1] == "-lc",
              let script = unquotedWord(parts[2]), !script.isEmpty else { return nil }
        return ("\(name) \(parts[1])", script)
    }

    /// `word`, one POSIX shell word, without its quotes: runs of plain characters and of
    /// single- and double-quoted text, as `shlex` joins them. Nil when it is more than one word
    /// or leaves anything to expand.
    private static func unquotedWord(_ word: Substring) -> String? {
        var result = ""
        var rest = word[...]
        guard !rest.isEmpty else { return nil }
        while let c = rest.popFirst() {
            switch c {
            case "'":
                guard let end = rest.firstIndex(of: "'") else { return nil }
                result += rest[..<end]
                rest = rest[rest.index(after: end)...]
            case "\"":
                var closed = false
                while let d = rest.popFirst() {
                    if d == "\"" { closed = true; break }
                    if d == "$" || d == "`" { return nil }
                    guard d == "\\" else { result.append(d); continue }
                    guard let e = rest.popFirst() else { return nil }
                    // Only these lose the backslash inside double quotes; a newline goes with it.
                    if !"$`\"\\\n".contains(e) { result.append("\\") }
                    if e != "\n" { result.append(e) }
                }
                guard closed else { return nil }
            case _ where c.isASCII && (c.isLetter || c.isNumber || ",._+:@%/-=".contains(c)):
                result.append(c)
            default:
                return nil
            }
        }
        return result
    }
}
