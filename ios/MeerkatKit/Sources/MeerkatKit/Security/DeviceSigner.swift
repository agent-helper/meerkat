import Foundation

/// The phone's device key. On iOS it lives in the Secure Enclave; the
/// computer only ever sees the public half.
public protocol DeviceSigner: Sendable {
    /// SubjectPublicKeyInfo DER.
    var publicKeySPKI: Data { get }
    /// ECDSA P-256 with SHA-256, DER encoded.
    func signature(for data: Data) throws -> Data
}
