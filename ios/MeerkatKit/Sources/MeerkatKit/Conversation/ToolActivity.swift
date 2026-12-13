import Foundation

/// The file edits and commands between two messages, as desktop's catalog `detail` sends them.
public struct ToolActivity: Equatable, Sendable {
    public var steps: [Step]

    public enum Step: Equatable, Sendable {
        case file(FileChange), command(Command), subagent(SubagentRun)
        /// A step of a kind this build does not show, by the Host's one-line summary of it.
        case other(String)
    }

    public struct FileChange: Equatable, Sendable {
        public enum Change: String, Sendable { case create, edit, delete }
        public var path: String
        /// The old path of a rename.
        public var from: String?
        public var change: Change
        public var added: Int
        public var removed: Int
        public var hunks: [Hunk]
        public var truncated: Bool

        public var lineCount: Int { hunks.reduce(0) { $0 + $1.rows.count } }
        public var language: String { (path as NSString).pathExtension.lowercased() }

        /// File name plus its directory: relative inside the workspace, the full parent directory otherwise.
        public func location(workspace: String) -> (name: String, directory: String) {
            let name = (path as NSString).lastPathComponent
            let parent = (path as NSString).deletingLastPathComponent
            var root = workspace
            while root.count > 1, root.hasSuffix("/") { root.removeLast() }
            guard root.hasPrefix("/") else { return (name, parent) }
            if parent == root { return (name, "") }
            let prefix = root == "/" ? "/" : root + "/"
            return parent.hasPrefix(prefix) ? (name, String(parent.dropFirst(prefix.count))) : (name, parent)
        }
    }

    public struct Hunk: Equatable, Sendable {
        public var oldStart: Int
        public var newStart: Int
        public var rows: [DiffRow]
    }

    public struct DiffRow: Equatable, Sendable {
        public enum Kind: Sendable { case context, added, removed }
        public var kind: Kind
        public var number: Int
        public var text: String
    }

    public struct Command: Equatable, Sendable {
        public var command: String
        public var description: String?
        public var failed: Bool
    }

    public init(steps: [Step]) { self.steps = steps }

    /// Nil when none of its steps can be shown.
    init?(_ activity: Meerkat_V1_Activity) {
        let steps = activity.steps.compactMap(Self.step)
        guard !steps.isEmpty else { return nil }
        self.steps = steps
    }

    private var files: [FileChange] { steps.compactMap { if case let .file(f) = $0 { f } else { nil } } }
    public var added: Int { files.reduce(0) { $0 + $1.added } }
    public var removed: Int { files.reduce(0) { $0 + $1.removed } }

    /// Distinct files count once, under the change that touched them first.
    public var summary: String {
        var first: [String: FileChange.Change] = [:]
        for file in files where first[file.path] == nil { first[file.path] = file.change }
        let commands = steps.filter { if case .command = $0 { true } else { false } }.count
        let others = steps.compactMap { if case let .other(summary) = $0 { summary } else { nil } }
        return [(FileChange.Change.create, "已创建"), (.edit, "已编辑"), (.delete, "已删除")]
            .compactMap { change, label in
                let n = first.values.filter { $0 == change }.count
                return n > 0 ? "\(label) \(n) 个文件" : nil
            }
            .appending(commands > 0 ? "运行了 \(commands) 条命令" : nil)
            .appending(subagents.isEmpty ? nil : "运行了 \(subagents.count) 个智能体")
            .appending(others.first.map { others.count > 1 ? "\($0) 等 \(others.count) 项" : $0 })
            .joined(separator: "，")
    }

    /// A step this build knows as such, else its summary; nil without either.
    private static func step(_ step: Meerkat_V1_Step) -> Step? {
        let other = step.summary.isEmpty ? nil : Step.other(step.summary)
        switch step.kind {
        case let .file(file)?:
            guard let change = FileChange.Change(file.change) else { return other }
            return .file(FileChange(
                path: file.path, from: file.hasFrom ? file.from : nil, change: change,
                added: Int(clamping: file.added), removed: Int(clamping: file.removed),
                hunks: file.hunks.map(hunk), truncated: file.truncated))
        case let .subagent(agent)?:
            return SubagentRun(agent).map(Step.subagent) ?? other
        case let .command(command)?:
            return .command(Command(command: command.command,
                                    description: command.hasDescription_p ? command.description_p : nil,
                                    failed: command.failed))
        case .tool?, nil:
            return other
        }
    }

    private static func hunk(_ hunk: Meerkat_V1_Hunk) -> Hunk {
        let oldStart = Int(clamping: hunk.oldStart), newStart = Int(clamping: hunk.newStart)
        var old = oldStart, new = newStart
        let rows = hunk.lines.compactMap { line -> DiffRow? in
            let text = String(line.dropFirst())
            switch line.first {
            case "\\": return nil  // "\ No newline at end of file" is not a line
            case "+": defer { new += 1 }; return DiffRow(kind: .added, number: new, text: text)
            case "-": defer { old += 1 }; return DiffRow(kind: .removed, number: old, text: text)
            default: defer { old += 1; new += 1 }; return DiffRow(kind: .context, number: new, text: text)
            }
        }
        return Hunk(oldStart: oldStart, newStart: newStart, rows: rows)
    }
}

private extension ToolActivity.FileChange.Change {
    init?(_ change: Meerkat_V1_FileChange.Change) {
        switch change {
        case .create: self = .create
        case .edit: self = .edit
        case .delete: self = .delete
        case .unspecified, .UNRECOGNIZED: return nil
        }
    }
}

private extension Array {
    func appending(_ element: Element?) -> [Element] { element.map { self + [$0] } ?? self }
}


/// Last reported state of one Agent/Task invocation. Missing usage stays unknown.
public struct SubagentRun: Identifiable, Equatable, Sendable {
    public enum Status: String, Sendable { case unknown, running, completed, failed, stopped }
    public let id: String
    public let agentID: String?
    public let title: String
    public let agentType: String?
    public let background: Bool?
    public let status: Status
    /// When it started, on the Host's clock: where a running task's clock counts from.
    public let startDate: Date?
    /// A running task's is only its last progress report.
    public let durationMilliseconds: UInt64?
    public let totalTokens: UInt64?
    public let toolCount: UInt64?
    public let summary: String?

    init?(_ agent: Meerkat_V1_Subagent) {
        guard !agent.toolUseID.isEmpty else { return nil }
        id = agent.toolUseID; agentID = agent.hasAgentID ? agent.agentID : nil
        let name = agent.hasTitle ? agent.title.trimmingCharacters(in: .whitespacesAndNewlines) : ""
        title = name.isEmpty ? "智能体任务" : name
        agentType = agent.hasAgentType ? agent.agentType : nil
        background = agent.hasBackground ? agent.background : nil
        status = switch agent.status {
        case .running: .running
        case .completed: .completed
        case .failed: .failed
        case .stopped: .stopped
        case .unknown, .unspecified, .UNRECOGNIZED: .unknown
        }
        startDate = agent.hasStartedAtMs ? Date(timeIntervalSince1970: Double(agent.startedAtMs) / 1000) : nil
        durationMilliseconds = agent.hasDurationMs ? agent.durationMs : nil
        totalTokens = agent.hasTotalTokens ? agent.totalTokens : nil
        toolCount = agent.hasToolCount ? agent.toolCount : nil
        summary = agent.hasSummary ? agent.summary : nil
    }
    public var statusText: String {
        switch status {
        case .unknown: "状态未知"
        case .running: "运行中"
        case .completed: "已完成"
        case .failed: "失败"
        case .stopped: "已停止"
        }
    }
    /// What the run took; none while it runs, when its clock counts from `startDate` instead.
    public var durationText: String? {
        guard status != .running else { return nil }
        return durationMilliseconds.map { ActivityClock.text(Double($0) / 1000) }
    }
}

/// Every response replaces this snapshot, even when its message delta is empty.
public struct SubagentSnapshot: Equatable, Sendable {
    public let items: [SubagentRun]
    public let total: UInt64
    public let truncated: Bool
    public init() { items = []; total = 0; truncated = false }
    init(_ snapshot: Meerkat_V1_Subagents) {
        var seen = Set<String>()
        items = snapshot.items.compactMap(SubagentRun.init).filter { seen.insert($0.id).inserted }
        total = max(snapshot.total, UInt64(items.count))
        truncated = snapshot.truncated || total > UInt64(items.count)
    }
    public var running: [SubagentRun] { items.filter { $0.status == .running } }
    public var finished: [SubagentRun] { items.filter { $0.status != .running && $0.status != .unknown } }
    public var unknown: [SubagentRun] { items.filter { $0.status == .unknown } }
    /// When the longest-running task started, on the Host's clock.
    public var runningSince: Date? { running.compactMap(\.startDate).min() }
}

extension ToolActivity {
    public var subagents: [SubagentRun] {
        steps.compactMap { if case let .subagent(agent) = $0 { agent } else { nil } }
    }
    /// Keep the file/command snapshot stable while task states continue to refresh.
    public func replacingSubagents(from snapshot: SubagentSnapshot?) -> ToolActivity {
        guard let snapshot else { return self }
        var copy = self
        copy.steps = steps.map { step in
            guard case let .subagent(agent) = step,
                  let latest = snapshot.items.first(where: { $0.id == agent.id }) else { return step }
            return .subagent(latest)
        }
        return copy
    }
}
