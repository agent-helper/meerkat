import XCTest
@testable import MeerkatKit

/// Reconnect and lifecycle behavior through PeerConnecting.
@MainActor
final class ConnectionControllerReconnectTests: XCTestCase {
    func fixture(sleeper: SleepRecorder = SleepRecorder(), path: FakePathMonitor = FakePathMonitor()) throws -> (ConnectionController, PeerMemoryStore, ScriptedPeerConnector) {
        let store = PeerMemoryStore(), connector = ScriptedPeerConnector()
        store.secret = Data(repeating: 3, count: 32)
        store.records = [PairingRecord(peer: try PeerControllerTests().link().publicRecord,
                                      deviceID: "device", hostName: "Mac")]
        let c = ConnectionController(store: store,
            device: DeviceInfo(name: "Phone", model: "iPhone"), pathMonitor: path,
            peerConnector: connector, sleep: { try await sleeper.sleep($0) })
        return (c, store, connector)
    }
    func testActivateTwiceConnectsOnceAndUsesSavedIdentity() async throws {
        let (c, store, connector) = try fixture(); c.activate(); c.activate()
        await eventually { c.phase.looksConnected }
        XCTAssertEqual(connector.requests.count, 1)
        guard case let .reconnect(_, deviceID) = connector.requests[0].target else {
            return XCTFail("expected reconnect")
        }
        XCTAssertEqual(deviceID, "device")
        XCTAssertEqual(store.networkCreates, 0); c.deactivate()
    }
    func testCloudSignOutPreservesTheHostConnectionAndPairing() async throws {
        let (connection, store, connector) = try fixture()
        connection.activate()
        defer { connection.deactivate() }
        await eventually { connection.phase.looksConnected }
        let records = store.records, secret = store.secret, transport = connector.transport
        var cloudToken: String? = "cloud-session"
        let api = CloudAccountAPI(origin: URL(string: "https://accounts.example.com")!) { request in
            XCTAssertEqual(request.httpMethod, "POST")
            XCTAssertEqual(request.url?.path, "/v1/logout")
            XCTAssertEqual(request.value(forHTTPHeaderField: "Authorization"), "Bearer cloud-session")
            return (Data(), HTTPURLResponse(url: try XCTUnwrap(request.url), statusCode: 204,
                                            httpVersion: nil, headerFields: nil)!)
        }
        try await api.signOut(bearer: try XCTUnwrap(cloudToken)) { cloudToken = nil }
        XCTAssertNil(cloudToken)
        XCTAssertTrue(connection.phase.looksConnected)
        XCTAssertFalse(transport.isClosed)
        XCTAssertEqual(connector.requests.count, 1)
        XCTAssertEqual(store.records, records)
        XCTAssertEqual(store.secret, secret)

        connection.deactivate()
        connection.activate()
        await eventually { connector.requests.count == 2 && connection.phase.looksConnected }
        XCTAssertEqual(store.records, records)
        XCTAssertEqual(store.networkCreates, 0)
    }
    func testSystemDeviceInfoRefreshReconnectsWithLatestName() async throws {
        let (c, _, connector) = try fixture(); c.activate()
        await eventually { c.phase.looksConnected }
        let first = connector.transport
        c.updateDeviceInfo(DeviceInfo(name: "New phone", model: "New model"))
        await eventually { connector.requests.count == 2 && c.phase.looksConnected }
        XCTAssertTrue(first.isClosed)
        XCTAssertEqual(connector.requests.last?.device.name, "New phone")
        XCTAssertEqual(connector.requests.last?.device.model, "New model"); c.deactivate()
    }
    func testBackgroundRetainsCatalogAndForegroundReconnectsWithSameCredentials() async throws {
        let (c, store, connector) = try fixture(); c.activate()
        await eventually { c.phase.looksConnected }
        let records = store.records, catalog = c.catalog, cache = c.catalogCache, first = connector.transport
        c.deactivate(); XCTAssertTrue(first.isClosed)
        XCTAssertTrue(c.catalog === catalog); XCTAssertTrue(c.catalogCache === cache)
        await Task.yield(); XCTAssertEqual(connector.requests.count, 1)
        c.activate(); await eventually { connector.requests.count == 2 && c.phase.looksConnected }
        XCTAssertEqual(store.records, records); XCTAssertEqual(store.networkCreates, 0); c.deactivate()
    }
    func testVisibilityChangeReplacesCatalogAndKeepsSourceChoicesWhileMasterIsOff() async throws {
        let (connection, _, connector) = try fixture()
        connection.activate()
        defer { connection.deactivate() }
        await eventually { connector.transport.sent.count == 1 }
        let transport = connector.transport
        let first = try clientMessage(transport.sent[0]).request
        XCTAssertFalse(first.updatesSubscribe.catalog.hasSourceFilter)

        let catalog = connection.catalog
        connection.setSessionSources(.claudeOfficial, visible: false)
        XCTAssertFalse(connection.catalog === catalog)
        await eventually {
            transport.sent.contains { data in
                (try? clientMessage(data).request.updatesSubscribe.catalog.sourceFilter.hideClaudeOfficial) == true
            }
        }

        connection.setShowExternalSessions(false)
        XCTAssertEqual(connection.sessionSourceFilter, .all)
        let hiddenCatalog = connection.catalog
        connection.setSessionSources(.codexThirdParty, visible: false)
        XCTAssertTrue(connection.catalog === hiddenCatalog)
        connection.setShowExternalSessions(true)
        XCTAssertEqual(connection.sessionSourceFilter, [.claudeOfficial, .codexThirdParty])
        XCTAssertEqual(connector.requests.count, 1)
        XCTAssertFalse(transport.isClosed)
    }

    func testDropRetriesWithBackoffAndNeverReplaysOldTransport() async throws {
        let sleeper = SleepRecorder(); let (c, _, connector) = try fixture(sleeper: sleeper)
        c.activate(); await eventually { c.phase.looksConnected }
        let first = connector.transport; first.close()
        await eventually { sleeper.delays == [.seconds(1)] }
        await eventually { connector.requests.count == 2 && c.phase.looksConnected }
        XCTAssertFalse(connector.transport === first); c.deactivate()
    }
    func testByeDisconnectsWithoutImmediateBackoffAndCanRecover() async throws {
        let sleeper = SleepRecorder(); let (c, _, connector) = try fixture(sleeper: sleeper)
        c.activate(); await eventually { c.phase.looksConnected }
        connector.transport.push(Frames.bye("remote_disabled"))
        await eventually { c.phase == .disconnected(hostName: "Mac", reason: .remoteDisabled) && sleeper.waiting == 1 }
        XCTAssertTrue(sleeper.delays.isEmpty)
        sleeper.elapse(); await eventually { connector.requests.count == 2 && c.phase.looksConnected }; c.deactivate()
    }
    func testIdentityRefusalStopsRetryAndKeepsAllRecordsAndSecrets() async throws {
        let sleeper = SleepRecorder(); let (c, store, connector) = try fixture(sleeper: sleeper)
        connector.failure = PeerHandshake.Error.authenticationRejected
        let before = store.records; c.activate()
        await eventually { c.phase == .disconnected(hostName: "Mac", reason: .identityMismatch) }
        XCTAssertEqual(connector.requests.count, 1); XCTAssertEqual(sleeper.waiting, 0)
        XCTAssertEqual(store.records, before); XCTAssertNotNil(store.secret); c.deactivate()
    }
    func testUnknownFramesAreIgnoredAndLoggingContainsOnlyKind() async throws {
        let (c, _, connector) = try fixture(); c.activate(); await eventually { c.phase.looksConnected }
        connector.transport.push(Data([0]))
        connector.transport.push(Frames.error("secret error detail"))
        await Task.yield(); await Task.yield(); XCTAssertTrue(c.phase.looksConnected)
        XCTAssertEqual(ConnectionController.logKind(of: .error(.other("secret error detail"))), "error other")
        c.deactivate()
    }
    func testForgetSaveFailurePreservesLiveConnectionAndOtherHosts() async throws {
        let (c, store, connector) = try fixture(); c.activate(); await eventually { c.phase.looksConnected }
        let before = store.records; store.failSave = true; c.forget()
        XCTAssertEqual(store.records, before); XCTAssertTrue(c.phase.looksConnected)
        XCTAssertFalse(connector.transport.isClosed); c.deactivate()
    }

    func testEditingConnectionAddressesReconnectsWithTheSamePairing() async throws {
        let (connection, store, connector) = try fixture()
        connection.activate()
        defer { connection.deactivate() }
        await eventually { connection.phase.looksConnected }
        let original = try XCTUnwrap(store.records.first)

        try connection.updateHostRoutes(id: original.id, direct: "[fd00::1]:47616\nMac.Local.:47616",
                                        relays: "https://relay.example/")
        await eventually { connector.requests.count == 2 && connection.phase.looksConnected }
        guard case let .reconnect(peer, deviceID) = connector.requests[1].target else {
            return XCTFail("expected reconnect")
        }
        XCTAssertEqual(peer.binding, original.peer.binding)
        XCTAssertEqual(deviceID, original.deviceID)
        XCTAssertEqual(peer.addresses, [.init(host: "fd00::1", port: 47616), .init(host: "mac.local", port: 47616)])
        XCTAssertEqual(peer.relays, ["https://relay.example/"])
        XCTAssertEqual(store.records.first?.peer, peer)
        XCTAssertEqual(store.networkCreates, 0)
    }

    func testInvalidRoutesAndFailedSaveKeepTheActiveConnection() async throws {
        let (connection, store, connector) = try fixture()
        connection.activate()
        defer { connection.deactivate() }
        await eventually { connection.phase.looksConnected }
        let original = store.records
        let id = try XCTUnwrap(connection.activeHostID)
        XCTAssertThrowsError(try connection.updateHostRoutes(id: id, direct: "192.168.1.2:0", relays: ""))
        store.failSave = true
        XCTAssertThrowsError(try connection.updateHostRoutes(id: id, direct: "192.168.1.2:47616", relays: ""))
        XCTAssertEqual(store.records, original)
        XCTAssertEqual(connection.savedHosts.first?.peer, original.first?.peer)
        XCTAssertFalse(connector.transport.isClosed)
    }
    func testForgetClearsActiveCatalogAndKeepsDeviceAndNetworkKeys() async throws {
        let (c, store, _) = try fixture(); c.activate(); await eventually { c.phase.looksConnected }
        let catalog = c.catalog; c.forget()
        XCTAssertEqual(c.phase, .unpaired(.forgotten)); XCTAssertTrue(store.records.isEmpty)
        XCTAssertFalse(c.catalog === catalog); XCTAssertNotNil(store.secret)
        XCTAssertNotNil(try store.deviceSigner(create: false)); c.deactivate()
    }
    func testRevokingLastHostKeepsTheDeviceIdentityForOtherHosts() async throws {
        let (connection, store, connector) = try fixture()
        connection.activate()
        defer { connection.deactivate() }
        await eventually { connection.phase.looksConnected }
        connector.transport.push(Frames.error("device_revoked"))
        await eventually { connection.savedHosts.isEmpty }
        XCTAssertTrue(store.records.isEmpty)
        XCTAssertNotNil(try store.deviceSigner(create: false))
    }
    func testRetryWhileConnectingIsIgnoredAndLateGenerationCannotInstall() async throws {
        let store = PeerMemoryStore(), delayed = DelayedPeerConnector()
        store.secret = Data(repeating: 3, count: 32)
        store.records = [PairingRecord(peer: try PeerControllerTests().link().publicRecord, deviceID: "device", hostName: "Mac")]
        let c = ConnectionController(store: store, device: DeviceInfo(name: "Phone", model: "iPhone"), peerConnector: delayed)
        c.activate(); await delayed.waitStarted(); let work = c.work; c.retry(); c.deactivate()
        let late = await delayed.release(); await work?.value
        XCTAssertTrue(late.isClosed); XCTAssertFalse(c.phase.looksConnected)
        XCTAssertEqual(store.records.count, 1)
    }
}
