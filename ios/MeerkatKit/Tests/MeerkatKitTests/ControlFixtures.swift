import Foundation
import CryptoKit
@testable import MeerkatKit

/// Control replies in protobuf: `options` and photo uploads.
enum ControlFixture {
    /// An `options` reply: `projects` as (id, name, git), `agents` as (id, name), each Agent's models
    /// from `models` (unset, still being read, when it has no entry), and photo limits when given.
    static func options(epoch: String = "e", projects: [(String, String, Bool)] = [], agents: [(String, String)] = [],
                        models: [String: [Meerkat_V1_ModelOption]] = [:],
                        attachments: Meerkat_V1_AttachmentCapabilities? = nil) -> Meerkat_V1_OptionsResult {
        var options = Meerkat_V1_OptionsResult()
        options.epoch = epoch
        options.projects = projects.map { id, name, git in
            var project = Meerkat_V1_ComposerProject()
            project.id = id; project.name = name; project.git = git
            return project
        }
        options.agents = agents.map { id, name in
            var agent = Meerkat_V1_Agent()
            agent.provider = Meerkat_V1_Provider(wire: id) ?? .unspecified; agent.name = name
            if let items = models[id] { agent.models.items = items }
            return agent
        }
        if let attachments { options.attachments = attachments }
        return options
    }
    /// Photo limits: bytes per chunk, per photo and per message.
    static func caps(chunk: UInt64 = 262_144, image: UInt64 = 512_000, message: UInt64 = 512_000) -> Meerkat_V1_AttachmentCapabilities {
        var caps = Meerkat_V1_AttachmentCapabilities()
        caps.version = 1; caps.mediaTypes = ["image/jpeg", "image/png"]
        caps.chunkBytes = chunk; caps.maxImageBytes = image; caps.maxMessageBytes = message; caps.maxCount = 4
        return caps
    }
    static func model(_ id: String, _ name: String = "", description: String = "", efforts: [String] = [],
                      isDefault: Bool = false) -> Meerkat_V1_ModelOption {
        var option = Meerkat_V1_ModelOption()
        option.id = id; option.name = name; option.description_p = description
        option.efforts = efforts; option.default = isDefault
        return option
    }
    /// What the Host says of `data`, a JPEG it checked, as `id`.
    static func photo(_ data: Data, id: String = "image-1") -> Meerkat_V1_Photo {
        var photo = Meerkat_V1_Photo()
        photo.id = id; photo.mediaType = "image/jpeg"; photo.bytes = UInt64(data.count)
        photo.sha256 = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
        photo.width = 100; photo.height = 100
        return photo
    }
    /// A put's reply: `next` bytes held, and the photo once they are all of `data`.
    static func put(_ data: Data, next: Int, id: String = "image-1") -> Meerkat_V1_ControlReply.OneOf_Kind {
        var put = Meerkat_V1_AttachmentResult.Put()
        put.attachmentID = id; put.nextOffset = UInt64(next); put.complete = next == data.count
        if put.complete { put.attachment = photo(data, id: id) }
        var result = Meerkat_V1_AttachmentResult()
        result.kind = .put(put)
        return .attachment(result)
    }
}

/// A `send` that answers each control request with `answer`; anything else is unsupported.
func controlSend(
    _ answer: @escaping @MainActor (Meerkat_V1_ControlRequest.OneOf_Kind) async throws -> Meerkat_V1_ControlReply.OneOf_Kind
) -> BridgeSendHandler {
    { kind in
        guard case let .control(request) = kind, let read = request.kind else { throw BridgeFailure.host("unsupported") }
        var reply = Meerkat_V1_ControlReply()
        reply.kind = try await answer(read)
        return .control(reply)
    }
}

/// A `send` that answers `options` with `options`; anything else is unsupported.
func optionsSend(_ options: @escaping @MainActor () async throws -> Meerkat_V1_OptionsResult) -> BridgeSendHandler {
    controlSend { kind in
        guard case .options = kind else { throw BridgeFailure.host("unsupported") }
        return .options(try await options())
    }
}

extension Meerkat_V1_ControlRequest.OneOf_Kind {
    /// The photo chunk this request puts, if it is a put.
    var put: Meerkat_V1_AttachmentRequest.Put? {
        guard case let .attachment(request) = self, case let .put(put)? = request.kind else { return nil }
        return put
    }
}
