import Foundation
import MeerkatIroh
import Testing
@testable import MeerkatKit

struct PeerEndpointPoolTests {
    final class Probe: @unchecked Sendable {
        let lock = NSLock()
        var binds = 0
        var reservations = 0
        func reserve() { lock.withLock { reservations += 1 } }
        var reserved: Int { lock.withLock { reservations } }
        private var configs: [RelayConfig] = []
        private var removedURLs: [String] = []
        func remove(_ relay: String) { lock.withLock { removedURLs.append(relay) } }
        var removed: [String] { lock.withLock { removedURLs } }
        var inserted: [String] { lock.withLock { configs.map(\.url) } }
        var ports: [UInt16?] { lock.withLock { configs.map(\.quicPort) } }
        var refuse = false
        func bind(_ configuration: PeerEndpointConfiguration) -> Endpoint {
            lock.withLock { binds += 1 }
            #expect(configuration.relayURLs.isEmpty)
            return Endpoint(noHandle: .init())
        }
        func insert(_ relay: RelayConfig) throws {
            try lock.withLock { configs.append(relay); if refuse { throw CancellationError() } }
        }
    }
    @Test func rotatesManagedRelaysWhileOtherHostsKeepEndpointAlive() async throws {
        let probe = Probe(), secret = Data(repeating: 15, count: 32)
        let pool = PeerEndpointPool(bind: { probe.bind($0) }, insert: { _, relay in try probe.insert(relay) },
                                    remove: { _, relay in probe.remove(relay) })
        let live = try await pool.acquire(secret: secret, relays: [])
        for index in 0..<40 {
            let relay = "https://managed\(index).example/"
            let rotating = try await pool.acquire(secret: secret, relays: [relay], dynamic: true)
            #expect(rotating.endpoint === live.endpoint)
            for removal in rotating.release() { await removal.value }
        }
        #expect(probe.removed == probe.inserted)
        withExtendedLifetime(live) {}
    }
    @Test func sharesIdentityAcrossHostsAndBoundsUnionBeforeMutation() async throws {
        let probe = Probe(), key = Data(repeating: 1, count: 32)
        let pool = PeerEndpointPool(bind: { probe.bind($0) }, insert: { _, relay in try probe.insert(relay) })
        let first = try await pool.acquire(secret: key, relays: [])
        let second = try await pool.acquire(secret: key, relays: ["https://relay.example/"])
        #expect(first.endpoint === second.endpoint)
        #expect(probe.binds == 1)
        for n in 1...31 { _ = try await pool.acquire(secret: key, relays: ["https://r\(n).example/"]) }
        let before = probe.inserted.count
        await #expect(throws: (any Error).self) { try await pool.acquire(secret: key, relays: ["https://overflow.example/"]) }
        #expect(probe.inserted.count == before)
        await #expect(throws: (any Error).self) { try await pool.acquire(secret: key, relays: ["https://r1.example/", "http://bad.example/"]) }
        #expect(probe.inserted.count == before)
        withExtendedLifetime((first, second)) {}
    }
    @Test func retryCompletesCancelledReservedEntriesAndLastLeaseDropsEndpoint() async throws {
        let probe = Probe(), key = Data(repeating: 1, count: 32)
        let pool = PeerEndpointPool(bind: { probe.bind($0) }, insert: { _, relay in try probe.insert(relay) })
        var live: PeerEndpointPool.Lease? = try await pool.acquire(secret: key, relays: [])
        probe.refuse = true
        await #expect(throws: CancellationError.self) { try await pool.acquire(secret: key, relays: ["https://r1.example/", "https://r2.example/"]) }
        probe.refuse = false
        var retry: PeerEndpointPool.Lease? = try await pool.acquire(secret: key, relays: ["https://r1.example/", "https://r2.example/"])
        #expect(probe.binds == 1)
        #expect(probe.inserted == ["https://r1.example/", "https://r1.example/", "https://r2.example/"])
        #expect(live?.endpoint === retry?.endpoint)
        live = nil; retry = nil
        let next = try await pool.acquire(secret: key, relays: [])
        #expect(probe.binds == 2)
        withExtendedLifetime(next) {}
    }
    @Test func sharedClaimsPreserveWSSWhenPortsConflictAndRestoreRemainingClaim() async throws {
        let probe = Probe(), key = Data(repeating: 33, count: 32)
        let relay = "https://relay.example:8443/"
        let pool = PeerEndpointPool(bind: { probe.bind($0) }, insert: { _, config in try probe.insert(config) })
        let first = try await pool.acquire(secret: key, relays: [relay])
        #expect(probe.ports == [nil])
        for update in first.setQadPorts([relay: 12345]) { await update.value }

        let second = try await pool.acquire(secret: key, relays: [relay])
        #expect(probe.ports == [nil, 12345])
        for update in second.setQadPorts([relay: 12345]) { await update.value }
        #expect(probe.ports == [nil, 12345])
        for update in second.setQadPorts([relay: 23456]) { await update.value }
        #expect(probe.ports == [nil, 12345, nil])

        for update in first.release() { await update.value }
        #expect(probe.ports == [nil, 12345, nil, 23456])
        #expect(first.setQadPorts([relay: 34567]).isEmpty)
        let wss = try await pool.acquire(secret: key, relays: [relay])
        for update in second.release() { await update.value }
        #expect(probe.ports == [nil, 12345, nil, 23456, nil])
        withExtendedLifetime(wss) {}
    }
    @Test func configurationWithEmptyRelayMapCanInsertWithoutRebindThroughActualFFI() async throws {
        let pool = PeerEndpointPool()
        let secret = Data(repeating: 117, count: 32)
        let first = try await pool.acquire(secret: secret, relays: [])
        let id = first.endpoint.id().toBytes()
        let second = try await pool.acquire(secret: secret, relays: ["https://127.0.0.1:9/"])
        #expect(first.endpoint === second.endpoint)
        #expect(second.endpoint.id().toBytes() == id)
        #expect(try PeerConnector.endpointID(secret: secret) == first.endpoint.id().description)
    }
}

extension PeerEndpointPoolTests {
    actor BindGate {
        var started = 0
        var continuation: CheckedContinuation<Endpoint, Never>?
        func bind() async -> Endpoint {
            started += 1
            return await withCheckedContinuation { continuation = $0 }
        }
        func release() { continuation?.resume(returning: Endpoint(noHandle: .init())); continuation = nil }
    }
    @Test func cancelledBindWaiterReturnsWhileNextGenerationJoinsTheSamePendingBind() async throws {
        let gate = BindGate(), probe = Probe(), secret = Data(repeating: 4, count: 32)
        let pool = PeerEndpointPool(bind: { _ in await gate.bind() }, insert: { _, _ in }, onReserve: { probe.reserve() })
        let cancelled = Task { try await pool.acquire(secret: secret, relays: []) }
        while await gate.started == 0 { await Task.yield() }
        cancelled.cancel()
        // The result must be cancellable independently from the shared bind.
        await withTaskGroup(of: Bool.self) { group in
            group.addTask { do { _ = try await cancelled.value; return false } catch { return true } }
            group.addTask { try? await Task.sleep(for: .seconds(1)); return false }
            let prompt = await group.next()
            #expect(prompt == true)
            // A subsequent owner joins the reserved in-progress endpoint.
            let next = Task { try await pool.acquire(secret: secret, relays: []) }
            while probe.reserved < 2 { await Task.yield() }
            await gate.release()
            do { let lease = try await next.value; withExtendedLifetime(lease) {} } catch { Issue.record("next owner failed") }
            #expect(await gate.started == 1)
            group.cancelAll()
        }
    }
}

extension PeerEndpointPoolTests {
    actor InsertGate {
        var continuation: CheckedContinuation<Void, Never>?
        var entered = false
        var endpoint: Endpoint?
        func hold(_ endpoint: Endpoint) async { self.endpoint = endpoint; await withCheckedContinuation { continuation = $0; entered = true } }
        func release() { continuation?.resume(); continuation = nil }
    }
    @Test func cancelledInsertionOwnsEndpointUntilInsertionActuallyExits() async throws {
        let probe = Probe(), gate = InsertGate(), secret = Data(repeating: 8, count: 32)
        let pool = PeerEndpointPool(bind: { probe.bind($0) }, insert: { endpoint, _ in await gate.hold(endpoint) })
        let cancelled = Task { try await pool.acquire(secret: secret, relays: ["https://r.example/"]) }
        while !(await gate.entered) { await Task.yield() }
        cancelled.cancel()
        try await withThrowingTaskGroup(of: Bool.self) { group in
            group.addTask {
                do { _ = try await cancelled.value; return false }
                catch is CancellationError { return true }
            }
            group.addTask { try await Task.sleep(for: .seconds(1)); return false }
            let prompt = try await group.next()
            #expect(prompt == true)
            let next = try await pool.acquire(secret: secret, relays: [])
            #expect(probe.binds == 1)
            #expect(await gate.endpoint === next.endpoint)
            await gate.release()
            group.cancelAll()
            withExtendedLifetime(next) {}
        }
    }

    @Test func newLeaseJoinsEndpointWhileLastOwnerQadCleanupWaitsForInFlightUpdate() async throws {
        let probe = Probe(), gate = InsertGate(), secret = Data(repeating: 9, count: 32)
        let relay = "https://r.example/"
        let pool = PeerEndpointPool(bind: { probe.bind($0) }, insert: { endpoint, config in
            if config.quicPort == 12345 { await gate.hold(endpoint) }
            try probe.insert(config)
        })
        let first = try await pool.acquire(secret: secret, relays: [relay])
        let updates = first.setQadPorts([relay: 12345])
        while !(await gate.entered) { await Task.yield() }
        let cleanup = first.release()
        let next = try await pool.acquire(secret: secret, relays: [relay])
        #expect(next.endpoint === first.endpoint)
        await gate.release()
        for update in updates + cleanup { await update.value }
        #expect(probe.ports == [nil, 12345, nil])
        withExtendedLifetime(next) {}
    }
}
