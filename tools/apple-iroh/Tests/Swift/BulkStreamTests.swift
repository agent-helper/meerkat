import Foundation
import Testing
import MeerkatIroh

private actor CompletionProbe {
    private var completed = false
    func mark() { completed = true }
    func value() -> Bool { completed }
}

struct BulkStreamTests {
    private let alpn = Data("meerkat-bulk-swift/1".utf8)

    private func endpoint(_ key: UInt8) async throws -> Endpoint {
        try await Endpoint.bind(options: EndpointOptions(
            transport: EndpointTransportOptions(maxConcurrentBidi: 5, maxConcurrentUni: 0,
                streamReceiveWindow: 1_048_576, receiveWindow: 8_388_608, sendWindow: 8_388_608),
            preset: presetMinimal(), bindAddr: "127.0.0.1:0", disablePortMapping: true,
            systemDnsOnly: true, singleBind: true, secretKey: Data(repeating: key, count: 32),
            alpns: [alpn], relayMode: RelayMode.disabled()))
    }

    private func stream(_ server: Connection, _ remote: Connection) async throws -> (BiStream, BiStream) {
        let stream = try await remote.openBiCancellable(cancel: CancellationHandle())
        try await stream.send().writeAll(buf: Data([1]))
        let peer = try await server.acceptBi()
        #expect(try await peer.recv().readExact(size: 1) == Data([1]))
        return (stream, peer)
    }

    @Test func packagedTransportRejectsUnrepresentableReceiveWindows() async throws {
        for transport in [
            EndpointTransportOptions(streamReceiveWindow: 1 << 62),
            EndpointTransportOptions(receiveWindow: UInt64.max),
        ] {
            do {
                let endpoint = try await Endpoint.bind(options: EndpointOptions(
                    transport: transport, preset: presetMinimal(), bindAddr: "127.0.0.1:0",
                    disablePortMapping: true, systemDnsOnly: true, singleBind: true,
                    relayMode: RelayMode.disabled()))
                try await endpoint.close()
                Issue.record("unrepresentable receive window accepted")
            } catch let error as IrohError { #expect(error.kind() == .invalidInput) }
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func packagedStrictFINResetAndIndependentCancellation() async throws {
        let host = try await endpoint(81)
        let client = try await endpoint(82)
        async let accepting: Connection = {
            let incoming = try #require(await host.acceptNext())
            return try await incoming.accept().connect()
        }()
        let remote = try await client.connect(addr: host.addr(), alpn: alpn)
        let server = try await accepting
        // A watchdog makes a broken cancellation fail without retaining blocked FFI work.
        let watchdog = Task {
            try await Task.sleep(for: .seconds(10))
            try? remote.close(errorCode: 99, reason: Data())
        }
        defer { watchdog.cancel(); try? remote.close(errorCode: 0, reason: Data()) }

        let cancel = CancellationHandle()
        for trailing in [false, true] {
            let (s, p) = try await stream(server, remote)
            try await p.send().writeAll(buf: Data("result".utf8))
            if trailing { try await p.send().writeAll(buf: Data([33])) }
            try await p.send().finish()
            #expect(try await s.recv().readExactCancellable(size: 6, cancel: cancel) == Data("result".utf8))
            #expect(try await s.recv().readCancellable(sizeLimit: 1, cancel: cancel) == (trailing ? Data([33]) : Data()))
            #expect(try await s.recv().readCancellable(sizeLimit: 1, cancel: cancel).isEmpty)
        }
        let (reset, resetPeer) = try await stream(server, remote)
        try await resetPeer.send().reset(errorCode: 42)
        do {
            _ = try await reset.recv().readCancellable(sizeLimit: 1, cancel: cancel)
            Issue.record("reset was treated as clean FIN")
        } catch let error as IrohError { #expect(error.kind() == .stream) }
        for size in [UInt32(0), 65_537] {
            do {
                _ = try await reset.recv().readCancellable(sizeLimit: size, cancel: cancel)
                Issue.record("invalid read limit accepted")
            } catch let error as IrohError { #expect(error.kind() == .invalidInput) }
        }

        let (pending, pendingPeer) = try await stream(server, remote)
        let readCancel = CancellationHandle()
        let owner = Task { try await pending.recv().readCancellable(sizeLimit: 1, cancel: readCancel) }
        try await Task.sleep(for: .milliseconds(100))
        let waiterCancel = CancellationHandle()
        let waiter = Task { try await pending.recv().readCancellable(sizeLimit: 1, cancel: waiterCancel) }
        try await Task.sleep(for: .milliseconds(100))
        waiterCancel.cancel()
        do { _ = try await waiter.value; Issue.record("cancelled mutex waiter succeeded") }
        catch let error as IrohError { #expect(error.kind() == .cancelled) }
        try await pendingPeer.send().writeAll(buf: Data([7]))
        #expect(try await owner.value == Data([7]))
        let reading = Task { try await pending.recv().readCancellable(sizeLimit: 1, cancel: readCancel) }
        try await Task.sleep(for: .milliseconds(100))
        readCancel.cancel()
        do { _ = try await reading.value; Issue.record("cancelled read succeeded") }
        catch let error as IrohError { #expect(error.kind() == .cancelled) }
        #expect(try await pendingPeer.send().stopped() == 1)

        // The reset fixture's opposite half is an independent control stream on
        // this SAME connection; cancellation must not close it.
        try await reset.send().writeAll(buf: Data("control".utf8))
        #expect(try await resetPeer.recv().readExact(size: 7) == Data("control".utf8))
        try remote.close(errorCode: 0, reason: Data())
        try await client.close()
        try await host.close()
    }

    @Test(.timeLimit(.minutes(1)))
    func packagedStreamCreditCancellationPreservesControl() async throws {
        let host = try await endpoint(81)
        let client = try await endpoint(82)
        async let accepting: Connection = {
            let incoming = try #require(await host.acceptNext())
            return try await incoming.accept().connect()
        }()
        let remote = try await client.connect(addr: host.addr(), alpn: alpn)
        let server = try await accepting
        // A watchdog makes a broken cancellation fail without retaining blocked FFI work.
        let watchdog = Task {
            try await Task.sleep(for: .seconds(10))
            try? remote.close(errorCode: 99, reason: Data())
        }
        defer { watchdog.cancel(); try? remote.close(errorCode: 0, reason: Data()) }

        // Use a fresh connection: other fixtures can intentionally retain open
        // send halves, and those streams still legitimately consume peer credit.
        var streams: [(BiStream, BiStream)] = []
        for _ in 0..<5 { streams.append(try await stream(server, remote)) }
        let openCancel = CancellationHandle()
        let cancelling = Task { try await Task.sleep(for: .milliseconds(100)); openCancel.cancel() }
        do {
            _ = try await remote.openBiCancellable(cancel: openCancel)
            Issue.record("sixth stream exceeded configured credit")
        } catch let error as IrohError { #expect(error.kind() == .cancelled) }
        try await cancelling.value
        try await streams[0].1.send().writeAll(buf: Data("control".utf8))
        #expect(try await streams[0].0.recv().readExact(size: 7) == Data("control".utf8))
        let probe = CompletionProbe()
        let uni = Task {
            let stream = try await remote.openUni()
            await probe.mark()
            return stream
        }
        try await Task.sleep(for: .milliseconds(100))
        #expect(await probe.value() == false, "zero uni credit was not applied")
        try remote.close(errorCode: 0, reason: Data())
        _ = await uni.result
        try await client.close()
        try await host.close()
    }
}
