import XCTest
@testable import MeerkatKit

@MainActor
final class BridgeClockTests: XCTestCase {
    private let now = Date(timeIntervalSince1970: 1_761_350_400)

    // A wrong iPhone clock must not show up in durations: replies say how far off it is.
    func testReplyRecordsHostClockOffset() {
        let client = BridgeClient(now: { self.now })
        XCTAssertNil(client.hostClockOffset)
        client.receive(id: "a", result: .subscribed(updatesVersion: 1), hostNow: now.addingTimeInterval(-300))
        XCTAssertEqual(client.hostClockOffset, -300)
        // A reply without the Host's clock (an older Host) leaves the last offset.
        client.receive(id: "b", result: .subscribed(updatesVersion: 1), hostNow: nil)
        XCTAssertEqual(client.hostClockOffset, -300)
    }

    // Typed replies, refusals included, carry the Host's clock too.
    func testTypedReplyRecordsHostClockOffset() {
        let client = BridgeClient(now: { self.now })
        client.receive(id: "a", result: ReplyResult.error("busy"), hostNow: now.addingTimeInterval(120))
        XCTAssertEqual(client.hostClockOffset, 120)
    }

    // Each reply arrives a little after the Host stamped it, so every sample reads low by its
    // delay: the largest recent one is closest, and a slow reply can't step the count back.
    func testSlowReplyDoesNotPullTheOffsetBack() throws {
        let client = BridgeClient(now: { self.now })
        client.receive(id: "a", result: .subscribed(updatesVersion: 1), hostNow: now.addingTimeInterval(-300))
        client.receive(id: "b", result: .subscribed(updatesVersion: 1), hostNow: now.addingTimeInterval(-300.5))
        XCTAssertEqual(client.hostClockOffset, -300)
        client.receive(id: "c", result: .subscribed(updatesVersion: 1), hostNow: now.addingTimeInterval(-299.8))
        XCTAssertEqual(try XCTUnwrap(client.hostClockOffset), -299.8, accuracy: 0.001)
        // Only recent replies count, so a changed Mac clock is followed.
        for index in 0..<16 {
            client.receive(id: "d\(index)", result: .subscribed(updatesVersion: 1), hostNow: now.addingTimeInterval(-301))
        }
        XCTAssertEqual(client.hostClockOffset, -301)
    }

    // Back from the background the page shows the duration at once, before any reply.
    func testReconnectKeepsTheOffsetUntilAnotherComputer() {
        let client = BridgeClient(now: { self.now })
        client.receive(id: "a", result: .subscribed(updatesVersion: 1), hostNow: now.addingTimeInterval(-300))
        client.disconnect()
        XCTAssertEqual(client.hostClockOffset, -300)
        client.forgetHostClock()
        XCTAssertNil(client.hostClockOffset)
    }
}
