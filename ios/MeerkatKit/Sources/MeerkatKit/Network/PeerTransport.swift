import Foundation
import MeerkatIroh
import SwiftProtobuf

typealias PeerDial = @Sendable (Endpoint, EndpointAddr, CancellationHandle) async throws -> Connection

public enum PeerPath: Equatable, Sendable {
    case direct(String), relay(String), unknown
}

/// No implicit public relay/discovery preset. The endpoint secret is a distinct
/// Ed25519 identity, supplied by a durable-store owner (or ephemeral test owner).
public struct PeerEndpointConfiguration: Sendable {
    public let networkSecret: Data
    public let bindAddress: String?
    public let relayURLs: [String]
    var trustedRelayRoots: [String: Data]?
    public let disablePortMapping: Bool

    public init(networkSecret: Data, bindAddress: String? = nil, relayURLs: [String] = [],
                disablePortMapping: Bool = true) throws {
        guard networkSecret.count == 32 else { throw PeerHandshake.Error.invalidProof }
        for relay in relayURLs { try Self.validateRelay(relay) }
        self.networkSecret = networkSecret
        self.bindAddress = bindAddress
        self.relayURLs = relayURLs
        self.disablePortMapping = disablePortMapping
    }
    static func validateRelay(_ relay: String) throws {
        guard let url = URLComponents(string: relay), url.scheme == "https", let host = url.host, !host.isEmpty,
              url.user == nil, url.password == nil, url.query == nil, url.fragment == nil,
              url.path.isEmpty || url.path == "/", url.port == nil || (1...65535).contains(url.port!) else {
            throw TransportError.failed("invalid explicit relay URL")
        }
    }
    func bind() async throws -> Endpoint {
        let roots = try trustedRelayRoots ?? RelayTrustStore.shared.roots(for: relayURLs.map(normalizeRelay))
        let map = RelayMap.empty()
        for url in relayURLs { try map.insert(config: RelayConfig(url: url)) }
        let relay = RelayMode.custom(map: map)
        // Fixed bind addresses pass through unchanged: a conflict is an error,
        // never a retry on port zero. Minimal does not install N0 services.
        return try await Endpoint.bind(options: EndpointOptions(transport: EndpointTransportOptions(maxConcurrentBidi: 5, maxConcurrentUni: 0, streamReceiveWindow: 1024 * 1024, receiveWindow: 8 * 1024 * 1024, sendWindow: 8 * 1024 * 1024), preset: presetMinimal(), bindAddr: bindAddress,
            disablePortMapping: disablePortMapping, systemDnsOnly: true, singleBind: bindAddress != nil, secretKey: networkSecret,
            alpns: [Data("meerkat/1".utf8)], relayMode: relay, relayCaRoots: roots))
    }
}

/// Exact field-8 envelope, preserving protobuf business-frame bytes verbatim.
/// The complete outer payload, including envelope overhead, must fit the limit.
enum PeerControlFraming {
    static func wrap(_ data: Data, limit: UInt32) throws -> Data {
        try header(payloadSize: data.count, limit: limit) + data
    }
    static func header(payloadSize: Int, limit: UInt32) throws -> Data {
        guard payloadSize > 0, payloadSize <= Int(limit) else { throw TransportError.failed("invalid peer frame length") }
        var envelope = Data([0x42])
        var n = UInt32(payloadSize)
        repeat {
            let byte = UInt8(n & 127)
            n >>= 7
            envelope.append(byte | (n == 0 ? 0 : 128))
        } while n != 0
        guard payloadSize + envelope.count <= Int(limit) else { throw TransportError.failed("invalid peer frame length") }
        return prefix(UInt32(payloadSize + envelope.count)) + envelope
    }
    static func prefix(_ length: UInt32) -> Data {
        Data([UInt8(truncatingIfNeeded: length >> 24), UInt8(truncatingIfNeeded: length >> 16),
              UInt8(truncatingIfNeeded: length >> 8), UInt8(truncatingIfNeeded: length)])
    }
    static func unwrap(_ envelope: Data, limit: UInt32) throws -> Data {
        guard envelope.count <= Int(limit), envelope.first == 0x42 else { throw TransportError.failed("invalid peer envelope") }
        var n: UInt32 = 0
        var used = 1
        while used < envelope.count && used <= 5 {
            let byte = envelope[envelope.startIndex + used]
            if used == 5 && byte > 15 { break }
            n |= UInt32(byte & 127) << ((used - 1) * 7)
            used += 1
            if byte & 128 == 0 {
                guard n > 0, Int(n) + used == envelope.count else { break }
                return envelope.dropFirst(used)
            }
        }
        throw TransportError.failed("invalid peer envelope")
    }
}

/// One FIFO owner per stream half; close wakes queued operations synchronously.
private final class PeerLane: @unchecked Sendable {
    private let lock = NSLock()
    private var busy = false
    private var closed = false
    private var waiters: [CheckedContinuation<Void, any Error>] = []
    func acquire() async throws {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            lock.withLock {
                if closed { continuation.resume(throwing: TransportError.closed) }
                else if !busy { busy = true; continuation.resume() }
                else if waiters.count < 128 { waiters.append(continuation) }
                else { continuation.resume(throwing: TransportError.failed("peer operation queue full")) }
            }
        }
    }
    func release() {
        lock.withLock {
            if !waiters.isEmpty { waiters.removeFirst().resume() }
            else { busy = false }
        }
    }
    func close() {
        lock.withLock {
            closed = true
            for waiter in waiters { waiter.resume(throwing: TransportError.closed) }
            waiters.removeAll()
        }
    }
}

/// A send reservation and its write turn. Admission and begin are synchronous,
/// allowing the transport to reserve ownership before any asynchronous work.
final class PeerWriteQueue: @unchecked Sendable {
    enum Turn: Sendable {
        case active
        case queued(AsyncThrowingStream<Void, any Error>)
        func wait() async throws {
            if case let .queued(stream) = self {
                var iterator = stream.makeAsyncIterator()
                guard try await iterator.next() != nil else { throw CancellationError() }
            }
        }
    }
    struct Ticket: Sendable {
        fileprivate let queue: PeerWriteQueue
        fileprivate let id: UUID
        func begin() throws -> Turn { try queue.begin(id) }
        func release() { queue.release(id) }
    }
    private struct Entry {
        let id: UUID
        let bytes: Int
        var began = false
        var continuation: AsyncThrowingStream<Void, any Error>.Continuation?
    }
    private let lock = NSLock()
    private var closed = false
    private var entries: [Entry] = []
    private var queuedBytes = 0

    func admit(_ bytes: Int) throws -> Ticket {
        try lock.withLock {
            guard !closed else { throw TransportError.closed }
            let exempt = entries.isEmpty
            guard bytes > 0, bytes <= Int(PeerFraming.maxFrameBytes) + 4, entries.count < 128,
                  exempt || bytes <= 8 * 1024 * 1024 - queuedBytes else {
                throw TransportError.failed("peer send queue full")
            }
            let id = UUID()
            // The head owns the active position now, even if its task is
            // preempted before begin(). Every later admission is queued/charged.
            entries.append(Entry(id: id, bytes: bytes))
            if !exempt { queuedBytes += bytes }
            return Ticket(queue: self, id: id)
        }
    }
    private func begin(_ id: UUID) throws -> Turn {
        try lock.withLock {
            guard !closed, let index = entries.firstIndex(where: { $0.id == id }) else { throw TransportError.closed }
            guard !entries[index].began else { throw TransportError.failed("peer write ticket already started") }
            entries[index].began = true
            if index == 0 { return .active }
            let (stream, continuation) = AsyncThrowingStream<Void, any Error>.makeStream(bufferingPolicy: .bufferingNewest(1))
            entries[index].continuation = continuation
            return .queued(stream)
        }
    }
    private func release(_ id: UUID) {
        lock.withLock {
            guard let index = entries.firstIndex(where: { $0.id == id }) else { return }
            let entry = entries.remove(at: index)
            if index != 0 {
                queuedBytes -= entry.bytes
                entry.continuation?.finish(throwing: TransportError.closed)
            } else if !entries.isEmpty {
                // Promotion and removal of its queued charge are one operation.
                queuedBytes -= entries[0].bytes
                entries[0].continuation?.yield(())
                entries[0].continuation?.finish()
                entries[0].continuation = nil
            }
        }
    }
    func close() {
        lock.withLock {
            closed = true
            for entry in entries { entry.continuation?.finish(throwing: TransportError.closed) }
            entries.removeAll(); queuedBytes = 0
        }
    }
}

/// Authenticated control-stream owner. Only connect/authenticate or pair create
/// a public instance. Every partial-frame I/O failure is terminal.
public final class PeerTransport: PeerMessageTransport, @unchecked Sendable {
    private let lock = NSLock()
    private let pathCallbacks = NSRecursiveLock()
    private var endpoint: Endpoint?
    private var endpointLease: PeerEndpointPool.Lease?
    private var connection: Connection?
    private var sendStream: SendStream?
    private var receiveStream: RecvStream?
    private var watch: WatchHandle?
    private var closed = false
    private var tokens: [UUID: CancellationHandle] = [:]
    private var limit: UInt32 = 65536
    private var ready = false
    private var bulkStreams: UInt32 = 0
    var resourceStreams: UInt32 { lock.withLock { bulkStreams } }
    private var path: PeerPath = .unknown
    private let reads = PeerLane()
    private let writes = PeerWriteQueue()
    let sendChunkBudget = PeerBufferBudget(limit: 8 * 1024 * 1024, controlReserve: 1024 * 1024)
    private let onPath: @Sendable (PeerPath) -> Void
    private let identityLease: PeerBufferBudget.Lease
    let localEndpoint: Data
    let remoteEndpoint: Data

    init(endpoint: Endpoint, connection: Connection, stream: BiStream,
         onPath: @escaping @Sendable (PeerPath) -> Void = { _ in }, lease: PeerEndpointPool.Lease? = nil) throws {
        identityLease = try PeerBufferBudget.shared.reserve(65536, bulk: false)
        self.endpoint = endpoint
        self.endpointLease = lease
        self.connection = connection
        self.sendStream = stream.send()
        self.receiveStream = stream.recv()
        self.localEndpoint = endpoint.id().toBytes()
        self.remoteEndpoint = connection.remoteId().toBytes()
        self.onPath = onPath
        self.watch = connection.watchPaths(callback: PeerPathCallback(owner: self))
        updatePaths(connection.paths())
    }
    deinit { close() }

    public var remoteAddress: String? {
        lock.withLock { if case let .direct(address) = path { address } else { nil } }
    }
    public var selectedPath: PeerPath { lock.withLock { path } }

    func activateRelayQad(_ ports: [String: UInt16]) {
        lock.withLock {
            if let endpointLease { endpointLease.setQadPorts(ports) }
        }
    }

    public static func authenticate(configuration: PeerEndpointConfiguration, trusted: PeerTrustedBinding,
                                    addresses: [String], relayURL: String? = nil, deviceID: String,
                                    signer: any DeviceSigner,
                                    onPath: @escaping @Sendable (PeerPath) -> Void = { _ in }) async throws -> (PeerTransport, PeerHandshake.Result) {
        try await connect(configuration: configuration, trust: .pinned(trusted), addresses: addresses, relayURLs: relayURL.map { [$0] } ?? [],
            signer: signer, deviceID: deviceID, invitation: nil, name: nil, persistBeforePair: nil, onPath: onPath)
    }
    public static func pair(configuration: PeerEndpointConfiguration, link: PeerPairingLink,
                            addresses: [String], name: String,
                            signer: any DeviceSigner, persistBeforePair: @escaping @Sendable () throws -> Void,
                            onPath: @escaping @Sendable (PeerPath) -> Void = { _ in }) async throws -> (PeerTransport, PeerHandshake.Result) {
        try await connect(configuration: configuration, trust: .invitation(link, pinned: []), addresses: addresses, relayURLs: link.relays,
            signer: signer, deviceID: nil, invitation: link.invitation, name: name,
            persistBeforePair: persistBeforePair, onPath: onPath)
    }

    static func dialEndpoint(_ endpoint: Endpoint, _ address: EndpointAddr, _ cancel: CancellationHandle) async throws -> Connection {
        try await endpoint.connectCancellable(addr: address, alpn: Data("meerkat/1".utf8), cancel: cancel)
    }

    static func connect(configuration: PeerEndpointConfiguration, trust: PeerHandshake.Trust,
                                addresses: [String], relayURLs: [String], signer: any DeviceSigner,
                                deviceID: String?, invitation: Data?, name: String?,
                                persistBeforePair: (@Sendable () throws -> Void)?,
                                onPath: @escaping @Sendable (PeerPath) -> Void, lease: PeerEndpointPool.Lease? = nil, dial: @escaping PeerDial = dialEndpoint, capabilities: PeerFraming.Capabilities = PeerHandshake.capabilities) async throws -> (PeerTransport, PeerHandshake.Result) {
        let candidate = try await openRoute(configuration: configuration, endpointID: trust.endpointID,
            addresses: addresses, relays: relayURLs, lease: lease, dial: dial,
            deadline: ContinuousClock.now.advanced(by: .seconds(20)))
        return try await authenticateRoute(candidate, trust: trust, signer: signer, deviceID: deviceID,
            invitation: invitation, name: name, persistBeforePair: persistBeforePair,
            onPath: onPath, capabilities: capabilities)
    }

    static func openRoute(configuration: PeerEndpointConfiguration, endpointID: Data,
                          addresses: [String], relays: [String], lease: PeerEndpointPool.Lease?,
                          dial: @escaping PeerDial, deadline: ContinuousClock.Instant) async throws -> PeerDialedRoute {
        guard relays.count <= 4, Set(relays).count == relays.count else { throw TransportError.failed("invalid relay hints") }
        for relay in relays {
            try PeerEndpointConfiguration.validateRelay(relay)
            guard configuration.relayURLs.contains(relay) else { throw TransportError.failed("relay not configured") }
        }
        let address = try EndpointAddr.fromParts(id: EndpointId.fromBytes(bytes: endpointID), relayUrls: relays, addresses: addresses)
        try Task.checkCancellation()
        let endpoint: Endpoint
        if let lease { endpoint = lease.endpoint } else { endpoint = try await configuration.bind() }
        guard ContinuousClock.now < deadline else { throw PeerRouteFailure.unreachable }
        let cancel = CancellationHandle()
        return try await withTaskCancellationHandler {
            try await withThrowingTaskGroup(of: PeerDialedRoute.self) { group in
                group.addTask {
                    do {
                        let connection = try await dial(endpoint, address, cancel)
                        let candidate = PeerDialedRoute(endpoint: endpoint, connection: connection, lease: lease)
                        try Task.checkCancellation()
                        return candidate
                    } catch {
                        try Task.checkCancellation()
                        if let iroh = error as? IrohError, iroh.kind() == .connect {
                            throw PeerRouteFailure.unreachable
                        }
                        if error as? TransportError == .timedOut { throw PeerRouteFailure.unreachable }
                        throw error
                    }
                }
                group.addTask {
                    try await Task.sleep(until: deadline, clock: .continuous)
                    cancel.cancel()
                    throw PeerRouteFailure.unreachable
                }
                defer { group.cancelAll() }
                guard let candidate = try await group.next() else { throw PeerRouteFailure.unreachable }
                return candidate
            }
        } onCancel: { cancel.cancel() }
    }

    static func authenticateRoute(_ candidate: PeerDialedRoute, trust: PeerHandshake.Trust,
                                  signer: any DeviceSigner, deviceID: String?, invitation: Data?, name: String?,
                                  persistBeforePair: (@Sendable () throws -> Void)?,
                                  onPath: @escaping @Sendable (PeerPath) -> Void,
                                  capabilities: PeerFraming.Capabilities) async throws -> (PeerTransport, PeerHandshake.Result) {
        try Task.checkCancellation()
        let connection = try candidate.takeConnection()
        let cancel = CancellationHandle()
        let pending = PeerPendingConnection()
        pending.set(connection)
        do {
            return try await withTaskCancellationHandler {
                try await withThrowingTaskGroup(of: (PeerTransport, PeerHandshake.Result).self) { auth in
                    // The authentication budget includes waiting for stream credit.
                    auth.addTask {
                        let stream = try await connection.openBiCancellable(cancel: cancel)
                        let transport = try PeerTransport(endpoint: candidate.endpoint, connection: connection,
                            stream: stream, onPath: onPath, lease: candidate.lease)
                        do {
                            let result = try await PeerHandshake.run(over: transport, trust: trust, signer: signer,
                                deviceID: deviceID, invitation: invitation, name: name,
                                persistBeforePair: persistBeforePair, offered: capabilities)
                            try Task.checkCancellation()
                            transport.lock.withLock { transport.limit = result.capabilities.maxFrameBytes; transport.bulkStreams = result.capabilities.maxBulkStreams; transport.ready = true }
                            return (transport, result)
                        } catch { transport.close(); throw error }
                    }
                    auth.addTask {
                        try await Task.sleep(for: .seconds(10))
                        cancel.cancel()
                        pending.close()
                        throw TransportError.timedOut
                    }
                    defer { auth.cancelAll() }
                    guard let result = try await auth.next() else { throw TransportError.closed }
                    return result
                }
            } onCancel: { cancel.cancel(); pending.close() }
        } catch {
            cancel.cancel()
            pending.close()
            throw error
        }
    }

    func sendMessage(_ message: ClientMessage) async throws { try await sendWire(message.wire) }
    func sendWire(_ message: Meerkat_V1_ClientMessage) async throws {
        let bound = try PeerEncodingBound.size(message) + 32
        let max = try lock.withLock { () throws -> UInt32 in
            guard ready, !closed else { throw TransportError.closed }; return limit
        }
        guard bound <= Int(max) else { throw BridgeFailure.host("invalid_input") }
        // Includes both nested ClientMessage and Frame encodings plus one FFI chunk.
        let ticket = try writes.admit(bound + 16)
        defer { ticket.release() }
        let encoded = try PeerBufferBudget.shared.produce(reserving: bound * 2 + 65536, bulk: false) {
            var frame = Meerkat_V1_Frame(); frame.body = try message.serializedData()
            return try frame.serializedData()
        }
        defer { withExtendedLifetime(encoded.lease) {} }
        let header = try PeerControlFraming.header(payloadSize: encoded.data.count, limit: max)
        try await write([header, encoded.data], ticket: ticket)
    }
    public func send(_ data: Data) async throws {
        let max = try lock.withLock { () throws -> UInt32 in
            guard ready, !closed else { throw TransportError.closed }
            return limit
        }
        let header = try PeerControlFraming.header(payloadSize: data.count, limit: max)
        let ticket = try writes.admit(header.count + data.count)
        defer { ticket.release() }
        let lease = try PeerBufferBudget.shared.reserve(data.count + 65536, bulk: false)
        defer { withExtendedLifetime(lease) {} }
        try await write([header, data], ticket: ticket)
    }
    public func receive(timeout: Duration?) async throws -> Data {
        let frame = try await receiveBuffered(timeout: timeout)
        // Compatibility entry point: the custom Data owner carries the lease.
        // Product Controller uses receiveBuffered to retain decode headroom too.
        return try PeerBufferBudget.shared.copy(frame.data, bulk: false)
    }
    func receiveBuffered(timeout: Duration?) async throws -> PeerBufferedFrame {
        let max = try lock.withLock { () throws -> UInt32 in
            guard ready, !closed else { throw TransportError.closed }; return limit
        }
        do {
            return try await deadline(timeout) {
                let frame = try await self.readBuffered(limit: max)
                return try PeerBufferedFrame(data: PeerControlFraming.unwrap(frame.data, limit: max), lease: frame.lease)
            }
        } catch { close(); throw error }
    }
    func openResource(_ owner: PeerResourceCancellation) async throws -> PeerResourceStream {
        let connection = try lock.withLock { () throws -> Connection in
            guard ready, !closed, let connection else { throw TransportError.closed }; return connection
        }
        let stream = try await connection.openBiCancellable(cancel: owner.token)
        try owner.install(stream)
        return PeerResourceStream(stream: stream, cancellation: owner, sendBudget: sendChunkBudget)
    }
    func exporter() throws -> Data {
        let connection = try lock.withLock { () throws -> Connection in
            guard !closed, let connection else { throw TransportError.closed }; return connection
        }
        return try connection.exportKeyingMaterial(label: Data("EXPORTER-Meerkat-peer-v1".utf8), context: Data(), length: 32)
    }
    func writeHandshake(_ control: Meerkat_V1_PeerControl) async throws {
        let lease = try PeerBufferBudget.shared.reserve(PeerEncodingBound.size(control) * 2 + 65536, bulk: false)
        defer { withExtendedLifetime(lease) {} }
        let bytes = try control.serializedData()
        guard !bytes.isEmpty, bytes.count <= 65536 else { throw TransportError.failed("handshake too large") }
        try await write(PeerControlFraming.prefix(UInt32(bytes.count)) + bytes)
    }
    func readHandshake() async throws -> Meerkat_V1_PeerControl {
        let frame = try await readBuffered(limit: 65536)
        defer { withExtendedLifetime(frame.lease) {} }
        return try Meerkat_V1_PeerControl(serializedBytes: frame.data)
    }

    private func readBuffered(limit: UInt32) async throws -> PeerBufferedFrame {
        try await withTaskCancellationHandler {
            do {
                try await reads.acquire()
                defer { reads.release() }
                try Task.checkCancellation()
                let (id, cancel, stream) = try lock.withLock { () throws -> (UUID, CancellationHandle, RecvStream) in
                    guard !closed, let receiveStream else { throw TransportError.closed }
                    let id = UUID(), token = CancellationHandle(); tokens[id] = token
                    return (id, token, receiveStream)
                }
                defer { _ = lock.withLock { tokens.removeValue(forKey: id) } }
                let prefix = try await stream.readExactCancellable(size: 4, cancel: cancel)
                let size = Int(try PeerFraming.decodeLengthPrefix(Array(prefix), limit: limit))
                // Raw payload, decoded Frame.body and decoded business bytes;
                // additionally allow one outstanding 64 KiB FFI read chunk.
                let lease = try PeerBufferBudget.shared.reserve(size * 3 + 65536, bulk: false)
                var data = Data()
                data.reserveCapacity(size)
                while data.count < size {
                    let chunk = min(65536, size - data.count)
                    data.append(try await stream.readExactCancellable(size: UInt32(chunk), cancel: cancel))
                }
                return PeerBufferedFrame(data: data, lease: lease)
            } catch { close(); if Task.isCancelled { throw CancellationError() }; throw error }
        } onCancel: { self.close() }
    }
    private func write(_ bytes: Data) async throws { try await write([bytes]) }
    private func write(_ buffers: [Data]) async throws {
        let ticket = try writes.admit(buffers.reduce(0) { $0 + $1.count })
        defer { ticket.release() }
        try await write(buffers, ticket: ticket)
    }
    private func write(_ buffers: [Data], ticket: PeerWriteQueue.Ticket) async throws {
        try await withTaskCancellationHandler {
            do {
                try await ticket.begin().wait()
                try Task.checkCancellation()
                let (id, cancel, stream) = try lock.withLock { () throws -> (UUID, CancellationHandle, SendStream) in
                    guard !closed, let sendStream else { throw TransportError.closed }
                    let id = UUID(), token = CancellationHandle(); tokens[id] = token
                    return (id, token, sendStream)
                }
                defer { _ = lock.withLock { tokens.removeValue(forKey: id) } }
                for bytes in buffers {
                    var offset = 0
                    while offset < bytes.count {
                        let end = min(offset + 65536, bytes.count)
                        let sendPermit = try sendChunkBudget.reserve(end - offset, bulk: false)
                        defer { withExtendedLifetime(sendPermit) {} }
                        try await stream.writeAllCancellable(buf: bytes.subdata(in: offset..<end), cancel: cancel)
                        offset = end
                    }
                }
            } catch { close(); if Task.isCancelled { throw CancellationError() }; throw error }
        } onCancel: { self.close() }
    }
    func deadline<T: Sendable>(_ duration: Duration?, operation: @escaping @Sendable () async throws -> T) async throws -> T {
        guard let duration else { return try await operation() }
        return try await withThrowingTaskGroup(of: T.self) { group in
            group.addTask { try await operation() }
            group.addTask { try await Task.sleep(for: duration); self.close(); throw TransportError.timedOut }
            defer { group.cancelAll() }
            guard let result = try await group.next() else { throw TransportError.closed }
            return result
        }
    }
    public func close() {
        let resources = lock.withLock { () -> (Connection?, Endpoint?, WatchHandle?, SendStream?, RecvStream?, [CancellationHandle], PeerEndpointPool.Lease?) in
            if closed { return (nil, nil, nil, nil, nil, [], nil) }
            closed = true
            ready = false
            let resources = (connection, endpoint, watch, sendStream, receiveStream, Array(tokens.values), endpointLease)
            path = .unknown
            connection = nil; endpoint = nil; endpointLease = nil; watch = nil; sendStream = nil; receiveStream = nil; tokens.removeAll()
            return resources
        }
        for token in resources.5 { token.cancel() }
        if resources.0 != nil { pathCallbacks.withLock { onPath(.unknown) } }
        try? resources.0?.close(errorCode: 0, reason: Data("control closed".utf8))
        reads.close(); writes.close()
        // Revoke this connection's claim even if an establishing task still
        // retains the lease. WatchHandle deinit aborts its Rust watch task.
        resources.6?.release()
        withExtendedLifetime(resources) {}
    }
    fileprivate func updatePaths(_ paths: [PathSnapshot]) {
        let selected = paths.first { $0.isSelected }
        let value: PeerPath = selected.map { $0.isRelay ? .relay($0.remoteAddr) : ($0.isIp ? .direct($0.remoteAddr) : .unknown) } ?? .unknown
        // Serialize callback publication with close: an already selected path
        // can never be published after the terminal Unknown notification.
        pathCallbacks.withLock {
            let notify = lock.withLock { () -> Bool in
                guard !closed else { return false }; path = value; return true
            }
            if notify { onPath(value) }
        }
    }
}

// The weak reference is initialized once; Swift weak-reference runtime owns teardown.
private final class PeerPathCallback: PathChangeCallback, @unchecked Sendable {
    weak var owner: PeerTransport?
    init(owner: PeerTransport) { self.owner = owner }
    func onChange(paths: [PathSnapshot]) async throws { owner?.updatePaths(paths) }
}
enum PeerRouteFailure: Error { case unreachable }

/// Owns a dial until it wins candidate selection and transfers to authentication.
final class PeerDialedRoute: @unchecked Sendable {
    let endpoint: Endpoint
    let lease: PeerEndpointPool.Lease?
    private let lock = NSLock()
    private var connection: Connection?

    init(endpoint: Endpoint, connection: Connection, lease: PeerEndpointPool.Lease?) {
        self.endpoint = endpoint; self.connection = connection; self.lease = lease
    }

    deinit { try? connection?.close(errorCode: 0, reason: Data()) }

    func takeConnection() throws -> Connection {
        try lock.withLock {
            guard let connection else { throw TransportError.closed }
            self.connection = nil
            return connection
        }
    }
}

private final class PeerPendingConnection: @unchecked Sendable {
    private let lock = NSLock()
    private var connection: Connection?
    private var closed = false
    func set(_ value: Connection) {
        lock.withLock {
            if closed { try? value.close(errorCode: 0, reason: Data()) }
            else { connection = value }
        }
    }
    func close() {
        let value = lock.withLock { closed = true; defer { connection = nil }; return connection }
        try? value?.close(errorCode: 0, reason: Data())
    }
}
