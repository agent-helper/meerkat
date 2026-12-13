import Foundation

/// The task list the Agent keeps (Claude's task tools, `update_plan` in Claude Desktop and Codex),
/// shown under the last message; not the plan Claude asks to carry out, which is an approval.
/// The Host decides when it shows. Every response replaces it, even when its message delta is empty.
public struct AgentPlan: Equatable, Sendable {
    public struct Step: Equatable, Sendable {
        public enum Status: String, Sendable {
            case pending
            case inProgress = "in_progress"
            case completed
        }
        public let text: String
        public let status: Status
        init?(_ pb: Meerkat_V1_PlanStep) {
            guard !pb.text.isEmpty else { return nil }
            text = pb.text
            switch pb.status {
            case .inProgress: status = .inProgress
            case .completed: status = .completed
            // A status this build does not know is still to do.
            default: status = .pending
            }
        }
        public var statusText: String {
            switch status {
            case .pending: "待办"
            case .inProgress: "进行中"
            case .completed: "已完成"
            }
        }
    }
    public let steps: [Step]
    /// Nil when there is none to show: a reply without `plan`, or no steps.
    init?(_ pb: Meerkat_V1_Plan) {
        let steps = pb.steps.compactMap(Step.init)
        guard !steps.isEmpty else { return nil }
        self.steps = steps
    }
}
