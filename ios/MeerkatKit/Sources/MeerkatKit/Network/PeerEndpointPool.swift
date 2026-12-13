import Foundation
import MeerkatIroh

/// One live socket/runtime owner for an app network identity, shared by all
/// controller generations. Closing one connection only releases its own lease.
public final class PeerEndpointPool: @unchecked Sendable {
    public static let shared = PeerEndpointPool()
    final class Lease: @unchecked Sendable {
        let endpoint: Endpoint
        private let pool: PeerEndpointPool
        private let key: Key
        private let owner: UUID
        private let relays: [String: String]

        init(endpoint: Endpoint, pool: PeerEndpointPool, key: Key, owner: UUID, relays: [String: String]) {
            self.endpoint = endpoint; self.pool = pool; self.key = key; self.owner = owner; self.relays = relays
        }
        deinit { release() }

        @discardableResult
        func setQadPorts(_ ports: [String: UInt16]) -> [Task<Void, Never>] {
            var known: [String: UInt16] = [:]
            for (url, port) in ports where port != 0 {
                if let relay = relays[url] { known[relay] = port }
            }
            return pool.setQadPorts(key, owner, ports: known)
        }

        @discardableResult
        func release() -> [Task<Void, Never>] { pool.release(key, owner) }
    }
    private final class Entry {
        let id = UUID()
        var task: Task<Void, Never>?
        var result: Result<Endpoint, any Error>?
        var owners: Set<UUID> = []
        var leased: Set<UUID> = []
        var waiters: [UUID: CheckedContinuation<Endpoint, any Error>] = [:]
        var relays: Set<String> = []
        var fixedRelays: Set<String> = []
        var relayClaims: [UUID: Set<String>] = [:]
        var removals: [String: Task<Void, Never>] = [:]
        var registered: Set<String> = []
        var registering: [String: [UUID: CheckedContinuation<Void, any Error>]] = [:]
        var qadClaims: [UUID: [String: UInt16]] = [:]
        var qadUpdates: [String: (id: UUID, task: Task<Void, Never>)] = [:]

        func qadPort(for relay: String) -> UInt16? {
            let ports = Set(qadClaims.values.compactMap { $0[relay] })
            return ports.count == 1 ? ports.first : nil
        }
    }
    private let lock = NSLock()
    struct Key: Hashable {
        let networkSecret: Data
        let roots: [String: Data]
    }
    private var entries: [Key: Entry] = [:]
    private let trustStore: RelayTrustStore
    private let bind: @Sendable (PeerEndpointConfiguration) async throws -> Endpoint
    private let onReserve: @Sendable () -> Void
    private let insert: @Sendable (Endpoint, RelayConfig) async throws -> Void
    private let remove: @Sendable (Endpoint, String) async throws -> Void
    public init() {
        trustStore = .shared
        onReserve = {}
        bind = { try await $0.bind() }
        insert = { try await $0.insertRelay(config: $1) }
        remove = { _ = try await $0.removeRelay(url: $1) }
    }
    init(bind: @escaping @Sendable (PeerEndpointConfiguration) async throws -> Endpoint,
         insert: @escaping @Sendable (Endpoint, RelayConfig) async throws -> Void,
         remove: @escaping @Sendable (Endpoint, String) async throws -> Void = { _, _ in },
         trustStore: RelayTrustStore = .shared,
         onReserve: @escaping @Sendable () -> Void = {}) {
        self.trustStore = trustStore
        self.bind = bind; self.insert = insert; self.remove = remove; self.onReserve = onReserve
    }

    func acquire(secret: Data, relays: [String], dynamic: Bool = false) async throws -> Lease {
        guard secret.count == 32, relays.count <= 4 else { throw CredentialError.corruptNetworkKey }
        let normalized = try relays.map(normalizeRelay)
        guard Set(normalized).count == normalized.count else { throw PairingLinkError.malformed }
        let roots = try trustStore.roots(for: normalized)
        let key = Key(networkSecret: secret, roots: roots)
        var configuration = try PeerEndpointConfiguration(networkSecret: secret)
        configuration.trustedRelayRoots = roots
        let bindConfiguration = configuration
        let owner = UUID()
        // Validate and reserve the whole union before any cancellable insertion.
        try lock.withLock {
            let entry: Entry
            if let existing = entries[key] { entry = existing }
            else {
                entry = Entry(); entries[key] = entry
                let entryID = entry.id
                entry.task = Task { [self, bind] in
                    let result: Result<Endpoint, any Error>
                    do { result = .success(try await bind(bindConfiguration)) } catch { result = .failure(error) }
                    completed(key, entryID: entryID, result: result)
                }
            }
            let union = entry.relays.union(normalized)
            guard union.count <= 32 else { throw TransportError.failed("explicit relay union limit reached") }
            entry.relays = union; entry.owners.insert(owner)
            entry.relayClaims[owner] = Set(normalized)
            if !dynamic { entry.fixedRelays.formUnion(normalized) }
            _ = removeUnusedRelays(entry, key: key)
        }
        onReserve()
        return try await withTaskCancellationHandler { () async throws -> Lease in
            do {
                let endpoint: Endpoint = try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Endpoint, any Error>) in
                    lock.withLock {
                        guard let entry = entries[key], entry.owners.contains(owner) else {
                            continuation.resume(throwing: CancellationError()); return
                        }
                        if let result = entry.result { continuation.resume(with: result) }
                        else { entry.waiters[owner] = continuation }
                    }
                }
                try Task.checkCancellation()
                // A successful WSS registration belongs to the endpoint. New
                // owners must leave any active authenticated QAD claims intact.
                for relay in normalized {
                    try Task.checkCancellation()
                    try await register(relay, key: key, endpoint: endpoint, owner: owner)
                }
                try Task.checkCancellation()
                try lock.withLock {
                    guard let entry = entries[key], entry.owners.contains(owner) else { throw CancellationError() }
                    entry.leased.insert(owner)
                }
                return Lease(endpoint: endpoint, pool: self, key: key, owner: owner,
                    relays: Dictionary(uniqueKeysWithValues: zip(relays, normalized)))
            } catch { release(key, owner); throw error }
        } onCancel: { self.release(key, owner, onlyWaiting: true) }
    }

    private func register(_ relay: String, key: Key, endpoint: Endpoint, owner: UUID) async throws {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            lock.withLock {
                guard let entry = entries[key], entry.owners.contains(owner) else {
                    continuation.resume(throwing: CancellationError())
                    return
                }
                let removal = entry.removals[relay]
                if removal == nil, entry.registered.contains(relay) {
                    continuation.resume()
                    return
                }
                let pending = entry.registering[relay] != nil
                entry.registering[relay, default: [:]][owner] = continuation
                guard !pending else { return }
                let entryID = entry.id
                Task { [self, insert] in
                    await removal?.value
                    let result: Result<Void, any Error>
                    do { try await insert(endpoint, RelayConfig(url: relay)); result = .success(()) }
                    catch { result = .failure(error) }
                    let waiters = lock.withLock { () -> [CheckedContinuation<Void, any Error>] in
                        guard let entry = entries[key], entry.id == entryID,
                              let waiters = entry.registering.removeValue(forKey: relay) else { return [] }
                        if case .success = result { entry.registered.insert(relay) }
                        _ = removeUnusedRelays(entry, key: key)
                        retireIfIdle(entry, key: key)
                        return Array(waiters.values)
                    }
                    for waiter in waiters { waiter.resume(with: result) }
                }
            }
        }
    }

    private func setQadPorts(_ key: Key, _ owner: UUID, ports: [String: UInt16]) -> [Task<Void, Never>] {
        lock.withLock {
            guard let entry = entries[key], entry.leased.contains(owner) else { return [] }
            return reconcileQad(entry, key: key, owner: owner, ports: ports)
        }
    }

    // Called with lock held. Serialize updates to each URL across the FFI
    // suspension so a late write can never win over a newer configuration.
    private func reconcileQad(_ entry: Entry, key: Key, owner: UUID, ports: [String: UInt16]) -> [Task<Void, Never>] {
        guard case let .success(endpoint)? = entry.result else { return [] }
        let affected = Set(entry.qadClaims[owner, default: [:]].keys).union(ports.keys)
        let before = affected.map { ($0, entry.qadPort(for: $0)) }
        entry.qadClaims[owner] = ports.isEmpty ? nil : ports
        let entryID = entry.id
        return before.compactMap { relay, oldPort in
            let port = entry.qadPort(for: relay)
            guard oldPort != port else { return nil }
            let previous = entry.qadUpdates[relay]?.task
            let id = UUID()
            let task = Task { [self, insert] in
                await previous?.value
                let current = lock.withLock {
                    entries[key]?.id == entryID && entries[key]?.qadUpdates[relay]?.id == id
                }
                guard current else { return }
                do { try await insert(endpoint, RelayConfig(url: relay, quicPort: port)) }
                catch { Log.connection.error("Couldn't update relay QAD configuration") }
                lock.withLock {
                    if let entry = entries[key], entry.id == entryID, entry.qadUpdates[relay]?.id == id {
                        entry.qadUpdates[relay] = nil
                        _ = removeUnusedRelays(entry, key: key)
                        retireIfIdle(entry, key: key)
                    }
                }
            }
            entry.qadUpdates[relay] = (id, task)
            return task
        }
    }
    private func completed(_ key: Key, entryID: UUID, result: Result<Endpoint, any Error>) {
        let waiters = lock.withLock { () -> [CheckedContinuation<Endpoint, any Error>] in
            guard let entry = entries[key], entry.id == entryID else { return [] }
            entry.result = result; entry.task = nil
            let waiters = Array(entry.waiters.values)
            entry.waiters.removeAll()
            retireIfIdle(entry, key: key)
            return waiters
        }
        for waiter in waiters { waiter.resume(with: result) }
    }
    @discardableResult
    private func release(_ key: Key, _ owner: UUID, onlyWaiting: Bool = false) -> [Task<Void, Never>] {
        lock.withLock {
            guard let entry = entries[key], !onlyWaiting || !entry.leased.contains(owner),
                  entry.owners.remove(owner) != nil else { return [] }
            entry.leased.remove(owner)
            entry.relayClaims.removeValue(forKey: owner)
            entry.waiters.removeValue(forKey: owner)?.resume(throwing: CancellationError())
            if let relay = entry.registering.first(where: { $0.value[owner] != nil })?.key {
                entry.registering[relay]?.removeValue(forKey: owner)?.resume(throwing: CancellationError())
            }
            let updates = reconcileQad(entry, key: key, owner: owner, ports: [:])
                + removeUnusedRelays(entry, key: key)
            retireIfIdle(entry, key: key)
            return updates
        }
    }

    // Dynamic relays are removed only after the final claim and QAD write.
    // Registration of the same URL waits for any in-flight removal.
    private func removeUnusedRelays(_ entry: Entry, key: Key) -> [Task<Void, Never>] {
        guard !entry.owners.isEmpty, case let .success(endpoint)? = entry.result else { return [] }
        let claimed = entry.relayClaims.values.reduce(into: entry.fixedRelays) { $0.formUnion($1) }
        let unused = entry.relays.subtracting(claimed)
        return unused.compactMap { relay in
            guard entry.registering[relay] == nil, entry.qadUpdates[relay] == nil, entry.removals[relay] == nil else { return nil }
            guard entry.registered.contains(relay) else {
                entry.relays.remove(relay)
                return nil
            }
            let entryID = entry.id
            let task = Task { [self, remove] in
                let removed: Bool
                do { try await remove(endpoint, relay); removed = true }
                catch { removed = false; Log.connection.error("Couldn't remove inactive managed relay") }
                lock.withLock {
                    guard let entry = entries[key], entry.id == entryID else { return }
                    entry.removals[relay] = nil
                    if removed {
                        entry.registered.remove(relay)
                        if !entry.fixedRelays.contains(relay) && !entry.relayClaims.values.contains(where: { $0.contains(relay) }) {
                            entry.relays.remove(relay)
                        }
                    }
                    retireIfIdle(entry, key: key)
                }
            }
            entry.removals[relay] = task
            return task
        }
    }

    // Called with lock held. A new generation joins this endpoint until all
    // in-flight FFI operations, including the last owner's cleanup, finish.
    private func retireIfIdle(_ entry: Entry, key: Key) {
        if entry.owners.isEmpty && entry.result != nil && entry.registering.isEmpty && entry.qadUpdates.isEmpty && entry.removals.isEmpty {
            entries.removeValue(forKey: key)
        }
    }
}
