import CryptoKit
import Foundation
import XCTest
@testable import MeerkatKit

@MainActor
final class CredentialReadFailureTests: XCTestCase {
    final class BrokenStore: CredentialStore, @unchecked Sendable {
        var failed = true
        var writes = 0
        var creates = 0
        func loadConfiguration() throws -> PairingConfiguration {
            if failed { throw FakeFailure() }
            return .init(records: [], selectedHostID: nil)
        }
        func saveConfiguration(_ configuration: PairingConfiguration) throws { writes += 1 }
        func deviceSigner(create: Bool) throws -> DeviceSigner? { if create { creates += 1 }; return nil }
        func deleteDeviceKey() throws { writes += 1 }
        func networkSecret(create: Bool) throws -> Data? { if create { creates += 1 }; return nil }
    }
    func testCorruptStoreRemainsVisibleAndCannotBeReplacedByNewPairing() throws {
        let store = BrokenStore()
        let controller = ConnectionController(store: store, device: DeviceInfo(name: "test", model: "test"),
            pathMonitor: FakePathMonitor())
        XCTAssertTrue(controller.credentialStorageFailed)
        controller.prepareForPairing()
        controller.pair(with: try PeerControllerTests().link().code)
        XCTAssertEqual(controller.pairingFailure, .storageFailed)
        XCTAssertEqual(store.writes, 0)
        XCTAssertEqual(store.creates, 0)
        store.failed = false
        controller.retryCredentialStorage()
        XCTAssertFalse(controller.credentialStorageFailed)
    }
}

@MainActor
final class CredentialRecoveryTests: XCTestCase {
    final class RecoveryStore: CredentialStore, @unchecked Sendable {
        enum SignerRead { case available, missing, failure }
        var records: [PairingRecord]
        var selection: String?
        var readFailure = false
        var signerRead = SignerRead.available
        var writes = 0
        var creates = 0
        let signer = SoftwareDeviceSigner()
        init(_ records: [PairingRecord]) { self.records = records; selection = records.first?.id }
        func loadConfiguration() throws -> PairingConfiguration {
            if readFailure { throw FakeFailure() }
            return .init(records: records, selectedHostID: selection)
        }
        func saveConfiguration(_ configuration: PairingConfiguration) throws {
            writes += 1
            records = configuration.records
            selection = configuration.selectedHostID
        }
        func deviceSigner(create: Bool) throws -> (any DeviceSigner)? {
            if create { creates += 1 }
            switch signerRead { case .available: return signer; case .missing: return nil; case .failure: throw FakeFailure() }
        }
        func deleteDeviceKey() throws { writes += 1 }
        func networkSecret(create: Bool) throws -> Data? { Data(repeating: 3, count: 32) }
    }
    lazy var first = try! signedPairingRecord("recovery-a", "A")
    lazy var second = try! signedPairingRecord("recovery-b", "B")
    func populatedCache(_ id: String) async throws -> CatalogCache {
        let cache = CatalogCache()
        let projects = CatalogProjects(cache: cache, send: catalogSend { _ in
            try CatalogFixture.projects("{\"projects\":[{\"id\":\"/\(id)\",\"workspace\":\"/\(id)\",\"name\":\"\(id)\",\"total\":0}]}")
        })
        await projects.refresh()
        XCTAssertEqual(projects.projects.map(\.id), ["/" + id])
        return cache
    }
    func controller(_ store: RecoveryStore, _ caches: [String: CatalogCache], transport: FakeTransport? = nil) -> ConnectionController {
        let connector = ScriptedPeerConnector(); connector.hostName = "A"
        if let transport { connector.transport = transport }
        return ConnectionController(store: store,
            device: DeviceInfo(name: "fixture", model: "fixture"), pathMonitor: FakePathMonitor(),
            peerConnector: connector, cacheForHost: { caches[$0] ?? CatalogCache() })
    }
    func testMissingOrThrowingSignerPreservesTwoHostsAndCachesIncludingAfterReadRecovery() async throws {
        for failure in [RecoveryStore.SignerRead.missing, .failure] {
            for recovering in [false, true] {
                let a = try await populatedCache("A"), b = try await populatedCache("B")
                let records = [first, second]
                let store = RecoveryStore(records); store.signerRead = failure; store.readFailure = recovering
                let connection = controller(store, [first.id: a, second.id: b])
                if recovering { store.readFailure = false; connection.retryCredentialStorage() }
                else { connection.activate() }
                await eventually { connection.work == nil }
                let reason: DisconnectReason = failure == .missing ? .credentialsMissing : .credentialsUnavailable
                XCTAssertEqual(connection.phase, .disconnected(hostName: "A", reason: reason))
                XCTAssertEqual(connection.savedHosts, records)
                XCTAssertEqual(store.records, records)
                XCTAssertEqual(store.writes, 0)
                XCTAssertEqual(store.creates, 0)
                XCTAssertEqual(CatalogProjects(cache: a, send: { _ in throw BridgeFailure.disconnected }).projects.map(\.id), ["/A"])
                XCTAssertEqual(CatalogProjects(cache: b, send: { _ in throw BridgeFailure.disconnected }).projects.map(\.id), ["/B"])
                connection.deactivate()
            }
        }
    }
    func testReadRecoveryBindsSelectedHostsActualCachedCatalog() async throws {
        let a = try await populatedCache("A"), b = try await populatedCache("B")
        let store = RecoveryStore([first, second]); store.readFailure = true
        let connection = controller(store, [first.id: a, second.id: b])
        store.readFailure = false; store.selection = second.id
        connection.retryCredentialStorage()
        XCTAssertEqual(connection.activeHostID, second.id)
        XCTAssertTrue(connection.catalogCache === b)
        XCTAssertEqual(connection.catalog.projects.map(\.id), ["/B"])
        connection.deactivate()
    }
    func testRetryRebindsCatalogClosesOldTransportAndResetsHostClock() async throws {
        let a = try await populatedCache("A"), b = try await populatedCache("B")
        let store = RecoveryStore([first, second])
        let transport = FakeTransport()
        let connection = controller(store, [first.id: a, second.id: b], transport: transport)
        connection.activate()
        await eventually { connection.phase == .connected(hostName: "A") }
        connection.bridge.receive(id: "clock-fixture", result: .error("fixture"), hostNow: Date())
        XCTAssertNotNil(connection.bridge.hostClockOffset)
        store.selection = second.id
        connection.retryCredentialStorage()
        XCTAssertTrue(transport.isClosed)
        XCTAssertTrue(connection.catalogCache === b)
        XCTAssertEqual(connection.catalog.projects.map(\.id), ["/B"])
        XCTAssertNil(connection.bridge.hostClockOffset)
        connection.deactivate()
    }
    func testRecoveryWithNoHostClosesOldTransportAndClearsOnlyActiveBinding() async throws {
        let a = try await populatedCache("A")
        let store = RecoveryStore([first])
        let transport = FakeTransport()
        let connection = controller(store, [first.id: a], transport: transport)
        connection.activate()
        await eventually { connection.phase == .connected(hostName: "A") }
        connection.bridge.receive(id: "clock-fixture", result: .error("fixture"), hostNow: Date())
        store.records = []; store.selection = nil
        connection.retryCredentialStorage()
        XCTAssertEqual(connection.phase, .unpaired(nil))
        XCTAssertNil(connection.activeHostID)
        XCTAssertNil(connection.work)
        XCTAssertTrue(transport.isClosed)
        XCTAssertFalse(connection.catalogCache === a)
        XCTAssertTrue(connection.catalog.projects.isEmpty)
        XCTAssertNil(connection.bridge.hostClockOffset)
        XCTAssertEqual(CatalogProjects(cache: a, send: { _ in throw BridgeFailure.disconnected }).projects.map(\.id), ["/A"])
        connection.deactivate()
    }
}

@MainActor
func signedPairingRecord(_ id: String, _ name: String) throws -> PairingRecord {
    let original = try PeerControllerTests().link(), key = SoftwareDeviceSigner()
    var root = try JSONSerialization.jsonObject(with: original.publicRecord.canonicalJSON()) as! [String: Any]
    let publicKey = key.key.publicKey.x963Representation, endpointID = original.publicRecord.binding.endpointID
    let transcript = try PeerIdentity.bindingTranscript(hostID: id, publicKey: publicKey, endpointID: endpointID, revision: 1)
    root["binding"] = ["hostId": id, "publicKey": publicKey.base64URLEncoded, "endpointId": endpointID.base64URLEncoded,
        "revision": "1", "signature": try key.key.signature(for: transcript).rawRepresentation.base64URLEncoded]
    let peer = try PeerHostRecord.fromJSON(JSONSerialization.data(withJSONObject: root))
    return PairingRecord(peer: peer, deviceID: "device-" + name, hostName: name, lastRoute: .unknown)
}
