import XCTest
@testable import MeerkatKit

final class ConversationAnnotationTests: XCTestCase {
    func testDirectivesBecomeLabelsKeepingTheirStyle() {
        var text = InlineMarkdown.parse(#"**:codex-annotation{index="1"} 结论** 见 :codex-annotation{index="12"}，`:codex-annotation{index="2"}` 原样"#)
        let labels = ConversationAnnotation.label(in: &text)
        XCTAssertEqual(String(text.characters), "注释 1 结论 见 注释 12，:codex-annotation{index=\"2\"} 原样")
        XCTAssertEqual(labels.map { String(text[$0].characters) }, ["注释 1", "注释 12"])
        // The label keeps the bold the directive was in.
        XCTAssertEqual(text[labels[0]].runs.first?.inlinePresentationIntent, .stronglyEmphasized)
    }

    func testIndicesCodexWouldNotWriteStayAsWritten() {
        for source in [#":codex-annotation{index="0"}"#, #":codex-annotation{index="01"}"#,
                       #":codex-annotation{index="x"}"#, #":codex-annotation{index="1" more}"#] {
            var text = AttributedString(source)
            XCTAssertTrue(ConversationAnnotation.label(in: &text).isEmpty, source)
            XCTAssertEqual(String(text.characters), source)
        }
        var bare = AttributedString(":codex-annotation{index=3}")
        XCTAssertEqual(ConversationAnnotation.label(in: &bare).count, 1)
        XCTAssertEqual(String(bare.characters), "注释 3")
    }

    @MainActor func testCatalogUserMessageCarriesItsAnnotations() async throws {
        let session = try XCTUnwrap(CatalogSession(JSONDecoder().decode(JSONValue.self, from: Data(
            #"{"provider":"codex","session_id":"s","title":"task","cwd":"/tmp","status":"idle","kind":"owned"}"#.utf8))))
        let detail = CatalogConversation(session: session, send: detailSend { _ in
            try CatalogFixture.detail(#"{"messages":[{"index":0,"message":{"role":"ROLE_USER","text":"这是什么？","annotations":[{"text":"--bin"},{"text":"host","comment":"为何"}]}},{"index":1,"message":{"role":"ROLE_ASSISTANT","text":"答"}}],"total":2}"#)
        })
        await detail.synchronize()
        let items = detail.transcript.timeline.items
        XCTAssertEqual(items[0].content, .user("这是什么？", []))
        XCTAssertEqual(items[0].annotations, [.init(text: "--bin"), .init(text: "host", comment: "为何")])
        XCTAssertEqual(items[1].annotations, [])
    }
}
