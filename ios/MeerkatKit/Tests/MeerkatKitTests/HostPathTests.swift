import XCTest
@testable import MeerkatKit

final class HostPathTests: XCTestCase {
    func testRemotePathLabelsSupportBothHostPlatforms() {
        for (path, name) in [
            (#"D:\Projects\meerkat-desktop"#, "meerkat-desktop"),
            (#"D:\Projects\中文项目\"#, "中文项目"),
            (#"\\server\share\project\"#, "project"),
            (#"D:\Projects/mixed\project/"#, "project"),
            ("/Users/lee/Projects/meerkat-desktop/", "meerkat-desktop"),
            ("relative-project", "relative-project")
        ] {
            XCTAssertEqual(HostPath.lastComponent(of: path), name, path)
        }
        XCTAssertNil(HostPath.lastComponent(of: ""))
        XCTAssertNil(HostPath.lastComponent(of: "/"))
    }

    func testWindowsSessionFallbackKeepsOriginalWorkspaceAndIdentity() throws {
        let path = #"D:\Projects\meerkat-desktop"#
        let value = JSONValue.object([
            "provider": .string("codex"), "session_id": .string("native-id"),
            "title": .string(""), "cwd": .string(path)
        ])
        let session = try XCTUnwrap(CatalogSession(value))
        XCTAssertEqual(session.title, "meerkat-desktop")
        XCTAssertEqual(session.workspace, path)
        XCTAssertEqual(session.id, "codex:native-id")
    }

    func testExplicitSessionTitleIsPreserved() throws {
        let session = try XCTUnwrap(CatalogSession(.object([
            "provider": .string("claude"), "session_id": .string("s"),
            "title": .string("实际会话标题"), "cwd": .string(#"D:\Projects\project"#)
        ])))
        XCTAssertEqual(session.title, "实际会话标题")
    }
}
