import XCTest
import Foundation
@testable import MeerkatKit

final class ToolActivityTests: XCTestCase {
    func testParsesFilesAndCommandsFromTheWireFormat() throws {
        let activity = try XCTUnwrap(ToolActivity(Self.value(#"""
        {"steps":[
          {"summary":"已编辑 /abs/new.swift","file":{"path":"/abs/new.swift","change":"CHANGE_EDIT","added":1,"removed":1,
           "hunks":[{"old_start":54,"new_start":54,"lines":[" ctx","+new","-old"]}],"truncated":false}},
          {"summary":"swift test","command":{"command":"swift test","description":"Run marker tests","failed":false}}]}
        """#)))
        XCTAssertEqual(activity.steps.count, 2)
        guard case let .file(file) = activity.steps[0], case let .command(command) = activity.steps[1] else {
            return XCTFail("unexpected step kinds")
        }
        XCTAssertEqual(file.path, "/abs/new.swift")
        XCTAssertNil(file.from)
        XCTAssertEqual(file.change, .edit)
        XCTAssertEqual(file.language, "swift")
        XCTAssertEqual(file.lineCount, 3)
        XCTAssertFalse(file.truncated)
        XCTAssertEqual(file.hunks.first?.oldStart, 54)
        XCTAssertEqual(file.hunks.first?.newStart, 54)
        let rows = try XCTUnwrap(file.hunks.first?.rows)
        XCTAssertEqual(rows.map(\.kind), [.context, .added, .removed])
        XCTAssertEqual(rows.map(\.number), [54, 55, 55])
        XCTAssertEqual(rows.map(\.text), ["ctx", "new", "old"])
        XCTAssertEqual(command, .init(command: "swift test", description: "Run marker tests", failed: false))

        XCTAssertNil(ToolActivity(try Self.value(#"{"steps":[]}"#)))
        // A step with nothing to show, not even a summary.
        XCTAssertNil(ToolActivity(try Self.value(#"{"steps":[{}]}"#)))
    }

    func testUnknownStepKindShowsSummary() throws {
        // A kind this build does not know arrives as a step with only its summary.
        let activity = try XCTUnwrap(ToolActivity(Self.value(#"{"steps":[{"summary":"x"}]}"#)))
        XCTAssertEqual(activity.steps, [.other("x")])
        XCTAssertEqual(activity.summary, "x")
        // So does a generic tool call, and a file change of a kind this build does not know.
        let more = try XCTUnwrap(ToolActivity(Self.value(#"""
        {"steps":[{"summary":"lookup","tool":{"name":"lookup","input":"q"}},
          {"summary":"已移动 a","file":{"path":"a","change":9}},
          {"summary":"ls","command":{"command":"ls"}}]}
        """#)))
        XCTAssertEqual(more.steps, [.other("lookup"), .other("已移动 a"), .command(.init(command: "ls", description: nil, failed: false))])
        XCTAssertEqual(more.summary, "运行了 1 条命令，lookup 等 2 项")
    }

    func testNoNewlineMarkerIsNotARow() throws {
        let activity = try XCTUnwrap(ToolActivity(Self.value(#"""
        {"steps":[{"summary":"已编辑 /a.txt","file":{"path":"/a.txt","change":"CHANGE_EDIT","added":1,"removed":1,
         "hunks":[{"old_start":1,"new_start":1,"lines":[" a","-b","\\ No newline at end of file","+c"," d"]}]}}]}
        """#)))
        guard case let .file(file) = activity.steps[0] else { return XCTFail("not a file") }
        let rows = try XCTUnwrap(file.hunks.first?.rows)
        XCTAssertEqual(rows.map(\.kind), [.context, .removed, .added, .context])
        XCTAssertEqual(rows.map(\.number), [1, 2, 2, 3])
        XCTAssertEqual(rows.map(\.text), ["a", "b", "c", "d"])
    }

    func testSummaryCountsDistinctFilesByFirstChangeAndAllCommands() throws {
        let files = [("CREATE", "/p/a", 3, 0), ("EDIT", "/p/a", 2, 1), ("EDIT", "/p/b", 4, 5), ("DELETE", "/p/c", 0, 7)]
            .map { #"{"summary":"\#($1)","file":{"path":"\#($1)","change":"CHANGE_\#($0)","added":\#($2),"removed":\#($3)}}"# }
        let commands = [#"{"summary":"a","command":{"command":"a"}}"#, #"{"summary":"b","command":{"command":"b","failed":true}}"#]
        let activity = try XCTUnwrap(ToolActivity(Self.value(
            #"{"steps":[\#((files + commands).joined(separator: ","))]}"#)))
        XCTAssertEqual(activity.summary, "已创建 1 个文件，已编辑 1 个文件，已删除 1 个文件，运行了 2 条命令")
        XCTAssertEqual(activity.added, 9)
        XCTAssertEqual(activity.removed, 13)

        let only = try XCTUnwrap(ToolActivity(Self.value(#"{"steps":[\#(commands.joined(separator: ","))]}"#)))
        XCTAssertEqual(only.summary, "运行了 2 条命令")
    }

    func testLocationIsRelativeOnlyInsideTheWorkspace() {
        func location(_ path: String, _ workspace: String) -> (name: String, directory: String) {
            ToolActivity.FileChange(path: path, from: nil, change: .edit, added: 0, removed: 0, hunks: [], truncated: false)
                .location(workspace: workspace)
        }
        XCTAssertTrue(location("/w/p/Sources/A.swift", "/w/p") == ("A.swift", "Sources"))
        XCTAssertTrue(location("/w/p/A.swift", "/w/p") == ("A.swift", ""))
        XCTAssertTrue(location("/other/B.swift", "/w/p") == ("B.swift", "/other"))
        XCTAssertTrue(location("/w/p/Sources/A.swift", "未提供工作目录") == ("A.swift", "/w/p/Sources"))
        XCTAssertTrue(location("/w/project/X", "/w/p") == ("X", "/w/project"))
    }

    private static func value(_ text: String) throws -> Meerkat_V1_Activity {
        try Meerkat_V1_Activity(jsonString: text)
    }
}
