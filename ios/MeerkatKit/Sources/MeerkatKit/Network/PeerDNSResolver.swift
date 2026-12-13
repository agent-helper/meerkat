import Darwin
import dnssd
import Foundation

public enum PeerResolutionError: Error, Equatable { case resolving, noRoute }
public protocol PeerAddressResolving: Sendable {
    func resolve(_ addresses: [HostAddress], hasRelay: Bool, deadline: ContinuousClock.Instant) async throws -> [String]
}

/// Each generation owns/deallocates its DNSServiceGetAddrInfo operations. No
/// fallback resolver and no detached getaddrinfo worker can outlive cancellation.
public struct PeerDNSResolver: PeerAddressResolving {
    private let lookup: @Sendable (HostAddress, ContinuousClock.Instant) async -> [String]
    public init() { lookup = { await SystemDNSLookup(address: $0).run(until: $1) } }
    init(startDNS: @escaping PeerDNSStart) { lookup = { await SystemDNSLookup(address: $0, start: startDNS).run(until: $1) } }
    init(lookup: @escaping @Sendable (HostAddress, ContinuousClock.Instant) async -> [String]) { self.lookup = lookup }
    public func resolve(_ addresses: [HostAddress], hasRelay: Bool, deadline: ContinuousClock.Instant) async throws -> [String] {
        try Task.checkCancellation()
        let stage = min(deadline, ContinuousClock.now.advanced(by: .seconds(2)))
        var result: [String] = [], names: [HostAddress] = []
        for address in addresses {
            if let numeric = Self.numeric(address.host, port: address.port) { result.append(numeric) }
            else { names.append(address) }
        }
        let inputs = names
        let resolved = await withTaskGroup(of: [String].self, returning: [String].self) { group in
            for lane in 0..<min(4, inputs.count) {
                group.addTask {
                    var output: [String] = []
                    for index in stride(from: lane, to: inputs.count, by: 4) {
                        if Task.isCancelled || ContinuousClock.now >= stage { break }
                        output += await lookup(inputs[index], stage)
                    }
                    return output
                }
            }
            var output: [String] = []
            for await values in group { output += values }
            return output
        }
        try Task.checkCancellation()
        var seen = Set(result)
        for address in resolved where result.count < 32 && seen.insert(address).inserted { result.append(address) }
        result = Array(result.prefix(32))
        if result.isEmpty && !hasRelay { throw addresses.isEmpty ? PeerResolutionError.noRoute : PeerResolutionError.resolving }
        return result
    }
    static func numeric(_ host: String, port: UInt16) -> String? {
        var v4 = in_addr(), v6 = in6_addr()
        if inet_pton(AF_INET, host, &v4) == 1 { return "\(host):\(port)" }
        if inet_pton(AF_INET6, host, &v6) == 1 { return "[\(host)]:\(port)" }
        return nil
    }
}

/// Callback values copied while the DNSService sockaddr is valid. On error all
/// callback parameters other than the error are undefined (dns_sd.h).
struct PeerDNSReply: Sendable {
    let flags: UInt32
    let error: Int32
    let address: String?
}
typealias PeerDNSStart = @Sendable (String, DispatchQueue, @escaping @Sendable (PeerDNSReply) -> Void) throws -> @Sendable () -> Void

private final class SystemDNSLookup: @unchecked Sendable {
    let address: HostAddress
    private let queue = DispatchQueue(label: "com.meerkat.peer.system-dns")
    private let start: PeerDNSStart
    // All state/ref teardown stays on this queue. The backend seam drives the
    // same operation state machine as real system DNS, not a replacement resolver.
    private var cancelOperation: (@Sendable () -> Void)?
    private var continuation: CheckedContinuation<[String], Never>?
    private var values: [String] = []
    private var finished = false
    private var timer: Task<Void, Never>?
    init(address: HostAddress, start: @escaping PeerDNSStart = SystemDNSOperation.start) { self.address = address; self.start = start }
    func run(until deadline: ContinuousClock.Instant) async -> [String] {
        await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                queue.async { [self] in
                    guard !finished else { continuation.resume(returning: values); return }
                    self.continuation = continuation
                    do {
                        cancelOperation = try start(address.host, queue) { [weak self] reply in
                            guard let self else { return }
                            self.queue.async { [self] in received(reply) }
                        }
                    } catch { finish(); return }
                    timer = Task { [self] in
                        do { try await Task.sleep(until: deadline, clock: .continuous) } catch { return }
                        queue.async { [self] in finish() }
                    }
                }
            }
        } onCancel: { self.queue.async { [self] in finish() } }
    }
    private func received(_ reply: PeerDNSReply) {
        guard !finished else { return }
        if reply.error != kDNSServiceErr_NoError { finish(); return }
        if reply.flags & UInt32(kDNSServiceFlagsAdd) != 0, values.count < 32,
           let name = reply.address, !name.contains("%"),
           let value = PeerDNSResolver.numeric(name, port: address.port), !values.contains(value) { values.append(value) }
        // Initial results form a callback batch. Once the batch drains, use
        // those viable hints and release this lane; do not wait indefinitely
        // for an additional family or a continuous DNS update. A partial batch
        // (MoreComing) is retained if a family stalls until deadline/cancel.
        if reply.flags & UInt32(kDNSServiceFlagsMoreComing) == 0 { finish() }
    }
    private func finish() {
        guard !finished else { return }; finished = true
        cancelOperation?(); cancelOperation = nil
        timer?.cancel(); timer = nil
        continuation?.resume(returning: values); continuation = nil
    }
}

/// Owns the native operation until deallocation on its serial callback queue.
private final class SystemDNSOperation: @unchecked Sendable {
    private var service: DNSServiceRef?
    private let reply: @Sendable (PeerDNSReply) -> Void
    private init(reply: @escaping @Sendable (PeerDNSReply) -> Void) { self.reply = reply }
    static func start(_ host: String, _ queue: DispatchQueue, _ reply: @escaping @Sendable (PeerDNSReply) -> Void) throws -> @Sendable () -> Void {
        let operation = SystemDNSOperation(reply: reply)
        let error = DNSServiceGetAddrInfo(&operation.service, 0, 0,
            DNSServiceProtocol(kDNSServiceProtocol_IPv4 | kDNSServiceProtocol_IPv6), host,
            { _, flags, _, error, _, address, _, context in
                guard let context else { return }
                let owner = Unmanaged<SystemDNSOperation>.fromOpaque(context).takeUnretainedValue()
                owner.received(flags: flags, error: error, address: address)
            }, Unmanaged.passUnretained(operation).toOpaque())
        guard error == kDNSServiceErr_NoError, let service = operation.service,
              DNSServiceSetDispatchQueue(service, queue) == kDNSServiceErr_NoError else {
            operation.stop(); throw PeerResolutionError.resolving
        }
        return { operation.stop() }
    }
    private func received(flags: DNSServiceFlags, error: DNSServiceErrorType, address pointer: UnsafePointer<sockaddr>?) {
        guard error == kDNSServiceErr_NoError else { reply(PeerDNSReply(flags: 0, error: error, address: nil)); return }
        var name: String?
        if let pointer {
            var host = [CChar](repeating: 0, count: Int(NI_MAXHOST))
            if getnameinfo(pointer, socklen_t(pointer.pointee.sa_len), &host, socklen_t(host.count), nil, 0, NI_NUMERICHOST) == 0 {
                name = String(decoding: host.prefix(while: { $0 != 0 }).map { UInt8(bitPattern: $0) }, as: UTF8.self)
            }
        }
        reply(PeerDNSReply(flags: flags, error: 0, address: name))
    }
    private func stop() { if let service { DNSServiceRefDeallocate(service); self.service = nil } }
}
