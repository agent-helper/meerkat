import MeerkatKit
import SwiftUI

/// Takes the composer's place while an approval or a question waits on the phone, so it is
/// answered where it appears instead of behind the session controls.
struct PendingRequestCard: View {
    @Bindable var store: ControlledConversation
    let pending: SessionPendingRequest
    let connected: Bool
    /// Opens the form answering a question.
    var answer: () -> Void = {}

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            if pending.kind == "question" {
                QuestionCardContent(store: store, pending: pending, connected: connected, answer: answer)
            } else if pending.plan {
                PlanCardContent(store: store, pending: pending, connected: connected)
            } else {
                ApprovalCardContent(store: store, pending: pending, connected: connected)
            }
            if store.promptedRequestCount > 1 {
                Text("还有 \(store.promptedRequestCount - 1) 项待处理")
                    .font(.caption).foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .center)
            }
        }
        .modifier(ComposerCardSurface())
    }
}

/// The surface of a card shown in the composer's place.
struct ComposerCardSurface: ViewModifier {
    var padding: CGFloat = 20

    func body(content: Content) -> some View {
        content
            .padding(padding)
            .background {
                // On the shape only: a shadow on the whole card would also blur under its text.
                RoundedRectangle(cornerRadius: InterfaceStyle.Radius.composer, style: .continuous)
                    .fill(InterfaceStyle.contentSurface)
                    .shadow(color: .black.opacity(0.08), radius: 12, y: 2)
            }
            .overlay(RoundedRectangle(cornerRadius: InterfaceStyle.Radius.composer, style: .continuous)
                .strokeBorder(.primary.opacity(0.08)).allowsHitTesting(false))
            .frame(maxWidth: 680)
            .frame(maxWidth: .infinity)
            .padding(.horizontal, InterfaceStyle.Spacing.page).padding(.top, 8).padding(.bottom, 6)
    }
}

/// The session's error, shown on the card while it hides the composer's status rows;
/// the unconfirmed-operation retry stays above the card.
private struct PendingErrorRow: View {
    @Bindable var store: ControlledConversation
    let text: String?
    let connected: Bool
    var body: some View {
        if let text {
            VStack(spacing: 4) {
                Label(text, systemImage: "exclamationmark.circle")
                    .font(.footnote).foregroundStyle(InterfaceStyle.failure).textSelection(.enabled)
                Button("刷新状态") { Task { await store.refresh() } }
                    .font(.footnote).frame(minHeight: 44)
                    .disabled(!connected || store.sending)
            }
        }
    }
}

/// Content that scrolls once it is taller than `limit`, and otherwise keeps its own height.
/// Laid out rather than measured into state, which once left the card with no room for its
/// text: a hidden copy gives the height for the width offered. So its content holds no text
/// field, which would be built twice.
private struct CappedHeight<Content: View>: View {
    let limit: CGFloat
    @ViewBuilder let content: Content
    var body: some View {
        CappedHeightLayout(limit: limit) {
            content.hidden().allowsHitTesting(false).accessibilityHidden(true)
            ScrollView { content }.scrollBounceBehavior(.basedOnSize)
        }
    }
}

/// Sizes to its first subview's height for the width offered, at most `limit`, and fills
/// that with the second.
private struct CappedHeightLayout: Layout {
    let limit: CGFloat
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let ideal = subviews[0].sizeThatFits(ProposedViewSize(width: proposal.width, height: nil))
        return CGSize(width: proposal.width ?? ideal.width, height: min(ideal.height, limit))
    }
    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        subviews[0].place(at: bounds.origin, proposal: ProposedViewSize(width: bounds.width, height: nil))
        subviews[1].place(at: bounds.origin, proposal: ProposedViewSize(bounds.size))
    }
}

private struct ApprovalCardContent: View {
    @Environment(\.verticalSizeClass) private var verticalSizeClass
    @Bindable var store: ControlledConversation
    let pending: SessionPendingRequest
    let connected: Bool
    /// The decision this card sent, so only its button shows progress.
    @State private var choice: String?

    private var prompt: ApprovalPrompt { ApprovalPrompt(pending) }
    /// A short approval is allowed from the card; a truncated one only after its full text is read.
    private var direct: Bool {
        pending.operations.contains("approve") && !pending.truncated && store.approvalOffered(pending.id)
    }
    private var reviewable: Bool { pending.truncated && store.approvalOffered(pending.id) }
    private var canReject: Bool { store.canPerform(.respond(pending.id, "reject")) }
    private var locked: Bool { !connected || store.sending || store.hasUnconfirmedMutation }

    var body: some View {
        VStack(spacing: 16) {
            Image(systemName: "lock")
                .font(.title2.weight(.semibold)).foregroundStyle(.white)
                .frame(width: 52, height: 52)
                .background(InterfaceStyle.actionFill, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                .accessibilityHidden(true)
            VStack(spacing: 4) {
                Text(verbatim: prompt.title).font(.headline)
                if let note = prompt.note {
                    Text(verbatim: note).font(.subheadline).foregroundStyle(.secondary).lineLimit(3)
                }
            }
            .multilineTextAlignment(.center)
            if let subject = prompt.subject {
                CappedHeight(limit: verticalSizeClass == .compact ? 96 : 200) {
                    Text(verbatim: subject)
                        .font(prompt.code ? .callout.monospaced() : .callout)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 16).padding(.vertical, 12)
                }
                .background(InterfaceStyle.readingBackground, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            }
            // The full text and structured detail, read from the Host even when the list left it out.
            if !pending.truncated {
                Button("查看详情") { store.openApprovalReview(pending.id) }
                    .font(.footnote).foregroundStyle(.secondary)
                    .frame(minHeight: 44)
                    .disabled(locked)
            }
            if pending.truncated {
                Text(prompt.subject == nil ? "内容较长，查看全文后才能允许。" : "内容较长，这里只显示摘要；查看全文后才能允许。")
                    .font(.caption).foregroundStyle(.secondary).multilineTextAlignment(.center)
            } else if !direct {
                Text("此请求需在主机上批准，手机上只能拒绝。")
                    .font(.caption).foregroundStyle(.secondary).multilineTextAlignment(.center)
            }
            PendingErrorRow(store: store, text: store.error, connected: connected)
            HStack(spacing: 12) {
                if canReject || pending.operations.contains("reject") {
                    Button(role: .destructive) {
                        decide("reject")
                    } label: {
                        progressLabel("拒绝", for: "reject")
                    }
                    .buttonStyle(ApprovalActionStyle(expands: true))
                    .disabled(locked || !canReject)
                }
                if direct {
                    Button {
                        decide("approve")
                    } label: {
                        progressLabel("允许一次", for: "approve")
                    }
                    .buttonStyle(ApprovalActionStyle(primary: true))
                    .disabled(locked || !store.canPerform(.respond(pending.id, "approve")))
                } else if reviewable {
                    Button("查看全文") { store.openApprovalReview(pending.id) }
                        .buttonStyle(ApprovalActionStyle(primary: true))
                        .disabled(locked)
                }
            }
        }
        .frame(maxWidth: .infinity)
    }

    private func decide(_ operation: String) {
        choice = operation
        Task { await store.perform(.respond(pending.id, operation)) }
    }

    private func progressLabel(_ title: String, for operation: String) -> some View {
        HStack(spacing: 8) {
            if store.sending && choice == operation { ProgressView() }
            Text(title)
        }
    }
}

/// A question the Agent waits on: what it asks first, and the way into the form that answers
/// every question it asks.
private struct QuestionCardContent: View {
    @Environment(\.verticalSizeClass) private var verticalSizeClass
    @Bindable var store: ControlledConversation
    let pending: SessionPendingRequest
    let connected: Bool
    let answer: () -> Void

    private var locked: Bool { !connected || store.sending || store.hasUnconfirmedMutation }
    private var agent: String { store.session.provider == "claude" ? "Claude" : store.session.agentLabel }

    var body: some View {
        let count = pending.questions.count
        VStack(spacing: 16) {
            Image(systemName: "questionmark.bubble")
                .font(.title2.weight(.semibold)).foregroundStyle(.white)
                .frame(width: 52, height: 52)
                .background(InterfaceStyle.actionFill, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                .accessibilityHidden(true)
            VStack(spacing: 4) {
                Text(count > 1 ? "\(agent) 有 \(count) 个问题" : "\(agent) 有个问题").font(.headline)
                Text("回答后它会继续。").font(.subheadline).foregroundStyle(.secondary)
            }
            .multilineTextAlignment(.center)
            if let first = pending.questions.first {
                CappedHeight(limit: verticalSizeClass == .compact ? 96 : 200) {
                    VStack(alignment: .leading, spacing: 4) {
                        if let header = first.header {
                            Text(verbatim: header).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                        }
                        Text(verbatim: first.question).font(.callout)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 16).padding(.vertical, 12)
                }
                .background(InterfaceStyle.readingBackground, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            }
            if !store.answersOffered {
                Text("此问题需在主机上回答。")
                    .font(.caption).foregroundStyle(.secondary).multilineTextAlignment(.center)
            }
            PendingErrorRow(store: store, text: store.error, connected: connected)
            Button(count > 1 ? "回答 \(count) 个问题" : "回答", action: answer)
                .buttonStyle(ApprovalActionStyle(primary: true))
                .disabled(locked || !store.canAnswer(pending.id))
        }
        .frame(maxWidth: .infinity)
    }
}

/// The form answering a question request: each question under its header, the options to pick
/// (one, or several with checkmarks) with what each means beneath it, and a field for words of
/// the user's own where the question takes them, masked for a secret. Submits once every
/// question has an answer; a refusal says why here, the choices kept. Nothing typed is logged
/// or shown back.
struct QuestionAnswerSheet: View {
    @Bindable var store: ControlledConversation
    let pendingID: String
    @Binding var form: QuestionForm
    let connected: Bool
    let close: () -> Void
    @State private var failure: String?
    @State private var submitting = false
    @FocusState private var focused: Int?

    /// The question still waits for an answer.
    private var waiting: Bool { store.pendingRequests.contains { $0.id == pendingID } }

    var body: some View {
        NavigationStack {
            Form {
                if !waiting && !submitting {
                    Section {
                        Label("这个问题已不再等待回答：可能已在别处回答，或已被撤回。", systemImage: "info.circle")
                            .foregroundStyle(.secondary)
                    }
                }
                ForEach(form.questions.indices, id: \.self) { index in
                    question(index)
                }
            }
            .scrollDismissesKeyboard(.interactively)
            .navigationTitle(form.questions.count > 1 ? "回答 \(form.questions.count) 个问题" : "回答问题")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("关闭", action: close).disabled(submitting)
                }
            }
            .safeAreaInset(edge: .bottom, spacing: 0) { footer }
            .onChange(of: focused) { _, index in
                // Going to the field answers a single choice in the user's own words.
                if let index { form.chooseOwnWords(in: index) }
            }
        }
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
        // Opaque, so the sheet holds still under taps and drags (iOS 26 glass flexes).
        .presentationBackground(InterfaceStyle.background)
        .interactiveDismissDisabled(submitting)
    }

    @ViewBuilder private func question(_ index: Int) -> some View {
        let asked = form.questions[index]
        let header = asked.header ?? (form.questions.count > 1 ? "问题 \(index + 1)" : nil)
        Section {
            Text(verbatim: asked.question)
                .font(.body.weight(.semibold))
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
            ForEach(asked.options.indices, id: \.self) { option in
                let picked = form.isPicked(option, in: index)
                Button {
                    focused = nil
                    form.pick(option, in: index)
                } label: {
                    HStack(spacing: 12) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(verbatim: asked.options[option].label).foregroundStyle(.primary)
                            if let description = asked.options[option].description {
                                Text(verbatim: description).font(.footnote).foregroundStyle(.secondary)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        mark(picked, several: asked.multiSelect)
                    }
                    .contentShape(Rectangle())
                }
                .accessibilityAddTraits(picked ? .isSelected : [])
                .disabled(submitting)
            }
            if asked.other {
                ownWords(index, asked)
            }
        } header: {
            if let header { Text(verbatim: header).textCase(nil) }
        } footer: {
            if let problem = form.problem(in: index) {
                Text(problem).foregroundStyle(InterfaceStyle.failure)
            } else if asked.multiSelect {
                Text(asked.other ? "可多选，也可以补充自己的答案。" : "可多选。")
            }
        }
    }

    /// The field for the user's own words; for a single choice with options, picked as one is.
    @ViewBuilder private func ownWords(_ index: Int, _ asked: PendingQuestion) -> some View {
        let text = Binding(get: { form.text(in: index) }, set: { form.setText($0, in: index) })
        let prompt = asked.options.isEmpty ? "输入答案" : "其他答案"
        HStack(spacing: 12) {
            Group {
                if asked.secret {
                    SecureField(prompt, text: text)
                        .textInputAutocapitalization(.never).autocorrectionDisabled()
                } else {
                    TextField(prompt, text: text, axis: .vertical).lineLimit(1...6)
                }
            }
            .focused($focused, equals: index)
            .disabled(submitting)
            .accessibilityLabel(asked.options.isEmpty ? "答案" : "其他答案")
            if !asked.options.isEmpty && !asked.multiSelect {
                mark(form.writes(in: index), several: false)
            }
        }
    }

    @ViewBuilder private func mark(_ on: Bool, several: Bool) -> some View {
        Group {
            if several {
                Image(systemName: on ? "checkmark.circle.fill" : "circle")
                    .foregroundStyle(on ? InterfaceStyle.accent : Color.secondary)
            } else {
                Image(systemName: "checkmark").fontWeight(.semibold)
                    .foregroundStyle(InterfaceStyle.accent).opacity(on ? 1 : 0)
            }
        }
        .font(.body)
        .accessibilityHidden(true)
    }

    private var footer: some View {
        VStack(spacing: 10) {
            if let failure {
                Label(failure, systemImage: "exclamationmark.circle")
                    .font(.footnote).foregroundStyle(InterfaceStyle.failure).textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
            } else if !connected {
                Text("连接已断开，恢复连接后才能提交。").font(.caption).foregroundStyle(.secondary)
            } else if waiting && form.questions.count > 1 && form.unanswered > 0 {
                Text("还有 \(form.unanswered) 个问题未回答").font(.caption).foregroundStyle(.secondary)
            }
            Button(action: submit) {
                HStack(spacing: 8) {
                    if submitting { ProgressView() }
                    Text(submitting ? "正在提交…" : "提交")
                }
            }
            .buttonStyle(ApprovalActionStyle(primary: true))
            .disabled(!connected || submitting || !form.complete || !store.canAnswer(pendingID))
        }
        .padding(.horizontal, 20).padding(.vertical, 12)
        .background(InterfaceStyle.background)
    }

    private func submit() {
        focused = nil
        failure = nil
        submitting = true
        Task {
            if let failure = await store.answer(pendingID, with: form) {
                self.failure = failure
                submitting = false
            } else {
                // Left submitting while the sheet goes: the receipt already took the question off
                // the list, and the form would otherwise say it no longer waits.
                close()
            }
        }
    }
}

/// Claude's plan, asking to be carried out: the plan itself, a way to start it under each
/// mode the Host offers (the suggested one first), and one to keep planning with what to
/// change. A plan too long for the list is read in full before it starts.
private struct PlanCardContent: View {
    @Environment(\.verticalSizeClass) private var verticalSizeClass
    @Bindable var store: ControlledConversation
    let pending: SessionPendingRequest
    let connected: Bool
    /// The answer this card sent, so only its button shows progress.
    @State private var choice: String?
    @State private var feedback = ""

    private var locked: Bool { !connected || store.sending || store.hasUnconfirmedMutation }
    private var canKeepPlanning: Bool { store.canPerform(.respond(pending.id, "reject")) }

    var body: some View {
        VStack(spacing: 16) {
            Image(systemName: "list.bullet.clipboard")
                .font(.title2.weight(.semibold)).foregroundStyle(.white)
                .frame(width: 52, height: 52)
                .background(InterfaceStyle.actionFill, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                .accessibilityHidden(true)
            VStack(spacing: 4) {
                Text("计划已就绪").font(.headline)
                Text("按这个计划执行？").font(.subheadline).foregroundStyle(.secondary)
            }
            if let plan = pending.planText {
                CappedHeight(limit: verticalSizeClass == .compact ? 120 : 280) {
                    ConversationMarkdown(text: plan)
                        .padding(.horizontal, 16).padding(.vertical, 12)
                }
                .background(InterfaceStyle.readingBackground, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            } else {
                Text("计划较长，查看全文后才能开始执行。")
                    .font(.caption).foregroundStyle(.secondary).multilineTextAlignment(.center)
            }
            PendingErrorRow(store: store, text: store.error, connected: connected)
            VStack(spacing: 10) {
                if pending.planStarts.isEmpty {
                    if pending.truncated && store.approvalOffered(pending.id) {
                        Button("查看全文") { store.openApprovalReview(pending.id) }
                            .buttonStyle(ApprovalActionStyle(primary: true))
                            .disabled(locked)
                    }
                } else {
                    ForEach(Array(pending.planStarts.enumerated()), id: \.element) { index, operation in
                        Button { start(operation) } label: {
                            progressLabel(SessionPendingRequest.planStartTitle(operation), for: operation)
                        }
                        .buttonStyle(ApprovalActionStyle(primary: index == 0, expands: true))
                        .disabled(locked || !store.canPerform(.respond(pending.id, operation)))
                    }
                }
            }
            if canKeepPlanning || pending.operations.contains("reject") {
                VStack(spacing: 10) {
                    TextField("要改什么（可选）", text: $feedback, axis: .vertical)
                        .font(.callout).lineLimit(1...3)
                        .padding(.horizontal, 14).padding(.vertical, 10)
                        .background(InterfaceStyle.readingBackground, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                        .accessibilityLabel("修改意见")
                        .disabled(locked)
                    Button { keepPlanning() } label: { progressLabel("继续规划", for: "reject") }
                        .buttonStyle(ApprovalActionStyle(expands: true))
                        .disabled(locked || !canKeepPlanning)
                        .accessibilityHint("不开始执行，把修改意见交给 Claude 重新规划")
                }
            }
        }
        .frame(maxWidth: .infinity)
    }

    private func start(_ operation: String) {
        choice = operation
        Task { await store.perform(.respond(pending.id, operation)) }
    }

    private func keepPlanning() {
        choice = "reject"
        Task {
            await store.keepPlanning(pending.id, feedback: feedback)
            if !store.hasUnconfirmedMutation && store.error == nil { feedback = "" }
        }
    }

    private func progressLabel(_ title: String, for operation: String) -> some View {
        HStack(spacing: 8) {
            if store.sending && choice == operation { ProgressView() }
            Text(title)
        }
    }
}

/// An approval's full text, read before approving: what it asks in words, the command or path
/// whole, where and why, then the agent's request as it is under 技术详情, open by default
/// only when nothing above says what it asks.
struct ApprovalReviewDetail: View {
    /// How a subject is highlighted, by its label.
    private static let language = ["命令": "sh", "参数": "json"]
    let review: ApprovalReview
    @State private var technical: Bool?

    var body: some View {
        let prompt = review.prompt
        VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 6) {
                Text(verbatim: prompt.title).font(.title3.weight(.semibold))
                if let note = prompt.note {
                    Text(verbatim: note).foregroundStyle(.secondary).textSelection(.enabled)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if let subject = prompt.subject {
                if prompt.code {
                    ConversationCodeBlock(code: subject, language: Self.language[prompt.subjectLabel ?? ""] ?? "",
                                          title: [prompt.subjectLabel, prompt.shell].compactMap { $0 }.joined(separator: " · "),
                                          wraps: true)
                } else {
                    Text(verbatim: subject).textSelection(.enabled)
                }
            }
            if let cwd = prompt.cwd {
                VStack(alignment: .leading, spacing: 4) {
                    Text("工作目录").font(.caption).foregroundStyle(.secondary)
                    Text(verbatim: cwd).font(.footnote.monospaced()).textSelection(.enabled)
                }
            }
            if review.detail != .null {
                DisclosureGroup("技术详情", isExpanded: Binding(get: { technical ?? (prompt.subject == nil) },
                                                             set: { technical = $0 })) {
                    ConversationCodeBlock(code: review.technicalDetail.prettyText, language: "json")
                        .padding(.top, 8)
                }
                .font(.subheadline).tint(.secondary)
            }
        }
    }
}
