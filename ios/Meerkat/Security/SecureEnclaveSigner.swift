import CryptoKit
import Foundation
import MeerkatKit

/// The device key; the private half never leaves the Secure Enclave.
struct SecureEnclaveSigner: DeviceSigner {
    let key: SecureEnclave.P256.Signing.PrivateKey

    var publicKeySPKI: Data { key.publicKey.derRepresentation }

    func signature(for data: Data) throws -> Data {
        try key.signature(for: data).derRepresentation
    }
}

#if DEBUG && targetEnvironment(simulator)
/// Debug Simulator identity, persisted by KeychainCredentialStore between launches.
struct SimulatorDeviceSigner: DeviceSigner {
    let key: P256.Signing.PrivateKey

    var publicKeySPKI: Data { key.publicKey.derRepresentation }

    func signature(for data: Data) throws -> Data {
        try key.signature(for: data).derRepresentation
    }
}
#endif
