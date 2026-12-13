import CryptoKit
import Foundation
import Testing
@testable import MeerkatKit

struct PeerIdentityTests {
    private let endpoint = Data(repeating: 1, count: 32)
    private let key = Data(repeating: 4, count: 65)
    private let caps = PeerFraming.Capabilities(maxFrameBytes: 1048576, maxBulkStreams: 2)

    private func auth(_ fields: [Data]? = nil, deviceID: String = "device-test", version: UInt32 = 1,
                      capabilities: PeerFraming.Capabilities? = nil) throws -> Data {
        let fields = fields ?? (1...5).map { Data(repeating: UInt8($0), count: 32) }
        return try PeerIdentity.authTranscript(hostEndpoint: fields[0], clientEndpoint: fields[1], nonce: fields[2],
            exporter: fields[3], connectionID: fields[4], deviceID: deviceID, capabilities: capabilities ?? caps, version: version)
    }

    @Test func bindingRejectsMalformedFieldsAndCountsUTF8Bytes() throws {
        for size in [0, 64, 66] {
            #expect(throws: PeerIdentity.Error.self) {
                try PeerIdentity.bindingTranscript(hostID: "host", publicKey: Data(repeating: 4, count: size), endpointID: endpoint, revision: 1)
            }
        }
        for size in [0, 31, 33] {
            #expect(throws: PeerIdentity.Error.self) {
                try PeerIdentity.bindingTranscript(hostID: "host", publicKey: key, endpointID: Data(repeating: 1, count: size), revision: 1)
            }
        }
        #expect(throws: PeerIdentity.Error.self) {
            try PeerIdentity.bindingTranscript(hostID: "host", publicKey: key, endpointID: endpoint, revision: 0)
        }
        for host in ["", String(repeating: "a", count: 1025), String(repeating: "界", count: 342)] {
            #expect(throws: PeerIdentity.Error.self) {
                try PeerIdentity.bindingTranscript(hostID: host, publicKey: key, endpointID: endpoint, revision: 1)
            }
        }
        _ = try PeerIdentity.bindingTranscript(hostID: String(repeating: "a", count: 1024), publicKey: key, endpointID: endpoint, revision: UInt64.max)
        #expect(throws: PeerIdentity.Error.self) {
            try PeerIdentity.bindingTranscript(hostID: "host", publicKey: Data(repeating: 3, count: 65), endpointID: endpoint, revision: 1)
        }
    }

    @Test func authRejectsMalformedFieldsVersionAndCapabilities() throws {
        for index in 0..<5 {
            for size in [31, 33] {
                var fields = (1...5).map { Data(repeating: UInt8($0), count: 32) }
                fields[index] = Data(repeating: 1, count: size)
                #expect(throws: PeerIdentity.Error.self) { try auth(fields) }
            }
        }
        for version: UInt32 in [0, 2, UInt32.max] {
            #expect(throws: PeerIdentity.Error.self) { try auth(version: version) }
        }
        for name in [String(repeating: "a", count: 257), String(repeating: "界", count: 86)] {
            #expect(throws: PeerIdentity.Error.self) { try auth(deviceID: name) }
        }
        _ = try auth(deviceID: String(repeating: "a", count: 256))
        for invalid in [PeerFraming.Capabilities(maxFrameBytes: 0, maxBulkStreams: 1),
                        .init(maxFrameBytes: 134217729, maxBulkStreams: 1),
                        .init(maxFrameBytes: 1, maxBulkStreams: 5)] {
            #expect(throws: PeerIdentity.Error.self) { try auth(capabilities: invalid) }
        }
    }

    @Test func pairMatchesSharedFixtureAndRequiresPairingContext() throws {
        let context = try auth(deviceID: "")
        let invitation = Data(repeating: 6, count: 16)
        let encoded = try PeerIdentity.pairTranscript(context: context, invitation: invitation, publicKey: key, name: "device-test")
        let file = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../proto/fixtures/connectivity/pair.bin").standardizedFileURL
        #expect(encoded == (try Data(contentsOf: file)))
        for invalid in [try auth(), Data(), context + Data([0]), context.dropLast()] {
            #expect(throws: PeerIdentity.Error.self) {
                try PeerIdentity.pairTranscript(context: invalid, invitation: invitation, publicKey: key, name: "device-test")
            }
        }
        #expect(throws: PeerIdentity.Error.self) {
            try PeerIdentity.pairTranscript(context: context, invitation: invitation.dropLast(), publicKey: key, name: "device-test")
        }
        #expect(throws: PeerIdentity.Error.self) {
            try PeerIdentity.pairTranscript(context: context, invitation: invitation, publicKey: key.dropLast(), name: "device-test")
        }
        for name in ["", String(repeating: "界", count: 86)] {
            #expect(throws: PeerIdentity.Error.self) {
                try PeerIdentity.pairTranscript(context: context, invitation: invitation, publicKey: key, name: name)
            }
        }
        // Same-size wrong version/capability context must not be signed either.
        var wrongVersion = context
        wrongVersion[23] = 2
        var wrongCaps = context
        wrongCaps[wrongCaps.count - 1] = 5
        for invalid in [wrongVersion, wrongCaps] {
            #expect(throws: PeerIdentity.Error.self) {
                try PeerIdentity.pairTranscript(context: invalid, invitation: invitation, publicKey: key, name: "device-test")
            }
        }
    }

    @Test func verificationRejectsMalformedKeyAndSignatureEncodings() throws {
        let message = try auth()
        let file = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../proto/fixtures/connectivity/signature.json").standardizedFileURL
        let fixture = try JSONDecoder().decode([String: String].self, from: Data(contentsOf: file))
        func hex(_ string: String) -> Data {
            let bytes = Array(string)
            return Data(stride(from: 0, to: bytes.count, by: 2).map {
                UInt8(String(bytes[$0...($0 + 1)]), radix: 16)!
            })
        }
        let validKey = hex(fixture["public_sec1_hex"]!)
        let validSignature = hex(fixture["signature_p1363_hex"]!)
        #expect(PeerIdentity.verify(publicKey: validKey, message: message, signature: validSignature))
        let derSignature = try P256.Signing.ECDSASignature(rawRepresentation: validSignature).derRepresentation
        #expect(!PeerIdentity.verify(publicKey: validKey, message: message, signature: derSignature))
        for size in [0, 63, 65, 70, 72] {
            #expect(!PeerIdentity.verify(publicKey: validKey, message: message, signature: Data(repeating: 1, count: size)))
        }
        for size in [0, 33, 64, 66] {
            #expect(!PeerIdentity.verify(publicKey: Data(repeating: 4, count: size), message: message, signature: validSignature))
        }
        #expect(!PeerIdentity.verify(publicKey: key, message: message, signature: validSignature))
        #expect(!PeerIdentity.verify(publicKey: validKey, message: message, signature: Data(repeating: 0, count: 64)))
    }
}
