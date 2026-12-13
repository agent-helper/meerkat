import Foundation
import Testing
@testable import MeerkatKit

struct PeerFramingTests {
    @Test func sharedLengthFixtures() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../proto/fixtures/connectivity/lengths.tsv").standardizedFileURL
        let lines = try String(contentsOf: root, encoding: .utf8).split(separator: "\n")
        for line in lines where !line.hasPrefix("#") {
            let fields = line.split(separator: " ")
            let hex = Array(fields[0])
            let bytes = stride(from: 0, to: hex.count, by: 2).map { UInt8(String(hex[$0...($0 + 1)]), radix: 16)! }
            let limit = UInt32(fields[1])!
            let expected = UInt32(fields[2])!
            if expected == 0 {
                #expect(throws: PeerFraming.Error.self) { try PeerFraming.decodeLengthPrefix(bytes, limit: limit) }
            } else {
                #expect(try PeerFraming.decodeLengthPrefix(bytes, limit: limit) == expected)
            }
        }
    }
    @Test func versionsKindsAndCapabilities() throws {
        #expect(throws: PeerFraming.Error.self) { try PeerFraming.validateVersion(2) }
        try PeerFraming.validateVersion(1)
        #expect(throws: PeerFraming.Error.self) { try PeerFraming.streamKind(0) }
        #expect(throws: PeerFraming.Error.self) { try PeerFraming.streamKind(99) }
        #expect(try PeerFraming.streamKind(1) == .control)
        #expect(try PeerFraming.streamKind(2) == .attachment)
        let native = PeerFraming.Capabilities(maxFrameBytes: 134217728, maxBulkStreams: 4)
        let web = PeerFraming.Capabilities(maxFrameBytes: 1048576, maxBulkStreams: 2)
        #expect(try PeerFraming.negotiate(native, web) == web)
        #expect(throws: PeerFraming.Error.self) {
            try PeerFraming.negotiate(native, .init(maxFrameBytes: 0, maxBulkStreams: 1))
        }
    }
    @Test func controlEnvelopeDisambiguatesMessageKinds() throws {
        let file = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../proto/fixtures/connectivity/control.tsv").standardizedFileURL
        for line in try String(contentsOf: file, encoding: .utf8).split(separator: "\n") {
            let fields = line.split(separator: " ")
            let hex = Array(fields[1])
            let data = Data(stride(from: 0, to: hex.count, by: 2).map { UInt8(String(hex[$0...($0 + 1)]), radix: 16)! })
            let envelope = try Meerkat_V1_PeerControl(serializedBytes: data)
            switch (fields[0], envelope.body) {
            case ("authenticate", .authenticate), ("pair", .pair), ("error", .error), ("frame", .frame): break
            default: Issue.record("wrong control envelope kind")
            }
        }
    }

    @Test func identityTranscriptsAndSignatureMatchRustFixture() throws {
        let folder = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../proto/fixtures/connectivity").standardizedFileURL
        let auth = try PeerIdentity.authTranscript(hostEndpoint: Data(repeating: 1, count: 32), clientEndpoint: Data(repeating: 2, count: 32), nonce: Data(repeating: 3, count: 32), exporter: Data(repeating: 4, count: 32), connectionID: Data(repeating: 5, count: 32), deviceID: "device-test", capabilities: .init(maxFrameBytes: 1048576, maxBulkStreams: 2))
        #expect(auth == (try Data(contentsOf: folder.appendingPathComponent("auth.bin"))))
        let binding = try PeerIdentity.bindingTranscript(hostID: "host-test", publicKey: Data(repeating: 4, count: 65), endpointID: Data(repeating: 1, count: 32), revision: 42)
        #expect(binding == (try Data(contentsOf: folder.appendingPathComponent("binding.bin"))))
        let fixture = try JSONDecoder().decode([String: String].self, from: Data(contentsOf: folder.appendingPathComponent("signature.json")))
        func hex(_ value: String) -> Data { let c = Array(value); return Data(stride(from: 0, to: c.count, by: 2).map { UInt8(String(c[$0...($0+1)]), radix: 16)! }) }
        let key = hex(fixture["public_sec1_hex"]!), signature = hex(fixture["signature_p1363_hex"]!)
        #expect(PeerIdentity.verify(publicKey: key, message: auth, signature: signature))
        var wrong = auth; wrong[wrong.count-1] ^= 1
        #expect(!PeerIdentity.verify(publicKey: key, message: wrong, signature: signature))
    }

}
