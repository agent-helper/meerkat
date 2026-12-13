import XCTest
@testable import MeerkatKit

@MainActor
final class SessionPermissionTests: XCTestCase {
    private func option(_ id: String, available: Bool = true, reason: String? = nil, risk: Bool = false) -> JSONValue {
        .object(["id": .string(id), "available": .bool(available),
                 "reason": reason.map(JSONValue.string) ?? .null, "risk": .bool(risk)])
    }
    private var codexPermission: JSONValue {
        .object(["current": .string("config"), "pending": .null, "applies": .string("next_turn"),
                 "options": .array([option("ask"), option("auto_review", available: false, reason: "policy_disallowed"),
                                    option("full_access", risk: true), option("config"), option("teleport")]),
                 "error": .null])
    }
    private func snapshot(permission: JSONValue = .null, capabilities: [String: JSONValue] = ["set_permission": .bool(true)],
                          pending: [JSONValue] = []) -> JSONValue {
        var value: [String: JSONValue] = ["epoch": .string("e1"), "messages": .array([]), "session": .object([
            "provider": .string("codex"), "session_id": .string("s1"), "kind": .string("owned"), "cwd": .string("/project")]),
            "capabilities": .object(capabilities), "pending": .array(pending)]
        if permission != .null { value["permission"] = permission }
        return .object(value)
    }
    private var session: CatalogSession { CatalogSession(snapshot()["session"])! }

    func testPermissionReadsOptionsInOrderAndLeavesUnknownIDsOut() {
        let permission = SessionPermission(ControlJSON.permission(codexPermission))
        XCTAssertEqual(permission.options.map(\.id), ["ask", "auto_review", "full_access", "config"])
        XCTAssertEqual(permission.selected, "config")
        XCTAssertTrue(permission.nextTurn)
        XCTAssertEqual(permission.options[1].reason, "policy_disallowed")
        XCTAssertEqual(permission.options[2].mode?.title, "完全访问")
        XCTAssertTrue(permission.options[2].risk)

        var refused = codexPermission
        if case var .object(fields) = refused {
            fields["pending"] = .string("auto_review")
            fields["error"] = .object(["code": .string("permission_refused"), "message": .string("auto mode unavailable")])
            refused = .object(fields)
        }
        let failed = SessionPermission(ControlJSON.permission(refused))
        XCTAssertEqual(failed.selected, "auto_review")
        XCTAssertEqual(failed.errorText, "Agent 未接受这种审批方式：auto mode unavailable")
        XCTAssertEqual(PermissionMode.choices(for: "claude").map(\.id), ["default", "acceptEdits", "plan", "auto"])
        XCTAssertEqual(PermissionMode.unchosen(for: "codex"), "自定义 (config.toml)")
    }

    // A newer Host's mode this build doesn't know: it runs, and the picker shows no current
    // value rather than a wrong one; the modes it knows can still be chosen.
    func testUnknownPermissionValueFallsBack() async {
        var permission = Meerkat_V1_Permission()
        permission.current = .UNRECOGNIZED(42); permission.pending = .UNRECOGNIZED(43)
        permission.applies = .UNRECOGNIZED(7)
        var unknown = Meerkat_V1_Permission.Option(), ask = Meerkat_V1_Permission.Option()
        unknown.id = .UNRECOGNIZED(42); unknown.available = true
        ask.id = .ask; ask.available = true
        permission.options = [unknown, ask]
        let read = SessionPermission(permission)
        XCTAssertNil(read.current)
        XCTAssertNil(read.pending)
        XCTAssertNil(read.selected)
        XCTAssertFalse(read.nextTurn)
        XCTAssertEqual(read.options.map(\.id), ["ask"])
        XCTAssertNil(read.errorText)

        var snapshot = ControlJSON.snapshot(self.snapshot())
        snapshot.permission = permission
        let store = ControlledConversation(session: session, send: controlSend { kind in
            guard case .conversation = kind else { throw BridgeFailure.host("unsupported") }
            return .conversation(snapshot)
        })
        await store.refresh()
        XCTAssertNil(store.error)
        XCTAssertNil(store.permission?.selected)
        XCTAssertTrue(store.canPerform(.setPermission("ask")))
    }

    func testSettingAModeNeedsTheCapabilityAndAnAvailableOption() async {
        var requests: [[String: JSONValue]] = []
        let store = ControlledConversation(session: session, json: { body in
            requests.append(body)
            return self.snapshot(permission: self.codexPermission)
        })
        await store.refresh()
        XCTAssertEqual(store.permission?.current, "config")
        XCTAssertFalse(store.canPerform(.setPermission("auto_review")), "ruled out by policy")
        XCTAssertFalse(store.canPerform(.setPermission("teleport")), "not offered")
        XCTAssertTrue(store.canPerform(.setPermission("full_access")))
        await store.perform(.setPermission("full_access"))
        let sent = requests.last!
        XCTAssertEqual(sent["type"], .string("set_permission"))
        XCTAssertEqual(sent["option"], .string("full_access"))
        XCTAssertEqual(sent["session_id"], .string("s1"))
        XCTAssertNotNil(sent["id"]?.string)

        // An older Host, or a session the phone may not drive, offers no choice.
        let older = ControlledConversation(session: session, json: { _ in self.snapshot(capabilities: [:]) })
        await older.refresh()
        XCTAssertNil(older.permission)
        XCTAssertFalse(older.canPerform(.setPermission("ask")))
    }

    func testAPlanStartsByItsOwnOperationsAndKeepsPlanningWithFeedback() async {
        var requests: [[String: JSONValue]] = []
        let plan: JSONValue = .object(["id": .string("p1"), "kind": .string("approval"), "plan": .bool(true),
            "content": .string("ExitPlanMode"), "truncated": .bool(false),
            "detail": .object(["tool": .string("ExitPlanMode"), "input": .object(["plan": .string("# Plan\n- one step")])]),
            "operations": .array(["start_accept_edits", "start", "approve", "reject"].map(JSONValue.string))])
        let long: JSONValue = .object(["id": .string("p2"), "kind": .string("approval"), "plan": .bool(true),
            "content": .string("ExitPlanMode…"), "truncated": .bool(true), "detail": .null,
            "operations": .array([.string("reject")])])
        let store = ControlledConversation(session: session, json: { body in
            requests.append(body)
            return self.snapshot(capabilities: ["approve": .bool(true)], pending: [plan, long])
        })
        await store.refresh()
        let pending = store.pendingRequests[0]
        XCTAssertTrue(pending.plan)
        XCTAssertEqual(pending.planText, "# Plan\n- one step")
        XCTAssertEqual(pending.planStarts, ["start_accept_edits", "start"])
        XCTAssertEqual(SessionPendingRequest.planStartTitle("start_accept_edits"), "开始执行，自动接受编辑")
        XCTAssertTrue(store.canPerform(.respond("p1", "start_accept_edits")))
        XCTAssertFalse(store.canPerform(.respond("p1", "start_auto")), "not offered")
        XCTAssertFalse(store.canPerform(.respond("p2", "start")), "a truncated plan is read first")

        await store.perform(.respond("p1", "start_accept_edits"))
        XCTAssertEqual(requests.last?["operation"], .string("start_accept_edits"))
        XCTAssertNil(requests.last?["feedback"])
        await store.keepPlanning("p1", feedback: "  Smaller steps \n")
        XCTAssertEqual(requests.last?["operation"], .string("reject"))
        XCTAssertEqual(requests.last?["feedback"], .string("Smaller steps"))
        await store.keepPlanning("p1", feedback: "   ")
        XCTAssertEqual(requests.last?["operation"], .string("reject"))
        XCTAssertNil(requests.last?["feedback"], "nothing said is no feedback")
    }

    func testAReviewedPlanStartsOnlyByWhatItsFullTextOffers() async {
        let pending = SessionPendingRequest(json: .object(["id": .string("p1"), "kind": .string("approval"), "plan": .bool(true),
            "content": .string("ExitPlanMode…"), "truncated": .bool(true), "operations": .array([.string("reject")])]))!
        let payload = "{\"content\":\"ExitPlanMode\",\"detail\":{\"tool\":\"ExitPlanMode\",\"input\":{\"plan\":\"# Long plan\"}}}"
        let review = ApprovalReview(pending: pending, epoch: "e1", provider: "codex", sessionID: "s1", json: { body in
            return .object(["epoch": .string("e1"), "pending_id": .string("p1"), "review_token": .string("t"),
                "offset": .number(0), "next_offset": .number(UInt64(payload.utf8.count)),
                "total_bytes": .number(UInt64(payload.utf8.count)), "chunk": .string(payload), "complete": .bool(true),
                "operations": .array(["start_accept_edits", "start", "approve", "reject"].map(JSONValue.string))])
        })
        XCTAssertFalse(review.allows("start"))
        await review.load()
        XCTAssertEqual(review.planText, "# Long plan")
        XCTAssertEqual(review.planStarts, ["start_accept_edits", "start"])
        XCTAssertTrue(review.allows("start_accept_edits"))
        XCTAssertFalse(review.allows("start_auto"))
    }

    func testANewSessionAlwaysSendsItsSelectedMode() async {
        for version in [true, false] {
            var created: [String: JSONValue]?
            let composer = SessionComposer(send: ControlJSON.send({ body in
                created = body
                return .object(["session": .object(["provider": .string("codex"), "session_id": .string("new"),
                    "kind": .string("owned"), "cwd": .string("/p")])])
            }, others: optionsSend {
                var options = ControlFixture.options(epoch: "e1", projects: [("/p", "P", false)],
                                                     agents: [("codex", "Codex"), ("claude", "Claude Code")])
                if version { options.permissionVersion = 1 }
                return options
            }))
            await composer.loadOptions()
            composer.permission = "auto_review"
            composer.text = "hi"
            _ = await composer.submit()
            XCTAssertEqual(created?["permission"], .string("auto_review"))
            // Another Agent's mode means nothing to this one.
            composer.provider = "claude"
            XCTAssertNil(composer.permission)
        }
    }
}
