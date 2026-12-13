import Foundation
import MeerkatIroh
import Testing
@testable import MeerkatKit

struct ManagedConnectionTests {
    @Test func verifiesRoutesOnlyForPinnedEndpointAndDeployment() throws {
        let key = try SecretKey.fromBytes(bytes: Data(repeating: 73, count: 32))
        let endpoint = key.public().toBytes()
        let configuration = try ManagedConnection(origin: "https://control.example", deploymentID: "deployment-1")
        let now = Date(timeIntervalSince1970: 100)
        let route = try JSONSerialization.data(withJSONObject: [
            "endpoint_id": ManagedControl.endpointHex(endpoint), "revision": 7, "expires_unix_ms": 160_000,
            "direct": ["192.168.1.30:5000"], "relays": ["https://relay.example/"]
        ]).base64URLEncoded
        let transcript = Data(["meerkat-managed-route-v1", configuration.origin, configuration.deploymentID, route]
            .joined(separator: "\n").utf8)
        let signature = key.sign(message: transcript).toBytes().base64URLEncoded
        let response = try JSONEncoder().encode(["record": route, "signature": signature])

        let verified = try ManagedRoute.verify(response, configuration: configuration, endpoint: endpoint, minimumRevision: 7, now: now)
        #expect(verified.revision == 7)
        #expect(verified.addresses == [HostAddress(host: "192.168.1.30", port: 5000)])
        #expect(verified.relays == ["https://relay.example/"])
        #expect(throws: (any Error).self) {
            try ManagedRoute.verify(response, configuration: configuration, endpoint: endpoint, minimumRevision: 8, now: now)
        }
        #expect(throws: (any Error).self) {
            try ManagedRoute.verify(response, configuration: configuration, endpoint: endpoint, minimumRevision: 7, now: now.addingTimeInterval(60))
        }
        let differentDeployment = try ManagedConnection(origin: configuration.origin, deploymentID: "deployment-2")
        #expect(throws: (any Error).self) {
            try ManagedRoute.verify(response, configuration: differentDeployment, endpoint: endpoint, minimumRevision: 0, now: now)
        }
        let differentEndpoint = try SecretKey.fromBytes(bytes: Data(repeating: 74, count: 32)).public().toBytes()
        #expect(throws: (any Error).self) {
            try ManagedRoute.verify(response, configuration: configuration, endpoint: differentEndpoint, minimumRevision: 0, now: now)
        }
    }

    @Test func authenticatedConfigurationAndRouteWatermarkSurviveStorage() throws {
        let old = try FixturePairingLink.first().publicRecord
        #expect(try PeerHostRecord.fromJSON(old.canonicalJSON()).managed == nil)
        let configuration = try ManagedConnection(origin: "https://control.example", deploymentID: "deployment-1")
        let managed = try PeerHostRecord(binding: old.binding, addresses: old.addresses, relays: old.relays,
                                         managed: configuration, routeRevision: 12)
        #expect(try PeerHostRecord.fromJSON(managed.canonicalJSON()) == managed)
    }
}

extension ManagedConnectionTests {
    @Test func redeemProvesOwnershipOfTheDurableEndpointAndBindsHostAndTicket() async throws {
        let secret = Data(repeating: 75, count: 32)
        let key = try SecretKey.fromBytes(bytes: secret)
        let endpoint = key.public().toBytes()
        let host = try SecretKey.fromBytes(bytes: Data(repeating: 76, count: 32)).public().toBytes()
        let configuration = try ManagedConnection(origin: "https://control.example", deploymentID: "deployment-1")
        let nonce = Data(repeating: 17, count: 32).base64URLEncoded
        let client = ManagedControl { request, _ in
            let body = try JSONDecoder().decode([String: String].self, from: #require(request.httpBody))
            let endpointHex = ManagedControl.endpointHex(endpoint)
            #expect(body["endpoint_id"] == endpointHex)
            #expect(request.httpMethod == "POST")
            #expect(request.value(forHTTPHeaderField: "Authorization") == nil)
            if request.url?.absoluteString == configuration.origin + "/v1/managed/challenge" {
                #expect(body.count == 1)
                return try JSONEncoder().encode(["nonce": nonce, "deployment_id": configuration.deploymentID])
            }
            #expect(request.url?.absoluteString == configuration.origin + "/v1/managed/redeem")
            #expect(body["nonce"] == nonce)
            let payload = try #require(body["payload"])
            let signature = try Signature.fromBytes(bytes: Data.decodeBase64URL(#require(body["signature"]), count: 64))
            let transcript = ["meerkat-managed-v1", configuration.origin, configuration.deploymentID, "redeem", endpointHex, nonce, payload]
            try key.public().verify(message: Data(transcript.joined(separator: "\n").utf8), signature: signature)
            #expect(try JSONDecoder().decode([String: String].self, from: Data.decodeBase64URL(payload))
                == ["ticket": "test-ticket", "host_endpoint_id": ManagedControl.endpointHex(host)])
            return Data("{}".utf8)
        }
        try await client.redeem("test-ticket", configuration: configuration, endpoint: host, secret: secret)
    }
}

extension ManagedConnectionTests {
    @Test func missingLanRouteRedeemsBeforeDialingOnlyAdvertisedRelay() async throws {
        enum RelayDialStop: Error { case reached }
        let old = try FixturePairingLink.first().code
        let suffix = Data(#"{"origin":"https://control.example","deployment_id":"deployment-1","ticket":"test-ticket"}"#.utf8)
            .base64URLEncoded
        let relay = "https://relay.example/"
        let link = PeerPairingLink(endpointID: old.endpointID, bindingDigest: old.bindingDigest, invitation: old.invitation,
            addresses: [], relays: [relay], managed: try ManagedInvitation(encoded: suffix))
        let pool = PeerEndpointPool(bind: { _ in Endpoint(noHandle: .init()) }, insert: { _, _ in })
        let control = ManagedControl { request, _ in
            if request.url?.path.hasSuffix("/challenge") == true {
                return try JSONEncoder().encode(["nonce": Data(repeating: 1, count: 32).base64URLEncoded, "deployment_id": "deployment-1"])
            }
            #expect(request.url?.path.hasSuffix("/redeem") == true)
            return Data("{}".utf8)
        }
        let connector = PeerConnector(pool: pool, resolver: PeerDNSResolver(), timeout: .seconds(8),
            dial: { _, address, _ in
                #expect(address.relayUrls() == [relay])
                #expect(address.directAddresses().isEmpty)
                throw RelayDialStop.reached
            }, control: control)
        let request = PeerSessionRequest(target: .pair(link, pinned: []), networkSecret: Data(repeating: 80, count: 32),
            signer: SoftwareDeviceSigner(), device: DeviceInfo(name: "iPhone", model: "test"))
        await #expect(throws: RelayDialStop.reached) { try await connector.establish(request, onPath: { _ in }) }
    }

    @Test func lanPairingSkipsRedemptionAndSavesTheAuthenticatedOrigin() async throws {
        let host = try await PeerTransportTests.LoopbackHost()
        let signer = PeerHandshakeTests.Signer()
        let binding = try PeerBinding(wire: host.binding)
        let invitation = Data(repeating: 6, count: 16)
        let addresses = try host.endpoint.boundSockets().map(PeerPairingLink.directAddress)
        let suffix = Data(#"{"origin":"https://from-qr.example","deployment_id":"deployment-1","ticket":"unused-ticket"}"#.utf8)
            .base64URLEncoded
        let link = try PeerPairingLink(endpointID: binding.endpointID, bindingDigest: binding.digest(),
            invitation: invitation, addresses: addresses, relays: ["https://from-qr.example/"],
            managed: ManagedInvitation(encoded: suffix))
        let connector = PeerConnector(pool: PeerEndpointPool(), resolver: PeerDNSResolver(), timeout: .seconds(8),
            control: ManagedControl { _, _ in
                Issue.record("LAN pairing contacted the managed control origin")
                throw ManagedControl.Error.unavailable
            })
        let request = PeerSessionRequest(target: .pair(link, pinned: []), networkSecret: Data(repeating: 80, count: 32),
            signer: signer, device: DeviceInfo(name: "iPhone", model: "test"))
        let managed = try ManagedConnection(origin: "https://from-host.example", deploymentID: "deployment-2")
        let server = Task { try await serveWelcome(host, signer: signer, invitation: invitation, managed: managed) }
        defer { server.cancel() }

        let session = try await connector.establish(request, onPath: { _ in })
        defer { session.transport.close() }
        let connection = try await server.value
        defer { try? connection.close(errorCode: 0, reason: Data()) }
        let record = try #require(session.pairedRecord)
        #expect(record.managed?.origin == "https://from-host.example")
        #expect(record.relays == ["https://from-host.example/"])
        #expect(session.managedRelayReady == false)
        let stored = String(decoding: try record.canonicalJSON(), as: UTF8.self)
        #expect(!stored.contains("from-qr"))
        #expect(!stored.contains("unused-ticket"))
    }

    @Test func reconnectRacesSavedRouteWithVerifiedDirectoryForThePinnedHost() async throws {
        let host = try await PeerTransportTests.LoopbackHost()
        let signer = PeerHandshakeTests.Signer()
        let binding = try PeerBinding(wire: host.binding)
        let managed = try ManagedConnection(origin: "https://from-host.example", deploymentID: "deployment-2")
        let fixed = [HostAddress(host: "127.0.0.1", port: 9)]
        let saved = try PeerHostRecord(binding: binding, addresses: fixed, relays: [], managed: managed, routeRevision: 3)
        let record = try JSONSerialization.data(withJSONObject: [
            "endpoint_id": ManagedControl.endpointHex(binding.endpointID), "revision": 4,
            "expires_unix_ms": UInt64(Date().timeIntervalSince1970 * 1000) + 60_000,
            "direct": host.endpoint.boundSockets(), "relays": []
        ]).base64URLEncoded
        let signed = host.endpoint.secretKey().sign(message: Data(
            ["meerkat-managed-route-v1", managed.origin, managed.deploymentID, record].joined(separator: "\n").utf8))
        let control = ManagedControl { request, _ in
            if request.url?.path.hasSuffix("/challenge") == true {
                return try JSONEncoder().encode(["nonce": Data(repeating: 1, count: 32).base64URLEncoded, "deployment_id": managed.deploymentID])
            }
            #expect(request.url?.absoluteString == managed.origin + "/v1/managed/lookup")
            let proof = try JSONDecoder().decode([String: String].self, from: #require(request.httpBody))
            let payload = try Data.decodeBase64URL(#require(proof["payload"]))
            #expect(try JSONDecoder().decode([String: String].self, from: payload)
                == ["host_endpoint_id": ManagedControl.endpointHex(binding.endpointID)])
            return try JSONEncoder().encode(["record": record, "signature": signed.toBytes().base64URLEncoded])
        }
        let connector = PeerConnector(pool: PeerEndpointPool(), resolver: PeerDNSResolver(), timeout: .seconds(5),
            dial: { endpoint, address, cancel in
                // Both attempts share an Iroh endpoint, so the saved-route dial can
                // learn the directory's addresses and win despite its stale hint.
                // Make that route unavailable explicitly to exercise directory refresh.
                if address.directAddresses() == ["127.0.0.1:9"] {
                    throw PeerRouteFailure.unreachable
                }
                return try await PeerTransport.dialEndpoint(endpoint, address, cancel)
            }, control: control)
        let request = PeerSessionRequest(target: .reconnect(saved, deviceID: "test-device"), networkSecret: Data(repeating: 83, count: 32),
            signer: signer, device: DeviceInfo(name: "iPhone", model: "test"))
        let server = Task { try await serveWelcome(host, signer: signer, invitation: nil, managed: managed) }
        defer { server.cancel() }

        let session = try await connector.establish(request, onPath: { _ in })
        defer { session.transport.close() }
        let connection = try await server.value
        defer { try? connection.close(errorCode: 0, reason: Data()) }
        #expect(session.hostID == binding.hostID)
        #expect(session.refreshedRecord?.routeRevision == 4)
        #expect(try session.refreshedRecord?.addresses == host.endpoint.boundSockets().map(PeerPairingLink.directAddress))
        #expect(session.refreshedRecord?.binding == binding)
    }

    private func serveWelcome(_ host: PeerTransportTests.LoopbackHost, signer: PeerHandshakeTests.Signer,
                              invitation: Data?, managed: ManagedConnection) async throws -> Connection {
        let (connection, stream) = try await host.serve(signer: signer, invitation: invitation)
        let header = try await stream.recv().readExactCancellable(size: 4, cancel: CancellationHandle())
        let size = try PeerFraming.decodeLengthPrefix(Array(header), limit: 65536)
        let envelope = try await stream.recv().readExactCancellable(size: size, cancel: CancellationHandle())
        let helloFrame = try Meerkat_V1_Frame(serializedBytes: PeerControlFraming.unwrap(envelope, limit: 65536))
        let hello = try Meerkat_V1_ClientMessage(serializedBytes: helloFrame.body).serviceHello
        var reply = Meerkat_V1_HostMessage()
        reply.serviceWelcome.requestID = hello.requestID
        reply.serviceWelcome.profile = .mobile
        reply.serviceWelcome.identity.hostID = host.binding.hostID
        reply.serviceWelcome.identity.epoch = "test-epoch"
        reply.serviceWelcome.identity.protocolRevision = PeerMobileService.protocolRevision
        reply.serviceWelcome.role = .controller
        reply.serviceWelcome.managedConnection.controlOrigin = managed.origin
        reply.serviceWelcome.managedConnection.deploymentID = managed.deploymentID
        reply.serviceWelcome.managedConnection.relayUrls = [managed.origin + "/"]
        var frame = Meerkat_V1_Frame()
        frame.body = try reply.serializedData()
        try await stream.send().writeAllCancellable(
            buf: PeerControlFraming.wrap(frame.serializedData(), limit: 65536), cancel: CancellationHandle())
        return connection
    }

}
