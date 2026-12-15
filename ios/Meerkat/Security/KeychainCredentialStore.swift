import CryptoKit
import Foundation
import MeerkatKit
import Security

/// Pairing records and the device key's Secure Enclave handle stay on this device.
/// Debug Simulator builds persist a software key under a separate account.
struct KeychainCredentialStore: CredentialStore {
    private static let recordLock = NSLock()
    #if DEBUG && targetEnvironment(simulator)
    private static let keyAccount = "debug-simulator-device-key"
    #else
    private static let keyAccount = "device-key"
    #endif

    let service: String

    init(service: String = "com.agent-meerkat.meerkat.pairing") {
        self.service = service
    }

    func loadConfiguration() throws -> PairingConfiguration {
        try Self.recordLock.withLock { try transaction.load() }
    }

    func saveConfiguration(_ configuration: PairingConfiguration) throws {
        try Self.recordLock.withLock { try transaction.commit(configuration) }
    }

    private var transaction: CredentialRecordTransaction {
        CredentialRecordTransaction(storage: CredentialRecordStorage(
            read: { try self.read($0) }, write: { try self.write($0, to: $1) }))
    }

    func deviceSigner(create: Bool) throws -> DeviceSigner? {
        #if DEBUG && targetEnvironment(simulator)
        if let data = try read(Self.keyAccount) {
            return SimulatorDeviceSigner(key: try P256.Signing.PrivateKey(rawRepresentation: data))
        }
        guard create else { return nil }
        let key = P256.Signing.PrivateKey()
        guard try addDeviceKey(key.rawRepresentation) else { return try deviceSigner(create: false) }
        return SimulatorDeviceSigner(key: key)
        #else
        if let handle = try read(Self.keyAccount) {
            if let key = try? SecureEnclave.P256.Signing.PrivateKey(dataRepresentation: handle) {
                return SecureEnclaveSigner(key: key)
            }
            // Corruption is a visible repair failure, never implicit key rotation.
            throw KeychainError.invalidRecord
        }
        guard create else { return nil }
        guard SecureEnclave.isAvailable else { throw KeychainError.secureEnclaveUnavailable }
        var error: Unmanaged<CFError>?
        guard let access = SecAccessControlCreateWithFlags(nil, kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
                                                           .privateKeyUsage, &error) else {
            throw error.map { $0.takeRetainedValue() as Error } ?? KeychainError.secureEnclaveUnavailable
        }
        let key = try SecureEnclave.P256.Signing.PrivateKey(accessControl: access)
        guard try addDeviceKey(key.dataRepresentation) else { return try deviceSigner(create: false) }
        Log.pairing.info("Created a device key")
        return SecureEnclaveSigner(key: key)
        #endif
    }

    /// The winning key remains the device identity if provisioning overlaps.
    private func addDeviceKey(_ data: Data) throws -> Bool {
        var attributes = query(Self.keyAccount)
        attributes[kSecValueData as String] = data
        attributes[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        let status = SecItemAdd(attributes as CFDictionary, nil)
        if status == errSecDuplicateItem { return false }
        guard status == errSecSuccess else { throw KeychainError.status(status) }
        return true
    }

    func networkSecret(create: Bool) throws -> Data? {
        if let bytes = try read("endpoint-key") {
            guard bytes.count == 32 else { throw CredentialError.corruptNetworkKey }
            return bytes
        }
        guard create else { return nil }
        var bytes = Data(count: 32)
        let status = bytes.withUnsafeMutableBytes { SecRandomCopyBytes(kSecRandomDefault, 32, $0.baseAddress!) }
        guard status == errSecSuccess else { throw KeychainError.status(status) }
        let attributes: [String: Any] = [kSecValueData as String: bytes,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly]
        let added = SecItemAdd(query("endpoint-key").merging(attributes) { $1 } as CFDictionary, nil)
        if added == errSecDuplicateItem { return try networkSecret(create: false) }
        guard added == errSecSuccess else { throw KeychainError.status(added) }
        return bytes
    }

    func deleteDeviceKey() throws {
        try delete(Self.keyAccount)
    }

    private func query(_ account: String) -> [String: Any] {
        [kSecClass as String: kSecClassGenericPassword,
         kSecAttrService as String: service,
         kSecAttrAccount as String: account]
    }

    private func read(_ account: String) throws -> Data? {
        var query = query(account)
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess else { throw KeychainError.status(status) }
        guard let data = result as? Data else { throw KeychainError.invalidRecord }
        return data
    }

    private func write(_ data: Data, to account: String) throws {
        let attributes: [String: Any] = [kSecValueData as String: data,
                                         kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly]
        var status = SecItemUpdate(query(account) as CFDictionary, attributes as CFDictionary)
        if status == errSecItemNotFound {
            status = SecItemAdd(query(account).merging(attributes) { $1 } as CFDictionary, nil)
        }
        guard status == errSecSuccess else { throw KeychainError.status(status) }
    }

    private func delete(_ account: String) throws {
        let status = SecItemDelete(query(account) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else { throw KeychainError.status(status) }
    }
}

extension KeychainCredentialStore {
    func loadAccountToken() throws -> String? {
        guard let data = try read("session") else { return nil }
        guard let token = String(data: data, encoding: .utf8), !token.isEmpty else {
            throw KeychainError.invalidRecord
        }
        return token
    }

    func saveAccountToken(_ token: String) throws {
        try write(Data(token.utf8), to: "session")
    }

    func deleteAccountToken() throws {
        try delete("session")
    }
}

enum KeychainError: Error {
    case status(OSStatus)
    case secureEnclaveUnavailable
    case invalidRecord
}
