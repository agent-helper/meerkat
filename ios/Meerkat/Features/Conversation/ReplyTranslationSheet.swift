import MeerkatKit
import SwiftUI
import Translation

/// Translations made since launch, by reply text and target language. Only successes are kept.
@MainActor final class ReplyTranslationCache {
    struct Entry {
        let markdown: String
        let source: Locale.Language?
    }

    static let shared = ReplyTranslationCache()
    private var entries: [String: Entry] = [:]

    subscript(text: String, target: Locale.Language) -> Entry? {
        get { entries[target.maximalIdentifier + "\n" + text] }
        set { entries[target.maximalIdentifier + "\n" + text] = newValue }
    }
}

/// Captured on tap: later updates to the reply, or a new target in Settings, leave an open sheet as it is.
struct ReplyTranslationRequest: Identifiable {
    let id = UUID()
    let text: String
    let target: Locale.Language
}

private struct TranslateReplyKey: EnvironmentKey {
    static let defaultValue: ((ReplyTranslationRequest) -> Void)? = nil
}

extension EnvironmentValues {
    /// Opens a reply's translation; nil where no conversation screen hosts the sheet.
    var translateReply: ((ReplyTranslationRequest) -> Void)? {
        get { self[TranslateReplyKey.self] }
        set { self[TranslateReplyKey.self] = newValue }
    }
}

/// Presents translations from the conversation screen. On a row of the lazy transcript the sheet flickered
/// while the reply streamed, and closed when the row was recycled.
struct ReplyTranslationHost: ViewModifier {
    @State private var translation: ReplyTranslationRequest?

    func body(content: Content) -> some View {
        content
            .environment(\.translateReply) { translation = $0 }
            .sheet(item: $translation) { request in
                if #available(iOS 26.4, *) {
                    ReplyTranslationSheet(text: request.text, target: request.target)
                        .presentationDetents([.medium, .large])
                        // Opaque, as every half-height sheet: a glass one flexes and lights up under a drag.
                        .presentationBackground(InterfaceStyle.readingBackground)
                }
            }
    }
}

/// One reply translated on the phone; code, paths and URLs are skipped by the translator.
@available(iOS 26.4, *)
struct ReplyTranslationSheet: View {
    let text: String
    let target: Locale.Language
    @Environment(\.dismiss) private var dismiss
    @State private var phase = Phase.translating
    @State private var detectedSource: Locale.Language?
    /// Bumped by 重试 to run the translation again.
    @State private var attempt = 0

    private enum Phase {
        case translating, alreadyTarget, nothingToTranslate
        case done(ReplyTranslationCache.Entry)
        case failed(Failure)
    }

    private enum Failure { case unidentified, unsupported, needsDownload, other }

    var body: some View {
        VStack(spacing: 0) {
            header
            content.frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .task(id: attempt) { await translate() }
    }

    private var header: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            VStack(alignment: .leading, spacing: 4) {
                Text("翻译").font(.headline)
                Text(direction).font(.subheadline).foregroundStyle(.secondary)
            }
            Spacer(minLength: 8)
            if case let .done(entry) = phase {
                ConversationCopyButton(text: entry.markdown, label: "复制译文", iconOnly: true, iconAlignment: .center)
            }
            Button { dismiss() } label: {
                Image(systemName: "xmark").font(.body.weight(.semibold)).modifier(MinimumActionTarget())
            }
            .buttonStyle(.plain).foregroundStyle(.secondary)
            .accessibilityLabel("关闭")
        }
        .padding(.leading, InterfaceStyle.Spacing.inset).padding(.trailing, 4).padding(.top, 8)
    }

    @ViewBuilder private var content: some View {
        switch phase {
        case .translating:
            ProgressView().accessibilityLabel("正在翻译")
        case let .done(entry):
            ScrollView {
                ConversationMarkdown(text: entry.markdown).padding(InterfaceStyle.Spacing.inset)
            }
        case .alreadyTarget:
            note("已是\(TranslationLanguages.name(target))")
        case .nothingToTranslate:
            note("没有需要翻译的文字")
        case let .failed(failure):
            VStack(spacing: 12) {
                note(message(failure))
                Button("重试", action: retry).buttonStyle(.bordered)
            }
            .padding(InterfaceStyle.Spacing.inset)
        }
    }

    private func note(_ text: String) -> some View {
        Text(text).font(.callout).foregroundStyle(.secondary).multilineTextAlignment(.center)
    }

    private var direction: String {
        let source: Locale.Language? = if case let .done(entry) = phase { entry.source ?? detectedSource } else { detectedSource }
        let target = TranslationLanguages.name(target)
        return source.map { "\(TranslationLanguages.name($0)) → \(target)" } ?? "→ \(target)"
    }

    private func message(_ failure: Failure) -> String {
        switch failure {
        case .unidentified: "识别不出原文的语言"
        case .unsupported: "暂不支持翻译到\(TranslationLanguages.name(target))"
        case .needsDownload:
            "\(detectedSource.map(TranslationLanguages.name) ?? "原文语言")和\(TranslationLanguages.name(target))的语言包都下载后才能翻译，已下载的不用重复下载。请在「设置 › App › 翻译」的语言选项中下载，然后点「重试」。"
        case .other: "翻译失败，请重试"
        }
    }

    // MARK: - Translating

    private func retry() {
        phase = .translating
        attempt += 1
    }

    /// Only installed languages, through a session that never shows system UI: on iOS 27.0.1 the system's own
    /// language download sheet throws `-[_UISceneHostingController _setSheetConfiguration:]` and ends the app.
    private func translate() async {
        if let entry = ReplyTranslationCache.shared[text, target] { phase = .done(entry); return }
        let reply = ReplyTranslation(text)
        guard !reply.segments.isEmpty, !reply.detectableText.isEmpty else { phase = .nothingToTranslate; return }
        // A session for installed languages needs its source named, so an unsure guess stops here.
        guard let source = TranslationLanguage.dominant(in: reply.detectableText) else { phase = .failed(.unidentified); return }
        detectedSource = source
        if TranslationLanguage.isAlready(reply.detectableText, detected: source, target: target) { phase = .alreadyTarget; return }
        // Built with the 26.4 SDK, the default strategy checks for Apple Intelligence models; packs downloaded in
        // Settings are the traditional models, so either one being installed is enough.
        var installed: TranslationSession.Strategy?
        var supported = false
        for strategy in [LanguageAvailability().preferredStrategy, .lowLatency] where installed == nil {
            switch await LanguageAvailability(preferredStrategy: strategy).status(from: source, to: target) {
            case .installed: installed = strategy
            case .supported: supported = true
            default: break
            }
        }
        guard let installed else { phase = .failed(supported ? .needsDownload : .unsupported); return }
        let session = TranslationSession(installedSource: source, target: target, preferredStrategy: installed)
        let requests = reply.segments.map { segment in
            var source = segment.text
            for run in segment.text.runs where run[KeepOriginalAttribute.self] == true {
                source[run.range][AttributeScopes.TranslationAttributes.SkipTranslationAttribute.self] = true
                source[run.range][KeepOriginalAttribute.self] = nil
            }
            return TranslationSession.Request(sourceText: source, clientIdentifier: segment.id)
        }
        do {
            let responses = try await session.translations(from: requests)
            if !responses.isEmpty, responses.allSatisfy({ TranslationLanguage.matches($0.sourceLanguage, target) }) {
                phase = .alreadyTarget
                return
            }
            var translated: [String: AttributedString] = [:]
            for response in responses {
                guard let id = response.clientIdentifier else { continue }
                translated[id] = response.attributedTargetText ?? AttributedString(response.targetText)
            }
            let entry = ReplyTranslationCache.Entry(markdown: reply.markdown(translated: translated),
                                                    source: responses.first?.sourceLanguage ?? detectedSource)
            ReplyTranslationCache.shared[text, target] = entry
            phase = .done(entry)
        } catch {
            // Closing the sheet cancels the task; nothing to show then.
            guard !Task.isCancelled else { return }
            if TranslationError.nothingToTranslate ~= error { phase = .nothingToTranslate; return }
            phase = .failed(failure(for: error))
        }
    }

    private func failure(for error: any Error) -> Failure {
        if TranslationError.unableToIdentifyLanguage ~= error { return .unidentified }
        if TranslationError.unsupportedLanguagePairing ~= error || TranslationError.unsupportedSourceLanguage ~= error
            || TranslationError.unsupportedTargetLanguage ~= error { return .unsupported }
        if TranslationError.notInstalled ~= error { return .needsDownload }
        return .other
    }
}
