import XCTest
@testable import MeerkatKit

@MainActor
final class RefreshGateTests: XCTestCase {
    func testWaitingRefreshRunsAfterCurrentOperationAndCancelledWaiterDoesNotBlock() async throws {
        let gate = RefreshGate()
        try await gate.acquire()
        var events: [String] = []
        let cancelled = Task {
            try await gate.acquire()
            defer { gate.release() }
            events.append("cancelled")
        }
        let refresh = Task {
            try await gate.acquire()
            defer { gate.release() }
            events.append("refresh")
        }
        await Task.yield()
        cancelled.cancel()
        do { try await cancelled.value; XCTFail("must cancel while waiting") } catch is CancellationError {} catch { XCTFail("\(error)") }
        XCTAssertTrue(events.isEmpty)
        gate.release()
        try await refresh.value
        XCTAssertEqual(events, ["refresh"])
        try await gate.acquire()
        gate.release()
    }
}
