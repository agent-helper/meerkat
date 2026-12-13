import Foundation
import CryptoKit
import SwiftProtobuf
import MeerkatIroh

protocol PeerResourceIO: Sendable {
    func readExact(_ count: Int) async throws -> Data
    func readSome(_ count: Int) async throws -> Data
    func write(_ data: Data) async throws
    func finish() async throws
}

/// One token/stream owner per transfer. Cancellation never touches control or a
/// sibling transfer. A stream arriving after cancellation is stopped/reset too.
final class PeerResourceCancellation: @unchecked Sendable {
    let token = CancellationHandle()
    private let lock = NSLock()
    private var stream: BiStream?
    private var cancelled = false
    func install(_ stream: BiStream) throws {
        let stopped = lock.withLock { if cancelled { return true }; self.stream = stream; return false }
        if stopped { Self.stop(stream); throw CancellationError() }
    }
    func cancel() {
        let stream = lock.withLock { cancelled = true; defer { self.stream = nil }; return self.stream }
        token.cancel()
        if let stream { Self.stop(stream) }
    }
    private static func stop(_ stream: BiStream) {
        Task { try? await stream.send().reset(errorCode: 1); try? await stream.recv().stop(errorCode: 1) }
    }
}

struct PeerResourceStream: PeerResourceIO {
    let stream: BiStream
    let cancellation: PeerResourceCancellation
    let sendBudget: PeerBufferBudget
    init(stream: BiStream, cancellation: PeerResourceCancellation, sendBudget: PeerBufferBudget = PeerBufferBudget(limit: 8 * 1024 * 1024, controlReserve: 1024 * 1024)) {
        self.stream = stream; self.cancellation = cancellation; self.sendBudget = sendBudget
    }
    func readExact(_ count: Int) async throws -> Data {
        var data = Data(); data.reserveCapacity(count)
        while data.count < count {
            let chunk = try await stream.recv().readCancellable(sizeLimit: UInt32(min(65536, count - data.count)), cancel: cancellation.token)
            guard !chunk.isEmpty else { throw TransportError.closed }
            data.append(chunk)
        }
        return data
    }
    func readSome(_ count: Int) async throws -> Data {
        try await stream.recv().readCancellable(sizeLimit: UInt32(count), cancel: cancellation.token)
    }
    func write(_ data: Data) async throws {
        var offset = 0
        while offset < data.count {
            let end = min(data.count, offset + 65536)
            let sendPermit = try sendBudget.reserve(end - offset, bulk: true)
            defer { withExtendedLifetime(sendPermit) {} }
            try await stream.send().writeAllCancellable(buf: data.subdata(in: offset..<end), cancel: cancellation.token)
            offset = end
        }
    }
    func finish() async throws { try await stream.send().finish() }
}

/// Byte protocol shared by the real stream and deterministic malformed-stream
/// tests. The receive lease lives through protobuf decode and chunk consumption.
enum PeerResourceWire {
    struct Frame {
        let value: Meerkat_V1_PeerAttachmentFrame
        let lease: PeerBufferBudget.Lease
        let receiveLease: PeerBufferBudget.Lease?
    }
    static func send<M: Message>(_ message: M, io: any PeerResourceIO) async throws {
        let bound = try PeerEncodingBound.size(message)
        guard bound <= 65536 + 1024 else { throw BridgeFailure.host("invalid_response") }
        let lease = try PeerBufferBudget.shared.reserve(bound * 3 + 4, bulk: true)
        defer { withExtendedLifetime(lease) {} }
        let data = try message.serializedData()
        try await io.write(PeerControlFraming.prefix(UInt32(data.count)))
        try await io.write(data)
    }
    static func read(_ io: any PeerResourceIO, budget: PeerBufferBudget? = nil) async throws -> Frame {
        let prefix = try await io.readExact(4)
        let size = Int(try PeerFraming.decodeLengthPrefix(Array(prefix), limit: 65536 + 1024))
        let receiveLease = try budget?.reserve(size * 3 + 65536, bulk: true)
        let lease = try PeerBufferBudget.shared.reserve(size * 3 + 65536, bulk: true)
        let data = try await io.readExact(size)
        var options = BinaryDecodingOptions(); options.discardUnknownFields = true
        let value = try Meerkat_V1_PeerAttachmentFrame(serializedBytes: data, options: options)
        if case let .error(error) = value.body { throw BridgeFailure.host(error.code) }
        return Frame(value: value, lease: lease, receiveLease: receiveLease)
    }
    static func preface(_ grant: Meerkat_V1_PeerResourceGrant, io: any PeerResourceIO) async throws {
        var preface = Meerkat_V1_PeerStreamPreface()
        preface.version = 1; preface.kind = .attachment
        preface.transferID = grant.transferID; preface.grant = grant.grant
        preface.resourceID = grant.resourceID; preface.offset = grant.offset; preface.length = grant.length
        preface.direction = grant.direction; preface.epoch = grant.epoch
        try await send(preface, io: io)
    }
    static func terminal(_ frame: Frame, grant: Meerkat_V1_PeerResourceGrant) throws -> Meerkat_V1_PeerAttachmentResult {
        guard case let .result(result) = frame.value.body,
              result.totalBytes == grant.length, result.sha256 == grant.sha256 else { throw BridgeFailure.host("invalid_response") }
        return result
    }
    static func download(io: any PeerResourceIO, grant: Meerkat_V1_PeerResourceGrant, budget: PeerBufferBudget? = nil) async throws -> Data {
        guard grant.direction == .download, grant.length > 0, grant.length <= UInt64(PeerFraming.maxFrameBytes),
              grant.offset <= grant.totalBytes, grant.length <= grant.totalBytes - grant.offset else { throw BridgeFailure.host("invalid_response") }
        // Destination is charged globally before allocation and remains charged in
        // the Data returned to ImageLoader/cache. Transient frames are separate.
        let output = try PeerOwnedBuffer(count: Int(grant.length))
        var next = grant.offset
        var digest = SHA256()
        try await preface(grant, io: io)
        try await io.finish()
        while next < grant.offset + grant.length {
            try Task.checkCancellation()
            let frame = try await read(io, budget: budget)
            defer { withExtendedLifetime(frame) {} }
            guard case let .chunk(chunk) = frame.value.body,
                  chunk.offset == next, !chunk.data.isEmpty, chunk.data.count <= 65536,
                  UInt64(chunk.data.count) <= grant.offset + grant.length - next else { throw BridgeFailure.host("invalid_offset") }
            try output.append(chunk.data); digest.update(data: chunk.data)
            next += UInt64(chunk.data.count)
        }
        let frame = try await read(io, budget: budget)
        _ = try terminal(frame, grant: grant)
        guard Data(digest.finalize()) == grant.sha256,
              try await io.readSome(1).isEmpty else { throw BridgeFailure.host("attachment_checksum") }
        withExtendedLifetime(frame) {}
        return try output.finish()
    }
    static func upload(io: any PeerResourceIO, grant: Meerkat_V1_PeerResourceGrant, photo: DraftPhoto, budget: PeerBufferBudget? = nil) async throws -> PhotoAttachment {
        guard grant.offset <= UInt64(photo.data.count), grant.length <= UInt64(photo.data.count) - grant.offset else { throw BridgeFailure.host("invalid_response") }
        let end = grant.offset + grant.length
        guard grant.direction == .upload, grant.totalBytes == UInt64(photo.data.count), end == grant.totalBytes,
              grant.sha256 == Data(SHA256.hash(data: photo.data)) else { throw BridgeFailure.host("invalid_response") }
        try await preface(grant, io: io)
        var next = grant.offset
        while next < end {
            try Task.checkCancellation()
            let count = min(65536, Int(end - next))
            // Permit precedes subdata allocation and outlives encoding/backpressure.
            let lease = try PeerBufferBudget.shared.reserve(count, bulk: true)
            var frame = Meerkat_V1_PeerAttachmentFrame()
            frame.chunk.offset = next
            frame.chunk.data = photo.data.subdata(in: Int(next)..<Int(next)+count)
            try await send(frame, io: io)
            let ack = try await read(io, budget: budget)
            guard case let .ack(value) = ack.value.body, value.nextOffset == next + UInt64(count) else { throw BridgeFailure.host("invalid_offset") }
            withExtendedLifetime((lease, ack)) {}
            next += UInt64(count)
        }
        try await io.finish()
        let frame = try await read(io, budget: budget)
        let result = try terminal(frame, grant: grant)
        guard result.hasUpload, result.upload.hasPhoto,
              let attachment = PhotoAttachment(result.upload.photo),
              attachment.id == result.upload.attachmentID, attachment.bytes == photo.data.count,
              attachment.sha256 == photo.sha256, attachment.mediaType == photo.mediaType,
              result.upload.nextOffset == grant.totalBytes,
              try await io.readSome(1).isEmpty else { throw BridgeFailure.host("invalid_response") }
        withExtendedLifetime(frame) {}
        return attachment
    }
}

@MainActor
final class PeerResources {
    private unowned let bridge: BridgeClient
    private let transport: PeerTransport
    private let context: BridgeClient.PeerContext
    private var active: [UUID: PeerResourceCancellation] = [:]
    private var waiting: [(UUID, CheckedContinuation<Void, Error>)] = []
    private var closed = false
    private let streamLimit: Int
    private let receiveBudget = PeerBufferBudget(limit: 8 * 1024 * 1024, controlReserve: 0)
    // Covers bounded grant/hash/request metadata, not arbitrary payloads.
    private let metadataLease: PeerBufferBudget.Lease
    init(bridge: BridgeClient, transport: PeerTransport, context: BridgeClient.PeerContext, maxStreams: UInt32) throws {
        guard (1...4).contains(maxStreams) else { throw BridgeFailure.host("resource_limit") }
        streamLimit = Int(maxStreams)
        self.bridge = bridge; self.transport = transport; self.context = context
        metadataLease = try PeerBufferBudget.shared.reserve(256 * 1024, bulk: true)
    }
    func close() {
        closed = true
        for owner in active.values { owner.cancel() }
        for (_, continuation) in waiting { continuation.resume(throwing: BridgeFailure.disconnected) }
        waiting.removeAll()
    }
    private func acquire(_ id: UUID, owner: PeerResourceCancellation) async throws {
        try Task.checkCancellation()
        guard !closed else { throw BridgeFailure.disconnected }
        if active.count < streamLimit { active[id] = owner; return }
        guard waiting.count < 32 else { throw BridgeFailure.host("resource_limit") }
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { waiting.append((id, $0)) }
            try Task.checkCancellation()
            guard !closed else { throw BridgeFailure.disconnected }
            active[id] = owner
        } onCancel: { Task { @MainActor [weak self] in self?.cancelWaiter(id) } }
    }
    private func cancelWaiter(_ id: UUID) {
        if let index = waiting.firstIndex(where: { $0.0 == id }) { waiting.remove(at: index).1.resume(throwing: CancellationError()) }
    }
    private func release(_ id: UUID) {
        guard active.removeValue(forKey: id) != nil else { return }
        if !closed, !waiting.isEmpty {
            let (next, continuation) = waiting.removeFirst()
            // Reserve the slot before resuming its waiter. A new caller cannot steal it.
            active[next] = PeerResourceCancellation()
            continuation.resume()
        }
    }
    private func transfer<T>(_ operation: (PeerResourceCancellation) async throws -> T) async throws -> T {
        let id = UUID(), owner = PeerResourceCancellation()
        do { try await acquire(id, owner: owner) }
        catch { release(id); throw error }
        defer { release(id) }
        guard !closed else { throw BridgeFailure.disconnected }
        let deadline = Task { try? await Task.sleep(for: .seconds(60)); if !Task.isCancelled { owner.cancel() } }
        defer { deadline.cancel() }
        return try await withTaskCancellationHandler {
            do { return try await operation(owner) }
            catch { owner.cancel(); if Task.isCancelled { throw CancellationError() }; throw error }
        } onCancel: { owner.cancel() }
    }
    private func validate(_ reply: Meerkat_V1_DesktopReply, request: Meerkat_V1_DesktopPrepareTransfer,
                          direction: Meerkat_V1_PeerTransferDirection) throws -> Meerkat_V1_PeerResourceGrant {
        try Self.validatedGrant(reply, request: request, direction: direction, context: context)
    }
    static func validatedGrant(_ reply: Meerkat_V1_DesktopReply, request: Meerkat_V1_DesktopPrepareTransfer,
                               direction: Meerkat_V1_PeerTransferDirection, context: BridgeClient.PeerContext) throws -> Meerkat_V1_PeerResourceGrant {
        guard reply.hasIdentity, reply.identity.hostID == context.hostID, reply.identity.epoch == context.epoch,
              request.offset <= UInt64.max - request.length,
              case let .resourcePrepared(prepared) = reply.result, prepared.hasGrant else { throw BridgeFailure.host("invalid_response") }
        let grant = prepared.grant
        // expiresUnixMs is display-only. The Host enforces its monotonic grant
        // deadline at claim/stream use; this owner retains its local 60s deadline.
        guard grant.grant.count == 32, grant.sha256.count == 32, !grant.resourceID.isEmpty,
              grant.transferID == request.transferID, grant.requestID == reply.id,
              grant.epoch == context.epoch, grant.direction == direction,
              grant.length > 0, grant.offset <= grant.totalBytes, grant.length <= grant.totalBytes - grant.offset else { throw BridgeFailure.host("invalid_response") }
        if direction == .download {
            guard grant.offset == request.offset, grant.length == request.length,
                  prepared.hasSession, prepared.session == request.image.session,
                  prepared.hasImage, prepared.image.id == request.image.imageID,
                  prepared.image.bytes == grant.totalBytes, !prepared.image.unavailable else { throw BridgeFailure.host("invalid_response") }
        } else {
            guard grant.offset >= request.offset, grant.totalBytes == request.upload.totalBytes,
                  grant.offset + grant.length == request.offset + request.length,
                  grant.sha256 == request.upload.sha256 else { throw BridgeFailure.host("invalid_response") }
        }
        return grant
    }
    func upload(_ photo: DraftPhoto, epoch: String) async throws -> PhotoAttachment {
        guard epoch == context.epoch, !photo.data.isEmpty else { throw BridgeFailure.host("host_restarted") }
        return try await transfer { owner in
            var request = Meerkat_V1_DesktopPrepareTransfer()
            request.transferID = UUID().uuidString; request.length = UInt64(photo.data.count)
            request.upload.uploadID = photo.id; request.upload.mediaType = photo.mediaType
            request.upload.totalBytes = request.length; request.upload.sha256 = Data(SHA256.hash(data: photo.data))
            do {
                let response = try await bridge.prepareResource(request, context: context)
                defer { withExtendedLifetime(response) {} }
                let reply = response.reply
                if case let .attachmentUpload(upload) = reply.result, upload.hasPhoto, let attachment = PhotoAttachment(upload.photo) {
                    guard upload.nextOffset == request.length, attachment.id == upload.attachmentID,
                          attachment.bytes == photo.data.count, attachment.sha256 == photo.sha256,
                          attachment.mediaType == photo.mediaType else { throw BridgeFailure.host("invalid_response") }
                    return attachment
                }
                let grant = try validate(reply, request: request, direction: .upload)
                try Task.checkCancellation()
                let io = try await transport.openResource(owner)
                return try await PeerResourceWire.upload(io: io, grant: grant, photo: photo, budget: receiveBudget)
            } catch { bridge.cancelResource(request.transferID, context: context); throw error }
        }
    }
    func download(_ image: ConversationImage) async throws -> Data {
        guard let bytes = image.bytes, bytes > 0, bytes <= Int(PeerFraming.maxFrameBytes),
              let provider = Meerkat_V1_Provider(wire: image.provider) else { throw BridgeFailure.host("invalid_response") }
        return try await transfer { owner in
            var request = Meerkat_V1_DesktopPrepareTransfer()
            request.transferID = UUID().uuidString; request.length = UInt64(bytes)
            request.image.session.provider = provider; request.image.session.sessionID = image.sessionID
            request.image.imageID = image.id
            do {
                let response = try await bridge.prepareResource(request, context: context)
                defer { withExtendedLifetime(response) {} }
                let reply = response.reply
                let grant = try validate(reply, request: request, direction: .download)
                guard grant.totalBytes == request.length else { throw BridgeFailure.host("invalid_response") }
                try Task.checkCancellation()
                let io = try await transport.openResource(owner)
                return try await PeerResourceWire.download(io: io, grant: grant, budget: receiveBudget)
            } catch { bridge.cancelResource(request.transferID, context: context); throw error }
        }
    }
}
