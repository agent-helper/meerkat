import XCTest
@testable import MeerkatKit

@MainActor
final class ConnectionControllerPairingTests: XCTestCase {
    func testDuplicateScanWhilePairingIsIgnoredAndCancellationPreservesStore() async throws {
        let store = PeerMemoryStore(), delayed = DelayedPeerConnector(), link = try PeerControllerTests().link()
        let c = ConnectionController(store: store, device: DeviceInfo(name: "Phone", model: "iPhone"), peerConnector: delayed)
        c.pair(with: link.code); await delayed.waitStarted(); let work = c.work
        c.pair(with: link.code); c.cancelPairing()
        XCTAssertEqual(c.phase, .unpaired(nil))
        let late = await delayed.release(); await work?.value
        XCTAssertTrue(late.isClosed); XCTAssertTrue(store.records.isEmpty)
        XCTAssertNil(c.pairingFailure)
    }
    func testPathChangeAfterPairingRefreshesTheNewHost() async throws {
        let store = PeerMemoryStore(), connector = ScriptedPeerConnector()
        let tests = PeerControllerTests(), link = try tests.link()
        let (_, challenge, _) = try PeerHandshakeTests().fixture()
        let previous = PairingRecord(peer: try PeerHostRecord(binding: PeerBinding(wire: challenge.binding),
            addresses: [], relays: []), deviceID: "previous-device", hostName: "Previous")
        try store.saveConfiguration(.init(records: [previous], selectedHostID: previous.id))
        let c = tests.controller(store, connector)
        defer { c.deactivate() }
        c.pair(with: link.code)
        await eventually { c.phase.looksConnected }
        let path = HostRoute.relay(host: "https://relay.example.com/")
        connector.callbacks[0](.relay("https://relay.example.com/"))
        await eventually { c.currentRoute == path }
        XCTAssertEqual(c.savedHosts.first { $0.id == link.publicRecord.binding.hostID }?.lastRoute, path)
        XCTAssertEqual(c.savedHosts.first { $0.id == previous.id }?.lastRoute, .unknown)
    }
    func testPreparePersistsStableEndpointWithoutPairing() {
        let store = PeerMemoryStore()
        let c = ConnectionController(store: store, device: DeviceInfo(name: "Phone", model: "iPhone"))
        c.prepareForPairing()
        let endpoint = c.localEndpointID; c.prepareForPairing()
        XCTAssertNotNil(endpoint); XCTAssertEqual(c.localEndpointID, endpoint)
        XCTAssertEqual(store.networkCreates, 1); XCTAssertTrue(store.records.isEmpty)
        XCTAssertEqual(c.phase, .unpaired(nil))
    }
    func testRejectedInvitationPreservesExistingRecordsAndClosesFailedSession() async throws {
        let (c, store, connector) = try ConnectionControllerReconnectTests().fixture()
        c.activate(); await eventually { c.phase.looksConnected }
        let before = store.records
        connector.failure = PeerHandshake.Error.authenticationRejected
        c.pair(with: try PeerControllerTests().link().code)
        await eventually { c.pairingFailure == .codeRejected }
        XCTAssertEqual(store.records, before); XCTAssertNotNil(store.secret); c.deactivate()
    }
    func testManagementCapabilityComesFromAuthenticatedOwnerOnly() async throws {
        let store = PeerMemoryStore(), connector = ScriptedPeerConnector(), tests = PeerControllerTests()
        let c = tests.controller(store, connector)
        c.pair(with: try tests.link().code)
        await eventually { c.phase.looksConnected }
        XCTAssertEqual(c.canManageHost, c.authenticatedRole == .owner); c.deactivate()
    }
}
