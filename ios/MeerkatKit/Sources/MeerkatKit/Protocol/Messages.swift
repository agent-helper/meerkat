import Foundation
import SwiftProtobuf

/// Authority reported by the authenticated Host, independent of the client profile.
public enum HostRole: String, Codable, Sendable {
    case controller, owner
    init(wire: Meerkat_V1_DeviceRole) throws {
        switch wire {
        case .controller: self = .controller
        case .owner: self = .owner
        default: throw MessageDecodingError()
        }
    }
}

/// External sources hidden by this device. An empty filter includes all sources.
public struct SessionSourceFilter: OptionSet, Sendable {
    public let rawValue: Int
    public init(rawValue: Int) { self.rawValue = rawValue }

    public static let claudeOfficial = Self(rawValue: 1 << 0)
    public static let claudeThirdParty = Self(rawValue: 1 << 1)
    public static let codexOfficial = Self(rawValue: 1 << 2)
    public static let codexThirdParty = Self(rawValue: 1 << 3)
    public static let antigravityOfficial = Self(rawValue: 1 << 4)
    public static let antigravityThirdParty = Self(rawValue: 1 << 5)
    public static let all: Self = [
        .claudeOfficial, .claudeThirdParty,
        .codexOfficial, .codexThirdParty,
        .antigravityOfficial, .antigravityThirdParty,
    ]

    var wire: Meerkat_V1_SessionSourceFilter {
        .with {
            $0.hideClaudeOfficial = contains(.claudeOfficial)
            $0.hideClaudeThirdParty = contains(.claudeThirdParty)
            $0.hideCodexOfficial = contains(.codexOfficial)
            $0.hideCodexThirdParty = contains(.codexThirdParty)
            $0.hideAntigravityOfficial = contains(.antigravityOfficial)
            $0.hideAntigravityThirdParty = contains(.antigravityThirdParty)
        }
    }
}

public enum UpdateScope: Equatable, Sendable {
    case catalog(sourceFilter: SessionSourceFilter)
    case conversation(provider: String, sessionID: String, sourceFilter: SessionSourceFilter = [])

    public static var catalog: Self { .catalog(sourceFilter: []) }

    var wire: Meerkat_V1_UpdatesSubscribe {
        var subscribe = Meerkat_V1_UpdatesSubscribe()
        switch self {
        case let .catalog(sourceFilter):
            var catalog = Meerkat_V1_CatalogScope()
            if !sourceFilter.isEmpty { catalog.sourceFilter = sourceFilter.wire }
            subscribe.scope = .catalog(catalog)
        case let .conversation(provider, sessionID, sourceFilter):
            var conversation = Meerkat_V1_ConversationScope()
            conversation.provider = Meerkat_V1_Provider(wire: provider) ?? .unspecified
            conversation.sessionID = sessionID
            if !sourceFilter.isEmpty { conversation.sourceFilter = sourceFilter.wire }
            subscribe.scope = .conversation(conversation)
        }
        return subscribe
    }
}

/// Application messages sent by the phone after the peer service handshake.
public enum ClientMessage: Equatable, Sendable {
    case updatesSubscribe(id: String, scope: UpdateScope)
    case updatesUnsubscribe(id: String)
    /// A catalog or control request.
    case request(id: String, kind: TypedRequest)

    case github(id: String, epoch: String, operation: GithubRead)
    case resource(id: String, epoch: String, operation: PeerResourceOperation)

    /// The encoded `Frame`, ready to send.
    public func frame() -> Data {
        var frame = Meerkat_V1_Frame()
        frame.compression = .none
        // Encoding a message of strings and bytes can't fail.
        frame.body = try! wire.serializedBytes()
        return try! frame.serializedBytes()
    }

    var wire: Meerkat_V1_ClientMessage {
        var message = Meerkat_V1_ClientMessage()
        switch self {
        case let .updatesSubscribe(id, scope):
            message.kind = .request(Self.request(id, .updatesSubscribe(scope.wire)))
        case let .request(id, typed):
            message.kind = .request(Self.request(id, typed.kind))
        case let .github(id, epoch, operation):
            var request = Meerkat_V1_DesktopRequest()
            request.id = id
            request.epoch = epoch
            request.projects.workspace.operation = operation.wire
            message.desktopRequest = request
        case let .resource(id, epoch, operation):
            var request = Meerkat_V1_DesktopRequest()
            request.id = id; request.epoch = epoch; request.resourceTransfer = operation.wire
            message.desktopRequest = request
        case let .updatesUnsubscribe(id):
            var unsubscribe = Meerkat_V1_UpdatesUnsubscribe()
            unsubscribe.id = id
            message.kind = .updatesUnsubscribe(unsubscribe)
        }
        return message
    }

    private static func request(_ id: String, _ kind: Meerkat_V1_Request.OneOf_Kind) -> Meerkat_V1_Request {
        var request = Meerkat_V1_Request()
        request.id = id
        request.kind = kind
        return request
    }
}

public enum HostErrorCode: Equatable, Sendable {
    case pairingRejected
    case deviceRevoked
    case authFailed
    case unsupported
    case `internal`
    /// A code this app doesn't know yet.
    case other(String)

    init(wire: String) {
        switch wire {
        case "pairing_rejected": self = .pairingRejected
        case "device_revoked": self = .deviceRevoked
        case "auth_failed": self = .authFailed
        case "unsupported": self = .unsupported
        case "internal": self = .internal
        default: self = .other(wire)
        }
    }
}

/// What a reply carries for its request.
public enum ReplyResult: Equatable, Sendable {
    /// The request failed with this business error code.
    case error(String)
    /// The subscription is on; its notifications follow this version.
    case subscribed(updatesVersion: UInt32)
    /// The result of a catalog or control request.
    case typed(TypedResult)
}

/// A request in protobuf; what it holds is the kit's own.
public struct TypedRequest: Equatable, Sendable {
    let kind: Meerkat_V1_Request.OneOf_Kind
}

/// A result in protobuf; what it holds is the kit's own.
public struct TypedResult: Equatable, Sendable {
    let result: Meerkat_V1_Reply.OneOf_Result
    var lease: PeerBufferBudget.Lease? = nil
    public static func == (lhs: Self, rhs: Self) -> Bool { lhs.result == rhs.result }
}

/// Computer → phone.
public enum HostMessage: Equatable, Sendable {
    case error(HostErrorCode)
    case bye(reason: String)
    /// `hostNow`: when the Host made the reply, on its clock; nil when it didn't say.
    case reply(id: String, result: ReplyResult, hostNow: Date?)
    case updates(id: String)
    case resourceReply(PeerResourceReply)

    /// Decodes one binary frame. Throws ``MessageDecodingError`` for anything that isn't a
    /// known message, a compressed frame included.
    public init(frame data: Data, peerMobile: Bool = false) throws {
        var options = SwiftProtobuf.BinaryDecodingOptions()
        options.discardUnknownFields = peerMobile
        guard let frame = try? Meerkat_V1_Frame(serializedBytes: data, options: options), frame.compression == .none,
              let message = try? Meerkat_V1_HostMessage(serializedBytes: frame.body, options: options)
        else { throw MessageDecodingError() }
        switch message.kind {
        case let .error(error)?: self = .error(HostErrorCode(wire: error.code))
        case let .bye(bye)?: self = .bye(reason: bye.reason)
        case let .updates(updates)?: self = .updates(id: updates.id)
        case let .reply(reply)?:
            let hostNow = reply.hostNowMs > 0 ? Date(timeIntervalSince1970: Double(reply.hostNowMs) / 1000) : nil
            self = .reply(id: reply.id, result: try Self.result(of: reply), hostNow: hostNow)
        // MOBILE resource operations use the DesktopReply envelope after service negotiation.
        case let .desktopReply(reply)? where peerMobile:
            self = .resourceReply(PeerResourceReply(reply: reply))
        case .serviceWelcome?, .desktopReply?, .resourceChanges?, .subscriptionInvalidated?, nil:
            throw MessageDecodingError()
        }
    }

    private static func result(of reply: Meerkat_V1_Reply) throws -> ReplyResult {
        switch reply.result {
        case let .error(code)?: return .error(code)
        case let .updatesSubscribe(result)?: return .subscribed(updatesVersion: result.updatesVersion)
        case let .attention(result)?: return .typed(TypedResult(result: .attention(result)))
        case let .catalog(result)?: return .typed(TypedResult(result: .catalog(result)))
        case let .control(result)?: return .typed(TypedResult(result: .control(result)))
        // A result this app doesn't know: the request is one it can't use.
        case nil: return .error("unsupported")
        }
    }
}

public struct MessageDecodingError: Error, Equatable {}

public struct PeerResourceReply: Equatable, Sendable {
    let reply: Meerkat_V1_DesktopReply
    var lease: PeerBufferBudget.Lease? = nil
    public static func == (lhs: Self, rhs: Self) -> Bool { lhs.reply == rhs.reply }
}

public struct PeerResourceOperation: Equatable, Sendable {
    let wire: Meerkat_V1_DesktopResourceTransfer
}
