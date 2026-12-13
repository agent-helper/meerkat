import Foundation
import Testing
import MeerkatIroh

struct PrivateConfigurationTests {
    @Test func packagedStaticABIAcceptsExplicitRelayRoot() async throws {
        // Public DER from a dedicated test root. No listener or trust-store changes.
        let root = try #require(Data(base64Encoded: """
        MIIBVzCB/qADAgECAgkA//JZqXdIEIkwCgYIKoZIzj0EAwIwJzElMCMGA1UEAwwcTWVlcmthdCBz
        dGF0aWMgQUJJIHRlc3Qgcm9vdDAeFw0yNjExMTAwODUwNDJaFw0zNjExMDcwODUwNDJaMCcxJTAj
        BgNVBAMMHE1lZXJrYXQgc3RhdGljIEFCSSB0ZXN0IHJvb3QwWTATBgcqhkjOPQIBBggqhkjOPQMB
        BwNCAATJSyNxf0T6prqRdHwS4oow+8r0eH6knRnmwHDhdQTCzCGqNzGGYR6bAqQX7VeJQ9chMj7I
        OfG0t5O0G85m8r2KoxMwETAPBgNVHRMBAf8EBTADAQH/MAoGCCqGSM49BAMCA0gAMEUCIQCxUJHW
        yM/JaQWBSkRO3qzgFq1hwBaBe3+wZpG152QT3wIgPxwTrR0ZPwu/ZK0qjzvG5LR/HxI+dZB+DpKY
        8f5cgqg=
        """.replacingOccurrences(of: "\n", with: "")))
        let endpoint = try await Endpoint.bind(options: EndpointOptions(
            preset: presetMinimal(), bindAddr: "127.0.0.1:0", disablePortMapping: true,
            systemDnsOnly: true, singleBind: true, relayMode: RelayMode.disabled(), relayCaDer: root))
        #expect(endpoint.boundSockets().count == 1)
        try await endpoint.close()
    }

    @Test(arguments: [Data(), Data([1, 2, 3])])
    func packagedStaticABIRejectsInvalidExplicitRelayRoots(root: Data) async {
        await #expect(throws: IrohError.self) {
            let endpoint = try await Endpoint.bind(options: EndpointOptions(
                preset: presetMinimal(), relayMode: RelayMode.disabled(), relayCaDer: root))
            try await endpoint.close()
        }
    }

    @Test func rejectsMalformedRootBoundToRelayOrigin() async {
        await #expect(throws: IrohError.self) {
            let endpoint = try await Endpoint.bind(options: EndpointOptions(
                preset: presetMinimal(), relayMode: RelayMode.disabled(),
                relayCaRoots: ["https://192.168.1.20:8443": Data([1, 2, 3])]))
            try await endpoint.close()
        }
    }

    @Test func packagedStaticABIProvidesPrivateDNSAndExplicitCancellation() async throws {
        let endpoint = try await Endpoint.bind(options: EndpointOptions(
            preset: presetMinimal(), bindAddr: "127.0.0.1:0", disablePortMapping: true,
            systemDnsOnly: true, singleBind: true, secretKey: Data(repeating: 71, count: 32),
            alpns: [Data("meerkat/1".utf8)], relayMode: RelayMode.disabled()))
        #expect(endpoint.boundSockets().count == 1)
        #expect(endpoint.boundSockets().allSatisfy { $0.hasPrefix("127.0.0.1:") })
        let cancellation = CancellationHandle()
        cancellation.cancel()
        do {
            _ = try await endpoint.connectCancellable(
                addr: EndpointAddr(id: endpoint.id(), relayUrl: nil, addresses: ["127.0.0.1:9"]),
                alpn: Data("meerkat/1".utf8), cancel: cancellation)
            Issue.record("pre-cancelled operation unexpectedly connected")
        } catch let error as IrohError {
            #expect(error.kind() == .cancelled)
        }
        // This is an otherwise idle endpoint; no interrupted graceful drain.
        try await endpoint.close()
    }
}
