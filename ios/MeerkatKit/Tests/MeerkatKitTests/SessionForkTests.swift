import XCTest
@testable import MeerkatKit

@MainActor
final class SessionForkTests: XCTestCase {
    private static func value(_ text: String) throws -> JSONValue {
        try JSONDecoder().decode(JSONValue.self, from: Data(text.utf8))
    }
    private func snapshot(fork: Bool? = true, running: Bool = false) -> JSONValue {
        var capabilities: [String: JSONValue] = [:]
        if let fork { capabilities["fork"] = .bool(fork) }
        return .object(["epoch": .string("host-1"), "running": .bool(running), "session": .object([
            "provider": .string("claude"), "session_id": .string("native"), "kind": .string("owned"), "cwd": .string("/project"),
            "status": .string(running ? "running" : "done")
        ]), "messages": .array([
            .object(["role": .string("user"), "text": .string("first")]),
            .object(["role": .string("assistant"), "text": .string("one"), "fork_id": .string("a1")]),
            .object(["role": .string("user"), "text": .string("second")]),
            .object(["role": .string("assistant"), "text": .string("two")]),
        ]), "capabilities": .object(capabilities)])
    }
    private var forked: JSONValue {
        .object(["result": .string("accepted"), "running": .bool(true), "session": .object([
            "provider": .string("claude"), "session_id": .string("remote:host-1:live-3"), "kind": .string("owned"), "cwd": .string("/project")
        ])])
    }
    private func conversation(_ snapshot: JSONValue, mutations: @escaping ([String: JSONValue]) throws -> JSONValue = { _ in .null }) async -> ControlledConversation {
        let session = CatalogSession(snapshot["session"])!
        let store = ControlledConversation(session: session, json: { body in
            body["type"]?.string == "conversation" ? snapshot : try mutations(body)
        })
        await store.refresh()
        return store
    }

    func testDetailNamesWhereEachEndedTurnForks() async throws {
        let session = try XCTUnwrap(CatalogSession(Self.value(#"{"provider":"codex","session_id":"s","cwd":"/tmp","status":"done","kind":"history"}"#)))
        let detail = CatalogConversation(session: session, send: detailSend { _ in
            try CatalogFixture.detail(#"{"messages":[{"index":0,"message":{"role":"ROLE_USER","text":"ask"}},{"index":1,"message":{"role":"ROLE_ASSISTANT","text":"one","fork_id":"turn-1"}},{"index":2,"message":{"role":"ROLE_USER","text":"more"}},{"index":3,"message":{"role":"ROLE_ASSISTANT","text":"two"}}],"total":4}"#)
        })
        await detail.synchronize()
        XCTAssertEqual(detail.transcript.timeline.items.map(\.forkID), [nil, "turn-1", nil, nil])
    }

    func testSnapshotNamesWhereEachEndedTurnForks() async {
        let store = await conversation(snapshot())
        XCTAssertEqual(store.messages.map(\.forkID), [nil, "a1", nil, nil])
    }

    func testWritableConversationCanChooseAnEarlierReplyWhileRunning() async throws {
        guard case var .object(value) = snapshot(running: true),
              case var .object(capabilities) = value["capabilities"] else { return XCTFail("invalid fixture") }
        capabilities["send"] = .bool(true)
        value["capabilities"] = .object(capabilities)
        value["messages"] = .array([
            .object(["role": .string("user"), "text": .string("first")]),
            .object(["role": .string("assistant"), "text": .string("one"), "fork_id": .string("a1")]),
            .object(["role": .string("user"), "text": .string("second")]),
            .object(["role": .string("assistant"), "text": .string("two"), "fork_id": .string("a2")]),
            .object(["role": .string("assistant"), "text": .string("streaming")]),
        ])
        var sent: [[String: JSONValue]] = []
        let store = await conversation(.object(value)) { body in sent.append(body); return self.forked }
        XCTAssertEqual(store.forkReplies.map(\.text), ["one", "two"])
        let selected = try XCTUnwrap(store.forkReplies.first)
        let fork = try XCTUnwrap(store.fork(through: selected.forkID))
        fork.text = "different direction"
        let session = await fork.submit()
        XCTAssertNotNil(session)
        XCTAssertEqual(sent.first?["fork_id"]?.string, "a1", "selection must override the latest boundary")
        XCTAssertTrue(store.running)
    }

    func testIdleWritableConversationOffersReplySelection() async {
        guard case var .object(value) = snapshot(),
              case var .object(capabilities) = value["capabilities"] else { return XCTFail("invalid fixture") }
        capabilities["send"] = .bool(true)
        value["capabilities"] = .object(capabilities)
        let store = await conversation(.object(value))
        XCTAssertTrue(store.canSend)
        XCTAssertEqual(store.forkReplies.map(\.forkID), ["a1"])
    }

    func testForkReplyPickerRequiresHostCapability() async {
        let store = await conversation(snapshot(fork: false))
        XCTAssertTrue(store.forkReplies.isEmpty)
    }

    func testForksFollowTheHostAndTheRunningTurn() async {
        let idle = await conversation(snapshot())
        XCTAssertTrue(idle.canFork(through: "a1"))
        XCTAssertTrue(idle.canFork(through: nil))
        let running = await conversation(snapshot(running: true))
        XCTAssertTrue(running.canFork(through: "a1"), "an ended turn forks while a later one runs")
        XCTAssertTrue(running.canFork(through: nil))
        XCTAssertEqual(running.fork(through: nil)?.forkID, "a1")
        for fork in [false, nil] {
            let store = await conversation(snapshot(fork: fork))
            XCTAssertFalse(store.offersFork)
            XCTAssertNil(store.fork(through: "a1"))
        }
    }

    func testRunningMenuForkSendsCompletedBoundary() async throws {
        var sent: [[String: JSONValue]] = []
        let store = await conversation(snapshot(running: true)) { body in sent.append(body); return self.forked }
        let fork = try XCTUnwrap(store.fork(through: nil))
        fork.text = "branch while running"
        let session = await fork.submit()
        XCTAssertNotNil(session)
        XCTAssertEqual(sent.first?["fork_id"]?.string, "a1")
        XCTAssertTrue(store.running, "forking must not interrupt the source")
    }

    func testNeedsInputMenuUsesLatestCompletedReply() async {
        guard case var .object(value) = snapshot(running: true),
              case var .object(session) = value["session"] else { return XCTFail("invalid fixture") }
        session["status"] = .string("needs_input")
        value["session"] = .object(session)
        value["running"] = .bool(false)
        value["messages"] = .array([
            .object(["role": .string("assistant"), "text": .string("one"), "fork_id": .string("a1")]),
            .object(["role": .string("assistant"), "text": .string("two"), "fork_id": .string("a2")]),
            .object(["role": .string("assistant"), "text": .string("waiting")]),
        ])
        let store = await conversation(.object(value))
        XCTAssertEqual(store.fork(through: nil)?.forkID, "a2")
        XCTAssertEqual(store.fork(through: "a1")?.forkID, "a1")
        XCTAssertEqual(store.forkMenuTitle, "从最近已完成回复分叉")
    }

    func testRunningWithoutCompletedReplyCannotForkFromMenu() async {
        guard case var .object(value) = snapshot(running: true) else { return XCTFail("invalid fixture") }
        value["messages"] = .array([.object(["role": .string("assistant"), "text": .string("streaming")])])
        let store = await conversation(.object(value))
        XCTAssertFalse(store.canFork(through: nil))
        XCTAssertNil(store.fork(through: nil))
    }

    func testForkThroughAReplyOpensTheNewSession() async throws {
        var sent: [[String: JSONValue]] = []
        let store = await conversation(snapshot()) { body in sent.append(body); return self.forked }
        let fork = try XCTUnwrap(store.fork(through: "a1"))
        fork.text = "another way"
        let session = await fork.submit()
        XCTAssertEqual(session?.sessionID, "remote:host-1:live-3")
        XCTAssertEqual(sent.count, 1)
        XCTAssertEqual(sent[0]["type"]?.string, "fork")
        XCTAssertEqual(sent[0]["epoch"]?.string, "host-1")
        XCTAssertEqual(sent[0]["provider"]?.string, "claude")
        XCTAssertEqual(sent[0]["session_id"]?.string, "native")
        XCTAssertEqual(sent[0]["fork_id"]?.string, "a1")
        XCTAssertEqual(sent[0]["text"]?.string, "another way")
        XCTAssertNotNil(sent[0]["id"]?.string)
        XCTAssertEqual(fork.text, "")
        XCTAssertEqual(store.messages.count, 4, "the original stays")
    }

    func testWholeForkRetriedAfterATimeoutKeepsItsID() async throws {
        var sent: [[String: JSONValue]] = []
        let store = await conversation(snapshot()) { body in
            sent.append(body)
            if sent.count == 1 { throw BridgeFailure.timedOut }
            return self.forked
        }
        let fork = try XCTUnwrap(store.fork(through: nil))
        fork.text = "go"
        let first = await fork.submit()
        XCTAssertNil(first)
        XCTAssertEqual(fork.text, "go")
        XCTAssertNotNil(fork.error)
        let session = await fork.submit()
        XCTAssertNotNil(session)
        XCTAssertNil(fork.error)
        XCTAssertNil(sent[0]["fork_id"], "a whole fork names no reply")
        XCTAssertEqual(sent[0]["id"], sent[1]["id"])
    }

    func testRefusalsSayWhyAndKeepTheText() async throws {
        for (code, message) in [
            ("session_running", "会话正在执行，等这一轮结束后再分叉，或从已结束的回复分叉"),
            ("fork_point_unavailable", "已无法从这条回复分叉，请刷新会话后重试"),
        ] {
            let store = await conversation(snapshot()) { _ in throw BridgeFailure.host(code) }
            let fork = try XCTUnwrap(store.fork(through: nil))
            fork.text = "go"
            let session = await fork.submit()
            XCTAssertNil(session)
            XCTAssertEqual(fork.error, message)
            XCTAssertEqual(fork.text, "go")
        }
    }

    func testEmptyTextNeverForks() async throws {
        var calls = 0
        let store = await conversation(snapshot()) { _ in calls += 1; return self.forked }
        let fork = try XCTUnwrap(store.fork(through: "a1"))
        fork.text = " \n "
        let session = await fork.submit()
        XCTAssertNil(session)
        XCTAssertEqual(calls, 0)
    }

    func testSnapshotMessagesCarryTheMarkersAndAnswersTheHostRead() async throws {
        let snapshot = try Self.value(#"{"epoch":"host-1","session":{"provider":"codex","session_id":"native","kind":"owned","cwd":"/project","status":"done"},"messages":[{"index":0,"role":"user","text":"[Request interrupted by user]","notice":{"kind":"interrupted"}},{"index":1,"role":"user","text":"raw","answers":[{"question_id":null,"index":null,"question":"Q","answer":"a"}]},{"index":2,"role":"assistant","text":"careful","notice":{"kind":"warning"}}],"capabilities":{}}"#)
        let store = await conversation(snapshot)
        XCTAssertEqual(store.messages.map(\.marker), [.interrupted, nil, nil])
        XCTAssertEqual(store.messages.map(\.answers?.text), [nil, "a", nil])
    }
}
