import Foundation
import SwiftProtobuf
@testable import MeerkatKit

/// Catalog fixtures in protobuf JSON: field names as `catalog.proto` writes them, enums by
/// name (`PROVIDER_CODEX`, `SESSION_KIND_HISTORY`).
enum CatalogFixture {
    static func sessions(_ json: String) throws -> Meerkat_V1_CatalogReply.OneOf_Kind {
        .sessions(try Meerkat_V1_SessionsResult(jsonString: json))
    }
    static func projects(_ json: String) throws -> Meerkat_V1_CatalogReply.OneOf_Kind {
        .projects(try Meerkat_V1_ProjectsResult(jsonString: json))
    }
    static func projectSessions(_ json: String) throws -> Meerkat_V1_CatalogReply.OneOf_Kind {
        .projectSessions(try Meerkat_V1_ProjectSessionsResult(jsonString: json))
    }
    static func project(_ json: String) throws -> Meerkat_V1_Project { try Meerkat_V1_Project(jsonString: json) }
    static func session(_ json: String) throws -> Meerkat_V1_Session { try Meerkat_V1_Session(jsonString: json) }
    static func detail(_ json: String) throws -> Meerkat_V1_DetailResult { try Meerkat_V1_DetailResult(jsonString: json) }
    static func item(_ json: String) throws -> Meerkat_V1_Item { try Meerkat_V1_Item(jsonString: json) }
    static func message(_ json: String) throws -> Meerkat_V1_Message { try Meerkat_V1_Message(jsonString: json) }
    /// A message item: `index`, `role` (`user` or `assistant`), `text`, tagged `v`.
    static func message(_ index: UInt64, _ role: String, _ text: String, v: String = "") -> Meerkat_V1_Item {
        var message = Meerkat_V1_Message()
        message.role = role == "user" ? .user : .assistant
        message.text = text
        var item = Meerkat_V1_Item()
        item.index = index; item.v = v; item.kind = .message(message)
        return item
    }
}

/// A `send` that answers each detail read with `answer`; anything else is unsupported.
func detailSend(
    _ answer: @escaping @MainActor (Meerkat_V1_DetailRequest) async throws -> Meerkat_V1_DetailResult
) -> BridgeSendHandler {
    catalogSend { read in
        guard case let .detail(request) = read else { throw BridgeFailure.host("unsupported") }
        return .detail(try await answer(request))
    }
}

/// A `send` that answers each catalog list read with `answer`; anything else is unsupported.
func catalogSend(
    _ answer: @escaping @MainActor (Meerkat_V1_CatalogRequest.OneOf_Kind) async throws -> Meerkat_V1_CatalogReply.OneOf_Kind
) -> BridgeSendHandler {
    { kind in
        guard case let .catalog(request) = kind, let read = request.kind else { throw BridgeFailure.host("unsupported") }
        var reply = Meerkat_V1_CatalogReply()
        reply.kind = try await answer(read)
        return .catalog(reply)
    }
}

extension Meerkat_V1_CatalogRequest.OneOf_Kind {
    /// The read's offset, whatever its kind.
    var offset: UInt64 {
        switch self {
        case let .projects(r): r.offset
        case let .projectSessions(r): r.offset
        case let .sessions(r): r.offset
        case .detail: 0
        case let .image(r): r.offset
        }
    }
    /// The kind's name as `/v1` wrote it.
    var name: String {
        switch self {
        case .projects: "projects"
        case .projectSessions: "project_sessions"
        case .sessions: "sessions"
        case .detail: "detail"
        case .image: "image"
        }
    }
}
