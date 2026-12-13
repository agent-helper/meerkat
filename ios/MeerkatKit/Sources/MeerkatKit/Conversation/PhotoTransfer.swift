import Foundation
import CryptoKit

public struct DraftPhoto: Identifiable, Codable, Equatable, Sendable {
    public let id: String
    public let data: Data
    public let mediaType: String
    public init(data: Data, mediaType: String) {
        id = UUID().uuidString; self.data = data; self.mediaType = mediaType
    }
    public var sha256: String { Self.hash(data) }
    static func hash(_ data: Data) -> String { SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined() }
}

public struct PhotoAttachment: Identifiable, Equatable, Sendable {
    public let id: String
    public let mediaType: String
    public let bytes: Int
    public let sha256: String
    public let width: Int
    public let height: Int
    init?(_ photo: Meerkat_V1_Photo) {
        let hash = photo.sha256, width = UInt64(photo.width), height = UInt64(photo.height)
        guard !photo.id.isEmpty, ["image/jpeg", "image/png"].contains(photo.mediaType),
              photo.bytes > 0, let bytes = Int(exactly: photo.bytes),
              hash.count == 64, hash.allSatisfy({ "0123456789abcdef".contains($0) }),
              (1...8192).contains(width), (1...8192).contains(height), width * height <= 16_000_000 else { return nil }
        id = photo.id; mediaType = photo.mediaType; self.bytes = bytes; sha256 = hash
        self.width = Int(width); self.height = Int(height)
    }
}

/// What a Host takes in one photo and in all of one message's photos, and in each uploaded chunk
/// (`options` → `attachments`).
struct PhotoLimits: Equatable {
    let image: Int
    let message: Int
    let chunk: Int
    /// Nil when the Host advertises no usable limits.
    init?(_ caps: Meerkat_V1_AttachmentCapabilities) {
        guard let chunk = Int(exactly: caps.chunkBytes), chunk > 0,
              let image = Int(exactly: caps.maxImageBytes), image > 0,
              let message = Int(exactly: caps.maxMessageBytes), message > 0 else { return nil }
        self.image = image; self.message = message; self.chunk = chunk
    }
    /// What `options` advertise; nil when they take no photos.
    init?(_ options: Meerkat_V1_OptionsResult) {
        guard options.hasAttachments else { return nil }
        self.init(options.attachments)
    }
    /// Bytes each of `count` more photos may take beside `photos`: the limit for one photo, and an
    /// even share of what the message has left.
    func budget(adding count: Int, to photos: [DraftPhoto]) -> Int {
        guard count > 0 else { return 0 }
        let left = message - photos.reduce(0) { $0 + $1.data.count }
        return max(0, min(image, left / count))
    }
    func fits(_ photos: [DraftPhoto]) -> Bool {
        photos.count <= 4 && photos.allSatisfy { $0.data.count <= image }
            && photos.reduce(0, { $0 + $1.data.count }) <= message
    }
}

/// A protobuf control request and its result. A `failure` throws ``BridgeFailure/host(_:)`` with
/// its code, as a refusal does; a result this app doesn't know is `invalid_response`.
func sendControl(_ send: BridgeSendHandler, _ kind: Meerkat_V1_ControlRequest.OneOf_Kind) async throws -> Meerkat_V1_ControlReply.OneOf_Kind {
    var request = Meerkat_V1_ControlRequest()
    request.kind = kind
    guard case let .control(reply) = try await send(.control(request)), let result = reply.kind else {
        throw BridgeFailure.host("invalid_response")
    }
    if case let .failure(failure) = result { throw BridgeFailure.host(failure.code) }
    return result
}

/// The Host's `options`.
func loadOptions(_ send: BridgeSendHandler) async throws -> Meerkat_V1_OptionsResult {
    guard case let .options(options) = try await sendControl(send, .options(Meerkat_V1_Options())) else {
        throw BridgeFailure.host("invalid_response")
    }
    return options
}

@MainActor final class PhotoTransfer {
    typealias ResourceUpload = @MainActor (DraftPhoto, String) async throws -> PhotoAttachment?
    private let send: BridgeSendHandler
    private let resourceUpload: ResourceUpload?
    init(send: @escaping BridgeSendHandler, resourceUpload: ResourceUpload? = nil) { self.send = send; self.resourceUpload = resourceUpload }
    private func put(_ put: Meerkat_V1_AttachmentRequest.Put, epoch: String) async throws -> Meerkat_V1_AttachmentResult.Put {
        var request = Meerkat_V1_AttachmentRequest()
        request.epoch = epoch
        request.kind = .put(put)
        guard case let .attachment(result) = try await sendControl(send, .attachment(request)),
              case let .put(reply)? = result.kind else { throw BridgeFailure.host("invalid_response") }
        return reply
    }
    /// Sends `photo` in `chunk`-byte pieces of its raw bytes, as the Host's `options` advertise.
    func upload(_ photo: DraftPhoto, epoch: String, chunk: Int) async throws -> PhotoAttachment {
        if let attachment = try await resourceUpload?(photo, epoch) { return attachment }
        guard !photo.data.isEmpty, chunk > 0 else { throw BridgeFailure.host("invalid_image") }
        let total = UInt64(photo.data.count)
        var offset = 0
        // Restarting from zero intentionally replays identical chunks using the same upload ID.
        // Host retains each chunk's receipt, including the final chunk, after a lost reply.
        while offset < photo.data.count {
            try Task.checkCancellation()
            let end = min(offset + chunk, photo.data.count)
            // The chunk's Data owns its reservation through any deferred writer,
            // including after this caller is cancelled or its request times out.
            let source = try PeerOwnedBuffer(count: end - offset, bulk: false)
            try source.append(photo.data, range: offset..<end)
            var piece = Meerkat_V1_AttachmentRequest.Put()
            piece.uploadID = photo.id; piece.mediaType = photo.mediaType; piece.bytes = total
            piece.sha256 = photo.sha256; piece.offset = UInt64(offset)
            piece.chunk = try source.finish()
            let result = try await put(piece, epoch: epoch)
            let next = result.nextOffset
            guard next >= UInt64(end), next <= total, result.complete == (next == total) else {
                throw BridgeFailure.host("invalid_response")
            }
            offset = Int(next)
            if offset == photo.data.count {
                guard result.hasAttachment, let attachment = PhotoAttachment(result.attachment),
                      attachment.sha256 == photo.sha256, attachment.bytes == photo.data.count,
                      attachment.mediaType == photo.mediaType, result.attachmentID == attachment.id else {
                    throw BridgeFailure.host("invalid_response")
                }
                return attachment
            }
        }
        throw BridgeFailure.host("invalid_response")
    }
}
