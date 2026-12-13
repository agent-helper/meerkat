import Foundation

/// What the phone tells the computer about itself when pairing.
public struct DeviceInfo: Equatable, Sendable {
    public var name: String
    public var model: String

    public init(name: String, model: String) {
        self.name = name
        self.model = model
    }
}

/// Where to reach the computer: an IPv4 or IPv6 address, or an mDNS host name.
public struct HostAddress: Codable, Hashable, Sendable {
    public var host: String
    public var port: UInt16

    public init(host: String, port: UInt16) {
        self.host = host
        self.port = port
    }
}

/// How the phone reached the computer: shown under its name, in place of every address
/// the computer has (one per network interface, which only confuses).
public enum HostRoute: Codable, Equatable, Sendable {
    /// No live selected route (including after close).
    case unknown
    /// Straight to the computer, at this address: the far end of the connection.
    case direct(address: String)
    /// Through the relay with this host name; the computer's own address stays unknown.
    case relay(host: String)
}

/// What the phone keeps to reconnect to the computer it paired with.
public struct PairingRecord: Codable, Equatable, Sendable {
    public var peer: PeerHostRecord
    /// Stable selection and cache key from the authenticated binding.
    public var id: String { peer.binding.hostID }
    public var deviceID: String
    /// The computer's own name: when it paired, then as each connection reports it.
    public var hostName: String
    /// The name given to the computer on this phone, shown instead of `hostName`; never
    /// sent to the computer. Nil when none (a blank one is not kept).
    public var alias: String? = nil
    /// How the latest connection reached the computer; only for display. Nil until one has
    /// since this was kept.
    public var lastRoute: HostRoute? = nil

    /// Longest alias kept, in characters.
    public static let maxAliasLength = 64

    /// What the phone calls the computer: the alias given here, else its own name.
    public var displayName: String { alias ?? hostName }

    /// `text` as an alias: trimmed and bounded, nil when blank.
    public static func alias(_ text: String?) -> String? {
        let trimmed = (text ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let bounded = String(trimmed.prefix(maxAliasLength)).trimmingCharacters(in: .whitespacesAndNewlines)
        return bounded.isEmpty ? nil : bounded
    }
}

extension PairingRecord {
    /// Validate raw JSON before JSONDecoder collapses duplicate keys or numeric
    /// spellings. Keychain storage must enter through this boundary.
    public static func decodeStored(_ bytes: Data) throws -> [PairingRecord] {
        let values = try StrictJSON.parse(bytes, limit: bytes.count).array()
        for value in values {
            guard case let .object(root) = value,
                  Set(root.keys).isSubset(of: ["peer", "deviceID", "hostName", "alias", "lastRoute"]),
                  let peer = root["peer"] else { throw CredentialTransactionError.invalidSchema }
            _ = try PeerHostRecord(validatedValue: peer)
        }
        let records = try JSONDecoder().decode([PairingRecord].self, from: bytes)
        guard records.allSatisfy({ !$0.deviceID.isEmpty }), Set(records.map(\.id)).count == records.count else {
            throw CredentialTransactionError.invalidSchema
        }
        return records
    }

    private enum CodingKeys: String, CodingKey { case peer, deviceID, hostName, alias, lastRoute }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        peer = try container.decode(PeerHostRecord.self, forKey: .peer)
        deviceID = try container.decode(String.self, forKey: .deviceID)
        hostName = try container.decode(String.self, forKey: .hostName)
        alias = try container.decodeIfPresent(String.self, forKey: .alias)
        // A route that doesn't read is only display, and doesn't lose the pairing.
        lastRoute = (try? container.decodeIfPresent(HostRoute.self, forKey: .lastRoute)) ?? nil
    }
}

public struct PairingConfiguration: Equatable, Sendable {
    public let records: [PairingRecord]
    public let selectedHostID: String?

    public init(records: [PairingRecord], selectedHostID: String?) {
        self.records = records
        self.selectedHostID = records.first { $0.id == selectedHostID }?.id ?? records.last?.id
    }
}

/// Keychain on the phone: the pairing configuration and device keys.
public protocol CredentialStore: Sendable {
    func loadConfiguration() throws -> PairingConfiguration
    func saveConfiguration(_ configuration: PairingConfiguration) throws
    /// The device key; with `create`, one is made when none exists.
    func deviceSigner(create: Bool) throws -> DeviceSigner?
    func deleteDeviceKey() throws
    /// Distinct Ed25519 network identity. Only an explicit pairing may create it.
    func networkSecret(create: Bool) throws -> Data?
}

public enum CredentialError: Error, Equatable { case missingDeviceKey, missingNetworkKey, corruptNetworkKey }

public struct NetworkPath: Equatable, Sendable {
    public var isSatisfied: Bool
    /// False when only cellular is up, so a LAN address can't answer.
    public var reachesLocalNetwork: Bool

    public init(isSatisfied: Bool, reachesLocalNetwork: Bool) {
        self.isSatisfied = isSatisfied
        self.reachesLocalNetwork = reachesLocalNetwork
    }
}

public protocol NetworkPathMonitoring: Sendable {
    /// The current path, then each change, until the stream is dropped.
    func paths() -> AsyncStream<NetworkPath>
}
