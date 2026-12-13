import CryptoKit
import Foundation
import MeerkatIroh

/// Canonical remote-peer signature inputs, shared with Rust wire v1.
/// These encoders validate wire shape; trust, replay protection and invitation
/// consumption belong to the authenticated connection, not signature formatting.
public enum PeerIdentity {
    public enum Error: Swift.Error, Equatable {
        case invalidField
        case incompatibleVersion(UInt32)
        case invalidCapabilities
        case invalidPairingContext
    }

    static let invitationBytes = 16

    private static let bindingDomain = Data("meerkat/1/identity-binding\0".utf8)
    private static let authDomain = Data("meerkat/1/device-auth\0".utf8)
    private static let pairDomain = Data("meerkat/1/device-pair\0".utf8)

    public static func bindingTranscript(hostID: String, publicKey: Data, endpointID: Data,
                                         revision: UInt64) throws -> Data {
        try validateText(hostID, maximum: 1024, allowEmpty: false)
        try validatePublicKeyEncoding(publicKey)
        try validateFixed(endpointID, count: 32)
        do { _ = try MeerkatIroh.EndpointId.fromBytes(bytes: endpointID) }
        catch { throw Error.invalidField }
        guard revision > 0 else { throw Error.invalidField }
        var output = bindingDomain
        appendField(Data(hostID.utf8), to: &output)
        appendField(publicKey, to: &output)
        output.append(endpointID)
        appendInteger(revision, to: &output)
        return output
    }

    /// An empty deviceID is reserved for building the context passed to
    /// pairTranscript. Normal device authentication must require a nonempty ID.
    public static func authTranscript(hostEndpoint: Data, clientEndpoint: Data, nonce: Data,
                                      exporter: Data, connectionID: Data, deviceID: String,
                                      capabilities: PeerFraming.Capabilities, version: UInt32 = 1) throws -> Data {
        guard version == 1 else { throw Error.incompatibleVersion(version) }
        let fields = [hostEndpoint, clientEndpoint, nonce, exporter, connectionID]
        for field in fields { try validateFixed(field, count: 32) }
        try validateText(deviceID, maximum: 256, allowEmpty: true)
        try validateCapabilities(capabilities)
        var output = authDomain
        appendInteger(version, to: &output)
        for field in fields { output.append(field) }
        appendField(Data(deviceID.utf8), to: &output)
        appendInteger(capabilities.maxFrameBytes, to: &output)
        appendInteger(capabilities.maxBulkStreams, to: &output)
        return output
    }

    /// context must be the complete v1 auth transcript with an empty device ID.
    /// It includes the connection exporter and both endpoint identities.
    public static func pairTranscript(context: Data, invitation: Data, publicKey: Data,
                                      name: String) throws -> Data {
        try validatePairingContext(context)
        try validateFixed(invitation, count: invitationBytes)
        try validatePublicKeyEncoding(publicKey)
        try validateText(name, maximum: 256, allowEmpty: false)
        var output = pairDomain
        appendField(context, to: &output)
        output.append(invitation)
        output.append(publicKey)
        appendField(Data(name.utf8), to: &output)
        return output
    }

    /// P-256 ECDSA over SHA-256(message), using exactly 64-byte r||s signatures.
    /// A valid signature does not establish trust in a key supplied by a peer.
    public static func verify(publicKey: Data, message: Data, signature: Data) -> Bool {
        guard publicKey.count == 65, publicKey.first == 4, signature.count == 64,
              let key = try? P256.Signing.PublicKey(x963Representation: publicKey),
              let proof = try? P256.Signing.ECDSASignature(rawRepresentation: signature) else { return false }
        return key.isValidSignature(proof, for: message)
    }

    private static func validateFixed(_ value: Data, count: Int) throws {
        guard value.count == count else { throw Error.invalidField }
    }

    private static func validatePublicKeyEncoding(_ value: Data) throws {
        guard value.count == 65, value.first == 4 else { throw Error.invalidField }
    }

    private static func validateText(_ value: String, maximum: Int, allowEmpty: Bool) throws {
        guard (allowEmpty || !value.isEmpty), value.utf8.count <= maximum else { throw Error.invalidField }
    }

    private static func validateCapabilities(_ value: PeerFraming.Capabilities) throws {
        guard value.maxFrameBytes > 0, value.maxFrameBytes <= 128 * 1024 * 1024,
              value.maxBulkStreams <= 4 else { throw Error.invalidCapabilities }
    }

    private static func validatePairingContext(_ context: Data) throws {
        // domain + version + five fixed fields + empty deviceID length + caps.
        let versionOffset = authDomain.count
        let deviceLengthOffset = versionOffset + 4 + 5 * 32
        guard context.count == deviceLengthOffset + 4 + 8,
              context.starts(with: authDomain) else { throw Error.invalidPairingContext }
        let bytes = Array(context)
        func integer(at offset: Int) -> UInt32 {
            bytes[offset..<(offset + 4)].reduce(0) { ($0 << 8) | UInt32($1) }
        }
        guard integer(at: versionOffset) == 1, integer(at: deviceLengthOffset) == 0 else {
            throw Error.invalidPairingContext
        }
        try validateCapabilities(.init(maxFrameBytes: integer(at: deviceLengthOffset + 4),
                                       maxBulkStreams: integer(at: deviceLengthOffset + 8)))
    }

    private static func appendField(_ value: Data, to output: inout Data) {
        // All callers have bounded the field to <= 1024 bytes before allocation.
        appendInteger(UInt32(value.count), to: &output)
        output.append(value)
    }

    private static func appendInteger<T: FixedWidthInteger>(_ value: T, to output: inout Data) {
        for shift in stride(from: T.bitWidth - 8, through: 0, by: -8) {
            output.append(UInt8(truncatingIfNeeded: value >> shift))
        }
    }
}
