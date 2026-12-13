import Foundation

/// Harness markers that Claude Code and Codex store as user turns, read as desktop's `agent_history::notice`.
/// They show as small centered chips instead of user messages.
public enum ConversationMarker: Equatable, Sendable {
    case command(name: String, args: String)
    case interrupted
    case task(String)
    /// Echoed stdout/stderr of a local slash command or `!` shell command; empty when silent.
    case output(String)

    /// A user turn's notice, read by the Host; nil for a reply's `warning` or a kind this build
    /// does not know, which show as the message's text.
    init?(_ notice: Meerkat_V1_Notice) {
        switch notice.kind {
        case let .command(command)?: self = .command(name: command.name, args: command.args)
        case .interrupted?: self = .interrupted
        case let .task(task)?: self = .task(task.summary)
        case let .output(output)?: self = .output(output.output)
        // Desktop reads; phones are sent these as a task. Shown as one if one comes.
        case let .sessions(sessions)?:
            self = .task(sessions.reports.map(\.title).joined(separator: "、"))
        case .warning?, nil: return nil
        }
    }

    /// What the chip reads, as on desktop.
    public var label: String {
        switch self {
        case let .command(name, args): args.isEmpty ? name : "\(name) \(args)"
        case .interrupted: "已中断"
        case let .task(summary): summary.isEmpty ? "后台任务" : "后台任务 · \(summary)"
        case let .output(output): output
        }
    }

    /// Commands and their output read as typed; notices read as prose.
    public var monospaced: Bool {
        switch self {
        case .command, .output: true
        case .interrupted, .task: false
        }
    }
}
