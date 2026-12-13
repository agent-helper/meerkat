import MeerkatKit
import SwiftUI

/// Both catalog and controlled details share the same local editing experience.
struct ConversationInputBar: View {
    @Binding var text: String
    let state: ConversationInputState
    let connected: Bool
    var sending = false
    var submissionAllowed: Bool? = nil
    var queuesInput = false
    var placeholder = "继续发送消息"
    var sendLabel = "发送消息"
    var initiallyFocused = false
    /// Focuses the field each time this takes a new value, as when a queued message is loaded to edit.
    var focusKey: String?
    var onOpen: (() -> Void)?
    var stopping = false
    var stopAllowed = false
    var onStop: (() -> Void)?
    /// The message's photos, shown in the field above the text, then those still being prepared.
    var photos: [DraftPhoto] = []
    var pendingPhotos: [PendingPhoto] = []
    /// Nil while the photos can't be changed, such as during sending.
    var removePhoto: ((String) -> Void)?
    /// Opens what "+" adds (`ComposerAddSheet`), given where a photo added then shows in the
    /// window; nil hides "+".
    var onAdd: ((CGRect) -> Void)?
    /// What "+" opened is showing; the keyboard comes back once it closes.
    var adding = false
    /// Follows whether the field is open, for what lines up with it above.
    var opened: Binding<Bool>?
    var onSend: () -> Void = {}
    @Environment(\.verticalSizeClass) private var verticalSizeClass
    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// "+" and send are one button each, moving between the field's row and the row beneath it.
    @Namespace private var controls
    @State private var expanded = false
    /// The caret waits for the field to finish opening, rather than blinking in the single row.
    @State private var caretShown = true
    @FocusState private var focused: Bool
    /// The keyboard was up when "+" was tapped.
    @State private var refocusAfterAdd = false
    /// The field's glass, in the window.
    @State private var glass = CGRect.zero

    private var oversized: Bool { text.utf8.count > 16_000 }
    private var compact: Bool { onOpen != nil || (!focused && !hasInput) }
    /// A landscape phone leaves about 90 pt between the navigation bar and the keyboard, less than
    /// two rows take: the second row's controls join the field's, which grows to two lines at most.
    private var oneRow: Bool { verticalSizeClass == .compact && !typeSize.isAccessibilitySize }
    private var hasInput: Bool {
        !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !photos.isEmpty || !pendingPhotos.isEmpty
    }
    private var canSend: Bool {
        connected && (submissionAllowed ?? state.canSend) && !sending && !oversized
            && hasInput
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if oversized {
                Text("内容超过 16,000 bytes（当前 \(text.utf8.count)）· 请缩短后发送")
                    .font(.caption).foregroundStyle(InterfaceStyle.failure)
            }
            VStack(alignment: .leading, spacing: 4) {
                if !photos.isEmpty || !pendingPhotos.isEmpty {
                    DraftPhotoStrip(photos: photos, pending: pendingPhotos, remove: removePhoto)
                }
                HStack(alignment: .bottom, spacing: 4) {
                    if !twoRows { add.matchedGeometryEffect(id: "add", in: controls) }
                    // Keep one TextField at the same structural position while focus changes.
                    // Replacing the focused field made focus and compact layout invalidate each other.
                    TextField(queuesInput && focused ? "排队至本轮结束后…" : placeholder, text: $text, axis: .vertical)
                        .font(.body).lineLimit(oneRow ? 1...2 : 1...4).focused($focused)
                        // Open, the row of controls follows close below the text.
                        .padding(.top, 8).padding(.bottom, twoRows ? 2 : 8)
                        .padding(.leading, onAdd == nil || twoRows ? 8 : 0)
                        .tint(caretShown ? .secondary : .clear)
                        .accessibilityLabel("消息输入框")
                    if oneRow && !compact { secondaryControls }
                    if !twoRows { primaryAction.matchedGeometryEffect(id: "primary", in: controls) }
                }
                .tint(.secondary)
                .padding(4)
                // Below the field, as the official apps have it: "+" and the controls on the left,
                // send or stop on the right.
                if twoRows {
                    HStack(spacing: 4) {
                        add.matchedGeometryEffect(id: "add", in: controls)
                        secondaryControls
                        Spacer(minLength: 0)
                        primaryAction.matchedGeometryEffect(id: "primary", in: controls)
                    }
                    .tint(.secondary).padding(.horizontal, 4).padding(.bottom, 4)
                }
            }
            .modifier(ComposerGlassSurface())
            .background {
                GeometryReader { geometry in
                    Color.clear
                        .onAppear { glass = geometry.frame(in: .global) }
                        .onChange(of: geometry.frame(in: .global)) { _, frame in glass = frame }
                }
            }
        }
        .frame(maxWidth: 680)
        .padding(.horizontal, Self.inset(open: twoRows))
        .padding(.top, 8).padding(.bottom, 6)
        .frame(maxWidth: .infinity)
        // The field opens and closes with the keyboard, over about as long, rather than at once.
        .animation(reduceMotion ? nil : .smooth(duration: Self.opening), value: twoRows)
        .task(id: twoRows) {
            guard twoRows, !reduceMotion else { caretShown = true; return }
            caretShown = false
            try? await Task.sleep(for: .seconds(Self.opening))
            caretShown = true
        }
        .onChange(of: twoRows, initial: true) { _, open in opened?.wrappedValue = open }
        .overlay {
            if let onOpen {
                Button(action: onOpen) { Color.clear.contentShape(Rectangle()) }
                    .buttonStyle(.plain)
                    .accessibilityLabel("开始一个新会话")
            }
        }
        .task { if initiallyFocused { focused = true } }
        .onChange(of: focusKey) { _, key in if key != nil { focused = true } }
        .onChange(of: adding) { _, adding in
            guard !adding, refocusAfterAdd else { return }
            refocusAfterAdd = false
            focused = true
        }
        .sheet(isPresented: $expanded) {
            NavigationStack {
                TextEditor(text: $text).font(.body).padding(16)
                    .accessibilityLabel("展开的消息输入框")
                    .navigationTitle("编辑指令").navigationBarTitleDisplayMode(.inline)
                    .toolbar {
                        ToolbarItem(placement: .confirmationAction) {
                            Button("完成") { expanded = false }
                        }
                    }
            }
        }
    }

    /// The field has a row of controls beneath it; a landscape phone has room for one row only.
    private var twoRows: Bool { !compact && !oneRow }
    /// How long the field takes to open or close.
    static let opening: Double = 0.4
    /// The field's distance from the screen's sides. Open, with its row of controls, it nears the
    /// edges as Codex's does; the single row keeps its inset.
    static func inset(open: Bool) -> CGFloat {
        open ? InterfaceStyle.Spacing.medium : InterfaceStyle.Spacing.page + 12
    }

    /// Where a photo added now shows: the strip's next slot. A first photo adds the strip above
    /// the text, and the row beneath it when the field is a single row; the field grows upward.
    private var landing: CGRect {
        let count = photos.count + pendingPhotos.count
        let grows: CGFloat = count == 0 ? 80 + (compact && !oneRow ? 52 : 0) : 0
        return CGRect(x: glass.minX + 12 + CGFloat(count) * 72, y: glass.minY - grows + 12, width: 64, height: 64)
    }

    @ViewBuilder private var add: some View {
        if let onAdd {
            Button {
                // Read before the keyboard goes: it comes back, and the field with it, as the sheet closes.
                let landing = landing
                refocusAfterAdd = focused
                focused = false; onAdd(landing)
            } label: {
                Image(systemName: "plus").frame(width: 44, height: 44)
            }
            .disabled(sending)
            .accessibilityLabel("添加照片或选择权限")
        }
    }

    @ViewBuilder private var primaryAction: some View {
        if let onStop, !hasInput || stopping {
            Button(action: onStop) {
                if stopping {
                    ProgressView().frame(width: 44, height: 44)
                } else {
                    Image(systemName: "stop.fill").frame(width: 44, height: 44)
                }
            }
            .buttonStyle(SendMessageStyle())
            .disabled(!stopAllowed)
            .accessibilityLabel(stopping ? "正在停止" : "停止执行")
            .accessibilityHint("请求主机停止当前执行，草稿会保留")
        } else {
            Button {
                focused = false
                onSend()
            } label: {
                SendMessageLabel(sending: sending)
            }
            .buttonStyle(SendMessageStyle())
            .disabled(!canSend)
            .accessibilityLabel(queuesInput ? "排入下一轮" : sendLabel)
        }
    }

    /// Opening the full editor: in the row beneath the field, or beside it in landscape.
    private var secondaryControls: some View {
        Button {
            focused = false; expanded = true
        } label: {
            // Corner to corner, the arrows read a size larger than "+" at the same point size.
            Image(systemName: "arrow.up.left.and.arrow.down.right").font(.subheadline)
                .frame(width: 44, height: 44)
        }.accessibilityLabel("展开编辑")
    }
}

private struct ComposerGlassSurface: ViewModifier {
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency

    @ViewBuilder
    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: 24, style: .continuous)
        if reduceTransparency {
            content.background(InterfaceStyle.contentSurface, in: shape)
                .overlay(shape.strokeBorder(.primary.opacity(0.08)).allowsHitTesting(false))
        } else if #available(iOS 26.0, *) {
            content.glassEffect(.regular, in: shape)
        } else {
            content.background(.ultraThinMaterial, in: shape)
                .overlay(shape.strokeBorder(.primary.opacity(0.08)).allowsHitTesting(false))
        }
    }
}


/// The messages waiting in the session's queue, oldest first, each to steer, edit or delete. They
/// end the conversation, after the turn they wait for, and scroll with it; a paused queue says
/// why above them.
struct QueuedMessages: View {
    @Bindable var store: ControlledConversation
    let connected: Bool
    /// Shows the end of the conversation, where a steered message goes.
    var onSteer: () -> Void = {}
    /// The queued message whose 「引导」 is on its way.
    @State private var steering: String?

    var body: some View {
        let queued = store.queue.filter(\.pending)
        if !queued.isEmpty || store.queuePauseText != nil {
            VStack(alignment: .trailing, spacing: 12) {
                if let pause = store.queuePauseText { queuePause(pause) }
                ForEach(queued) { queuedMessage($0) }
            }
            .frame(maxWidth: .infinity, alignment: .trailing)
        }
    }

    private func queuePause(_ text: String) -> some View {
        HStack(spacing: 8) {
            Label(text, systemImage: "pause.circle")
                .font(.footnote).foregroundStyle(.secondary)
                .frame(maxWidth: .infinity, alignment: .leading)
            resumeQueue
        }
    }

    private var resumeQueue: some View {
        Button { Task { await store.perform(.resumeQueue) } } label: {
            HStack(spacing: 6) {
                if store.activeOperation == "resume_queue" { ProgressView().controlSize(.small) }
                else { Image(systemName: "play.fill") }
                Text("继续")
            }
        }
        .buttonStyle(SessionActionStyle())
        .disabled(!connected || !store.canPerform(.resumeQueue))
        .accessibilityHint("让队列接着按顺序发送")
    }

    private func queuedMessage(_ item: SessionInputRecord) -> some View {
        // The message being edited stays in its place, and goes only by being saved or as it is.
        let editing = store.editingQueueID == item.id
        let photos = item.imageCount > 0 && !item.text.isEmpty ? " · \(item.imageCount) 张照片" : ""
        return VStack(alignment: .trailing, spacing: 6) {
            HStack(spacing: 6) {
                Label((editing ? "正在编辑" : "排队中") + photos,
                      systemImage: editing ? "pencil" : "text.line.first.and.arrowtriangle.forward")
                Button { steer(item.id) } label: {
                    HStack(spacing: 6) {
                        if steering == item.id { ProgressView().controlSize(.small) }
                        else { Image(systemName: "arrow.turn.down.right") }
                        Text("引导")
                    }
                }
                .buttonStyle(SessionActionStyle())
                .disabled(!connected || !store.canPerform(.steerQueued(item.id)) || editing)
                .accessibilityHint("现在交给 Agent：正在执行时并入这一轮，否则立即发出")
                Menu {
                    // The Host cut a long one short; it is edited on the computer.
                    if !item.textTruncated {
                        Button("编辑", systemImage: "pencil") { store.beginEditing(item.id) }
                            .disabled(!connected || !store.canBeginEditing(item.id))
                    }
                    Button("删除", systemImage: "trash", role: .destructive) {
                        Task { await store.perform(.cancelQueued(item.id)) }
                    }.disabled(!connected || !store.canPerform(.cancelQueued(item.id)) || editing)
                } label: {
                    Image(systemName: "ellipsis").frame(width: 44, height: 44)
                }
                .accessibilityLabel("排队消息操作")
            }.font(.caption).foregroundStyle(.secondary)
            // All of it, as the conversation shows a message; set apart from those sent by its surface.
            Text(item.text.isEmpty ? "\(item.imageCount) 张照片" : item.text)
                .font(.body).padding(.horizontal, 16).padding(.vertical, 10)
                .background(InterfaceStyle.contentSurface, in: RoundedRectangle(cornerRadius: 22))
                .textSelection(.enabled)
                .padding(.leading, 24)
            // Why it was last refused, such as a steer the Agent turned down: it waits again.
            if let error = item.errorText {
                Text(error).font(.caption).foregroundStyle(InterfaceStyle.failure)
                    .multilineTextAlignment(.trailing).textSelection(.enabled)
            }
        }.frame(maxWidth: .infinity, alignment: .trailing)
    }

    private func steer(_ id: String) {
        steering = id
        onSteer()
        Task {
            await store.perform(.steerQueued(id))
            steering = nil
        }
    }
}

/// Operations are gated both by capabilities and the pending item's allowlist.
struct SessionControlPanel: View {
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Bindable var store: ControlledConversation
    let connected: Bool
    let offline: Bool
    /// Opens a Fork of the session from its card, while somewhere else holds it.
    var onFork: (() -> Void)? = nil
    var onSubmit: () -> Void = {}
    @State private var adding = false
    /// Where a photo added through "+" shows, for a shot to shrink into.
    @State private var landing = CGRect.zero
    /// Photos taken or picked that are still being prepared.
    @State private var pendingPhotos: [PendingPhoto] = []
    @State private var photoError: String?
    /// The first confirmed state isn't a change to the session, so its card appears without animating.
    @State private var stateConfirmed = false
    /// Why the mode the picker sent did not take, said in the picker.
    @State private var modeError: String?
    /// Why the model the picker sent did not take, said in the picker.
    @State private var modelError: String?
    /// The question request the form sheet answers.
    @State private var answering: AnsweringQuestion?
    /// What the user has answered so far, by question request: kept while the question waits,
    /// so closing the form loses nothing, and in memory only, since an answer may be secret.
    @State private var questionForms: [String: QuestionForm] = [:]
    /// Photos can go with the next message now; a queued message's photos can't be changed.
    private var takesPhotos: Bool {
        store.supportsPhotos && !offline && !store.hasUnconfirmedMutation && (store.canPerform(.send) || enqueue)
            && store.editingQueueID == nil
    }
    private var removePhoto: ((String) -> Void)? {
        if store.sending || store.uploadingPhotos || store.hasUnconfirmedMutation || !pendingPhotos.isEmpty { return nil }
        return { store.removePhoto($0) }
    }
    private var onAdd: ((CGRect) -> Void)? {
        guard takesPhotos || store.permission != nil || store.model != nil else { return nil }
        return { modeError = nil; modelError = nil; landing = $0; adding = true }
    }
    /// How the session's actions are approved, when the Host lets the phone choose.
    private var mode: ComposerAddSheet.Mode? {
        store.permission.map { permission in
            ComposerAddSheet.Mode(title: PermissionMode.pickerTitle(for: store.session.provider),
                rows: PermissionRow.offered(permission), selected: permission.selected,
                note: permission.nextTurn ? "选择后从下一条消息起生效。" : nil,
                error: modeError ?? permission.errorText,
                busy: store.sending || !connected || store.hasUnconfirmedMutation, choose: chooseMode)
        }
    }
    private func chooseMode(_ id: String) async -> Bool {
        modeError = nil
        let before = store.error
        await store.perform(.setPermission(id))
        if store.hasUnconfirmedMutation || (store.error != nil && store.error != before) {
            modeError = store.error ?? "操作结果未确认，请关闭后在会话中核对上次操作。"
            return false
        }
        return true
    }
    private var isAntigravity: Bool { store.session.provider == "antigravity" }

    /// Which model the session runs, when the Host lets the phone choose.
    private var model: ComposerAddSheet.Model? {
        store.model.map { model in
            let effort = store.effort
            return ComposerAddSheet.Model(rows: store.models, selected: model.selected,
                title: ComposerAddSheet.Model.title(model.title(in: store.models), effort: isAntigravity && model.selected != nil ? nil : effort?.selected),
                note: model.nextTurn ? "选择后从下一条消息起生效。" : nil,
                error: modelError ?? model.errorText ?? effort?.errorText,
                busy: store.sending || !connected || store.hasUnconfirmedMutation,
                choose: chooseModel, load: { await store.loadModels() },
                efforts: effort?.options ?? [], effortSelected: effort?.selected, chooseEffort: chooseEffort)
        }
    }
    private func chooseEffort(_ level: String) async -> Bool {
        modelError = nil
        if level == store.effort?.selected { return true }
        let before = store.error
        await store.perform(.setEffort(level))
        if store.hasUnconfirmedMutation || (store.error != nil && store.error != before) {
            modelError = store.error ?? "操作结果未确认，请关闭后在会话中核对上次操作。"
            return false
        }
        return true
    }
    private func chooseModel(_ id: String) async -> Bool {
        modelError = nil
        // Already the one in use, with nothing else on its way.
        if id == store.model?.selected { return true }
        let before = store.error
        await store.perform(.setModel(id))
        if store.hasUnconfirmedMutation || (store.error != nil && store.error != before) {
            modelError = store.error ?? "操作结果未确认，请关闭后在会话中核对上次操作。"
            return false
        }
        return true
    }
    /// A card rises in place of what it replaces, which leaves at once instead of showing beneath it.
    private var cardTransition: AnyTransition {
        .asymmetric(insertion: reduceMotion ? .opacity : .move(edge: .bottom).combined(with: .opacity), removal: .identity)
    }
    private var cardAnimation: Animation? { reduceMotion || !stateConfirmed ? nil : .snappy }
    /// Requests only the computer can handle; the ones the phone can act on get the card.
    private var computerPending: [SessionPendingRequest] { store.pendingRequests.filter { !$0.actionable } }
    private var enqueue: Bool { !store.canSend && store.canPerform(.enqueue) }
    var body: some View {
        let prompted = store.promptedRequest
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 6) {
                if let warning = store.restartWarning {
                    HStack(spacing: 8) {
                        Label(warning, systemImage: "exclamationmark.triangle").font(.footnote).foregroundStyle(InterfaceStyle.warning)
                            .frame(maxWidth: .infinity, alignment: .leading)
                        // An operation still unconfirmed has 「已核对，放弃重试」 below, which clears this too.
                        if !store.hasUnconfirmedMutation {
                            Button("知道了") { store.dismissRestartWarning() }
                                .font(.footnote.weight(.semibold)).foregroundStyle(.primary)
                                .modifier(MinimumActionTarget())
                                .accessibilityHint("已核对主机记录，隐藏这条提示")
                        }
                    }
                }
                // The card shows the error itself, next to the request it is about.
                if let error = store.error, prompted == nil {
                    Text(error).font(.footnote).foregroundStyle(InterfaceStyle.failure).textSelection(.enabled)
                    Button { Task { await store.refresh() } } label: {
                        if store.refreshing { HStack { ProgressView(); Text("刷新中…") } }
                        else { Label("刷新状态", systemImage: "arrow.clockwise") }
                    }
                    .buttonStyle(SessionActionStyle())
                    .disabled(!connected || store.refreshing || store.sending || store.uploadingPhotos)
                }
                if store.alternativeDraftCount > 0 && prompted == nil {
                    Button("切换另一份本地草稿（\(store.alternativeDraftCount)）") { store.switchAlternativeDraft() }
                        .font(.footnote).disabled(store.sending || store.uploadingPhotos || !pendingPhotos.isEmpty)
                    Text("此会话合并了不同入口的草稿，切换会保留当前内容和未确认操作。").font(.caption).foregroundStyle(.secondary)
                }
                if store.hasUnconfirmedMutation && !store.sending {
                    Text("上次操作结果未确认，请先核对，避免重复提交。").font(.footnote)
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 8) { retryButtons }
                        VStack(alignment: .leading, spacing: 8) { retryButtons }
                    }.buttonStyle(SessionActionStyle())
                }
                computerOnlyStatus
                if let worktree = store.worktree {
                    if worktree.state == .creating {
                        HStack(spacing: 8) {
                            ProgressView().controlSize(.small)
                            Text("正在创建 worktree…").font(.footnote).foregroundStyle(.secondary)
                        }
                        .accessibilityElement(children: .combine)
                    } else if worktree.state == .failed {
                        VStack(alignment: .leading, spacing: 2) {
                            Label("无法创建 worktree：\(worktree.error?.message ?? worktree.error?.code ?? "未知错误")",
                                  systemImage: "exclamationmark.triangle")
                                .font(.footnote).foregroundStyle(InterfaceStyle.warning)
                                .textSelection(.enabled)
                            Text("这个会话无法继续，请另建新会话。").font(.caption).foregroundStyle(.secondary)
                        }
                    }
                }
                // A mode or model chosen elsewhere (the computer, or a refused one) that did not take.
                if let error = store.permission?.errorText, prompted == nil {
                    Label(error, systemImage: "exclamationmark.circle")
                        .font(.footnote).foregroundStyle(InterfaceStyle.warning)
                }
                if let error = store.model?.errorText ?? store.effort?.errorText, prompted == nil {
                    Label(error, systemImage: "exclamationmark.circle")
                        .font(.footnote).foregroundStyle(InterfaceStyle.warning)
                }
                if store.canPerform(.interrupt) || store.sending {
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 8) { actionButtons }
                        VStack(alignment: .leading, spacing: 8) { actionButtons }
                    }
                    .buttonStyle(SessionActionStyle())
                }
            }.padding(.horizontal, InterfaceStyle.Spacing.page).padding(.top, 8)
            if let prompted {
                PendingRequestCard(store: store, pending: prompted, connected: connected) { answer(prompted) }
                    .id(prompted.id)
                    .transition(cardTransition)
            } else if let access = store.access {
                SessionAccessCard(store: store, access: access, connected: connected, onFork: onFork)
                    .transition(cardTransition)
            } else {
                composer.transition(.asymmetric(insertion: .opacity, removal: .identity))
            }
        }
        // Finish an answered request atomically: animating the layout here reveals the
        // composer while the outgoing card's space is still collapsing.
        .animation(prompted == nil ? nil : cardAnimation, value: prompted?.id)
        .animation(cardAnimation, value: store.access)
        .onChange(of: store.inputState == .checking, initial: true) { _, checking in
            if !checking { stateConfirmed = true }
        }
        .onChange(of: pendingPhotos.isEmpty, initial: true) { _, empty in store.preparingPhotos = !empty }
        .sheet(item: Binding(get: { store.approvalReview }, set: { value in
            if value == nil { store.closeApprovalReview() }
        })) { review in
            ApprovalReviewSheet(review: review, store: store, connected: connected)
        }
        .onChange(of: connected) { _, value in
            if !value { store.invalidateApprovalReview() }
        }
        .onChange(of: scenePhase) { _, phase in
            if phase != .active { store.invalidateApprovalReview() }
        }
        .onDisappear { store.closeApprovalReview() }
        .sheet(item: $answering, onDismiss: { forgetForms(keeping: store.pendingRequests.map(\.id)) }) { question in
            QuestionAnswerSheet(store: store, pendingID: question.id,
                                form: Binding(get: { questionForms[question.id] ?? QuestionForm([]) },
                                              set: { questionForms[question.id] = $0 }),
                                connected: connected, close: { answering = nil })
        }
        .onChange(of: store.pendingRequests.map(\.id)) { _, ids in forgetForms(keeping: ids) }
        .sheet(isPresented: $adding) {
            // One batch at a time: each shares out what the Host takes among the photos added together.
            ComposerAddSheet(isPresented: $adding, photos: takesPhotos
                ? .init(room: pendingPhotos.isEmpty ? 4 - store.photos.count : 0, landing: landing) { originals in
                ConversationPhotoPreparation.attach(originals, budget: store.photoBudget(adding:), add: store.addPhotos,
                                                    pending: $pendingPhotos, error: $photoError)
            } : nil, mode: isAntigravity ? nil : mode, model: store.supportsModelSelection ? model : nil,
                reportedModel: store.supportsModelSelection ? nil : model?.title,
                reportedMode: isAntigravity ? store.permission?.nativeMode : nil)
            // The list is the Agent's; read it each time the sheet opens.
            .task { await store.loadModels() }
        }
    }

    /// Opens the form answering question request `pending`, as far as the user got with it.
    private func answer(_ pending: SessionPendingRequest) {
        if questionForms[pending.id]?.questions != pending.questions {
            questionForms[pending.id] = QuestionForm(pending.questions)
        }
        answering = AnsweringQuestion(id: pending.id)
    }

    /// Forgets the answers to questions no longer waiting, but the one the form shows.
    private func forgetForms(keeping ids: [String]) {
        questionForms = questionForms.filter { ids.contains($0.key) || $0.key == answering?.id }
    }

    /// What the composer is doing besides writing a new message: editing a queued one in place,
    /// or why such an edit ended without taking.
    @ViewBuilder private var editingBanner: some View {
        if let editing = store.editingQueued {
            HStack(spacing: 8) {
                Label("正在编辑排队消息" + (editing.imageCount > 0 ? " · \(editing.imageCount) 张照片" : ""),
                      systemImage: "pencil")
                    .font(.footnote).foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Button("取消") { store.cancelEditing() }
                    .font(.footnote.weight(.semibold)).foregroundStyle(.primary)
                    .modifier(MinimumActionTarget())
                    .disabled(store.sending)
                    .accessibilityHint("不修改排队消息，清空输入框")
            }
            .padding(.horizontal, InterfaceStyle.Spacing.page)
        } else if let notice = store.editNotice {
            Label(notice, systemImage: "exclamationmark.circle")
                .font(.footnote).foregroundStyle(InterfaceStyle.warning)
                .padding(.horizontal, InterfaceStyle.Spacing.page)
        }
    }

    @ViewBuilder private var composer: some View {
        if !store.photos.isEmpty && !store.supportsPhotos {
            Text("当前会话不支持照片，请移除照片后发送文字。")
                .font(.caption).foregroundStyle(.secondary).padding(.horizontal, InterfaceStyle.Spacing.page)
        }
        if store.uploadingPhotos {
            HStack { ProgressView(); Text(store.photoProgress ?? "正在上传照片…").font(.caption) }
                .padding(.top, 8)
        }
        if let photoError {
            Text(photoError).font(.caption).foregroundStyle(InterfaceStyle.failure)
                .padding(.horizontal, InterfaceStyle.Spacing.page)
        }
        editingBanner
        let editing = store.editingQueueID
        ConversationInputBar(text: $store.text, state: store.inputState, connected: connected,
            sending: store.activeOperation == "send" || store.activeOperation == "enqueue"
                || store.activeOperation == "edit_queued" || store.uploadingPhotos,
            // Not until the photos still being prepared are in the draft, which would go without them.
            submissionAllowed: editing.map { store.canPerform(.editQueued($0, store.text)) }
                ?? ((store.canPerform(.send) || enqueue) && (store.photos.isEmpty || store.supportsPhotos) && pendingPhotos.isEmpty),
            queuesInput: enqueue && editing == nil,
            // Not joined yet: its first message joins it.
            placeholder: store.joinsOnSend ? "发送消息以继续此会话" : "继续发送消息",
            sendLabel: editing == nil ? "发送消息" : "保存排队消息",
            focusKey: editing,
            stopping: store.activeOperation == "interrupt",
            stopAllowed: connected && store.canPerform(.interrupt) && !store.sending,
            onStop: (store.running && !offline) || store.activeOperation == "interrupt" ? {
                Task { await store.perform(.interrupt) }
            } : nil,
            photos: store.photos, pendingPhotos: pendingPhotos, removePhoto: removePhoto, onAdd: onAdd, adding: adding) {
            if let editing {
                Task { await store.perform(.editQueued(editing, store.text)) }
                return
            }
            onSubmit()
            Task { await store.perform(enqueue ? .enqueue : .send) }
        }
    }

    @ViewBuilder private var retryButtons: some View {
        Button("核对上次操作") { Task { await store.retryMutation() } }.disabled(!connected || store.sending)
        Button("已核对，放弃重试") { store.discardUnconfirmedMutation() }.disabled(store.sending)
    }

    @ViewBuilder private var actionButtons: some View {
        if !store.running && store.activeOperation != "interrupt" && store.canPerform(.interrupt) {
            Button(role: .destructive) { Task { await store.perform(.interrupt) } } label: {
                controlLabel("停止执行", symbol: "stop.fill", operation: "interrupt")
            }
            .disabled(!connected || store.sending)
            .accessibilityHint("请求主机停止当前执行，结果以返回状态为准")
        }
        if store.sending && store.activeOperation != "interrupt" {
            Label("正在提交…", systemImage: "arrow.up.circle")
                .font(.caption).foregroundStyle(.secondary)
        }

    }

    private func controlLabel(_ title: String, symbol: String, operation: String) -> some View {
        HStack(spacing: 6) {
            if store.activeOperation == operation { ProgressView().controlSize(.small) }
            else { Image(systemName: symbol) }
            Text(store.activeOperation == operation ? "请求停止中…" : title)
        }
    }

    @ViewBuilder private var computerOnlyStatus: some View {
        ForEach(computerPending) { pending in
            VStack(alignment: .leading, spacing: 16) {
                Text(pending.kind == "question" ? "等待回答" : "工具操作审批").font(.subheadline.weight(.semibold))
                Text(verbatim: pending.content)
                    .font(.headline).textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if pending.detail != .null {
                    DisclosureGroup("查看详情") {
                        ConversationCodeBlock(code: pending.detail.prettyText, language: "json")
                    }
                }
                Text("此请求需在主机上处理，手机暂不支持提交回答。").font(.caption).foregroundStyle(.secondary)
            }
            .padding(20)
            .background(InterfaceStyle.contentSurface, in: RoundedRectangle(cornerRadius: 24))
        }
        if store.pendingUnavailableReason != nil {
            Text("Provider 未提供完整待处理内容，请在主机上处理。").font(.caption).foregroundStyle(.secondary)
        }
        // No row per answered approval: the card leaving says it went, and a failure is the
        // session's error, shown where errors are.

    }
}

/// The question request whose answers the form sheet takes, by its id.
private struct AnsweringQuestion: Identifiable {
    let id: String
}

/// Takes the composer's place while the phone can't write until the computer frees the session.
/// The draft is kept and comes back with the composer.
/// A landscape phone has width to spare and little height, so the action sits beside the words.
private struct SessionAccessCard: View {
    @Environment(\.verticalSizeClass) private var verticalSizeClass
    @Environment(\.dynamicTypeSize) private var typeSize
    @Bindable var store: ControlledConversation
    let access: ConversationAccess
    let connected: Bool
    let onFork: (() -> Void)?

    /// A session held elsewhere is best carried on in a Fork, the computer only when there is none.
    private var forkable: Bool {
        guard case .heldElsewhere = access else { return false }
        return onFork != nil && store.offersFork
    }
    private var title: String {
        switch access {
        case .heldElsewhere(.claudeDesktop): "会话正在 Claude 桌面版中使用"
        case .heldElsewhere(.terminal): "会话正在终端中使用"
        case .heldElsewhere(.unknown): "会话正在别处使用"
        case .unavailable: "暂时无法从手机继续"
        }
    }
    private var detail: String {
        switch access {
        case let .heldElsewhere(place):
            let holder = switch place {
            case .claudeDesktop: "Claude 桌面版"
            case .terminal: "终端"
            case .unknown: "终端或其他应用"
            }
            return forkable
                ? "\(holder)正在使用此会话，手机无法接着发送。建议分叉成新会话，在手机上继续；也可以回到主机上继续。"
                : "\(holder)正在使用此会话，手机无法接着发送，请在主机上继续。"
        case let .unavailable(reason): return reason
        }
    }
    private var hasDraft: Bool {
        !store.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !store.photos.isEmpty
    }
    /// Accessibility sizes keep the stacked card: beside the words the button would squeeze them.
    private var beside: Bool { verticalSizeClass == .compact && !typeSize.isAccessibilitySize }

    var body: some View {
        Group {
            if beside {
                HStack(spacing: 16) {
                    VStack(alignment: .leading, spacing: 4) { message }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    action(stacked: false).fixedSize()
                }
                .multilineTextAlignment(.leading)
            } else {
                VStack(spacing: 12) {
                    message
                    action(stacked: true)
                }
                .multilineTextAlignment(.center)
                .frame(maxWidth: .infinity)
            }
        }
        .modifier(ComposerCardSurface(padding: beside ? 14 : 20))
    }

    @ViewBuilder private var message: some View {
        Text(title).font(.headline)
        Text(detail).font(.subheadline).foregroundStyle(.secondary)
        if hasDraft {
            Label("草稿已保留", systemImage: "square.and.pencil")
                .font(.caption).foregroundStyle(.secondary)
        }
    }

    @ViewBuilder private func action(stacked: Bool) -> some View {
        if forkable, let onFork {
            Button(store.forkMenuTitle, action: onFork)
                .buttonStyle(ApprovalActionStyle(primary: true, expands: stacked))
                .disabled(!connected || !store.canFork(through: nil))
                .accessibilityHint("在手机上新建一个会话，原会话不受影响")
                .padding(.top, stacked ? 4 : 0)
        }
    }
}

private struct ApprovalReviewSheet: View {
    let review: ApprovalReview
    @Bindable var store: ControlledConversation
    let connected: Bool
    /// The operation this sheet sent, so only its button shows progress.
    @State private var chosen: String?

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 20) {
                    if review.loading {
                        ProgressView("正在读取完整审批内容…")
                        if review.totalBytes > 0 {
                            ProgressView(value: Double(review.loadedBytes), total: Double(review.totalBytes))
                                .accessibilityLabel("审批全文读取进度")
                        }
                    }
                    if let error = review.error {
                        Label(error, systemImage: "exclamationmark.circle")
                            .foregroundStyle(InterfaceStyle.warning)
                    }
                    if let error = store.error {
                        Text(error).foregroundStyle(InterfaceStyle.failure).textSelection(.enabled)
                    }
                    if store.hasUnconfirmedMutation {
                        Text("上次操作结果未确认，请关闭后在会话中核对上次操作。")
                            .foregroundStyle(.secondary)
                    }
                    if review.complete, let plan = review.planText {
                        ConversationMarkdown(text: plan)
                        Text("请核对完整计划，开始执行后将在主机上执行。")
                            .font(.subheadline).foregroundStyle(.secondary)
                    } else if review.complete {
                        ApprovalReviewDetail(review: review)
                        Text("请核对完整内容，批准后将在主机上执行。")
                            .font(.subheadline).foregroundStyle(.secondary)
                    }
                    if !review.loading && !review.invalidated && !store.hasUnconfirmedMutation {
                        Button(review.complete ? "重新加载全文" : "重新读取全文") {
                            Task { await review.load() }
                        }
                        .disabled(!connected || store.sending)
                        .frame(minHeight: 44)
                    }
                }
                .padding(20)
                .frame(maxWidth: 680, alignment: .leading)
                .background(InterfaceStyle.contentSurface, in: RoundedRectangle(cornerRadius: 24))
                .padding(20)
                .frame(maxWidth: .infinity)
            }
            .background(InterfaceStyle.readingBackground)
            .navigationTitle(review.pending.plan ? "计划" : "审批操作").navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("关闭") { store.closeApprovalReview() }.disabled(store.sending)
                }
            }
            .safeAreaInset(edge: .bottom, spacing: 0) {
                TimelineView(.periodic(from: .now, by: 1)) { _ in
                    let offered = store.approvalOffered(review.pending.id)
                    VStack(alignment: .leading, spacing: 10) {
                        if review.expired {
                            Text("审批全文已过期，请重新加载后确认。")
                                .font(.caption).foregroundStyle(InterfaceStyle.warning)
                        }
                        if !offered {
                            Text("主机未允许在手机上批准此请求，请在主机上处理。")
                                .font(.caption).foregroundStyle(.secondary)
                        }
                        if !connected {
                            Text("连接已断开，恢复连接后才能操作。")
                                .font(.caption).foregroundStyle(.secondary)
                        }
                        VStack(spacing: 12) {
                            // A plan starts under a mode of its own; plain approval is for others.
                            if !review.planStarts.isEmpty {
                                ForEach(Array(review.planStarts.enumerated()), id: \.element) { index, operation in
                                    Button {
                                        Task { await respond(operation) }
                                    } label: {
                                        HStack(spacing: 8) {
                                            if store.sending && chosen == operation { ProgressView() }
                                            Text(SessionPendingRequest.planStartTitle(operation))
                                        }
                                    }
                                    .buttonStyle(ApprovalActionStyle(primary: index == 0, expands: true))
                                    .disabled(!connected || !store.canApproveReviewedRequest(review.pending.id, operation: operation))
                                }
                            } else if offered {
                                Button {
                                    Task { await respond("approve") }
                                } label: {
                                    HStack(spacing: 8) {
                                        if store.sending { ProgressView() }
                                        Text(store.sending ? "正在提交…" : "批准")
                                    }
                                }
                                .buttonStyle(ApprovalActionStyle(primary: true))
                                .disabled(!connected || !store.canApproveReviewedRequest(review.pending.id))
                                .accessibilityHint("确认完整审批内容后允许执行")
                            }
                            if store.canPerform(.respond(review.pending.id, "reject")) {
                                if review.pending.plan {
                                    Button("继续规划") { Task { await respond("reject") } }
                                        .buttonStyle(ApprovalActionStyle(expands: true))
                                } else {
                                    Button("拒绝", role: .destructive) {
                                        Task { await respond("reject") }
                                    }
                                    .buttonStyle(ApprovalActionStyle(expands: true))
                                }
                            }
                        }
                        .disabled(!connected)
                    }
                    .padding(.horizontal, 20).padding(.vertical, 12)
                    .background(InterfaceStyle.readingBackground)
                }
            }
            .task { await review.load() }
        }
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
        .interactiveDismissDisabled(store.sending)
    }

    /// Answers by `operation`: `reject` (keeping on planning, for a plan), else an approval
    /// that the full text read here allows.
    private func respond(_ operation: String) async {
        chosen = operation
        if operation != "reject" {
            await store.approveReviewedRequest(review.pending.id, operation: operation)
        } else if review.pending.plan {
            await store.keepPlanning(review.pending.id, feedback: "")
        } else {
            await store.perform(.respond(review.pending.id, "reject"))
        }
        if !store.hasUnconfirmedMutation && store.error == nil { store.closeApprovalReview() }
    }
}

/// Quiet, consistent controls with a full 44 pt target and explicit press/disabled feedback.
struct SessionActionStyle: ButtonStyle {
    @Environment(\.isEnabled) private var enabled
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.subheadline.weight(.medium))
            .padding(.horizontal, 12).frame(minHeight: 44)
            .foregroundStyle(enabled ? (configuration.role == .destructive ? InterfaceStyle.failure : Color.primary) : Color.secondary)
            .background(InterfaceStyle.contentSurface, in: RoundedRectangle(cornerRadius: 12))
            .contentShape(RoundedRectangle(cornerRadius: 12))
            .opacity(configuration.isPressed ? 0.65 : (enabled ? 1 : 0.65))
    }
}

/// Neutral approval actions mirror the reference while adapting to system appearance.
struct ApprovalActionStyle: ButtonStyle {
    @Environment(\.isEnabled) private var enabled
    var primary = false
    /// Fill the available width; primary actions do unless told otherwise.
    var expands: Bool?

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.body.weight(.semibold))
            .multilineTextAlignment(.center)
            .padding(.horizontal, 20)
            .padding(.vertical, 12)
            .frame(maxWidth: expands ?? primary ? .infinity : nil, minHeight: 48)
            .foregroundStyle(enabled ? (primary ? Color(uiColor: .systemBackground) : Color.primary) : Color.secondary)
            .background(primary && enabled ? Color.primary : Color.clear, in: Capsule())
            .overlay(Capsule().strokeBorder(primary ? Color.clear : Color.secondary.opacity(0.35)))
            .contentShape(Capsule())
            .opacity(configuration.isPressed ? 0.65 : (enabled ? 1 : 0.55))
    }
}
