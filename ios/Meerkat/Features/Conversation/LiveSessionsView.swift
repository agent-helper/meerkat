import MeerkatKit
import SwiftUI

struct LiveSessionsView: View {
    @Environment(ConnectionController.self) private var connection
    @Environment(\.scenePhase) private var scenePhase
    private let bridge: BridgeClient
    private let store: CatalogProjects
    @Binding private var search: String
    private let selectedProjectID: String?
    private let onConnect: () -> Void
    private let onCreateSession: (String) -> Void
    @State private var pull = PullRefreshState()
    @State private var pullRefreshing = false

    init(bridge: BridgeClient, store: CatalogProjects, search: Binding<String>, selectedProjectID: String? = nil, onConnect: @escaping () -> Void = {}, onCreateSession: @escaping (String) -> Void = { _ in }) {
        self.onConnect = onConnect
        self.bridge = bridge
        self.selectedProjectID = selectedProjectID
        self.onCreateSession = onCreateSession
        _search = search
        self.store = store
    }
    private var connected: Bool {
        if case .connected = connection.phase { return true }; return false
    }
    /// Also while resuming after the background, so the list doesn't flash offline.
    private var looksConnected: Bool { connection.phase.looksConnected }
    private var canRefresh: Bool { connected && scenePhase == .active }
    /// Disconnected: pulling down tries now instead of at the next automatic attempt.
    private var canReconnect: Bool {
        if case .disconnected = connection.phase { return scenePhase == .active }; return false
    }
    private var filteredProjects: [CatalogProject] {
        CatalogProject.filtered(store.projects, selectedID: selectedProjectID, query: search)
    }
    var body: some View {
        ScrollView {
            // Not a List: no empty List sections. Project headers still pin while their sessions scroll beneath.
            LazyVStack(alignment: .leading, spacing: 0, pinnedViews: [.sectionHeaders]) {
                if let error = store.error {
                    HStack {
                        Label(error, systemImage: "exclamationmark.triangle")
                            .font(.footnote).foregroundStyle(InterfaceStyle.failure)
                        Spacer()
                        Button { Task { await store.refresh() } } label: {
                            Text("重试").modifier(MinimumActionTarget())
                        }
                            .disabled(!canRefresh || store.loading)
                    }.padding(.vertical, 10)
                }
                if let warning = store.warning {
                    Label(warning, systemImage: "exclamationmark.triangle")
                        .font(.footnote).foregroundStyle(InterfaceStyle.warning).padding(.vertical, 8)
                }
                if store.noProjects && search.isEmpty {
                    Text("请在主机上创建或导入项目")
                        .font(.footnote).foregroundStyle(.secondary).padding(.vertical, 8)
                }
                ForEach(filteredProjects) { project in
                    Section {
                        ForEach(project.sessions) { session in
                            NavigationLink(value: session.id) {
                                HStack(spacing: 12) {
                                    // A cached status is only the last record: offline, none is shown.
                                    CompactSessionRow(title: session.title, agent: session.agentLabel,
                                        isRunning: looksConnected && session.isActive,
                                        waitingForInput: looksConnected && session.status == "needs_input")
                                    Image(systemName: "chevron.right")
                                        .font(.caption.weight(.semibold)).foregroundStyle(.tertiary)
                                }
                                .padding(.vertical, 4)
                                .frame(minHeight: 44)
                                .contentShape(Rectangle())
                                .opacity(looksConnected ? 1 : 0.46)
                            }
                            .buttonStyle(.plain)
                            .disabled(!looksConnected)
                            .accessibilityHint(looksConnected ? "" : "连接主机后可打开会话")
                        }
                        if let error = store.projectErrors[project.id] {
                            Label(error, systemImage: "exclamationmark.circle")
                                .font(.footnote).foregroundStyle(InterfaceStyle.failure).padding(.top, 8)
                        }
                        if project.next != nil {
                            Button {
                                Task { await store.loadMore(project: project.id) }
                            } label: {
                                HStack(spacing: 8) {
                                    if store.loadingProjects.contains(project.id) { ProgressView() }
                                    Text(store.loadingProjects.contains(project.id) ? "正在加载…" :
                                        "\(store.projectErrors[project.id] == nil ? "加载下 5 条" : "重试加载") · \(project.sessions.count)/\(project.total)")
                                }
                                .font(.caption).frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                                .contentShape(Rectangle())
                            }
                            // Not dimmed by pushed refreshes: a tap waits for the one under way.
                            .disabled(!canRefresh || store.loadingProjects.contains(project.id))
                            Divider()
                        }
                        Color.clear.frame(height: 8)
                    } header: {
                        GithubProjectHeader(project: project, bridge: bridge, host: canRefresh && connection.supportsGithub && !project.isTemporary && !project.isGone ? connection.activeHostID : nil,
                            create: project.isTemporary || project.isGone ? nil : { onCreateSession(project.id) })
                            .frame(maxWidth: .infinity, alignment: .leading)
                            // The page's own colour: unseen in place, it hides the rows a pinned header covers.
                            .background(InterfaceStyle.readingBackground)
                    }
                }
                if looksConnected && store.loaded && !store.hostLoading && filteredProjects.isEmpty && store.error == nil {
                    if search.isEmpty {
                        ContentUnavailableView("暂无可查看的会话", systemImage: "bubble.left.and.bubble.right")
                    } else { ContentUnavailableView.search(text: search) }
                }
                if looksConnected && store.projects.isEmpty && (store.loading || store.hostLoading) {
                    ProgressView("正在读取会话…").frame(maxWidth: .infinity).padding(.vertical, 24)
                }
            }
            .padding(.horizontal, 20).padding(.top, 8).padding(.bottom, 16)
        }
        .overlay {
            if !looksConnected && store.projects.isEmpty {
                ContentUnavailableView {
                    if case let .disconnected(_, reason) = connection.phase {
                        Label(reason.title, systemImage: reason.needsUserAction ? "exclamationmark.triangle" : "desktopcomputer")
                    } else {
                        Label("会话，从这里开始", systemImage: "bubble.left.and.bubble.right")
                    }
                } description: {
                    if case let .disconnected(_, reason) = connection.phase {
                        Text(reason.detail)
                    } else {
                        Text("连接主机，查看和继续你的 agent 会话。")
                    }
                } actions: {
                    if case .connecting = connection.phase {
                        ProgressView("正在连接主机…")
                    } else if case .pairing = connection.phase {
                        ProgressView("正在配对主机…")
                        Button("取消配对") { connection.cancelPairing() }
                    } else if case .disconnected = connection.phase {
                        Button("管理连接", action: onConnect)
                            .buttonStyle(.bordered)
                            .controlSize(.large)
                            .tint(.primary)
                    } else {
                        Button("连接主机", action: onConnect)
                            .buttonStyle(.bordered)
                            .controlSize(.large)
                            .tint(.primary)
                    }
                }
            }
        }
        // How far the list is pulled down past its top, from the scroll view itself: a frame
        // preference in the content is sent once and never again while scrolling (seen on iOS 27).
        .onScrollGeometryChange(for: CGFloat.self) { geometry in
            -(geometry.contentOffset.y + geometry.contentInsets.top)
        } action: { _, distance in pull.update(offset: Double(distance)) }
        .simultaneousGesture(DragGesture(minimumDistance: 10)
            .onChanged { _ in pull.beginDrag() }
            .onEnded { _ in
                if pull.release() { refreshFromPull() }
            })
        .overlay(alignment: .top) {
            if (canRefresh || canReconnect) && (pullRefreshing || (pull.dragging && pull.distance > 12)) {
                HStack(spacing: 6) {
                    if pullRefreshing { ProgressView().controlSize(.small) }
                    else { Image(systemName: pull.ready ? "arrow.up" : "arrow.down") }
                    if pullRefreshing { Text("正在刷新…") }
                    else if canReconnect { Text(pull.ready ? "松开重新连接" : "下拉重新连接") }
                    else { Text(pull.ready ? "松开刷新" : "下拉刷新") }
                }
                .font(.caption).padding(.horizontal, 12).padding(.vertical, 8)
                .background(.regularMaterial, in: Capsule())
                .padding(.top, 8)
                .allowsHitTesting(false)
                .accessibilityHidden(true)
            }
        }
        .accessibilityAction(named: Text(canReconnect ? "重新连接" : "刷新会话")) { refreshFromPull() }
        .modifier(SessionListScrollEdges())
        .safeAreaInset(edge: .top, spacing: 0) {
            // Pinned above the list so the cached rows scroll under it, not away with it.
            VStack(spacing: 0) {
                // The connection holds the catalog subscription; this page only shows it.
                if let updateError = connection.catalogUpdateError {
                    UpdateSubscriptionFailure(error: updateError) { connection.retryCatalogUpdates() }
                }
                if !looksConnected && !store.projects.isEmpty {
                    // One height for every phase, so connecting ↔ offline doesn't shift the list.
                    offlineNotice
                        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                        .padding(.horizontal, 20).padding(.vertical, 4)
                }
            }
            .modifier(BottomBarSurface())
        }
        .onChange(of: canRefresh, initial: true) { _, canRefresh in
            if !canRefresh { _ = pull.release() }
        }
    }
    @ViewBuilder
    private var offlineNotice: some View {
        switch connection.phase {
        case let .disconnected(_, reason) where reason.needsUserAction:
            Button(action: onConnect) {
                HStack(spacing: 8) {
                    Label("\(reason.title) · 显示本地缓存", systemImage: "exclamationmark.triangle")
                        .font(.caption).foregroundStyle(InterfaceStyle.warning)
                    Spacer(minLength: 8)
                    Image(systemName: "chevron.right")
                        .font(.caption.weight(.semibold)).foregroundStyle(.tertiary)
                        .accessibilityHidden(true)
                }
                .frame(minHeight: 44)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityHint("查看连接")
        case .disconnected:
            Label("主机离线 · 显示本地缓存，上线后自动连接", systemImage: "wifi.slash")
                .font(.caption).foregroundStyle(.secondary)
        case .connecting, .pairing:
            HStack(spacing: 8) {
                ProgressView().controlSize(.mini)
                Text("正在连接主机 · 显示本地缓存")
            }
            .font(.caption).foregroundStyle(.secondary)
        case .connected, .resuming, .unpaired:
            Label("未连接 · 显示本地缓存", systemImage: "wifi.slash")
                .font(.caption).foregroundStyle(.secondary)
        }
    }

    private func refreshFromPull() {
        if canReconnect { return connection.retry() }
        guard canRefresh, !pullRefreshing else { return }
        pullRefreshing = true
        Task { @MainActor in
            defer { pullRefreshing = false }
            await store.refresh()
        }
    }

}

/// The top edge keeps the system effect: the navigation bar has no background of its own,
/// so it is what keeps rows from showing through the status bar and title. Soft, because
/// automatic picks hard for the pinned headers: a hairline and a gray band under the bar.
/// Availability remains local so the iOS 18–25 fallback keeps native scrolling.
private struct SessionListScrollEdges: ViewModifier {
    @ViewBuilder
    func body(content: Content) -> some View {
        if #available(iOS 26.0, *) {
            content.scrollEdgeEffectStyle(.soft, for: [.top, .bottom])
        } else {
            content
        }
    }
}

/// A session's screen, chosen as it opens: one continued from the phone turns owned while it
/// shows, and stays on the screen it opened on.
struct SessionConversationView: View {
    let session: CatalogSession
    let bridge: BridgeClient
    let cache: CatalogCache
    @State private var owned: Bool
    init(session: CatalogSession, bridge: BridgeClient, cache: CatalogCache) {
        self.session = session; self.bridge = bridge; self.cache = cache
        _owned = State(initialValue: session.kind == "owned" && !session.sessionID.hasPrefix("live-"))
    }
    var body: some View {
        if owned {
            OwnedConversationView(session: session)
        } else {
            LiveConversationView(session: session, bridge: bridge, cache: cache)
        }
    }
}

struct LiveConversationView: View {
    @Environment(ConnectionController.self) private var connection
    let session: CatalogSession
    let bridge: BridgeClient
    let cache: CatalogCache
    var body: some View {
        LiveConversationContent(session: session, bridge: bridge, cache: cache, sourceFilter: connection.sessionSourceFilter,
            draft: connection.conversationDrafts.draft(host: connection.activeHostID ?? "unpaired",
                provider: session.provider, sessionID: session.sessionID))
            .modifier(ReplyTranslationHost())
    }
}

private struct LiveConversationContent: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(ConnectionController.self) private var connection
    @Environment(\.scenePhase) private var scenePhase
    @Bindable var draft: ConversationDraft
    @State private var store: CatalogConversation
    @State private var control: ControlledConversation
    @State private var updateError: String?
    @State private var updateAttempt = 0
    @State private var reading = ConversationReadingPosition()
    @State private var latest = TranscriptBottomRequest()
    /// The row that was first before「加载更早」, kept at the top once the earlier rows arrive.
    @State private var keepAtTop: UUID?
    @State private var fork: SessionFork?
    @State private var choosingForkPoint = false
    @State private var showingPull = false

    init(session: CatalogSession, bridge: BridgeClient, cache: CatalogCache, sourceFilter: SessionSourceFilter, draft: ConversationDraft) {
        self.draft = draft
        _control = State(initialValue: ControlledConversation(session: session, draft: draft, external: true, bridge: bridge))
        _store = State(initialValue: CatalogConversation(session: session, cache: cache, sourceFilter: sourceFilter, bridge: bridge))
    }
    private var canRefresh: Bool {
        guard scenePhase == .active else { return false }
        if case .connected = connection.phase { return true }; return false
    }
    private var activity: ConversationActivity {
        control.activity(connected: connection.phase.looksConnected)
    }
    private var hostOffset: () -> TimeInterval? { { [bridge = connection.bridge] in bridge.hostClockOffset } }
    private var forkPoints: [SessionForkPoint] {
        store.transcript.timeline.items.compactMap { item in
            guard let id = item.forkID, case let .assistant(text) = item.content else { return nil }
            return SessionForkPoint(id: id, text: text)
        }
    }
    /// Opens a Fork through the reply `forkID` names, when the Host takes one now.
    private func forkAction(_ forkID: String?) -> (() -> Void)? {
        guard let forkID, canRefresh, control.canFork(through: forkID) else { return nil }
        return { fork = control.fork(through: forkID) }
    }
    var body: some View {
        transcript
        .modifier(ConversationTopBar {
            if let updateError {
                UpdateSubscriptionFailure(error: updateError) { updateAttempt += 1 }
            }
            if !connection.phase.looksConnected {
                Label("显示本地缓存 · 连接恢复后自动更新", systemImage: "wifi.slash")
                    .font(.footnote).foregroundStyle(.secondary).padding(12)
            }
            if let error = store.error {
                HStack {
                    Label(error, systemImage: "exclamationmark.triangle").font(.footnote)
                    Spacer()
                    Button { Task { await store.synchronize() } } label: {
                        Text("重试").modifier(MinimumActionTarget())
                    }.disabled(store.loading || !canRefresh)
                }.foregroundStyle(InterfaceStyle.failure).padding(.horizontal, 20).padding(.vertical, 8)
            }
        })
        .background { ReadingPageBackground() }
        .modifier(ViewedConversation(id: store.session.id))
        .modifier(ConversationTitle(title: store.session.title, agent: store.session.agentLabel, project: store.session.projectLabel,
            updated: store.session.updatedDate(hostOffset: hostOffset())))
        .toolbar(.visible, for: .navigationBar)
        .navigationBarTitleDisplayMode(.inline)
        .modifier(ConversationBottomBar {
            VStack(spacing: 0) {
                SubagentTasksButton(snapshot: store.transcript.subagents, offline: !connection.phase.looksConnected, hostOffset: hostOffset)
                SessionControlPanel(store: control, connected: canRefresh,
                    offline: !connection.phase.looksConnected,
                    onFork: { fork = control.fork(through: nil) }) { reading.reachLatest() }
            }
        })
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    Text(store.session.title)
                    if canRefresh, connection.supportsGithub, store.session.projectID != nil {
                        Button("当前分支的 PR", systemImage: "arrow.triangle.branch") { showingPull = true }
                    }
                    if let branch = control.worktree?.branch {
                        Label(branch, systemImage: "arrow.triangle.branch")
                    }
                    Divider()
                    Button("刷新历史", systemImage: "arrow.clockwise") { Task { await store.synchronize() } }.disabled(store.loading || !canRefresh)
                    if control.offersFork {
                        Button("选择回复分叉", systemImage: "list.bullet") { choosingForkPoint = true }
                            .disabled(!canRefresh || forkPoints.isEmpty)
                        Button(control.forkMenuTitle, systemImage: "arrow.triangle.branch") { fork = control.fork(through: nil) }
                            .disabled(!canRefresh || !control.canFork(through: nil))
                    }
                    Button("复制会话文字", systemImage: "doc.on.doc") {
                        UIPasteboard.general.string = store.transcript.timeline.items.map { item in
                            switch item.content {
                            case let .user(text, _): return "你：\n\(text)"
                            case let .marker(marker): return marker.label
                            case let .answers(answers): return "你：\n\(answers.text)"
                            case let .assistant(text): return "\(store.session.agentLabel)：\n\(text)"
                            case let .questions(questions): return "\(store.session.agentLabel)：\n\(questions.text)"
                            case let .notice(text): return text
                            case let .tool(tool): return "\(tool.name)：\n\(tool.input)\n\(tool.output ?? "")"
                            case let .toolActivity(activity): return "工具活动：\(activity.summary)"
                            }
                        }.joined(separator: "\n\n")
                    }
                } label: { Image(systemName: "ellipsis") }
                .accessibilityLabel("会话操作")
            }
        }
        .sheet(isPresented: $showingPull) {
            if let project = store.session.projectID, let host = connection.activeHostID, canRefresh {
                GithubPullSheet(bridge: connection.bridge, host: host, project: project, checkout: store.session.workspace) { prompt in
                    draft.text += (draft.text.isEmpty ? "" : "\n\n") + prompt
                    showingPull = false
                }.id(host + "/" + store.session.id)
            }
        }
        .modifier(SessionForkPickerPresentation(isPresented: $choosingForkPoint,
            points: forkPoints, connected: canRefresh) { id in
                guard canRefresh else { return }
                fork = control.fork(through: id)
            })
        .modifier(SessionForkPresentation(fork: $fork))
        .onChange(of: control.session.sessionID) { _, id in
            guard let host = connection.activeHostID else { return }
            connection.conversationDrafts.link(draft, host: host, provider: control.session.provider, sessionID: id)
        }
        .task(id: "\(canRefresh)-\(updateAttempt)-\(control.session.sessionID)") {
            guard canRefresh else { return }
            updateError = nil
            do {
                try await connection.bridge.observeUpdates(scope: .conversation(
                    provider: control.session.provider, sessionID: control.session.sessionID,
                    sourceFilter: connection.sessionSourceFilter)) {
                    await control.refresh()
                    await store.refreshChanges()
                }
            } catch {
                if !Task.isCancelled { updateError = error.localizedDescription }
            }
        }
    }
    private var transcript: some View {
        GeometryReader { viewport in
            ScrollView {
                VStack(spacing: 0) {
                    VStack(alignment: .leading, spacing: 24) {
                        if let notice = store.notice { noticeRow(notice) }
                        if store.canLoadEarlier {
                            Button {
                                Task {
                                    let anchor = store.transcript.timeline.items.first?.id
                                    reading.readHistory()
                                    keepAtTop = anchor
                                    await store.loadEarlier()
                                    // Nothing was inserted above it, so nothing will clear it.
                                    if store.transcript.timeline.items.first?.id == anchor { keepAtTop = nil }
                                }
                            } label: {
                                Text("加载更早的消息").frame(maxWidth: .infinity).modifier(MinimumActionTarget())
                            }.disabled(store.loading || !canRefresh)
                        }
                        if store.transcript.historyTruncated { noticeRow("历史已截断，仅显示 runtime 提供的最近内容") }
                        if store.transcript.timeline.items.isEmpty && !store.loading && store.error == nil {
                            ContentUnavailableView("暂无消息", systemImage: "text.bubble", description: Text("此会话尚无可显示的文字，后续内容会自动更新。"))
                        }
                        TranscriptRows(items: store.transcript.timeline.items) { item in row(item) }
                        if let plan = store.transcript.plan { AgentPlanCard(plan: plan) }
                        if let inlineActivity = control.inlineActivity(connected: connection.phase.looksConnected) {
                            ConversationActivityView(activity: inlineActivity,
                                waitingForApproval: control.pendingRequests.contains { $0.kind == "approval" },
                                since: control.since(inlineActivity), hostOffset: hostOffset)
                        }
                        // What waits for this turn comes after it.
                        QueuedMessages(store: control, connected: canRefresh) { reading.reachLatest() }
                    }
                    .frame(maxWidth: 820).frame(maxWidth: .infinity)
                    .padding(20)
                    Color.clear.frame(height: 1)
                        .background(GeometryReader { geometry in
                            Color.clear.preference(key: LiveConversationBottomKey.self,
                                value: geometry.frame(in: .named("live-conversation")).maxY)
                        })
                }
            }
            .scrollDismissesKeyboard(.interactively)
            .contentShape(Rectangle())
            .onTapGesture {
                UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder),
                    to: nil, from: nil, for: nil)
            }
            .coordinateSpace(name: "live-conversation")
            .simultaneousGesture(DragGesture(minimumDistance: 8).onChanged { value in
                if value.translation.height > abs(value.translation.width) { reading.readHistory() }
            })
            .onPreferenceChange(LiveConversationBottomKey.self) { bottom in
                reading.viewportChanged(bottom: Double(bottom), height: Double(viewport.size.height))
                if reading.followsLatest && bottom > viewport.size.height + 1 { latest.request() }
            }
            .onChange(of: store.transcript.timeline) { _, _ in
                reading.contentChanged()
                if reading.followsLatest { latest.request() }
            }
            .onChange(of: viewport.size.height) { _, _ in
                if reading.followsLatest { latest.request() }
            }
            .onChange(of: activity) { _, _ in
                if reading.followsLatest { latest.request() }
            }
            .onChange(of: control.queue) { _, _ in
                if reading.followsLatest { latest.request() }
            }
            .onChange(of: store.transcript.plan) { _, _ in
                if reading.followsLatest { latest.request() }
            }
            .onAppear { if reading.followsLatest { latest.request() } }
            .modifier(ScrollsToTranscriptBottom(request: latest, following: reading.followsLatest,
                                                leftBottom: { reading.readHistory() },
                                                keepAtTop: $keepAtTop, firstRow: store.transcript.timeline.items.first?.id))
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
    }
    @ViewBuilder private func row(_ item: ConversationItem) -> some View {
        switch item.content {
        case let .user(text, images):
            ConversationMessageView(text: text, user: true, images: images, annotations: item.annotations)
                .environment(\.refreshConversationImages) { Task { await store.refreshChanges() } }
        case let .marker(marker):
            ConversationMessageView(marker: marker)
        case let .answers(answers):
            ConversationMessageView(answers: answers)
        case let .assistant(text):
            ConversationMessageView(text: text, user: false, onFork: forkAction(item.forkID),
                                    showsReplyActions: item.replyTurn != nil, replyTurn: item.replyTurn)
        case let .questions(questions):
            ConversationQuestionCard(questions: questions, agent: store.session.agentLabel,
                                     answers: store.transcript.timeline.answers(to: questions))
        case let .notice(text): noticeRow(text)
        case let .tool(tool):
            // Live Bridge has no reliable per-tool execution outcome. Never infer success.
            ConversationToolEventView(tool: tool)
        case let .toolActivity(activity):
            ToolActivityRow(activity: activity, workspace: store.session.workspace, subagents: store.transcript.subagents, hostOffset: hostOffset)
        }
    }
    private func noticeRow(_ text: String) -> some View {
        Label { Text(verbatim: text).textSelection(.enabled) } icon: { Image(systemName: "info.circle") }
            .font(.caption).foregroundStyle(.secondary).frame(maxWidth: .infinity, alignment: .leading)
    }
}

private struct LiveConversationBottomKey: PreferenceKey {
    static var defaultValue: CGFloat = 0
    static func reduce(value: inout CGFloat, nextValue: () -> CGFloat) { value = nextValue() }
}

/// A failed subscription is visible and retried explicitly, never by a timer.
struct UpdateSubscriptionFailure: View {
    let error: String
    let retry: () -> Void

    var body: some View {
        HStack {
            Label(error, systemImage: "exclamationmark.triangle")
                .font(.footnote).foregroundStyle(InterfaceStyle.failure)
            Spacer()
            Button(action: retry) {
                Text("重试实时连接").font(.footnote).modifier(MinimumActionTarget())
            }
        }
        .padding(.horizontal, 20).padding(.vertical, 8)
    }
}
