import MeerkatKit
import SwiftUI

/// Creation and its resulting conversation share one screen. It fades in over the session
/// list rather than being pushed, so only the composer moves, rising with the keyboard.
struct NewConversationView: View {
    let store: SessionComposer
    let onCreated: (CatalogSession) -> Void
    let onClose: () -> Void
    @State private var session: CatalogSession?

    var body: some View {
        NavigationStack {
            Group {
                if let session {
                    OwnedConversationView(session: session)
                } else {
                    SessionComposerView(store: store) { created in
                        session = created
                        onCreated(created)
                    }
                }
            }
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button(action: onClose) { Image(systemName: "chevron.backward") }
                        .disabled(store.sending)
                        .accessibilityLabel("返回会话列表")
                }
            }
            .accessibilityAction(.escape) { if !store.sending { onClose() } }
        }
    }
}

private struct SessionComposerView: View {
    @Environment(ConnectionController.self) private var connection
    @Environment(\.verticalSizeClass) private var verticalSizeClass
    @Bindable var store: SessionComposer
    let onCreated: (CatalogSession) -> Void
    @State private var adding = false
    /// Where a photo added through "+" shows, for a shot to shrink into.
    @State private var landing = CGRect.zero
    /// Photos taken or picked that are still being prepared.
    @State private var pendingPhotos: [PendingPhoto] = []
    @State private var photoError: String?
    /// The field is open; the pickers above keep in line with its text.
    @State private var composerOpen = true
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// Sized to the subheadline beside it.
    @ScaledMetric(relativeTo: .subheadline) private var agentMarkSize: CGFloat = 18

    private var connected: Bool {
        if case .connected = connection.phase { return true }; return false
    }
    /// A landscape phone has no height above the keyboard for the pickers' own row.
    private var pickersInBar: Bool { verticalSizeClass == .compact }
    private var selectedProjectName: String {
        store.projects.first(where: { $0.id == store.project })?.name
            ?? (store.loaded ? "暂无可选项目" : "正在读取…")
    }
    private var selectedAgentName: String {
        store.agents.first(where: { $0.id == store.provider })?.name ?? "正在读取…"
    }
    private var agentMark: some View {
        Group {
            if let asset = AgentMark.asset(store.provider) {
                Image(asset).resizable().scaledToFit()
            } else {
                Image(systemName: "sparkle")
            }
        }
        .frame(width: agentMarkSize, height: agentMarkSize)
        .accessibilityHidden(true)
    }
    /// The modes to start in; Claude also leaves it to its settings, which Codex's
    /// config.toml row already stands for.
    private var modeRows: [PermissionRow] {
        let rows = PermissionMode.choices(for: store.provider).map { PermissionRow($0) }
        guard store.provider == "claude" else { return rows }
        return [PermissionRow(id: "", title: "跟随设置", detail: "使用 Claude Code 设置中的默认模式", symbol: PermissionMode.unchosenSymbol)] + rows
    }
    private var modeSelected: String { store.permission ?? (store.provider == "codex" ? "config" : "") }
    /// The mode to start the session in.
    private var mode: ComposerAddSheet.Mode? {
        guard store.loaded, !modeRows.isEmpty else { return nil }
        return ComposerAddSheet.Mode(title: PermissionMode.pickerTitle(for: store.provider), rows: modeRows,
                                     selected: modeSelected, note: "会话从第一条消息起按此方式运行。") { id in
            // Codex's config.toml row is what it runs under with none chosen.
            store.permission = id.isEmpty || (store.provider == "codex" && id == "config") ? nil : id
            return true
        }
    }
    /// The models to start on: Claude's own list has its settings' default first; Codex's has no
    /// such row, so one stands for config.toml's model.
    private var modelRows: [ModelChoice]? {
        guard let rows = store.models[store.provider] else { return nil }
        guard store.provider == "codex" else { return rows }
        return [ModelChoice(id: "", name: "默认模型", detail: "使用 config.toml 中的模型")] + rows
    }
    /// The row standing for no choice: Claude's `default`, or the one added for Codex.
    private var unchosenModel: String { store.provider == "claude" ? "default" : "" }
    /// The model to start on.
    private var model: ComposerAddSheet.Model {
        let selected = store.model ?? unchosenModel
        let name = store.models[store.provider]?.first { $0.id == store.model }?.name ?? "默认模型"
        return ComposerAddSheet.Model(rows: modelRows, selected: selected,
                                      title: ComposerAddSheet.Model.title(name, effort: store.effort),
                                      note: "会话从第一条消息起使用这个模型。", choose: { id in
            store.model = id == unchosenModel ? nil : id
            return true
        }, load: { await store.loadModels() }, efforts: store.efforts, effortSelected: store.effort,
           unchosenEffort: true) { level in
            store.effort = level.isEmpty ? nil : level
            return true
        }
    }
    private var projectPicker: some View {
        Menu {
            Picker("项目", selection: $store.project) {
                ForEach(store.projects) { choice in
                    Text(choice.name).tag(choice.id)
                }
            }
        } label: {
            HStack(spacing: 6) {
                Image(systemName: "folder")
                Text(selectedProjectName).lineLimit(1).truncationMode(.middle)
            }
            .font(.subheadline).foregroundStyle(.secondary)
            // In the bar a long name would push into the title.
            .frame(maxWidth: pickersInBar ? 200 : nil, minHeight: 44, alignment: .leading)
            .contentShape(Rectangle())
        }
        .menuIndicator(.hidden)
        .disabled(store.projects.isEmpty)
        .accessibilityLabel("项目")
        .accessibilityValue(selectedProjectName)
        .accessibilityHint("轻点切换项目")
    }
    private var offersWorktree: Bool {
        store.projects.first(where: { $0.id == store.project })?.git == true
    }
    @ViewBuilder private var locationPicker: some View {
        if offersWorktree {
            let name = store.worktree ? "Worktree" : "本地"
            Menu {
                Picker("运行位置", selection: $store.worktree) {
                    Text("本地").tag(false)
                    Text("Worktree").tag(true)
                }
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: store.worktree ? "arrow.triangle.branch" : "laptopcomputer")
                    Text(name).lineLimit(1)
                }
                .font(.subheadline).foregroundStyle(.secondary)
                .frame(minHeight: 44)
                .contentShape(Rectangle())
            }
            .menuIndicator(.hidden)
            .accessibilityLabel("运行位置")
            .accessibilityValue(name)
            .accessibilityHint("轻点切换在本地或 worktree 中运行")
        }
    }
    private var agentPicker: some View {
        Menu {
            Picker("Agent", selection: $store.provider) {
                ForEach(store.agents) { choice in
                    Label {
                        Text(choice.name)
                    } icon: {
                        if let mark = AgentMark.menuImage(choice.id, size: 20) { Image(uiImage: mark) }
                    }
                    .tag(choice.id)
                }
            }
        } label: {
            HStack(spacing: 6) {
                if !store.agents.isEmpty { agentMark }
                Text(selectedAgentName).lineLimit(1)
            }
            .font(.subheadline).foregroundStyle(.secondary)
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .menuIndicator(.hidden)
        .disabled(store.agents.isEmpty)
        .accessibilityLabel("Agent")
        .accessibilityValue(selectedAgentName)
        .accessibilityHint("轻点切换 Agent")
    }
    var body: some View {
        Group {
            ScrollView {
                VStack(alignment: .leading, spacing: 24) {
                    // Only the first read shows: read again after the background, the options keep
                    // showing until the new ones replace them.
                    if store.loading && !store.loaded { ProgressView("正在读取主机上的项目…").font(.footnote) }
                    if let error = store.error {
                        Label(error, systemImage: "exclamationmark.circle")
                            .font(.subheadline).foregroundStyle(InterfaceStyle.failure)
                        Button { Task { await store.loadOptions() } } label: {
                            Label(store.loading ? "读取中…" : "重新读取项目和 Agent", systemImage: "arrow.clockwise")
                        }.buttonStyle(SessionActionStyle()).disabled(store.loading)
                    } else if store.loaded && store.projects.isEmpty {
                        Text("请先在主机上打开一个项目，再重新读取。")
                            .font(.subheadline).foregroundStyle(.secondary)
                        Button { Task { await store.loadOptions() } } label: {
                            Text("重新读取").modifier(MinimumActionTarget())
                        }
                    }
                    if !connection.phase.looksConnected {
                        Label("连接恢复后即可发送，草稿会保留。", systemImage: "wifi.slash")
                            .font(.footnote).foregroundStyle(.secondary)
                    }
                }.padding(20)
            }
            .scrollDismissesKeyboard(.interactively)
            .contentShape(Rectangle())
            .onTapGesture {
                UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder),
                    to: nil, from: nil, for: nil)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background { ReadingPageBackground() }
            .navigationTitle("新会话")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                if pickersInBar {
                    ToolbarItemGroup(placement: .topBarTrailing) { projectPicker; locationPicker; agentPicker }
                }
            }
            .safeAreaInset(edge: .bottom) {
                VStack(spacing: 0) {
                    if !pickersInBar {
                        // Leading, 12 pt inside the field's edge as it opens and closes: centered,
                        // two names of different lengths sat off balance.
                        HStack(spacing: 16) { projectPicker; locationPicker; agentPicker }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.horizontal, ConversationInputBar.inset(open: composerOpen) + 12)
                            .padding(.top, 8)
                            .animation(reduceMotion ? nil : .smooth(duration: ConversationInputBar.opening),
                                       value: composerOpen)
                    }
                    photos
                    ConversationInputBar(text: $store.text, state: .ready, connected: connected,
                        sending: store.sending,
                        submissionAllowed: store.valid && !store.loading && !store.agents.isEmpty && pendingPhotos.isEmpty,
                        placeholder: "描述任务，或提出一个问题…",
                        sendLabel: "发送并开始会话",
                        initiallyFocused: true,
                        photos: store.photos,
                        pendingPhotos: pendingPhotos,
                        removePhoto: store.sending || !pendingPhotos.isEmpty ? nil : { store.removePhoto($0) },
                        onAdd: (store.supportsPhotos && connected) || mode != nil || !store.agents.isEmpty
                            ? { landing = $0; adding = true } : nil,
                        adding: adding, opened: $composerOpen) {
                        Task { if let session = await store.submit() { onCreated(session) } }
                    }
                }
            }

            // Opened while resuming after the background: read once connected.
            .task(id: connected) {
                guard connected else { return }
                await store.loadOptions()
            }
            .disabled(store.sending)
            .sheet(isPresented: $adding) {
                ComposerAddSheet(isPresented: $adding, photos: store.supportsPhotos && connected
                    ? .init(room: pendingPhotos.isEmpty ? 4 - store.photos.count : 0, landing: landing) { originals in
                    ConversationPhotoPreparation.attach(originals, budget: store.photoBudget(adding:), add: store.addPhotos,
                                                        pending: $pendingPhotos, error: $photoError)
                } : nil, mode: mode, model: store.agents.isEmpty ? nil : model)
            }
        }
    }

    /// How the first message's photos are coming along; they show in the field.
    @ViewBuilder private var photos: some View {
        if store.uploadingPhotos {
            HStack { ProgressView(); Text(store.photoProgress ?? "正在上传照片…").font(.caption) }
                .padding(.top, 8)
        }
        if let photoError {
            Text(photoError).font(.caption).foregroundStyle(InterfaceStyle.failure)
                .padding(.horizontal, InterfaceStyle.Spacing.page)
        }
    }
}

/// The first message of a Fork, which starts it on the computer.
struct SessionForkSheet: View {
    @Environment(ConnectionController.self) private var connection
    @Environment(\.dismiss) private var dismiss
    @Bindable var store: SessionFork
    let onForked: (CatalogSession) -> Void
    @FocusState private var focused: Bool

    private var connected: Bool {
        if case .connected = connection.phase { return true }; return false
    }
    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    Text(store.forkID == nil ? "新会话保留此会话的全部内容，原会话不受影响。" : "新会话保留到这条回复为止的内容，原会话不受影响。")
                        .font(.subheadline).foregroundStyle(.secondary)
                    if let error = store.error {
                        Label(error, systemImage: "exclamationmark.circle")
                            .font(.subheadline).foregroundStyle(InterfaceStyle.failure)
                    }
                    if !connection.phase.looksConnected {
                        Label("连接恢复后即可发送。", systemImage: "wifi.slash")
                            .font(.footnote).foregroundStyle(.secondary)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading).padding(20)
            }
            .scrollDismissesKeyboard(.interactively)
            .contentShape(Rectangle())
            .onTapGesture {
                UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder),
                    to: nil, from: nil, for: nil)
            }
            .background { ReadingPageBackground() }
            .navigationTitle(store.forkID == nil ? "分叉会话" : "从这里分叉")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) { Button("收起") { dismiss() }.disabled(store.sending) }
            }
            .safeAreaInset(edge: .bottom) {
                HStack(alignment: .bottom, spacing: 8) {
                    TextField("接下来想让它做什么？", text: $store.text, axis: .vertical)
                        .font(.body).lineLimit(1...6).focused($focused)
                        .padding(.leading, 14).padding(.vertical, 12)
                        .accessibilityLabel("分叉的第一条消息")
                    Button {
                        focused = false
                        Task { if let session = await store.submit() { onForked(session) } }
                    } label: { SendMessageLabel(sending: store.sending) }
                    .buttonStyle(SendMessageStyle())
                    .accessibilityLabel("发送并开始分叉")
                    .disabled(!connected || !store.valid || store.sending)
                    .padding(6)
                }
                .modifier(FloatingGlassSurface(shape: RoundedRectangle(cornerRadius: 24)))
                .padding(.horizontal, 16).padding(.top, 8).padding(.bottom, 6)
                .background(InterfaceStyle.readingBackground)
            }
            .onAppear { focused = true }
            .disabled(store.sending)
        }
        .interactiveDismissDisabled(store.sending)
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
    }
}

/// A Host-advertised completed reply, kept distinct from the whole-session default.
struct SessionForkPoint: Identifiable {
    let id: String
    let text: String
}

/// Dismiss the picker before presenting the first-message sheet.
struct SessionForkPickerPresentation: ViewModifier {
    @Binding var isPresented: Bool
    let points: [SessionForkPoint]
    let connected: Bool
    let onSelect: (String) -> Void
    @State private var selectedID: String?

    func body(content: Content) -> some View {
        content.sheet(isPresented: $isPresented, onDismiss: {
            if let id = selectedID {
                selectedID = nil
                onSelect(id)
            }
        }) {
            NavigationStack {
                List {
                    Section {
                        ForEach(points) { point in
                            Button {
                                selectedID = point.id
                                isPresented = false
                            } label: {
                                VStack(alignment: .leading, spacing: 8) {
                                    Text(verbatim: point.text).font(.body).lineLimit(4)
                                        .foregroundStyle(.primary)
                                    Label("从这里分叉", systemImage: "arrow.triangle.branch")
                                        .font(.caption).foregroundStyle(.secondary)
                                }
                                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                                .contentShape(Rectangle())
                            }
                            .disabled(!connected)
                        }
                    } footer: {
                        Text("选择一条已完成回复，新会话将保留到这条回复为止的历史。原会话可以继续。")
                    }
                    if points.isEmpty {
                        Text("暂无可用的已完成回复").foregroundStyle(.secondary)
                    }
                }
                .navigationTitle("选择分叉起点")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("取消") { isPresented = false }
                    }
                }
            }
            .presentationDetents([.large])
            .presentationDragIndicator(.visible)
        }
    }
}

/// Presents a Fork's first message, then opens the session it starts.
struct SessionForkPresentation: ViewModifier {
    @Environment(ConnectionController.self) private var connection
    @Binding var fork: SessionFork?
    /// Started from the sheet showing; opened once it has closed.
    @State private var started: CatalogSession?
    @State private var forked: CatalogSession?
    @State private var showingForked = false

    func body(content: Content) -> some View {
        content
            .sheet(item: $fork, onDismiss: {
                guard let started else { return }
                forked = started; self.started = nil; showingForked = true
            }) { fork in
                SessionForkSheet(store: fork) { session in
                    started = session; self.fork = nil
                    Task { await connection.catalog.refresh() }
                }
            }
            .navigationDestination(isPresented: $showingForked) {
                if let forked { OwnedConversationView(session: forked) }
            }
    }
}

struct OwnedConversationView: View {
    @Environment(ConnectionController.self) private var connection
    let session: CatalogSession
    var body: some View {
        OwnedConversationContent(session: session, bridge: connection.bridge,
            draft: connection.conversationDrafts.draft(host: connection.activeHostID ?? "unpaired",
                provider: session.provider, sessionID: session.sessionID))
            .modifier(ReplyTranslationHost())
    }
}

private struct OwnedConversationContent: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(ConnectionController.self) private var connection
    @Environment(\.scenePhase) private var scenePhase
    @State private var store: ControlledConversation
    @State private var updateError: String?
    @State private var updateAttempt = 0
    private let draft: ConversationDraft
    @State private var reading = ConversationReadingPosition()
    @State private var latest = TranscriptBottomRequest()
    @State private var fork: SessionFork?
    @State private var choosingForkPoint = false
    init(session: CatalogSession, bridge: BridgeClient, draft: ConversationDraft) {
        self.draft = draft
        _store = State(initialValue: ControlledConversation(session: session, draft: draft, bridge: bridge))
    }
    private var connected: Bool {
        if case .connected = connection.phase { return scenePhase == .active }; return false
    }
    /// Opens a Fork through the reply `forkID` names, when the Host takes one now.
    private func forkAction(_ forkID: String?) -> (() -> Void)? {
        guard let forkID, connected, store.canFork(through: forkID) else { return nil }
        return { fork = store.fork(through: forkID) }
    }
    var body: some View {
        GeometryReader { viewport in
            ScrollView {
                VStack(spacing: 0) {
                    VStack(alignment: .leading, spacing: 24) {
                        if store.truncated {
                            Text("仅显示最近内容，更早历史可在主机上查看。")
                                .font(.caption).foregroundStyle(.secondary)
                        }
                        TranscriptRows(items: store.messages) { message in
                            ConversationMessageView(text: message.text, user: message.user,
                                                    marker: message.marker, answers: message.answers, images: message.images,
                                                    onFork: message.user ? nil : forkAction(message.forkID),
                                                    showsReplyActions: message.replyTurn != nil, replyTurn: message.replyTurn)
                            .environment(\.refreshConversationImages) { Task { await store.refresh() } }
                        }
                        if let plan = store.plan { AgentPlanCard(plan: plan) }
                        if let inlineActivity = store.inlineActivity(connected: connection.phase.looksConnected) {
                            ConversationActivityView(activity: inlineActivity,
                                waitingForApproval: store.pendingRequests.contains { $0.kind == "approval" },
                                since: store.since(inlineActivity), hostOffset: { [bridge = connection.bridge] in bridge.hostClockOffset })
                        }
                        // What waits for this turn comes after it.
                        QueuedMessages(store: store, connected: connected) { reading.reachLatest() }
                    }
                    .frame(maxWidth: 820).frame(maxWidth: .infinity).padding(20)
                    // Outside lazy content: height changes from streaming and the keyboard keep following stable.
                    Color.clear.frame(height: 1)
                        .background(GeometryReader { geometry in
                            Color.clear.preference(key: OwnedConversationBottomKey.self,
                                value: geometry.frame(in: .named("owned-conversation")).maxY)
                        })
                }
            }
            .coordinateSpace(name: "owned-conversation")
            .scrollDismissesKeyboard(.interactively)
            .contentShape(Rectangle())
            .onTapGesture {
                UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder),
                    to: nil, from: nil, for: nil)
            }
            .simultaneousGesture(DragGesture(minimumDistance: 8).onChanged { value in
                if value.translation.height > abs(value.translation.width) { reading.readHistory() }
            })
            .onPreferenceChange(OwnedConversationBottomKey.self) { bottom in
                reading.viewportChanged(bottom: Double(bottom), height: Double(viewport.size.height))
                if reading.followsLatest && bottom > viewport.size.height + 1 { latest.request() }
            }
            .onChange(of: store.messages) { _, _ in
                reading.contentChanged()
                if reading.followsLatest { latest.request() }
            }
            .onChange(of: store.activity(connected: connection.phase.looksConnected)) { _, _ in
                if reading.followsLatest { latest.request() }
            }
            .onChange(of: store.queue) { _, _ in
                if reading.followsLatest { latest.request() }
            }
            .onChange(of: store.plan) { _, _ in
                if reading.followsLatest { latest.request() }
            }
            .onChange(of: viewport.size.height) { _, _ in
                if reading.followsLatest { latest.request() }
            }
            .onAppear { if reading.followsLatest { latest.request() } }
            .modifier(ScrollsToTranscriptBottom(request: latest, following: reading.followsLatest,
                                                leftBottom: { reading.readHistory() }))
            .overlay(alignment: .bottom) {
                if !reading.followsLatest {
                    Button {
                        reading.reachLatest()
                        latest.request(animated: !reduceMotion)
                    } label: {
                        Image(systemName: "arrow.down")
                    }
                    .buttonStyle(FloatingActionStyle(iconOnly: true))
                    .accessibilityLabel(reading.hasUnreadOutput ? "有新内容，回到底部" : "回到底部")
                }
            }
        }
        .modifier(ConversationTopBar {
            if let updateError {
                UpdateSubscriptionFailure(error: updateError) { updateAttempt += 1 }
            }
            if !connection.phase.looksConnected {
                Label("连接已断开 · 恢复后自动更新", systemImage: "wifi.slash")
                    .font(.footnote).foregroundStyle(.secondary).padding(12)
            }
        })
        .background { ReadingPageBackground() }
        .modifier(ViewedConversation(id: store.session.id))
        .modifier(ConversationTitle(title: store.session.title, agent: store.session.agentLabel, project: store.session.projectLabel,
            updated: store.session.updatedDate(hostOffset: connection.bridge.hostClockOffset)))
        .navigationBarTitleDisplayMode(.inline)
        .modifier(ConversationBottomBar {
            VStack(spacing: 0) {
                SubagentTasksButton(snapshot: store.subagents, offline: !connection.phase.looksConnected,
                                    hostOffset: { [bridge = connection.bridge] in bridge.hostClockOffset })
                SessionControlPanel(store: store, connected: connected,
                    offline: !connection.phase.looksConnected,
                    onFork: { fork = store.fork(through: nil) }) { reading.reachLatest() }
            }
        })
        .toolbar {
            if store.offersFork {
                ToolbarItem(placement: .topBarTrailing) {
                    Menu {
                        Text(store.session.title)
                        if let branch = store.worktree?.branch {
                            Label(branch, systemImage: "arrow.triangle.branch")
                        }
                        Divider()
                        Button("选择回复分叉", systemImage: "list.bullet") { choosingForkPoint = true }
                            .disabled(!connected || store.forkReplies.isEmpty)
                        Button(store.forkMenuTitle, systemImage: "arrow.triangle.branch") { fork = store.fork(through: nil) }
                            .disabled(!connected || !store.canFork(through: nil))
                    } label: { Image(systemName: "ellipsis") }
                    .accessibilityLabel("会话操作")
                }
            }
        }
        .modifier(SessionForkPickerPresentation(isPresented: $choosingForkPoint,
            points: store.forkReplies.compactMap { message in
                message.forkID.map { SessionForkPoint(id: $0, text: message.text) }
            }, connected: connected) { id in
                guard connected else { return }
                fork = store.fork(through: id)
            })
        .modifier(SessionForkPresentation(fork: $fork))
        .onChange(of: store.session.sessionID) { _, id in
            guard let host = connection.activeHostID else { return }
            connection.conversationDrafts.link(draft, host: host, provider: store.session.provider, sessionID: id)
        }
        .task(id: "\(connected)-\(updateAttempt)-\(store.session.sessionID)-\(connection.sessionSourceFilter.rawValue)") {
            guard connected else { return }
            updateError = nil
            do {
                try await connection.bridge.observeUpdates(scope: .conversation(
                    provider: store.session.provider, sessionID: store.session.sessionID,
                    sourceFilter: connection.sessionSourceFilter)) {
                    await store.refresh()
                }
            } catch {
                if !Task.isCancelled { updateError = error.localizedDescription }
            }
        }
    }
}

private struct OwnedConversationBottomKey: PreferenceKey {
    static var defaultValue: CGFloat = 0
    static func reduce(value: inout CGFloat, nextValue: () -> CGFloat) { value = nextValue() }
}

/// One way a session may decide its permission asks, as the picker lists it.
struct PermissionRow: Identifiable, Equatable {
    /// The `PermissionMode` id; empty for "leave it to the Agent's settings".
    let id: String
    let title: String
    let detail: String
    let symbol: String
    var available = true
    /// Why it cannot be chosen now, said in Chinese.
    var reason: String?
    var risk = false

    init(_ mode: PermissionMode, available: Bool = true, reason: String? = nil) {
        id = mode.id; title = mode.title; detail = mode.detail; symbol = mode.symbol
        self.available = available; self.reason = reason; risk = mode.risky
    }
    init(id: String, title: String, detail: String, symbol: String) {
        self.id = id; self.title = title; self.detail = detail; self.symbol = symbol
    }
    /// The colors the Claude app gives its modes; a risky one warns.
    var tint: Color {
        if risk { return InterfaceStyle.warning }
        return switch id {
        case "acceptEdits": .purple
        case "plan": .blue
        case "auto": .orange
        default: .primary
        }
    }
    /// The options a session offers, as rows.
    static func offered(_ permission: SessionPermission) -> [PermissionRow] {
        permission.options.compactMap { option in
            option.mode.map {
                PermissionRow($0, available: option.available,
                              reason: option.reason.map { BridgeFailure.host($0).localizedDescription })
            }
        }
    }
}

/// How the session's actions are approved, chosen as the official apps do: each mode with
/// its icon and what it does, the current one checked. A risky one asks to be confirmed.
/// Pushed from "+"'s sheet, and goes back to it once a choice takes.
struct PermissionPicker: View {
    @Environment(\.dismiss) private var dismiss
    let title: String
    let rows: [PermissionRow]
    let selected: String?
    /// Said under the list, such as when a choice takes effect.
    var note: String?
    var error: String?
    var busy = false
    /// Whether the choice took; the picker stays to show why not.
    let onChoose: (String) async -> Bool
    @State private var confirming: PermissionRow?

    var body: some View {
        List {
            Section {
                ForEach(rows) { row in
                    Button { choose(row) } label: { label(row) }
                        .disabled(!row.available || busy)
                        .accessibilityAddTraits(row.id == selected ? .isSelected : [])
                }
            } footer: {
                VStack(alignment: .leading, spacing: 6) {
                    if let error {
                        Label(error, systemImage: "exclamationmark.circle")
                            .foregroundStyle(InterfaceStyle.failure)
                    }
                    if let note { Text(note) }
                }
            }
        }
        .listStyle(.insetGrouped)
        .navigationTitle(title).navigationBarTitleDisplayMode(.inline)
        .confirmationDialog(confirming?.title ?? "", isPresented: Binding(
            get: { confirming != nil }, set: { if !$0 { confirming = nil } }), titleVisibility: .visible) {
            Button("允许\(confirming?.title ?? "")", role: .destructive) {
                if let row = confirming { take(row.id) }
                confirming = nil
            }
            Button("取消", role: .cancel) { confirming = nil }
        } message: {
            Text("之后 Agent 可以编辑工作区外的文件、访问互联网，且不会再询问。")
        }
    }

    private func choose(_ row: PermissionRow) {
        if row.risk && row.id != selected { confirming = row } else { take(row.id) }
    }
    private func take(_ id: String) {
        Task { if await onChoose(id) { dismiss() } }
    }

    private func label(_ row: PermissionRow) -> some View {
        HStack(spacing: 12) {
            Image(systemName: row.symbol)
                .font(.title3).frame(width: 32)
                .foregroundStyle(row.tint)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(row.title).font(.body)
                    .foregroundStyle(row.risk ? InterfaceStyle.warning : Color.primary)
                Text(row.detail).font(.subheadline).foregroundStyle(.secondary)
                if let reason = row.reason, !row.available {
                    Text(reason).font(.caption).foregroundStyle(.secondary)
                }
            }
            Spacer(minLength: 0)
            if row.id == selected {
                Image(systemName: "checkmark").font(.body.weight(.semibold)).accessibilityHidden(true)
            }
        }
        .frame(minHeight: 44)
        .contentShape(Rectangle())
    }
}
