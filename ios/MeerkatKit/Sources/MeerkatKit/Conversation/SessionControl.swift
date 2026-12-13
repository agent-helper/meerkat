import Foundation
import Observation

public struct ComposerChoice: Identifiable, Equatable, Sendable {
    public let id: String
    public let name: String
    /// A project inside a git repository, where a session can run in its own worktree.
    public let git: Bool
    init(_ project: Meerkat_V1_ComposerProject) {
        id = project.id; name = project.name; git = project.git
    }
    /// nil for an Agent this build doesn't know.
    init?(_ agent: Meerkat_V1_Agent) {
        guard let provider = CatalogSession.provider(agent.provider) else { return nil }
        id = provider; name = agent.name; git = false
    }
}

@MainActor @Observable
public final class SessionComposer {
    public var text = ""
    public var project = "" {
        didSet { clearWorktreeUnlessGit() }
    }
    /// Run the new session in a worktree of the project; only a git project takes it.
    public var worktree = false
    public var provider = "codex" {
        // One Agent's mode, model and effort mean nothing to the other.
        didSet { if provider != oldValue { permission = nil; model = nil; effort = nil } }
    }
    /// The `PermissionMode` id to start in; nil leaves it to the Agent's own settings.
    public var permission: String?
    /// The `ModelChoice` id to start on; nil leaves it to the Agent's own settings.
    public var model: String? {
        // An effort the new model does not take goes.
        didSet { if let effort, !efforts.contains(effort) { self.effort = nil } }
    }
    /// The reasoning effort to start at, one of `efforts`; nil leaves it to the Agent's settings.
    public var effort: String?
    /// The efforts the model to start on takes: the one chosen, else the Agent's default.
    public var efforts: [String] {
        let choices = models[provider] ?? []
        let target = model.flatMap { id in choices.first { $0.id == id } } ?? choices.first { $0.isDefault }
        return target?.efforts ?? []
    }
    public private(set) var projects: [ComposerChoice] = []
    public private(set) var agents: [ComposerChoice] = []
    /// Each Agent's models by its id; an Agent the Host is still reading has none here.
    public private(set) var models: [String: [ModelChoice]] = [:]
    public private(set) var loading = false
    /// The options have been read once; reading them again, as on a return from the background,
    /// keeps showing these until the new ones replace them.
    public private(set) var loaded = false
    public private(set) var sending = false
    public private(set) var error: String?
    /// What the first message carries besides `text`, kept until the Host accepts the session.
    public private(set) var photos: [DraftPhoto] = []
    public private(set) var uploadingPhotos = false
    public private(set) var photoProgress: String?
    /// What the Host takes in photos, as `options` advertises; nil when it takes none.
    private var photoLimits: PhotoLimits?
    public var supportsPhotos: Bool { photoLimits != nil }
    public var valid: Bool {
        (!text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !photos.isEmpty) && text.utf8.count <= 16_000 && !project.isEmpty
    }
    @ObservationIgnored private let send: BridgeSendHandler
    @ObservationIgnored private var resourceUpload: PhotoTransfer.ResourceUpload?
    @ObservationIgnored private var epoch = ""
    /// The `create` sent and not yet taken, and the photos it was made from: sent again as it
    /// was, a retry can't start a second session.
    @ObservationIgnored private var pending: (create: Meerkat_V1_Create, photos: [String])?

    public convenience init(bridge: BridgeClient) {
        self.init(send: { try await bridge.send($0) })
        resourceUpload = { try await bridge.uploadPhoto($0, epoch: $1) }
    }
    init(send: @escaping BridgeSendHandler) {
        self.send = send
    }
    public func loadOptions() async {
        guard !loading else { return }
        loading = true; defer { loading = false }
        do {
            let result = try await MeerkatKit.loadOptions(send)
            guard !result.epoch.isEmpty else { throw BridgeFailure.host("invalid_response") }
            self.epoch = result.epoch
            projects = result.projects.map(ComposerChoice.init)
            agents = result.agents.compactMap(ComposerChoice.init)
            readModels(result)
            photoLimits = PhotoLimits(result)
            if !projects.contains(where: { $0.id == project }) { project = projects.first?.id ?? "" }
            clearWorktreeUnlessGit()
            if !agents.contains(where: { $0.id == provider }) { provider = agents.first?.id ?? "" }
            loaded = true; error = nil
        } catch { self.error = error.localizedDescription }
    }
    private func clearWorktreeUnlessGit() {
        if worktree, projects.first(where: { $0.id == project })?.git != true { worktree = false }
    }
    /// Reads the Agents' models again, for those the Host was still reading; leaves the rest of the
    /// composer as it is.
    public func loadModels() async {
        guard let result = try? await MeerkatKit.loadOptions(send), result.epoch == epoch else { return }
        readModels(result)
    }
    private func readModels(_ options: Meerkat_V1_OptionsResult) {
        models = Dictionary(options.agents.compactMap { agent in
            CatalogSession.provider(agent.provider).flatMap { provider in
                ModelChoice.list(options, provider: provider).map { (provider, $0) }
            }
        }, uniquingKeysWith: { first, _ in first })
    }
    /// Bytes each of `count` more photos may take: the Host's limit for one photo, and an even share
    /// of what the message has left.
    public func photoBudget(adding count: Int) -> Int {
        photoLimits?.budget(adding: count, to: photos) ?? 0
    }
    public func addPhotos(_ added: [DraftPhoto]) {
        guard !sending, photoLimits?.fits(photos + added) == true else { return }
        photos += added
    }
    public func removePhoto(_ id: String) {
        guard !sending else { return }
        photos.removeAll { $0.id == id }
    }
    public func submit() async -> CatalogSession? {
        guard valid, !sending, !epoch.isEmpty else { return nil }
        var create = Meerkat_V1_Create()
        create.project = project; create.provider = Meerkat_V1_Provider(wire: provider) ?? .unspecified
        create.text = text; create.epoch = epoch
        if let permission, PermissionMode.choices(for: provider).contains(where: { $0.id == permission }),
           let id = SessionPermission.wire(permission) {
            create.permission = id
        }
        if let model, models[provider]?.contains(where: { $0.id == model }) == true {
            create.model = model
        }
        if let effort, efforts.contains(effort) {
            create.effort = effort
        }
        if worktree, projects.first(where: { $0.id == project })?.git == true {
            create.worktree = true
        }
        let photoIDs = photos.map(\.id)
        // The same message again goes under the run it was first sent to, so the Host can tell.
        if let pending, pending.photos == photoIDs, Self.unkeyed(pending.create) == Self.unkeyed(create) {
            create.epoch = pending.create.epoch
        }
        sending = true; defer { sending = false }
        if !photos.isEmpty {
            guard let limits = photoLimits, limits.fits(photos) else {
                error = "主机暂不支持新会话带照片，请移除照片后发送文字。"; return nil
            }
            uploadingPhotos = true
            defer { uploadingPhotos = false; photoProgress = nil }
            do {
                for (index, photo) in photos.enumerated() {
                    photoProgress = "正在上传照片 \(index + 1)/\(photos.count)"
                    // A retry uploads the same photo again under its id, and gets the same attachment back.
                    create.attachments.append(try await PhotoTransfer(send: send, resourceUpload: resourceUpload).upload(photo, epoch: create.epoch, chunk: limits.chunk).id)
                }
            } catch { self.error = "照片上传失败：" + error.localizedDescription; return nil }
        }
        // Sent again unchanged, it keeps its id: the Host answers with the first receipt.
        if let pending, Self.unkeyed(pending.create, keepingEpoch: true) == Self.unkeyed(create, keepingEpoch: true) {
            create.id = pending.create.id
        } else {
            create.id = UUID().uuidString
        }
        pending = (create, photoIDs)
        do {
            let receipt = try await sendChange(send, .create(create))
            guard receipt.snapshot.hasSession, let session = CatalogSession(receipt.snapshot.session) else {
                throw BridgeFailure.host("invalid_response")
            }
            text = ""; photos = []; pending = nil; error = nil
            return session
        } catch { self.error = error.localizedDescription; return nil }
    }
    /// `create` without its id, and without its epoch and photos unless `keepingEpoch`: what
    /// the user chose.
    private static func unkeyed(_ create: Meerkat_V1_Create, keepingEpoch: Bool = false) -> Meerkat_V1_Create {
        var create = create
        create.id = ""
        if !keepingEpoch { create.epoch = ""; create.attachments = [] }
        return create
    }
}

public struct ControlledMessage: Identifiable, Equatable, Sendable {
    public let id: Int
    public let user: Bool
    public let text: String
    /// What a `fork` names to keep the session through this reply.
    public var forkID: String? = nil
    public var replyTurn: ConversationReplyTurn? = nil
    /// A user turn that is a marker, or answers questions, rather than plain text.
    public var marker: ConversationMarker? = nil
    public var answers: ConversationAnswers? = nil
    public var images: [ConversationImage] = []
}

@MainActor @Observable
public final class ControlledConversation {
    @ObservationIgnored private let refreshGate = RefreshGate()
    public private(set) var session: CatalogSession
    public private(set) var messages: [ControlledMessage] = []
    public private(set) var subagents = SubagentSnapshot()
    public private(set) var plan: AgentPlan?
    public private(set) var canSend = false
    public private(set) var running = false
    public private(set) var truncated = false
    public private(set) var notice: String?
    public private(set) var error: String?
    public private(set) var sending = false
    /// Protocol action currently awaiting a response; nil after completion or timeout.
    public private(set) var activeOperation: String?
    public private(set) var queue: [SessionInputRecord] = []
    public private(set) var pendingRequests: [SessionPendingRequest] = []
    public private(set) var approvalResults: [SessionApprovalResult] = []
    public private(set) var queuePaused = false
    /// Why the queue is paused: `stopped` when the user stopped a turn, else the Agent's failure.
    public private(set) var queuePause: HostFailure?
    /// The pause explained, as the computer says it; nil while the queue runs.
    public var queuePauseText: String? {
        guard queuePaused else { return nil }
        guard let queuePause else { return "队列已暂停" }
        return queuePause.code == "stopped" ? "由于你中断了当前响应，队列已暂停" : "队列已暂停：\(queuePause.text)"
    }
    /// The queued message whose text the composer holds for editing in place; the draft keeps it.
    public var editingQueueID: String? { draft.editingQueueID }
    /// Photos taken or picked are still being prepared for the composer, which they will join.
    public var preparingPhotos = false
    public var editingQueued: SessionInputRecord? {
        editingQueueID.flatMap { id in queue.first { $0.id == id && $0.pending } }
    }
    /// Why an edit ended without taking: the message went first. Shown until the text it kept is
    /// sent or cleared.
    public private(set) var editNotice: String?
    public private(set) var queueTruncated = false
    public private(set) var pendingUnavailableReason: String?
    public private(set) var restartWarning: String?
    public private(set) var usesCatalogMessages = false
    public private(set) var uploadingPhotos = false
    public private(set) var photoProgress: String?
    /// What the Host takes in one photo and in all of one message's photos, as `options` advertises;
    /// nil until read, or when it takes none.
    private var photoLimits: PhotoLimits?
    private var photoOptionsEpoch = ""
    public var supportsModelSelection: Bool { capabilities.setModel }
    public var supportsPhotos: Bool { photoLimits != nil && capabilities.images }
    public var photos: [DraftPhoto] { draft.photos }
    /// Bytes each of `count` more photos may take: the Host's limit for one photo, and an even share of
    /// what the message has left.
    public func photoBudget(adding count: Int) -> Int {
        photoLimits?.budget(adding: count, to: draft.photos) ?? 0
    }
    private func photosFit(_ photos: [DraftPhoto]) -> Bool { photoLimits?.fits(photos) ?? false }
    public func addPhotos(_ photos: [DraftPhoto]) {
        guard !sending, !uploadingPhotos, !hasUnconfirmedMutation, editingQueueID == nil, photosFit(draft.photos + photos) else { return }
        draft.photos += photos
    }
    public func removePhoto(_ id: String) {
        guard !sending, !uploadingPhotos, !hasUnconfirmedMutation else { return }
        draft.photos.removeAll { $0.id == id }
    }
    public private(set) var approvalReview: ApprovalReview?
    /// How the session's permission asks are decided; nil when the Host offers no choice
    /// (a session the phone may not drive).
    public private(set) var permission: SessionPermission?
    /// Which model the session runs; nil when the phone may not choose it.
    public private(set) var model: SessionModel?
    /// The models the session's Agent offers, as `options` lists them; nil until read, and while
    /// the Host is still reading them (`loadModels` asks again).
    public private(set) var models: [ModelChoice]?
    /// Which reasoning effort the session runs at; nil when the phone may not choose it.
    public private(set) var effort: SessionEffort?
    /// The worktree the session runs in; nil for a session in its project's own directory.
    public private(set) var worktree: SessionWorktree?
    public var alternativeDraftCount: Int { draft.alternativeCount }
    public func switchAlternativeDraft() {
        guard !sending, !uploadingPhotos else { return }
        draft.switchAlternative()
    }
    public var hasUnconfirmedMutation: Bool { draft.pendingMutation != nil }
    public var text: String {
        get { draft.text }
        set {
            draft.text = newValue
            if newValue.isEmpty { editNotice = nil }
        }
    }
    public var inputState: ConversationInputState {
        if !loaded { return error == nil ? .checking : .unavailable }
        if !stateValid { return .unavailable }
        if states.needsInput || states.needsApproval || !pendingRequests.isEmpty { return .needsInput }
        if canSend { return .ready }
        if canPerform(.enqueue) { return .queueAvailable }
        if running { return .running }
        if session.status == "needs_input" { return .needsInput }
        if states.readOnly || external { return .readOnly }
        return .blocked
    }
    /// Activity comes from the last confirmed control snapshot.
    public func activity(connected: Bool) -> ConversationActivity {
        return ConversationActivity(inputState: inputState, running: running, connected: connected,
                                    operation: activeOperation, hasUnconfirmedMutation: hasUnconfirmedMutation,
                                    background: states.background)
    }

    /// Catalog activity alone cannot distinguish thinking from a desktop approval wait.
    public func inlineActivity(connected: Bool) -> ConversationActivity? {
        guard stateValid else { return nil }
        let current = activity(connected: connected)
        switch current {
        case .running, .waiting, .stopping, .background: return current
        default: return nil
        }
    }

    public var unavailableReason: String? {
        sendReason.map { BridgeFailure.host($0).localizedDescription }
    }
    /// Why the Host refuses a message now; nil when it takes one.
    private var sendReason: String? { capabilities.reasons.hasSend ? capabilities.reasons.send : nil }
    /// The Host has not joined this session yet: the first message joins it, then goes.
    public var joinsOnSend: Bool { canSend && capabilities.resume }
    /// When the current turn started, on the Host's clock; nil when the Host doesn't say.
    public var runningSince: Date? { states.hasRunningSinceMs ? hostDate(states.runningSinceMs) : nil }
    /// When the oldest pending request began waiting, on the Host's clock.
    public var waitingSince: Date? { states.hasWaitingSinceMs ? hostDate(states.waitingSinceMs) : nil }
    /// The start of what `activity` shows as running or waiting.
    public func since(_ activity: ConversationActivity) -> Date? {
        switch activity {
        case .running: runningSince
        case .waiting: waitingSince
        default: nil
        }
    }
    private func hostDate(_ milliseconds: Int64) -> Date? {
        milliseconds >= 0 ? Date(timeIntervalSince1970: Double(milliseconds) / 1000) : nil
    }
    /// Read from the Host's capabilities, not `canPerform`, so it holds while a send is in flight.
    public var access: ConversationAccess? {
        guard stateValid, !canSend, !capabilities.enqueue else { return nil }
        switch sendReason {
        case "external_control_unsupported": return .heldElsewhere(heldIn)
        // A session the Host has not joined, which it cannot join now.
        case let reason? where states.readOnly:
            return .unavailable(BridgeFailure.host(reason).localizedDescription)
        default: return nil
        }
    }
    private var heldIn: SessionPlace {
        switch states.heldIn {
        case .claudeDesktop: .claudeDesktop
        case .terminal: .terminal
        default: .unknown
        }
    }
    private let draft: ConversationDraft
    private let external: Bool
    private var loaded = false
    private var stateValid = false
    private var capabilities = Meerkat_V1_Capabilities()
    private var states = Meerkat_V1_States()
    @ObservationIgnored private let send: BridgeSendHandler
    @ObservationIgnored private var resourceUpload: PhotoTransfer.ResourceUpload?
    @ObservationIgnored private var epoch = ""
    public private(set) var refreshing = false
    @ObservationIgnored private var mutationGeneration: UInt64 = 0
    /// The answers last sent that may have reached the Host, in memory only (see `answer`); read
    /// by tests.
    @ObservationIgnored private(set) var answerAttempt: Meerkat_V1_Respond?
    /// The messages as the Host sent them, and the index of the first: what a read names to
    /// be sent only what changed. No start from a Host that sends no window.
    @ObservationIgnored private var held: [Meerkat_V1_Item] = []
    @ObservationIgnored private var windowStart: UInt64?
    private var heldSince: Meerkat_V1_Since? { windowStart.flatMap { IncrementalRead.since(held, from: $0) } }
    public convenience init(session: CatalogSession, draft: ConversationDraft? = nil, external: Bool = false, bridge: BridgeClient) {
        self.init(session: session, draft: draft, external: external, send: { try await bridge.send($0) })
        resourceUpload = { try await bridge.uploadPhoto($0, epoch: $1) }
    }
    init(session: CatalogSession, draft: ConversationDraft? = nil, external: Bool = false, send: @escaping BridgeSendHandler) {
        self.session = session; self.draft = draft ?? ConversationDraft(); self.external = external
        self.send = send
    }
    public func canPerform(_ action: SessionControlAction) -> Bool {
        guard stateValid, !sending, !uploadingPhotos, !hasUnconfirmedMutation, !epoch.isEmpty else { return false }
        switch action {
        case .send: return canSend
        case .enqueue: return capabilities.enqueue
        case .interrupt: return capabilities.interrupt
        case let .cancelQueued(id): return queue.contains { $0.id == id && $0.pending }
        case let .steerQueued(id): return capabilities.steer && queue.contains { $0.id == id && $0.pending }
        case let .editQueued(id, _): return queue.contains { $0.id == id && $0.pending && !$0.textTruncated }
        case .resumeQueue: return queuePaused && !states.readOnly
        case let .respond(id, operation):
            // Starting a plan approves it too: a truncated one only after its full text.
            return capabilities.approve && pendingRequests.contains {
                $0.id == id && $0.kind == "approval" && SessionPendingRequest.operationNames.contains(operation)
                    && $0.operations.contains(operation) && !(operation != "reject" && $0.truncated)
            }
        case let .setPermission(id):
            return capabilities.setPermission
                && permission?.options.contains { $0.id == id && $0.available } == true
        case let .setModel(id):
            return capabilities.setModel && models?.contains { $0.id == id } == true
        case let .setEffort(level):
            return capabilities.setEffort && effort?.options.contains(level) == true
        }
    }
    /// Whether this session supports forking from the phone.
    public var offersFork: Bool { stateValid && !epoch.isEmpty && capabilities.fork }
    /// Every advertised reply remains selectable, independently of sending or running state.
    public var forkReplies: [ControlledMessage] {
        guard offersFork else { return [] }
        return messages.filter { !$0.user && $0.forkID != nil }
    }
    /// Running sessions branch at their latest Host-advertised completed reply.
    public var menuForkID: String? {
        guard running || ["running", "needs_input"].contains(session.status) else { return nil }
        return messages.last(where: { !$0.user && $0.forkID != nil })?.forkID
    }
    public var forkMenuTitle: String {
        running || ["running", "needs_input"].contains(session.status) ? "从最近已完成回复分叉" : "分叉会话"
    }
    /// An explicit reply, or the menu default: all history when idle, latest completed reply when busy.
    public func canFork(through forkID: String?) -> Bool {
        offersFork && (forkID != nil || menuForkID != nil || !(running || ["running", "needs_input"].contains(session.status)))
    }
    /// A Fork of this session for the phone to write the first message of.
    public func fork(through forkID: String?) -> SessionFork? {
        guard canFork(through: forkID) else { return nil }
        return SessionFork(provider: session.provider, sessionID: session.sessionID, forkID: forkID ?? menuForkID,
                           epoch: epoch, send: send)
    }
    public func openApprovalReview(_ id: String) {
        closeApprovalReview()
        guard stateValid, !sending, !uploadingPhotos, !hasUnconfirmedMutation,
              let pending = pendingRequests.first(where: { $0.id == id && $0.kind == "approval" }) else { return }
        approvalReview = ApprovalReview(pending: pending, epoch: epoch, provider: session.provider,
            sessionID: session.sessionID, send: send)
    }
    /// Requests the phone prompts for, in order.
    private var promptedRequests: [SessionPendingRequest] { pendingRequests.filter(\.actionable) }
    public var promptedRequest: SessionPendingRequest? { promptedRequests.first }
    public var promptedRequestCount: Int { promptedRequests.count }
    public func closeApprovalReview() {
        approvalReview?.invalidate()
        approvalReview = nil
    }
    public func invalidateApprovalReview() {
        approvalReview?.invalidate(message: "审批状态需要重新确认，请关闭后重新打开全文。")
    }
    /// False once it's known the Host won't take an approval of this request
    /// from the phone, so the screen can say so instead of showing a dead button.
    /// Until the full text arrives it's still possible.
    public func approvalOffered(_ id: String) -> Bool {
        guard capabilities.approve else { return false }
        guard let review = approvalReview, review.pending.id == id, review.complete else { return true }
        return review.offersApproval
    }
    /// Whether the request whose full text was read may be approved by `operation` (`approve`,
    /// or for a plan a `start_*`).
    public func canApproveReviewedRequest(_ id: String, operation: String = "approve") -> Bool {
        guard stateValid, !sending, !uploadingPhotos, !hasUnconfirmedMutation, capabilities.approve,
              let review = approvalReview, review.pending.id == id, review.allows(operation),
              review.epoch == epoch, review.provider == session.provider, review.sessionID == session.sessionID,
              pendingRequests.contains(review.pending) else { return false }
        return true
    }
    public func approveReviewedRequest(_ id: String, operation: String = "approve") async {
        guard canApproveReviewedRequest(id, operation: operation), let token = approvalReview?.token else { return }
        await submit(.respond(id, operation), reviewToken: token)
    }
    /// Declines the plan of request `id` for Claude to plan again, with what to change.
    public func keepPlanning(_ id: String, feedback: String) async {
        guard canPerform(.respond(id, "reject")), pendingRequests.contains(where: { $0.id == id && $0.plan }) else { return }
        let feedback = feedback.trimmingCharacters(in: .whitespacesAndNewlines)
        guard feedback.utf8.count <= 16_384 else { error = "修改意见过长（最多 16,384 字节）"; return }
        await submit(.respond(id, "reject"), feedback: feedback.isEmpty ? nil : feedback)
    }
    /// The Host takes answers to a question from the phone now (`capabilities.answer`).
    public var answersOffered: Bool { stateValid && capabilities.answer }
    /// Whether question request `id` can be answered now.
    public func canAnswer(_ id: String) -> Bool {
        guard stateValid, !sending, !uploadingPhotos, !hasUnconfirmedMutation, !epoch.isEmpty, capabilities.answer else { return false }
        return pendingRequests.contains { $0.id == id && $0.answerable }
    }
    /// Answers question request `id` with what `form` holds, one answer per question. Nil once
    /// the Host took them; else why not, for the form to show while it keeps the user's choices.
    ///
    /// Not kept with the draft, as other changes are, since an answer may be secret: one that
    /// may have reached the Host (a timeout, a lost connection) is held in memory only, and the
    /// same answers sent again go under its id, so the Host replays its receipt.
    public func answer(_ id: String, with form: QuestionForm) async -> String? {
        guard canAnswer(id), let pending = pendingRequests.first(where: { $0.id == id }) else {
            return "这个问题现在不能回答，请刷新状态"
        }
        guard form.questions == pending.questions else { return "问题已变化，请关闭后重新回答" }
        guard let answers = form.wire else { return "请先回答每个问题" }
        guard let provider = try? wireProvider() else { return BridgeFailure.host("invalid_response").localizedDescription }
        var respond = Meerkat_V1_Respond()
        respond.epoch = epoch; respond.provider = provider; respond.sessionID = session.sessionID
        respond.pendingID = id; respond.operation = .answer; respond.answers = answers
        respond.id = answerAttempt.flatMap { previous in
            var same = previous
            same.id = respond.id
            return same == respond ? previous.id : nil
        } ?? UUID().uuidString
        answerAttempt = respond
        refreshGate.beginOperation()
        defer { refreshGate.endOperation() }
        sending = true; activeOperation = "respond"
        defer { sending = false; activeOperation = nil }
        mutationGeneration &+= 1
        do {
            try apply(try await sendChange(send, .respond(respond)).snapshot)
            answerAttempt = nil
            return nil
        } catch {
            switch error as? BridgeFailure {
            // It may have reached the Host: the same answers go again under the same id.
            case .timedOut?, .disconnected?, .host("control_timeout")?, .host("invalid_response")?: break
            default: answerAttempt = nil
            }
            return Self.answerFailure(error)
        }
    }
    /// Why answers did not go, in words for answers where a code's own are about messages.
    private static func answerFailure(_ error: Error) -> String {
        switch error as? BridgeFailure {
        case .host("invalid_input")?: "主机未接受这些答案，请检查每个问题的回答后重试"
        case .host("stale_pending")?: "这个问题已在别处回答或已被撤回"
        case .host("control_unavailable")?: "Agent 当前无法接收回答"
        default: error.localizedDescription
        }
    }
    /// Reads the models the session's Agent offers from `options`; they stay nil while the Host is
    /// still reading them.
    public func loadModels() async {
        guard let options = try? await MeerkatKit.loadOptions(send), options.epoch == epoch else { return }
        models = ModelChoice.list(options, provider: session.provider)
    }
    public func refresh() async {
        do { try await refreshGate.acquire() } catch { return }
        defer { refreshGate.release() }
        guard !refreshing, !sending, !uploadingPhotos else { return }
        refreshing = true; defer { refreshing = false }
        let generation = mutationGeneration
        do {
            let since = heldSince
            var result = try await read(since: since)
            guard generation == mutationGeneration else { return }
            // What the reply continues changed meanwhile, or it does not continue it: read it whole.
            if since != nil, heldSince != since || IncrementalRead.merge(held: held, reply: result, keepingEarlier: false) == nil {
                result = try await read(since: nil)
                guard generation == mutationGeneration else { return }
            }
            try apply(result)
            if capabilities.images && photoOptionsEpoch != epoch {
                photoLimits = nil
                do {
                    let options = try await MeerkatKit.loadOptions(send)
                    guard generation == mutationGeneration else { return }
                    if options.epoch == epoch {
                        photoLimits = PhotoLimits(options)
                        photoOptionsEpoch = epoch
                    }
                } catch { self.error = error.localizedDescription }
            }
            await reconcileRecords(snapshotIDs: Set(result.queue.map(\.id)), generation: generation)
        } catch is CancellationError {} catch {
            guard generation == mutationGeneration else { return }
            invalidateApprovalReview()
            self.error = error.localizedDescription
            canSend = false; stateValid = false
        }
    }
    /// The session's snapshot, only what follows `since` of its messages.
    private func read(since: Meerkat_V1_Since?) async throws -> Meerkat_V1_Snapshot {
        var read = Meerkat_V1_Conversation()
        read.provider = try wireProvider(); read.sessionID = session.sessionID
        if let since { read.since = since }
        guard case let .conversation(snapshot) = try await sendControl(send, .conversation(read)) else {
            throw BridgeFailure.host("invalid_response")
        }
        return snapshot
    }
    private func wireProvider() throws -> Meerkat_V1_Provider {
        guard let provider = Meerkat_V1_Provider(wire: session.provider) else { throw BridgeFailure.host("invalid_response") }
        return provider
    }
    /// The queued message `id` can be loaded into the composer to edit: the composer is empty, and
    /// no photos are on their way to it, so nothing in it would be replaced.
    public func canBeginEditing(_ id: String) -> Bool {
        canPerform(.editQueued(id, "")) && text.isEmpty && photos.isEmpty && !preparingPhotos
    }
    /// Loads the queued message `id` into the composer; sending it then edits the message in place.
    public func beginEditing(_ id: String) {
        guard canBeginEditing(id), let item = queue.first(where: { $0.id == id }) else { return }
        draft.editingQueueID = id; text = item.text
    }
    /// Leaves the queued message as it was and empties the composer.
    public func cancelEditing() {
        guard editingQueueID != nil else { return }
        draft.editingQueueID = nil; text = ""
    }
    public func send() async { await perform(.send) }
    public func perform(_ action: SessionControlAction) async {
        guard canPerform(action) else { return }
        await submit(action)
    }
    private func submit(_ action: SessionControlAction, reviewToken: String? = nil, feedback: String? = nil) async {
        guard let provider = try? wireProvider() else { return }
        /// The change `T` to this session, under a new id.
        func change<T: SessionChange>(_ fill: (inout T) -> Void = { _ in }) -> T {
            var change = T()
            change.id = UUID().uuidString; change.epoch = epoch; change.provider = provider; change.sessionID = session.sessionID
            fill(&change)
            return change
        }
        var revision: UInt64?
        var selectedPhotoIDs: [String]?
        let kind: Meerkat_V1_ControlRequest.OneOf_Kind
        switch action {
        case .send, .enqueue:
            guard (!text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !photos.isEmpty), text.utf8.count <= 16_000 else { return }
            guard photos.isEmpty || supportsPhotos else { error = "此会话暂不支持照片，请移除照片后发送文字。"; return }
            let text = text; revision = draft.revision
            var attachments: [String] = []
            if !photos.isEmpty {
                let selected = photos
                selectedPhotoIDs = selected.map(\.id)
                guard photosFit(selected) else { return }
                mutationGeneration &+= 1
                refreshGate.beginOperation()
                uploadingPhotos = true
                defer { uploadingPhotos = false; photoProgress = nil; refreshGate.endOperation() }
                do {
                    for (index, photo) in selected.enumerated() {
                        photoProgress = "正在上传照片 \(index + 1)/\(selected.count)"
                        let attachment = try await PhotoTransfer(send: send, resourceUpload: resourceUpload).upload(photo, epoch: epoch, chunk: photoLimits?.chunk ?? 0)
                        attachments.append(attachment.id)
                    }
                } catch { self.error = "照片上传失败：" + error.localizedDescription; return }
            }
            if action == .send {
                kind = .send(change { (send: inout Meerkat_V1_Send) in send.text = text; send.attachments = attachments })
            } else {
                kind = .enqueue(change { (enqueue: inout Meerkat_V1_Enqueue) in enqueue.text = text; enqueue.attachments = attachments })
            }
        case let .cancelQueued(id): kind = .cancelQueued(change { $0.queueID = id })
        case let .steerQueued(id): kind = .steer(change { $0.queueID = id })
        case let .editQueued(id, text):
            let images = queue.first { $0.id == id }?.imageCount ?? 0
            guard (!text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || images > 0), text.utf8.count <= 16_000 else { return }
            kind = .editQueued(change { $0.queueID = id; $0.text = text })
            // The composer empties once the text it holds is saved.
            if text == self.text { revision = draft.revision }
        case let .respond(id, operation):
            guard let operation = SessionPendingRequest.operation(operation) else { return }
            kind = .respond(change { (respond: inout Meerkat_V1_Respond) in
                respond.pendingID = id; respond.operation = operation
                if let reviewToken { respond.reviewToken = reviewToken }
                if let feedback { respond.feedback = feedback }
            })
            invalidateApprovalReview()
        case let .setPermission(option):
            guard let id = SessionPermission.wire(option) else { return }
            kind = .setPermission(change { $0.option = id })
        case let .setModel(option): kind = .setModel(change { $0.option = option })
        case let .setEffort(option): kind = .setEffort(change { $0.option = option })
        case .interrupt: kind = .interrupt(change())
        case .resumeQueue: kind = .resumeQueue(change())
        }
        draft.pendingMutation = PendingControlMutation(kind, draftRevision: revision, photoIDs: selectedPhotoIDs)
        await retryMutation()
    }
    /// Explicit only: timeout/disconnect never triggers an automatic replay.
    public func retryMutation() async {
        guard !sending, !uploadingPhotos, let mutation = draft.pendingMutation, let change = mutation.change else { return }
        refreshGate.beginOperation()
        defer { refreshGate.endOperation() }
        sending = true; activeOperation = mutation.operation
        defer { sending = false; activeOperation = nil }
        mutationGeneration &+= 1
        do {
            try apply(try await sendChange(send, change).snapshot)
            if let revision = mutation.draftRevision, draft.revision == revision { text = "" }
            if let ids = mutation.photoIDs { draft.photos.removeAll { ids.contains($0.id) } }
            if mutation.operation == "edit_queued" { draft.editingQueueID = nil; editNotice = nil }
            // A message the restarted computer took: the user has moved on from the old ones.
            if ["send", "enqueue"].contains(mutation.operation) { restartWarning = nil }
            draft.pendingMutation = nil
        } catch {
            // The message went before the edit reached it; the text stays, to send on its own.
            if mutation.operation == "edit_queued", error as? BridgeFailure == .host("queue_item_not_pending") {
                draft.pendingMutation = nil; draft.editingQueueID = nil; editNotice = "已发出，未修改"
                return
            }
            self.error = error.localizedDescription
            if let failure = error as? BridgeFailure {
                switch failure {
                case .timedOut, .disconnected, .host("control_timeout"), .host("invalid_response"): break
                case .host("host_restarted"):
                    restartWarning = "主机已重启，旧消息和队列状态未知；请核对主机记录，不要直接重发。"
                default: draft.pendingMutation = nil
                }
            }
        }
    }
    /// User has checked desktop history; this forgets only the local retry body.
    public func discardUnconfirmedMutation() { draft.pendingMutation = nil; restartWarning = nil }
    /// User has checked desktop history for the messages the restart may have lost.
    public func dismissRestartWarning() { restartWarning = nil }
    private func reconcileRecords(snapshotIDs: Set<String>, generation: UInt64) async {
        let unresolved = queue.filter {
            !snapshotIDs.contains($0.id) && $0.unresolved
        }
        for record in unresolved {
            guard !sending, generation == mutationGeneration else { return }
            do {
                var read = Meerkat_V1_MessageRequest()
                read.provider = try wireProvider(); read.sessionID = session.sessionID; read.messageID = record.id
                guard case let .message(reply) = try await sendControl(send, .message(read)) else {
                    throw BridgeFailure.host("invalid_response")
                }
                guard generation == mutationGeneration, reply.epoch == epoch,
                      reply.message.id == record.id else { return }
                if let index = draft.trackedRecords.firstIndex(where: { $0["id"].string == record.id }),
                   case var .object(fields) = draft.trackedRecords[index] {
                    fields.merge(SessionInputRecord.update(reply.message)) { _, new in new }
                    draft.trackedRecords[index] = .object(fields)
                    queue = draft.trackedRecords.compactMap(SessionInputRecord.init)
                }
            } catch {
                guard generation == mutationGeneration else { return }
                self.error = "较早消息的结果暂未确认：" + error.localizedDescription
            }
        }
    }
    private func apply(_ result: Meerkat_V1_Snapshot) throws {
        guard result.hasSession, let session = CatalogSession(result.session), result.hasCapabilities else {
            throw BridgeFailure.host("invalid_response")
        }
        let epoch = result.epoch
        let nextPending = result.pending.compactMap(SessionPendingRequest.init)
        if let review = approvalReview,
           review.epoch != epoch || review.provider != session.provider || review.sessionID != session.sessionID || !nextPending.contains(review.pending) {
            invalidateApprovalReview()
        }
        // Answers to a question no longer waiting can't go again: forget them, secrets and all.
        if let attempt = answerAttempt, attempt.epoch != epoch || !nextPending.contains(where: { $0.id == attempt.pendingID }) {
            answerAttempt = nil
        }
        // Only what the phone sent and has not seen reach the provider can be lost to a restart.
        if (!self.epoch.isEmpty && self.epoch != epoch) || (!draft.trackedEpoch.isEmpty && draft.trackedEpoch != epoch),
           draft.pendingMutation != nil || draft.trackedRecords.contains(where: { SessionInputRecord($0)?.undelivered == true }) {
            restartWarning = "主机已重启，旧消息和队列状态未知；请核对主机记录，不要直接重发。"
        }
        self.session = session; self.epoch = epoch
        // A reply that says where its messages start may send only those after what is held.
        let items: [Meerkat_V1_Item]
        if result.hasMessagesFrom {
            guard let merged = IncrementalRead.merge(held: held, reply: result, keepingEarlier: false) else {
                throw BridgeFailure.host("invalid_response")
            }
            items = merged
        } else {
            items = result.messages
        }
        held = items; windowStart = result.hasMessagesStart ? result.messagesStart : nil
        subagents = SubagentSnapshot(result.subagents)
        plan = AgentPlan(result.plan)
        let turns = ConversationReplyTurn.collect(items)
        messages = items.compactMap { item in
            // An append is merged into the message it grows; an item of another kind shows nothing here.
            guard case let .message(message)? = item.kind, let id = Int(exactly: item.index) else { return nil }
            // A role this build doesn't know reads as a reply: its text says it all.
            let user = message.role == .user
            var marker: ConversationMarker?, answers: ConversationAnswers?
            if user {
                switch message.body {
                case let .notice(notice)?: marker = ConversationMarker(notice)
                case let .answers(given)?: answers = ConversationAnswers(given)
                default: break
                }
            }
            return ControlledMessage(id: id, user: user, text: message.text, forkID: message.hasForkID ? message.forkID : nil,
                                     replyTurn: turns[item.index], marker: marker, answers: answers,
                                     images: user ? ConversationImage.list(message, index: item.index, provider: session.provider,
                                                                           sessionID: session.sessionID) : [])
        }
        loaded = true; stateValid = true
        capabilities = result.capabilities
        states = result.states
        running = result.running || states.running
        canSend = capabilities.send && !running
        truncated = result.truncated
        notice = result.hasNotice ? result.notice : nil
        error = result.hasExecutionError ? HostFailure(result.executionError)?.text : nil
        usesCatalogMessages = result.messagesSource == .catalogDetail
        let latestRecords = result.queue.map(SessionInputRecord.value)
        let ids = Set(result.queue.map(\.id))
        queuePaused = result.queuePaused; queueTruncated = result.queueTruncated
        queuePause = result.hasQueuePause ? HostFailure(result.queuePause) : nil
        // The Host lists every message still queued, then the phone's receipts. One last seen
        // queued that it lists nowhere has left the queue and has no receipt: it was queued on the
        // computer, and goes.
        let sameRun = draft.trackedEpoch == epoch
        let previous = sameRun ? draft.trackedRecords.filter {
            !ids.contains($0["id"].string ?? "") && (queueTruncated || $0["status"].string != "queued")
        } : []
        draft.trackedEpoch = epoch
        draft.trackedRecords = Array((latestRecords + previous).prefix(64))
        queue = draft.trackedRecords.compactMap(SessionInputRecord.init)
        // The message being edited went as it was. A restarted computer lost it instead, as
        // `restartWarning` says, and numbers its queue afresh: the same id may name another message.
        if editingQueueID != nil, !sameRun || editingQueued == nil {
            draft.editingQueueID = nil; editNotice = sameRun ? "已发出，未修改" : nil
        }
        pendingRequests = nextPending
        approvalResults = result.approvalResults.compactMap(SessionApprovalResult.init)
        pendingUnavailableReason = result.hasPendingUnavailableReason ? result.pendingUnavailableReason : nil
        permission = result.hasPermission ? SessionPermission(result.permission) : nil
        model = result.hasModel ? SessionModel(result.model) : nil
        effort = result.hasEffort ? SessionEffort(result.effort) : nil
        worktree = result.hasWorktree ? SessionWorktree(result.worktree) : nil
    }
}

/// A change to one session: what every such request carries besides its own fields.
protocol SessionChange {
    init()
    var id: String { get set }
    var epoch: String { get set }
    var provider: Meerkat_V1_Provider { get set }
    var sessionID: String { get set }
}

extension Meerkat_V1_Send: SessionChange {}
extension Meerkat_V1_Enqueue: SessionChange {}
extension Meerkat_V1_CancelQueued: SessionChange {}
extension Meerkat_V1_ResumeQueue: SessionChange {}
extension Meerkat_V1_Steer: SessionChange {}
extension Meerkat_V1_EditQueued: SessionChange {}
extension Meerkat_V1_Interrupt: SessionChange {}
extension Meerkat_V1_Respond: SessionChange {}
extension Meerkat_V1_SetPermission: SessionChange {}
extension Meerkat_V1_SetModel: SessionChange {}
extension Meerkat_V1_SetEffort: SessionChange {}
