import CryptoKit
import Foundation
import Testing
@testable import MeerkatKit

struct PeerHandshakeTests {
    struct Signer: DeviceSigner {
        let key = P256.Signing.PrivateKey()
        var publicKeySPKI: Data { key.publicKey.derRepresentation }
        func signature(for data: Data) throws -> Data { try key.signature(for: data).derRepresentation }
    }
    func fixture() throws -> (PeerTrustedBinding, Meerkat_V1_PeerChallenge, Signer) {
        let host = Signer()
        var binding = Meerkat_V1_PeerIdentityBinding()
        binding.hostID = "host-test"
        binding.hostPublicKey = host.key.publicKey.x963Representation
        binding.endpointID = Data(repeating: 1, count: 32)
        binding.revision = 4
        let input = try PeerIdentity.bindingTranscript(hostID: binding.hostID, publicKey: binding.hostPublicKey,
            endpointID: binding.endpointID, revision: binding.revision)
        binding.signature = try host.key.signature(for: input).rawRepresentation
        var challenge = Meerkat_V1_PeerChallenge()
        challenge.binding = binding
        challenge.nonce = Data(repeating: 2, count: 32)
        challenge.connectionID = Data(repeating: 3, count: 32)
        challenge.version = 1
        challenge.capabilities.maxFrameBytes = 1048576
        challenge.capabilities.maxBulkStreams = 0
        return (try PeerTrustedBinding(binding: binding), challenge, host)
    }
    @Test func pinnedIdentityRejectsTamperingRollbackAndCapabilities() throws {
        let (trusted, valid, _) = try fixture()
        let local = Data(repeating: 9, count: 32), exporter = Data(repeating: 5, count: 32)
        _ = try PeerHandshake.context(challenge: valid, trusted: trusted, remoteEndpoint: trusted.endpointID,
            localEndpoint: local, exporter: exporter, deviceID: "device",
            offered: .init(maxFrameBytes: 1048576, maxBulkStreams: 0))
        for index in 0..<9 {
            var challenge = valid
            var remote = trusted.endpointID
            switch index {
            case 0: challenge.binding.hostID = "attacker"
            case 1: challenge.binding.hostPublicKey = Signer().key.publicKey.x963Representation
            case 2: challenge.binding.revision = 3
            case 3: challenge.binding.signature[0] ^= 1
            case 4: challenge.version = 2
            case 5: challenge.capabilities.maxBulkStreams = 1
            case 6: challenge.capabilities.maxFrameBytes = 1048577
            case 7: challenge.nonce = Data(repeating: 0, count: 31)
            default: remote[0] ^= 1
            }
            #expect(throws: (any Error).self) {
                try PeerHandshake.context(challenge: challenge, trusted: trusted, remoteEndpoint: remote,
                    localEndpoint: local, exporter: exporter, deviceID: "device",
            offered: .init(maxFrameBytes: 1048576, maxBulkStreams: 0))
            }
        }
    }
    @Test func signaturesBindExporterNonceAndPairDomainWithSafeSPKIConversion() throws {
        let (trusted, valid, signer) = try fixture()
        let local = Data(repeating: 9, count: 32)
        let input = try PeerHandshake.context(challenge: valid, trusted: trusted, remoteEndpoint: trusted.endpointID,
            localEndpoint: local, exporter: Data(repeating: 5, count: 32), deviceID: "device")
        let signature = try PeerHandshake.sign(input, with: signer)
        let key = try PeerHandshake.publicKey(signer)
        #expect(key == signer.key.publicKey.x963Representation)
        #expect(signature.count == 64)
        #expect(PeerIdentity.verify(publicKey: key, message: input, signature: signature))
        var changed = valid
        changed.nonce[0] ^= 1
        for (challenge, exporter) in [(changed, Data(repeating: 5, count: 32)), (valid, Data(repeating: 6, count: 32))] {
            let other = try PeerHandshake.context(challenge: challenge, trusted: trusted, remoteEndpoint: trusted.endpointID,
                localEndpoint: local, exporter: exporter, deviceID: "device",
            offered: .init(maxFrameBytes: 1048576, maxBulkStreams: 0))
            #expect(!PeerIdentity.verify(publicKey: key, message: other, signature: signature))
        }
        let pairContext = try PeerHandshake.context(challenge: valid, trusted: trusted, remoteEndpoint: trusted.endpointID,
            localEndpoint: local, exporter: Data(repeating: 5, count: 32), deviceID: "")
        let pair = try PeerIdentity.pairTranscript(context: pairContext, invitation: Data(repeating: 7, count: 16), publicKey: key, name: "phone")
        #expect(!PeerIdentity.verify(publicKey: key, message: pair, signature: signature))
    }
}

extension PeerHandshakeTests {
    struct RefusingSigner: DeviceSigner {
        let publicKeySPKI: Data
        func signature(for data: Data) throws -> Data { throw PeerHandshake.Error.invalidProof }
    }
    @Test func signerFailurePropagatesAndMalformedSignatureCannotBecomeProof() throws {
        let valid = Signer()
        #expect(throws: PeerHandshake.Error.invalidProof) {
            try PeerHandshake.sign(Data("challenge".utf8), with: RefusingSigner(publicKeySPKI: valid.publicKeySPKI))
        }
        struct Malformed: DeviceSigner {
            var publicKeySPKI: Data { Data([1]) }
            func signature(for data: Data) throws -> Data { Data([1]) }
        }
        #expect(throws: (any Error).self) { try PeerHandshake.publicKey(Malformed()) }
        #expect(throws: (any Error).self) { try PeerHandshake.sign(Data(), with: Malformed()) }
    }
}
