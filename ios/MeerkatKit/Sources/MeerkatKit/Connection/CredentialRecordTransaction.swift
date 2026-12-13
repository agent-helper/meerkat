import Foundation

/// The App supplies atomic single-item Keychain operations, serialized by the store.
public struct CredentialRecordStorage: Sendable {
    let read: @Sendable (String) throws -> Data?
    let write: @Sendable (Data, String) throws -> Void

    public init(read: @escaping @Sendable (String) throws -> Data?,
                write: @escaping @Sendable (Data, String) throws -> Void) {
        self.read = read
        self.write = write
    }
}

public enum CredentialTransactionError: Error { case invalidSchema }

/// Records and active Host selection are committed in a single Keychain item.
public struct CredentialRecordTransaction: Sendable {
    public static let activeAccount = "pairing-records"
    private let storage: CredentialRecordStorage

    public init(storage: CredentialRecordStorage) { self.storage = storage }

    private struct Active: Codable {
        let records: Data
        let activeHost: Data?
    }

    private func decode(_ bytes: Data) throws -> PairingConfiguration {
        guard case let .object(root) = try StrictJSON.parse(bytes, limit: bytes.count),
              Set(root.keys).isSubset(of: ["records", "activeHost"]) else { throw CredentialTransactionError.invalidSchema }
        let stored = try JSONDecoder().decode(Active.self, from: bytes)
        let records = try PairingRecord.decodeStored(stored.records)
        let selected = try stored.activeHost.map { selection in
            try StrictJSON.parse(selection, limit: selection.count).string()
        }
        return PairingConfiguration(records: records, selectedHostID: selected)
    }

    public func load() throws -> PairingConfiguration {
        guard let bytes = try storage.read(Self.activeAccount) else { return .init(records: [], selectedHostID: nil) }
        return try decode(bytes)
    }

    public func commit(_ configuration: PairingConfiguration) throws {
        let encoder = JSONEncoder()
        let prepared = try encoder.encode(Active(records: encoder.encode(configuration.records),
            activeHost: configuration.selectedHostID.map { try encoder.encode($0) }))
        _ = try decode(prepared)
        if let bytes = try storage.read(Self.activeAccount) {
            let current = try decode(bytes)
            guard current != configuration else { return }
        }
        try storage.write(prepared, Self.activeAccount)
    }
}
