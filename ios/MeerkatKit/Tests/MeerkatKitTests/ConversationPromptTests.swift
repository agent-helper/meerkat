import XCTest
@testable import MeerkatKit

// Same cases as desktop's `agent_history::pasted` and `agent_history::image_refs` tests.
final class ConversationPromptTests: XCTestCase {
    func testPastesSplitFromWhatWasTypedAroundThem() {
        let text = "这是 flow 配置\n\n\n<pasted_content id=\"85c2\">\nsources:\n  my_repo:\n    type: github\n</pasted_content id=\"85c2\">\n看下"
        XCTAssertEqual(ConversationPrompt.parts(text), [
            .typed("这是 flow 配置"),
            .pasted("sources:\n  my_repo:\n    type: github"),
            .typed("看下"),
        ])
    }

    func testSeveralPastesAndABareClosingTag() {
        let text = "\n\n<pasted_content id=\"a\">\none\n</pasted_content id=\"a\">\n<pasted_content>\ntwo\n</pasted_content>\n"
        XCTAssertEqual(ConversationPrompt.parts(text), [.pasted("one"), .pasted("two")])
    }

    func testTextWithoutAClosedPasteIsAllTyped() {
        for text in [
            "mentions <pasted_content> in passing",
            "<pasted_content id=\"a\">\nnever closed",
            "<pasted_contents>\nx\n</pasted_contents>",
        ] {
            XCTAssertEqual(ConversationPrompt.parts(text), [.typed(text)])
        }
    }

    func testPastesFoldPastTheCLIThreshold() {
        XCTAssertFalse(ConversationPrompt.folds("a\nb\nc"))
        XCTAssertTrue(ConversationPrompt.folds("a\nb\nc\nd"))
        XCTAssertFalse(ConversationPrompt.folds(String(repeating: "中", count: 800)))
        XCTAssertTrue(ConversationPrompt.folds(String(repeating: "中", count: 801)))
    }

    func testPlaceholdersAreFoundWithTheirNumbers() {
        let text = "compare [Image #12] with [Image #3], not [Image #x] or [Image #4"
        let found = ConversationPrompt.imageReferences(in: text)
        XCTAssertEqual(found.map { String(text[$0.range]) }, ["[Image #12]", "[Image #3]"])
        XCTAssertEqual(found.map(\.number), [12, 3])
        XCTAssertEqual(ConversationPrompt.imageNumbers(in: "[Image #4] [Image #2] [Image #4]"), [2, 4])
    }

    func testPlaceholdersAtTheEndsAreTrimmedAndThoseInsideKept() {
        XCTAssertEqual(ConversationPrompt.trimmingImages("[Image #3] 这个数据格式"), "这个数据格式")
        XCTAssertEqual(ConversationPrompt.trimmingImages("\n[Image #1][Image #2]\nlook [Image #1] here\n[Image #3] "),
                       "look [Image #1] here")
        XCTAssertEqual(ConversationPrompt.trimmingImages("[Image #1]\n\n"), "")
        XCTAssertEqual(ConversationPrompt.trimmingImages("plain"), "plain")
    }
}
