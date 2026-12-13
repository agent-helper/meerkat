import Foundation
import Observation

/// One plan window of an Agent's account: how much of it is used and when it starts over.
public struct UsageWindow: Equatable, Sendable {
    public enum Length: Equatable, Sendable {
        case fiveHours, week
        /// Another length, in minutes.
        case minutes(Int)
        case unknown
    }
    public let length: Length
    /// What the window is limited to when not the whole plan ("Opus"); nil for the plan's own.
    public let scope: String?
    /// 0–100, more when run past the limit.
    public let usedPercent: Double
    public let resetsAt: Date?

    init(_ window: Meerkat_V1_UsageWindow) {
        switch window.kind {
        case .fiveHour: length = .fiveHours
        case .weekly: length = .week
        default: length = window.durationMinutes > 0 ? .minutes(Int(window.durationMinutes)) : .unknown
        }
        scope = window.scope.isEmpty ? nil : window.scope
        usedPercent = window.usedPercent.isFinite ? max(0, window.usedPercent) : 0
        resetsAt = window.hasResetsAt ? Date(timeIntervalSince1970: TimeInterval(window.resetsAt)) : nil
    }

    /// "5 小时", "每周", "每周 · Opus".
    public var title: String {
        let span = switch length {
        case .fiveHours: "5 小时"
        case .week: "每周"
        case let .minutes(minutes) where minutes % (24 * 60) == 0: "\(minutes / (24 * 60)) 天"
        case let .minutes(minutes) where minutes % 60 == 0: "\(minutes / 60) 小时"
        case let .minutes(minutes): "\(minutes) 分钟"
        case .unknown: "额度"
        }
        return scope.map { "\(span) · \($0)" } ?? span
    }

    /// "11%", or "40.5%" when not whole.
    public var percentText: String {
        usedPercent.rounded() == usedPercent ? "\(Int(usedPercent))%" : String(format: "%.1f%%", usedPercent)
    }

    /// When it starts over, seen at `now`: "14:05 重置", "明天 00:30 重置", "周四 21:00 重置",
    /// else the date; nil when the Agent did not say.
    public func resetText(now: Date, calendar: Calendar = .current) -> String? {
        guard let resetsAt else { return nil }
        let at = calendar.dateComponents([.month, .day, .hour, .minute, .weekday], from: resetsAt)
        let clock = String(format: "%02d:%02d", at.hour ?? 0, at.minute ?? 0)
        let days = calendar.dateComponents([.day], from: calendar.startOfDay(for: now),
                                           to: calendar.startOfDay(for: resetsAt)).day ?? 0
        let when = switch days {
        case ...0: clock
        case 1: "明天 \(clock)"
        case 2...6: "\(["周日", "周一", "周二", "周三", "周四", "周五", "周六"][((at.weekday ?? 1) - 1) % 7]) \(clock)"
        default: "\(at.month ?? 1)月\(at.day ?? 1)日 \(clock)"
        }
        return "\(when) 重置"
    }
}

/// The plan usage of the account one Agent is logged in with on the connected computer, as
/// its Host last read it. The Agent reads it with its own login; the phone never sees it.
public struct AgentAccountUsage: Equatable, Identifiable, Sendable {
    public enum State: Equatable, Sendable { case unknown, reading, ready, failed }
    public let provider: String
    public var id: String { provider }
    public var agentLabel: String { CatalogSession.agentLabel(provider) }
    public let state: State
    /// "Pro", "Plus"; nil when the Agent did not say.
    public let plan: String?
    /// False: this login has no plan limits (an API key, for one).
    public let hasPlanLimits: Bool
    /// Empty until read; the last read stays while it is read again or after a failure.
    public let windows: [UsageWindow]
    public let readAt: Date?
    /// Why the last read failed, as the Agent said.
    public let error: String?

    public var isAgentMissing: Bool {
        let name = provider == "claude" ? "Claude" : agentLabel
        // The Host's resolver appends probe diagnostics when it found a broken executable.
        return state == .failed && error?.trimmingCharacters(in: .whitespacesAndNewlines)
            == "\(name) runtime unavailable. Install its CLI or set a custom executable path."
    }

    init?(_ agent: Meerkat_V1_AgentAccountUsage) {
        guard let provider = CatalogSession.provider(agent.provider) else { return nil }
        self.provider = provider
        state = switch agent.state {
        case .loading: .reading
        case .ready: .ready
        case .failed: .failed
        default: .unknown
        }
        let usage = agent.hasUsage ? agent.usage : nil
        plan = usage.flatMap { $0.plan.isEmpty ? nil : $0.plan.prefix(1).uppercased() + $0.plan.dropFirst() }
        hasPlanLimits = usage?.planLimits ?? true
        windows = usage?.windows.prefix(16).map(UsageWindow.init) ?? []
        readAt = usage.map { Date(timeIntervalSince1970: TimeInterval($0.readAtMs) / 1000) }
        error = agent.hasError ? (agent.error.message.isEmpty ? agent.error.code : agent.error.message) : nil
    }

    /// "更新于 刚刚", "更新于 3 分钟前"; nil before anything was read.
    public func updatedText(now: Date) -> String? {
        guard let readAt else { return nil }
        let seconds = max(0, Int(now.timeIntervalSince(readAt)))
        let ago = switch seconds {
        case ..<60: "刚刚"
        case ..<3_600: "\(seconds / 60) 分钟前"
        case ..<86_400: "\(seconds / 3_600) 小时前"
        default: "\(seconds / 86_400) 天前"
        }
        return "更新于 \(ago)"
    }
}

/// Each Agent's plan usage on the connected computer, asked for while it shows: the computer
/// keeps one shared read per Agent and reads it again only when it is over five minutes old
/// or a refresh asks, so asking does not by itself make the Agents read it.
@MainActor @Observable
public final class AccountUsage {
    public private(set) var agents: [AgentAccountUsage] = []
    /// Why the computer could not be asked; nil while it answers.
    public private(set) var error: String?
    @ObservationIgnored private let send: BridgeSendHandler
    @ObservationIgnored private let sleep: @Sendable (Duration) async throws -> Void

    init(send: @escaping BridgeSendHandler,
         sleep: @escaping @Sendable (Duration) async throws -> Void = { try await Task.sleep(for: $0) }) {
        self.send = send
        self.sleep = sleep
    }

    /// Asks for each Agent's usage, then again while one is being read, until none is or
    /// the task is cancelled. `refresh` has the computer read it now, however recent.
    public func follow(refresh: Bool = false) async {
        var refresh = refresh
        while !Task.isCancelled, let wait = await ask(refresh: refresh) {
            refresh = false
            do { try await sleep(wait) } catch { return }
        }
    }

    /// Forgets what another computer said.
    public func clear() {
        agents = []
        error = nil
    }

    /// One request: how long to wait before asking again for a read that runs, else nil.
    private func ask(refresh: Bool) async -> Duration? {
        var request = Meerkat_V1_AccountUsageRequest()
        request.refresh = refresh
        do {
            guard case let .accountUsage(result) = try await sendControl(send, .accountUsage(request)) else {
                throw BridgeFailure.host("invalid_response")
            }
            agents = result.agents.compactMap(AgentAccountUsage.init)
            error = nil
            return result.pollAfterMs > 0 ? .milliseconds(Int(min(result.pollAfterMs, 10_000))) : nil
        } catch {
            self.error = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
            return nil
        }
    }
}
