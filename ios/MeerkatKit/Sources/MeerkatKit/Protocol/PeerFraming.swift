/// Remote framing validation, performed before allocating payload memory.
public enum PeerFraming {
    public enum Error: Swift.Error, Equatable {
        case invalidLength(UInt32)
        case truncatedPrefix
        case incompatibleVersion(UInt32)
        case unknownStreamKind(UInt32)
        case invalidCapabilities
    }
    public struct Capabilities: Equatable, Sendable {
        public let maxFrameBytes: UInt32
        public let maxBulkStreams: UInt32
        public init(maxFrameBytes: UInt32, maxBulkStreams: UInt32) {
            self.maxFrameBytes = maxFrameBytes
            self.maxBulkStreams = maxBulkStreams
        }
    }
    public enum StreamKind: UInt32, Sendable { case control = 1, attachment = 2 }
    public static let maxFrameBytes: UInt32 = 128 * 1024 * 1024
    public static func decodeLengthPrefix(_ prefix: [UInt8], limit: UInt32) throws -> UInt32 {
        guard prefix.count == 4 else { throw Error.truncatedPrefix }
        let length = prefix.reduce(UInt32(0)) { ($0 << 8) | UInt32($1) }
        guard length > 0, length <= limit, length <= maxFrameBytes else { throw Error.invalidLength(length) }
        return length
    }
    public static func validateVersion(_ version: UInt32) throws {
        guard version == 1 else { throw Error.incompatibleVersion(version) }
    }
    public static func streamKind(_ value: UInt32) throws -> StreamKind {
        guard let kind = StreamKind(rawValue: value) else { throw Error.unknownStreamKind(value) }
        return kind
    }
    public static func negotiate(_ a: Capabilities, _ b: Capabilities) throws -> Capabilities {
        for caps in [a, b] {
            guard caps.maxFrameBytes > 0, caps.maxFrameBytes <= maxFrameBytes, caps.maxBulkStreams <= 4 else {
                throw Error.invalidCapabilities
            }
        }
        return Capabilities(maxFrameBytes: min(a.maxFrameBytes, b.maxFrameBytes), maxBulkStreams: min(a.maxBulkStreams, b.maxBulkStreams))
    }
}
