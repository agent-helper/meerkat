import Foundation
import MeerkatIroh
import Testing
@testable import MeerkatKit

struct PeerDNSResolverTests {
    @Test func preservesNumericAndRelayCandidatesWhenNamesFailAndKeepsExplicit443() async throws {
        let resolver = PeerDNSResolver(lookup: { _, _ in [] })
        let input = [HostAddress(host: "192.0.2.1", port: 443), HostAddress(host: "2001:db8::1", port: 443), HostAddress(host: "failed.example", port: 42)]
        #expect(try await resolver.resolve(input, hasRelay: false, deadline: .now.advanced(by: .seconds(20))) == ["192.0.2.1:443", "[2001:db8::1]:443"])
        #expect(try await resolver.resolve([input[2]], hasRelay: true, deadline: .now.advanced(by: .seconds(20))) == [])
        await #expect(throws: PeerResolutionError.resolving) { try await resolver.resolve([input[2]], hasRelay: false, deadline: .now.advanced(by: .seconds(20))) }
        await #expect(throws: PeerResolutionError.noRoute) { try await resolver.resolve([], hasRelay: false, deadline: .now.advanced(by: .seconds(20))) }
    }
    actor Probe {
        var calls = 0
        var deadlines: [ContinuousClock.Instant] = []
        func lookup(_ address: HostAddress, deadline: ContinuousClock.Instant) -> [String] {
            calls += 1; deadlines.append(deadline)
            return (1...40).map { "192.0.2.\($0):\(address.port)" }
        }
    }
    @Test func freshResolutionSharesDeadlineAndBoundsTotalIPs() async throws {
        let probe = Probe(), deadline = ContinuousClock.now.advanced(by: .seconds(20))
        let resolver = PeerDNSResolver(lookup: { await probe.lookup($0, deadline: $1) })
        for _ in 0..<2 {
            let result = try await resolver.resolve([HostAddress(host: "changing.example", port: 443), HostAddress(host: "other.example", port: 443)], hasRelay: false, deadline: deadline)
            #expect(result.count == 32); #expect(result.allSatisfy { $0.hasSuffix(":443") })
        }
        #expect(await probe.calls == 4)
        let observed = await probe.deadlines
        #expect(observed.count == 4)
        #expect(observed[0] == observed[1]); #expect(observed[2] == observed[3])
        #expect(observed.allSatisfy { $0 <= deadline })
    }
    @Test func actualSystemDNSCancellationDeallocatesLookupPromptly() async throws {
        let resolver = PeerDNSResolver()
        let task = Task { try await resolver.resolve([HostAddress(host: "meerkat-no-such-name.invalid", port: 443)], hasRelay: true, deadline: .now.advanced(by: .seconds(20))) }
        task.cancel()
        await #expect(throws: CancellationError.self) { try await task.value }
    }
    @Test func actualSystemDNSReturnsLocalhostWithinSharedStageBudget() async throws {
        let result = try await PeerDNSResolver().resolve([HostAddress(host: "localhost", port: 443)], hasRelay: false, deadline: .now.advanced(by: .milliseconds(300)))
        #expect(result.contains("127.0.0.1:443") || result.contains("[::1]:443"))
        #expect(result.count <= 32)
    }
}

extension PeerDNSResolverTests {
    actor WaitingResolver: PeerAddressResolving {
        var cancelled = false
        func resolve(_ addresses: [HostAddress], hasRelay: Bool, deadline: ContinuousClock.Instant) async throws -> [String] {
            do { try await Task.sleep(for: .seconds(3600)); return [] }
            catch { cancelled = true; throw error }
        }
    }
    @Test func overallConnectDeadlineOwnsAndCancelsDNSInsteadOfRestartingAfterResolution() async throws {
        let record = try FixturePairingLink.fromJSON(Data(PeerPairingLinkTests().fixtures().cases[0].json.utf8)).publicRecord
        let pool = PeerEndpointPool(bind: { _ in Endpoint(noHandle: .init()) }, insert: { _, _ in })
        let resolver = WaitingResolver()
        let connector = PeerConnector(pool: pool, resolver: resolver, timeout: .milliseconds(30))
        let request = PeerSessionRequest(target: .reconnect(record, deviceID: "device"), networkSecret: Data(repeating: 5, count: 32), signer: SoftwareDeviceSigner(), device: DeviceInfo(name: "Phone", model: "test"))
        await #expect(throws: TransportError.timedOut) { try await connector.establish(request, onPath: { _ in }) }
        #expect(await resolver.cancelled)
    }
}

extension PeerDNSResolverTests {
    final class CallbackProbe: @unchecked Sendable {
        let lock = NSLock()
        var started: [String] = []
        var active = 0
        var maximum = 0
        var stops = 0
        let partial: Bool
        let errorAfterPartial: Bool
        init(partial: Bool = false, errorAfterPartial: Bool = false) { self.partial = partial; self.errorAfterPartial = errorAfterPartial }
        func start(_ name: String, _ queue: DispatchQueue, _ reply: @escaping @Sendable (PeerDNSReply) -> Void) -> @Sendable () -> Void {
            lock.withLock { started.append(name); active += 1; maximum = max(maximum, active) }
            queue.async {
                if self.partial {
                    reply(PeerDNSReply(flags: 3, error: 0, address: "192.0.2.77"))
                    if self.errorAfterPartial { reply(PeerDNSReply(flags: 0, error: -65554, address: nil)) }
                }
                else if name == "host4.example" { reply(PeerDNSReply(flags: 2, error: 0, address: "192.0.2.5")) }
                else { reply(PeerDNSReply(flags: 0, error: -65554, address: nil)) }
            }
            return { self.lock.withLock { self.active -= 1; self.stops += 1 } }
        }
        var snapshot: ([String], Int, Int, Int) { lock.withLock { (started, active, maximum, stops) } }
    }
    @Test func productionDNSStateMachineReleasesFailedLanesAndQueriesFifthName() async throws {
        let probe = CallbackProbe()
        let resolver = PeerDNSResolver(startDNS: { probe.start($0, $1, $2) })
        let inputs = (0..<5).map { HostAddress(host: "host\($0).example", port: 443) }
        let result = try await resolver.resolve(inputs, hasRelay: false, deadline: .now.advanced(by: .seconds(20)))
        #expect(result == ["192.0.2.5:443"])
        let state = probe.snapshot
        #expect(state.0.contains("host4.example")); #expect(state.1 == 0); #expect(state.2 <= 4); #expect(state.3 == 5)
    }
    @Test func productionDNSStateMachineRetainsPartialFamilyAndStopsOnDeadlineAndCancellation() async throws {
        let probe = CallbackProbe(partial: true)
        let resolver = PeerDNSResolver(startDNS: { probe.start($0, $1, $2) })
        let input = [HostAddress(host: "partial.example", port: 443)]
        let result = try await resolver.resolve(input, hasRelay: false, deadline: .now.advanced(by: .seconds(20)))
        #expect(result == ["192.0.2.77:443"]); #expect(probe.snapshot.1 == 0)
        let cancelled = Task { try await resolver.resolve(input, hasRelay: true, deadline: .now.advanced(by: .seconds(2))) }
        while probe.snapshot.0.count < 2 { await Task.yield() }
        cancelled.cancel()
        await #expect(throws: CancellationError.self) { try await cancelled.value }
        #expect(probe.snapshot.1 == 0); #expect(probe.snapshot.3 == 2)
        let errorProbe = CallbackProbe(partial: true, errorAfterPartial: true)
        let errorResolver = PeerDNSResolver(startDNS: { errorProbe.start($0, $1, $2) })
        let retained = try await errorResolver.resolve(input, hasRelay: false, deadline: .now.advanced(by: .seconds(2)))
        #expect(retained == ["192.0.2.77:443"]); #expect(errorProbe.snapshot.1 == 0); #expect(errorProbe.snapshot.3 == 1)
    }
}
