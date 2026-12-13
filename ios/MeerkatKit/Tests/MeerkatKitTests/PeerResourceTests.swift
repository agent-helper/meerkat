import Foundation
import XCTest
import SwiftProtobuf
@testable import MeerkatKit

final class PeerResourceBudgetTests: XCTestCase {
    func testDeliveredDataKeepsPermitAcrossCopiesUntilLastConsumerReleases() throws {
        let budget = PeerBufferBudget(limit: 1024, controlReserve: 128)
        var buffer: Data? = try budget.copy(Data(repeating: 7, count: 700), bulk: true)
        var consumer = buffer
        XCTAssertEqual(budget.usedBytes, 700)
        buffer = nil
        XCTAssertEqual(budget.usedBytes, 700)
        XCTAssertThrowsError(try budget.reserve(197, bulk: true))
        let control = try budget.reserve(128, bulk: false)
        XCTAssertEqual(budget.usedBytes, 828)
        consumer = nil
        withExtendedLifetime(control) { XCTAssertEqual(budget.usedBytes, 128) }
        XCTAssertNil(consumer)
    }

    func testEncoderAdmissionHappensBeforeProducerAndLeaseFollowsDeferredWork() throws {
        let budget = PeerBufferBudget(limit: 1024, controlReserve: 128)
        let held = try budget.reserve(1000, bulk: false)
        var called = false
        XCTAssertThrowsError(try budget.produce(reserving: 25, bulk: false) { called = true; return Data(repeating: 1, count: 25) })
        XCTAssertFalse(called)
        withExtendedLifetime(held) {}
    }
}

@MainActor
final class PeerResourceDemuxTests: XCTestCase {
    func testLegacyRejectsDesktopEnvelopeWhilePeerRequiresMatchingIdentityAndGeneration() async throws {
        var reply = Meerkat_V1_DesktopReply()
        reply.id = "resource"
        reply.identity.hostID = "host"; reply.identity.epoch = "epoch"
        reply.resourcePrepared.grant.transferID = "transfer"
        var envelope = Meerkat_V1_HostMessage(); envelope.desktopReply = reply
        var frame = Meerkat_V1_Frame(); frame.body = try envelope.serializedData()
        let data = try frame.serializedData()
        XCTAssertThrowsError(try HostMessage(frame: data))
        guard case .resourceReply = try HostMessage(frame: data, peerMobile: true) else { return XCTFail("resource reply must be explicitly demultiplexed") }
    }
}

@MainActor
final class PeerResourcePendingTests: XCTestCase {
    func testOldEpochGenerationAndUnsolicitedRepliesCannotResolvePrepare() async throws {
        let transport = FakeTransport()
        let bridge = BridgeClient()
        bridge.connect(transport, peer: .init(hostID: "host", epoch: "epoch", generation: 2))
        var request = Meerkat_V1_DesktopPrepareTransfer(); request.transferID = "transfer"; request.length = 1
        let waiting = Task { try await bridge.prepareResource(request, requestID: "pending", timeout: .seconds(2)) }
        await Task.yield()
        var reply = Meerkat_V1_DesktopReply()
        reply.id = "pending"; reply.identity.hostID = "host"; reply.identity.epoch = "old"
        reply.resourcePrepared.grant.transferID = "transfer"
        XCTAssertFalse(bridge.receiveResource(reply, generation: 2))
        reply.identity.epoch = "epoch"
        XCTAssertFalse(bridge.receiveResource(reply, generation: 1))
        XCTAssertFalse(bridge.receiveResource(reply, generation: 3))
        reply.id = "unsolicited"
        XCTAssertFalse(bridge.receiveResource(reply, generation: 2))
        bridge.disconnect()
        do { _ = try await waiting.value; XCTFail("disconnect must fail pending preparation") }
        catch { XCTAssertEqual(error as? BridgeFailure, .disconnected) }
    }
}

import CryptoKit

@MainActor
final class PeerResourceWireTests: XCTestCase {
    func testDownloadChecksDigestOffsetsTerminalAndStrictFIN() async throws {
        let bytes = Data(repeating: 42, count: 128 * 1024)
        var grant = Meerkat_V1_PeerResourceGrant()
        grant.transferID = "download"; grant.grant = Data(repeating: 8, count: 32)
        grant.resourceID = "image"; grant.direction = .download; grant.epoch = "epoch"
        grant.length = UInt64(bytes.count); grant.totalBytes = grant.length
        grant.sha256 = Data(SHA256.hash(data: bytes))
        var frames: [Data] = []
        for offset in stride(from: 0, to: bytes.count, by: 65536) {
            var frame = Meerkat_V1_PeerAttachmentFrame()
            frame.chunk.offset = UInt64(offset); frame.chunk.data = bytes.subdata(in: offset..<min(offset+65536, bytes.count))
            frames.append(try wire(frame))
        }
        var result = Meerkat_V1_PeerAttachmentFrame()
        result.result.totalBytes = grant.length; result.result.sha256 = grant.sha256
        frames.append(try wire(result))
        let io = ScriptedResourceIO(frames.reduce(Data(), +))
        let received = try await PeerResourceWire.download(io: io, grant: grant)
        XCTAssertEqual(received, bytes)
        for suffix in [Data([99]), Data([0,0,0])] {
            do {
                _ = try await PeerResourceWire.download(io: ScriptedResourceIO(frames.reduce(Data(), +) + suffix), grant: grant)
                XCTFail("trailing bytes must reject transfer")
            } catch {}
        }
        var corrupt = grant; corrupt.sha256 = Data(repeating: 0, count: 32)
        do { _ = try await PeerResourceWire.download(io: ScriptedResourceIO(frames.reduce(Data(), +)), grant: corrupt); XCTFail("digest must reject") } catch {}
    }
    private func wire(_ message: Meerkat_V1_PeerAttachmentFrame) throws -> Data {
        let bytes = try message.serializedData()
        return PeerControlFraming.prefix(UInt32(bytes.count)) + bytes
    }
}

actor ScriptedResourceIO: PeerResourceIO {
    private var data: Data
    private let resetAtEnd: Bool
    init(_ data: Data, resetAtEnd: Bool = false) { self.data = data; self.resetAtEnd = resetAtEnd }
    func readExact(_ count: Int) async throws -> Data {
        guard data.count >= count else { throw TransportError.closed }
        defer { data.removeFirst(count) }
        return Data(data.prefix(count))
    }
    func readSome(_ count: Int) async throws -> Data {
        if data.isEmpty && resetAtEnd { throw TransportError.failed("fixture stream reset") }
        let count = min(count, data.count)
        return try await readExact(count)
    }
    func write(_ data: Data) async throws {}
    func finish() async throws {}
}

extension PeerResourceBudgetTests {
    func testNSDataConsumerAndActualLargeBuffersKeepReservationsAndControlReserve() throws {
        let budget = PeerBufferBudget(limit: 16 * 1024 * 1024, controlReserve: 1024 * 1024)
        var data: Data? = try budget.copy(Data(repeating: 17, count: 14 * 1024 * 1024), bulk: true)
        var retained: NSData? = data! as NSData
        data = nil
        XCTAssertEqual(budget.usedBytes, 14 * 1024 * 1024)
        var called = false
        XCTAssertThrowsError(try budget.produce(reserving: 2 * 1024 * 1024, bulk: true) { called = true; return Data(repeating: 1, count: 2 * 1024 * 1024) })
        XCTAssertFalse(called)
        let control = try budget.produce(reserving: 1024 * 1024, bulk: false) { Data(repeating: 1, count: 1024 * 1024) }
        XCTAssertEqual(control.data.count, 1024 * 1024)
        XCTAssertEqual(retained?.length, 14 * 1024 * 1024)
        retained = nil
        XCTAssertEqual(budget.usedBytes, 1024 * 1024)
        withExtendedLifetime(control) {}
    }
}

@MainActor
final class PeerResourceAdmissionTests: XCTestCase {
    func testFourAdmissionsAndCancelledFifthDoNotPrepareOrReadControl() async throws {
        let pair = try await PeerTransportTests().loopback()
        defer { pair.close() }
        let transport = FakeTransport()
        let bridge = BridgeClient()
        let context = BridgeClient.PeerContext(hostID: "host", epoch: "epoch", generation: 1)
        bridge.connect(transport, peer: context)
        let resources = try PeerResources(bridge: bridge, transport: pair.transport, context: context, maxStreams: 4)
        let photo = DraftPhoto(data: Data(repeating: 1, count: 100), mediaType: "image/png")
        let running = (0..<4).map { _ in Task { try await resources.upload(photo, epoch: "epoch") } }
        for _ in 0..<100 { if transport.sent.count == 4 { break }; await Task.yield() }
        XCTAssertEqual(transport.sent.count, 4)
        let fifth = Task { try await resources.upload(photo, epoch: "epoch") }
        await Task.yield(); fifth.cancel()
        do { _ = try await fifth.value; XCTFail("fifth admission must cancel") } catch is CancellationError {} catch { XCTFail("unexpected \(error)") }
        XCTAssertEqual(transport.sent.count, 4)
        XCTAssertEqual(transport.receiveTimeouts.count, 0)
        resources.close(); bridge.disconnect()
        for task in running { do { _ = try await task.value; XCTFail("teardown must fail in-flight prepare") } catch {} }
    }
}

import MeerkatIroh

private final class ResourceReadGate: PeerResourceIO, @unchecked Sendable {
    let io: PeerResourceStream
    private let lock = NSLock()
    private var continuation: CheckedContinuation<Void, Never>?
    private var released = false
    var waiting: Bool { lock.withLock { continuation != nil } }
    init(_ io: PeerResourceStream) { self.io = io }
    func release() {
        let waiter = lock.withLock { released = true; defer { continuation = nil }; return continuation }
        waiter?.resume()
    }
    func readExact(_ count: Int) async throws -> Data {
        await withCheckedContinuation { continuation in
            let ready = lock.withLock { if released { return true }; self.continuation = continuation; return false }
            if ready { continuation.resume() }
        }
        return try await io.readExact(count)
    }
    func readSome(_ count: Int) async throws -> Data { try await io.readSome(count) }
    func write(_ data: Data) async throws { try await io.write(data) }
    func finish() async throws { try await io.finish() }
}
private actor ResourceProgress {
    var began = false
    var completed = false
    func start() { began = true }
    func complete() { completed = true }
}

@MainActor
final class PeerResourceActualStreamTests: XCTestCase {
    func testTwelveMiBActualTransferBackpressuresWhileControlSurvivesAndOutputUsesGlobalBudget() async throws {
        let pair = try await PeerTransportTests().loopback()
        defer { pair.close() }
        let watchdog = Task { try? await Task.sleep(for: .seconds(30)); if !Task.isCancelled { pair.close() } }
        defer { watchdog.cancel() }
        let stream = try await pair.connection.openBiCancellable(cancel: CancellationHandle())
        let owner = PeerResourceCancellation(); try owner.install(stream)
        let gate = ResourceReadGate(PeerResourceStream(stream: stream, cancellation: owner))
        defer { gate.release(); owner.cancel() }
        let chunk = Data(repeating: 23, count: 65536)
        let count = 12 * 1024 * 1024
        var digest = SHA256()
        for _ in 0..<(count / chunk.count) { digest.update(data: chunk) }
        var grant = Meerkat_V1_PeerResourceGrant()
        grant.transferID = "large-wire"; grant.resourceID = "resource"; grant.grant = Data(repeating: 1, count: 32)
        grant.epoch = "epoch"; grant.direction = .download; grant.length = UInt64(count); grant.totalBytes = grant.length
        grant.sha256 = Data(digest.finalize())
        let receiveBudget = PeerBufferBudget(limit: 8 * 1024 * 1024, controlReserve: 0)
        let receiver = Task { try await PeerResourceWire.download(io: gate, grant: grant, budget: receiveBudget) }
        let progress = ResourceProgress()
        let sender = Task {
            let remote = try await pair.remoteConnection.acceptBi()
            let token = CancellationHandle()
            let prefix = try await remote.recv().readExactCancellable(size: 4, cancel: token)
            let size = try PeerFraming.decodeLengthPrefix(Array(prefix), limit: 65536)
            _ = try await remote.recv().readExactCancellable(size: size, cancel: token)
            let fin = try await remote.recv().readCancellable(sizeLimit: 1, cancel: token)
            XCTAssertTrue(fin.isEmpty)
            await progress.start()
            for offset in stride(from: 0, to: count, by: chunk.count) {
                var frame = Meerkat_V1_PeerAttachmentFrame(); frame.chunk.offset = UInt64(offset); frame.chunk.data = chunk
                let bytes = try frame.serializedData()
                try await remote.send().writeAllCancellable(buf: PeerControlFraming.prefix(UInt32(bytes.count)), cancel: token)
                try await remote.send().writeAllCancellable(buf: bytes, cancel: token)
            }
            var final = Meerkat_V1_PeerAttachmentFrame(); final.result.totalBytes = grant.length; final.result.sha256 = grant.sha256
            let bytes = try final.serializedData()
            try await remote.send().writeAll(buf: PeerControlFraming.prefix(UInt32(bytes.count)) + bytes)
            try await remote.send().finish()
            await progress.complete()
        }
        let readyDeadline = ContinuousClock.now.advanced(by: .seconds(20))
        while ContinuousClock.now < readyDeadline {
            let began = await progress.began
            if gate.waiting && began { break }
            await Task.yield()
        }
        XCTAssertTrue(gate.waiting)
        var control = Meerkat_V1_PeerControl(); control.challenge.nonce = Data([44])
        let encoded = try control.serializedData()
        try await pair.remoteStream.send().writeAll(buf: PeerControlFraming.prefix(UInt32(encoded.count)) + encoded)
        let response = try await pair.transport.readHandshake()
        XCTAssertEqual(response.challenge.nonce, Data([44]))
        let finishedBeforeReads = await progress.completed
        XCTAssertFalse(finishedBeforeReads, "12 MiB cannot fit the configured unread stream/connection windows")
        gate.release()
        let output = try await receiver.value
        try await sender.value
        XCTAssertEqual(output.count, count)
        XCTAssertEqual(Data(SHA256.hash(data: output)), grant.sha256)
        XCTAssertEqual(receiveBudget.usedBytes, 0, "in-flight receive queue is released while delivered output remains globally owned")
        XCTAssertGreaterThanOrEqual(PeerBufferBudget.shared.usedBytes, count)
    }

    func testIndependentActualReadCancellationResetsOnlyOneTransferAndControlSurvives() async throws {
        let pair = try await PeerTransportTests().loopback()
        defer { pair.close() }
        let owner = PeerResourceCancellation()
        let stream = try await pair.connection.openBiCancellable(cancel: owner.token)
        try owner.install(stream)
        let io = PeerResourceStream(stream: stream, cancellation: owner)
        try await io.write(Data([1]))
        let peer = try await pair.remoteConnection.acceptBi()
        _ = try await peer.recv().readExact(size: 1)
        let read = Task { try await io.readSome(1) }
        owner.cancel()
        do { _ = try await read.value; XCTFail("read must cancel") }
        catch let error as IrohError { XCTAssertEqual(error.kind(), .cancelled) }
        // A sibling stream still sends/receives over this same connection.
        let sibling = try await pair.connection.openBiCancellable(cancel: CancellationHandle())
        try await sibling.send().writeAll(buf: Data([9]))
        let siblingPeer = try await pair.remoteConnection.acceptBi()
        let value = try await siblingPeer.recv().readExact(size: 1)
        XCTAssertEqual(value, Data([9]))
        try await sibling.send().finish(); try await siblingPeer.send().finish()
        var control = Meerkat_V1_PeerControl(); control.challenge.nonce = Data([55])
        let bytes = try control.serializedData()
        try await pair.remoteStream.send().writeAll(buf: PeerControlFraming.prefix(UInt32(bytes.count)) + bytes)
        let result = try await pair.transport.readHandshake()
        XCTAssertEqual(result.challenge.nonce, Data([55]))
    }
}

@MainActor
final class PeerResourceGrantTests: XCTestCase {
    func testGrantFencesRequestIdentityEpochDirectionRangeAndDigest() throws {
        let context = BridgeClient.PeerContext(hostID: "host", epoch: "epoch", generation: 7)
        var request = Meerkat_V1_DesktopPrepareTransfer()
        request.transferID = "transfer"; request.length = 20
        request.image.session.provider = .claude; request.image.session.sessionID = "session"; request.image.imageID = "image"
        var reply = Meerkat_V1_DesktopReply(); reply.id = "request"; reply.identity.hostID = "host"; reply.identity.epoch = "epoch"
        reply.resourcePrepared.session = request.image.session
        reply.resourcePrepared.image.id = "image"; reply.resourcePrepared.image.bytes = 20
        var grant = Meerkat_V1_PeerResourceGrant()
        grant.transferID = "transfer"; grant.requestID = "request"; grant.resourceID = "opaque"
        grant.grant = Data(repeating: 1, count: 32); grant.sha256 = Data(repeating: 2, count: 32)
        grant.epoch = "epoch"; grant.direction = .download; grant.length = 20; grant.totalBytes = 20; grant.expiresUnixMs = 120_000
        reply.resourcePrepared.grant = grant
        XCTAssertEqual(try PeerResources.validatedGrant(reply, request: request, direction: .download, context: context), grant)
        let changes: [(inout Meerkat_V1_DesktopReply) -> Void] = [
            { $0.identity.hostID = "other" }, { $0.identity.epoch = "old" },
            { $0.resourcePrepared.grant.epoch = "old" }, { $0.resourcePrepared.grant.requestID = "other" },
            { $0.resourcePrepared.grant.transferID = "other" }, { $0.resourcePrepared.grant.direction = .upload },
            { $0.resourcePrepared.grant.offset = 1 }, { $0.resourcePrepared.grant.length = 19 },
            { $0.resourcePrepared.grant.totalBytes = 19 }, { $0.resourcePrepared.grant.resourceID = "" },
            { $0.resourcePrepared.grant.sha256 = Data() }, { $0.resourcePrepared.grant.grant = Data() },
            { $0.resourcePrepared.image.id = "other" },
            { $0.resourcePrepared.session.sessionID = "other" }, { $0.resourcePrepared.image.bytes = 19 }
        ]
        for change in changes {
            var bad = reply; change(&bad)
            XCTAssertThrowsError(try PeerResources.validatedGrant(bad, request: request, direction: .download, context: context))
        }
    }
}


extension PeerResourceWireTests {
    func testRejectsGapsTruncationMalformedLengthAndResetAfterTerminal() async throws {
        let bytes = Data(repeating: 6, count: 100)
        var grant = Meerkat_V1_PeerResourceGrant(); grant.direction = .download; grant.length = 100; grant.totalBytes = 100
        grant.sha256 = Data(SHA256.hash(data: bytes))
        var chunk = Meerkat_V1_PeerAttachmentFrame(); chunk.chunk.data = bytes
        var final = Meerkat_V1_PeerAttachmentFrame(); final.result.totalBytes = 100; final.result.sha256 = grant.sha256
        let complete = try wire(chunk) + wire(final)
        var gap = chunk; gap.chunk.offset = 1
        var wrongEnd = final; wrongEnd.result.totalBytes = 99
        for malformed in [try wire(gap) + wire(final), try wire(chunk) + wire(wrongEnd), Data(complete.dropLast()), Data(complete.prefix(7)), Data([0,0,0,0]), Data([0,1,4,1])] {
            do { _ = try await PeerResourceWire.download(io: ScriptedResourceIO(malformed), grant: grant); XCTFail("malformed transfer accepted") } catch {}
        }
        do { _ = try await PeerResourceWire.download(io: ScriptedResourceIO(complete, resetAtEnd: true), grant: grant); XCTFail("reset is not clean FIN") } catch {}
    }
}

extension PeerResourceActualStreamTests {
    func testCancelsActualBackpressuredWriterWithoutClosingControl() async throws {
        let pair = try await PeerTransportTests().loopback()
        defer { pair.close() }
        let watchdog = Task { try? await Task.sleep(for: .seconds(20)); if !Task.isCancelled { pair.close() } }
        defer { watchdog.cancel() }
        let owner = PeerResourceCancellation()
        let stream = try await pair.connection.openBiCancellable(cancel: owner.token)
        try owner.install(stream)
        let io = PeerResourceStream(stream: stream, cancellation: owner)
        try await io.write(Data([1]))
        let peer = try await pair.remoteConnection.acceptBi()
        _ = try await peer.recv().readExact(size: 1)
        let progress = ResourceProgress()
        let writer = Task {
            await progress.start()
            try await io.write(Data(repeating: 9, count: 12 * 1024 * 1024))
            await progress.complete()
        }
        while !(await progress.began) { await Task.yield() }
        var control = Meerkat_V1_PeerControl(); control.challenge.nonce = Data([66])
        let encoded = try control.serializedData()
        try await pair.remoteStream.send().writeAll(buf: PeerControlFraming.prefix(UInt32(encoded.count)) + encoded)
        let response = try await pair.transport.readHandshake()
        XCTAssertEqual(response.challenge.nonce, Data([66]))
        let completed = await progress.completed
        XCTAssertFalse(completed)
        owner.cancel()
        do { try await writer.value; XCTFail("backpressured writer must cancel") }
        catch let error as IrohError { XCTAssertEqual(error.kind(), .cancelled) }
        try await pair.remoteStream.send().writeAll(buf: PeerControlFraming.prefix(UInt32(encoded.count)) + encoded)
        let after = try await pair.transport.readHandshake()
        XCTAssertEqual(after.challenge.nonce, Data([66]))
    }
}

extension PeerResourceActualStreamTests {
    func testSharedSendChunkQuotaRejectsBulkButControlUsesReservedCapacity() async throws {
        let pair = try await PeerTransportTests().loopback()
        defer { pair.close() }
        let owner = PeerResourceCancellation()
        let stream = try await pair.connection.openBiCancellable(cancel: owner.token)
        try owner.install(stream)
        defer { owner.cancel() }
        let held = try pair.transport.sendChunkBudget.reserve(7 * 1024 * 1024, bulk: true)
        let io = PeerResourceStream(stream: stream, cancellation: owner, sendBudget: pair.transport.sendChunkBudget)
        do { try await io.write(Data(repeating: 3, count: 65536)); XCTFail("bulk must not consume reserved control send quota") }
        catch { XCTAssertEqual(error as? BridgeFailure, .host("resource_limit")) }
        var control = Meerkat_V1_PeerControl(); control.challenge.nonce = Data([77])
        try await pair.transport.writeHandshake(control)
        let prefix = try await pair.remoteStream.recv().readExact(size: 4)
        let count = try PeerFraming.decodeLengthPrefix(Array(prefix), limit: 65536)
        let bytes = try await pair.remoteStream.recv().readExact(size: count)
        let message = try Meerkat_V1_PeerControl(serializedBytes: bytes)
        XCTAssertEqual(message.challenge.nonce, Data([77]))
        withExtendedLifetime(held) {}
    }
}

/// Delegates the actual admitted peer encoder, gating only the first typed
/// request after capture. It does not encode/allocate/copy its captured payload.
private final class GatedPeerMessageTransport: PeerMessageTransport, @unchecked Sendable {
    let peer: PeerTransport
    private let lock = NSLock()
    private var gated = false
    private var continuation: CheckedContinuation<Void, Never>?
    private var released = false
    private var firstDrained = false
    var captured: Bool { lock.withLock { gated } }
    var drainedFirst: Bool { lock.withLock { firstDrained } }
    init(_ peer: PeerTransport) { self.peer = peer }
    func release() {
        let waiter = lock.withLock { released = true; defer { continuation = nil }; return continuation }
        waiter?.resume()
    }
    func sendMessage(_ message: ClientMessage) async throws {
        let first = lock.withLock { if gated { return false }; gated = true; return true }
        if first {
            await withCheckedContinuation { continuation in
                let ready = lock.withLock { if released { return true }; self.continuation = continuation; return false }
                if ready { continuation.resume() }
            }
        }
        try await peer.sendMessage(message)
        withExtendedLifetime(message) {}
        if first { lock.withLock { firstDrained = true } }
    }
    func send(_ data: Data) async throws { try await peer.send(data) }
    func receive(timeout: Duration?) async throws -> Data { try await peer.receive(timeout: timeout) }
    func close() { release(); peer.close() }
}

@MainActor
final class PeerControlUploadOwnershipTests: XCTestCase {
    func testCancelledBulkZeroUploadKeepsCapturedChunkChargedUntilWriterDrains() async throws {
        try await abandonedUpload(timeout: false)
    }
    func testTimedOutBulkZeroUploadKeepsCapturedChunkChargedUntilWriterDrains() async throws {
        try await abandonedUpload(timeout: true)
    }
    private func abandonedUpload(timeout: Bool) async throws {
        let pair = try await PeerTransportTests().authenticatedLoopback()
        defer { pair.close() }
        XCTAssertEqual(pair.result.capabilities.maxBulkStreams, 0)
        let transport = GatedPeerMessageTransport(pair.transport)
        defer { transport.release() }
        let bridge = BridgeClient()
        bridge.connect(transport, peer: .init(hostID: pair.host.binding.hostID, epoch: "epoch", generation: 1))
        defer { bridge.disconnect() }
        let baseline = PeerBufferBudget.shared.usedBytes
        let photo = DraftPhoto(data: Data(repeating: 3, count: 65536), mediaType: "image/png")
        let chunkBytes = 32768
        let upload = Task {
            try await PhotoTransfer(send: { try await bridge.send($0, timeout: timeout ? .milliseconds(200) : .seconds(5)) },
                resourceUpload: { try await bridge.uploadPhoto($0, epoch: $1) }).upload(photo, epoch: "epoch", chunk: chunkBytes)
        }
        let captureDeadline = ContinuousClock.now.advanced(by: .seconds(3))
        while !transport.captured, ContinuousClock.now < captureDeadline { await Task.yield() }
        XCTAssertTrue(transport.captured)
        if !timeout { upload.cancel() }
        do { _ = try await upload.value; XCTFail("upload caller must stop") }
        catch {
            if timeout { XCTAssertEqual(error as? BridgeFailure, .timedOut) }
            else { XCTAssertTrue(error is CancellationError) }
        }
        // No encoder admission has run. The suspended writer still owns exactly
        // the allocated source chunk, although PhotoTransfer has unwound.
        XCTAssertEqual(PeerBufferBudget.shared.usedBytes - baseline, chunkBytes)
        let server = Task {
            let captured = try await pair.host.read(pair.stream)
            guard case let .frame(frame) = captured.body else { throw MessageDecodingError() }
            let message = try Meerkat_V1_ClientMessage(serializedBytes: frame.body)
            guard case let .request(request) = message.kind,
                  case let .control(control) = request.kind,
                  case let .attachment(attachment) = control.kind,
                  case let .put(put) = attachment.kind else { throw MessageDecodingError() }
            XCTAssertEqual(put.chunk.count, chunkBytes)
            XCTAssertEqual(put.chunk, photo.data.prefix(chunkBytes))
            let next = try await pair.host.read(pair.stream)
            guard case let .frame(nextFrame) = next.body else { throw MessageDecodingError() }
            let options = try Meerkat_V1_ClientMessage(serializedBytes: nextFrame.body)
            guard case let .request(request) = options.kind else { throw MessageDecodingError() }
            var reply = Meerkat_V1_HostMessage(); reply.reply.id = request.id
            reply.reply.control.options.epoch = "epoch"
            var response = Meerkat_V1_PeerControl(); response.frame.body = try reply.serializedData()
            try await pair.host.write(response, pair.stream)
        }
        transport.release()
        let drainDeadline = ContinuousClock.now.advanced(by: .seconds(3))
        while (!transport.drainedFirst || PeerBufferBudget.shared.usedBytes != baseline), ContinuousClock.now < drainDeadline { await Task.yield() }
        XCTAssertTrue(transport.drainedFirst)
        XCTAssertEqual(PeerBufferBudget.shared.usedBytes, baseline)
        let reader = Task {
            let message = try HostMessage(frame: await pair.transport.receive(timeout: .seconds(3)))
            guard case let .reply(id, result, hostNow) = message else { throw MessageDecodingError() }
            bridge.receive(id: id, result: result, hostNow: hostNow)
        }
        let options = try await loadOptions { try await bridge.send($0, timeout: .seconds(3)) }
        XCTAssertEqual(options.epoch, "epoch")
        try await reader.value; try await server.value
        XCTAssertEqual(PeerBufferBudget.shared.usedBytes, baseline)
    }
}

@MainActor
final class PeerGrantWallClockTests: XCTestCase {
    func testPastDisplayExpiryWithoutClockSampleReachesStreamClaimAndHostFailure() async throws {
        try await reachesClaim(staleOffset: false)
    }
    func testPastDisplayExpiryWithStaleClockOffsetReachesStreamClaimAndHostFailure() async throws {
        try await reachesClaim(staleOffset: true)
    }
    private func reachesClaim(staleOffset: Bool) async throws {
        let pair = try await PeerTransportTests().authenticatedLoopback(bulkStreams: 4)
        defer { pair.close() }
        let bridge = BridgeClient()
        bridge.connect(pair.transport, peer: .init(hostID: pair.host.binding.hostID, epoch: "epoch", generation: 1))
        defer { bridge.disconnect() }
        if staleOffset {
            bridge.receive(id: "old-clock-sample", result: .subscribed(updatesVersion: 1), hostNow: Date().addingTimeInterval(86_400))
            XCTAssertGreaterThan(bridge.hostClockOffset ?? 0, 80_000)
        } else { XCTAssertNil(bridge.hostClockOffset) }
        let progress = ResourceProgress()
        let reader = Task {
            do {
                while true {
                    let frame = try await pair.transport.receiveBuffered(timeout: .seconds(5))
                    switch try HostMessage(frame: frame.data, peerMobile: true) {
                    case let .resourceReply(reply): bridge.receiveResource(reply.reply, generation: 1, lease: frame.lease)
                    case let .reply(id, result, now): bridge.receive(id: id, result: result, hostNow: now, lease: frame.lease)
                    default: break
                    }
                }
            } catch {}
        }
        let server = Task {
            let control = try await pair.host.read(pair.stream)
            guard case let .frame(frame) = control.body else { throw MessageDecodingError() }
            let message = try Meerkat_V1_ClientMessage(serializedBytes: frame.body)
            guard case let .desktopRequest(request) = message.kind,
                  case let .resourceTransfer(resource) = request.operation,
                  case let .prepare(prepare) = resource.operation else { throw MessageDecodingError() }
            var reply = Meerkat_V1_HostMessage()
            reply.desktopReply.id = request.id
            reply.desktopReply.identity.hostID = pair.host.binding.hostID; reply.desktopReply.identity.epoch = "epoch"
            var grant = Meerkat_V1_PeerResourceGrant()
            grant.transferID = prepare.transferID; grant.requestID = request.id; grant.resourceID = "resource"
            grant.grant = Data(repeating: 7, count: 32); grant.sha256 = prepare.upload.sha256
            grant.offset = prepare.offset; grant.length = prepare.length; grant.totalBytes = prepare.upload.totalBytes
            grant.epoch = "epoch"; grant.direction = .upload
            grant.expiresUnixMs = 1 // Display-only value, deliberately behind any client clock.
            reply.desktopReply.resourcePrepared.grant = grant
            var envelope = Meerkat_V1_PeerControl(); envelope.frame.body = try reply.serializedData()
            try await pair.host.write(envelope, pair.stream)
            let stream = try await pair.connection.acceptBi()
            let prefix = try await stream.recv().readExact(size: 4)
            let size = try PeerFraming.decodeLengthPrefix(Array(prefix), limit: 65536)
            let preface = try Meerkat_V1_PeerStreamPreface(serializedBytes: await stream.recv().readExact(size: size))
            XCTAssertEqual(preface.grant, grant.grant)
            XCTAssertEqual(preface.transferID, grant.transferID)
            await progress.start()
            // Peer-authored refusal after actual claim, distinct from local
            // invalid_response. Real Host monotonic expiry is tested in Rust.
            var error = Meerkat_V1_PeerAttachmentFrame(); error.error.code = "grant_expired"
            let bytes = try error.serializedData()
            try await stream.send().writeAll(buf: PeerControlFraming.prefix(UInt32(bytes.count)) + bytes)
            try await stream.send().finish()
            while true {
                let next = try await pair.host.read(pair.stream)
                guard case let .frame(frame) = next.body else { throw MessageDecodingError() }
                let message = try Meerkat_V1_ClientMessage(serializedBytes: frame.body)
                guard case let .request(request) = message.kind else { continue } // Best-effort Cancel can precede options.
                var reply = Meerkat_V1_HostMessage(); reply.reply.id = request.id; reply.reply.control.options.epoch = "epoch"
                var response = Meerkat_V1_PeerControl(); response.frame.body = try reply.serializedData()
                try await pair.host.write(response, pair.stream)
                break
            }
        }
        let failure: BridgeFailure?
        do {
            _ = try await bridge.uploadPhoto(DraftPhoto(data: Data(repeating: 3, count: 256), mediaType: "image/png"), epoch: "epoch")
            XCTFail("peer's grant_expired refusal must propagate"); failure = nil
        } catch { failure = error as? BridgeFailure; XCTAssertEqual(failure, .host("grant_expired")) }
        guard failure == .host("grant_expired") else {
            pair.close(); _ = try? await server.value; await reader.value; return
        }
        let reached = await progress.began
        XCTAssertTrue(reached)
        let options = try await loadOptions { try await bridge.send($0, timeout: .seconds(3)) }
        XCTAssertEqual(options.epoch, "epoch")
        try await server.value
        pair.close(); await reader.value
    }
}
