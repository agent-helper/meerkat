import XCTest
@testable import MeerkatKit

/// What the model waited for; written from its `sleep`, which may run off the main actor.
private final class Waits: @unchecked Sendable {
    var values: [Duration] = []
}

@MainActor final class AccountUsageTests: XCTestCase {
    private func window(_ kind: Meerkat_V1_UsageWindowKind, scope: String = "", used: Double,
                        resetsAt: Int64? = nil, minutes: UInt32 = 0) -> Meerkat_V1_UsageWindow {
        var window = Meerkat_V1_UsageWindow()
        window.kind = kind
        window.scope = scope
        window.usedPercent = used
        if let resetsAt { window.resetsAt = resetsAt }
        window.durationMinutes = minutes
        return window
    }

    private func agent(_ provider: Meerkat_V1_Provider, _ state: Meerkat_V1_AccountUsageState,
                       windows: [Meerkat_V1_UsageWindow] = [], error: String? = nil) -> Meerkat_V1_AgentAccountUsage {
        var agent = Meerkat_V1_AgentAccountUsage()
        agent.provider = provider
        agent.state = state
        if !windows.isEmpty {
            agent.usage.plan = "plus"
            agent.usage.planLimits = true
            agent.usage.windows = windows
            agent.usage.readAtMs = 1_000_000
        }
        if let error { agent.error.code = "account_usage_unavailable"; agent.error.message = error }
        return agent
    }

    private func result(_ agents: [Meerkat_V1_AgentAccountUsage], poll: UInt32 = 0) -> Meerkat_V1_ControlReply.OneOf_Kind {
        var result = Meerkat_V1_AccountUsageResult()
        result.agents = agents
        result.pollAfterMs = poll
        return .accountUsage(result)
    }

    func testAsksAgainWhileAReadRunsThenStops() async {
        var asked: [Bool] = []
        let waits = Waits()
        let usage = AccountUsage(send: controlSend { kind in
            guard case let .accountUsage(request) = kind else { throw BridgeFailure.host("unsupported") }
            asked.append(request.refresh)
            return asked.count == 1
                ? self.result([self.agent(.codex, .loading), self.agent(.claude, .loading)], poll: 1_500)
                : self.result([self.agent(.codex, .ready, windows: [self.window(.fiveHour, used: 2)]),
                               self.agent(.claude, .failed, error: "Claude Code: not logged in")])
        }, sleep: { waits.values.append($0) })
        await usage.follow(refresh: true)
        XCTAssertEqual(asked, [true, false], "only the first asks for a refresh")
        XCTAssertEqual(waits.values, [.milliseconds(1_500)])
        XCTAssertEqual(usage.agents.map(\.state), [.ready, .failed])
        XCTAssertEqual(usage.agents[0].agentLabel, "Codex")
        XCTAssertEqual(usage.agents[0].plan, "Plus")
        XCTAssertEqual(usage.agents[0].windows.map(\.title), ["5 小时"])
        XCTAssertEqual(usage.agents[1].error, "Claude Code: not logged in")
        XCTAssertNil(usage.error)
    }

    func testMissingRuntimeIsAnInstallationStatus() throws {
        let missing = "Claude runtime unavailable. Install its CLI or set a custom executable path. "
        let absent = try XCTUnwrap(AgentAccountUsage(agent(.claude, .failed, error: missing)))
        XCTAssertTrue(absent.isAgentMissing)

        let broken = try XCTUnwrap(AgentAccountUsage(agent(.claude, .failed,
            error: missing + "/bin/claude: file is not executable")))
        XCTAssertFalse(broken.isAgentMissing)
    }

    func testAComputerThatCannotAnswerSaysWhy() async {
        let usage = AccountUsage(send: controlSend { _ in throw BridgeFailure.host("unsupported") }, sleep: { _ in })
        await usage.follow()
        XCTAssertTrue(usage.agents.isEmpty)
        XCTAssertNotNil(usage.error)
        usage.clear()
        XCTAssertNil(usage.error)
    }

    func testWindowsReadAsShown() throws {
        XCTAssertEqual(UsageWindow(window(.weekly, scope: "Opus", used: 60)).title, "每周 · Opus")
        XCTAssertEqual(UsageWindow(window(.unspecified, used: 1, minutes: 1_440)).title, "1 天")
        XCTAssertEqual(UsageWindow(window(.unspecified, used: 1)).title, "额度")
        XCTAssertEqual(UsageWindow(window(.weekly, used: 11)).percentText, "11%")
        XCTAssertEqual(UsageWindow(window(.weekly, used: 40.5)).percentText, "40.5%")
        let noPlan = try XCTUnwrap(AgentAccountUsage({
            var agent = agent(.claude, .ready)
            agent.usage.planLimits = false
            return agent
        }()))
        XCTAssertFalse(noPlan.hasPlanLimits)
        XCTAssertNil(noPlan.plan)
    }

    func testResetAndUpdateTimesReadRelativeToNow() throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = try XCTUnwrap(TimeZone(identifier: "Asia/Shanghai"))
        // 2026-10-16 10:00 in Shanghai, a Friday.
        let now = Date(timeIntervalSince1970: 1_792_116_000)
        let reset = { (hours: Double) in
            UsageWindow(self.window(.weekly, used: 1, resetsAt: Int64(now.timeIntervalSince1970 + hours * 3_600)))
                .resetText(now: now, calendar: calendar)
        }
        XCTAssertEqual(reset(4), "14:00 重置")
        XCTAssertEqual(reset(15), "明天 01:00 重置")
        XCTAssertEqual(reset(6 * 24 + 11), "周四 21:00 重置")
        XCTAssertEqual(reset(7 * 24), "10月23日 10:00 重置")
        XCTAssertNil(UsageWindow(window(.weekly, used: 1)).resetText(now: now, calendar: calendar))
        let read = try XCTUnwrap(AgentAccountUsage(agent(.codex, .ready, windows: [window(.weekly, used: 1)])))
        let readAt = try XCTUnwrap(read.readAt)
        XCTAssertEqual(read.updatedText(now: readAt.addingTimeInterval(20)), "更新于 刚刚")
        XCTAssertEqual(read.updatedText(now: readAt.addingTimeInterval(190)), "更新于 3 分钟前")
    }
}
