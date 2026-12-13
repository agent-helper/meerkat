import Foundation
@testable import MeerkatKit

/// A request to the Host and its JSON result, as the control fixtures answer them.
typealias BridgeRequestHandler = @MainActor ([String: JSONValue]) async throws -> JSONValue

extension CatalogSession {
    /// A session written as `control.json` wrote it.
    init?(_ value: JSONValue) {
        guard let provider = value["provider"].string, ["claude", "codex"].contains(provider),
              let id = value["session_id"].string else { return nil }
        self.init(provider: provider, sessionID: id, title: value["title"].string ?? "", cwd: value["cwd"].string ?? "",
                  status: value["status"].string ?? "done", kind: value["kind"].string ?? "history",
                  projectID: value["project_id"].string, projectName: value["project_name"].string,
                  temporary: value["temporary"].bool, updated: value["updated_ms"].uint)
    }
}

/// Control fixtures written as `control.json` wrote the Host's replies. Control travels in
/// protobuf, so these convert them: tests keep their JSON fixtures and see the requests as JSON
/// bodies.
enum ControlJSON {
    /// A `send` answering the reads (`conversation`, `message`, `pending_detail`) and the changes
    /// from `json`'s JSON replies: a `{"error": code}` reply as that refusal, `{"error": code,
    /// "result": "rejected"}` as a `Failure`, any other answer to a change as its receipt. Anything
    /// else goes to `others`.
    static func send(_ json: @escaping BridgeRequestHandler, others: BridgeSendHandler? = nil) -> BridgeSendHandler {
        { kind in
            guard case let .control(request) = kind, let read = request.kind else {
                guard let others else { throw BridgeFailure.host("unsupported") }
                return try await others(kind)
            }
            var reply = Meerkat_V1_ControlReply()
            switch read {
            case let .conversation(conversation):
                var body: [String: JSONValue] = ["type": .string("conversation"), "provider": provider(conversation.provider),
                                                   "session_id": .string(conversation.sessionID)]
                if conversation.hasSince {
                    let since = conversation.since
                    body["since"] = .object(["start": .number(since.start), "tags": .array(since.tags.map(JSONValue.string)),
                                             "length": .number(since.length)])
                }
                reply.kind = .conversation(snapshot(try await answer(json, body)))
            case let .message(message):
                let value = try await answer(json, ["type": .string("message"), "provider": provider(message.provider),
                                                     "session_id": .string(message.sessionID), "message_id": .string(message.messageID)])
                reply.kind = .message(messageResult(value))
            case let .pendingDetail(detail):
                var body: [String: JSONValue] = ["type": .string("pending_detail"), "epoch": .string(detail.epoch),
                    "provider": provider(detail.provider), "session_id": .string(detail.sessionID),
                    "pending_id": .string(detail.pendingID), "offset": .number(detail.offset)]
                if detail.hasReviewToken { body["review_token"] = .string(detail.reviewToken) }
                reply.kind = .pendingDetail(pendingDetail(try await answer(json, body)))
            case let change where change.operation != nil:
                let value = try await json(body(change))
                if let code = value["error"].string {
                    guard value["result"].string == "rejected" else { throw BridgeFailure.host(code) }
                    var failure = Meerkat_V1_Failure(); failure.code = code
                    reply.kind = .failure(failure)
                } else {
                    reply.kind = .receipt(receipt(value))
                }
            default:
                guard let others else { throw BridgeFailure.host("unsupported") }
                return try await others(kind)
            }
            return .control(reply)
        }
    }

    /// `value`, a JSON snapshot with the receipt's `result`, `revision`, `message_id` and
    /// `queue_id`, as a receipt.
    static func receipt(_ value: JSONValue) -> Meerkat_V1_Receipt {
        var receipt = Meerkat_V1_Receipt()
        receipt.snapshot = snapshot(value)
        receipt.result = value["result"].string == "queued" ? .queued : .accepted
        if let revision = value["revision"].uint { receipt.revision = revision }
        if let id = value["message_id"].string { receipt.messageID = id }
        if let id = value["queue_id"].string { receipt.queueID = id }
        return receipt
    }

    /// A change as `control.json` wrote it: `{type, id, epoch, provider, session_id, …}`, optional
    /// fields only when given.
    static func body(_ change: Meerkat_V1_ControlRequest.OneOf_Kind) -> [String: JSONValue] {
        var body: [String: JSONValue] = ["type": .string(change.operation ?? "unknown")]
        func target(_ id: String, _ epoch: String, _ provider: Meerkat_V1_Provider, _ sessionID: String) {
            body["id"] = .string(id); body["epoch"] = .string(epoch)
            body["provider"] = self.provider(provider); body["session_id"] = .string(sessionID)
        }
        func photos(_ ids: [String]) { if !ids.isEmpty { body["attachments"] = .array(ids.map(JSONValue.string)) } }
        switch change {
        case let .create(c):
            body["id"] = .string(c.id); body["epoch"] = .string(c.epoch)
            body["project"] = .string(c.project); body["provider"] = provider(c.provider); body["text"] = .string(c.text)
            if c.hasPermission { body["permission"] = .string(SessionPermission.id(c.permission) ?? "unknown") }
            if c.hasModel { body["model"] = .string(c.model) }
            if c.hasEffort { body["effort"] = .string(c.effort) }
            if c.worktree { body["worktree"] = .bool(true) }
            photos(c.attachments)
        case let .resume(c): target(c.id, c.epoch, c.provider, c.sessionID)
        case let .fork(c):
            target(c.id, c.epoch, c.provider, c.sessionID); body["text"] = .string(c.text)
            if c.hasForkID { body["fork_id"] = .string(c.forkID) }
        case let .send(c): target(c.id, c.epoch, c.provider, c.sessionID); body["text"] = .string(c.text); photos(c.attachments)
        case let .enqueue(c): target(c.id, c.epoch, c.provider, c.sessionID); body["text"] = .string(c.text); photos(c.attachments)
        case let .cancelQueued(c): target(c.id, c.epoch, c.provider, c.sessionID); body["queue_id"] = .string(c.queueID)
        case let .resumeQueue(c): target(c.id, c.epoch, c.provider, c.sessionID)
        case let .steer(c): target(c.id, c.epoch, c.provider, c.sessionID); body["queue_id"] = .string(c.queueID)
        case let .editQueued(c):
            target(c.id, c.epoch, c.provider, c.sessionID); body["queue_id"] = .string(c.queueID); body["text"] = .string(c.text)
        case let .interrupt(c): target(c.id, c.epoch, c.provider, c.sessionID)
        case let .respond(c):
            target(c.id, c.epoch, c.provider, c.sessionID)
            body["pending_id"] = .string(c.pendingID)
            body["operation"] = .string(SessionPendingRequest.name(c.operation) ?? "unknown")
            if c.hasReviewToken { body["review_token"] = .string(c.reviewToken) }
            if c.hasFeedback { body["feedback"] = .string(c.feedback) }
            if !c.answers.isEmpty {
                body["answers"] = .array(c.answers.map {
                    .object(["index": .number(UInt64($0.index)), "answers": .array($0.answers.map(JSONValue.string))])
                })
            }
        case let .setPermission(c):
            target(c.id, c.epoch, c.provider, c.sessionID); body["option"] = .string(SessionPermission.id(c.option) ?? "unknown")
        case let .setModel(c): target(c.id, c.epoch, c.provider, c.sessionID); body["option"] = .string(c.option)
        case let .setEffort(c): target(c.id, c.epoch, c.provider, c.sessionID); body["option"] = .string(c.option)
        case .options, .attachment, .conversation, .message, .pendingDetail, .accountUsage: break
        }
        return body
    }

    private static func answer(_ json: BridgeRequestHandler, _ body: [String: JSONValue]) async throws -> JSONValue {
        let value = try await json(body)
        if let code = value["error"].string { throw BridgeFailure.host(code) }
        return value
    }

    private static func provider(_ provider: Meerkat_V1_Provider) -> JSONValue {
        .string(CatalogSession.provider(provider) ?? "unknown")
    }

    /// A snapshot written as `control.json` wrote it.
    static func snapshot(_ v: JSONValue) -> Meerkat_V1_Snapshot {
        var s = Meerkat_V1_Snapshot()
        if let epoch = v["epoch"].string { s.epoch = epoch }
        if let revision = v["revision"].uint { s.revision = revision }
        if case .object = v["session"] { s.session = session(v["session"]) }
        s.messages = v["messages"].array.map(item)
        if let start = v["messages_start"].uint { s.messagesStart = start }
        if let from = v["messages_from"].uint { s.messagesFrom = from }
        if case .object = v["subagents"] { s.subagents = subagents(v["subagents"]) }
        if case .object = v["plan"] { s.plan = plan(v["plan"]) }
        if v["messages_source"].string == "catalog_detail" { s.messagesSource = .catalogDetail }
        s.truncated = v["truncated"].bool == true
        s.running = v["running"].bool == true
        if let notice = v["notice"].string { s.notice = notice }
        if let failure = failure(v["execution_error"]) { s.executionError = failure }
        if case .object = v["capabilities"] { s.capabilities = capabilities(v["capabilities"]) }
        if case .object = v["states"] { s.states = states(v["states"]) }
        if case .object = v["permission"] { s.permission = permission(v["permission"]) }
        if case .object = v["model"] { s.model = model(v["model"]) }
        if case .object = v["effort"] { s.effort = effort(v["effort"]) }
        if case .object = v["worktree"] { s.worktree = worktree(v["worktree"]) }
        s.queue = v["queue"].array.map(queueItem)
        s.queueTruncated = v["queue_truncated"].bool == true
        s.queuePaused = v["queue_paused"].bool == true
        if let pause = failure(v["queue_pause"]) { s.queuePause = pause }
        s.pending = v["pending"].array.map(pending)
        s.approvalResults = v["approval_results"].array.map { value in
            var result = Meerkat_V1_ApprovalResult()
            result.pendingID = value["pending_id"].string ?? ""
            result.status = switch value["status"].string {
            case "resolved": .resolved
            case "failed": .failed
            case nil: .unspecified
            default: .UNRECOGNIZED(99)
            }
            if let error = value["error"].string { result.error = error }
            return result
        }
        if let reason = v["pending_unavailable_reason"].string { s.pendingUnavailableReason = reason }
        return s
    }

    static func session(_ v: JSONValue) -> Meerkat_V1_Snapshot.Session {
        var s = Meerkat_V1_Snapshot.Session()
        s.provider = switch v["provider"].string {
        case "claude": .claude
        case "codex": .codex
        case nil: .unspecified
        default: .UNRECOGNIZED(99)
        }
        s.sessionID = v["session_id"].string ?? ""
        s.title = v["title"].string ?? ""; s.cwd = v["cwd"].string ?? ""
        s.updatedMs = Int64(clamping: v["updated_ms"].uint ?? 0)
        s.kind = switch v["kind"].string {
        case "owned": .owned
        case "shared": .shared
        case "external": .external
        case "history": .history
        case nil: .unspecified
        default: .UNRECOGNIZED(99)
        }
        s.status = switch v["status"].string {
        case "running": .running
        case "needs_input": .needsInput
        case "to_review": .toReview
        case "done": .done
        case "archived": .archived
        case "read_only": .readOnly
        case nil: .unspecified
        default: .UNRECOGNIZED(99)
        }
        return s
    }

    static func item(_ v: JSONValue) -> Meerkat_V1_Item {
        var item = Meerkat_V1_Item()
        item.index = v["index"].uint ?? 0
        item.v = v["v"].string ?? ""
        item.truncated = v["truncated"].bool == true
        if let append = v["append"].string {
            var grown = Meerkat_V1_Append()
            grown.text = append
            item.kind = .append(grown)
            return item
        }
        var m = Meerkat_V1_Message()
        m.role = switch v["role"].string {
        case "user": .user
        case "assistant": .assistant
        case nil: .unspecified
        default: .UNRECOGNIZED(99)
        }
        m.text = v["text"].string ?? ""
        if let fork = v["fork_id"].string { m.forkID = fork }
        m.turnStart = v["turn_start"].bool == true
        m.turnEnd = v["turn_end"].bool ?? (v["fork_id"].string != nil)
        if let duration = v["duration_ms"].uint { m.durationMs = duration }
        m.images = v["images"].array.map { image in
            var ref = Meerkat_V1_ImageRef()
            ref.id = image["id"].string ?? ""
            ref.unavailable = image["unavailable"].bool == true
            ref.mediaType = image["media_type"].string ?? ""
            ref.bytes = image["bytes"].uint ?? 0
            ref.width = UInt32(image["width"].uint ?? 0); ref.height = UInt32(image["height"].uint ?? 0)
            return ref
        }
        if case .object = v["notice"] { m.notice = notice(v["notice"]) }
        if case let .array(entries) = v["answers"] {
            m.answers.items = entries.map { entry in
                var answer = Meerkat_V1_Answers.Answer()
                if let id = entry["question_id"].string { answer.questionID = id }
                if let index = entry["index"].uint { answer.index = index }
                answer.question = entry["question"].string ?? ""; answer.answer = entry["answer"].string ?? ""
                return answer
            }
        }
        item.kind = .message(m)
        return item
    }

    static func notice(_ v: JSONValue) -> Meerkat_V1_Notice {
        var notice = Meerkat_V1_Notice()
        switch v["kind"].string {
        case "command":
            var command = Meerkat_V1_Notice.Command()
            command.name = v["name"].string ?? ""; command.args = v["args"].string ?? ""
            notice.command = command
        case "interrupted": notice.interrupted = Meerkat_V1_Notice.Interrupted()
        case "task":
            var task = Meerkat_V1_Notice.Task()
            task.summary = v["summary"].string ?? ""
            notice.task = task
        case "output":
            var output = Meerkat_V1_Notice.Output()
            output.output = v["output"].string ?? ""
            notice.output = output
        case "warning": notice.warning = Meerkat_V1_Notice.Warning()
        default: break
        }
        return notice
    }

    /// A task list written as `plan-v1.md` wrote it; a step without text keeps it empty.
    static func plan(_ v: JSONValue) -> Meerkat_V1_Plan {
        var plan = Meerkat_V1_Plan()
        plan.steps = v["steps"].array.map { value in
            var step = Meerkat_V1_PlanStep()
            step.text = value["text"].string ?? ""
            step.status = switch value["status"].string {
            case "pending": .pending
            case "in_progress": .inProgress
            case "completed": .completed
            case nil: .unspecified
            default: .UNRECOGNIZED(99)
            }
            return step
        }
        return plan
    }

    static func subagents(_ v: JSONValue) -> Meerkat_V1_Subagents {
        var s = Meerkat_V1_Subagents()
        s.items = v["items"].array.map { a in
            var agent = Meerkat_V1_Subagent()
            agent.toolUseID = a["tool_use_id"].string ?? ""
            if let id = a["agent_id"].string { agent.agentID = id }
            if let title = a["title"].string { agent.title = title }
            if let type = a["agent_type"].string { agent.agentType = type }
            if let background = a["background"].bool { agent.background = background }
            agent.status = switch a["status"].string {
            case "running": .running
            case "completed": .completed
            case "failed": .failed
            case "stopped": .stopped
            case "unknown": .unknown
            case nil: .unspecified
            default: .UNRECOGNIZED(99)
            }
            if let at = a["started_at_ms"].uint { agent.startedAtMs = Int64(at) }
            if let ms = a["duration_ms"].uint { agent.durationMs = ms }
            if let tokens = a["total_tokens"].uint { agent.totalTokens = tokens }
            if let tools = a["tool_count"].uint { agent.toolCount = tools }
            if let summary = a["summary"].string { agent.summary = summary }
            return agent
        }
        s.total = v["total"].uint ?? UInt64(s.items.count)
        s.truncated = v["truncated"].bool == true
        return s
    }

    static func failure(_ v: JSONValue) -> Meerkat_V1_Failure? {
        guard let code = v["code"].string else { return nil }
        var failure = Meerkat_V1_Failure()
        failure.code = code; failure.message = v["message"].string ?? ""
        return failure
    }

    static func capabilities(_ v: JSONValue) -> Meerkat_V1_Capabilities {
        var c = Meerkat_V1_Capabilities()
        let flag = { (key: String) in v[key].bool == true }
        c.images = flag("images"); c.send = flag("send"); c.resume = flag("resume"); c.steer = flag("steer")
        c.enqueue = flag("enqueue"); c.interrupt = flag("interrupt"); c.approve = flag("approve"); c.answer = flag("answer")
        c.fork = flag("fork"); c.setPermission = flag("set_permission"); c.setModel = flag("set_model")
        c.setEffort = flag("set_effort")
        if let reason = v["image_reason"].string { c.imageReason = reason }
        let r = v["reasons"]
        if case .object = r {
            var reasons = Meerkat_V1_Reasons()
            if let reason = r["send"].string { reasons.send = reason }
            if let reason = r["resume"].string { reasons.resume = reason }
            if let reason = r["steer"].string { reasons.steer = reason }
            if let reason = r["enqueue"].string { reasons.enqueue = reason }
            if let reason = r["interrupt"].string { reasons.interrupt = reason }
            if let reason = r["approve"].string { reasons.approve = reason }
            if let reason = r["answer"].string { reasons.answer = reason }
            if let reason = r["fork"].string { reasons.fork = reason }
            if let reason = r["set_permission"].string { reasons.setPermission = reason }
            if let reason = r["set_model"].string { reasons.setModel = reason }
            if let reason = r["set_effort"].string { reasons.setEffort = reason }
            c.reasons = reasons
        }
        return c
    }

    static func states(_ v: JSONValue) -> Meerkat_V1_States {
        var s = Meerkat_V1_States()
        s.running = v["running"].bool == true; s.queued = v["queued"].bool == true
        s.needsApproval = v["needs_approval"].bool == true; s.needsInput = v["needs_input"].bool == true
        s.readOnly = v["read_only"].bool == true
        if let ms = v["running_since_ms"].uint { s.runningSinceMs = Int64(ms) }
        if let ms = v["waiting_since_ms"].uint { s.waitingSinceMs = Int64(ms) }
        switch v["held_in"].string {
        case "claude_desktop": s.heldIn = .claudeDesktop
        case "terminal": s.heldIn = .terminal
        default: break
        }
        return s
    }

    static func permissionID(_ id: String?) -> Meerkat_V1_PermissionId {
        switch id {
        case "default": .default
        case "acceptEdits": .acceptEdits
        case "plan": .plan
        case "auto": .auto
        case "ask": .ask
        case "auto_review": .autoReview
        case "full_access": .fullAccess
        case "config": .config
        case nil: .unspecified
        default: .UNRECOGNIZED(99)
        }
    }

    static func applies(_ v: JSONValue) -> Meerkat_V1_Applies {
        switch v["applies"].string {
        case "now": .now
        case "next_turn": .nextTurn
        default: .unspecified
        }
    }

    static func permission(_ v: JSONValue) -> Meerkat_V1_Permission {
        var p = Meerkat_V1_Permission()
        p.current = permissionID(v["current"].string); p.pending = permissionID(v["pending"].string)
        p.applies = applies(v)
        p.options = v["options"].array.map { o in
            var option = Meerkat_V1_Permission.Option()
            option.id = permissionID(o["id"].string); option.available = o["available"].bool == true
            if let reason = o["reason"].string { option.reason = reason }
            option.risk = o["risk"].bool == true
            return option
        }
        if let error = failure(v["error"]) { p.error = error }
        return p
    }

    static func model(_ v: JSONValue) -> Meerkat_V1_Model {
        var m = Meerkat_V1_Model()
        if let current = v["current"].string { m.current = current }
        if let name = v["name"].string { m.name = name }
        if let pending = v["pending"].string { m.pending = pending }
        m.applies = applies(v)
        if let error = failure(v["error"]) { m.error = error }
        return m
    }

    static func effort(_ v: JSONValue) -> Meerkat_V1_Effort {
        var e = Meerkat_V1_Effort()
        if let current = v["current"].string { e.current = current }
        if let pending = v["pending"].string { e.pending = pending }
        e.applies = applies(v)
        e.options = v["options"].array.compactMap(\.string)
        if let error = failure(v["error"]) { e.error = error }
        return e
    }

    static func worktree(_ v: JSONValue) -> Meerkat_V1_Worktree {
        var w = Meerkat_V1_Worktree()
        w.state = switch v["state"].string {
        case "creating": .creating
        case "ready": .ready
        case "failed": .failed
        case nil: .unspecified
        default: .UNRECOGNIZED(99)
        }
        if let branch = v["branch"].string { w.branch = branch }
        if let path = v["path"].string { w.path = path }
        if let error = failure(v["error"]) { w.error = error }
        return w
    }

    static func inputStatus(_ status: String?) -> Meerkat_V1_InputStatus {
        switch status {
        case "queued": .queued
        case "accepted": .accepted
        case "sent": .sent
        case "completed": .completed
        case "interrupted": .interrupted
        case "failed": .failed
        case "cancelled": .cancelled
        case nil: .unspecified
        default: .UNRECOGNIZED(99)
        }
    }

    static func queueItem(_ v: JSONValue) -> Meerkat_V1_QueueItem {
        var q = Meerkat_V1_QueueItem()
        q.id = v["id"].string ?? ""; q.text = v["text"].string ?? ""
        q.textTruncated = v["text_truncated"].bool == true
        q.imageCount = UInt32(v["image_count"].uint ?? 0)
        q.status = inputStatus(v["status"].string)
        if let error = failure(v["error"]) { q.error = error }
        return q
    }

    static func operation(_ name: String) -> Meerkat_V1_Operation {
        switch name {
        case "approve": .approve
        case "reject": .reject
        case "start_auto": .startAuto
        case "start_accept_edits": .startAcceptEdits
        case "start": .start
        case "answer": .answer
        default: .UNRECOGNIZED(99)
        }
    }

    static func pending(_ v: JSONValue) -> Meerkat_V1_Pending {
        var p = Meerkat_V1_Pending()
        p.id = v["id"].string ?? ""
        p.kind = switch v["kind"].string {
        case "approval": .approval
        case "question": .question
        case nil: .unspecified
        default: .UNRECOGNIZED(99)
        }
        p.plan = v["plan"].bool == true
        p.content = v["content"].string ?? ""
        p.truncated = v["truncated"].bool == true
        if case .object = v["detail"], let data = try? JSONEncoder().encode(v["detail"]) {
            p.detail = String(decoding: data, as: UTF8.self)
        }
        p.operations = v["operations"].array.compactMap(\.string).map(operation)
        if let reason = v["reason"].string { p.reason = reason }
        p.questions = v["questions"].array.map { q in
            var question = Meerkat_V1_PendingQuestion()
            question.header = q["header"].string ?? ""; question.question = q["question"].string ?? ""
            question.options = q["options"].array.map { o in
                var option = Meerkat_V1_PendingQuestion.Option()
                option.label = o["label"].string ?? ""; option.description_p = o["description"].string ?? ""
                return option
            }
            question.multiSelect = q["multi_select"].bool == true; question.other = q["other"].bool == true
            question.secret = q["secret"].bool == true
            return question
        }
        return p
    }

    static func messageResult(_ v: JSONValue) -> Meerkat_V1_MessageResult {
        var result = Meerkat_V1_MessageResult()
        result.epoch = v["epoch"].string ?? ""; result.revision = v["revision"].uint ?? 0
        let m = v["message"]
        if case .object = m {
            var input = Meerkat_V1_MessageResult.Input()
            input.id = m["id"].string ?? ""
            input.status = inputStatus(m["status"].string)
            if let error = failure(m["error"]) { input.error = error }
            result.message = input
        }
        return result
    }

    static func pendingDetail(_ v: JSONValue) -> Meerkat_V1_PendingDetailResult {
        var page = Meerkat_V1_PendingDetailResult()
        page.epoch = v["epoch"].string ?? ""; page.pendingID = v["pending_id"].string ?? ""
        page.reviewToken = v["review_token"].string ?? ""
        page.offset = v["offset"].uint ?? 0; page.nextOffset = v["next_offset"].uint ?? 0
        page.totalBytes = v["total_bytes"].uint ?? 0
        page.chunk = v["chunk"].string ?? ""; page.complete = v["complete"].bool == true
        page.operations = v["operations"].array.compactMap(\.string).map(operation)
        return page
    }
}

extension ControlledConversation {
    /// A store whose Host answers as `json` does in JSON (see ``ControlJSON``); `others` answers the
    /// rest of what travels in protobuf (`options`, photo uploads).
    convenience init(session: CatalogSession, draft: ConversationDraft? = nil, external: Bool = false,
                     json: @escaping BridgeRequestHandler, others: BridgeSendHandler? = nil) {
        self.init(session: session, draft: draft, external: external, send: ControlJSON.send(json, others: others))
    }
}

extension ApprovalReview {
    /// A review whose pages `json` answers in JSON (see ``ControlJSON``).
    convenience init(pending: SessionPendingRequest, epoch: String, provider: String, sessionID: String,
                     now: @escaping () -> Date = Date.init, json: @escaping BridgeRequestHandler) {
        self.init(pending: pending, epoch: epoch, provider: provider, sessionID: sessionID, now: now,
                  send: ControlJSON.send(json))
    }
}

extension SessionPendingRequest {
    /// A request written as `control.json` wrote it.
    init?(json: JSONValue) { self.init(ControlJSON.pending(json)) }
}

extension SessionApprovalResult {
    init?(json: JSONValue) {
        var result = Meerkat_V1_ApprovalResult()
        result.pendingID = json["pending_id"].string ?? ""
        result.status = json["status"].string == "resolved" ? .resolved : json["status"].string == "failed" ? .failed : .unspecified
        if let error = json["error"].string { result.error = error }
        self.init(result)
    }
}
