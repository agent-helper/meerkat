import Foundation
import Testing
import MeerkatIroh
@testable import MeerkatKit

struct PeerTransportTests {
    @Test func validatesPrefixAndExactEnvelopeWithoutReencodingFrame() throws {
        let data = Data([0x08, 0x81, 0x00, 0x12, 0x01, 0x61])
        let framed = try PeerControlFraming.wrap(data, limit: 1024)
        #expect(try PeerFraming.decodeLengthPrefix(Array(framed.prefix(4)), limit: 1024) == UInt32(framed.count - 4))
        #expect(try PeerControlFraming.unwrap(Data(framed.dropFirst(4)), limit: 1024) == data)
        for value in [Data(), Data([0x42, 0]), Data([0x3a, 1, 0]), Data([0x42, 1, 7, 0]), Data([0x42, 0xff, 0xff, 0xff, 0xff, 0x10])] {
            #expect(throws: (any Error).self) { try PeerControlFraming.unwrap(value, limit: 1024) }
        }
        #expect(throws: (any Error).self) { try PeerControlFraming.wrap(Data(repeating: 1, count: 1024), limit: 1024) }
        for value: [UInt8] in [[0,0,0,0], [255,255,255,255], [0,0,4,1]] {
            #expect(throws: (any Error).self) { try PeerFraming.decodeLengthPrefix(value, limit: 1024) }
        }
    }
    @Test func configurationRejectsPublicDefaultsAndInvalidSecrets() throws {
        #expect(throws: (any Error).self) { try PeerEndpointConfiguration(networkSecret: Data(repeating: 1, count: 31)) }
        for relay in ["http://example.test", "https://user:pass@example.test", "https://example.test/#secret", "https://example.test/?key=x"] {
            #expect(throws: (any Error).self) {
                try PeerEndpointConfiguration(networkSecret: Data(repeating: 1, count: 32), relayURLs: [relay])
            }
        }
        let config = try PeerEndpointConfiguration(networkSecret: Data(repeating: 1, count: 32))
        #expect(config.disablePortMapping)
        #expect(config.relayURLs.isEmpty)
    }
}

extension PeerTransportTests {
    struct Loopback: Sendable {
        let endpoint: Endpoint
        let connection: Connection
        let remoteEndpoint: Endpoint
        let remoteConnection: Connection
        let stream: BiStream
        let remoteStream: BiStream
        let transport: PeerTransport
        func close() {
            transport.close()
            try? remoteConnection.close(errorCode: 0, reason: Data())
        }
    }
    func loopback() async throws -> Loopback {
        let host = try await PeerEndpointConfiguration(networkSecret: Data(repeating: 81, count: 32), bindAddress: "127.0.0.1:0").bind()
        let client = try await PeerEndpointConfiguration(networkSecret: Data(repeating: 82, count: 32), bindAddress: "127.0.0.1:0").bind()
        let accepting = Task { () throws -> Connection in
            guard let incoming = await host.acceptNext() else { throw TransportError.closed }
            return try await incoming.accept().connect()
        }
        let connection = try await client.connectCancellable(addr: EndpointAddr(id: host.id(), relayUrl: nil, addresses: host.boundSockets()),
            alpn: Data("meerkat/1".utf8), cancel: CancellationHandle())
        let remote = try await accepting.value
        let stream = try await connection.openBi()
        // A QUIC stream becomes visible to the remote peer only after first write.
        let first = Data([0,0,0,2,0x42,0])
        try await stream.send().writeAllCancellable(buf: first, cancel: CancellationHandle())
        let remoteStream = try await remote.acceptBi()
        _ = try await remoteStream.recv().readExactCancellable(size: UInt32(first.count), cancel: CancellationHandle())
        return Loopback(endpoint: client, connection: connection, remoteEndpoint: host, remoteConnection: remote,
            stream: stream, remoteStream: remoteStream, transport: try PeerTransport(endpoint: client, connection: connection, stream: stream))
    }
    @Test func actualFFIReadsValidatedEnvelopeAndEOFIsTerminal() async throws {
        let pair = try await loopback()
        defer { pair.close() }
        var response = Meerkat_V1_PeerControl()
        response.authenticated.deviceID = "test"
        response.authenticated.connectionID = Data(repeating: 1, count: 32)
        let bytes = try response.serializedData()
        try await pair.remoteStream.send().writeAllCancellable(buf: PeerControlFraming.prefix(UInt32(bytes.count)) + bytes, cancel: CancellationHandle())
        let decoded = try await pair.transport.readHandshake()
        #expect(decoded.authenticated.deviceID == "test")
        try await pair.remoteStream.send().finish()
        await #expect(throws: (any Error).self) { try await pair.transport.readHandshake() }
        await #expect(throws: (any Error).self) { try await pair.transport.readHandshake() }
    }
    @Test func actualFFICancelReadClosesAndReleasesTransportOwner() async throws {
        var pair: Loopback? = try await loopback()
        let transport = pair!.transport
        let pending = Task { try await transport.readHandshake() }
        try await Task.sleep(for: .milliseconds(50))
        let start = ContinuousClock.now
        pending.cancel()
        await #expect(throws: (any Error).self) { try await pending.value }
        #expect(start.duration(to: .now) < .seconds(1))
        // Repeated synchronous close must stay harmless after cancelled partial read.
        pair!.close(); pair!.close()
        pair = nil
    }
    @Test func actualFFIRejectsOversizedPrefixBeforeWaitingForPayload() async throws {
        let pair = try await loopback()
        defer { pair.close() }
        try await pair.remoteStream.send().writeAllCancellable(buf: Data([0,1,0,1]), cancel: CancellationHandle())
        await #expect(throws: (any Error).self) { try await pair.transport.readHandshake() }
        await #expect(throws: (any Error).self) { try await pair.transport.readHandshake() }
    }
    @Test func actualFFICancelDialReturnsWithinOneSecond() async throws {
        let endpoint = try await PeerEndpointConfiguration(networkSecret: Data(repeating: 83, count: 32), bindAddress: "127.0.0.1:0").bind()
        let signer = PeerHandshakeTests.Signer()
        var binding = Meerkat_V1_PeerIdentityBinding()
        binding.hostID = "missing-host"
        binding.hostPublicKey = signer.key.publicKey.x963Representation
        binding.endpointID = endpoint.id().toBytes()
        binding.revision = 1
        binding.signature = try signer.key.signature(for: PeerIdentity.bindingTranscript(hostID: binding.hostID,
            publicKey: binding.hostPublicKey, endpointID: binding.endpointID, revision: binding.revision)).rawRepresentation
        let trusted = try PeerTrustedBinding(binding: binding)
        let pending = Task {
            try await PeerTransport.authenticate(configuration: PeerEndpointConfiguration(networkSecret: Data(repeating: 84, count: 32), bindAddress: "127.0.0.1:0"),
                trusted: trusted, addresses: ["127.0.0.1:9"], deviceID: "test", signer: signer)
        }
        try await Task.sleep(for: .milliseconds(100))
        let start = ContinuousClock.now
        pending.cancel()
        await #expect(throws: (any Error).self) { try await pending.value }
        #expect(start.duration(to: .now) < .seconds(1))
        try await endpoint.close()
    }
}

extension PeerTransportTests {
    struct AuthenticatedLoopback: Sendable {
        let transport: PeerTransport
        let host: LoopbackHost
        let result: PeerHandshake.Result
        let stream: BiStream
        let connection: Connection
        func close() { transport.close(); try? connection.close(errorCode: 0, reason: Data()) }
    }
    struct LoopbackHost: Sendable {
        let endpoint: Endpoint
        let key: PeerHandshakeTests.Signer
        let binding: Meerkat_V1_PeerIdentityBinding
        let trusted: PeerTrustedBinding
        init() async throws {
            let key = PeerHandshakeTests.Signer()
            let endpoint = try await PeerEndpointConfiguration(networkSecret: Data(repeating: 88, count: 32), bindAddress: "127.0.0.1:0").bind()
            var binding = Meerkat_V1_PeerIdentityBinding()
            binding.hostID = "ffi-host"
            binding.hostPublicKey = key.key.publicKey.x963Representation
            binding.endpointID = endpoint.id().toBytes()
            binding.revision = 1
            binding.signature = try key.key.signature(for: PeerIdentity.bindingTranscript(hostID: binding.hostID,
                publicKey: binding.hostPublicKey, endpointID: binding.endpointID, revision: 1)).rawRepresentation
            self.endpoint = endpoint; self.key = key; self.binding = binding
            self.trusted = try PeerTrustedBinding(binding: binding)
        }
        func read(_ stream: BiStream) async throws -> Meerkat_V1_PeerControl {
            let prefix = try await stream.recv().readExactCancellable(size: 4, cancel: CancellationHandle())
            let size = try PeerFraming.decodeLengthPrefix(Array(prefix), limit: 65536)
            return try Meerkat_V1_PeerControl(serializedBytes: await stream.recv().readExactCancellable(size: size, cancel: CancellationHandle()))
        }
        func write(_ value: Meerkat_V1_PeerControl, _ stream: BiStream) async throws {
            let bytes = try value.serializedData()
            try await stream.send().writeAllCancellable(buf: PeerControlFraming.prefix(UInt32(bytes.count)) + bytes, cancel: CancellationHandle())
        }
        func serve(signer: PeerHandshakeTests.Signer, invitation: Data? = nil, bulkStreams: UInt32 = 0) async throws -> (Connection, BiStream) {
            guard let incoming = await endpoint.acceptNext() else { throw TransportError.closed }
            let connection = try await incoming.accept().connect()
            let stream = try await connection.acceptBi()
            let hello = try await read(stream)
            #expect(hello.hello.version == 1)
            #expect(hello.hello.capabilities.maxBulkStreams == 4)
            var challenge = Meerkat_V1_PeerControl()
            challenge.challenge.version = 1
            challenge.challenge.binding = binding
            challenge.challenge.nonce = Data(repeating: 91, count: 32)
            challenge.challenge.connectionID = Data(repeating: 92, count: 32)
            challenge.challenge.capabilities.maxFrameBytes = 128 * 1024 * 1024
            challenge.challenge.capabilities.maxBulkStreams = bulkStreams
            try await write(challenge, stream)
            let proof = try await read(stream)
            let context = try PeerHandshake.context(challenge: challenge.challenge, trusted: trusted,
                remoteEndpoint: endpoint.id().toBytes(), localEndpoint: connection.remoteId().toBytes(),
                exporter: connection.exportKeyingMaterial(label: Data("EXPORTER-Meerkat-peer-v1".utf8), context: Data(), length: 32),
                deviceID: invitation == nil ? "test-device" : "")
            if let invitation {
                #expect(proof.pair.invitation == invitation)
                let pairInput = try PeerIdentity.pairTranscript(context: context, invitation: invitation,
                    publicKey: proof.pair.devicePublicKey, name: proof.pair.deviceName)
                #expect(PeerIdentity.verify(publicKey: signer.key.publicKey.x963Representation, message: pairInput, signature: proof.pair.signature))
            } else {
                #expect(proof.authenticate.deviceID == "test-device")
                #expect(PeerIdentity.verify(publicKey: signer.key.publicKey.x963Representation, message: context, signature: proof.authenticate.signature))
            }
            var ready = Meerkat_V1_PeerControl()
            ready.authenticated.deviceID = "test-device"
            ready.authenticated.connectionID = challenge.challenge.connectionID
            try await write(ready, stream)
            return (connection, stream)
        }
    }
    func authenticatedLoopback(bulkStreams: UInt32 = 0) async throws -> AuthenticatedLoopback {
        let host = try await LoopbackHost()
        let signer = PeerHandshakeTests.Signer()
        let server = Task { try await host.serve(signer: signer, bulkStreams: bulkStreams) }
        let (transport, result) = try await PeerTransport.authenticate(
            configuration: PeerEndpointConfiguration(networkSecret: Data(repeating: 89, count: 32), bindAddress: "127.0.0.1:0"),
            trusted: host.trusted, addresses: host.endpoint.boundSockets(), deviceID: "test-device", signer: signer)
        let (connection, stream) = try await server.value
        return AuthenticatedLoopback(transport: transport, host: host, result: result, stream: stream, connection: connection)
    }
    @Test func actualFFIAuthenticatesExporterAndPreservesBusinessBytesBothDirections() async throws {
        let pair = try await authenticatedLoopback()
        defer { pair.close() }
        #expect(pair.result.deviceID == "test-device")
        #expect(pair.result.capabilities.maxBulkStreams == 0)
        let data = Data([8, 0x81, 0, 18, 1, 97])
        try await pair.transport.send(data)
        let incoming = try await pair.host.read(pair.stream)
        #expect(incoming.body != nil)
        try await pair.stream.send().writeAllCancellable(buf: PeerControlFraming.wrap(data, limit: 1048576), cancel: CancellationHandle())
        #expect(try await pair.transport.receive(timeout: .seconds(1)) == data)
        #expect(pair.transport.remoteAddress != nil)
    }
    @Test func actualFFIPairPersistsBeforeInvitationIsConsumed() async throws {
        let host = try await LoopbackHost()
        let signer = PeerHandshakeTests.Signer()
        let invitation = Data(repeating: 7, count: 16)
        let binding = try PeerBinding(wire: host.binding)
        let link = try PeerPairingLink(endpointID: binding.endpointID, bindingDigest: binding.digest(),
            invitation: invitation, addresses: [], relays: [])
        let persisted = PersistenceProbe()
        let server = Task { () throws -> (Connection, BiStream) in
            let result = try await host.serve(signer: signer, invitation: invitation)
            #expect(persisted.value)
            return result
        }
        let (transport, result) = try await PeerTransport.pair(
            configuration: PeerEndpointConfiguration(networkSecret: Data(repeating: 89, count: 32), bindAddress: "127.0.0.1:0"),
            link: link, addresses: host.endpoint.boundSockets(), name: "phone", signer: signer,
            persistBeforePair: { persisted.mark() })
        let (connection, _) = try await server.value
        transport.close(); try? connection.close(errorCode: 0, reason: Data())
        #expect(result.deviceID == "test-device")
        #expect(result.pairedRecord?.binding == binding)
    }
    @Test func actualFFIPairRejectsDigestMismatchBeforeSendingInvitation() async throws {
        let host = try await LoopbackHost()
        let signer = PeerHandshakeTests.Signer()
        let invitation = Data(repeating: 7, count: 16)
        let binding = try PeerBinding(wire: host.binding)
        var digest = try binding.digest()
        digest[0] ^= 1
        let link = PeerPairingLink(endpointID: binding.endpointID, bindingDigest: digest,
            invitation: invitation, addresses: [], relays: [])
        let server = Task { try await host.serve(signer: signer, invitation: invitation) }
        defer { server.cancel() }
        await #expect(throws: PeerHandshake.Error.untrustedIdentity) {
            try await PeerTransport.pair(
                configuration: PeerEndpointConfiguration(networkSecret: Data(repeating: 89, count: 32), bindAddress: "127.0.0.1:0"),
                link: link, addresses: host.endpoint.boundSockets(), name: "phone", signer: signer, persistBeforePair: {})
        }
        // The real server stream must close while reading the first client proof.
        await #expect(throws: (any Error).self) { try await server.value }
    }
    @Test func actualFFICancelsBackpressuredLargeWriteAndQueuedSendWithinOneSecond() async throws {
        let pair = try await authenticatedLoopback()
        defer { pair.close() }
        let pending = Task { try await pair.transport.send(Data(repeating: 17, count: 16 * 1024 * 1024)) }
        try await Task.sleep(for: .milliseconds(100))
        let queued = Task { try await pair.transport.send(Data([8, 1])) }
        let start = ContinuousClock.now
        pending.cancel()
        await #expect(throws: (any Error).self) { try await pending.value }
        await #expect(throws: (any Error).self) { try await queued.value }
        #expect(start.duration(to: .now) < .seconds(1))
    }
    @Test func synchronousCloseReleasesSingleOwnerWithPathWatch() async throws {
        let weak = WeakPeerOwner()
        do {
            let pair = try await authenticatedLoopback()
            weak.owner = pair.transport
            pair.close(); pair.close()
        }
        #expect(weak.owner == nil)
    }
    final class PersistenceProbe: @unchecked Sendable {
        private let lock = NSLock()
        private var persisted = false
        var value: Bool { lock.withLock { persisted } }
        func mark() { lock.withLock { persisted = true } }
    }
    final class WeakPeerOwner {
        weak var owner: PeerTransport?
    }
}

extension PeerTransportTests {
    @Test func malformedBusinessEnvelopeClosesAuthenticatedConnection() async throws {
        let pair = try await authenticatedLoopback()
        defer { pair.close() }
        try await pair.stream.send().writeAllCancellable(buf: Data([0,0,0,2,0x42,0]), cancel: CancellationHandle())
        await #expect(throws: (any Error).self) { try await pair.transport.receive(timeout: .seconds(1)) }
        await #expect(throws: (any Error).self) { try await pair.transport.send(Data([8, 1])) }
    }
    @Test func failedDurablePersistenceSendsNoInvitation() async throws {
        let pair = try await loopback()
        defer { pair.close() }
        let (trusted, _, signer) = try PeerHandshakeTests().fixture()
        await #expect(throws: TransportError.self) {
            try await PeerHandshake.run(over: pair.transport, trust: .pinned(trusted), signer: signer,
                deviceID: nil, invitation: Data(repeating: 1, count: 16), name: "phone",
                persistBeforePair: { throw TransportError.failed("durable store failed") })
        }
        // No handshake bytes were sent: the next operation on the server half
        // remains pending until the explicit probe token cancels it.
        let cancel = CancellationHandle()
        let pending = Task { try await pair.remoteStream.recv().readExactCancellable(size: 1, cancel: cancel) }
        try await Task.sleep(for: .milliseconds(30))
        cancel.cancel()
        await #expect(throws: (any Error).self) { try await pending.value }
    }
    @Test func receiveAndSendHaveIndependentOwnershipAndQueueAdmissionIsBounded() async throws {
        let pair = try await authenticatedLoopback()
        defer { pair.close() }
        let receive = Task { try await pair.transport.receive(timeout: .seconds(2)) }
        let blocked = Task { try await pair.transport.send(Data(repeating: 7, count: 16 * 1024 * 1024)) }
        try await Task.sleep(for: .milliseconds(50))
        await #expect(throws: TransportError.self) { try await pair.transport.send(Data(repeating: 8, count: 9 * 1024 * 1024)) }
        // Active write is backpressured, but independent control receive proceeds.
        let data = Data([8, 1])
        try await pair.stream.send().writeAllCancellable(buf: PeerControlFraming.wrap(data, limit: 1024), cancel: CancellationHandle())
        #expect(try await receive.value == data)
        blocked.cancel()
        await #expect(throws: (any Error).self) { try await blocked.value }
    }
}

extension PeerTransportTests {
    @Test func actualFFIReceiveDeadlineClosesPendingRead() async throws {
        let pair = try await authenticatedLoopback()
        defer { pair.close() }
        let start = ContinuousClock.now
        await #expect(throws: (any Error).self) { try await pair.transport.receive(timeout: .milliseconds(30)) }
        #expect(start.duration(to: .now) < .seconds(1))
        await #expect(throws: TransportError.self) { try await pair.transport.send(Data([8, 1])) }
    }
}

extension PeerTransportTests {
    @Test func actualFFIExplicitBindUsesOnlyRequestedIPv4SocketAndRejectsPortConflict() async throws {
        let first = try await PeerEndpointConfiguration(networkSecret: Data(repeating: 101, count: 32), bindAddress: "127.0.0.1:0").bind()
        let sockets = first.boundSockets()
        #expect(sockets.count == 1)
        let requested = try #require(sockets.first { $0.hasPrefix("127.0.0.1:") })
        #expect(!requested.hasSuffix(":0"))
        await #expect(throws: (any Error).self) {
            let unexpected = try await PeerEndpointConfiguration(networkSecret: Data(repeating: 102, count: 32), bindAddress: requested).bind()
            try await unexpected.close()
        }
        try await first.close()
    }
    @Test func actualFFISynchronousTransportCloseReleasesExplicitBindWithinOneSecond() async throws {
        let socket: String
        do {
            let pair = try await loopback()
            socket = try #require(pair.endpoint.boundSockets().first { $0.hasPrefix("127.0.0.1:") })
            pair.close()
        }
        let start = ContinuousClock.now
        let deadline = start.advanced(by: .seconds(1))
        while true {
            do {
                let rebound = try await PeerEndpointConfiguration(networkSecret: Data(repeating: 104, count: 32), bindAddress: socket).bind()
                #expect(rebound.boundSockets() == [socket])
                #expect(start.duration(to: .now) < .seconds(1))
                try await rebound.close()
                return
            } catch {
                guard ContinuousClock.now < deadline else { throw error }
                try await Task.sleep(for: .milliseconds(10))
            }
        }
    }
}

extension PeerTransportTests {
    @Test func pausedFirstAdmissionCannotBeOvertakenByLaterWriteAcquisition() async throws {
        let queue = PeerWriteQueue()
        // Pause the first sender after admission, before it asks to write.
        let large = try queue.admit(16 * 1024 * 1024)
        let small = try queue.admit(1024)
        // The later sender reaches acquisition first, deterministically.
        let smallTurn = try small.begin()
        let largeTurn = try large.begin()
        #expect(!smallTurn.isActive)
        #expect(largeTurn.isActive)
        // The reserved large frame must not become an unaccounted queued frame.
        #expect(throws: TransportError.self) { try queue.admit(8 * 1024 * 1024) }
        queue.close()
        large.release(); small.release()
        await #expect(throws: TransportError.self) { try await smallTurn.wait() }
    }
}

extension PeerTransportTests {
    @Test func queuedWritesPromoteInAdmissionOrderAndReleaseTheirByteReservations() async throws {
        let queue = PeerWriteQueue()
        let first = try queue.admit(16 * 1024 * 1024)
        let second = try queue.admit(4 * 1024 * 1024)
        let third = try queue.admit(4 * 1024 * 1024)
        // Third reaches begin before second. Admission still determines FIFO.
        let thirdTurn = try third.begin()
        let secondTurn = try second.begin()
        #expect(try first.begin().isActive)
        #expect(throws: TransportError.self) { try queue.admit(1) }
        try await withThrowingTaskGroup(of: Int.self) { group in
            group.addTask { try await secondTurn.wait(); return 2 }
            group.addTask { try await thirdTurn.wait(); return 3 }
            first.release()
            let next = try await group.next()
            #expect(next == 2)
            guard next == 2 else { queue.close(); group.cancelAll(); return }
            // Second now owns the active slot: only third remains charged.
            let fourth = try queue.admit(4 * 1024 * 1024)
            #expect(throws: TransportError.self) { try queue.admit(1) }
            second.release()
            #expect(try await group.next() == 3)
            // Third is active; removing a queued reservation frees its bytes.
            fourth.release()
            let replacement = try queue.admit(8 * 1024 * 1024)
            replacement.release()
            third.release()
        }
        let nextLarge = try queue.admit(16 * 1024 * 1024)
        #expect(try nextLarge.begin().isActive)
        nextLarge.release()
        queue.close()
    }
    @Test func cancellationClosesPausedAdmissionAndEveryQueuedTurnWithoutSleep() async throws {
        let queue = PeerWriteQueue()
        let first = try queue.admit(16 * 1024 * 1024)
        let second = try queue.admit(1024)
        let third = try queue.admit(1024)
        let secondTurn = try second.begin()
        let thirdTurn = try third.begin()
        let cancelled = Task {
            try await withTaskCancellationHandler {
                try await secondTurn.wait()
            } onCancel: { queue.close() }
        }
        cancelled.cancel()
        await #expect(throws: (any Error).self) { try await cancelled.value }
        await #expect(throws: TransportError.self) { try await thirdTurn.wait() }
        #expect(throws: TransportError.self) { try first.begin() }
        #expect(throws: TransportError.self) { try queue.admit(1) }
        // Deferred releases after close cannot promote a stale writer or underflow.
        first.release(); second.release(); third.release(); first.release()
        queue.close()
    }
}

private extension PeerWriteQueue.Turn {
    var isActive: Bool { if case .active = self { true } else { false } }
}
