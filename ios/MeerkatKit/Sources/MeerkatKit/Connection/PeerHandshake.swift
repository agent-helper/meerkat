import CryptoKit
import Foundation
import SwiftProtobuf

/// Explicit trust input from QR or a previously authenticated management channel.
/// Constructing this from discovery would discard the application's trust boundary.
public struct PeerTrustedBinding: Sendable {
    public let hostID: String
    public let publicKey: Data
    public let endpointID: Data
    public let minimumRevision: UInt64

    public init(hostID: String, publicKey: Data, endpointID: Data, minimumRevision: UInt64, signature: Data) throws {
        var binding = Meerkat_V1_PeerIdentityBinding()
        binding.hostID = hostID; binding.hostPublicKey = publicKey; binding.endpointID = endpointID
        binding.revision = minimumRevision; binding.signature = signature
        try self.init(binding: binding)
    }

    init(binding: Meerkat_V1_PeerIdentityBinding) throws {
        let transcript = try PeerIdentity.bindingTranscript(hostID: binding.hostID, publicKey: binding.hostPublicKey,
            endpointID: binding.endpointID, revision: binding.revision)
        guard PeerIdentity.verify(publicKey: binding.hostPublicKey, message: transcript, signature: binding.signature) else {
            throw PeerHandshake.Error.untrustedIdentity
        }
        hostID = binding.hostID
        publicKey = binding.hostPublicKey
        endpointID = binding.endpointID
        minimumRevision = binding.revision
    }
}

public enum PeerHandshake {
    public enum Error: Swift.Error, Equatable {
        case untrustedIdentity, unexpectedReply, invalidProof, incompatibleCapabilities
        case authenticationRejected, incompatibleProtocol, resourceLimit
    }
    /// PeerResources owns up to four independent streams on this authenticated connection.
    public static let capabilities = PeerFraming.Capabilities(maxFrameBytes: 128 * 1024 * 1024, maxBulkStreams: 4)

    public struct Result: Sendable {
        public let deviceID: String
        public let connectionID: Data
        public let capabilities: PeerFraming.Capabilities
        let hostID: String
        let pairedRecord: PeerHostRecord?
    }

    enum Trust: Sendable {
        case pinned(PeerTrustedBinding)
        case invitation(PeerPairingLink, pinned: [PeerBinding])

        var endpointID: Data {
            switch self {
            case let .pinned(binding): binding.endpointID
            case let .invitation(link, _): link.endpointID
            }
        }
    }

    static func checkError(_ control: Meerkat_V1_PeerControl) throws {
        guard case let .error(error) = control.body else { return }
        switch error.code {
        case .unauthenticated, .forbidden: throw Error.authenticationRejected
        case .incompatible: throw Error.incompatibleProtocol
        case .resourceLimit: throw Error.resourceLimit
        default: throw Error.unexpectedReply
        }
    }

    static func context(challenge: Meerkat_V1_PeerChallenge, trusted: PeerTrustedBinding,
                        remoteEndpoint: Data, localEndpoint: Data, exporter: Data, deviceID: String,
                        offered: PeerFraming.Capabilities = capabilities) throws -> Data {
        try verifiedContext(challenge: challenge, trust: .pinned(trusted), remoteEndpoint: remoteEndpoint,
            localEndpoint: localEndpoint, exporter: exporter, deviceID: deviceID, offered: offered).input
    }

    private static func verifiedContext(challenge: Meerkat_V1_PeerChallenge, trust: Trust,
                                        remoteEndpoint: Data, localEndpoint: Data, exporter: Data, deviceID: String,
                                        offered: PeerFraming.Capabilities) throws -> (input: Data, hostID: String, pairedRecord: PeerHostRecord?) {
        try PeerFraming.validateVersion(challenge.version)
        guard challenge.hasBinding, challenge.hasCapabilities,
              remoteEndpoint == trust.endpointID, challenge.binding.endpointID == remoteEndpoint,
              let binding = try? PeerBinding(wire: challenge.binding) else { throw Error.untrustedIdentity }
        let pairedRecord: PeerHostRecord?
        switch trust {
        case let .pinned(trusted):
            guard binding.hostID == trusted.hostID, binding.publicKey == trusted.publicKey,
                  binding.revision >= trusted.minimumRevision else { throw Error.untrustedIdentity }
            pairedRecord = nil
        case let .invitation(link, pinned):
            pairedRecord = try link.verifiedRecord(binding: binding, pinned: pinned)
        }
        let selected = PeerFraming.Capabilities(maxFrameBytes: challenge.capabilities.maxFrameBytes,
                                               maxBulkStreams: challenge.capabilities.maxBulkStreams)
        guard selected == (try PeerFraming.negotiate(offered, selected)) else { throw Error.incompatibleCapabilities }
        let input = try PeerIdentity.authTranscript(hostEndpoint: remoteEndpoint, clientEndpoint: localEndpoint,
            nonce: challenge.nonce, exporter: exporter, connectionID: challenge.connectionID,
            deviceID: deviceID, capabilities: selected, version: challenge.version)
        return (input, binding.hostID, pairedRecord)
    }

    public static func publicKey(_ signer: any DeviceSigner) throws -> Data {
        // CryptoKit validates the complete ASN.1 SubjectPublicKeyInfo and curve.
        try P256.Signing.PublicKey(derRepresentation: signer.publicKeySPKI).x963Representation
    }
    public static func sign(_ input: Data, with signer: any DeviceSigner) throws -> Data {
        try P256.Signing.ECDSASignature(derRepresentation: signer.signature(for: input)).rawRepresentation
    }

    static func run(over transport: PeerTransport, trust: Trust,
                    signer: any DeviceSigner, deviceID: String?, invitation: Data?, name: String?,
                    persistBeforePair: (@Sendable () throws -> Void)?, offered: PeerFraming.Capabilities = capabilities) async throws -> Result {
        if let deviceID {
            guard !deviceID.isEmpty, deviceID.utf8.count <= 256 else { throw Error.invalidProof }
        } else {
            guard invitation?.count == PeerIdentity.invitationBytes, let name, !name.isEmpty, name.utf8.count <= 256,
                  let persistBeforePair else { throw Error.invalidProof }
            // Persist both endpoint secret and P-256 signer before the Host can consume
            // the invitation. The closure must propagate durable-store failures.
            try persistBeforePair()
        }
        var hello = Meerkat_V1_PeerControl()
        hello.hello.version = 1
        hello.hello.capabilities.maxFrameBytes = offered.maxFrameBytes
        hello.hello.capabilities.maxBulkStreams = offered.maxBulkStreams
        try await transport.writeHandshake(hello)
        let envelope = try await transport.readHandshake()
        try checkError(envelope)
        guard case let .challenge(challenge) = envelope.body else { throw Error.unexpectedReply }
        let verified = try verifiedContext(challenge: challenge, trust: trust, remoteEndpoint: transport.remoteEndpoint,
            localEndpoint: transport.localEndpoint, exporter: transport.exporter(), deviceID: deviceID ?? "", offered: offered)
        var proof = Meerkat_V1_PeerControl()
        if let deviceID {
            proof.authenticate.deviceID = deviceID
            proof.authenticate.signature = try sign(verified.input, with: signer)
        } else {
            guard let invitation, let name else { throw Error.invalidProof }
            let key = try publicKey(signer)
            let pairInput = try PeerIdentity.pairTranscript(context: verified.input, invitation: invitation, publicKey: key, name: name)
            proof.pair.invitation = invitation
            proof.pair.devicePublicKey = key
            proof.pair.deviceName = name
            proof.pair.signature = try sign(pairInput, with: signer)
        }
        try await transport.writeHandshake(proof)
        let response = try await transport.readHandshake()
        try checkError(response)
        guard case let .authenticated(ready) = response.body,
              ready.connectionID == challenge.connectionID, !ready.deviceID.isEmpty,
              ready.deviceID.utf8.count <= 256, deviceID == nil || ready.deviceID == deviceID else {
            throw Error.unexpectedReply
        }
        return Result(deviceID: ready.deviceID, connectionID: ready.connectionID,
            capabilities: .init(maxFrameBytes: challenge.capabilities.maxFrameBytes, maxBulkStreams: challenge.capabilities.maxBulkStreams),
            hostID: verified.hostID, pairedRecord: verified.pairedRecord)
    }
}
