import XCTest
@testable import MeerkatKit

@MainActor
final class ConnectionControllerWaitTests: XCTestCase {
    func testWaitIntervalRetriesQuietlyAndRecovers() async throws {
        let sleeper = SleepRecorder(); let (c, _, connector) = try ConnectionControllerReconnectTests().fixture(sleeper: sleeper)
        connector.failure = TransportError.closed; c.activate()
        await eventually { c.phase == .disconnected(hostName: "Mac", reason: .relayUnavailable) && sleeper.waiting == 1 }
        sleeper.elapse(); await eventually { connector.requests.count == 2 && sleeper.waiting == 1 }
        XCTAssertEqual(c.phase, .disconnected(hostName: "Mac", reason: .relayUnavailable))
        connector.failure = nil; sleeper.elapse(); await eventually { c.phase.looksConnected }
        XCTAssertTrue(sleeper.delays.isEmpty); c.deactivate()
    }
    func testNetworkChangeWakesPeerRetry() async throws {
        let sleeper = SleepRecorder(), path = FakePathMonitor()
        let (c, _, connector) = try ConnectionControllerReconnectTests().fixture(sleeper: sleeper, path: path)
        connector.failure = TransportError.closed; c.activate()
        await eventually { sleeper.waiting == 1 }; await Task.yield()
        connector.failure = nil
        path.report(NetworkPath(isSatisfied: true, reachesLocalNetwork: false))
        await eventually { c.phase.looksConnected }
        XCTAssertEqual(connector.requests.count, 2); c.deactivate()
    }
    func testBackgroundCancelsWaitAndDoesNotAutoRetry() async throws {
        let sleeper = SleepRecorder(); let (c, _, connector) = try ConnectionControllerReconnectTests().fixture(sleeper: sleeper)
        connector.failure = TransportError.closed; c.activate(); await eventually { sleeper.waiting == 1 }
        c.deactivate(); await eventually { sleeper.waiting == 0 }
        sleeper.elapse(); await Task.yield(); XCTAssertEqual(connector.requests.count, 1)
    }
    func testTerminalIncompatibilityDoesNotWaitAndManualRetryUsesSameRecord() async throws {
        let sleeper = SleepRecorder(); let (c, store, connector) = try ConnectionControllerReconnectTests().fixture(sleeper: sleeper)
        connector.failure = PeerHandshake.Error.incompatibleProtocol; c.activate()
        await eventually { c.phase == .disconnected(hostName: "Mac", reason: .incompatibleHost) }
        XCTAssertEqual(sleeper.waiting, 0); let original = store.records
        connector.failure = nil; c.retry(); await eventually { c.phase.looksConnected }
        XCTAssertEqual(store.records.map(\.peer), original.map(\.peer)); XCTAssertEqual(store.records.map(\.deviceID), original.map(\.deviceID)); c.deactivate()
    }
}
