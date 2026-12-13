import MeerkatKit
import SwiftUI

struct ConversationView: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Bindable var session: ConversationDemo
    @State private var readingPosition = ConversationReadingPosition()
    @State private var latest = TranscriptBottomRequest()
    @State private var expandedComposer = false
    @FocusState private var composing: Bool

    var body: some View {
        transcript
        .background { ReadingPageBackground() }
        .modifier(ReplyTranslationHost())
        .modifier(ConversationTitle(title: session.title, agent: session.agent,
            project: "\(HostPath.lastComponent(of: session.workspace) ?? session.workspace) · 本地演示"))
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    Text(session.title)
                    Divider()
                    Button("复制会话文字", systemImage: "doc.on.doc") {
                        UIPasteboard.general.string = session.timeline.items.compactMap { row in
                            switch row.content {
                            case let .user(text, _): "你：\n\(text)"
                            case let .marker(marker): marker.label
                            case let .answers(answers): "你：\n\(answers.text)"
                            case let .assistant(text): "\(session.agent)：\n\(text)"
                            case let .questions(questions): "\(session.agent)：\n\(questions.text)"
                            case let .notice(text): text
                            case let .tool(tool): "\(tool.name)：\n\(tool.input)\n\(tool.output ?? "")"
                            case let .toolActivity(activity): "工具活动：\(activity.summary)"
                            }
                        }.joined(separator: "\n\n")
                    }
                } label: { Image(systemName: "ellipsis") }
                .accessibilityLabel("会话操作")
            }
        }
        .safeAreaInset(edge: .bottom, spacing: 0) { composer }
        .sheet(isPresented: $expandedComposer, onDismiss: { composing = true }) {
            NavigationStack {
                TextEditor(text: $session.draft)
                    .font(.body).padding(16)
                    .accessibilityLabel("展开的消息输入框")
                    .navigationTitle("编辑指令")
                    .navigationBarTitleDisplayMode(.inline)
                    .toolbar {
                        ToolbarItem(placement: .confirmationAction) {
                            Button("完成") { expandedComposer = false }
                        }
                    }
            }
        }
        .onDisappear { session.stopStreaming() }
    }

    private var transcript: some View {
        GeometryReader { viewport in
            ScrollView {
                VStack(spacing: 0) {
                    VStack(alignment: .leading, spacing: 24) {
                        if session.timeline.items.isEmpty {
                            ContentUnavailableView("从一条指令开始", systemImage: "bubble.left.and.text.bubble.right",
                                description: Text("输入你希望 agent 处理的任务。这里的消息仅用于本地演示。"))
                        }
                        Text("演示会话 · 消息和命令均不会发送到主机")
                            .font(.caption).foregroundStyle(.secondary)
                            .frame(maxWidth: .infinity).padding(.top, 4)
                        TranscriptRows(items: session.timeline.items) { item in row(item) }
                        if session.running || session.pendingApproval {
                            ConversationActivityView(activity: session.pendingApproval ? .waiting : .running,
                                                     waitingForApproval: session.pendingApproval)
                        }
                    }
                    .padding(.horizontal, 20).padding(.vertical, 20)
                    // Outside the lazy stack so history scrolling cannot remove
                    // the bottom observer and accidentally re-enable following.
                    Color.clear.frame(height: 1)
                        .background(GeometryReader { geometry in
                            Color.clear.preference(key: ConversationBottomKey.self,
                                value: geometry.frame(in: .named("conversation")).maxY)
                        })
                }
            }
            .coordinateSpace(name: "conversation")
            .scrollDismissesKeyboard(.interactively)
            .contentShape(Rectangle())
            .onTapGesture {
                UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder),
                    to: nil, from: nil, for: nil)
            }
            .simultaneousGesture(DragGesture(minimumDistance: 8)
                .onChanged { value in
                    if value.translation.height > abs(value.translation.width) {
                        readingPosition.readHistory()
                    }
                })
            .onPreferenceChange(ConversationBottomKey.self) { bottom in
                readingPosition.viewportChanged(bottom: Double(bottom), height: Double(viewport.size.height))
                // Pin after layout while following; a manual return to the bottom resumes it.
                if readingPosition.followsLatest && bottom > viewport.size.height + 1 { latest.request() }
            }
            .onChange(of: session.timeline) { _, _ in
                readingPosition.contentChanged()
                if readingPosition.followsLatest { latest.request() }
            }
            .onChange(of: viewport.size.height) { _, _ in
                if readingPosition.followsLatest { latest.request() }
            }
            .onChange(of: session.running) { _, _ in
                if readingPosition.followsLatest { latest.request() }
            }
            .onAppear { latest.request() }
            .modifier(ScrollsToTranscriptBottom(request: latest, following: readingPosition.followsLatest,
                                                leftBottom: { readingPosition.readHistory() }))
            .overlay(alignment: .bottomTrailing) {
                if !readingPosition.followsLatest {
                    Button {
                        readingPosition.reachLatest()
                        latest.request(animated: !reduceMotion)
                    } label: {
                        Label(readingPosition.hasUnreadOutput ? "有新内容 · 回到最新" : "回到最新", systemImage: "arrow.down")
                    }.buttonStyle(FloatingActionStyle()).padding(16)
                }
            }
        }
    }

    @ViewBuilder private func row(_ item: ConversationItem) -> some View {
        switch item.content {
        case let .user(text, images):
            ConversationMessageView(text: text, user: true, images: images, annotations: item.annotations)
        case let .marker(marker):
            ConversationMessageView(marker: marker)
        case let .answers(answers):
            ConversationMessageView(answers: answers)
        case let .assistant(text):
            ConversationMessageView(text: text, user: false)
        case let .questions(questions):
            ConversationQuestionCard(questions: questions, agent: session.agent,
                                     answers: session.timeline.answers(to: questions))
        case let .tool(tool):
            ConversationToolCard(tool: tool) { allow in session.decide(id: item.id, allow: allow) }
        case let .toolActivity(activity):
            ToolActivityRow(activity: activity, workspace: "")
        case let .notice(text):
            Label(text, systemImage: "info.circle")
                .font(.caption).foregroundStyle(.secondary).frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private var composer: some View {
        let availability = ComposerAvailability(text: session.draft, connected: true, running: session.running)
        return VStack(alignment: .leading, spacing: 10) {
            Divider()
            HStack(spacing: 8) {
                Circle().fill(session.pendingApproval ? InterfaceStyle.warning : .secondary)
                    .frame(width: 6, height: 6).accessibilityHidden(true)
                Text(session.status).font(.caption).foregroundStyle(.secondary)
                Spacer()
                if availability.canStop {
                    Button(role: .destructive) { session.stop() } label: {
                        Label("停止", systemImage: "stop.fill").font(.caption.weight(.semibold))
                            .modifier(MinimumActionTarget())
                    }.buttonStyle(SessionActionStyle()).accessibilityLabel("停止本地演示")
                }
                Button {
                    composing = false
                    expandedComposer = true
                } label: {
                    Image(systemName: "arrow.up.left.and.arrow.down.right")
                        .frame(width: 44, height: 44)
                }
                .accessibilityLabel("展开编辑指令")
            }
            .padding(.horizontal, 20)
            HStack(alignment: .bottom, spacing: 10) {
                TextField("补充指令…", text: $session.draft, axis: .vertical)
                    .lineLimit(1...6).font(.body).focused($composing)
                    .padding(.leading, 16).padding(.vertical, 13)
                    .accessibilityLabel("消息输入框")
                Button {
                    readingPosition.reachLatest()
                    session.send()
                } label: {
                    SendMessageLabel(sending: false)
                }
                .buttonStyle(SendMessageStyle())
                .disabled(!availability.canSend)
                .accessibilityLabel("发送演示消息")
                .padding(6)
            }
            .background(InterfaceStyle.contentSurface, in: RoundedRectangle(cornerRadius: InterfaceStyle.Radius.composer))
            .padding(.horizontal, InterfaceStyle.Spacing.page)
            Text("本地演示，不会执行真实任务")
                .font(.footnote).foregroundStyle(.secondary).frame(maxWidth: .infinity).padding(.horizontal, 20)
        }
        .padding(.bottom, 8)
        .modifier(BottomBarSurface())
    }
}

private struct ConversationBottomKey: PreferenceKey {
    static var defaultValue: CGFloat = 0
    static func reduce(value: inout CGFloat, nextValue: () -> CGFloat) { value = nextValue() }
}
