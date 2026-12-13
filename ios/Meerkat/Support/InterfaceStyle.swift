import MeerkatKit
import SwiftUI

enum AppearancePreference: String, CaseIterable, Identifiable {
    case system
    case light
    case dark

    var id: String { rawValue }
    var title: String {
        switch self {
        case .system: "跟随系统"
        case .light: "浅色"
        case .dark: "深色"
        }
    }
    var colorScheme: ColorScheme? {
        switch self {
        case .system: nil
        case .light: .light
        case .dark: .dark
        }
    }
}

enum AccentPreference: String, CaseIterable, Identifiable {
    case blue
    case purple
    case green
    case orange
    case pink
    case teal

    static let defaultValue = Self.blue

    var id: String { rawValue }
    var title: String {
        switch self {
        case .blue: "蓝色"
        case .purple: "紫色"
        case .green: "绿色"
        case .orange: "橙色"
        case .pink: "粉色"
        case .teal: "青色"
        }
    }
    var color: Color {
        switch self {
        case .blue: Color("AccentColor")
        case .purple: Color(red: 0.48, green: 0.29, blue: 0.82)
        case .green: Color(red: 0.08, green: 0.48, blue: 0.28)
        case .orange: Color(red: 0.76, green: 0.32, blue: 0.07)
        case .pink: Color(red: 0.75, green: 0.21, blue: 0.40)
        case .teal: Color(red: 0.10, green: 0.43, blue: 0.46)
        }
    }
}

/// Semantic presentation shared by the iPhone screens. See docs/design/visual-guidelines.md.
enum InterfaceStyle {
    static var accent: Color {
        let stored = UserDefaults.standard.string(forKey: "accentPreference")
        return (stored.flatMap(AccentPreference.init(rawValue:)) ?? .defaultValue).color
    }
    static let background = Color(uiColor: .systemGroupedBackground)
    static let surface = Color(uiColor: .secondarySystemGroupedBackground)
    // Reading surfaces keep their color when the sidebar opens or closes.
    static let readingBackground = Color(uiColor: UIColor { traits in
        UIColor(white: traits.userInterfaceStyle == .dark ? 0.07 : 1, alpha: 1)
    })
    static let sidebarBackground = Color(uiColor: UIColor { traits in
        UIColor(white: traits.userInterfaceStyle == .dark ? 0 : 0.98, alpha: 1)
    })
    static let contentSurface = Color(uiColor: .secondarySystemBackground)
    static let inlineCodeForeground = Color(uiColor: UIColor { traits in
        if traits.userInterfaceStyle == .dark {
            return traits.accessibilityContrast == .high
                ? UIColor(red: 0.83, green: 0.96, blue: 0.94, alpha: 1)
                : UIColor(red: 0.66, green: 0.84, blue: 0.81, alpha: 1)
        }
        return UIColor(red: 0.16, green: 0.36, blue: 0.35, alpha: 1)
    })
    static let inlineCodeSurface = Color(uiColor: UIColor { traits in
        if traits.userInterfaceStyle == .dark {
            return UIColor(red: 0.13, green: 0.20, blue: 0.20, alpha: 1)
        }
        return traits.accessibilityContrast == .high
            ? UIColor(red: 0.93, green: 0.98, blue: 0.97, alpha: 1)
            : UIColor(red: 0.88, green: 0.94, blue: 0.93, alpha: 1)
    })
    static let userMessageSurface = Color(uiColor: UIColor { traits in
        if traits.userInterfaceStyle == .dark {
            return traits.accessibilityContrast == .high
                ? UIColor(red: 0.10, green: 0.20, blue: 0.48, alpha: 1)
                : UIColor(red: 0.08, green: 0.16, blue: 0.36, alpha: 1)
        }
        return traits.accessibilityContrast == .high
            ? UIColor(red: 0.84, green: 0.89, blue: 1, alpha: 1)
            : UIColor(red: 0.92, green: 0.95, blue: 1, alpha: 1)
    })
    static let userMessageForeground = Color(uiColor: UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor(red: 0.91, green: 0.95, blue: 1, alpha: 1)
            : UIColor(red: 0.16, green: 0.29, blue: 0.65, alpha: 1)
    })
    static var actionFill: Color { accent }
    static let warning = Color(uiColor: UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor(red: 1, green: 0.75, blue: 0.36, alpha: 1)
            : UIColor(red: 0.51, green: 0.29, blue: 0.02, alpha: 1)
    })
    static let failure = Color(uiColor: UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor(red: 1, green: 0.71, blue: 0.67, alpha: 1)
            : UIColor(red: 0.70, green: 0.15, blue: 0.12, alpha: 1)
    })
    static let success = Color(uiColor: UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor(red: 0.52, green: 0.84, blue: 0.63, alpha: 1)
            : UIColor(red: 0.14, green: 0.42, blue: 0.24, alpha: 1)
    })
    static let diffAdded = Color(uiColor: UIColor { traits in
        let alpha: CGFloat = traits.accessibilityContrast == .high ? 0.28 : 0.16
        return traits.userInterfaceStyle == .dark
            ? UIColor(red: 0.30, green: 0.78, blue: 0.46, alpha: alpha)
            : UIColor(red: 0.12, green: 0.62, blue: 0.30, alpha: alpha)
    })
    static let diffRemoved = Color(uiColor: UIColor { traits in
        let alpha: CGFloat = traits.accessibilityContrast == .high ? 0.28 : 0.16
        return traits.userInterfaceStyle == .dark
            ? UIColor(red: 1, green: 0.38, blue: 0.34, alpha: alpha)
            : UIColor(red: 0.85, green: 0.20, blue: 0.16, alpha: alpha)
    })

    enum Spacing {
        static let small: CGFloat = 8
        static let medium: CGFloat = 12
        static let inset: CGFloat = 16
        static let page: CGFloat = 20
        static let section: CGFloat = 24
        static let major: CGFloat = 32
    }

    enum Radius {
        static let code: CGFloat = 12
        static let tool: CGFloat = 14
        static let button: CGFloat = 16
        static let message: CGFloat = 18
        static let group: CGFloat = 20
        static let composer: CGFloat = 24
    }
}

struct ActionButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled
    var primary = true

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.body.weight(.semibold))
            .multilineTextAlignment(.center)
            .padding(.horizontal, 20)
            .padding(.vertical, 14)
            .frame(maxWidth: .infinity, minHeight: primary ? 52 : 44)
            .foregroundStyle(isEnabled ? (primary ? Color.white : Color.primary) : Color.secondary)
            .background(isEnabled ? (primary ? InterfaceStyle.actionFill : InterfaceStyle.contentSurface) : InterfaceStyle.contentSurface,
                        in: RoundedRectangle(cornerRadius: InterfaceStyle.Radius.button, style: .continuous))
            .opacity(configuration.isPressed ? 0.72 : 1)
            .contentShape(RoundedRectangle(cornerRadius: 16))
    }
}

/// Use on the label inside a Button so the full area participates in hit testing.
struct MinimumActionTarget: ViewModifier {
    /// `.leading` keeps an icon on the text's edge while the target extends past it.
    var alignment: Alignment = .center

    func body(content: Content) -> some View {
        content.frame(minWidth: 44, minHeight: 44, alignment: alignment).contentShape(Rectangle())
    }
}

struct MessageBubble: ViewModifier {
    func body(content: Content) -> some View {
        content
            .font(.body)
            .foregroundStyle(InterfaceStyle.userMessageForeground)
            .padding(.horizontal, InterfaceStyle.Spacing.inset)
            .padding(.vertical, InterfaceStyle.Spacing.medium)
            .background(InterfaceStyle.userMessageSurface,
                        in: RoundedRectangle(cornerRadius: InterfaceStyle.Radius.message))
    }
}

/// Floating navigation and controls; content cards keep their standard surfaces.
struct FloatingGlassSurface<S: Shape>: ViewModifier {
    let shape: S
    var interactive = false
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency

    @ViewBuilder
    func body(content: Content) -> some View {
        if reduceTransparency {
            content.background(InterfaceStyle.contentSurface, in: shape)
        } else if #available(iOS 26.0, *) {
            content.glassEffect(interactive ? .regular.interactive() : .regular, in: shape)
        } else {
            content.background(.regularMaterial, in: shape)
        }
    }
}

struct BottomBarSurface: ViewModifier {
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency

    func body(content: Content) -> some View {
        content.background {
            if reduceTransparency { InterfaceStyle.readingBackground }
            else { Rectangle().fill(.bar) }
        }
    }
}

struct FloatingActionStyle: ButtonStyle {
    var iconOnly = false
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency

    @ViewBuilder
    func makeBody(configuration: Configuration) -> some View {
        if iconOnly {
            compactGlass(configuration)
        } else {
            configuration.label
                .font(.caption.weight(.semibold))
                .padding(.horizontal, 16)
                .frame(minWidth: 44, minHeight: 44)
                .foregroundStyle(.primary)
                .modifier(FloatingGlassSurface(shape: Capsule(), interactive: true))
                .contentShape(Capsule())
                .opacity(configuration.isPressed ? 0.72 : 1)
        }
    }

    private func compactGlass(_ configuration: Configuration) -> some View {
        Circle().fill(.clear)
            .frame(width: 36, height: 36)
            .background {
                if reduceTransparency {
                    Circle().fill(InterfaceStyle.contentSurface)
                }
            }
            .modifier(CompactFloatingGlass(enabled: !reduceTransparency))
            .overlay {
                configuration.label.font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(.primary)
            }
            .frame(width: 44, height: 44)
            .contentShape(Circle())
            .opacity(configuration.isPressed ? 0.72 : 1)
    }
}

private struct CompactFloatingGlass: ViewModifier {
    let enabled: Bool

    @ViewBuilder
    func body(content: Content) -> some View {
        if !enabled {
            content
        } else if #available(iOS 26.0, *) {
            content.glassEffect(.regular.interactive(), in: Circle())
        } else {
            content.background(.ultraThinMaterial, in: Circle())
        }
    }
}

/// Notices above a transcript, such as a lost connection or a failed read. On iOS 26+ they ride
/// in a bar the transcript scrolls beneath, under a soft scroll edge effect that fades the text
/// out without the hard style's dividing line; earlier systems stack them above it. With nothing
/// to say the bar takes no height.
struct ConversationTopBar<Notices: View>: ViewModifier {
    let notices: Notices

    init(@ViewBuilder notices: () -> Notices) {
        self.notices = notices()
    }

    @ViewBuilder
    func body(content: Content) -> some View {
        if #available(iOS 26.0, *) {
            content.scrollEdgeEffectStyle(.soft, for: .top).safeAreaBar(edge: .top, spacing: 0) {
                VStack(spacing: 0) { notices }
            }
        } else {
            VStack(spacing: 0) {
                notices
                content
            }
        }
    }
}

/// The composer and what it says above it, below a transcript. On iOS 26+ they ride in a bar the
/// transcript scrolls beneath, under the same soft scroll edge effect as the top: text scrolled
/// under the notices and the field's glass blurs and fades out instead of showing through them.
/// Earlier systems keep the plain inset.
struct ConversationBottomBar<Bar: View>: ViewModifier {
    let bar: Bar

    init(@ViewBuilder bar: () -> Bar) {
        self.bar = bar()
    }

    @ViewBuilder
    func body(content: Content) -> some View {
        if #available(iOS 26.0, *) {
            content.scrollEdgeEffectStyle(.soft, for: .bottom).safeAreaBar(edge: .bottom, spacing: 0) { bar }
        } else {
            content.safeAreaInset(edge: .bottom, spacing: 0) { bar }
        }
    }
}

/// A conversation page's reading surface. It reaches behind the bars and the keyboard: there the
/// navigation page shows its own system background, black in dark mode, through the keyboard's
/// rounded corners and while the keyboard is slow to appear. A tap that lands on it rather than
/// on anything above puts the keyboard away: the transcript only takes the taps on its content,
/// which leaves the page's sides, the space below a short transcript and the gaps beside the
/// composer to this.
struct ReadingPageBackground: View {
    var body: some View {
        InterfaceStyle.readingBackground.ignoresSafeArea()
            .onTapGesture {
                UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder),
                    to: nil, from: nil, for: nil)
            }
            .accessibilityHidden(true)
    }
}

/// A conversation's title with its Agent's mark beside it, the mark its row in the list shows,
/// and its project beneath, the name the list groups it under, with how long ago the session was
/// updated, as desktop's header says it. The project rides in the bar
/// rather than a row of its own, so a landscape phone keeps its height for the transcript.
/// It sits at the leading edge against the back button, as in ChatGPT's and Claude's apps. The
/// bar centers a title at its ideal width, so the title asks for the page's: the bar then gives
/// it all the room between its buttons, and a long one still truncates before the trailing menu.
/// A leading item instead was squeezed down to an ellipsis.
struct ConversationTitle: ViewModifier {
    @Environment(\.dynamicTypeSize) private var typeSize
    @ScaledMetric(relativeTo: .headline) private var markSize: CGFloat = 20
    @State private var pageWidth: CGFloat = 0
    let title: String
    let agent: String
    let project: String
    /// On this device's clock; nil leaves the project alone.
    var updated: Date? = nil

    func body(content: Content) -> some View {
        content
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { pageWidth = $0 }
            .navigationTitle(title)
            .toolbar {
                ToolbarItem(placement: .title) {
                    if let updated {
                        // How long ago changes with time alone: read it again each minute since.
                        TimelineView(.periodic(from: updated, by: 60)) { context in
                            label(ago: UpdatedTime.text(updated, now: context.date))
                        }
                    } else {
                        label(ago: nil)
                    }
                }
            }
    }

    private func label(ago: String?) -> some View {
        VStack(alignment: .leading, spacing: 1) {
            HStack(spacing: 6) {
                mark.frame(width: markSize, height: markSize)
                Text(title).font(.headline).lineLimit(1)
            }
            // Accessibility sizes leave the bar no room for a second line.
            if !typeSize.isAccessibilitySize {
                // A long project name gives way to the time.
                HStack(spacing: 0) {
                    Text(project).lineLimit(1)
                    if let ago { Text(" · " + ago).lineLimit(1).layoutPriority(1) }
                }
                .font(.caption).foregroundStyle(.secondary)
            }
        }
        .frame(idealWidth: pageWidth > 0 ? pageWidth : nil, maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(agent) · \(title) · \(project)" + (ago.map { " · \($0)更新" } ?? ""))
        .accessibilityAddTraits(.isHeader)
    }

    @ViewBuilder private var mark: some View {
        if let asset = AgentMark.asset(agent) {
            Image(asset).resizable().scaledToFit()
        } else {
            Image(systemName: "sparkle").foregroundStyle(.secondary)
        }
    }
}

struct SendMessageLabel: View {
    let sending: Bool

    var body: some View {
        ZStack {
            Image(systemName: "arrow.up").font(.body.weight(.semibold)).opacity(sending ? 0 : 1)
            if sending { ProgressView().tint(.white) }
        }
        .frame(width: 44, height: 44)
    }
}

struct SendMessageStyle: ButtonStyle {
    /// About the size of Codex's, inside the label's 44 pt target.
    static let circle: CGFloat = 32
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .foregroundStyle(.white)
            .background {
                Circle().fill(InterfaceStyle.actionFill)
                    .frame(width: Self.circle, height: Self.circle)
            }
            .contentShape(Rectangle())
            // Off, the accent dims rather than turning gray, as Claude's does.
            .opacity(isEnabled ? (configuration.isPressed ? 0.72 : 1) : 0.45)
    }
}
