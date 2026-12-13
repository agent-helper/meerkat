import Foundation
import MeerkatIroh
import Testing
@testable import MeerkatKit

struct FixturePairingLink {
    let publicRecord: PeerHostRecord
    let code: PeerPairingLink

    static func fromJSON(_ bytes: Data) throws -> Self {
        let root = try StrictJSON.parse(bytes, limit: 8192).object(
            keys: ["binding", "addresses", "relays", "invitation", "hostName", "role", "expiresUnixMs"])
        let record = try PeerHostRecord(binding: PeerBinding(value: root["binding"]!),
            addresses: PeerHostRecord.addresses(root["addresses"]!), relays: PeerHostRecord.relays(root["relays"]!))
        let invitation = try Data.decodeBase64URL(root["invitation"]!.string())
        return try Self(publicRecord: record, code: PeerPairingLink(endpointID: record.binding.endpointID,
            bindingDigest: record.binding.digest(), invitation: Data(invitation.prefix(16)),
            addresses: record.addresses, relays: record.relays))
    }

    static func first() throws -> Self {
        try fromJSON(Data(PeerPairingLinkTests().fixtures().cases[0].json.utf8))
    }
}

struct PeerPairingLinkTests {
    struct Vector: Decodable { let name: String; let json: String; let accept: Bool }
    struct Update: Decodable { let name: String; let currentRecord: StrictJSON.Value; let candidateBinding: StrictJSON.Value; let accept: Bool }
    struct Fixtures: Decodable { let cases: [Vector]; let recordCases: [Vector]; let bindingUpdates: [Update] }
    func fixtures() throws -> Fixtures {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        return try JSONDecoder().decode(Fixtures.self, from: Data(contentsOf: root.appendingPathComponent("proto/fixtures/connectivity/pairing.json")))
    }
    @Test func parsesCompactPairingVectors() throws {
        struct Case: Decodable {
            let name: String
            let link: String
            let binding: PeerBinding
            let invitation: String
            let addresses: [HostAddress]
            let relays: [String]
        }
        struct Vectors: Decodable { let cases: [Case] }
        let path = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../proto/fixtures/connectivity/compact-pairing.json").standardizedFileURL
        let vectors = try JSONDecoder().decode(Vectors.self, from: Data(contentsOf: path))
        #expect(vectors.cases.count == 3)
        for vector in vectors.cases {
            let link = try PeerPairingLink.parse(vector.link)
            let suffix = Data(#"{"origin":"https://control.example.com","deployment_id":"deployment-1","ticket":"ticket-1"}"#.utf8).base64URLEncoded
            let managed = try PeerPairingLink.parse(vector.link + "." + suffix)
            #expect(managed.managed?.configuration.origin == "https://control.example.com")
            #expect(managed.managed?.ticket == "ticket-1")
            let verified = try managed.verifiedRecord(binding: vector.binding, pinned: [])
            #expect(verified.managed == nil)
            #expect(try PeerHostRecord.fromJSON(verified.canonicalJSON()) == verified)
            #expect(link.endpointID == vector.binding.endpointID, Comment(rawValue: vector.name))
            #expect(link.invitation == (try Data.decodeBase64URL(vector.invitation, count: 16)))
            let record = try link.verifiedRecord(binding: vector.binding, pinned: [])
            #expect(record.binding == vector.binding)
            #expect(record.addresses == vector.addresses)
            #expect(record.relays == vector.relays)
            for malformed in [vector.link + "=", vector.link + "A", vector.link.replacingOccurrences(of: "pair#", with: "pair?x=1#")] {
                #expect(throws: PairingLinkError.self) { try PeerPairingLink.parse(malformed) }
            }
        }
    }
    @Test func existingEndpointPinRejectsDifferentHostIDEvenWhenAnotherPinMatches() throws {
        let (_, challenge, signer) = try PeerHandshakeTests().fixture()
        let binding = try PeerBinding(wire: challenge.binding)
        var other = challenge.binding
        other.hostID = "another-host"
        let input = try PeerIdentity.bindingTranscript(hostID: other.hostID, publicKey: other.hostPublicKey,
            endpointID: other.endpointID, revision: other.revision)
        other.signature = try signer.key.signature(for: input).rawRepresentation
        let otherPin = try PeerBinding(wire: other)
        let link = try PeerPairingLink(endpointID: binding.endpointID, bindingDigest: binding.digest(),
            invitation: Data(repeating: 7, count: 16), addresses: [], relays: ["https://relay.example.com/"])
        #expect(throws: PeerHandshake.Error.untrustedIdentity) {
            try link.verifiedRecord(binding: binding, pinned: [binding, otherPin])
        }
    }
    @Test func normalizesIPv4CompatibleDirectAddressLikeRust() throws {
        #expect(try normalizeHost("::c000:201") == "::c000:201")
        #expect(try normalizeHost("::192.0.2.1") == "::c000:201")
        #expect(try normalizeHost("::ffff:c000:201") == "::ffff:192.0.2.1")
    }
    @Test func rejectsNoncanonicalRelayAuthority() throws {
        // An IP authority with shortened IPv4 or expanded IPv6 has another
        // canonical spelling and could otherwise bypass deduplication.
        let links = [
            "meerkat://pair#QE4XODVIPULV6VVDKRTMGTD6ZTFY3CURWTXDPIS56YHVXD6JWOKJB4C43JHGQQSEGO7WKK6WLGXRX2ICRMKJ7KAZ5GYV7F5AGSDQMKQAAEBAGBAFAYDQQCIKBMGA2DQPBIYTENZOGE",
            "meerkat://pair#QE4XODVIPULV6VVDKRTMGTD6ZTFY3CURWTXDPIS56YHVXD6JWOKJB4C43JHGQQSEGO7WKK6WLGXRX2ICRMKJ7KAZ5GYV7F5AGSDQMKQAAEBAGBAFAYDQQCIKBMGA2DQPFZNTEMBQGE5DAZDCHA5DAORQHIYDUMB2GA5DEXI",
        ]
        for link in links {
            #expect(throws: PairingLinkError.malformed) { try PeerPairingLink.parse(link) }
        }
    }
    @Test func allSharedRecordAndBindingUpdateVectors() throws {
        let fixtures = try fixtures()
        #expect(fixtures.recordCases.count == 14)
        #expect(fixtures.bindingUpdates.count == 7)
        for vector in fixtures.recordCases {
            let result = Result { try PeerHostRecord.fromJSON(Data(vector.json.utf8)) }
            #expect(((try? result.get()) != nil) == vector.accept, "\(vector.name)")
        }
        for vector in fixtures.bindingUpdates {
            let record = try PeerHostRecord.fromJSON(JSONEncoder().encode(vector.currentRecord))
            let result = Result { try record.updatingBinding(JSONEncoder().encode(vector.candidateBinding)) }
            #expect(((try? result.get()) != nil) == vector.accept, "\(vector.name)")
        }
    }
    @Test func rejectsObsoleteJSONLinkAndKeepsPublicRecordEncoding() throws {
        let json = try fixtures().cases.first!.json
        let peer = try FixturePairingLink.fromJSON(Data(json.utf8))
        let text = "meerkat://pair#" + Data(json.utf8).base64URLEncoded
        #expect(throws: PairingLinkError.malformed) { try PeerPairingLink.parse(text) }
        let record = peer.publicRecord
        let bytes = try JSONEncoder().encode(record)
        #expect(!String(decoding: bytes, as: UTF8.self).contains("invitation"))
        #expect(try PeerHostRecord.fromJSON(bytes) == record)
        #expect(try JSONDecoder().decode(PeerHostRecord.self, from: bytes) == record)
    }

}

extension PeerPairingLinkTests {
    @Test func rawStoredRecordRejectsDuplicateKeysAndFloatingPortBeforeDecode() throws {
        let record = try FixturePairingLink.fromJSON(Data(fixtures().cases[0].json.utf8)).publicRecord
        let pair = PairingRecord(peer: record, deviceID: "device", hostName: "Mac", alias: "Alias")
        let data = try JSONEncoder().encode([pair])
        #expect(try PairingRecord.decodeStored(data) == [pair])
        let json = String(decoding: data, as: UTF8.self)
        let floating = json.replacingOccurrences(of: "\"port\":443", with: "\"port\":443.0")
        #expect(floating != json)
        #expect(throws: (any Error).self) { try PairingRecord.decodeStored(Data(floating.utf8)) }
        let duplicate = json.replacingOccurrences(of: "\"v\":2", with: "\"v\":2,\"v\":2")
        #expect(throws: (any Error).self) { try PairingRecord.decodeStored(Data(duplicate.utf8)) }
    }
}


extension PeerPairingLinkTests {
    @Test func correctlySignedInvalidEndpointRejectedAcrossAllBindingImports() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let bytes = try Data(contentsOf: root.appendingPathComponent("proto/fixtures/connectivity/invalid-endpoint.json"))
        let fixture = try #require(JSONSerialization.jsonObject(with: bytes) as? [String: Any])
        let binding = try #require(fixture["candidateBinding"] as? [String: String])
        let endpoint = Data(repeating: 2, count: 32)
        #expect(throws: (any Error).self) { try MeerkatIroh.EndpointId.fromBytes(bytes: endpoint) }
        let messageHex = try #require(fixture["messageHex"] as? String)
        let chars = Array(messageHex)
        let message = Data(stride(from: 0, to: chars.count, by: 2).map { UInt8(String(chars[$0...($0 + 1)]), radix: 16)! })
        let publicKey = try Data.decodeBase64URL(#require(binding["publicKey"]))
        let signature = try Data.decodeBase64URL(#require(binding["signature"]))
        #expect(PeerIdentity.verify(publicKey: publicKey, message: message, signature: signature))
        #expect(throws: (any Error).self) {
            try PeerIdentity.bindingTranscript(hostID: #require(binding["hostId"]), publicKey: publicKey, endpointID: endpoint, revision: 2)
        }
        #expect(throws: (any Error).self) { try FixturePairingLink.fromJSON(JSONSerialization.data(withJSONObject: #require(fixture["invitation"]))) }
        #expect(throws: (any Error).self) { try PeerHostRecord.fromJSON(JSONSerialization.data(withJSONObject: #require(fixture["record"]))) }
        let current = try PeerHostRecord.fromJSON(JSONSerialization.data(withJSONObject: #require(fixture["currentRecord"])))
        #expect(throws: (any Error).self) { try current.updatingBinding(JSONSerialization.data(withJSONObject: #require(fixture["candidateBinding"]))) }
    }
}
