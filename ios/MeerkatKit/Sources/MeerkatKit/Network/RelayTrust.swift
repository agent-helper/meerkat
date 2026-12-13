import CryptoKit
import Foundation
import MeerkatIroh
import Security

/// A confirmation prompt describes the same canonical HTTPS origin and bytes
/// that will later be used for TLS verification.
public struct RelayTrustBundle: Equatable, Sendable {
    public static let sizeLimit = 32 * 1024
    public let origin: String
    public let certificate: Data

    public init(data: Data) throws {
        let fields = try StrictJSON.parse(data, limit: Self.sizeLimit).object(keys: ["version", "origin", "ca_der"])
        let origin = try fields["origin"]!.string()
        let base64 = try fields["ca_der"]!.string()
        guard try fields["version"]!.integer() == 1, !origin.contains("%"),
              try normalizeRelay(origin) == origin + "/",
              // URLComponents preserves some alternate IPv4 and port spellings.
              // The trust key must also match the URL actually used by Iroh.
              try RelayMap.fromUrls(urls: [origin]).urls() == [origin + "/"],
              let der = Data(base64Encoded: base64), (1...16384).contains(der.count),
              der.base64EncodedString() == base64,
              let cert = SecCertificateCreateWithData(nil, der as CFData),
              SecCertificateCopyKey(cert) != nil, Self.isCA(der) else { throw PairingLinkError.malformed }
        self.origin = origin
        self.certificate = der
    }

    // Security.framework validates the certificate encoding. On iOS it doesn't
    // expose certificate extensions, so read the CA bit from BasicConstraints.
    private static func isCA(_ der: Data) -> Bool {
        var certificate = der[...]
        guard var sequence = take(0x30, from: &certificate), certificate.isEmpty,
              var tbs = take(0x30, from: &sequence) else { return false }
        _ = take(0xa0, from: &tbs) // explicit version
        for tag: UInt8 in [0x02, 0x30, 0x30, 0x30, 0x30, 0x30] {
            guard take(tag, from: &tbs) != nil else { return false }
        }
        _ = take(0x81, from: &tbs) // issuerUniqueID
        _ = take(0x82, from: &tbs) // subjectUniqueID
        guard var explicit = take(0xa3, from: &tbs),
              var extensions = take(0x30, from: &explicit) else { return false }
        var isCA = false
        while !extensions.isEmpty {
            guard var ext = take(0x30, from: &extensions),
                  let oid = take(0x06, from: &ext) else { return false }
            _ = take(0x01, from: &ext) // critical
            guard var value = take(0x04, from: &ext) else { return false }
            if oid.elementsEqual([0x55, 0x1d, 0x13]) {
                guard var constraints = take(0x30, from: &value),
                      let ca = take(0x01, from: &constraints), ca.elementsEqual([0xff]) else { return false }
                isCA = true
            } else if oid.elementsEqual([0x55, 0x1d, 0x0f]) {
                // KeyUsage bit 5 (keyCertSign) must be set if the extension exists.
                guard let bits = take(0x03, from: &value), let first = bits.dropFirst().first,
                      first & 0x04 != 0 else { return false }
            }
        }
        return isCA
    }

    private static func take(_ tag: UInt8, from input: inout Data.SubSequence) -> Data.SubSequence? {
        guard input.first == tag else { return nil }
        var rest = input.dropFirst()
        guard let lengthByte = rest.popFirst() else { return nil }
        var length = Int(lengthByte)
        if lengthByte >= 128 {
            let count = length - 128
            guard (1...2).contains(count), rest.count >= count else { return nil }
            length = rest.prefix(count).reduce(0) { $0 * 256 + Int($1) }
            rest = rest.dropFirst(count)
        }
        guard length <= rest.count else { return nil }
        input = rest.dropFirst(length)
        return rest.prefix(length)
    }

    public static func fingerprint(_ certificate: Data) -> String {
        SHA256.hash(data: certificate).map { String(format: "%02X", $0) }.joined(separator: ":")
    }
}

/// Compare the previous value inside the same lock as the atomic write so a
/// replacement always applies to the certificate the user actually reviewed.
public final class RelayTrustStore: @unchecked Sendable {
    public static let shared = RelayTrustStore(directory: URL.applicationSupportDirectory.appending(path: "RelayTrust"))
    private let directory: URL
    private let lock = NSLock()

    init(directory: URL) { self.directory = directory }

    private var file: URL { directory.appending(path: "roots.json") }

    private func read() throws -> [String: Data] {
        do { return try JSONDecoder().decode([String: Data].self, from: Data(contentsOf: file)) }
        catch let error as CocoaError where error.code == .fileReadNoSuchFile { return [:] }
    }

    public func certificates() throws -> [String: Data] {
        try lock.withLock { try read() }
    }

    func roots(for normalizedRelays: [String]) throws -> [String: Data] {
        guard !normalizedRelays.isEmpty else { return [:] }
        let origins = Set(normalizedRelays.map { String($0.dropLast()) })
        return try certificates().filter { origins.contains($0.key) }
    }

    public func approve(_ bundle: RelayTrustBundle, replacing expected: Data?) throws {
        try update(bundle.origin, expected: expected, certificate: bundle.certificate)
    }

    public func remove(origin: String, expected: Data) throws {
        try update(origin, expected: expected, certificate: nil)
    }

    private func update(_ origin: String, expected: Data?, certificate: Data?) throws {
        try lock.withLock {
            var roots = try read()
            guard roots[origin] == expected else { throw CocoaError(.fileWriteFileExists) }
            roots[origin] = certificate
            guard roots.count <= 32 else { throw CocoaError(.fileWriteOutOfSpace) }
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            try JSONEncoder().encode(roots).write(to: file, options: .atomic)
        }
    }
}
