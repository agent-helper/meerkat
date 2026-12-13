import CryptoKit
import Foundation
import XCTest
@testable import MeerkatKit

@MainActor
final class PeerControllerTests: XCTestCase {
    func link() throws -> FixturePairingLink { try .first() }
    func controller(_ store: PeerMemoryStore, _ connector: ScriptedPeerConnector) -> ConnectionController {
        ConnectionController(store: store, device: DeviceInfo(name: "Phone", model: "iPhone"), peerConnector: connector,
            sleep: { _ in try await Task.sleep(for: .seconds(3600)) })
    }
    func testPeerPairPersistsKeysBeforeProofAndPublicRecordBeforeServe() async throws {
        let link = try link(), store = PeerMemoryStore(), connector = ScriptedPeerConnector()
        connector.expectedKeyStore = store
        connector.activateRelayQad = {
            XCTAssertEqual(try? store.loadConfiguration().selectedHostID, link.publicRecord.binding.hostID)
        }
        let c = controller(store, connector)
        c.pair(with: link.code)
        await eventually { c.phase.looksConnected }
        XCTAssertEqual(c.activeHostID, link.publicRecord.binding.hostID)
        XCTAssertEqual(try store.loadConfiguration().selectedHostID, link.publicRecord.binding.hostID)
        XCTAssertEqual(store.records.last?.peer, link.publicRecord)
        XCTAssertEqual(connector.requests.count, 1)
        XCTAssertEqual(connector.relayQadActivations, 1)
        XCTAssertNotNil(c.localEndpointID)
        c.deactivate()
        XCTAssertTrue(connector.transport.isClosed)
        XCTAssertEqual(c.currentRoute, .unknown)
    }
    func testFailedSaveNeverInstallsOrStartsBusinessReader() async throws {
        let store = PeerMemoryStore(), connector = ScriptedPeerConnector(); store.failSave = true
        let c = controller(store, connector)
        c.pair(with: try link().code)
        await eventually { c.pairingFailure != nil }
        XCTAssertEqual(c.pairingFailure, .storageFailed)
        XCTAssertEqual(c.savedHosts, []); XCTAssertTrue(connector.transport.isClosed)
        XCTAssertEqual(connector.transport.receiveTimeouts.count, 0)
        XCTAssertEqual(connector.relayQadActivations, 0)
    }
    func testMissingNetworkSecretReconnectDoesNotRotateOrLoseBusinessRecord() async throws {
        let store = PeerMemoryStore(), connector = ScriptedPeerConnector()
        let peer = try link().publicRecord
        store.records = [PairingRecord(peer: peer, deviceID: "device", hostName: "Mac")]
        let c = controller(store, connector); c.activate()
        await eventually { if case .disconnected = c.phase { true } else { false } }
        XCTAssertEqual(c.phase, .disconnected(hostName: "Mac", reason: .credentialsMissing))
        XCTAssertEqual(connector.requests.count, 0); XCTAssertEqual(store.networkCreates, 0)
        XCTAssertEqual(store.records.count, 1)
        c.deactivate()
    }
    func testIdentityFailureStopsRetriesAndKeepsKeys() async throws {
        let store = PeerMemoryStore(), connector = ScriptedPeerConnector(); store.secret = Data(repeating: 3, count: 32)
        store.records = [PairingRecord(peer: try link().publicRecord, deviceID: "device", hostName: "Mac")]
        connector.failure = PeerHandshake.Error.untrustedIdentity
        let c = controller(store, connector); c.activate()
        await eventually { c.phase == .disconnected(hostName: "Mac", reason: .identityMismatch) }
        XCTAssertEqual(connector.requests.count, 1); XCTAssertEqual(store.records.count, 1); XCTAssertNotNil(store.secret)
        c.deactivate()
    }
    func testPeerReconnectPreservesHostOrder() async throws {
        let store = PeerMemoryStore(), connector = ScriptedPeerConnector()
        let peer = try link().publicRecord
        let paired = PairingRecord(peer: peer, deviceID: "device", hostName: "Mac")
        store.secret = Data(repeating: 3, count: 32)
        store.records = [paired, try signedPairingRecord("OTHER", "Other")]
        let c = controller(store, connector)
        c.switchHost(id: paired.id)
        await eventually { c.phase.looksConnected }
        XCTAssertEqual(c.savedHosts.map(\.id), [paired.id, "OTHER"])
        XCTAssertEqual(try store.loadConfiguration().records.map(\.id), [paired.id, "OTHER"])
        c.deactivate()
    }

    func testOldGenerationPathCannotOverwriteForegroundSession() async throws {
        let store = PeerMemoryStore(), connector = ScriptedPeerConnector()
        let c = controller(store, connector); c.pair(with: try link().code)
        await eventually { c.phase.looksConnected }
        let old = connector.callbacks[0]
        c.deactivate(); c.activate()
        await eventually { connector.requests.count == 2 && c.phase.looksConnected }
        old(.relay("https://stale.example/"))
        await Task.yield(); await Task.yield()
        XCTAssertNotEqual(c.currentRoute, .relay(host: "https://stale.example/"))
        c.deactivate()
    }
}

final class PeerMemoryStore: CredentialStore, @unchecked Sendable {
    private let lock = NSLock()
    var records: [PairingRecord] = []
    private var activeHostID: String?
    var secret: Data?
    var failSave = false
    var networkCreates = 0
    private var deviceKeyDeleted = false
    let signer = SoftwareDeviceSigner()
    func loadConfiguration() throws -> PairingConfiguration {
        lock.withLock { .init(records: records, selectedHostID: activeHostID) }
    }
    func saveConfiguration(_ configuration: PairingConfiguration) throws {
        try lock.withLock {
            if failSave { throw CredentialError.corruptNetworkKey }
            records = configuration.records
            activeHostID = configuration.selectedHostID
        }
    }
    func deviceSigner(create: Bool) throws -> (any DeviceSigner)? {
        lock.withLock { deviceKeyDeleted ? nil : signer }
    }
    func deleteDeviceKey() throws { lock.withLock { deviceKeyDeleted = true } }
    func networkSecret(create: Bool) throws -> Data? { lock.withLock { if secret == nil && create { networkCreates += 1; secret = Data(repeating: 3, count: 32) }; return secret } }
}
final class ScriptedPeerConnector: PeerConnecting, @unchecked Sendable {
    private let lock = NSLock()
    private var _requests: [PeerSessionRequest] = []
    private var _callbacks: [@Sendable (PeerPath) -> Void] = []
    var requests: [PeerSessionRequest] { lock.withLock { _requests } }
    var callbacks: [@Sendable (PeerPath) -> Void] { lock.withLock { _callbacks } }
    var path: PeerPath = .direct("127.0.0.1:1234")
    var hostName = "Mac"
    var pairingBinding: PeerBinding?
    var transport = FakeTransport()
    var failure: (any Error)?
    var expectedKeyStore: PeerMemoryStore?
    var activateRelayQad: @Sendable () -> Void = {}
    private var _relayQadActivations = 0
    var relayQadActivations: Int { lock.withLock { _relayQadActivations } }
    func establish(_ request: PeerSessionRequest, onPath: @escaping @Sendable (PeerPath) -> Void) async throws -> PeerEstablishedSession {
        lock.withLock { _requests.append(request); _callbacks.append(onPath) }
        if let expectedKeyStore { XCTAssertEqual(try expectedKeyStore.networkSecret(create: false), request.networkSecret) }
        if let failure { throw failure }
        if transport.isClosed { transport = FakeTransport() }
        let peer: PeerHostRecord?
        switch request.target {
        case .reconnect: peer = nil
        case let .pair(link, pinned):
            let binding = try pairingBinding ?? FixturePairingLink.first().publicRecord.binding
            peer = try link.verifiedRecord(binding: binding, pinned: pinned)
        }
        onPath(path)
        return PeerEstablishedSession(transport: transport, hostID: request.target.hostID ?? peer?.binding.hostID ?? "", epoch: "epoch",
            host: PairedHost(deviceID: "device", hostName: hostName, role: .controller), pairedRecord: peer,
            activateRelayQad: { [self] in
                lock.withLock { _relayQadActivations += 1 }
                activateRelayQad()
            })
    }
}

extension PeerControllerTests {
    func testLateCancelledPairCannotInstallRecordOrPublishPath() async throws {
        let store = PeerMemoryStore(), connector = DelayedPeerConnector()
        let c = ConnectionController(store: store, device: DeviceInfo(name: "Phone", model: "iPhone"), peerConnector: connector)
        c.pair(with: try link().code)
        await connector.waitStarted()
        let old = c.work
        c.deactivate()
        let transport = await connector.release()
        await old?.value
        XCTAssertTrue(transport.isClosed)
        XCTAssertTrue(store.records.isEmpty)
        XCTAssertEqual(c.phase, .unpaired(nil))
        XCTAssertEqual(c.currentRoute, .unknown)
    }
    func testInfrastructureAdmissionFailureRetainsBusinessAndNetworkKeys() async throws {
        let store = PeerMemoryStore(), connector = ScriptedPeerConnector()
        store.secret = Data(repeating: 3, count: 32)
        store.records = [PairingRecord(peer: try link().publicRecord, deviceID: "device", hostName: "Mac")]
        connector.failure = TransportError.failed("relay admission unavailable")
        let c = controller(store, connector); c.activate()
        await eventually { if case .disconnected = c.phase { true } else { false } }
        XCTAssertEqual(store.records.count, 1); XCTAssertEqual(store.records[0].deviceID, "device")
        XCTAssertNotNil(store.secret); XCTAssertEqual(store.networkCreates, 0)
        c.deactivate()
    }
}

actor DelayedPeerConnector: PeerConnecting {
    private var request: PeerSessionRequest?
    private var continuation: CheckedContinuation<PeerEstablishedSession, any Error>?
    private var onPath: (@Sendable (PeerPath) -> Void)?
    private var started: CheckedContinuation<Void, Never>?
    func waitStarted() async { if request != nil { return }; await withCheckedContinuation { started = $0 } }
    func establish(_ request: PeerSessionRequest, onPath: @escaping @Sendable (PeerPath) -> Void) async throws -> PeerEstablishedSession {
        self.request = request; self.onPath = onPath
        return try await withCheckedThrowingContinuation {
            continuation = $0; started?.resume(); started = nil
        }
    }
    func release() -> FakeTransport {
        let transport = FakeTransport()
        onPath?(.relay("https://old.example/"))
        continuation?.resume(returning: PeerEstablishedSession(transport: transport, hostID: "late-host", epoch: "old",
            host: PairedHost(deviceID: "old", hostName: "Old"), pairedRecord: nil))
        continuation = nil
        return transport
    }
}

extension PeerControllerTests {
    func testCorruptNetworkKeyReconnectIsVisibleWithoutRotation() async throws {
        let store = PeerMemoryStore(), connector = ScriptedPeerConnector()
        store.secret = Data(repeating: 3, count: 31)
        store.records = [PairingRecord(peer: try link().publicRecord, deviceID: "device", hostName: "Mac")]
        let c = controller(store, connector); c.activate()
        await eventually { c.phase == .disconnected(hostName: "Mac", reason: .credentialsUnavailable) }
        XCTAssertEqual(connector.requests.count, 0); XCTAssertEqual(store.networkCreates, 0)
        XCTAssertEqual(store.secret?.count, 31); XCTAssertEqual(store.records.count, 1)
        c.deactivate()
    }
}

extension PeerControllerTests {
    func signedLink(key: SoftwareDeviceSigner, revision: UInt64, endpoint: UInt8) throws -> FixturePairingLink {
        let original = try link()
        var root = try JSONSerialization.jsonObject(with: original.publicRecord.canonicalJSON()) as! [String: Any]
        let hostID = original.publicRecord.binding.hostID, publicKey = key.key.publicKey.x963Representation
        let endpointID = try Curve25519.Signing.PrivateKey(rawRepresentation: Data(repeating: endpoint, count: 32)).publicKey.rawRepresentation
        let transcript = try PeerIdentity.bindingTranscript(hostID: hostID, publicKey: publicKey, endpointID: endpointID, revision: revision)
        root["binding"] = ["hostId": hostID, "publicKey": publicKey.base64URLEncoded, "endpointId": endpointID.base64URLEncoded,
            "revision": String(revision), "signature": try key.key.signature(for: transcript).rawRepresentation.base64URLEncoded]
        root.removeValue(forKey: "v")
        root.removeValue(forKey: "minimumRevision")
        root["invitation"] = original.code.invitation.base64URLEncoded; root["hostName"] = "Mac"
        root["role"] = "controller"; root["expiresUnixMs"] = "0"
        return try FixturePairingLink.fromJSON(JSONSerialization.data(withJSONObject: root))
    }
    func testRePairRejectsChangedPinsBeforeProofAndPreservesRecordAndKeys() async throws {
        let key = SoftwareDeviceSigner(), pinned = try signedLink(key: key, revision: 4, endpoint: 1)
        let rejected = [try signedLink(key: SoftwareDeviceSigner(), revision: 5, endpoint: 1),
                        try signedLink(key: key, revision: 3, endpoint: 1), try signedLink(key: key, revision: 4, endpoint: 2)]
        for candidate in rejected {
            let store = PeerMemoryStore(), connector = ScriptedPeerConnector()
            let original = PairingRecord(peer: pinned.publicRecord, deviceID: "device", hostName: "Mac", alias: "Alias")
            store.records = [original]; store.secret = Data(repeating: 3, count: 32)
            connector.pairingBinding = candidate.publicRecord.binding
            let c = controller(store, connector); c.pair(with: candidate.code)
            await eventually { c.pairingFailure != nil || c.phase.looksConnected }
            XCTAssertEqual(c.pairingFailure, .identityMismatch)
            // The old pin is checked after dialing. The prior session may then reconnect.
            let pairingRequests = connector.requests.filter { $0.target.createsCredentials }
            XCTAssertEqual(pairingRequests.count, 1)
            XCTAssertEqual(store.records.first?.peer, original.peer); XCTAssertEqual(store.records.first?.alias, "Alias")
            XCTAssertEqual(store.secret, Data(repeating: 3, count: 32)); XCTAssertEqual(store.networkCreates, 0)
            c.deactivate()
        }
    }
    func testRePairAcceptsSameBindingAndStrictlyNewerEndpoint() async throws {
        let key = SoftwareDeviceSigner(), pinned = try signedLink(key: key, revision: 4, endpoint: 1)
        for candidate in [pinned, try signedLink(key: key, revision: 5, endpoint: 2)] {
            let store = PeerMemoryStore(), connector = ScriptedPeerConnector()
            store.records = [PairingRecord(peer: pinned.publicRecord, deviceID: "device", hostName: "Mac", alias: "Alias")]
            connector.pairingBinding = candidate.publicRecord.binding
            let c = controller(store, connector); c.pair(with: candidate.code)
            await eventually { c.phase.looksConnected }
            XCTAssertNil(c.pairingFailure); XCTAssertEqual(store.records.last?.peer, candidate.publicRecord)
            XCTAssertEqual(store.records.last?.alias, "Alias"); c.deactivate()
        }
    }
    func testConcreteFramingFailuresAreTerminalAndPairingShowsIncompatible() async throws {
        let (trusted, valid, _) = try PeerHandshakeTests().fixture()
        for index in 0..<2 {
            var challenge = valid
            if index == 0 { challenge.version = 2 } else { challenge.capabilities.maxFrameBytes = 0 }
            let concrete: any Error
            do {
                _ = try PeerHandshake.context(challenge: challenge, trusted: trusted, remoteEndpoint: trusted.endpointID,
                    localEndpoint: Data(repeating: 9, count: 32), exporter: Data(repeating: 8, count: 32), deviceID: "device")
                return XCTFail("real challenge unexpectedly accepted")
            } catch { concrete = error }
            XCTAssertEqual(concrete as? PeerFraming.Error, index == 0 ? .incompatibleVersion(2) : .invalidCapabilities)
            let store = PeerMemoryStore(), connector = ScriptedPeerConnector()
            store.secret = Data(repeating: 3, count: 32)
            store.records = [PairingRecord(peer: try link().publicRecord, deviceID: "device", hostName: "Mac")]
            connector.failure = concrete
            let c = controller(store, connector); c.activate()
            await eventually { if case .disconnected = c.phase { true } else { false } }
            XCTAssertEqual(c.phase, .disconnected(hostName: "Mac", reason: .incompatibleHost))
            XCTAssertEqual(connector.requests.count, 1); XCTAssertEqual(store.records.count, 1); c.deactivate()
            let pairingStore = PeerMemoryStore(), pairingConnector = ScriptedPeerConnector(); pairingConnector.failure = concrete
            let pairing = controller(pairingStore, pairingConnector); pairing.pair(with: try link().code)
            await eventually { pairing.pairingFailure != nil }
            XCTAssertEqual(pairing.pairingFailure, .incompatibleHost)
            pairing.deactivate()
        }
    }
}
