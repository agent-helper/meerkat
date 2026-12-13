import XCTest
@testable import MeerkatKit

final class ConversationPresentationTests: XCTestCase {
    func testActivityClockText() {
        XCTAssertEqual(ActivityClock.text(0), "0s")
        XCTAssertEqual(ActivityClock.text(59.9), "59s")
        XCTAssertEqual(ActivityClock.text(60), "1m 00s")
        XCTAssertEqual(ActivityClock.text(3599), "59m 59s")
        XCTAssertEqual(ActivityClock.text(3720), "1h 02m")
    }

    // Opened mid-turn, the duration is from when the Host says the turn began.
    func testElapsedCountsFromHostStartNotFromNow() {
        let now = Date(timeIntervalSince1970: 1_761_350_400)
        XCTAssertEqual(ActivityClock.elapsed(since: now.addingTimeInterval(-95), now: now, hostOffset: 0), 95)
    }

    func testElapsedCorrectsForHostClockOffset() {
        let now = Date(timeIntervalSince1970: 1_761_350_400)
        XCTAssertEqual(ActivityClock.elapsed(since: now.addingTimeInterval(-310), now: now, hostOffset: -300), 10)
        XCTAssertEqual(ActivityClock.elapsed(since: now, now: now, hostOffset: -5), 0)
    }

    func testRunningTitleChangesWithTime() {
        XCTAssertEqual(ConversationActivity.running.title(elapsed: nil, waitingForApproval: false), "正在思考")
        XCTAssertEqual(ConversationActivity.running.title(elapsed: 29, waitingForApproval: false), "正在思考")
        XCTAssertEqual(ConversationActivity.running.title(elapsed: 30, waitingForApproval: false), "仍在思考")
        XCTAssertEqual(ConversationActivity.running.title(elapsed: 120, waitingForApproval: false), "耗时较长 · 任务在主机上继续运行")
        XCTAssertEqual(ConversationActivity.waiting.title(elapsed: 600, waitingForApproval: true), "等待审批")
        XCTAssertEqual(ConversationActivity.waiting.title(elapsed: nil, waitingForApproval: false), "等待处理")
        XCTAssertEqual(ConversationActivity.stopping.title(elapsed: nil, waitingForApproval: false), "正在停止")
        XCTAssertNil(ConversationActivity.idle.title(elapsed: nil, waitingForApproval: false))
    }

    // Splitting every source line into a paragraph breaks natural paragraph/list spacing.
    func testMarkdownGroupsParagraphsAndPreservesListStructure() {
        XCTAssertEqual(ConversationMarkdownDocument("# 标题\n\n第一行\n第二行\n\n- **重点**\n  - 子项\n1. 下一步\n\n> 引用\n> 继续\n\n---").blocks, [
            .heading("标题", level: 1), .paragraph("第一行\n第二行"),
            .listItem("**重点**", marker: "•", depth: 0), .listItem("子项", marker: "•", depth: 1),
            .listItem("下一步", marker: "1.", depth: 0), .quote([.paragraph("引用\n继续")], callout: nil), .divider
        ])
    }

    // Inline backticks and shorter fences in a longer fenced example must stay literal.
    func testLongerFencesKeepEmbeddedFencesAndInlineBackticks() {
        XCTAssertEqual(ConversationMarkdownDocument("Use `x` and ``` inline.\n\n````markdown\n```swift\nlet x = 1\n```\n````\nDone").blocks, [
            .paragraph("Use `x` and ``` inline."),
            .code("```swift\nlet x = 1\n```", language: "markdown"), .paragraph("Done")
        ])
    }

    func testStreamingUnclosedFenceNeverDropsFirstCodeLine() {
        XCTAssertEqual(ConversationMarkdownDocument("```swift\nlet emoji = \"🐾\"\n  print(emoji)").blocks,
                       [.code("let emoji = \"🐾\"\n  print(emoji)", language: "swift")])
        XCTAssertEqual(ConversationMarkdownDocument("```swift").blocks, [.code("", language: "swift")])
        XCTAssertEqual(ConversationMarkdownDocument("~~~\r\n  one\r\n\r\n  two\r\n~~~").blocks,
                       [.code("  one\n\n  two", language: "")])
    }

    func testSyntaxKeepsSourceAndDoesNotColorKeywordsInsideStringsOrComments() {
        let source = "let greeting = \"if 🐾 \\\"hi\\\"\" // return 42\nprint(greeting)"
        let tokens = CodeSyntax.tokens(source, language: "swift")
        XCTAssertEqual(tokens.map(\.text).joined(), source)
        XCTAssertEqual(tokens.filter { $0.kind == .keyword }.map(\.text), ["let"])
        XCTAssertEqual(tokens.filter { $0.kind == .comment }.map(\.text), ["// return 42"])
        XCTAssertEqual(tokens.filter { $0.kind == .string }.map(\.text), ["\"if 🐾 \\\"hi\\\"\""])
    }

    func testSyntaxLanguageAliasesAndUnknownLanguageFallback() {
        let js = CodeSyntax.tokens("const gift = 12; // if", language: "JS")
        XCTAssertEqual(js.filter { $0.kind == .keyword }.map(\.text), ["const"])
        XCTAssertEqual(js.filter { $0.kind == .number }.map(\.text), ["12"])
        let python = CodeSyntax.tokens("def gift():\n    return 'class' # if", language: "py")
        XCTAssertEqual(python.filter { $0.kind == .keyword }.map(\.text), ["def", "return"])
        let source = "custom 🐾 <tag> 123\n\tunchanged"
        XCTAssertEqual(CodeSyntax.tokens(source, language: "unknown"), [.init(text: source, kind: .plain)])
    }

    func testMultilineAndIncompleteStringsOwnTheirContents() {
        let source = "/* let 1\nreturn */\nlet text = \"unterminated if 4"
        let tokens = CodeSyntax.tokens(source, language: "swift")
        XCTAssertEqual(tokens.map(\.text).joined(), source)
        XCTAssertEqual(tokens.filter { $0.kind == .keyword }.map(\.text), ["let"])
        XCTAssertEqual(tokens.filter { $0.kind == .number }.count, 0)
    }

    func testSubmittingInputDoesNotMasqueradeAsAnUnconfirmedPreviousOperation() {
        XCTAssertEqual(ConversationActivity(inputState: .running, running: true, connected: true,
                                            operation: "enqueue", hasUnconfirmedMutation: true), .running)
    }

    func testActivityPrioritizesOfflineUncertainAndPendingStatesOverRunning() {
        XCTAssertEqual(ConversationActivity(inputState: .running, running: true, connected: false), .offline)
        XCTAssertEqual(ConversationActivity(inputState: .unavailable, running: true, connected: true), .unknown)
        XCTAssertEqual(ConversationActivity(inputState: .needsInput, running: true, connected: true), .waiting)
        XCTAssertEqual(ConversationActivity(inputState: .running, running: true, connected: true, operation: "interrupt"), .stopping)
        XCTAssertEqual(ConversationActivity(inputState: .running, running: true, connected: true, hasUnconfirmedMutation: true), .unknown)
        XCTAssertEqual(ConversationActivity(inputState: .queueAvailable, running: true, connected: true), .running)
        XCTAssertEqual(ConversationActivity(inputState: .ready, running: false, connected: true), .idle)
        XCTAssertEqual(ConversationActivity(inputState: .checking, running: false, connected: true), .checking)
        XCTAssertEqual(ConversationActivity(inputState: .readOnlyRunning, running: false, connected: true), .running)
    }

    // A terminal session whose turn ended while a Bash run in the background or a Monitor goes on.
    func testABackgroundCommandShowsOnlyOnceNoTurnRunsOrWaits() {
        XCTAssertEqual(ConversationActivity(inputState: .readOnly, running: false, connected: true, background: true), .background)
        XCTAssertEqual(ConversationActivity(inputState: .readOnlyRunning, running: false, connected: true, background: true), .running)
        XCTAssertEqual(ConversationActivity(inputState: .needsInput, running: false, connected: true, background: true), .waiting)
        XCTAssertEqual(ConversationActivity(inputState: .readOnly, running: false, connected: false, background: true), .offline)
        XCTAssertEqual(ConversationActivity.background.title(elapsed: nil, waitingForApproval: false), "后台命令运行中")
    }

    // The list shows it as active; its status, which Fork goes by, stays the turn's.
    func testAListedSessionWithABackgroundCommandIsActiveButNotRunning() throws {
        var listed = Meerkat_V1_Session()
        listed.provider = .claude; listed.sessionID = "s"; listed.cwd = "/a"; listed.status = .done
        XCTAssertFalse(try XCTUnwrap(CatalogSession(listed)).isActive)
        listed.states.background = true
        let session = try XCTUnwrap(CatalogSession(listed))
        XCTAssertTrue(session.isActive)
        XCTAssertEqual(session.status, "done")
        // A cached session saved before the field was added still reads.
        var cached = try JSONSerialization.jsonObject(with: JSONEncoder().encode(session)) as! [String: Any]
        cached["background"] = nil
        let old = try JSONDecoder().decode(CatalogSession.self, from: JSONSerialization.data(withJSONObject: cached))
        XCTAssertFalse(old.isActive)
    }
}

extension ConversationPresentationTests {
    func testReplyActionsBelongToCompletedTurnAndIncludeItsWholeText() throws {
        let rows = try JSONDecoder().decode([JSONValue].self, from: Data(#"[{"index":0,"role":"user","text":"go"},{"index":1,"role":"assistant","text":"Checking"},{"index":2,"role":"activity"},{"index":3,"role":"assistant","text":"Done","turn_end":true,"duration_ms":5517},{"index":4,"role":"user","text":"next"},{"index":5,"role":"assistant","text":"Working"}]"#.utf8))
        let actions = ConversationReplyTurn.collect(rows.map(ControlJSON.item))
        XCTAssertNil(actions[1])
        XCTAssertEqual(actions[3]?.text, "Checking\n\nDone")
        XCTAssertEqual(actions[3]?.durationText, "5s")
        XCTAssertNil(actions[5])
    }

    func testReplyActionsUseOldHostForkBoundaryAndDoNotIncludeWarnings() throws {
        let rows = try JSONDecoder().decode([JSONValue].self, from: Data(#"[{"index":0,"role":"assistant","text":"Done","fork_id":"t"},{"index":1,"role":"assistant","text":"warning","notice":{"kind":"warning"}}]"#.utf8))
        let actions = ConversationReplyTurn.collect(rows.map(ControlJSON.item))
        XCTAssertEqual(actions[0]?.text, "Done")
        XCTAssertNil(actions[1])
    }
}

extension ConversationPresentationTests {
    func testSteeringPreservesEarlierReplyAndExplicitFalseOverridesFork() throws {
        let rows = try JSONDecoder().decode([JSONValue].self, from: Data(#"[{"index":0,"role":"assistant","text":"Checking","turn_start":true,"turn_end":false,"fork_id":"t"},{"index":1,"role":"user","text":"also check this","turn_start":false},{"index":2,"role":"assistant","text":"Done","turn_start":false,"turn_end":true}]"#.utf8))
        let actions = ConversationReplyTurn.collect(rows.map(ControlJSON.item))
        XCTAssertNil(actions[0])
        XCTAssertEqual(actions[2]?.text, "Checking\n\nDone")
    }
}
