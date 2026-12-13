import Foundation
import Darwin

private let cancelALPN = Data("meerkat-cancel/1".utf8)
private func require(_ condition: Bool, _ message: String) throws {
    if !condition { throw NSError(domain: message, code: 1) }
}
private func milliseconds(_ duration: Duration) -> Double {
    let c = duration.components
    return Double(c.seconds) * 1000 + Double(c.attoseconds) / 1e15
}
private func bindUDP(_ address: String) -> Int32 {
    guard let separator = address.lastIndex(of: ":") else { return -1 }
    let host = String(address[..<separator]).trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
    let port = String(address[address.index(after: separator)...])
    var hints = addrinfo(); hints.ai_flags = AI_NUMERICHOST; hints.ai_family = AF_UNSPEC; hints.ai_socktype = SOCK_DGRAM
    var result: UnsafeMutablePointer<addrinfo>?
    guard getaddrinfo(host, port, &hints, &result) == 0, let info = result else { return -1 }
    defer { freeaddrinfo(result) }
    let fd = socket(info.pointee.ai_family, SOCK_DGRAM, 0)
    guard fd >= 0 else { return -1 }
    if Darwin.bind(fd, info.pointee.ai_addr, info.pointee.ai_addrlen) != 0 { Darwin.close(fd); return -1 }
    return fd
}
private func released(_ sockets: [String], since start: ContinuousClock.Instant) async throws -> Double {
    for socket in sockets {
        while true {
            let fd = bindUDP(socket)
            if fd >= 0 { Darwin.close(fd); break }
            try require(milliseconds(start.duration(to: .now)) < 1000, "UDP not released within 1s: \(socket)")
            try await Task.sleep(for: .milliseconds(5))
        }
    }
    let elapsed = milliseconds(start.duration(to: .now))
    try require(elapsed < 1000, "cancellation + UDP release exceeded 1s")
    return elapsed
}
private func isolatedEndpoint() async throws -> Endpoint {
    try await Endpoint.bind(options: EndpointOptions(preset: presetMinimal(), bindAddr: "127.0.0.1:0", disablePortMapping: true, alpns: [cancelALPN]))
}
private actor OperationState {
    var completed = false
    var chunks = 0
    func finish() { completed = true }
    func wrote() { chunks += 1 }
}
private final class ProbeInventory: @unchecked Sendable {
    private let lock = NSLock()
    private var sockets: [String] = []
    private var tasks = 0
    func setSockets(_ value: [String]) { lock.lock(); defer { lock.unlock() }; sockets = value }
    func started() { lock.lock(); defer { lock.unlock() }; tasks += 1 }
    func finished() { lock.lock(); defer { lock.unlock() }; tasks -= 1 }
    func snapshot() -> ([String], Int) { lock.lock(); defer { lock.unlock() }; return (sockets, tasks) }
}
private struct CancelObservation {
    let sockets: [String]
    let start: ContinuousClock.Instant
    let cancelMS: Double
    let kind: String
}

// The scope return is deliberate: it releases Swift objects and completed Task
// captures, rather than beginning a graceful close and interrupting its drain.
private func cancelledDial(hostID: String, injectOracle: Bool = false, inventory: ProbeInventory = ProbeInventory()) async throws -> CancelObservation {
    let sink = bindUDP("127.0.0.1:0")
    try require(sink >= 0, "UDP sink bind")
    defer { Darwin.close(sink) }
    var address = sockaddr_in(); var length = socklen_t(MemoryLayout<sockaddr_in>.size)
    _ = withUnsafeMutablePointer(to: &address) {
        $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { getsockname(sink, $0, &length) }
    }
    let ep = try await isolatedEndpoint()
    let sockets = ep.boundSockets()
    inventory.setSockets(sockets)
    let peer = EndpointAddr(id: try EndpointId.fromString(s: hostID), relayUrl: nil, addresses: ["127.0.0.1:\(UInt16(bigEndian: address.sin_port))"])
    let token = CancellationHandle(), state = OperationState()
    inventory.started()
    let pending = Task { () -> String in
        defer { inventory.finished() }
        let error: String
        do {
            _ = try await withTaskCancellationHandler {
                try await ep.connectCancellable(addr: peer, alpn: cancelALPN, cancel: token)
            } onCancel: { token.cancel() }
            error = "unexpected success"
        } catch let e { error = String(describing: e) }
        await state.finish(); return error
    }
    // Diagnostic fallback makes a broken bridge fail the budget instead of hanging forever.
    inventory.started()
    let rescue = Task { defer { inventory.finished() }; do { try await Task.sleep(for: .seconds(3)); try await ep.close() } catch {} }
    do {
        try await Task.sleep(for: .milliseconds(100))
        try require(!(await state.completed), "dial not pending")
        if injectOracle { throw NSError(domain: "injected oracle failure", code: 1) }
        let start = ContinuousClock.now; pending.cancel()
        let result = await pending.value
        rescue.cancel(); await rescue.value
        let cancelMS = milliseconds(start.duration(to: .now))
        try require(result.contains("operation cancelled") && cancelMS < 1000, "dial cancellation failed: \(result), \(cancelMS)ms")
        return CancelObservation(sockets: sockets, start: start, cancelMS: cancelMS, kind: "dial")
    } catch {
        let original = error
        token.cancel(); pending.cancel()
        _ = await pending.value
        rescue.cancel(); await rescue.value
        throw original
    }
}

private func connectedPair(inventory: ProbeInventory) async throws -> (Endpoint, Endpoint, Connection, Connection) {
    let host = try await isolatedEndpoint(), client = try await isolatedEndpoint()
    inventory.setSockets(host.boundSockets() + client.boundSockets())
    inventory.started()
    let accepting = Task { () throws -> Connection in
        defer { inventory.finished() }
        guard let incoming = await host.acceptNext() else { throw NSError(domain: "accept closed", code: 1) }
        let handshake = try await incoming.accept()
        return try await handshake.connect()
    }
    do {
        let remote = try await client.connect(addr: host.addr(), alpn: cancelALPN)
        let server = try await accepting.value
        return (host, client, server, remote)
    } catch {
        let original = error
        try? await client.close(); try? await host.close()
        accepting.cancel(); _ = try? await accepting.value
        throw original
    }
}

private func cancelledStream(write: Bool, injectOracle: Bool = false, inventory: ProbeInventory = ProbeInventory()) async throws -> CancelObservation {
    let (host, client, server, remote) = try await connectedPair(inventory: inventory)
    let stream = try await remote.openBi()
    try await stream.send().writeAll(buf: Data("open".utf8))
    let peer = try await server.acceptBi()
    try require(try await peer.recv().readExact(size: 4) == Data("open".utf8), "stream header")
    let token = CancellationHandle(), state = OperationState()
    inventory.started()
    let pending = Task { () -> String in
        defer { inventory.finished() }
        let error: String
        do {
            try await withTaskCancellationHandler {
                if write {
                    let block = Data(repeating: 7, count: 65536)
                    for _ in 0..<4096 {
                        try await stream.send().writeAllCancellable(buf: block, cancel: token)
                        await state.wrote()
                    }
                } else { _ = try await stream.recv().readExactCancellable(size: 1, cancel: token) }
            } onCancel: { token.cancel() }
            error = "unexpected success"
        } catch let e { error = String(describing: e) }
        await state.finish(); return error
    }
    inventory.started()
    let rescue = Task { defer { inventory.finished() }; do { try await Task.sleep(for: .seconds(3)); try remote.close(errorCode: 9, reason: Data()) } catch {} }
    do {
        try await Task.sleep(for: .milliseconds(write ? 300 : 100))
        try require(!(await state.completed), "stream operation not pending")
        if injectOracle { throw NSError(domain: "injected oracle failure", code: 1) }
        if write {
            let before = await state.chunks
            try await Task.sleep(for: .milliseconds(100))
            let after = await state.chunks
            try require(before > 0 && before == after, "write was not backpressured")
        }
        let start = ContinuousClock.now; pending.cancel()
        let result = await pending.value
        let cancelMS = milliseconds(start.duration(to: .now))
        try require(result.contains("operation cancelled") && cancelMS < 1000, "stream cancellation failed: \(result)")
        let code = write ? try await peer.recv().receivedReset() : try await peer.send().stopped()
        try require(code == 1, "peer did not observe terminal cancellation")
        try remote.close(errorCode: 0, reason: Data())
        _ = await server.closed()
        rescue.cancel(); await rescue.value
        return CancelObservation(sockets: host.boundSockets() + client.boundSockets(), start: start, cancelMS: cancelMS, kind: write ? "write" : "read")
    } catch {
        let original = error
        token.cancel(); pending.cancel()
        try? remote.close(errorCode: 9, reason: Data())
        _ = await pending.value
        rescue.cancel(); await rescue.value
        throw original
    }
}

func checkExplicitCancellation(hostID: String) async throws -> String {
    var results = [[String: Any]]()
    for repeatIndex in 1...3 {
        for kind in ["dial", "read", "write"] {
            let result = kind == "dial" ? try await cancelledDial(hostID: hostID) : try await cancelledStream(write: kind == "write")
            let releaseMS = try await released(result.sockets, since: result.start)
            results.append(["case": kind, "repeat": repeatIndex, "cancel_ms": result.cancelMS, "released_ms": releaseMS, "socket_count": result.sockets.count])
        }
    }
    return "PASS explicit cancellation " + String(data: try JSONSerialization.data(withJSONObject: results, options: [.sortedKeys]), encoding: .utf8)!
}

private final class CancellationStamp: @unchecked Sendable {
    private let lock = NSLock()
    private var instant: ContinuousClock.Instant?
    func mark() { lock.lock(); defer { lock.unlock() }; instant = .now }
    func read() -> ContinuousClock.Instant? { lock.lock(); defer { lock.unlock() }; return instant }
}

private func backgroundReadScope(forwardCancellation: Bool = true, inventory: ProbeInventory = ProbeInventory(), ready: () async -> Void) async throws -> CancelObservation {
    let (host, client, server, remote) = try await connectedPair(inventory: inventory)
    let stream = try await remote.openBi()
    try await stream.send().writeAll(buf: Data("open".utf8))
    let peer = try await server.acceptBi()
    try require(try await peer.recv().readExact(size: 4) == Data("open".utf8), "foreground handshake/stream failed")
    let token = CancellationHandle(), stamp = CancellationStamp()
    let (cancelEvents, cancelSignal) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
    inventory.started()
    let rescue = Task.detached {
        defer { inventory.finished() }
        for await _ in cancelEvents {
            do { try await Task.sleep(for: .seconds(2)); try remote.close(errorCode: 9, reason: Data()) } catch {}
            break
        }
    }
    do {
        await ready()
        var errorText = "unexpected success"
        do {
            _ = try await withTaskCancellationHandler {
                try await stream.recv().readExactCancellable(size: 1, cancel: token)
            } onCancel: {
                stamp.mark(); cancelSignal.yield(())
                if forwardCancellation { token.cancel() }
            }
        } catch { errorText = String(describing: error) }
        guard let start = stamp.read() else { throw NSError(domain: "read ended without lifecycle cancellation", code: 1) }
        let cancelMS = milliseconds(start.duration(to: .now))
        try require(errorText.contains("operation cancelled") && cancelMS < 1000, "background cancellation failed")
        let stopped = try await peer.send().stopped()
        try require(stopped == 1, "background peer did not observe STOP_SENDING")
        try remote.close(errorCode: 0, reason: Data())
        _ = await server.closed()
        cancelSignal.finish(); rescue.cancel(); await rescue.value
        return CancelObservation(sockets: host.boundSockets() + client.boundSockets(), start: start, cancelMS: cancelMS, kind: "background-read")
    } catch {
        let original = error
        token.cancel(); try? remote.close(errorCode: 9, reason: Data())
        cancelSignal.finish(); rescue.cancel(); await rescue.value
        throw original
    }
}

func checkBackgroundCancellation(ready: () async -> Void) async throws -> String {
    let result = try await backgroundReadScope(ready: ready)
    // The caller's Task is intentionally cancelled. The bounded cleanup probe
    // needs its own non-cancelled context; it owns no endpoint/connection handle.
    let releaseMS = try await Task.detached { try await released(result.sockets, since: result.start) }.value
    return "PASS lifecycle cancel_ms=\(result.cancelMS) released_ms=\(releaseMS) sockets=\(result.sockets.count) peer_stop=1 topology=iphone-loopback"
}

func checkFailureCleanup(hostID: String, kind: String) async throws -> String {
    let inventory = ProbeInventory()
    let began = ContinuousClock.now
    var errorText = "unexpected success"
    do {
        if kind == "dial" { _ = try await cancelledDial(hostID: hostID, injectOracle: true, inventory: inventory) }
        else if kind == "write" { _ = try await cancelledStream(write: true, injectOracle: true, inventory: inventory) }
        else {
            let ready = OperationState()
            let job = Task { try await backgroundReadScope(forwardCancellation: false, inventory: inventory) { await ready.finish() } }
            while !(await ready.completed) { try await Task.sleep(for: .milliseconds(10)) }
            job.cancel(); _ = try await job.value
        }
    } catch { errorText = String(describing: error) }
    try require(kind == "background" ? errorText.contains("background cancellation failed") : errorText.contains("injected oracle failure"), "wrong injected failure: \(errorText)")
    let (sockets, tasks) = inventory.snapshot()
    try require(tasks == 0, "unjoined test tasks after failure: \(tasks)")
    try require(!sockets.isEmpty, "no bound socket evidence")
    let releaseMS = try await released(sockets, since: .now)
    let elapsedMS = milliseconds(began.duration(to: .now))
    try require(elapsedMS < 8000, "failure diagnostic not bounded")
    return "PASS failure-cleanup kind=\(kind) tasks=\(tasks) rebind_ms=\(releaseMS) elapsed_ms=\(elapsedMS) original_error=\(errorText)"
}

#if !os(iOS)
@main struct ExplicitCancellationCLI {
    static func main() async {
        do {
            if CommandLine.arguments.count > 2 { print(try await checkFailureCleanup(hostID: CommandLine.arguments[1], kind: CommandLine.arguments[2])) }
            else { print(try await checkExplicitCancellation(hostID: CommandLine.arguments[1])) }
        }
        catch { print("FAIL \(error)"); exit(1) }
    }
}
#endif

// Measures the FFI/core cost on a real device, with both peers in one process.
// This deliberately excludes carrier/Wi-Fi radio energy and network throughput.
func checkPerformance() async throws -> String {
    func cpu() -> Double {
        var usage = rusage(); getrusage(RUSAGE_SELF, &usage)
        return Double(usage.ru_utime.tv_sec + usage.ru_stime.tv_sec) + Double(usage.ru_utime.tv_usec + usage.ru_stime.tv_usec) / 1e6
    }
    func rss() -> UInt64 {
        var info = mach_task_basic_info(); var count = mach_msg_type_number_t(MemoryLayout<mach_task_basic_info>.size / MemoryLayout<integer_t>.size)
        let result = withUnsafeMutablePointer(to: &info) { pointer in
            pointer.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(MACH_TASK_BASIC_INFO), $0, &count)
            }
        }
        return result == KERN_SUCCESS ? UInt64(info.resident_size) : 0
    }
    var records: [String] = []
    for repeatIndex in 1...3 {
        let inventory = ProbeInventory()
        let (host, client, server, remote) = try await connectedPair(inventory: inventory)
        let stream = try await remote.openBi()
        try await stream.send().writeAll(buf: Data([1]))
        let peer = try await server.acceptBi()
        _ = try await peer.recv().readExact(size: 1)
        let block = Data((0..<65536).map { UInt8($0 % 251) })
        let echo = Task {
            for _ in 0..<2048 {
                let data = try await peer.recv().readExact(size: 65536)
                try await peer.send().writeAll(buf: data)
            }
        }
        let watchdog = Task {
            do { try await Task.sleep(for: .seconds(60)) } catch { return }
            try? remote.close(errorCode: 1, reason: Data("performance timeout".utf8))
            try? server.close(errorCode: 1, reason: Data("performance timeout".utf8))
        }
        let start = ContinuousClock.now, cpuStart = cpu(), before = rss()
        var peak = before
        do {
            for _ in 0..<2048 {
                try await stream.send().writeAll(buf: block)
                let data = try await stream.recv().readExact(size: 65536)
                try require(data == block, "performance payload mismatch")
                peak = max(peak, rss())
            }
            try await echo.value
        } catch {
            try? remote.close(errorCode: 1, reason: Data())
            echo.cancel(); _ = try? await echo.value
            watchdog.cancel(); await watchdog.value
            throw error
        }
        watchdog.cancel(); await watchdog.value
        let elapsed = milliseconds(start.duration(to: .now))
        records.append("PERF repeat=\(repeatIndex) bytes=134217728 echo_verified=true elapsed_ms=\(elapsed) cpu_seconds=\(cpu()-cpuStart) rss_before=\(before) rss_peak_sampled=\(peak)")
        try remote.close(errorCode: 0, reason: Data())
        try await client.close(); try await host.close()
    }
    return records.joined(separator: "\n")
}
