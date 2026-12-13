import XCTest
@testable import MeerkatKit

final class SubagentTests: XCTestCase {
    func testAgentActivityIsNotCountedAsACommand() throws {
        let value = try Meerkat_V1_Activity(jsonString: #"""
        {"steps":[
          {"summary":"swift test","command":{"command":"swift test"}},
          {"summary":"Review","subagent":{"tool_use_id":"t","title":"Review","status":"SUBAGENT_STATUS_RUNNING"}}]}
        """#)
        let activity = try XCTUnwrap(ToolActivity(value))
        XCTAssertEqual(activity.steps.count, 2)
        XCTAssertEqual(activity.summary, "运行了 1 条命令，运行了 1 个智能体")
    }
}


extension SubagentTests {
    func testProtobufTasksKeepUnknownMetricsAndStatusesUnknown() throws {
        let snapshot = SubagentSnapshot(try Meerkat_V1_Subagents(jsonString: #"{"items":[{"tool_use_id":"t","title":"Review","status":42},{"tool_use_id":"u","status":"SUBAGENT_STATUS_COMPLETED","duration_ms":"55000","total_tokens":"7400"}],"total":3,"truncated":true}"#))
        XCTAssertEqual(snapshot.unknown.map(\.id), ["t"])
        XCTAssertNil(snapshot.items[0].durationMilliseconds)
        XCTAssertNil(snapshot.items[0].totalTokens)
        XCTAssertEqual(snapshot.finished.map(\.durationText), ["55s"])
        XCTAssertEqual(snapshot.items[1].title, "智能体任务")
        XCTAssertEqual(snapshot.items[1].totalTokens, 7400)
        XCTAssertTrue(snapshot.truncated)
        XCTAssertEqual(snapshot.total, 3)
    }

    func testRunningTasksCountFromTheirStartNotTheirLastProgress() throws {
        let snapshot = SubagentSnapshot(ControlJSON.subagents(try Self.value(#"{"items":[{"tool_use_id":"a","status":"running","started_at_ms":1792972860250,"duration_ms":1000},{"tool_use_id":"b","status":"running","started_at_ms":1792972800000},{"tool_use_id":"c","status":"running"},{"tool_use_id":"d","status":"completed","started_at_ms":1792886400000,"duration_ms":55000}],"total":4}"#)))
        let start = try XCTUnwrap(snapshot.items[1].startDate)
        XCTAssertEqual(snapshot.items[0].startDate?.timeIntervalSince(start) ?? 0, 60.25, accuracy: 0.001)
        XCTAssertNil(snapshot.items[2].startDate)
        // The finished task's earlier start is not a running one's.
        XCTAssertEqual(snapshot.runningSince, start)
        XCTAssertNil(snapshot.items[0].durationText)
        XCTAssertEqual(snapshot.items[3].durationText, "55s")
        XCTAssertNil(SubagentSnapshot().runningSince)
        XCTAssertEqual(SubagentSnapshot().total, 0)
    }

    @MainActor
    func testCatalogAndControlReplaceTasksWhenMessageDeltaIsEmpty() async throws {
        let session = try XCTUnwrap(CatalogSession(Self.value(#"{"provider":"claude","session_id":"s","cwd":"/p","kind":"owned","activity":true}"#)))
        var catalogReads = 0
        let catalog = CatalogConversation(session: session, send: detailSend { _ in
            catalogReads += 1
            return try Self.detailPage(completed: catalogReads > 1)
        })
        await catalog.synchronize()
        XCTAssertEqual(catalog.transcript.subagents.running.count, 1)
        let rowIDs = catalog.transcript.timeline.items.map(\.id)
        await catalog.refreshChanges()
        XCTAssertNil(catalog.error)
        XCTAssertEqual(catalog.transcript.timeline.items.map(\.id), rowIDs)
        XCTAssertEqual(catalog.transcript.subagents.finished.count, 1)
        var controlReads = 0
        let control = ControlledConversation(session: session, json: { _ in
            controlReads += 1
            return try Self.page(completed: controlReads > 1)
        })
        await control.refresh()
        XCTAssertEqual(control.subagents.running.count, 1)
        await control.refresh()
        XCTAssertNil(control.error)
        XCTAssertEqual(control.subagents.finished.count, 1)
        XCTAssertEqual(control.messages.count, 1)
    }

    private static func detailPage(completed: Bool) throws -> Meerkat_V1_DetailResult {
        let status = completed ? #""status":"SUBAGENT_STATUS_COMPLETED","duration_ms":55000,"total_tokens":7400"# : #""status":"SUBAGENT_STATUS_RUNNING""#
        let messages = completed ? "[]" : #"[{"index":0,"v":"one","message":{"role":"ROLE_ASSISTANT","text":"Hello"}}]"#
        return try CatalogFixture.detail(#"{"session":{"provider":"PROVIDER_CLAUDE","session_id":"s","cwd":"/p","kind":"SESSION_KIND_OWNED"},"messages":\#(messages),"messages_start":0,"messages_from":\#(completed ? 1 : 0),"subagents":{"items":[{"tool_use_id":"t","title":"Review",\#(status)}],"total":1}}"#)
    }
    private static func page(completed: Bool) throws -> JSONValue {
        var value = try Self.value(#"{"session":{"provider":"claude","session_id":"s","cwd":"/p","kind":"owned","activity":true},"epoch":"host","capabilities":{},"messages":[{"index":0,"role":"assistant","text":"Hello","v":"one"}],"messages_start":0,"messages_from":0,"before":null,"subagents":{"items":[{"tool_use_id":"t","title":"Review","status":"running"}],"total":1,"truncated":false}}"#)
        if completed, case var .object(fields) = value {
            fields["messages"] = .array([]); fields["messages_from"] = .number(1)
            fields["subagents"] = try Self.value(#"{"items":[{"tool_use_id":"t","title":"Review","status":"completed","duration_ms":55000,"total_tokens":7400}],"total":1,"truncated":false}"#)
            value = .object(fields)
        }
        return value
    }
    private static func value(_ text: String) throws -> JSONValue {
        try JSONDecoder().decode(JSONValue.self, from: Data(text.utf8))
    }
}
