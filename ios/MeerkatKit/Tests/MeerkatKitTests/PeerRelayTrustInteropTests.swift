#if os(macOS)
import Foundation
import MeerkatIroh
import XCTest
@testable import MeerkatKit

@MainActor
final class PeerRelayTrustInteropTests: XCTestCase {
    private struct Fixture: Decodable {
        let pairingLink: String
        let root: Data
        let wrongRoot: Data
        let wrongRootURL: String
        let absentRootURL: String
        let wrongNameURL: String
    }

    func testPrivateRelayTrustWithRealMobilePairingAndReconnect() async throws {
        guard let path = ProcessInfo.processInfo.environment["MEERKAT_APPLE_RELAY_FIXTURE"] else {
            throw XCTSkip("requires the isolated Apple relay fixture runner")
        }
        let fixture = try JSONDecoder().decode(Fixture.self, from: Data(contentsOf: URL(fileURLWithPath: path)))
        let link = try PeerPairingLink.parse(fixture.pairingLink)
        XCTAssertTrue(link.addresses.isEmpty)
        let relay = try XCTUnwrap(link.relays.first)

        let directory = URL.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let trustStore = RelayTrustStore(directory: directory)
        for (url, root) in [
            (fixture.wrongRootURL, fixture.wrongRoot as Data?),
            (fixture.absentRootURL, nil),
            (fixture.wrongNameURL, fixture.root as Data?),
        ] {
            let store = PeerMemoryStore()
            if let root { try approve(root, for: url, in: trustStore) }
            let client = controller(store: store, trustStore: trustStore, timeout: .seconds(3))
            defer { client.deactivate() }
            let candidate = PeerPairingLink(endpointID: link.endpointID, bindingDigest: link.bindingDigest,
                invitation: link.invitation, addresses: [], relays: [url])
            client.pair(with: candidate)
            try await until { client.pairingFailure != nil }
            XCTAssertTrue(store.records.isEmpty, "TLS rejection must leave no paired Host")
            XCTAssertNil(client.activeHostID)
        }

        let store = PeerMemoryStore()
        try approve(fixture.root, for: relay, in: trustStore)
        let client = controller(store: store, trustStore: trustStore, timeout: .seconds(15))
        defer { client.deactivate() }
        client.pair(with: link)
        try await until {
            if case .connected = client.phase { return client.currentRoute == .relay(host: relay) }
            return false
        }
        XCTAssertEqual(client.authenticatedRole, .controller)
        XCTAssertEqual(store.records.last?.peer.binding.endpointID, link.endpointID)
        let deviceID = try XCTUnwrap(store.records.last?.deviceID)
        _ = try await loadOptions { try await client.bridge.send($0) }
        client.deactivate()

        let restarted = controller(store: store, trustStore: RelayTrustStore(directory: directory), timeout: .seconds(15))
        defer { restarted.deactivate() }
        restarted.activate()
        try await until {
            if case .connected = restarted.phase { return restarted.currentRoute == .relay(host: relay) }
            return false
        }
        XCTAssertEqual(store.records.last?.deviceID, deviceID)
        _ = try await loadOptions { try await restarted.bridge.send($0) }
    }

    private func approve(_ root: Data, for relay: String, in store: RelayTrustStore) throws {
        let origin = String(try normalizeRelay(relay).dropLast())
        let data = try JSONSerialization.data(withJSONObject: ["version": 1, "origin": origin, "ca_der": root.base64EncodedString()])
        try store.approve(RelayTrustBundle(data: data), replacing: nil)
    }

    private func controller(store: PeerMemoryStore, trustStore: RelayTrustStore, timeout: Duration) -> ConnectionController {
        let pool = PeerEndpointPool(bind: { config in
            // Host listens on IPv4 loopback. An IPv6-only UDP bind prevents
            // the local fixture from winning via the Host's direct IPv4 path.
            var isolated = try PeerEndpointConfiguration(networkSecret: config.networkSecret, bindAddress: "[::1]:0")
            isolated.trustedRelayRoots = config.trustedRelayRoots
            return try await isolated.bind()
        }, insert: { try await $0.insertRelay(config: $1) }, trustStore: trustStore)
        return ConnectionController(store: store, device: DeviceInfo(name: "Apple relay fixture", model: "macOS"),
            peerConnector: PeerConnector(pool: pool, resolver: PeerDNSResolver(), timeout: timeout,
                capabilities: .init(maxFrameBytes: PeerFraming.maxFrameBytes, maxBulkStreams: 4)))
    }

    private func until(_ predicate: @MainActor () -> Bool) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(20))
        while ContinuousClock.now < deadline {
            if predicate() { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        throw TransportError.timedOut
    }
}
#endif
