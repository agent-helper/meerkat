import XCTest
@testable import MeerkatKit

@MainActor
final class IncrementalReadTests: XCTestCase {
    private static func value(_ text: String) throws -> JSONValue {
        try JSONDecoder().decode(JSONValue.self, from: Data(text.utf8))
    }
    private static func item(_ index: UInt64, _ text: String, tag: String) -> Meerkat_V1_Item {
        CatalogFixture.message(index, "assistant", text, v: tag)
    }
    private static func text(_ item: Meerkat_V1_Item) -> String? {
        if case let .message(message)? = item.kind { message.text } else { nil }
    }
    private static func page(_ json: String) throws -> Meerkat_V1_DetailResult { try CatalogFixture.detail(json) }

    func testSinceNamesTheTaggedWindowAndItsLastText() throws {
        let held = [Self.item(3, "earlier", tag: "a"), Self.item(4, "ask", tag: "b"), Self.item(5, "你好", tag: "c")]
        let since = try XCTUnwrap(IncrementalRead.since(held, from: 4))
        XCTAssertEqual(since, try Meerkat_V1_Since(jsonString: #"{"start":4,"tags":["b","c"],"length":6}"#))
        var untagged = Meerkat_V1_Item(); untagged.index = 6
        XCTAssertNil(IncrementalRead.since(held + [untagged], from: 4))
        // An activity last has no text.
        var activity = Meerkat_V1_Item(); activity.index = 6; activity.v = "d"; activity.kind = .activity(.init())
        XCTAssertEqual(IncrementalRead.since(held + [activity], from: 4)?.length, 0)
    }

    func testMergeKeepsWhatPrecedesTheChangeAndGrowsTheLastItem() throws {
        let held = [Self.item(0, "ask", tag: "a"), Self.item(1, "Wor", tag: "b")]
        let grown = try Self.page(#"{"messages_start":0,"messages_from":1,"messages":[{"index":1,"append":{"text":"king"},"v":"b2"},{"index":2,"message":{"role":"ROLE_USER","text":"next"},"v":"c"}]}"#)
        let merged = try XCTUnwrap(IncrementalRead.merge(held: held, reply: grown, keepingEarlier: false))
        XCTAssertEqual(merged.map(Self.text), ["ask", "Working", "next"])
        XCTAssertEqual(merged.map(\.v), ["a", "b2", "c"])
        guard case let .message(message)? = merged[1].kind else { return XCTFail("not a message") }
        XCTAssertEqual(message.role, .assistant, "an append keeps the rest of the item")
        // Nothing changed: what is held stands.
        let same = try Self.page(#"{"messages_start":0,"messages_from":2,"messages":[]}"#)
        XCTAssertEqual(IncrementalRead.merge(held: held, reply: same, keepingEarlier: false), held)
        // A whole window replaces what is held.
        let whole = try Self.page(#"{"messages_start":0,"messages_from":0,"messages":[{"index":0,"message":{"text":"new"},"v":"z"}]}"#)
        XCTAssertEqual(IncrementalRead.merge(held: held, reply: whole, keepingEarlier: false)?.count, 1)
    }

    func testMergeDropsWhatLeftTheWindowUnlessEarlierPagesAreKept() throws {
        let held = (0..<3).map { Self.item($0, "\($0)", tag: "t\($0)") }
        let slid = try Self.page(#"{"messages_start":1,"messages_from":3,"messages":[{"index":3,"message":{"text":"3"},"v":"t3"}]}"#)
        XCTAssertEqual(IncrementalRead.merge(held: held, reply: slid, keepingEarlier: false)?.map(\.index), [1, 2, 3])
        XCTAssertEqual(IncrementalRead.merge(held: held, reply: slid, keepingEarlier: true)?.map(\.index), [0, 1, 2, 3])
    }

    func testMergeRefusesRepliesThatDoNotContinueWhatIsHeld() throws {
        let held = [Self.item(0, "a", tag: "a")]
        // It claims the phone holds items it does not.
        let gap = try Self.page(#"{"messages_start":0,"messages_from":2,"messages":[]}"#)
        XCTAssertNil(IncrementalRead.merge(held: held, reply: gap, keepingEarlier: false))
        // An append to an item the phone does not hold.
        let stray = try Self.page(#"{"messages_start":0,"messages_from":1,"messages":[{"index":1,"append":{"text":"x"},"v":"b"}]}"#)
        XCTAssertNil(IncrementalRead.merge(held: held, reply: stray, keepingEarlier: false))
        // A window that would begin after its first item sent.
        let backwards = try Self.page(#"{"messages_start":2,"messages_from":1,"messages":[]}"#)
        XCTAssertNil(IncrementalRead.merge(held: held, reply: backwards, keepingEarlier: false))
    }

    func testASnapshotThatDoesNotSayWhereItsWindowStartsIsNotMerged() {
        let held = [Self.item(0, "a", tag: "a")]
        var snapshot = Meerkat_V1_Snapshot()
        snapshot.messagesFrom = 1
        XCTAssertNil(IncrementalRead.merge(held: held, reply: snapshot, keepingEarlier: false))
        snapshot.messagesStart = 0
        XCTAssertEqual(IncrementalRead.merge(held: held, reply: snapshot, keepingEarlier: false), held)
    }

    private static let session = #""session":{"provider":"claude","session_id":"native","kind":"owned","cwd":"/p","status":"running"}"#
    private static func snapshot(_ messages: String, start: Int = 0, from: Int = 0) throws -> JSONValue {
        try value(#"{"epoch":"host-1","capabilities":{},"running":true,"#+session+#","messages_start":\#(start),"messages_from":\#(from),"messages":\#(messages)}"#)
    }

    func testAStreamingReplyIsReadAsTheTextThatFollows() async throws {
        var sent: [JSONValue] = []
        var replies = [
            try Self.snapshot(#"[{"index":0,"role":"user","text":"ask","v":"a"},{"index":1,"role":"assistant","text":"Wor","v":"b"}]"#),
            try Self.snapshot(#"[{"index":1,"append":"king","v":"b2"}]"#, from: 1),
        ]
        let session = try XCTUnwrap(CatalogSession(Self.value("{" + Self.session + "}")["session"]))
        let store = ControlledConversation(session: session, json: { body in
            sent.append(body["since"] ?? .null)
            return replies.removeFirst()
        })
        await store.refresh()
        await store.refresh()
        XCTAssertEqual(sent, [.null, try Self.value(#"{"start":0,"tags":["a","b"],"length":3}"#)])
        XCTAssertEqual(store.messages.map(\.text), ["ask", "Working"])
        XCTAssertEqual(store.messages.map(\.id), [0, 1], "messages keep their place in the session")
        XCTAssertNil(store.error)
    }

    func testAReplyThatDoesNotContinueIsReadWhole() async throws {
        var sent: [JSONValue] = []
        var replies = [
            try Self.snapshot(#"[{"index":0,"role":"user","text":"ask","v":"a"}]"#),
            try Self.snapshot(#"[]"#, from: 3),
            try Self.snapshot(#"[{"index":0,"role":"user","text":"ask","v":"a"},{"index":1,"role":"assistant","text":"done","v":"c"}]"#),
        ]
        let session = try XCTUnwrap(CatalogSession(Self.value("{" + Self.session + "}")["session"]))
        let store = ControlledConversation(session: session, json: { body in
            sent.append(body["since"] ?? .null)
            return replies.removeFirst()
        })
        await store.refresh()
        await store.refresh()
        XCTAssertEqual(sent.map { $0 == .null }, [true, false, true])
        XCTAssertEqual(store.messages.map(\.text), ["ask", "done"])
    }

    func testCatalogBackedSnapshotHasNoControlMessages() async throws {
        var sent: [JSONValue] = []
        let reply = try Self.value(#"{"epoch":"host-1","capabilities":{},"messages_source":"catalog_detail","running":false,"#+Self.session+#","messages":[]}"#)
        let session = try XCTUnwrap(CatalogSession(reply["session"]))
        let store = ControlledConversation(session: session, json: { body in
            sent.append(body["since"] ?? .null)
            return reply
        })
        await store.refresh()
        await store.refresh()
        XCTAssertEqual(sent, [.null, .null])
        XCTAssertTrue(store.messages.isEmpty)
        XCTAssertTrue(store.usesCatalogMessages)
    }

    func testDetailReadsTheNewestPageAgainForWhatChanged() async throws {
        var sent: [Meerkat_V1_Since?] = []
        let summary = #"{"provider":"PROVIDER_CODEX","session_id":"s","cwd":"/tmp","status":"SESSION_STATUS_RUNNING","kind":"SESSION_KIND_OWNED"}"#
        var replies = [
            try Self.page(#"{"session":\#(summary),"messages_start":0,"messages_from":0,"messages":[{"index":0,"message":{"role":"ROLE_USER","text":"ask"},"v":"a"},{"index":1,"message":{"role":"ROLE_ASSISTANT","text":"Wor"},"v":"b"}],"total":2}"#),
            try Self.page(#"{"session":\#(summary),"messages_start":0,"messages_from":1,"messages":[{"index":1,"append":{"text":"king"},"v":"b2"},{"index":2,"message":{"role":"ROLE_USER","text":"next"},"v":"c"}],"total":3}"#),
        ]
        let session = try XCTUnwrap(CatalogSession(CatalogFixture.session(summary)))
        let detail = CatalogConversation(session: session, send: detailSend { request in
            sent.append(request.hasSince ? request.since : nil)
            return replies.removeFirst()
        })
        await detail.synchronize()
        await detail.refreshChanges()
        XCTAssertEqual(sent, [nil, try Meerkat_V1_Since(jsonString: #"{"start":0,"tags":["a","b"],"length":3}"#)])
        XCTAssertEqual(detail.transcript.timeline.items.count, 3)
        XCTAssertEqual(detail.transcript.timeline.items[1].content, .assistant("Working"))
        XCTAssertNil(detail.error)
    }
}
