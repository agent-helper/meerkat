import Foundation
import MeerkatIroh
import Testing
@testable import MeerkatKit

struct PeerServiceTests {
    func welcome(_ mutate: (inout Meerkat_V1_ServiceWelcome) -> Void = { _ in }) throws -> Data {
        var value = Meerkat_V1_ServiceWelcome()
        value.requestID = "request"; value.profile = .mobile; value.role = .controller
        value.identity.hostID = "host"; value.identity.epoch = "epoch"; value.identity.protocolRevision = PeerMobileService.protocolRevision
        value.hostName = "Mac"; mutate(&value)
        var message = Meerkat_V1_HostMessage(); message.serviceWelcome = value
        var frame = Meerkat_V1_Frame(); frame.body = try message.serializedData()
        return try frame.serializedData()
    }
    @Test func strictMobileWelcomeBeforeSoleBusinessReader() async throws {
        let transport = FakeTransport(replies: [try welcome()])
        let ready = try await PeerMobileService.open(over: transport, hostID: "host", expectedRole: .controller, requestID: "request")
        #expect(ready.relayQadPorts.isEmpty)
        #expect(ready.epoch == "epoch"); #expect(ready.role == .controller); #expect(ready.hostName == "Mac")
        #expect(transport.sent.count == 1)
        let frame = try Meerkat_V1_Frame(serializedBytes: transport.sent[0])
        let hello = try Meerkat_V1_ClientMessage(serializedBytes: frame.body).serviceHello
        #expect(hello.requestID == "request"); #expect(hello.profile == .mobile); #expect(hello.protocolRevision == 3)
    }
    @Test func welcomeAcceptsOnlyUniqueExactRoutesAndValidPorts() async throws {
        let valid = "https://relay.example:8443/"
        let duplicate = "https://duplicate.example/"
        let invalid = "https://invalid.example/"
        for ports in [
            [(valid, 12345), (duplicate, 23456), (duplicate, 0), (invalid, 65536)],
            [(valid, 12345), ("https://unknown.example/", 54321), ("https://similar.example", 54321)]
        ] {
            let reply = try welcome { $0.relayQad.ports = ports.map(qadPort) }
            let ready = try await PeerMobileService.open(over: FakeTransport(replies: [reply]), hostID: "host",
                expectedRole: .controller, requestID: "request", relays: [valid, duplicate, invalid, "https://similar.example/"])
            #expect(ready.relayQadPorts == [valid: 12345])
        }
    }
    @Test func authenticatedWelcomeReportsManagedPendingWithoutChangingBusinessRole() async throws {
        let reply = try welcome {
            $0.managedConnection.controlOrigin = "https://control.example"
            $0.managedConnection.deploymentID = "deployment-1"
            $0.managedConnection.relayUrls = ["https://relay.example/"]
            $0.managedConnection.relayReady = false
        }
        let ready = try await PeerMobileService.open(over: FakeTransport(replies: [reply]), hostID: "host",
            expectedRole: .controller, requestID: "request")
        #expect(ready.role == .controller)
        #expect(ready.managed?.origin == "https://control.example")
        #expect(ready.managedRelays == ["https://relay.example/"])
        #expect(ready.managedRelayReady == false)
    }
    @Test func oversizedQadListDoesNotAffectWelcome() async throws {
        let relay = "https://relay.example/"
        let reply = try welcome {
            $0.relayQad.ports = [qadPort(relay, 12345)] + (1...4).map {
                qadPort("https://ignored\($0).example/", 12345)
            }
        }
        let ready = try await PeerMobileService.open(over: FakeTransport(replies: [reply]), hostID: "host",
            expectedRole: .controller, requestID: "request", relays: [relay])
        #expect(ready.relayQadPorts.isEmpty)
    }
    private func qadPort(_ url: String, _ port: Int) -> Meerkat_V1_RelayQadPort {
        var hint = Meerkat_V1_RelayQadPort()
        hint.relayURL = url
        hint.udpPort = UInt32(port)
        return hint
    }
    @Test func refusesEveryUntrustedWelcomeField() async throws {
        let mutations: [(inout Meerkat_V1_ServiceWelcome) -> Void] = [
            { $0.requestID = "other" }, { $0.profile = .desktop }, { $0.identity.hostID = "other" },
            { $0.identity.epoch = "" }, { $0.identity.protocolRevision = 1 }, { $0.identity.protocolRevision = 2 }, { $0.identity.protocolRevision = 4 }, { $0.role = .unspecified }, { $0.role = .owner }
        ]
        for mutate in mutations {
            let transport = FakeTransport(replies: [try welcome(mutate)])
            await #expect(throws: (any Error).self) {
                try await PeerMobileService.open(over: transport, hostID: "host", expectedRole: .controller, requestID: "request")
            }
        }
    }
}

extension PeerServiceTests {
    @Test func explicitPeerRefusalsHaveStableCategories() throws {
        var control = Meerkat_V1_PeerControl()
        for code in [Meerkat_V1_PeerErrorCode.unauthenticated, .forbidden] {
            control.error.code = code
            #expect(throws: PeerHandshake.Error.authenticationRejected) { try PeerHandshake.checkError(control) }
        }
        control.error.code = .incompatible
        #expect(throws: PeerHandshake.Error.incompatibleProtocol) { try PeerHandshake.checkError(control) }
        control.error.code = .resourceLimit
        #expect(throws: PeerHandshake.Error.resourceLimit) { try PeerHandshake.checkError(control) }
    }
}

extension PeerServiceTests {
    final class DialProbe: @unchecked Sendable {
        let lock = NSLock()
        var relaySets: [[String]] = []
        func dial(_ address: MeerkatIroh.EndpointAddr) throws -> MeerkatIroh.Connection {
            lock.withLock { relaySets.append(address.relayUrls()) }
            throw TransportError.failed("intentional dial boundary stop")
        }
        var snapshot: [[String]] { lock.withLock { relaySets } }
    }
    @Test func actualConnectorSuppliesCompleteTwoToFourRelayHintsToOnePackagedAddressAndDial() async throws {
        let fixture = try PeerPairingLinkTests().fixtures().cases[0].json
        for count in 2...4 {
            let relays = (0..<count).map { "https://r\($0).example/" }
            var json = try JSONSerialization.jsonObject(with: Data(fixture.utf8)) as! [String: Any]; json["relays"] = relays
            let record = try FixturePairingLink.fromJSON(JSONSerialization.data(withJSONObject: json)).publicRecord
            let probe = DialProbe()
            let pool = PeerEndpointPool(bind: { _ in MeerkatIroh.Endpoint(noHandle: .init()) }, insert: { _, _ in })
            let connector = PeerConnector(pool: pool, resolver: PeerDNSResolver(lookup: { _, _ in [] }), timeout: .seconds(2), dial: { _, address, _ in try probe.dial(address) })
            let request = PeerSessionRequest(target: .reconnect(record, deviceID: "device"), networkSecret: Data(repeating: 6, count: 32), signer: SoftwareDeviceSigner(), device: DeviceInfo(name: "Phone", model: "test"))
            await #expect(throws: (any Error).self) { try await connector.establish(request, onPath: { _ in }) }
            #expect(probe.snapshot.count == 1); #expect(Set(probe.snapshot[0]) == Set(relays))
        }
    }
}
