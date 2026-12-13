import XCTest
@testable import MeerkatKit

final class ConversationTests: XCTestCase {
    func testManualScrollToBottomResumesFollowingAndClearsUnread() {
        var position = ConversationReadingPosition()
        position.readHistory()
        position.contentChanged()
        position.viewportChanged(bottom: 720, height: 600)
        XCTAssertFalse(position.followsLatest)
        XCTAssertTrue(position.hasUnreadOutput)
        position.viewportChanged(bottom: 601, height: 600)
        XCTAssertTrue(position.followsLatest)
        XCTAssertFalse(position.hasUnreadOutput)
    }

    func testInvalidGeometryDoesNotResumeFollowing() {
        var position = ConversationReadingPosition()
        position.readHistory()
        position.viewportChanged(bottom: 0, height: 600)
        position.viewportChanged(bottom: -20, height: 600)
        position.viewportChanged(bottom: 1, height: 0)
        XCTAssertFalse(position.followsLatest)
    }

    func testOutputDoesNotResumeFollowingWhileReadingHistory() {
        var position = ConversationReadingPosition()
        XCTAssertTrue(position.followsLatest)
        position.contentChanged()
        XCTAssertFalse(position.hasUnreadOutput)
        position.readHistory()
        position.contentChanged()
        position.contentChanged()
        XCTAssertFalse(position.followsLatest)
        XCTAssertTrue(position.hasUnreadOutput)
        position.reachLatest()
        XCTAssertTrue(position.followsLatest)
        XCTAssertFalse(position.hasUnreadOutput)
    }

    func testFollowUpRequestInTheSameUpdateKeepsTheAnimation() {
        var request = TranscriptBottomRequest()
        let handled = request
        request.request(animated: true)
        request.request()
        XCTAssertTrue(request.animates(since: handled))
    }

    func testLaterRequestDoesNotRepeatTheAnimation() {
        var request = TranscriptBottomRequest()
        request.request(animated: true)
        let handled = request
        request.request()
        XCTAssertNotEqual(request, handled)
        XCTAssertFalse(request.animates(since: handled))
    }

    func testStatusBarScrollLeavesTheBottom() {
        // Measured on iOS 27: the first frame of a status bar tap, which reports no scroll phase.
        let bottom = TranscriptViewport(top: 3528.67, height: 635, contentHeight: 4163.67)
        XCTAssertTrue(TranscriptViewport(top: 3431.67, height: 635, contentHeight: 4163.67).scrolledUp(from: bottom))
    }

    func testLayoutChangesDoNotLeaveTheBottom() {
        let bottom = TranscriptViewport(top: 3528.67, height: 635, contentHeight: 4163.67)
        // Output grew, or the scroll view pinned it again.
        XCTAssertFalse(TranscriptViewport(top: 3528.67, height: 635, contentHeight: 4400).scrolledUp(from: bottom))
        XCTAssertFalse(TranscriptViewport(top: 3765, height: 635, contentHeight: 4400)
            .scrolledUp(from: TranscriptViewport(top: 3528.67, height: 635, contentHeight: 4400)))
        // Content shrank, or the keyboard left, and the offset came back to the new bottom.
        XCTAssertFalse(TranscriptViewport(top: 3365, height: 635, contentHeight: 4000).scrolledUp(from: bottom))
        XCTAssertFalse(TranscriptViewport(top: 3528.67, height: 635, contentHeight: 4163.67)
            .scrolledUp(from: TranscriptViewport(top: 3671, height: 635, contentHeight: 4163.67)))
        XCTAssertFalse(TranscriptViewport(top: 3386, height: 777, contentHeight: 4163.67).scrolledUp(from: bottom))
    }

    func testComposerPreservesDraftWhileBusyOrDisconnected() {
        XCTAssertFalse(ComposerAvailability(text: " \n", connected: true, running: false).canSend)
        XCTAssertFalse(ComposerAvailability(text: "继续", connected: false, running: false).canSend)
        let busy = ComposerAvailability(text: "继续", connected: true, running: true)
        XCTAssertFalse(busy.canSend)
        XCTAssertTrue(busy.canStop)
        XCTAssertFalse(ComposerAvailability(text: "继续", connected: false, running: true).canStop)
        XCTAssertTrue(ComposerAvailability(text: "继续", connected: true, running: false).canSend)
    }

    func testStreamingUpdatesKeepIdentityAndDoNotDuplicateRows() {
        var timeline = ConversationTimeline()
        let id = UUID()
        timeline.upsert(.init(id: id, content: .assistant("你")))
        timeline.upsert(.init(id: id, content: .assistant("你好")))
        XCTAssertEqual(timeline.items.count, 1)
        XCTAssertEqual(timeline.items.first?.id, id)
        XCTAssertEqual(timeline.items.first?.content, .assistant("你好"))
    }

    func testApprovalCannotBeSubmittedTwiceOrAfterTerminalResolution() {
        var timeline = ConversationTimeline()
        let tool = ConversationTool(name: "Bash", summary: "运行测试", input: "swift test", state: .needsApproval)
        let id = UUID()
        timeline.upsert(.init(id: id, content: .tool(tool)))
        XCTAssertTrue(timeline.decideApproval(id: id, allow: true))
        XCTAssertFalse(timeline.decideApproval(id: id, allow: false))
        guard case let .tool(updated) = timeline.items.first?.content else { return XCTFail("Missing tool") }
        // Permission granted is not evidence of execution.
        XCTAssertEqual(updated.state, .approved)
        var resolved = tool
        resolved.state = .resolvedElsewhere
        timeline.upsert(.init(id: id, content: .tool(resolved)))
        XCTAssertFalse(timeline.decideApproval(id: id, allow: true))
    }

    func testDenialAndMissingApprovalDoNotExecuteTool() {
        var timeline = ConversationTimeline()
        XCTAssertFalse(timeline.decideApproval(id: UUID(), allow: true))
        let id = UUID()
        timeline.upsert(.init(id: id, content: .tool(.init(name: "Bash", summary: "命令", input: "pwd", state: .needsApproval))))
        XCTAssertTrue(timeline.decideApproval(id: id, allow: false))
        guard case let .tool(tool) = timeline.items.first?.content else { return XCTFail("Missing tool") }
        XCTAssertEqual(tool.state, .denied)
    }
}

final class PullRefreshTests: XCTestCase {
    func testReleaseResetsDistanceAndOnlyTriggersOnce() {
        var pull = PullRefreshState()
        pull.beginDrag()
        pull.update(offset: 90)
        XCTAssertTrue(pull.ready)
        XCTAssertTrue(pull.release())
        XCTAssertEqual(pull.distance, 0)
        XCTAssertFalse(pull.ready)
        XCTAssertFalse(pull.release())
    }
    func testOrdinaryScrollingAndShortPullDoNotRefresh() {
        var pull = PullRefreshState()
        pull.beginDrag()
        pull.update(offset: -300)
        XCTAssertFalse(pull.release())
        pull.beginDrag()
        pull.update(offset: 30)
        XCTAssertFalse(pull.release())
        XCTAssertEqual(pull.distance, 0)
    }
    func testProgrammaticBounceAndReturningBelowThresholdDoNotRefresh() {
        var pull = PullRefreshState()
        pull.update(offset: 100)
        XCTAssertFalse(pull.ready)
        XCTAssertFalse(pull.release())
        pull.beginDrag()
        pull.update(offset: 100)
        pull.update(offset: 20)
        XCTAssertFalse(pull.release())
    }
}
