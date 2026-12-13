import XCTest
@testable import MeerkatKit

final class AgentPlanTests: XCTestCase {
    func testStepsKeepTheirOrderTextAndStatus() throws {
        let plan = try XCTUnwrap(AgentPlan(ControlJSON.plan(Self.value(#"{"steps":[{"text":"Read the plan","status":"completed"},{"text":"Build the card","status":"in_progress"},{"text":"Ship it","status":"pending"}]}"#))))
        XCTAssertEqual(plan.steps.map(\.text), ["Read the plan", "Build the card", "Ship it"])
        XCTAssertEqual(plan.steps.map(\.status), [.completed, .inProgress, .pending])
        XCTAssertEqual(plan.steps.map(\.statusText), ["已完成", "进行中", "待办"])
    }

    func testNullMissingOrEmptyShowsNone() throws {
        XCTAssertNil(AgentPlan(ControlJSON.plan(.null)))
        XCTAssertNil(AgentPlan(ControlJSON.plan(try Self.value(#"{"session":{}}"#)["plan"])))
        XCTAssertNil(AgentPlan(ControlJSON.plan(try Self.value(#"{"steps":[]}"#))))
        // A step without text is not one.
        XCTAssertNil(AgentPlan(ControlJSON.plan(try Self.value(#"{"steps":[{"status":"pending"}]}"#))))
    }

    func testProtobufStepsKeepTheirOrderTextAndStatus() throws {
        let plan = try XCTUnwrap(AgentPlan(Meerkat_V1_Plan(jsonString: #"{"steps":[{"text":"Read the plan","status":"PLAN_STATUS_COMPLETED"},{"text":"Build the card","status":"PLAN_STATUS_IN_PROGRESS"},{"text":"Ship it","status":"PLAN_STATUS_PENDING"}]}"#)))
        XCTAssertEqual(plan.steps.map(\.text), ["Read the plan", "Build the card", "Ship it"])
        XCTAssertEqual(plan.steps.map(\.status), [.completed, .inProgress, .pending])
    }

    func testProtobufMissingEmptyOrUnknownStatus() throws {
        XCTAssertNil(AgentPlan(Meerkat_V1_DetailResult().plan))
        XCTAssertNil(AgentPlan(try Meerkat_V1_Plan(jsonString: #"{"steps":[{"status":"PLAN_STATUS_PENDING"}]}"#)))
        let plan = try XCTUnwrap(AgentPlan(Meerkat_V1_Plan(jsonString: #"{"steps":[{"text":"Later","status":42},{"text":"Untold"}]}"#)))
        XCTAssertEqual(plan.steps.map(\.status), [.pending, .pending])
    }

    func testUnknownStatusIsStillToDo() throws {
        let plan = try XCTUnwrap(AgentPlan(ControlJSON.plan(Self.value(#"{"steps":[{"text":"Later","status":"blocked"},{"text":"Untold"}]}"#))))
        XCTAssertEqual(plan.steps.map(\.status), [.pending, .pending])
    }

    @MainActor
    func testCatalogAndControlReplaceThePlanWhenMessageDeltaIsEmpty() async throws {
        let session = try XCTUnwrap(CatalogSession(Self.value(#"{"provider":"claude","session_id":"s","cwd":"/p","kind":"owned","activity":true}"#)))
        var catalogReads = 0
        let catalog = CatalogConversation(session: session, send: detailSend { _ in
            catalogReads += 1
            return try Self.detailPage(read: catalogReads)
        })
        await catalog.synchronize()
        XCTAssertEqual(catalog.transcript.plan?.steps.map(\.status), [.inProgress, .pending])
        let rowIDs = catalog.transcript.timeline.items.map(\.id)
        await catalog.refreshChanges()
        XCTAssertNil(catalog.error)
        XCTAssertEqual(catalog.transcript.timeline.items.map(\.id), rowIDs)
        XCTAssertEqual(catalog.transcript.plan?.steps.map(\.status), [.completed, .inProgress])
        await catalog.refreshChanges()
        XCTAssertNil(catalog.error)
        XCTAssertNil(catalog.transcript.plan)
        var controlReads = 0
        let control = ControlledConversation(session: session, json: { _ in
            controlReads += 1
            return try Self.page(read: controlReads)
        })
        await control.refresh()
        XCTAssertEqual(control.plan?.steps.map(\.status), [.inProgress, .pending])
        await control.refresh()
        XCTAssertNil(control.error)
        XCTAssertEqual(control.plan?.steps.map(\.status), [.completed, .inProgress])
        await control.refresh()
        XCTAssertNil(control.error)
        XCTAssertNil(control.plan)
        XCTAssertEqual(control.messages.count, 1)
    }

    @MainActor
    func testCachedDetailKeepsThePlan() async throws {
        let session = try XCTUnwrap(CatalogSession(Self.value(#"{"provider":"claude","session_id":"s","cwd":"/p","kind":"owned","activity":true}"#)))
        let cache = CatalogCache()
        let first = CatalogConversation(session: session, cache: cache, send: detailSend { _ in try Self.detailPage(read: 1) })
        await first.synchronize()
        let reopened = CatalogConversation(session: session, cache: cache, send: { _ in throw CancellationError() })
        XCTAssertEqual(reopened.transcript.plan, first.transcript.plan)
        XCTAssertNotNil(reopened.transcript.plan)
    }

    /// The first read carries a message; later ones only what changed since: none, and the plan.
    private static func detailPage(read: Int) throws -> Meerkat_V1_DetailResult {
        let messages = read > 1 ? "[]" : #"[{"index":0,"v":"one","message":{"role":"ROLE_ASSISTANT","text":"Hello"}}]"#
        let plan = switch read {
        case 1: #","plan":{"steps":[{"text":"Build the card","status":"PLAN_STATUS_IN_PROGRESS"},{"text":"Ship it","status":"PLAN_STATUS_PENDING"}]}"#
        case 2: #","plan":{"steps":[{"text":"Build the card","status":"PLAN_STATUS_COMPLETED"},{"text":"Ship it","status":"PLAN_STATUS_IN_PROGRESS"}]}"#
        default: ""
        }
        return try CatalogFixture.detail(#"{"session":{"provider":"PROVIDER_CLAUDE","session_id":"s","cwd":"/p","kind":"SESSION_KIND_OWNED"},"messages":\#(messages),"messages_start":0,"messages_from":\#(read > 1 ? 1 : 0)\#(plan)}"#)
    }
    /// The control snapshot as JSON, which `ControlJSON` writes as protobuf.
    private static func page(read: Int) throws -> JSONValue {
        var value = try Self.value(#"{"session":{"provider":"claude","session_id":"s","cwd":"/p","kind":"owned","activity":true},"epoch":"host","capabilities":{},"messages":[{"index":0,"role":"assistant","text":"Hello","v":"one"}],"messages_start":0,"messages_from":0,"before":null,"plan":{"steps":[{"text":"Build the card","status":"in_progress"},{"text":"Ship it","status":"pending"}]}}"#)
        if read > 1, case var .object(fields) = value {
            fields["messages"] = .array([]); fields["messages_from"] = .number(1)
            fields["plan"] = read == 2
                ? try Self.value(#"{"steps":[{"text":"Build the card","status":"completed"},{"text":"Ship it","status":"in_progress"}]}"#)
                : .null
            value = .object(fields)
        }
        return value
    }
    private static func value(_ text: String) throws -> JSONValue {
        try JSONDecoder().decode(JSONValue.self, from: Data(text.utf8))
    }
}
