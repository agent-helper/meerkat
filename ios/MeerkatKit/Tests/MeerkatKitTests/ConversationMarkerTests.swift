import XCTest
@testable import MeerkatKit

final class ConversationMarkerTests: XCTestCase {
    func testMarkersReadAsDesktopChips() {
        XCTAssertEqual(ConversationMarker.command(name: "/clear", args: "").label, "/clear")
        XCTAssertEqual(ConversationMarker.command(name: "!", args: "git status").label, "! git status")
        XCTAssertEqual(ConversationMarker.interrupted.label, "已中断")
        XCTAssertEqual(ConversationMarker.task("").label, "后台任务")
        XCTAssertEqual(ConversationMarker.task("Build finished").label, "后台任务 · Build finished")
        XCTAssertEqual(ConversationMarker.output("Total cost: $0.12").label, "Total cost: $0.12")
        XCTAssertTrue(ConversationMarker.command(name: "/clear", args: "").monospaced)
        XCTAssertFalse(ConversationMarker.interrupted.monospaced)
    }

    func testNoticesReadFromProtobuf() throws {
        func notice(_ json: String) throws -> Meerkat_V1_Notice { try Meerkat_V1_Notice(jsonString: json) }
        XCTAssertEqual(ConversationMarker(try notice(#"{"command":{"name":"/clear","args":""}}"#)), .command(name: "/clear", args: ""))
        XCTAssertEqual(ConversationMarker(try notice(#"{"task":{"summary":"Build finished"}}"#)), .task("Build finished"))
        XCTAssertEqual(ConversationMarker(try notice(#"{"output":{}}"#)), .output(""))
        XCTAssertEqual(ConversationMarker(try notice(#"{"interrupted":{}}"#)), .interrupted)
        // Desktop's list of sessions started in Claude Desktop reads as the task phones are sent.
        let sessions = #"{"sessions":{"reports":[{"title":"修复登录","branch":"fix"},{"title":"Docs"}]}}"#
        XCTAssertEqual(ConversationMarker(try notice(sessions)), .task("修复登录、Docs"))
        // A kind this build does not know, or a reply's warning, is no chip: the text shows as it is.
        XCTAssertNil(ConversationMarker(Meerkat_V1_Notice()))
        XCTAssertNil(ConversationMarker(try notice(#"{"warning":{}}"#)))
    }
}
