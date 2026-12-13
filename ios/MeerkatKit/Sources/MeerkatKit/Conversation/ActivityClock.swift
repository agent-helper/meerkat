import Foundation

/// How long a turn or a wait has run, counted from the Host's start time on the Host's clock.
public enum ActivityClock {
    /// `hostOffset` is how far the Host's clock is ahead of this one; never below zero.
    public static func elapsed(since: Date, now: Date, hostOffset: TimeInterval) -> TimeInterval {
        max(0, now.addingTimeInterval(hostOffset).timeIntervalSince(since))
    }
    /// "12s", "1m 05s", "1h 02m".
    public static func text(_ elapsed: TimeInterval) -> String {
        let seconds = Int(max(0, elapsed))
        if seconds < 60 { return "\(seconds)s" }
        if seconds < 3600 { return "\(seconds / 60)m " + String(format: "%02ds", seconds % 60) }
        return "\(seconds / 3600)h " + String(format: "%02dm", seconds % 3600 / 60)
    }
}

extension ConversationActivity {
    /// The status line's words. A running turn's change as it runs longer, so a long one
    /// reads as still going rather than stuck.
    public func title(elapsed: TimeInterval?, waitingForApproval: Bool) -> String? {
        switch self {
        case .running:
            switch elapsed ?? 0 {
            case ..<30: "正在思考"
            case ..<120: "仍在思考"
            default: "耗时较长 · 任务在主机上继续运行"
            }
        case .waiting: waitingForApproval ? "等待审批" : "等待处理"
        case .stopping: "正在停止"
        case .background: "后台命令运行中"
        default: nil
        }
    }
}
