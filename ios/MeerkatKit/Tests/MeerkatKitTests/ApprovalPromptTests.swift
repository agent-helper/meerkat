import XCTest
@testable import MeerkatKit

final class ApprovalPromptTests: XCTestCase {
    private func pending(kind: String = "approval", content: String = "summary", detail: JSONValue = .null,
                         operations: [String] = ["approve", "reject"]) throws -> SessionPendingRequest {
        try XCTUnwrap(SessionPendingRequest(json: .object(["id": .string("p"), "kind": .string(kind),
            "content": .string(content), "detail": detail, "truncated": .bool(false),
            "operations": .array(operations.map { .string($0) })])))
    }
    private func detail(_ tool: String, _ input: [String: JSONValue]) -> JSONValue {
        .object(["tool": .string(tool), "input": .object(input)])
    }

    func testClaudeCommandShowsCommandAndDescription() throws {
        let prompt = ApprovalPrompt(try pending(content: "Bash\n{\"command\":\"pwd\"}",
            detail: detail("Bash", ["command": .string("touch approval-test.txt"), "description": .string("Create file")])))
        XCTAssertEqual(prompt.title, "允许执行此命令？")
        XCTAssertEqual(prompt.subject, "touch approval-test.txt")
        XCTAssertEqual(prompt.note, "Create file")
        XCTAssertNil(prompt.shell)
        XCTAssertTrue(prompt.code)
    }

    func testCodexRequestsAreNamedForTheToolTheyStandFor() throws {
        let command = ApprovalPrompt(try pending(detail: detail("item/commandExecution/requestApproval",
            ["command": .string("ls -la"), "reason": .string("look"), "cwd": .string("/repo")])))
        XCTAssertEqual(command.title, "允许执行此命令？")
        XCTAssertEqual(command.subject, "ls -la")
        XCTAssertEqual(command.note, "look")
        XCTAssertEqual(command.cwd, "/repo")
        XCTAssertEqual(command.subjectLabel, "命令")
        let change = ApprovalPrompt(try pending(detail: detail("item/fileChange/requestApproval",
            ["grantRoot": .string("/repo/src")])))
        XCTAssertEqual(change.title, "允许修改文件？")
        XCTAssertEqual(change.subject, "/repo/src")
        XCTAssertEqual(change.subjectLabel, "目录")
        // Codex's file changes often name no directory; nothing is made up for them.
        let unnamed = ApprovalPrompt(try pending(detail: detail("item/fileChange/requestApproval",
            ["itemId": .string("i"), "threadId": .string("t")])))
        XCTAssertEqual(unnamed.title, "允许修改文件？")
        XCTAssertNil(unnamed.subject)
    }

    func testCodexFileChangeListsTheFilesTheHostNames() throws {
        let kind = { (type: String, to: JSONValue) in
            JSONValue.object(["type": .string(type), "move_path": to])
        }
        let file = { (path: String, kind: JSONValue) in
            JSONValue.object(["path": .string(path), "kind": kind])
        }
        // The Host names the files from the change's item; they come before the directory.
        let change = ApprovalPrompt(try pending(detail: detail("item/fileChange/requestApproval", [
            "itemId": .string("f"), "grantRoot": .string("/repo"),
            "changes": .array([
                file("/repo/a.rs", kind("update", .null)),
                file("/repo/n.rs", kind("add", .null)),
                file("/repo/x.rs", kind("delete", .null)),
                file("/repo/old.rs", kind("update", .string("/repo/new.rs"))),
            ]),
        ])))
        XCTAssertEqual(change.title, "允许修改文件？")
        XCTAssertEqual(change.subjectLabel, "文件")
        XCTAssertEqual(change.subject, """
            修改 /repo/a.rs
            新增 /repo/n.rs
            删除 /repo/x.rs
            移动 /repo/old.rs → /repo/new.rs
            """)
        XCTAssertTrue(change.code)
    }

    func testCodexShellCommandsShowTheScriptTheShellIsGiven() throws {
        let raw = #"/bin/zsh -lc "git add a.swift && git commit -m 'Improve \"tap\" target'""#
        let prompt = ApprovalPrompt(try pending(detail: detail("item/commandExecution/requestApproval",
            ["command": .string(raw)])))
        XCTAssertEqual(prompt.subject, #"git add a.swift && git commit -m 'Improve "tap" target'"#)
        XCTAssertEqual(prompt.shell, "zsh -lc")
    }

    func testShellScriptsAreReadAsShlexQuotesThem() {
        XCTAssertEqual(ApprovalPrompt.shellScript("bash -lc 'ls -la'")?.script, "ls -la")
        XCTAssertEqual(ApprovalPrompt.shellScript("/bin/sh -c pwd")?.shell, "sh -c")
        // Chunks of each quoting run together, as shlex joins a word that needs both.
        XCTAssertEqual(ApprovalPrompt.shellScript(#"/bin/zsh -lc 'echo '"it's"' $HOME'"#)?.script,
                       "echo it's $HOME")
        XCTAssertEqual(ApprovalPrompt.shellScript(#"zsh -lc "a \\ b \q""#)?.script, #"a \ b \q"#)
        // Left as it is: other programs, more than one word, or anything the shell would expand.
        XCTAssertNil(ApprovalPrompt.shellScript("python3 -c 'print(1)'"))
        XCTAssertNil(ApprovalPrompt.shellScript("bash -lc 'ls' extra"))
        XCTAssertNil(ApprovalPrompt.shellScript(#"bash -lc "echo $HOME""#))
        XCTAssertNil(ApprovalPrompt.shellScript("bash -lc $(rm)"))
        XCTAssertNil(ApprovalPrompt.shellScript("bash -lc 'unclosed"))
        XCTAssertNil(ApprovalPrompt.shellScript("bash -lc ''"))
    }

    func testFileToolsShowTheirPath() throws {
        let prompt = ApprovalPrompt(try pending(detail: detail("Write",
            ["file_path": .string("/repo/a.txt"), "content": .string("hello")])))
        XCTAssertEqual(prompt.title, "允许修改文件？")
        XCTAssertEqual(prompt.subject, "/repo/a.txt")
        XCTAssertTrue(prompt.code)
    }

    func testOtherToolsShowTheirInput() throws {
        let prompt = ApprovalPrompt(try pending(content: "Mystery: something",
            detail: detail("mcp__docs__search", ["flag": .bool(true)])))
        XCTAssertEqual(prompt.title, "允许使用 mcp__docs__search？")
        XCTAssertEqual(prompt.subjectLabel, "参数")
        XCTAssertEqual(prompt.subject, "{\n  \"flag\" : true\n}")
        XCTAssertTrue(prompt.code)
    }

    func testMissingDetailIsReadFromTheContent() throws {
        let prompt = ApprovalPrompt(try pending(content: "item/commandExecution/requestApproval\n{\"command\":\"make all\",\"cwd\":\"/repo\"}"))
        XCTAssertEqual(prompt.title, "允许执行此命令？")
        XCTAssertEqual(prompt.subject, "make all")
        XCTAssertEqual(prompt.cwd, "/repo")
        // Clipped, the content still names its tool, and nothing more.
        let clipped = ApprovalPrompt(try pending(content: "item/commandExecution/requestApproval\n{\"availableDecisions\":[\"acc"))
        XCTAssertEqual(clipped.title, "允许执行此命令？")
        XCTAssertNil(clipped.subject)
        // Text in no form the Host writes shows as it is.
        let plain = ApprovalPrompt(try pending(content: "Bash: make all"))
        XCTAssertEqual(plain.title, "需要你的批准")
        XCTAssertEqual(plain.subject, "Bash: make all")
        XCTAssertFalse(plain.code)
    }

    func testOnlyRequestsWithPhoneOperationsAreActionable() throws {
        XCTAssertTrue(try pending().actionable)
        XCTAssertTrue(try pending(operations: ["reject"]).actionable)
        // Questions are answered on the computer, whatever operations they list.
        XCTAssertFalse(try pending(kind: "question", operations: ["answer", "reject"]).actionable)
        XCTAssertFalse(try pending(kind: "question", operations: []).actionable)
        XCTAssertFalse(try pending(kind: "unknown", operations: ["reject"]).actionable)
    }
}

@MainActor
final class PromptedRequestTests: XCTestCase {
    private func listed(_ id: String, kind: String = "approval", operations: [String] = ["approve", "reject"]) -> JSONValue {
        .object(["id": .string(id), "kind": .string(kind), "content": .string("Bash: pwd"),
                 "operations": .array(operations.map { .string($0) })])
    }
    private func snapshot(_ pending: [JSONValue], results: [JSONValue] = []) -> JSONValue {
        .object(["epoch": .string("e1"), "session": .object(["provider": .string("claude"),
            "session_id": .string("s1"), "kind": .string("owned"), "cwd": .string("/p")]),
            "messages": .array([]), "capabilities": .object(["approve": .bool(true)]),
            "pending": .array(pending), "approval_results": .array(results)])
    }
    private func store(_ snapshot: JSONValue) async -> ControlledConversation {
        let store = ControlledConversation(session: CatalogSession(snapshot["session"])!, json: { _ in snapshot })
        await store.refresh()
        return store
    }

    func testPromptsTheFirstRequestThePhoneCanActOn() async {
        let store = await store(snapshot([listed("info", kind: "question", operations: []), listed("a"), listed("b")]))
        XCTAssertEqual(store.promptedRequest?.id, "a")
        XCTAssertEqual(store.promptedRequestCount, 2)
    }

    func testQuestionsAreNotPrompted() async {
        let store = await store(snapshot([listed("q", kind: "question", operations: ["answer", "reject"]), listed("a")]))
        XCTAssertEqual(store.promptedRequest?.id, "a")
        XCTAssertEqual(store.promptedRequestCount, 1)
    }

    func testFailedDecisionIsPromptedAgain() async {
        let failed = JSONValue.object(["pending_id": .string("a"), "status": .string("failed"), "error": .string("provider_execution_failed")])
        let store = await store(snapshot([listed("a")], results: [failed]))
        XCTAssertEqual(store.promptedRequest?.id, "a")
    }
}
