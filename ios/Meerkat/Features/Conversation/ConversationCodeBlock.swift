import MeerkatKit
import SwiftUI

struct ConversationCodeBlock: View {
    let code: String
    let language: String
    /// What the header names it, in place of the language.
    var title: String? = nil
    /// Lines wrap to the width instead of scrolling sideways, for text read whole, such as a
    /// command waiting for approval.
    var wraps = false
    @State private var tokens: [CodeSyntax.Token] = []
    @State private var renderedInput: SyntaxInput?
    @State private var expanded = false

    private struct SyntaxInput: Hashable { let code: String; let language: String }
    private var input: SyntaxInput { .init(code: code, language: language) }
    // Desktop's fold: past 20 lines or 2 KB, show 12 lines (at most 1 KB) until expanded.
    private static let foldAt = 20, foldBytes = 2048

    var body: some View {
        let folded = FoldedText(code, foldAt: Self.foldAt, maxBytes: Self.foldBytes, open: expanded)
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "chevron.left.forwardslash.chevron.right").accessibilityHidden(true)
                Text(title ?? (language.isEmpty ? "代码" : language))
                    .lineLimit(1).truncationMode(.tail)
                Spacer(minLength: 8)
                ConversationCopyButton(text: code, label: "复制代码", compact: true)
            }
            .font(.caption.weight(.medium)).foregroundStyle(.secondary)
            .padding(.leading, 16).padding(.trailing, 8)
            Divider()
            Group {
                let text = Text(highlighted(folded.shown))
                    .font(.system(.callout, design: .monospaced))
                    .lineSpacing(3).textSelection(.enabled)
                if wraps {
                    text.fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, minHeight: 20, alignment: .topLeading)
                        .padding(16)
                } else {
                    ScrollView(.horizontal) {
                        text.fixedSize(horizontal: true, vertical: true)
                            .frame(minHeight: 20, alignment: .topLeading)
                            .padding(16)
                    }
                }
            }
            .accessibilityLabel(title ?? (language.isEmpty ? "代码" : "\(language) 代码"))
            if folded.long {
                Divider()
                Button { expanded.toggle() } label: {
                    Text(expanded ? "收起" : folded.lines > 1 ? "展开全部 \(folded.lines) 行" : "展开全部")
                        .font(.caption.weight(.medium))
                        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                        .padding(.horizontal, 16).contentShape(Rectangle())
                }
                .buttonStyle(.borderless).foregroundStyle(.secondary)
                .accessibilityValue(expanded ? "已展开" : "已折叠")
            }
        }
        .background(InterfaceStyle.contentSurface, in: RoundedRectangle(cornerRadius: InterfaceStyle.Radius.code))
        .overlay(RoundedRectangle(cornerRadius: InterfaceStyle.Radius.code).strokeBorder(.primary.opacity(0.08)))
        .clipShape(RoundedRectangle(cornerRadius: InterfaceStyle.Radius.code))
        .task(id: input) {
            let current = input
            let result = await Task.detached(priority: .userInitiated) {
                CodeSyntax.tokens(current.code, language: current.language)
            }.value
            guard !Task.isCancelled else { return }
            tokens = result; renderedInput = current
        }
    }

    /// Tokens cover all of the code; a folded view keeps the colors of the prefix it shows.
    private func highlighted(_ shown: String) -> AttributedString {
        guard renderedInput == input else { return AttributedString(shown) }
        var result = AttributedString()
        var left = shown.utf8.count
        for token in tokens where left > 0 {
            let length = token.text.utf8.count
            var part = AttributedString(length <= left ? token.text : String(decoding: token.text.utf8.prefix(left), as: UTF8.self))
            part.foregroundColor = SyntaxTheme.color(token.kind)
            result.append(part)
            left -= length
        }
        return result
    }
}

enum SyntaxTheme {
    static func color(_ kind: CodeSyntax.Kind) -> Color {
        switch kind {
        case .plain: .primary
        case .comment: .secondary
        case .keyword: adaptive(light: (0.53, 0.16, 0.53), dark: (0.92, 0.58, 0.83))
        case .string: adaptive(light: (0.61, 0.19, 0.17), dark: (1.0, 0.66, 0.57))
        // Numbers amber and calls blue, as desktop pairs them.
        case .number: adaptive(light: (0.55, 0.36, 0.0), dark: (0.82, 0.75, 0.41))
        case .function: adaptive(light: (0.17, 0.29, 0.67), dark: (0.67, 0.76, 1.0))
        case .type: adaptive(light: (0.10, 0.39, 0.40), dark: (0.52, 0.83, 0.83))
        case .added: InterfaceStyle.success
        case .removed: InterfaceStyle.failure
        }
    }
    private static func adaptive(light: (Double, Double, Double), dark: (Double, Double, Double)) -> Color {
        Color(uiColor: UIColor { traits in
            let rgb = traits.userInterfaceStyle == .dark ? dark : light
            return UIColor(red: rgb.0, green: rgb.1, blue: rgb.2, alpha: 1)
        })
    }
}
