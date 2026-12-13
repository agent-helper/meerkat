import CryptoKit
import Darwin
import Foundation
import MeerkatIroh

public enum PairingLinkError: Error, Equatable {
    case notMeerkat
    case malformed
}

/// A scanned invitation. The digest pins the binding the Host presents in the
/// QUIC challenge, before the invitation is sent.
public struct PeerPairingLink: Equatable, Sendable {
    public let endpointID: Data
    let bindingDigest: Data
    let invitation: Data
    public let addresses: [HostAddress]
    public let relays: [String]
    let managed: ManagedInvitation?

    init(endpointID: Data, bindingDigest: Data, invitation: Data, addresses: [HostAddress],
         relays: [String], managed: ManagedInvitation? = nil) {
        self.endpointID = endpointID; self.bindingDigest = bindingDigest; self.invitation = invitation
        self.addresses = addresses; self.relays = relays; self.managed = managed
    }

    public static func parse(_ text: String) throws -> Self {
        let prefix = "meerkat://pair#"
        guard text.hasPrefix(prefix) else { throw PairingLinkError.notMeerkat }
        guard text.utf8.count <= 12 * 1024 else { throw PairingLinkError.malformed }
        let parts = text.dropFirst(prefix.count).split(separator: ".", omittingEmptySubsequences: false)
        guard (1...2).contains(parts.count) else { throw PairingLinkError.malformed }
        let managed = try parts.count == 2 ? ManagedInvitation(encoded: String(parts[1])) : nil
        let bytes = try decodeBase32(parts[0])
        let routesStart = 64 + PeerIdentity.invitationBytes
        guard bytes.count > routesStart, bytes.count <= 8192 else { throw PairingLinkError.malformed }
        let endpointID = Data(bytes[..<32])
        do { _ = try MeerkatIroh.EndpointId.fromBytes(bytes: endpointID) }
        catch { throw PairingLinkError.malformed }

        var addresses: [HostAddress] = [], relays: [String] = []
        var cursor = routesStart
        while cursor < bytes.count {
            let header = try readRouteHeader(bytes, cursor: &cursor)
            let size = header >> 1
            guard (1...512).contains(size), size <= bytes.count - cursor,
                  let authority = String(bytes: bytes[cursor..<(cursor + size)], encoding: .ascii),
                  !authority.contains(where: { "/?#@\\%".contains($0) }) else { throw PairingLinkError.malformed }
            cursor += size
            if header & 1 == 0 {
                let relay = "https://\(authority)/"
                // Match Iroh's canonical URL spelling, including IP literals.
                guard relays.count < 4, try normalizeRelay(relay) == relay, !relays.contains(relay),
                      let map = try? RelayMap.fromUrls(urls: [relay]), map.urls() == [relay] else { throw PairingLinkError.malformed }
                relays.append(relay)
            } else {
                let address = try directAddress(authority)
                guard addresses.count < 8, !addresses.contains(address) else { throw PairingLinkError.malformed }
                addresses.append(address)
            }
        }
        return Self(endpointID: endpointID, bindingDigest: Data(bytes[32..<64]),
            invitation: Data(bytes[64..<routesStart]), addresses: addresses, relays: relays, managed: managed)
    }

    private static func readRouteHeader(_ bytes: [UInt8], cursor: inout Int) throws -> Int {
        let first = bytes[cursor]
        cursor += 1
        if first < 128 { return Int(first) }
        // The maximum route length (512) keeps the header within two LEB128 bytes.
        guard cursor < bytes.count, (1...8).contains(bytes[cursor]) else { throw PairingLinkError.malformed }
        let header = Int(first & 127) | Int(bytes[cursor]) << 7
        cursor += 1
        return header
    }

    static func directAddress(_ authority: String) throws -> HostAddress {
        try parseDirectAddress(authority, requireCanonical: true)
    }

    fileprivate static func parseDirectAddress(_ authority: String, requireCanonical: Bool) throws -> HostAddress {
        guard let separator = authority.lastIndex(of: ":"), let port = UInt16(authority[authority.index(after: separator)...]),
              port > 0 else { throw PairingLinkError.malformed }
        let rawHost = authority[..<separator]
        let bracketed = rawHost.hasPrefix("[") && rawHost.hasSuffix("]")
        let host = try normalizeHost(String(bracketed ? rawHost.dropFirst().dropLast() : rawHost))
        guard bracketed == host.contains(":") else { throw PairingLinkError.malformed }
        let renderedHost = bracketed ? "[\(host)]" : host
        guard !requireCanonical || "\(renderedHost):\(port)" == authority else { throw PairingLinkError.malformed }
        return HostAddress(host: host, port: port)
    }

    private static func decodeBase32(_ text: Substring) throws -> [UInt8] {
        var output: [UInt8] = []
        output.reserveCapacity(text.utf8.count * 5 / 8)
        var accumulator = 0, bits = 0
        for byte in text.utf8 {
            let value: Int
            switch byte {
            case 65...90: value = Int(byte - 65)
            case 50...55: value = Int(byte - 50) + 26
            default: throw PairingLinkError.malformed
            }
            accumulator = (accumulator << 5) | value
            bits += 5
            if bits >= 8 {
                bits -= 8
                output.append(UInt8(accumulator >> bits))
                accumulator &= (1 << bits) - 1
            }
        }
        guard bits < 5, accumulator == 0 else { throw PairingLinkError.malformed }
        return output
    }

    func verifiedRecord(binding: PeerBinding, pinned: [PeerBinding]) throws -> PeerHostRecord {
        guard binding.endpointID == endpointID, try binding.digest() == bindingDigest else {
            throw PeerHandshake.Error.untrustedIdentity
        }
        for known in pinned where known.hostID == binding.hostID || known.endpointID == endpointID {
            try known.checkUpdate(to: binding)
        }
        return try PeerHostRecord(binding: binding, addresses: addresses, relays: relays)
    }
}

public struct PeerBinding: Equatable, Sendable, Codable {
    public let hostID: String
    public let publicKey: Data
    public let endpointID: Data
    public let revision: UInt64
    public let signature: Data
    public var trusted: PeerTrustedBinding {
        // Every constructor, including Codable, validates before publishing.
        get throws { try PeerTrustedBinding(hostID: hostID, publicKey: publicKey, endpointID: endpointID, minimumRevision: revision, signature: signature) }
    }
    init(wire: Meerkat_V1_PeerIdentityBinding) throws {
        hostID = wire.hostID
        publicKey = wire.hostPublicKey
        endpointID = wire.endpointID
        revision = wire.revision
        signature = wire.signature
        _ = try trusted
    }
    func digest() throws -> Data {
        let input = try PeerIdentity.bindingTranscript(hostID: hostID, publicKey: publicKey, endpointID: endpointID, revision: revision)
        return Data(SHA256.hash(data: input))
    }
    func checkUpdate(to candidate: Self) throws {
        guard candidate.hostID == hostID, candidate.publicKey == publicKey, candidate.revision >= revision,
              candidate.endpointID == endpointID || candidate.revision > revision else { throw PeerHandshake.Error.untrustedIdentity }
    }
    init(value: StrictJSON.Value) throws {
        let root = try value.object(keys: ["hostId", "publicKey", "endpointId", "revision", "signature"])
        hostID = try root["hostId"]!.string()
        guard !hostID.isEmpty, hostID.utf8.count <= 1024 else { throw PairingLinkError.malformed }
        publicKey = try Data.decodeBase64URL(root["publicKey"]!.string(), count: 65)
        endpointID = try Data.decodeBase64URL(root["endpointId"]!.string(), count: 32)
        do { _ = try MeerkatIroh.EndpointId.fromBytes(bytes: endpointID) }
        catch { throw PairingLinkError.malformed }
        revision = try root["revision"]!.decimal(nonzero: true)
        signature = try Data.decodeBase64URL(root["signature"]!.string(), count: 64)
        _ = try trusted
    }
    var json: StrictJSON.Value { .object(["hostId": .string(hostID), "publicKey": .string(publicKey.base64URLEncoded),
        "endpointId": .string(endpointID.base64URLEncoded), "revision": .string(String(revision)), "signature": .string(signature.base64URLEncoded)]) }
    public init(from decoder: Decoder) throws { try self.init(value: StrictJSON.Value(from: decoder)) }
    public func encode(to encoder: Encoder) throws { try json.encode(to: encoder) }
}

/// Reusable public routing hints with a pinned, signed business identity. No
/// invitation or expiry is persisted. All fields are immutable after validation.
public struct PeerHostRecord: Equatable, Sendable, Codable {
    public let binding: PeerBinding
    public let addresses: [HostAddress]
    public let relays: [String]
    let managed: ManagedConnection?
    let routeRevision: UInt64

    init(binding: PeerBinding, addresses: [HostAddress], relays: [String],
         managed: ManagedConnection? = nil, routeRevision: UInt64 = 0) throws {
        self.binding = binding; self.addresses = addresses; self.relays = relays
        self.managed = managed; self.routeRevision = routeRevision
        guard try canonicalJSON().count <= 8192 else { throw PairingLinkError.malformed }
    }
    public static func fromJSON(_ bytes: Data) throws -> Self {
        try Self(validatedValue: StrictJSON.parse(bytes, limit: 8192))
    }
    init(validatedValue value: StrictJSON.Value) throws {
        guard case let .object(fields) = value else { throw PairingLinkError.malformed }
        let requiredKeys: Set<String> = ["v", "binding", "minimumRevision", "addresses", "relays"]
        let hasManaged = fields["managed"] != nil
        let root = try value.object(keys: hasManaged ? requiredKeys.union(["managed"]) : requiredKeys)
        let managed: ManagedConnection?
        let routeRevision: UInt64
        if let value = root["managed"] {
            let fields = try value.object(keys: ["origin", "deployment_id", "route_revision"])
            managed = try ManagedConnection(origin: fields["origin"]!.string(), deploymentID: fields["deployment_id"]!.string())
            routeRevision = try fields["route_revision"]!.decimal(nonzero: false)
        } else {
            managed = nil
            routeRevision = 0
        }
        let binding = try PeerBinding(value: root["binding"]!)
        guard try root["v"]!.integer() == 2, try root["minimumRevision"]!.decimal(nonzero: true) == binding.revision else { throw PairingLinkError.malformed }
        try self.init(binding: binding, addresses: Self.addresses(root["addresses"]!), relays: Self.relays(root["relays"]!), managed: managed, routeRevision: routeRevision)
    }
    public func updatingBinding(_ bytes: Data) throws -> Self {
        let candidate = try PeerBinding(value: StrictJSON.parse(bytes, limit: 8192))
        try binding.checkUpdate(to: candidate)
        return try Self(binding: candidate, addresses: addresses, relays: relays, managed: managed, routeRevision: routeRevision)
    }
    func updatingRoutes(direct: String, relays: String) throws -> Self {
        let directLines = direct.split(whereSeparator: \.isNewline)
            .map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        let relayLines = relays.split(whereSeparator: \.isNewline)
            .map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        guard directLines.count <= 8, !directLines.isEmpty || !relayLines.isEmpty else {
            throw PairingLinkError.malformed
        }
        let addresses = try directLines.map { try PeerPairingLink.parseDirectAddress($0, requireCanonical: false) }
        guard Set(addresses).count == addresses.count else { throw PairingLinkError.malformed }
        let relays = try Self.relays(.array(relayLines.map { .string($0) }))
        return try Self(binding: binding, addresses: addresses, relays: relays, managed: managed, routeRevision: routeRevision)
    }
    var json: StrictJSON.Value {
        var fields: [String: StrictJSON.Value] = ["v": .number("2"), "binding": binding.json,
        "minimumRevision": .string(String(binding.revision)), "addresses": .array(addresses.map { .object(["host": .string($0.host), "port": .number(String($0.port))]) }),
        "relays": .array(relays.map { .string($0) })]
        if let managed {
            fields["managed"] = .object(["origin": .string(managed.origin),
                "deployment_id": .string(managed.deploymentID), "route_revision": .string(String(routeRevision))])
        }
        return .object(fields)
    }
    public func canonicalJSON() throws -> Data { try JSONEncoder().encode(json) }
    public init(from decoder: Decoder) throws { try self.init(validatedValue: StrictJSON.Value(from: decoder)) }
    public func encode(to encoder: Encoder) throws { try json.encode(to: encoder) }
    static func addresses(_ value: StrictJSON.Value) throws -> [HostAddress] {
        let values = try value.array()
        guard values.count <= 8 else { throw PairingLinkError.malformed }
        var seen = Set<HostAddress>()
        return try values.map {
            let root = try $0.object(keys: ["host", "port"])
            let port = try root["port"]!.integer()
            guard (1...65535).contains(port) else { throw PairingLinkError.malformed }
            let address = try HostAddress(host: normalizeHost(root["host"]!.string()), port: UInt16(port))
            guard seen.insert(address).inserted else { throw PairingLinkError.malformed }
            return address
        }
    }
    static func relays(_ value: StrictJSON.Value) throws -> [String] {
        let values = try value.array()
        guard values.count <= 4 else { throw PairingLinkError.malformed }
        var seen = Set<String>()
        return try values.map {
            let normalized = try normalizeRelay($0.string())
            guard seen.insert(normalized).inserted else { throw PairingLinkError.malformed }
            return normalized
        }
    }
}

func normalizeHost(_ text: String) throws -> String {
    guard !text.isEmpty, text.utf8.count <= 253, text.utf8.allSatisfy({ $0 < 128 }) else { throw PairingLinkError.malformed }
    var ipv4 = in_addr(), ipv6 = in6_addr()
    var buffer = [CChar](repeating: 0, count: Int(INET6_ADDRSTRLEN))
    if inet_pton(AF_INET, text, &ipv4) == 1 {
        inet_ntop(AF_INET, &ipv4, &buffer, socklen_t(buffer.count)); return String(decoding: buffer.prefix(while: { $0 != 0 }).map { UInt8(bitPattern: $0) }, as: UTF8.self)
    }
    if inet_pton(AF_INET6, text, &ipv6) == 1 {
        inet_ntop(AF_INET6, &ipv6, &buffer, socklen_t(buffer.count))
        let rendered = String(decoding: buffer.prefix(while: { $0 != 0 }).map { UInt8(bitPattern: $0) }, as: UTF8.self)
        // Rust uses dotted decimal for IPv4-mapped addresses only. Darwin
        // also uses it for IPv4-compatible addresses, so restore hex there.
        guard rendered.hasPrefix("::"), rendered.contains("."), !rendered.hasPrefix("::ffff:") else { return rendered }
        return withUnsafeBytes(of: ipv6) { bytes in
            let high = UInt16(bytes[12]) << 8 | UInt16(bytes[13])
            let low = UInt16(bytes[14]) << 8 | UInt16(bytes[15])
            let tail = String(low, radix: 16)
            return high == 0 ? "::\(tail)" : "::\(String(high, radix: 16)):\(tail)"
        }
    }
    let name = text.hasSuffix(".") ? String(text.dropLast()).lowercased() : text.lowercased()
    guard !name.isEmpty, !name.allSatisfy({ $0.isNumber || $0 == "." }), name.split(separator: ".", omittingEmptySubsequences: false).allSatisfy({ label in
        !label.isEmpty && label.count <= 63 && label.first != "-" && label.last != "-" && label.utf8.allSatisfy { (97...122).contains($0) || (48...57).contains($0) || $0 == 45 }
    }) else { throw PairingLinkError.malformed }
    return name
}
func normalizeRelay(_ text: String) throws -> String {
    guard !text.isEmpty, text.utf8.count <= 512, !text.contains("\\"), !text.contains(where: { $0.isWhitespace }),
          let schemeEnd = text.range(of: "://"), text[..<schemeEnd.lowerBound].lowercased() == "https" else { throw PairingLinkError.malformed }
    let rest = text[schemeEnd.upperBound...]
    // Check the raw path before URLComponents can normalize dot segments.
    if let slash = rest.firstIndex(of: "/"), rest[slash...] != "/" { throw PairingLinkError.malformed }
    guard let url = URLComponents(string: text), url.scheme?.lowercased() == "https", let host = url.host, !host.isEmpty,
          url.user == nil, url.password == nil, url.query == nil, url.fragment == nil,
          url.path.isEmpty || url.path == "/", url.port == nil || (1...65535).contains(url.port!) else { throw PairingLinkError.malformed }
    var normalized = url
    normalized.scheme = "https"; normalized.host = host.lowercased(); normalized.path = "/"
    if normalized.port == 443 { normalized.port = nil }
    guard let result = normalized.string else { throw PairingLinkError.malformed }
    return result
}

extension Data {
    var base64URLEncoded: String { base64EncodedString().replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "") }
    static func decodeBase64URL(_ text: String, count: Int? = nil) throws -> Data {
        guard !text.isEmpty, text.utf8.allSatisfy({ (65...90).contains($0) || (97...122).contains($0) || (48...57).contains($0) || $0 == 45 || $0 == 95 }),
              let data = Data(base64Encoded: text.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/") + String(repeating: "=", count: (4 - text.count % 4) % 4)),
              data.base64URLEncoded == text, count == nil || data.count == count else { throw PairingLinkError.malformed }
        return data
    }
}

/// A bounded JSON scanner retains the spelling of numbers and rejects duplicate
/// decoded keys before Foundation has an opportunity to collapse them.
public enum StrictJSON {
    indirect enum Value: Sendable, Codable {
        case object([String: Value]), array([Value]), string(String), number(String), bool(Bool), null
        func object(keys: Set<String>) throws -> [String: Value] {
            guard case let .object(value) = self, Set(value.keys) == keys else { throw PairingLinkError.malformed }; return value
        }
        func array() throws -> [Value] { guard case let .array(value) = self else { throw PairingLinkError.malformed }; return value }
        func string() throws -> String { guard case let .string(value) = self else { throw PairingLinkError.malformed }; return value }
        func integer() throws -> UInt64 {
            guard case let .number(value) = self, !value.isEmpty, value.utf8.allSatisfy({ (48...57).contains($0) }), let n = UInt64(value) else { throw PairingLinkError.malformed }; return n
        }
        func decimal(nonzero: Bool) throws -> UInt64 {
            let value = try string()
            guard !value.isEmpty, value == "0" || value.first != "0", value.utf8.allSatisfy({ (48...57).contains($0) }), let n = UInt64(value), !nonzero || n != 0 else { throw PairingLinkError.malformed }; return n
        }
        init(from decoder: Decoder) throws {
            let single = try decoder.singleValueContainer()
            if single.decodeNil() { self = .null }
            else if let object = try? single.decode([String: Value].self) { self = .object(object) }
            else if let array = try? single.decode([Value].self) { self = .array(array) }
            else if let string = try? single.decode(String.self) { self = .string(string) }
            else if let boolean = try? single.decode(Bool.self) { self = .bool(boolean) }
            else if let number = try? single.decode(UInt64.self) { self = .number(String(number)) }
            else { throw PairingLinkError.malformed }
        }
        func encode(to encoder: Encoder) throws {
            var single = encoder.singleValueContainer()
            switch self {
            case let .object(value): try single.encode(value)
            case let .array(value): try single.encode(value)
            case let .string(value): try single.encode(value)
            case let .number(value): guard let n = UInt64(value) else { throw PairingLinkError.malformed }; try single.encode(n)
            case let .bool(value): try single.encode(value)
            case .null: try single.encodeNil()
            }
        }
    }
    public static func validate(_ bytes: Data) throws { _ = try parse(bytes, limit: bytes.count) }
    static func parse(_ bytes: Data, limit: Int) throws -> Value {
        guard bytes.count <= limit, String(data: bytes, encoding: .utf8) != nil else { throw PairingLinkError.malformed }
        var parser = Parser(bytes: Array(bytes)); let result = try parser.value(depth: 0)
        parser.whitespace(); guard parser.index == parser.bytes.count else { throw PairingLinkError.malformed }; return result
    }
    private struct Parser {
        let bytes: [UInt8]; var index = 0
        mutating func whitespace() { while index < bytes.count && [UInt8(32), 10, 13, 9].contains(bytes[index]) { index += 1 } }
        mutating func consume(_ byte: UInt8) -> Bool { whitespace(); if index < bytes.count && bytes[index] == byte { index += 1; return true }; return false }
        mutating func string() throws -> String {
            whitespace(); let start = index
            guard consume(34) else { throw PairingLinkError.malformed }
            while index < bytes.count {
                let c = bytes[index]; index += 1
                if c == 92 { guard index < bytes.count else { break }; index += 1 }
                else if c == 34 { return try JSONDecoder().decode(String.self, from: Data(bytes[start..<index])) }
                else if c < 32 { break }
            }
            throw PairingLinkError.malformed
        }
        mutating func value(depth: Int) throws -> Value {
            guard depth <= 32 else { throw PairingLinkError.malformed }; whitespace()
            guard index < bytes.count else { throw PairingLinkError.malformed }
            if bytes[index] == 34 { return .string(try string()) }
            if consume(123) {
                var fields: [String: Value] = [:]
                if consume(125) { return .object(fields) }
                repeat {
                    let key = try string(); guard fields[key] == nil, consume(58) else { throw PairingLinkError.malformed }
                    fields[key] = try value(depth: depth + 1)
                    if consume(125) { return .object(fields) }
                } while consume(44)
                throw PairingLinkError.malformed
            }
            if consume(91) {
                var values: [Value] = []
                if consume(93) { return .array(values) }
                repeat { values.append(try value(depth: depth + 1)); if consume(93) { return .array(values) } } while consume(44)
                throw PairingLinkError.malformed
            }
            let start = index
            while index < bytes.count && ![UInt8(32), 10, 13, 9, 44, 93, 125].contains(bytes[index]) { index += 1 }
            let token = String(decoding: bytes[start..<index], as: UTF8.self)
            switch token { case "null": return .null; case "true": return .bool(true); case "false": return .bool(false); default:
                // Foundation validates JSON numeric grammar; retain its exact spelling.
                guard !token.isEmpty, (try? JSONSerialization.jsonObject(with: Data(token.utf8), options: .fragmentsAllowed)) is NSNumber else { throw PairingLinkError.malformed }
                return .number(token)
            }
        }
    }
}
