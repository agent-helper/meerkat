import Foundation
import MeerkatIroh
import Security
import Testing
@testable import MeerkatKit

struct RelayTrustTests {
    // Public DER only. Two test CAs and one end-entity certificate.
    let first = "MIIBTjCB9KADAgECAgkA4FXLpCugoH4wCgYIKoZIzj0EAwIwGjEYMBYGA1UEAwwPTWVlcmthdCBUZXN0IENBMB4XDTI2MTIwMTA1NTAzN1oXDTI3MTIwMTA1NTAzN1owGjEYMBYGA1UEAwwPTWVlcmthdCBUZXN0IENBMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEncxDWqzqW9HYY2dLkXXDLlSEqrSAyyVmr5zNRQmgNKkOuszBBLz3aDkGldmziOErCxqhqdpIQ8HJY994VfiiqKMjMCEwDwYDVR0TAQH/BAUwAwEB/zAOBgNVHQ8BAf8EBAMCAQYwCgYIKoZIzj0EAwIDSQAwRgIhAKCeKVEuFFMKdoUJgDj0sgYZbpt9cg9FFjb/0Qg0aOG9AiEAiCjoM24FvM7wd+H1J34C/0OsBa+6YcBRvoj/VbhklpQ="
    let second = "MIIBKjCB0qADAgECAgkAxssrfGrHr74wCgYIKoZIzj0EAwIwETEPMA0GA1UEAwwGc2Vjb25kMB4XDTI2MTIwMTA1NTAzN1oXDTM2MTEyODA1NTAzN1owETEPMA0GA1UEAwwGc2Vjb25kMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEXhT/ikxfh2wqid9XuHXRgzdCXWfcxGVnfMcVhK4O2IrTwhrpSIdlvLxw0pNJlzx3HSbxlIgeNT4UQNoa1oUaB6MTMBEwDwYDVR0TAQH/BAUwAwEB/zAKBggqhkjOPQQDAgNHADBEAiBweEIUOkjBHaKXxxDEuGaKq1aH7Xcg89zomX9+5h95bgIgFG0dAuRCuiiZe69tB/v+AvMi9EogFSOleQ8iAxFammw="
    let leaf = "MIIBdDCCARqgAwIBAgIJAJ0u497kA4NAMAoGCCqGSM49BAMCMBoxGDAWBgNVBAMMD01lZXJrYXQgVGVzdCBDQTAeFw0yNjEyMDEwNTUwMzdaFw0yNzAzMDEwNTUwMzdaMB0xGzAZBgNVBAMMEk1lZXJrYXQgVGVzdCBSZWxheTBZMBMGByqGSM49AgEGCCqGSM49AwEHA0IABPHdMErcZMg6/W7+9iH236b9Ckgd4irREEE9+XarWIpwlUQ5Aw/p+LKVFOJA8rx+SOf4RsO+NypbcysC9smn86ujRjBEMAwGA1UdEwEB/wQCMAAwDgYDVR0PAQH/BAQDAgeAMBMGA1UdJQQMMAoGCCsGAQUFBwMBMA8GA1UdEQQIMAaHBH8AAAEwCgYIKoZIzj0EAwIDSAAwRQIgHF2x5SUMqPFna5Oy1+Xwct+Q1qm8CV7+McC9UaKMMpsCIQC76VhFwFqjms4I5xz/AZsqdJhcy/l2zKnrX01tu/p7rg=="

    let origin = "https://127.0.0.1:8443"

    func bundle(_ cert: String, origin: String) throws -> RelayTrustBundle {
        try RelayTrustBundle(data: JSONSerialization.data(withJSONObject: [
            "version": 1, "origin": origin, "ca_der": cert]))
    }

    @Test func bundleRequiresCanonicalOriginAndCertificateAuthority() throws {
        #expect(try bundle(first, origin: origin).origin == origin)
        for invalid in ["http://relay.example", "https://relay.example/path", "https://relay.example/", "https://User@relay.example",
                        "https://127.1", "https://127.0.0.1:08443", "https://relay.example:443", "https://RELAY.example", "https://relay.example?ignored"] {
            #expect(throws: (any Error).self) { try bundle(first, origin: invalid) }
        }
        for invalid in ["", "YQ==", String(repeating: "a", count: 34000), leaf] {
            #expect(throws: (any Error).self) { try bundle(invalid, origin: origin) }
        }
    }

    @Test func confirmationPersistenceAndPoolIsolation() async throws {
        let directory = URL.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = RelayTrustStore(directory: directory)
        let a = try bundle(first, origin: origin), b = try bundle(second, origin: origin)
        try store.approve(a, replacing: nil)
        #expect(try RelayTrustStore(directory: directory).certificates() == [origin: a.certificate])
        #expect(throws: (any Error).self) { try store.approve(b, replacing: nil) }

        let secret = Data(repeating: 42, count: 32)
        let pool = PeerEndpointPool(bind: { _ in Endpoint(noHandle: .init()) }, insert: { _, _ in }, trustStore: store)
        let publicLease = try await pool.acquire(secret: secret, relays: ["https://127.0.0.1:8444/"])
        let privateLease = try await pool.acquire(secret: secret, relays: [origin + "/"])
        #expect(publicLease.endpoint !== privateLease.endpoint)
        try store.approve(b, replacing: a.certificate)
        let rotatedLease = try await pool.acquire(secret: secret, relays: [origin + "/"])
        #expect(privateLease.endpoint !== rotatedLease.endpoint)
        #expect(throws: (any Error).self) { try store.remove(origin: origin, expected: a.certificate) }
        try store.remove(origin: origin, expected: b.certificate)
        let reset = try await pool.acquire(secret: secret, relays: [origin + "/"])
        #expect(reset.endpoint === publicLease.endpoint)
        withExtendedLifetime((reset, publicLease, privateLease, rotatedLease)) {}
    }

    @Test func managedTLSChecksOriginAndValidatesTheLeafNameAndChain() throws {
        let ca = try bundle(first, origin: origin)
        let leafDER = try #require(Data(base64Encoded: leaf))
        let cert = try #require(SecCertificateCreateWithData(nil, leafDER as CFData))
        let url = try #require(URL(string: origin))

        func accepted(root: Data, tlsHost: String, requestHost: String = "127.0.0.1", port: Int = 8443, proxy: Bool = false) throws -> Bool {
            var result: SecTrust?
            let policy = SecPolicyCreateSSL(true, tlsHost as CFString)
            #expect(SecTrustCreateWithCertificates(cert, policy, &result) == errSecSuccess)
            let trust = try #require(result)
            // Use a date within this public test chain's fixed validity interval.
            SecTrustSetVerifyDate(trust, Date(timeIntervalSince1970: 1796190637) as CFDate)
            let space = proxy
                ? URLProtectionSpace(proxyHost: requestHost, port: port, type: NSURLProtectionSpaceHTTPSProxy, realm: nil,
                                     authenticationMethod: NSURLAuthenticationMethodServerTrust)
                : URLProtectionSpace(host: requestHost, port: port, protocol: "https", realm: nil,
                                     authenticationMethod: NSURLAuthenticationMethodServerTrust)
            return ManagedControl.RelaySessionDelegate(origin: url, root: root).accepts(trust: trust, space: space)
        }

        #expect(try accepted(root: ca.certificate, tlsHost: "127.0.0.1"))
        #expect(try !accepted(root: ca.certificate, tlsHost: "127.0.0.1", proxy: true))
        #expect(try !accepted(root: ca.certificate, tlsHost: "wrong.example"))
        #expect(try !accepted(root: ca.certificate, tlsHost: "127.0.0.1", requestHost: "localhost"))
        #expect(try !accepted(root: ca.certificate, tlsHost: "127.0.0.1", port: 443))
        #expect(try !accepted(root: bundle(second, origin: origin).certificate, tlsHost: "127.0.0.1"))
    }
}
