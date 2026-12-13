import XCTest
@testable import MeerkatKit

@MainActor
final class AttentionToastsTests: XCTestCase {
    private func notice(_ id: String, session: String? = nil) -> Meerkat_V1_DesktopAttentionNotice {
        var n = Meerkat_V1_DesktopAttentionNotice()
        n.id = id; n.session.provider = .codex; n.session.sessionID = session ?? id
        n.cwd = "/project"; n.kind = .completed; n.atMs = Int64(id) ?? 0
        return n
    }
    private func page(_ notices: [Meerkat_V1_DesktopAttentionNotice], epoch: String = "boot") -> Meerkat_V1_DesktopAttentionPage {
        var p = Meerkat_V1_DesktopAttentionPage(); p.identity.hostID = "host"; p.identity.epoch = epoch; p.notices = notices
        return p
    }
    func testBaselineCapacityIndependentExpiryAndDuplicateSnapshots() {
        let stack = AttentionToasts(); stack.setVisible(true)
        let now = Date(timeIntervalSince1970: 100)
        stack.receive(page([notice("0")]), sessions: [], now: now)
        XCTAssertTrue(stack.items.isEmpty)
        var notices = [notice("0")]
        for i in 1...4 {
            notices.insert(notice(String(i)), at: 0)
            stack.receive(page(notices), sessions: [], now: now.addingTimeInterval(Double(i)))
        }
        XCTAssertEqual(stack.items.map(\.id), ["2", "3", "4"])
        stack.receive(page(notices), sessions: [], now: now.addingTimeInterval(4))
        XCTAssertEqual(stack.items.count, 3)
        stack.expire(now: now.addingTimeInterval(7))
        XCTAssertEqual(stack.items.map(\.id), ["3", "4"])
    }
    func testHiddenAndCurrentSessionNoticesAreConsumedAndSelectionRemovesCard() {
        let stack = AttentionToasts(); let now = Date()
        stack.receive(page([]), sessions: [], now: now)
        stack.receive(page([notice("1")]), sessions: [], now: now)
        stack.setVisible(true)
        stack.setViewedSession("codex:2")
        stack.receive(page([notice("2"), notice("1")]), sessions: [], now: now)
        XCTAssertTrue(stack.items.isEmpty)
        stack.receive(page([notice("3"), notice("2"), notice("1")]), sessions: [], now: now)
        XCTAssertEqual(stack.items.count, 1)
        stack.setViewedSession("codex:3")
        XCTAssertTrue(stack.items.isEmpty)
        stack.receive(page([notice("4")]), sessions: [], now: now)
        stack.setVisible(false)
        XCTAssertTrue(stack.items.isEmpty)
        stack.setVisible(true)
        stack.receive(page([notice("4")]), sessions: [], now: now)
        XCTAssertTrue(stack.items.isEmpty)
    }
    func testNoticeReenteringSnapshotNeverReplays() {
        let stack = AttentionToasts(); stack.setVisible(true)
        stack.receive(page([]), sessions: [])
        stack.receive(page([notice("1")]), sessions: [])
        stack.receive(page([]), sessions: [])
        stack.receive(page([notice("1")]), sessions: [])
        XCTAssertTrue(stack.items.isEmpty)
    }
    func testHostRestartAndHandledNotificationsNeverReplay() {
        let stack = AttentionToasts(); stack.setVisible(true)
        stack.receive(page([]), sessions: [])
        stack.receive(page([notice("1")]), sessions: [])
        XCTAssertEqual(stack.items.count, 1)
        var handled = notice("1"); handled.handled = true
        stack.receive(page([handled]), sessions: [])
        XCTAssertTrue(stack.items.isEmpty)
        stack.receive(page([notice("2")], epoch: "new-boot"), sessions: [])
        XCTAssertTrue(stack.items.isEmpty)
    }
}
