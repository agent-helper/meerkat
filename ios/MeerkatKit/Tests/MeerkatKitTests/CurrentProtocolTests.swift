import XCTest
@testable import MeerkatKit

@MainActor
final class CurrentProtocolTests: XCTestCase {
    func testStructuredFieldsDoNotFallBackToRawText() {
        XCTAssertNil(HostFailure(.string("send_failed")))
    }

    func testUnsupportedControlIsAnErrorRatherThanReadOnlySuccess() async {
        let session = CatalogSession(.object(["provider": .string("codex"), "session_id": .string("s")]))!
        let store = ControlledConversation(session: session, external: true, json: { _ in throw BridgeFailure.host("unsupported") })
        await store.refresh()
        XCTAssertNotNil(store.error)
        XCTAssertEqual(store.inputState, .unavailable)
        XCTAssertEqual(store.activity(connected: true), .unknown)
    }

    func testBareCanSendCannotAuthorizeSending() async {
        let session = JSONValue.object(["provider": .string("codex"), "session_id": .string("s")])
        let store = ControlledConversation(session: CatalogSession(session)!, json: { _ in
            .object(["epoch": .string("e"), "session": session, "messages": .array([]), "can_send": .bool(true)])
        })
        await store.refresh()
        XCTAssertFalse(store.canSend)
        XCTAssertNotNil(store.error)
    }

    func testDetailAlwaysRequestsActivityWithoutCapabilityDiscovery() async {
        let session = CatalogSession(.object(["provider": .string("codex"), "session_id": .string("s")]))!
        let detail = CatalogConversation(session: session, send: detailSend { request in
            XCTAssertTrue(request.activity)
            return Meerkat_V1_DetailResult()
        })
        await detail.synchronize()
        XCTAssertNil(detail.error)
    }

    func testOptionsTravelAsProtobufAndAnUnknownReplyFailsOnlyThem() async throws {
        let transport = FakeTransport()
        let client = BridgeClient()
        client.connect(transport)
        defer { client.disconnect() }
        let composer = SessionComposer(bridge: client)
        let load = Task { await composer.loadOptions() }
        await eventually { transport.sent.count == 1 }
        let sent = try XCTUnwrap(clientMessage(transport.sent[0]).request)
        guard case let .control(request)? = sent.kind, case .options? = request.kind else { return XCTFail("\(sent)") }
        var reply = Meerkat_V1_ControlReply()
        reply.kind = .options(ControlFixture.options(projects: [("/p", "P", false)], agents: [("codex", "Codex")],
                                                     attachments: ControlFixture.caps()))
        client.receive(id: sent.id, result: try XCTUnwrap(replyResult(Frames.reply(sent.id, .control(reply)))))
        await load.value
        XCTAssertEqual(composer.projects.map(\.id), ["/p"])
        XCTAssertTrue(composer.supportsPhotos)

        // A newer Host's control reply of a kind this app doesn't know decodes with no kind.
        let again = Task { await composer.loadOptions() }
        await eventually { transport.sent.count == 2 }
        let second = try XCTUnwrap(clientMessage(transport.sent[1]).request)
        client.receive(id: second.id, result: try XCTUnwrap(replyResult(Frames.reply(second.id, .control(Meerkat_V1_ControlReply())))))
        await again.value
        XCTAssertEqual(composer.error, BridgeFailure.host("invalid_response").localizedDescription)
        XCTAssertEqual(composer.projects.map(\.id), ["/p"], "what was read stays")
    }

    private func replyResult(_ frame: Data) throws -> ReplyResult? {
        guard case let .reply(_, result, _) = try HostMessage(frame: frame) else { return nil }
        return result
    }

    func testReplyWithoutHostClockHasNone() throws {
        XCTAssertEqual(try HostMessage(frame: Frames.reply("1", .error("busy"), hostNowMS: 0)),
                       .reply(id: "1", result: .error("busy"), hostNow: nil))
    }
}
