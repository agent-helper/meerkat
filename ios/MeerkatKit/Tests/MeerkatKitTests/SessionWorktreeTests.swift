import XCTest
@testable import MeerkatKit

@MainActor
final class SessionWorktreeTests: XCTestCase {
    func testWorktreeDecodesEachState() {
        let creating = SessionWorktree(ControlJSON.worktree(.object(["state": .string("creating"), "branch": .string("meerkat/ab12"), "path": .null, "error": .null])))
        XCTAssertEqual(creating?.state, .creating)
        XCTAssertNil(creating?.path)
        XCTAssertNil(creating?.error)

        let ready = SessionWorktree(ControlJSON.worktree(.object(["state": .string("ready"), "branch": .string("meerkat/ab12"), "path": .string("/w/ab12/p"), "error": .null])))
        XCTAssertEqual(ready?.state, .ready)
        XCTAssertEqual(ready?.branch, "meerkat/ab12")
        XCTAssertEqual(ready?.path, "/w/ab12/p")

        let failed = SessionWorktree(ControlJSON.worktree(.object(["state": .string("failed"), "branch": .null, "path": .null,
            "error": .object(["code": .string("worktree_failed"), "message": .string("boom")])])))
        XCTAssertEqual(failed?.state, .failed)
        XCTAssertEqual(failed?.error?.code, "worktree_failed")
        XCTAssertEqual(failed?.error?.text, "无法创建 worktree。\nboom")

        XCTAssertNil(SessionWorktree(Meerkat_V1_Worktree()))
        XCTAssertNil(SessionWorktree(ControlJSON.worktree(.object(["state": .string("weird")]))))
    }

    func testComposerChoiceReadsGit() {
        let options = ControlFixture.options(projects: [("a", "A", true), ("b", "B", false)], agents: [("codex", "Codex")])
        XCTAssertEqual(options.projects.map { ComposerChoice($0).git }, [true, false])
        XCTAssertEqual(ComposerChoice(options.agents[0])?.git, false)
    }

    func testANewSessionAsksForAWorktreeOnlyInAGitProject() async {
        var created: [String: JSONValue]?
        let composer = SessionComposer(send: ControlJSON.send({ body in
            created = body
            return .object(["session": .object(["provider": .string("codex"), "session_id": .string("new"),
                "kind": .string("owned"), "cwd": .string("/repo")])])
        }, others: optionsSend {
            ControlFixture.options(projects: [("/repo", "/repo", true), ("/plain", "/plain", false)], agents: [("codex", "codex")])
        }))
        await composer.loadOptions()
        composer.project = "/repo"
        composer.worktree = true
        composer.text = "hi"
        _ = await composer.submit()
        XCTAssertEqual(created?["worktree"], .bool(true))

        composer.project = "/plain"
        XCTAssertFalse(composer.worktree)
        composer.text = "again"
        _ = await composer.submit()
        XCTAssertNil(created?["worktree"])
    }
}
