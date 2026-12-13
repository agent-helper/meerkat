import Foundation

/// An image on a history message, as the Host describes it. `mediaType`, `bytes`, `width`
/// and `height` describe the original; an image the Host could not keep is `unavailable`.
public struct ConversationImage: Equatable, Sendable, Identifiable {
    public let id: String
    public let provider: String
    public let sessionID: String
    public let messageIndex: UInt64
    public let mediaType: String?
    public let bytes: Int?
    public let width: Int?
    public let height: Int?
    public let unavailable: Bool

    /// The images message `index` carries, in order; entries without an `id` are skipped.
    static func list(_ message: Meerkat_V1_Message, index: UInt64, provider: String, sessionID: String) -> [ConversationImage] {
        message.images.compactMap { image in
            guard !image.id.isEmpty else { return nil }
            let shown = !image.unavailable
            return ConversationImage(
                id: image.id, provider: provider, sessionID: sessionID, messageIndex: index,
                mediaType: shown ? image.mediaType : nil,
                bytes: shown ? Int(exactly: image.bytes) : nil,
                width: shown ? Int(image.width) : nil,
                height: shown ? Int(image.height) : nil,
                unavailable: image.unavailable)
        }
    }
}

public enum ConversationImageVariant: String, Sendable {
    case thumbnail, original

    var wire: Meerkat_V1_ImageVariant {
        switch self {
        case .thumbnail: .thumbnail
        case .original: .original
        }
    }
}

/// Reads a history image from the Host chunk by chunk, keeping what it has read.
@MainActor public final class ConversationImageLoader {
    private let send: BridgeSendHandler
    private var sourceFilter: SessionSourceFilter = []
    private final class CachedImage { let data: Data; init(_ data: Data) { self.data = data } }
    private let cache = NSCache<NSString, CachedImage>()
    private var resourceRead: (@MainActor (ConversationImage, ConversationImageVariant) async throws -> Data?)?
    /// One read per image and variant at a time; recreated rows await the same task instead of fetching again.
    private var inFlight: [NSString: Task<Data, Error>] = [:]
    /// Images the Host no longer had, whose messages were read again once already.
    private var reportedMissing: Set<String> = []

    public convenience init(bridge: BridgeClient) {
        self.init(send: { try await bridge.send($0) })
        resourceRead = { try await bridge.downloadImage($0, variant: $1) }
    }

    init(send: @escaping BridgeSendHandler) {
        self.send = send
        cache.totalCostLimit = 64 * 1024 * 1024
    }

    public func setSourceFilter(_ filter: SessionSourceFilter) {
        guard sourceFilter != filter else { return }
        sourceFilter = filter
        for task in inFlight.values { task.cancel() }
        inFlight.removeAll()
        cache.removeAllObjects()
        reportedMissing.removeAll()
    }

    /// The bytes of `image`'s `variant`. When the Host no longer has the image (`image_not_found`: the
    /// message's images changed since its row was read), `stale` runs, once per image, so that whoever
    /// shows the message reads it again and its row gets the image's current id; the error is still thrown.
    public func load(_ image: ConversationImage, variant: ConversationImageVariant,
                     stale: (@MainActor () -> Void)? = nil) async throws -> Data {
        do { return try await cached(image, variant: variant) } catch let failure as BridgeFailure where failure == .host("image_not_found") {
            if let stale, reportedMissing.insert("\(image.provider)|\(image.sessionID)|\(image.id)").inserted { stale() }
            throw failure
        }
    }

    private func cached(_ image: ConversationImage, variant: ConversationImageVariant) async throws -> Data {
        if image.unavailable { throw BridgeFailure.host("image_unavailable") }
        let filter = sourceFilter
        let key = "\(filter.rawValue)|\(image.id)|\(variant.rawValue)" as NSString
        if let hit = cache.object(forKey: key) { return hit.data }
        if let running = inFlight[key], !running.isCancelled { return try await running.value }
        let task = Task { [self] in
            defer { if !Task.isCancelled { inFlight[key] = nil } }
            let data = try await read(image, variant: variant, sourceFilter: filter)
            try Task.checkCancellation()
            cache.setObject(CachedImage(data), forKey: key, cost: data.count)
            return data
        }
        inFlight[key] = task
        return try await task.value
    }

    private func read(_ image: ConversationImage, variant: ConversationImageVariant,
                      sourceFilter: SessionSourceFilter) async throws -> Data {
        if let data = try await resourceRead?(image, variant) { return data }
        guard let provider = Meerkat_V1_Provider(wire: image.provider) else { throw BridgeFailure.host("invalid") }
        var output: PeerOwnedBuffer?
        var offset = 0
        var total: Int?
        var mediaType: String?
        repeat {
            try Task.checkCancellation()
            var read = Meerkat_V1_ImageRequest()
            read.provider = provider; read.sessionID = image.sessionID
            read.index = image.messageIndex; read.imageID = image.id
            read.variant = variant.wire; read.offset = UInt64(offset)
            guard case let .image(reply) = try await readCatalog(send, .image(read), sourceFilter: sourceFilter) else {
                throw BridgeFailure.host("invalid_response")
            }
            let chunk = reply.data
            guard reply.imageID == image.id, reply.variant == variant.wire,
                  reply.offset == UInt64(offset),
                  let bytes = Int(exactly: reply.bytes), bytes > 0,
                  total == nil || total == bytes,
                  variant == .thumbnail || image.bytes == nil || image.bytes == bytes,
                  !reply.mediaType.isEmpty, mediaType == nil || mediaType == reply.mediaType,
                  !chunk.isEmpty, offset + chunk.count <= bytes,
                  reply.nextOffset == UInt64(offset + chunk.count),
                  reply.complete == (offset + chunk.count == bytes) else {
                throw BridgeFailure.host("invalid_response")
            }
            let type = reply.mediaType
            total = bytes; mediaType = type
            if output == nil { output = try PeerOwnedBuffer(count: bytes, bulk: false) }
            try output?.append(chunk)
            offset += chunk.count
        } while offset < total!
        guard let output else { throw BridgeFailure.host("invalid_response") }
        return try output.finish()
    }
}
