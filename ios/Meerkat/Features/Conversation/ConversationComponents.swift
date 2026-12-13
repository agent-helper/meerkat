import MeerkatKit
import SwiftUI

struct ConversationCopyButton: View {
    let text: String
    let label: String
    var compact = false
    /// Symbol only, for reply action rows and sheet headers.
    var iconOnly = false
    var replyAction = false
    /// Where the symbol sits in its 44 pt target: leading lines it up with text, center pairs it with a close button.
    var iconAlignment: Alignment = .leading
    @State private var copyID: UUID?

    var body: some View {
        Button {
            UIPasteboard.general.string = text
            copyID = UUID()
        } label: {
            let symbol = copyID == nil ? "doc.on.doc" : "checkmark"
            Group {
                if iconOnly {
                    Image(systemName: symbol)
                        .modifier(ReplyActionIconStyle(compact: replyAction))
                } else {
                    Label(copyID == nil ? label : "已复制", systemImage: symbol)
                        .font(.caption)
                        .labelStyle(.titleAndIcon)
                }
            }
            .padding(.horizontal, compact ? 8 : 0)
            .modifier(CopyActionTarget(isReplyAction: replyAction, alignment: iconOnly ? iconAlignment : .center))
        }
        .buttonStyle(.borderless)
        .foregroundStyle(.secondary)
        .accessibilityLabel(copyID == nil ? label : "已复制")
        .task(id: copyID) {
            guard copyID != nil else { return }
            do { try await Task.sleep(for: .seconds(2)) } catch { return }
            copyID = nil
        }
    }
}

/// Shared optical size and weight for the three SF Symbols in a reply toolbar.
private struct ReplyActionIconStyle: ViewModifier {
    var compact = true

    func body(content: Content) -> some View {
        content
            .font(compact ? .system(size: 16, weight: .regular) : .subheadline)
            .imageScale(.medium)
            .symbolRenderingMode(.monochrome)
            .frame(width: compact ? 20 : nil, height: compact ? 20 : nil)
    }
}

private struct CopyActionTarget: ViewModifier {
    let isReplyAction: Bool
    let alignment: Alignment

    func body(content: Content) -> some View {
        if isReplyAction {
            content.frame(width: 36, height: 44).contentShape(Rectangle())
        } else {
            content.modifier(MinimumActionTarget(alignment: alignment))
        }
    }
}

struct ConversationMarkdown: View {
    let text: String

    var body: some View {
        ConversationMarkdownBlocks(blocks: ConversationMarkdownDocument(text).blocks)
            .textSelection(.enabled)
            .frame(maxWidth: .infinity, alignment: .leading)
            .tint(InterfaceStyle.accent)
    }

    static func inline(_ string: String, code: Font = .system(.body, design: .monospaced)) -> AttributedString {
        var result = InlineMarkdown.parse(string)
        for run in result.runs where run.inlinePresentationIntent?.contains(.code) == true {
            result[run.range].font = code
            result[run.range].foregroundColor = InterfaceStyle.inlineCodeForeground
            result[run.range].backgroundColor = InterfaceStyle.inlineCodeSurface
        }
        // A Codex reply names what the user picked out of earlier replies by its label.
        for label in ConversationAnnotation.label(in: &result) {
            result[label].foregroundColor = InterfaceStyle.accent
        }
        linkBareAddresses(in: &result)
        return result
    }

    private static let linkDetector = try? NSDataDetector(types: NSTextCheckingResult.CheckingType.link.rawValue)

    /// GFM-style autolinks: bare `scheme://` and `www.` addresses outside code and existing links.
    private static func linkBareAddresses(in text: inout AttributedString) {
        let plain = String(text.characters)
        guard plain.contains("://") || plain.contains("www."), let linkDetector else { return }
        for match in linkDetector.matches(in: plain, range: NSRange(plain.startIndex..., in: plain)) {
            // The detector also takes bare names like `README.md` as domains.
            guard let url = match.url, let range = Range(match.range, in: plain),
                  plain[range].contains("://") || plain[range].hasPrefix("www.") else { continue }
            let lower = text.index(text.startIndex, offsetByCharacters: plain.distance(from: plain.startIndex, to: range.lowerBound))
            let upper = text.index(lower, offsetByCharacters: plain[range].count)
            guard text[lower..<upper].runs.allSatisfy({ $0.link == nil && $0.inlinePresentationIntent?.contains(.code) != true })
            else { continue }
            text[lower..<upper].link = url
        }
    }
}

/// Quotes render their blocks through this view again, so nesting follows the document.
private struct ConversationMarkdownBlocks: View {
    let blocks: [ConversationMarkdownDocument.Block]

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(blocks.indices, id: \.self) { index in
                block(blocks[index])
                    .padding(.top, spacing(before: index))
            }
        }
    }

    @ViewBuilder private func block(_ block: ConversationMarkdownDocument.Block) -> some View {
        switch block {
        case let .paragraph(text):
            Text(ConversationMarkdown.inline(text)).font(.body).lineSpacing(4)
                .fixedSize(horizontal: false, vertical: true)
        case let .heading(text, level):
            Text(ConversationMarkdown.inline(text)).font(level == 1 ? .title3.bold() : .headline)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityAddTraits(.isHeader)
        case let .listItem(text, marker, depth):
            item(text, depth: depth) { Text(marker).monospacedDigit().foregroundStyle(.secondary) }
        case let .task(text, checked, depth):
            item(text, depth: depth) {
                Text(Image(systemName: checked ? "checkmark.square.fill" : "square"))
                    .foregroundStyle(checked ? InterfaceStyle.accent : .secondary)
                    .accessibilityLabel(checked ? "已完成" : "未完成")
            }
        case let .quote(blocks, callout): ConversationMarkdownQuote(blocks: blocks, callout: callout)
        case let .code(code, language): ConversationCodeBlock(code: code, language: language)
        case let .table(table): ConversationMarkdownTable(table: table)
        case .divider: Divider().padding(.vertical, 4)
        }
    }

    private func item(_ text: String, depth: Int, @ViewBuilder marker: () -> some View) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            marker().frame(minWidth: 16, alignment: .trailing)
            Text(ConversationMarkdown.inline(text)).fixedSize(horizontal: false, vertical: true)
        }
        .font(.body).lineSpacing(4).padding(.leading, CGFloat(depth) * 12)
    }

    private func spacing(before index: Int) -> CGFloat {
        guard index > 0 else { return 0 }
        if blocks[index].isListItem, blocks[index - 1].isListItem { return 6 }
        if case .heading = blocks[index] { return 20 }
        return 12
    }
}

/// GitHub alerts take desktop's titles and a state color on the bar; plain quotes stay muted.
private struct ConversationMarkdownQuote: View {
    let blocks: [ConversationMarkdownDocument.Block]
    let callout: ConversationMarkdownDocument.Callout?

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            RoundedRectangle(cornerRadius: 2)
                .fill(callout.map { AnyShapeStyle(Self.color($0)) } ?? AnyShapeStyle(.secondary.opacity(0.4)))
                .frame(width: 3)
            VStack(alignment: .leading, spacing: 4) {
                if let callout {
                    Label(Self.title(callout), systemImage: Self.symbol(callout))
                        .font(.body.weight(.semibold)).foregroundStyle(Self.color(callout))
                }
                ConversationMarkdownBlocks(blocks: blocks)
                    .foregroundStyle(callout == nil ? .secondary : .primary)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
    }

    private static func title(_ callout: ConversationMarkdownDocument.Callout) -> String {
        switch callout {
        case .note: "注意"
        case .tip: "提示"
        case .important: "重要"
        case .warning: "警告"
        case .caution: "谨慎"
        }
    }

    private static func symbol(_ callout: ConversationMarkdownDocument.Callout) -> String {
        switch callout {
        case .note: "info.circle"
        case .tip: "lightbulb"
        case .important: "exclamationmark.bubble"
        case .warning: "exclamationmark.triangle"
        case .caution: "exclamationmark.octagon"
        }
    }

    private static func color(_ callout: ConversationMarkdownDocument.Callout) -> Color {
        switch callout {
        case .note: InterfaceStyle.accent
        case .tip: InterfaceStyle.success
        case .important: SyntaxTheme.color(.keyword)
        case .warning: InterfaceStyle.warning
        case .caution: InterfaceStyle.failure
        }
    }
}

/// Shared role-specific presentation for live, resumed and demo conversations.
struct ConversationMessageView: View {
    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(TranslationLanguages.self) private var translationLanguages
    @AppStorage("translationTarget") private var translationTarget = ""
    @Environment(\.translateReply) private var translateReply
    let text: String
    let user: Bool
    /// A user turn the Host read as a marker or as answers, drawn as such instead of `text`.
    var marker: ConversationMarker? = nil
    var answers: ConversationAnswers? = nil
    /// Images on a user message, shown above its bubble.
    var images: [ConversationImage] = []
    /// What the user picked out of earlier replies for their message, above it all.
    var annotations: [ConversationAnnotation] = []
    /// Opens a Fork that keeps the session through this reply; nil where none can.
    var onFork: (() -> Void)? = nil
    var showsReplyActions = true
    var replyTurn: ConversationReplyTurn? = nil

    var body: some View {
        if let marker {
            // Silent command output draws nothing, as on desktop.
            if !marker.label.isEmpty { ConversationMarkerChip(marker: marker) }
        } else if let answers {
            userBubble { ConversationAnswerLines(answers: answers) }
        } else if user {
            // The images show above the bubble; the placeholders at the text's ends say no more.
            let shown = ConversationPrompt.trimmingImages(text)
            VStack(alignment: .trailing, spacing: 8) {
                if !annotations.isEmpty { ConversationAnnotationList(annotations: annotations) }
                if !images.isEmpty { ConversationImageRow(images: images) }
                if (images.isEmpty && annotations.isEmpty) || !shown.isEmpty {
                    userBubble {
                        ConversationUserText(text: shown, numbers: ConversationPrompt.imageNumbers(in: text),
                                             images: images)
                    }
                }
            }
        } else {
            VStack(alignment: .leading, spacing: 0) {
                ConversationMarkdown(text: text)
                if showsReplyActions { replyActions }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.vertical, 4)
            .contextMenu {
                Button("复制回复", systemImage: "doc.on.doc") { UIPasteboard.general.string = actionText }
                if let target = replyTranslationTarget {
                    Button("翻译", systemImage: "translate") { translate(into: target) }
                }
                if let onFork { Button("从这里分叉", systemImage: "arrow.triangle.branch", action: onFork) }
            }
        }
    }

    /// Nil hides translation: below iOS 26.4, without supported languages, for an empty reply, or outside a
    /// screen with `ReplyTranslationHost`.
    private var replyTranslationTarget: Locale.Language? {
        guard #available(iOS 26.4, *), translateReply != nil, translationLanguages.isAvailable,
              !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        return translationLanguages.target(stored: translationTarget)
    }

    private func translate(into target: Locale.Language) {
        translateReply?(ReplyTranslationRequest(text: actionText, target: target))
    }

    /// Icons only; the long-press menu carries the same actions with their names.
    private var actionText: String { replyTurn?.text ?? text }

    private var replyActions: some View {
        HStack(spacing: 0) {
            ConversationCopyButton(text: actionText, label: "复制回复", iconOnly: true, replyAction: true)
            if let target = replyTranslationTarget {
                Button { translate(into: target) } label: {
                    Image(systemName: "translate")
                        .modifier(ReplyActionIconStyle())
                        .frame(width: 36, height: 44).contentShape(Rectangle())
                }
                .buttonStyle(.borderless)
                .foregroundStyle(.secondary)
                .accessibilityLabel("翻译")
            }
            if let onFork {
                Button(action: onFork) {
                    Image(systemName: "arrow.triangle.branch")
                        .modifier(ReplyActionIconStyle())
                        .frame(width: 36, height: 44).contentShape(Rectangle())
                }
                .buttonStyle(.borderless)
                .foregroundStyle(.secondary)
                .accessibilityLabel("从这里分叉")
                .accessibilityHint("新会话保留到这条回复为止的内容，原会话不受影响")
            }
            if let duration = replyTurn?.durationText {
                Text("耗时 " + duration).font(.caption).monospacedDigit()
                    .foregroundStyle(.secondary).padding(.leading, 8)
            }
        }
    }

    private func userBubble(@ViewBuilder content: () -> some View) -> some View {
        HStack(alignment: .top, spacing: 0) {
            Color.clear.frame(width: typeSize.isAccessibilitySize ? 12 : 24, height: 1)
                .accessibilityHidden(true)
            content().modifier(MessageBubble())
                .frame(maxWidth: .infinity, alignment: .trailing)
        }
        .frame(maxWidth: 584, alignment: .trailing)
        .frame(maxWidth: .infinity, alignment: .trailing)
    }
}

/// A user message's text as desktop shows it: what was typed, each `[Image #N]` inside it a link to
/// its image, and each paste on a card of its own.
private struct ConversationUserText: View {
    private static let scheme = "meerkat-image"
    @Environment(\.refreshConversationImages) private var refresh
    let text: String
    /// The message's `[Image #N]` numbers, ascending: the order of `images`.
    let numbers: [Int]
    let images: [ConversationImage]
    @State private var opened: OpenedPhotos<ConversationImage>?

    var body: some View {
        let parts = ConversationPrompt.parts(text)
        VStack(alignment: .leading, spacing: 8) {
            ForEach(parts.indices, id: \.self) { index in
                switch parts[index] {
                case .typed(let typed):
                    Text(attributed(typed))
                        .lineSpacing(3).fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled)
                case .pasted(let paste):
                    ConversationPasteCard(text: paste)
                }
            }
        }
        .environment(\.openURL, OpenURLAction { url in
            guard url.scheme == Self.scheme, let place = Int(url.host() ?? ""),
                  images.indices.contains(place) else { return .systemAction }
            opened = OpenedPhotos(items: images, index: place)
            return .handled
        })
        .fullScreenCover(item: $opened) { opened in
            PhotoPager(items: opened.items, start: opened.index) { ConversationImagePage(image: $0) }
                .environment(\.refreshConversationImages, refresh)
        }
    }

    /// `typed` with each `[Image #N]` read as 「图片 k」, k its image's place in the message.
    private func attributed(_ typed: String) -> AttributedString {
        var result = AttributedString()
        var at = typed.startIndex
        for reference in ConversationPrompt.imageReferences(in: typed) {
            guard let place = numbers.firstIndex(of: reference.number) else { continue }
            result += AttributedString(String(typed[at..<reference.range.lowerBound]))
            var name = AttributedString("图片\u{00A0}\(place + 1)")
            name.foregroundColor = InterfaceStyle.accent
            name.backgroundColor = InterfaceStyle.accent.opacity(0.15)
            if images.indices.contains(place) { name.link = URL(string: "\(Self.scheme)://\(place)") }
            result += name
            at = reference.range.upperBound
        }
        result += AttributedString(String(typed[at...]))
        return result
    }
}

/// A paste in a user message, on a card in the code font so its indentation holds. A long one starts
/// folded to its first line, as the Claude Code CLI folds it, and opens on a tap.
private struct ConversationPasteCard: View {
    let text: String
    @State private var open = false

    var body: some View {
        let folds = ConversationPrompt.folds(text)
        VStack(alignment: .leading, spacing: 0) {
            if folds {
                Button { open.toggle() } label: { header(folds: true) }
                    .buttonStyle(.plain)
                    .accessibilityLabel("粘贴的内容，\(lines) 行")
                    .accessibilityValue(open ? "已展开" : "已收起")
            } else {
                header(folds: false)
            }
            Group {
                if open || !folds {
                    Text(verbatim: text).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                } else {
                    Text(verbatim: firstLine).foregroundStyle(.secondary).lineLimit(1).truncationMode(.tail)
                }
            }
            .font(.system(.callout, design: .monospaced))
            .padding(.bottom, 12)
        }
        .padding(.horizontal, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: InterfaceStyle.Radius.code))
        .contentShape(RoundedRectangle(cornerRadius: InterfaceStyle.Radius.code))
        .onTapGesture { if folds && !open { open = true } }
    }

    /// 44 pt high, so the toggle is a full target without padding of its own above.
    private func header(folds: Bool) -> some View {
        HStack(spacing: 6) {
            if folds {
                Image(systemName: "chevron.right").font(.caption.weight(.semibold))
                    .rotationEffect(.degrees(open ? 90 : 0))
            }
            Text("粘贴的内容 · \(lines) 行")
        }
        .font(.footnote).foregroundStyle(.secondary)
        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
        .contentShape(Rectangle())
    }

    /// Counted as desktop's `str::lines`: a last line break ends a line, it does not start one.
    private var lines: Int {
        let breaks = text.utf8.filter { $0 == UInt8(ascii: "\n") }.count
        return max(1, breaks + (text.hasSuffix("\n") ? 0 : 1))
    }

    private var firstLine: String {
        text.split(separator: "\n").first { !$0.trimmingCharacters(in: .whitespaces).isEmpty }.map(String.init) ?? ""
    }
}

extension ConversationMessageView {
    init(marker: ConversationMarker) { self.init(text: marker.label, user: true, marker: marker) }
    init(answers: ConversationAnswers) { self.init(text: answers.text, user: true, answers: answers) }
}

/// What the user picked out of earlier replies for their message, as on desktop: how many, opening
/// to each, its label over the text it picked and what they said about it.
private struct ConversationAnnotationList: View {
    let annotations: [ConversationAnnotation]
    @State private var open = false

    var body: some View {
        VStack(alignment: .trailing, spacing: 4) {
            Button {
                withAnimation(.snappy) { open.toggle() }
            } label: {
                HStack(spacing: 4) {
                    Text(verbatim: ConversationAnnotation.count(annotations.count))
                    Image(systemName: "chevron.down")
                        .imageScale(.small)
                        .rotationEffect(.degrees(open ? 180 : 0))
                }
                .font(.footnote)
                .foregroundStyle(.secondary)
                .modifier(MinimumActionTarget(alignment: .trailing))
            }
            .buttonStyle(.plain)
            .accessibilityValue(open ? "已展开" : "已收起")
            if open {
                VStack(alignment: .leading, spacing: 12) {
                    ForEach(annotations.indices, id: \.self) { index in
                        let annotation = annotations[index]
                        VStack(alignment: .leading, spacing: 4) {
                            Text(verbatim: ConversationAnnotation.label(index + 1))
                                .font(.caption).foregroundStyle(.secondary)
                            Text(verbatim: annotation.text.trimmingCharacters(in: .whitespacesAndNewlines))
                                .font(.callout).foregroundStyle(.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                                .padding(.leading, 10)
                                .overlay(alignment: .leading) {
                                    Capsule().fill(.quaternary).frame(width: 3)
                                }
                            if let comment = annotation.comment {
                                Text(verbatim: comment).font(.callout)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                    }
                }
                .textSelection(.enabled)
                .padding(InterfaceStyle.Spacing.medium)
                .background(InterfaceStyle.contentSurface,
                            in: RoundedRectangle(cornerRadius: InterfaceStyle.Radius.message, style: .continuous))
                .frame(maxWidth: 560, alignment: .trailing)
                .transition(.opacity)
            }
        }
    }
}

/// A Codex app reply: each answer under the question it answers, not the reply's raw JSON.
private struct ConversationAnswerLines: View {
    let answers: ConversationAnswers

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(answers.answers.indices, id: \.self) { index in
                let answer = answers.answers[index]
                let question = answer.question.trimmingCharacters(in: .whitespacesAndNewlines)
                VStack(alignment: .leading, spacing: 2) {
                    if !question.isEmpty {
                        Text(verbatim: question).font(.footnote).foregroundStyle(.secondary)
                            .lineLimit(2).truncationMode(.tail)
                    }
                    Text(verbatim: answer.answer.trimmingCharacters(in: .newlines))
                        .lineSpacing(3).fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled)
                }
            }
        }
    }
}

/// Questions an Agent asked, read-only, as on desktop: each with its options, the one the user
/// answered ticked. A written answer shows only in the user's bubble.
struct ConversationQuestionCard: View {
    let questions: ConversationQuestions
    let agent: String
    /// Per question, what a later user turn answered.
    let answers: [String?]

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Label("\(agent) 的提问", systemImage: "questionmark.circle")
                .font(.caption).foregroundStyle(.secondary)
            ForEach(questions.items.indices, id: \.self) { index in
                question(questions.items[index], answer: index < answers.count ? answers[index] : nil)
            }
        }
        .padding(InterfaceStyle.Spacing.inset)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(InterfaceStyle.contentSurface, in: RoundedRectangle(cornerRadius: InterfaceStyle.Radius.tool))
        .padding(.vertical, 4)
        .contextMenu {
            Button("复制提问", systemImage: "doc.on.doc") { UIPasteboard.general.string = questions.text }
        }
    }

    private func question(_ item: ConversationQuestions.Item, answer: String?) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(verbatim: item.title).font(.headline)
                .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            if !item.options.isEmpty {
                VStack(spacing: 0) {
                    ForEach(item.options.indices, id: \.self) { index in
                        if index > 0 { Divider() }
                        let chosen = item.options[index] == answer
                        HStack(alignment: .firstTextBaseline, spacing: 12) {
                            // Marked as the question form marks a choice.
                            Image(systemName: chosen ? "checkmark.circle.fill" : "circle")
                                .foregroundStyle(chosen ? Color.primary : Color.secondary)
                                .accessibilityHidden(true)
                            Text(verbatim: item.options[index]).font(.body)
                                .fixedSize(horizontal: false, vertical: true)
                            Spacer(minLength: 0)
                        }
                        .padding(.vertical, 10)
                        .accessibilityElement(children: .combine)
                        .accessibilityAddTraits(chosen ? .isSelected : [])
                    }
                }
            }
        }
    }
}

/// Slash commands, interruptions and command output stored as user turns read as one centered line, as on desktop.
private struct ConversationMarkerChip: View {
    let marker: ConversationMarker

    var body: some View {
        Text(verbatim: marker.label)
            .font(marker.monospaced ? .caption.monospaced() : .caption)
            .foregroundStyle(.secondary)
            .lineLimit(1).truncationMode(.tail)
            .padding(.horizontal, 10).padding(.vertical, 4)
            .background(InterfaceStyle.contentSurface, in: Capsule())
            .frame(maxWidth: .infinity)
            .contextMenu {
                Button("复制", systemImage: "doc.on.doc") { UIPasteboard.general.string = marker.label }
            }
    }
}

struct ConversationToolCard: View {
    let tool: ConversationTool
    let onDecision: (Bool) -> Void
    @State private var expanded = false
    @State private var outputExpanded = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button { expanded.toggle() } label: {
                HStack(alignment: .top, spacing: 12) {
                    Group {
                        if tool.state == .running { ProgressView().controlSize(.small).tint(tint) }
                        else { Image(systemName: symbol).foregroundStyle(tint) }
                    }.frame(width: 22, height: 22)
                    VStack(alignment: .leading, spacing: 5) {
                        Text(tool.summary).font(.subheadline.weight(.medium)).foregroundStyle(.primary)
                        Text("\(tool.name) · \(status)").font(.caption).foregroundStyle(tint)
                    }
                    Spacer(minLength: 4)
                    Image(systemName: expanded ? "chevron.up" : "chevron.down")
                        .font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                }
                .padding(InterfaceStyle.Spacing.inset)
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading).contentShape(Rectangle())
            }
            .buttonStyle(.borderless)
            .accessibilityLabel("\(tool.summary)，\(status)")
            .accessibilityValue(expanded ? "已展开" : "已折叠")
            if expanded || tool.state == .needsApproval {
                Divider().padding(.horizontal, InterfaceStyle.Spacing.inset)
                VStack(alignment: .leading, spacing: 12) {
                    Text(tool.workingDirectory ?? "工作目录未提供")
                        .font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                    ScrollView(.horizontal) {
                        Text(verbatim: tool.input).font(.system(.callout, design: .monospaced))
                            .textSelection(.enabled).fixedSize(horizontal: true, vertical: false)
                    }
                    ConversationCopyButton(text: tool.input, label: "复制输入")
                    if let output = tool.output {
                        VStack(alignment: .leading, spacing: 8) {
                            HStack {
                                Text("输出").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                                Spacer()
                                ConversationCopyButton(text: output, label: "复制输出")
                            }
                            Text(verbatim: output)
                                .font(.system(.callout, design: .monospaced))
                                .foregroundStyle(.secondary).textSelection(.enabled)
                                .lineLimit(outputExpanded ? nil : 6)
                            if !output.isEmpty {
                                Button { outputExpanded.toggle() } label: {
                                    Text(outputExpanded ? "收起输出" : "展开完整输出")
                                        .font(.caption).modifier(MinimumActionTarget())
                                }
                                .accessibilityValue(outputExpanded ? "已展开" : "最多显示六行")
                            }
                        }
                    }
                    if tool.state == .needsApproval {
                        Text("仅允许此次调用").font(.caption).foregroundStyle(.secondary)
                        ViewThatFits(in: .horizontal) {
                            HStack(spacing: 12) { decisionButtons }
                            VStack(spacing: 12) { decisionButtons }
                        }
                    }
                }.padding(InterfaceStyle.Spacing.inset)
            }
        }
        .background(InterfaceStyle.contentSurface, in: RoundedRectangle(cornerRadius: InterfaceStyle.Radius.tool))
        .overlay(RoundedRectangle(cornerRadius: InterfaceStyle.Radius.tool).strokeBorder(tint.opacity(tool.state == .needsApproval ? 0.4 : 0.14)))
    }

    @ViewBuilder private var decisionButtons: some View {
        Button("拒绝此次", role: .destructive) { onDecision(false) }
            .buttonStyle(.bordered).frame(maxWidth: .infinity).controlSize(.large)
        Button("允许此次") { onDecision(true) }
            .buttonStyle(.borderedProminent).frame(maxWidth: .infinity).controlSize(.large)
            .tint(InterfaceStyle.accent)
    }

    private var status: String {
        switch tool.state {
        case .running: "执行中"
        case .succeeded: "已完成"
        case .failed: "执行失败"
        case .needsApproval: "需要你的允许"
        case .approved: "已允许，等待执行确认"
        case .denied: "已拒绝"
        case .resolvedElsewhere: "已在终端处理"
        case .interrupted: "已中断"
        }
    }

    private var symbol: String {
        switch tool.state {
        case .needsApproval: "hand.raised"
        case .running, .approved: "ellipsis.circle"
        case .succeeded: "checkmark.circle"
        case .failed: "exclamationmark.circle"
        case .denied, .interrupted: "xmark.circle"
        case .resolvedElsewhere: "desktopcomputer"
        }
    }

    private var tint: Color {
        switch tool.state {
        case .needsApproval: InterfaceStyle.warning
        case .failed, .denied: InterfaceStyle.failure
        case .succeeded: InterfaceStyle.success
        case .running, .approved: .secondary
        default: .secondary
        }
    }
}

/// Catalog events do not contain authoritative per-tool outcomes.
struct ConversationToolEventView: View {
    let tool: ConversationTool
    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: "wrench.and.screwdriver").foregroundStyle(.secondary)
            VStack(alignment: .leading, spacing: 4) {
                Text(tool.name).font(.subheadline.weight(.medium))
                Text("已发起工具调用 · 执行结果未提供").font(.caption).foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
        }
        .padding(16)
        .background(InterfaceStyle.contentSurface, in: RoundedRectangle(cornerRadius: 14))
        .accessibilityElement(children: .combine)
    }
}

/// Transcript rows, every one rendered and measured. A LazyVStack estimates the rows it has not
/// measured from the ones it has, and a one-line tool summary and a long reply differ by hundreds
/// of points: its height swung by thousands as rows came and went, moving the bottom away and
/// pulling the offset back mid-scroll. A transcript holds only the pages read so far.
struct TranscriptRows<Item: Identifiable, Row: View>: View {
    let items: [Item]
    @ViewBuilder let row: (Item) -> Row

    var body: some View {
        ForEach(items) { item in row(item).id(item.id) }
    }
}

/// Carries out `TranscriptBottomRequest`s for a transcript laid out by `TranscriptRows`.
/// The scroll view scrolls to the edge itself, and waits while it moves: a jump during an
/// animation or a fling cuts it off.
struct ScrollsToTranscriptBottom: ViewModifier {
    let request: TranscriptBottomRequest
    let following: Bool
    /// Following must stop when something other than a drag scrolls up, or the next pin undoes it.
    let leftBottom: () -> Void
    /// A row to put back at the top once rows are inserted above it, which clears it. Rows render
    /// eagerly, and nothing holds the visible ones in place when the content above them grows.
    var keepAtTop: Binding<UUID?> = .constant(nil)
    /// The first row: it changes when rows are inserted above.
    var firstRow: UUID?
    @State private var position = ScrollPosition(idType: UUID.self, edge: .bottom)
    @State private var phase = ScrollPhase.idle
    /// From an animated scroll until the scroll view reports a phase: it still says idle meanwhile.
    @State private var startingAnimation = false
    @State private var pending = false

    func body(content: Content) -> some View {
        content.scrollPosition($position)
            .onScrollGeometryChange(for: TranscriptViewport.self) { geometry in
                TranscriptViewport(top: geometry.contentOffset.y + geometry.contentInsets.top,
                                   height: geometry.containerSize.height, contentHeight: geometry.contentSize.height)
            } action: { old, new in
                if following && new.scrolledUp(from: old) { leftBottom() }
            }
            .onScrollPhaseChange { _, new in
                phase = new
                startingAnimation = false
                guard new == .idle, pending else { return }
                // Output that arrived while it moved.
                pending = false
                if following { position.scrollTo(edge: .bottom) }
            }
            .onChange(of: request) { old, new in
                // Pinned in the same update that scrolled away from the bottom.
                guard following else { return }
                if new.animates(since: old) {
                    pending = false
                    startingAnimation = true
                    withAnimation(.default) { position.scrollTo(edge: .bottom) }
                } else if startingAnimation || phase.isScrolling {
                    pending = true
                } else {
                    position.scrollTo(edge: .bottom)
                }
            }
            // The scroll view resolves the row in its own layout, which already has the new rows.
            .onChange(of: firstRow) { _, _ in
                guard let id = keepAtTop.wrappedValue else { return }
                keepAtTop.wrappedValue = nil
                position.scrollTo(id: id, anchor: .top)
            }
    }
}
