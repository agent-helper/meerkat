import Foundation

/// Visible execution state is deliberately separate from permission to send or stop.
public enum ConversationActivity: Equatable, Sendable {
    case idle, checking, running, waiting, stopping, offline, unknown
    /// No turn runs, while a command the Agent started in the background (a Bash run in the
    /// background, a Monitor) still does.
    case background

    public init(inputState: ConversationInputState, running: Bool, connected: Bool,
                operation: String? = nil, hasUnconfirmedMutation: Bool = false, background: Bool = false) {
        if !connected { self = .offline }
        else if operation == "interrupt" { self = .stopping }
        else if (hasUnconfirmedMutation && operation == nil) || inputState == .unavailable { self = .unknown }
        else if inputState == .checking { self = .checking }
        else if inputState == .needsInput { self = .waiting }
        else if running || inputState == .readOnlyRunning { self = .running }
        else if background { self = .background }
        else { self = .idle }
    }
}
