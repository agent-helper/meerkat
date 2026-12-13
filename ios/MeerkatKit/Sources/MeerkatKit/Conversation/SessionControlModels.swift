import Foundation

public enum SessionControlAction: Equatable, Sendable {
    case send, enqueue, interrupt, cancelQueued(String), resumeQueue, respond(String, String)
    /// Hands the queued message with this id to the Agent now: into the running turn, else as the
    /// next one.
    case steerQueued(String)
    /// Replaces the text of the queued message with this id where it waits; its images stay.
    case editQueued(String, String)
    /// Runs the session under this `SessionPermission.Option` id from now on.
    case setPermission(String)
    /// Runs the session on this `ModelChoice` id from now on.
    case setModel(String)
    /// Runs the session at this reasoning effort level from now on.
    case setEffort(String)
}

/// Why the phone can't write to a conversation until something else happens first, so the
/// composer gives way to an explanation. Brief waits like a running turn are not among these,
/// nor is a session not joined yet: sending joins it.
public enum ConversationAccess: Equatable, Sendable {
    /// A terminal or another app holds it, open where it says, so the phone can't join.
    case heldElsewhere(SessionPlace)
    /// The Host can't join it for the given reason.
    case unavailable(String)
}

/// Where a session another process holds is open.
public enum SessionPlace: Equatable, Sendable {
    /// Claude's desktop app, which keeps a session it has shown open.
    case claudeDesktop
    /// Claude Code in a terminal.
    case terminal
    /// The Host can't tell: Codex doesn't say, and Claude Code may run in an editor.
    case unknown
}

/// A change sent and not yet confirmed, kept with the draft so it can be sent again as it was:
/// the encoded `ControlRequest`, with its id and epoch.
struct PendingControlMutation: Codable {
    /// The `ControlRequest`'s protobuf bytes.
    let request: Data
    let draftRevision: UInt64?
    var photoIDs: [String]? = nil

    init?(_ change: Meerkat_V1_ControlRequest.OneOf_Kind, draftRevision: UInt64?, photoIDs: [String]? = nil) {
        var request = Meerkat_V1_ControlRequest()
        request.kind = change
        guard change.operation != nil, let data = try? request.serializedData() else { return nil }
        self.request = data; self.draftRevision = draftRevision; self.photoIDs = photoIDs
    }
    /// One saved by an older build (its `body` was JSON), or that isn't a change, fails to decode,
    /// and the draft drops it.
    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        request = try container.decode(Data.self, forKey: .request)
        draftRevision = try container.decodeIfPresent(UInt64.self, forKey: .draftRevision)
        photoIDs = try container.decodeIfPresent([String].self, forKey: .photoIDs)
        guard change != nil else {
            throw DecodingError.dataCorruptedError(forKey: .request, in: container, debugDescription: "not a change")
        }
    }
    /// The change it sends.
    var change: Meerkat_V1_ControlRequest.OneOf_Kind? {
        guard let kind = (try? Meerkat_V1_ControlRequest(serializedBytes: request))?.kind, kind.operation != nil else { return nil }
        return kind
    }
    /// The operation's name: what `ControlledConversation.activeOperation` shows.
    var operation: String? { change?.operation }
}

extension Meerkat_V1_ControlRequest.OneOf_Kind {
    /// The name of a change, its `ControlRequest` branch in snake_case (what `activeOperation`
    /// shows); nil for a read.
    var operation: String? {
        switch self {
        case .create: "create"
        case .resume: "resume"
        case .fork: "fork"
        case .send: "send"
        case .enqueue: "enqueue"
        case .cancelQueued: "cancel_queued"
        case .resumeQueue: "resume_queue"
        case .steer: "steer"
        case .editQueued: "edit_queued"
        case .interrupt: "interrupt"
        case .respond: "respond"
        case .setPermission: "set_permission"
        case .setModel: "set_model"
        case .setEffort: "set_effort"
        case .options, .attachment, .conversation, .message, .pendingDetail, .accountUsage: nil
        }
    }
}

/// A change's receipt. A `failure` throws ``BridgeFailure/host(_:)`` with its code, as a
/// refusal does; any other result, or a receipt without the session's snapshot, is
/// `invalid_response`.
func sendChange(_ send: BridgeSendHandler, _ change: Meerkat_V1_ControlRequest.OneOf_Kind) async throws -> Meerkat_V1_Receipt {
    guard case let .receipt(receipt) = try await sendControl(send, change), receipt.hasSnapshot else {
        throw BridgeFailure.host("invalid_response")
    }
    return receipt
}

/// Why a turn or phone input failed: the Host's `Failure`, a stable code and maybe the Agent's words.
public struct HostFailure: Equatable, Sendable {
    public let code: String
    /// The Agent's or Codex's own words, when they said anything.
    public let message: String?
    /// The `{code, message}` object a phone input record keeps (``SessionInputRecord``).
    public init?(_ value: JSONValue) {
        guard let code = value["code"].string else { return nil }
        self.code = code
        message = value["message"].string.flatMap { $0.isEmpty ? nil : $0 }
    }
    /// A failure as the Host sends it; none without a code.
    init?(_ failure: Meerkat_V1_Failure) {
        guard !failure.code.isEmpty else { return nil }
        code = failure.code
        message = failure.message.isEmpty ? nil : failure.message
    }
    /// The object a phone input record keeps it as.
    var value: JSONValue {
        .object(["code": .string(code), "message": message.map(JSONValue.string) ?? .null])
    }
    /// The code explained, the Agent's words under it; for a code this build does not know,
    /// the words alone, else the code as sent.
    public var text: String {
        guard let explanation = BridgeFailure.explanation(of: code) else { return message ?? code }
        return message.map { "\(explanation)\n\($0)" } ?? explanation
    }
}

public struct SessionInputRecord: Identifiable, Equatable, Sendable {
    public let id: String
    public let text: String
    /// The Host cut `text` short, so it can't be edited from the phone.
    public let textTruncated: Bool
    /// The photos it carries, which stay on the computer.
    public let imageCount: Int
    public let status: String
    public let failure: HostFailure?
    public var errorText: String? { failure?.text }
    /// A record as the draft keeps it: the object ``value(_:)`` makes.
    init?(_ value: JSONValue) {
        guard let id = value["id"].string, let status = value["status"].string else { return nil }
        self.id = id; self.status = status
        text = value["text"].string ?? ""; textTruncated = value["text_truncated"].bool == true
        imageCount = value["image_count"].uint.flatMap { Int(exactly: $0) } ?? 0
        failure = HostFailure(value["error"])
    }
    /// `item` as the draft keeps it, across launches: `{id, text, text_truncated, image_count, status,
    /// error}`.
    static func value(_ item: Meerkat_V1_QueueItem) -> JSONValue {
        .object(["id": .string(item.id), "text": .string(item.text), "text_truncated": .bool(item.textTruncated),
                 "image_count": .number(UInt64(item.imageCount)), "status": .string(status(item.status)),
                 "error": item.hasError ? HostFailure(item.error)?.value ?? .null : .null])
    }
    /// What became of phone message `input` as the draft keeps it: its status and error.
    static func update(_ input: Meerkat_V1_MessageResult.Input) -> [String: JSONValue] {
        ["id": .string(input.id), "status": .string(status(input.status)),
         "error": input.hasError ? HostFailure(input.error)?.value ?? .null : .null]
    }
    /// The name of `status`; one this build doesn't know is `unknown`, which nothing waits on.
    static func status(_ status: Meerkat_V1_InputStatus) -> String {
        switch status {
        case .queued: "queued"
        case .accepted: "accepted"
        case .sent: "sent"
        case .completed: "completed"
        case .interrupted: "interrupted"
        case .failed: "failed"
        case .cancelled: "cancelled"
        case .unspecified, .UNRECOGNIZED: "unknown"
        }
    }
    /// Waiting in the session's queue, where it can be steered, edited or deleted.
    public var pending: Bool { status == "queued" }
    /// Not yet settled: the Host may still deliver it, or may have lost it.
    var unresolved: Bool { ["accepted", "sent", "queued", "dispatching"].contains(status) }
    /// Not yet handed to the provider, so a restarted Host may have lost it. One `sent` is in the
    /// session's history whatever became of its turn.
    var undelivered: Bool { ["accepted", "queued", "dispatching"].contains(status) }
    public var statusText: String {
        switch status {
        case "queued": "等待下一轮"
        case "accepted", "dispatching": "Host 已接受 · 等待 provider 确认"
        case "sent": "Provider 已接受"
        case "completed": "已完成"
        case "interrupted": "已中断"
        case "cancelled": "已取消"
        case "failed": "失败"
        default: "未知状态（\(status)）"
        }
    }
}

public struct SessionPendingRequest: Identifiable, Equatable, Sendable {
    public let id: String
    public let kind: String
    public let content: String
    public let detail: JSONValue
    public let truncated: Bool
    public let operations: [String]
    public let reason: String?
    /// Claude asks to carry out its plan; still an approval, which `approve` and `reject`
    /// answer as any other.
    public let plan: Bool
    /// What a question asks, in the Agent's order; none for an approval.
    public let questions: [PendingQuestion]
    /// A request of a kind this build doesn't know is `unknown`, which the phone leaves to the
    /// computer; operations it doesn't know are left out, and a detail that is no JSON reads as none.
    init?(_ pending: Meerkat_V1_Pending) {
        guard !pending.id.isEmpty else { return nil }
        id = pending.id
        kind = switch pending.kind {
        case .approval: "approval"
        case .question: "question"
        case .unspecified, .UNRECOGNIZED: "unknown"
        }
        content = pending.content
        detail = pending.hasDetail ? (try? JSONDecoder().decode(JSONValue.self, from: Data(pending.detail.utf8))) ?? .null : .null
        truncated = pending.truncated
        operations = pending.operations.compactMap(Self.name)
        reason = pending.hasReason ? pending.reason : nil
        plan = pending.plan
        questions = pending.questions.map(PendingQuestion.init)
    }
    /// The operation `respond` names `name`; nil for a name the protocol has none for.
    static func operation(_ name: String) -> Meerkat_V1_Operation? {
        switch name {
        case "approve": .approve
        case "reject": .reject
        case "start_auto": .startAuto
        case "start_accept_edits": .startAcceptEdits
        case "start": .start
        case "answer": .answer
        default: nil
        }
    }
    /// The name `respond` gives `operation`; nil for one this build doesn't know.
    static func name(_ operation: Meerkat_V1_Operation) -> String? {
        switch operation {
        case .approve: "approve"
        case .reject: "reject"
        case .startAuto: "start_auto"
        case .startAcceptEdits: "start_accept_edits"
        case .start: "start"
        case .answer: "answer"
        case .unspecified, .UNRECOGNIZED: nil
        }
    }
    /// An approval the phone can act on, or a question it can answer; the others are handled
    /// on the computer.
    public var actionable: Bool { kind == "approval" ? !operations.isEmpty : answerable }
    /// A question the Host lets the phone answer, saying what it asks.
    public var answerable: Bool { kind == "question" && operations.contains("answer") && !questions.isEmpty }
    /// The plan's text, when the list carries its detail (else read it in full).
    public var planText: String? { plan ? detail["input"]["plan"].string : nil }
    /// The ways the Host offers to start the plan, the suggested one first.
    public var planStarts: [String] { operations.filter(Self.startsPlan) }

    /// The operations that answer any approval, and those that start a plan; a question's
    /// `answer` is not among them.
    static let operationNames: Set<String> = ["approve", "reject", "start_auto", "start_accept_edits", "start"]
    static func startsPlan(_ operation: String) -> Bool { operation.hasPrefix("start") }
    /// What a button starting a plan by `operation` says.
    public static func planStartTitle(_ operation: String) -> String {
        switch operation {
        case "start_auto": "开始执行（自动模式）"
        case "start_accept_edits": "开始执行，自动接受编辑"
        default: "开始执行，逐项审批"
        }
    }
}

public struct SessionApprovalResult: Identifiable, Equatable, Sendable {
    public let id: String
    public let status: String
    public let error: String?
    init?(_ result: Meerkat_V1_ApprovalResult) {
        guard !result.pendingID.isEmpty else { return nil }
        id = result.pendingID
        status = switch result.status {
        case .resolved: "resolved"
        case .failed: "failed"
        case .unspecified, .UNRECOGNIZED: "unknown"
        }
        error = result.hasError ? result.error : nil
    }
    public var statusText: String { status == "resolved" ? "已处理" : "处理失败" }
    /// Known Host codes get their translation; unknown codes show as sent.
    public var errorText: String? {
        guard let error else { return nil }
        let text = BridgeFailure.host(error).localizedDescription
        return text == "Host 无法读取会话（\(error)）" ? error : text
    }
}
