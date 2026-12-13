import Foundation
import SwiftProtobuf

/// Accounts application-owned network byte buffers, not the entire Swift heap or
/// the caller's original photo. Permits are obtained before encoding/allocation.
final class PeerBufferBudget: @unchecked Sendable {
    static let shared = PeerBufferBudget()
    final class Lease: @unchecked Sendable {
        private let budget: PeerBufferBudget
        let bytes: Int
        fileprivate let bulk: Bool
        fileprivate init(_ budget: PeerBufferBudget, _ bytes: Int, _ bulk: Bool) {
            self.budget = budget; self.bytes = bytes; self.bulk = bulk
        }
        deinit { budget.release(bytes, bulk: bulk) }
    }
    private let lock = NSLock()
    private let limit: Int
    private let controlReserve: Int
    private var used = 0
    private var bulkUsed = 0
    init(limit: Int = 256 * 1024 * 1024, controlReserve: Int = 1024 * 1024) {
        self.limit = limit; self.controlReserve = controlReserve
    }
    var usedBytes: Int { lock.withLock { used } }
    func reserve(_ bytes: Int, bulk: Bool) throws -> Lease {
        try lock.withLock {
            guard bytes >= 0, bytes <= limit - used,
                  !bulk || bytes <= limit - controlReserve - used else {
                throw BridgeFailure.host("resource_limit")
            }
            used += bytes; if bulk { bulkUsed += bytes }
            return Lease(self, bytes, bulk)
        }
    }
    private func release(_ bytes: Int, bulk: Bool) {
        lock.withLock { used -= bytes; if bulk { bulkUsed -= bytes } }
    }
    func produce(reserving bytes: Int, bulk: Bool, _ producer: () throws -> Data) throws -> PeerBufferedFrame {
        let lease = try reserve(bytes, bulk: bulk)
        return try PeerBufferedFrame(data: producer(), lease: lease)
    }
    func copy(_ data: Data, bulk: Bool) throws -> Data {
        let buffer = try PeerOwnedBuffer(count: data.count, budget: self, bulk: bulk)
        try buffer.append(data)
        return try buffer.finish()
    }
}

struct PeerBufferedFrame: Sendable {
    let data: Data
    let lease: PeerBufferBudget.Lease?
}

/// Fixed allocation. Data's custom deallocator captures its permit, so retained
/// copies (including NSData/cache consumers) keep the allocation charged.
final class PeerOwnedBuffer {
    private var pointer: UnsafeMutableRawPointer?
    private let count: Int
    private var filled = 0
    private var lease: PeerBufferBudget.Lease?
    init(count: Int, budget: PeerBufferBudget = .shared, bulk: Bool = true) throws {
        lease = try budget.reserve(count, bulk: bulk)
        self.count = count
        pointer = .allocate(byteCount: max(1, count), alignment: 16)
    }
    deinit { pointer?.deallocate() }
    func append(_ data: Data) throws { try append(data, range: 0..<data.count) }
    func append(_ data: Data, range: Range<Int>) throws {
        guard let pointer, range.lowerBound >= 0, range.upperBound <= data.count,
              range.count <= count - filled else { throw BridgeFailure.host("invalid_response") }
        data.withUnsafeBytes { source in
            if let base = source.baseAddress { pointer.advanced(by: filled).copyMemory(from: base.advanced(by: range.lowerBound), byteCount: range.count) }
        }
        filled += range.count
    }
    func finish() throws -> Data {
        guard filled == count, let pointer, let lease else { throw BridgeFailure.host("invalid_response") }
        self.pointer = nil; self.lease = nil
        return Data(bytesNoCopy: pointer, count: count, deallocator: .custom { pointer, _ in
            pointer.deallocate(); withExtendedLifetime(lease) {}
        })
    }
}

/// Conservative protobuf encoded-size bound; traversal never encodes/copies a
/// payload. Scalars/tags/lengths reserve their worst wire size. Current mobile
/// messages contain no maps; Visitor's defaults traverse repeated fields.
struct PeerEncodingBound: Visitor {
    var bytes = 0
    static func size<M: Message>(_ message: M) throws -> Int {
        var visitor = Self(); try message.traverse(visitor: &visitor); return max(1, visitor.bytes)
    }
    mutating func visitUnknown(bytes: Data) throws { self.bytes += bytes.count }
    mutating func visitSingularDoubleField(value: Double, fieldNumber: Int) throws { bytes += 18 }
    mutating func visitSingularInt64Field(value: Int64, fieldNumber: Int) throws { bytes += 20 }
    mutating func visitSingularUInt64Field(value: UInt64, fieldNumber: Int) throws { bytes += 20 }
    mutating func visitSingularBoolField(value: Bool, fieldNumber: Int) throws { bytes += 11 }
    mutating func visitSingularStringField(value: String, fieldNumber: Int) throws { bytes += value.utf8.count + 20 }
    mutating func visitSingularBytesField(value: Data, fieldNumber: Int) throws { bytes += value.count + 20 }
    mutating func visitSingularEnumField<E: SwiftProtobuf.Enum>(value: E, fieldNumber: Int) throws { bytes += 20 }
    mutating func visitSingularMessageField<M: Message>(value: M, fieldNumber: Int) throws {
        bytes += 20; try value.traverse(visitor: &self)
    }
    mutating func visitMapField<K, V: MapValueType>(fieldType: _ProtobufMap<K, V>.Type, value: _ProtobufMap<K, V>.BaseType, fieldNumber: Int) throws {
        for (k, v) in value { bytes += 20; try K.visitSingular(value: k, fieldNumber: 1, with: &self); try V.visitSingular(value: v, fieldNumber: 2, with: &self) }
    }
    mutating func visitMapField<K, V>(fieldType: _ProtobufEnumMap<K, V>.Type, value: _ProtobufEnumMap<K, V>.BaseType, fieldNumber: Int) throws where V.RawValue == Int {
        for (k, v) in value { bytes += 20; try K.visitSingular(value: k, fieldNumber: 1, with: &self); try visitSingularEnumField(value: v, fieldNumber: 2) }
    }
    mutating func visitMapField<K, V>(fieldType: _ProtobufMessageMap<K, V>.Type, value: _ProtobufMessageMap<K, V>.BaseType, fieldNumber: Int) throws {
        for (k, v) in value { bytes += 20; try K.visitSingular(value: k, fieldNumber: 1, with: &self); try visitSingularMessageField(value: v, fieldNumber: 2) }
    }

}
