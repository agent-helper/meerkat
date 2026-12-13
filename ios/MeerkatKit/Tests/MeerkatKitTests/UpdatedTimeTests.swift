import XCTest
@testable import MeerkatKit

final class UpdatedTimeTests: XCTestCase {
    private var calendar: Calendar = {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "Asia/Shanghai")!
        return calendar
    }()
    /// 2026-10-30 15:00 in Shanghai.
    private let now = Date(timeIntervalSince1970: 1_793_343_600)

    private func text(_ ago: TimeInterval) -> String {
        UpdatedTime.text(now.addingTimeInterval(-ago), now: now, calendar: calendar)
    }

    // Worded as desktop's conversation header words it.
    func testWordsHowLongAgoAsDesktopDoes() {
        XCTAssertEqual(text(30), "刚刚")
        XCTAssertEqual(text(5 * 60 + 59), "5 分钟前")
        XCTAssertEqual(text(3 * 3600 + 10), "3 小时前")
        // Before midnight is yesterday, however few hours back.
        XCTAssertEqual(text(15 * 3600 + 60), "昨天")
        XCTAssertEqual(text(3 * 86_400), "3 天前")
        XCTAssertEqual(text(30 * 86_400), "30 天前")
        XCTAssertEqual(text(31 * 86_400), "9月29日")
        XCTAssertEqual(text(400 * 86_400), "2025年9月25日")
    }

    // A Host clock ahead of this one must not date the session in the future.
    func testAHostAheadStillReadsAsJustNow() {
        XCTAssertEqual(text(-90), "刚刚")
        let hostMs = UInt64(now.addingTimeInterval(120).timeIntervalSince1970 * 1000)
        let date = UpdatedTime.date(hostMs: hostMs, hostOffset: 120)
        XCTAssertEqual(date, now)
    }

    func testSessionsCarryTheHostsTime() {
        var listed = Meerkat_V1_Session()
        listed.provider = .codex; listed.sessionID = "t"; listed.cwd = "/a"; listed.updatedMs = 1_700_000_000_000
        XCTAssertEqual(CatalogSession(listed)?.updated, 1_700_000_000_000)
        var snapshot = Meerkat_V1_Snapshot.Session()
        snapshot.provider = .claude; snapshot.sessionID = "s"; snapshot.cwd = "/a"; snapshot.updatedMs = 5000
        XCTAssertEqual(CatalogSession(snapshot)?.updatedDate(hostOffset: nil), Date(timeIntervalSince1970: 5))
        // No time from the Host leaves the title without one.
        snapshot.updatedMs = 0
        XCTAssertNil(CatalogSession(snapshot)?.updated)
    }
}
