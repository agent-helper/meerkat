import XCTest
@testable import MeerkatKit

@MainActor
final class SessionControlTests: XCTestCase {
    func testControlEnvelope() async throws {
        let transport = FakeTransport()
        let client = BridgeClient()
        client.connect(transport)
        var options = Meerkat_V1_ControlRequest(); options.kind = .options(Meerkat_V1_Options())
        let task = Task { try await client.send(.control(options)) }
        await eventually { transport.sent.count == 1 }
        let frame = try sentValue(transport.sent[0])
        XCTAssertEqual(frame["type"].string, "control")
        XCTAssertEqual(frame["request"]["type"].string, "options")
        client.receive(id: frame["id"].string!, result: .typed(TypedResult(result: .control(Meerkat_V1_ControlReply()))))
        _ = try await task.value
    }

    func testCreateRetainsDraftAndRequestIDAfterTimeout() async {
        var requests: [[String: JSONValue]] = []
        let composer = SessionComposer(send: ControlJSON.send({ body in
            requests.append(body)
            if requests.count == 1 { throw BridgeFailure.timedOut }
            return try JSONDecoder().decode(JSONValue.self, from: Data(#"{"session":{"provider":"codex","session_id":"live-1","cwd":"/project","title":"Hello","kind":"owned"}}"#.utf8))
        }, others: optionsSend { ControlFixture.options(epoch: "host-1", projects: [("/project", "Project", false)], agents: [("codex", "Codex")]) }))
        await composer.loadOptions()
        composer.text = "Hello"
        composer.project = "/project"
        composer.provider = "codex"
        let first = await composer.submit()
        XCTAssertNil(first)
        XCTAssertEqual(composer.text, "Hello")
        let session = await composer.submit()
        XCTAssertEqual(session?.sessionID, "live-1")
        XCTAssertEqual(requests[0]["id"], requests[1]["id"])
        XCTAssertEqual(requests[1]["project"]?.string, "/project")
        XCTAssertEqual(composer.text, "")
    }

    func testEmptyInputNeverSends() async {
        var calls = 0
        let composer = SessionComposer(send: ControlJSON.send({ _ in calls += 1; return .null }, others: { _ in calls += 1; throw BridgeFailure.timedOut }))
        composer.project = "/project"
        composer.text = "  \n "
        let result = await composer.submit()
        XCTAssertNil(result)
        XCTAssertEqual(calls, 0)
    }
}

extension SessionControlTests {
    func testRetryKeepsOriginalEpochAfterHostRestart() async {
        var epoch = "first"
        var mutations: [[String: JSONValue]] = []
        let composer = SessionComposer(send: ControlJSON.send({ body in
            mutations.append(body)
            throw BridgeFailure.timedOut
        }, others: optionsSend { ControlFixture.options(epoch: epoch, projects: [("/project", "Project", false)], agents: [("codex", "Codex")]) }))
        await composer.loadOptions()
        composer.text = "Run once"
        _ = await composer.submit()
        epoch = "second"
        await composer.loadOptions()
        _ = await composer.submit()
        XCTAssertEqual(mutations.count, 2)
        XCTAssertEqual(mutations[0]["id"], mutations[1]["id"])
        XCTAssertEqual(mutations[1]["epoch"]?.string, "first")
        XCTAssertEqual(composer.text, "Run once")
    }

    func testReadingOptionsAgainKeepsThoseAlreadyRead() async {
        var reads = 0
        var reply: CheckedContinuation<Void, Never>?
        let composer = SessionComposer(send: ControlJSON.send({ _ in throw BridgeFailure.host("unsupported") }, others: optionsSend {
            reads += 1
            if reads == 2 { await withCheckedContinuation { reply = $0 } }
            if reads == 3 { throw BridgeFailure.timedOut }
            return ControlFixture.options(epoch: "host-\(reads)", projects: [("/project", "Project", false)], agents: [("codex", "Codex")])
        }))
        XCTAssertFalse(composer.loaded)
        await composer.loadOptions()
        XCTAssertTrue(composer.loaded)
        let again = Task { await composer.loadOptions() }
        await eventually { reply != nil }
        XCTAssertTrue(composer.loading)
        XCTAssertTrue(composer.loaded)
        XCTAssertEqual(composer.projects.map(\.id), ["/project"])
        XCTAssertEqual(composer.agents.map(\.id), ["codex"])
        reply?.resume()
        await again.value
        await composer.loadOptions()
        XCTAssertTrue(composer.loaded)
        XCTAssertEqual(composer.projects.map(\.id), ["/project"])
    }

    func testLargeEscapedControlInputReachesTransportWithoutTruncation() async throws {
        let transport = FakeTransport()
        let client = BridgeClient()
        client.connect(transport)
        defer { client.disconnect() }
        let text = String(repeating: "\u{0001}", count: 16_000)
        var send = Meerkat_V1_Send(); send.id = "s"; send.epoch = "e"; send.provider = .codex; send.sessionID = "n"; send.text = text
        var request = Meerkat_V1_ControlRequest(); request.kind = .send(send)
        let pending = Task { try await client.send(.control(request)) }
        await eventually { !transport.sent.isEmpty }
        guard let sent = transport.sent.first else {
            client.disconnect()
            _ = try? await pending.value
            return XCTFail("escaped request was rejected before transport")
        }
        XCTAssertGreaterThan(sent.count, 16_000)
        let message = try XCTUnwrap(clientMessage(sent).request)
        guard case let .control(control)? = message.kind, case let .send(sent)? = control.kind else { return XCTFail("not a send") }
        XCTAssertEqual(sent.text, text)
        client.receive(id: message.id, result: .typed(TypedResult(result: .control(Meerkat_V1_ControlReply()))))
        _ = try await pending.value
    }
}

extension SessionControlTests {
    func testDraftsPersistAndAreIsolatedByHostProviderAndSession() {
        let defaults = UserDefaults(suiteName: "draft-tests-\(UUID().uuidString)")!
        let drafts = ConversationDraftStore(defaults: defaults)
        let draft = drafts.draft(host: "host-a", provider: "codex", sessionID: "one")
        draft.text = "继续检查"
        XCTAssertTrue(draft === drafts.draft(host: "host-a", provider: "codex", sessionID: "one"))
        XCTAssertEqual(drafts.draft(host: "host-b", provider: "codex", sessionID: "one").text, "")
        XCTAssertEqual(drafts.draft(host: "host-a", provider: "claude", sessionID: "one").text, "")
        XCTAssertEqual(drafts.draft(host: "host-a", provider: "codex", sessionID: "two").text, "")
        XCTAssertEqual(ConversationDraftStore(defaults: defaults).draft(host: "host-a", provider: "codex", sessionID: "one").text, "继续检查")
        draft.text = ""
        XCTAssertEqual(ConversationDraftStore(defaults: defaults).draft(host: "host-a", provider: "codex", sessionID: "one").text, "")
    }

    private func controlReply(canSend: Bool? = nil, running: Bool = false) -> JSONValue {
        let result: [String: JSONValue] = [
            "session": .object(["provider": .string("codex"), "session_id": .string("one"), "kind": .string("owned")]),
            "epoch": .string("host-1"), "messages": .array([]), "running": .bool(running),
            "capabilities": .object(["send": .bool(canSend ?? false)])
        ]
        return .object(result)
    }

    func testMissingPermissionAndRefreshFailureDisableSendingWithoutLosingDraft() async {
        var fail = false
        let session = CatalogSession(controlReply()["session"])!
        let store = ControlledConversation(session: session, json: { _ in
            if fail { throw BridgeFailure.timedOut }
            return self.controlReply()
        })
        store.text = "保留草稿"
        await store.refresh()
        XCTAssertFalse(store.canSend)
        XCTAssertEqual(store.inputState, .blocked)
        fail = true
        await store.refresh()
        XCTAssertFalse(store.canSend)
        XCTAssertEqual(store.inputState, .unavailable)
        XCTAssertEqual(store.text, "保留草稿")
    }

    func testRunningAllowsDraftEditingButNeverSends() async {
        var sends = 0
        let session = CatalogSession(controlReply()["session"])!
        let store = ControlledConversation(session: session, json: { body in
            if body["type"]?.string == "send" { sends += 1 }
            return self.controlReply(canSend: false, running: true)
        })
        await store.refresh()
        store.text = "下一轮的指令"
        await store.send()
        XCTAssertEqual(store.inputState, .running)
        XCTAssertEqual(sends, 0)
        XCTAssertEqual(store.text, "下一轮的指令")
    }

    func testEditingBackToOriginalTextDuringSendKeepsNewDraft() async {
        let session = CatalogSession(controlReply()["session"])!
        var completion: CheckedContinuation<JSONValue, Error>?
        let store = ControlledConversation(session: session, json: { body in
            if body["type"]?.string == "send" {
                return try await withCheckedThrowingContinuation { completion = $0 }
            }
            return self.controlReply(canSend: true)
        })
        await store.refresh()
        store.text = "repeat this"
        let sending = Task { await store.send() }
        await eventually { completion != nil }
        store.text = "different"
        store.text = "repeat this"
        completion?.resume(returning: controlReply(canSend: true))
        await sending.value
        XCTAssertEqual(store.text, "repeat this")
    }

    func testSendSuccessDoesNotEraseNewerDraftAndFailureRetainsText() async {
        let session = CatalogSession(controlReply()["session"])!
        var completion: CheckedContinuation<JSONValue, Error>?
        let store = ControlledConversation(session: session, json: { body in
            if body["type"]?.string == "send" {
                return try await withCheckedThrowingContinuation { completion = $0 }
            }
            return self.controlReply(canSend: true)
        })
        await store.refresh()
        store.text = "original"
        let sending = Task { await store.send() }
        await eventually { completion != nil }
        store.text = "newer draft"
        completion?.resume(returning: controlReply(canSend: true))
        await sending.value
        XCTAssertEqual(store.text, "newer draft")
        completion = nil
        let failed = Task { await store.send() }
        await eventually { completion != nil }
        completion?.resume(throwing: BridgeFailure.timedOut)
        await failed.value
        XCTAssertEqual(store.text, "newer draft")
        XCTAssertNotNil(store.error)
    }
}
