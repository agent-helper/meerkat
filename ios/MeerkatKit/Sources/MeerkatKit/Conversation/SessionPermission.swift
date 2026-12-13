import Foundation

/// How a session's permission asks are decided, as the Host offers it to the phone
/// (`permission_version` 1). Only sessions the phone may drive carry it.
public struct SessionPermission: Equatable, Sendable {
    public struct Option: Identifiable, Equatable, Sendable {
        public let id: String
        public let available: Bool
        /// Why it cannot be chosen now: `policy_disallowed`, `config_unknown`.
        public let reason: String?
        /// Asked to confirm before it is chosen (full access).
        public let risk: Bool
        public var mode: PermissionMode? { PermissionMode(id) }
    }
    /// The option in effect; nil when unknown or none stands for it.
    public let current: String?
    public let nativeMode: String?
    /// Chosen and not in effect yet.
    public let pending: String?
    /// A choice made now waits for the next message (Codex) rather than taking at once.
    public let nextTurn: Bool
    /// In display order; ids this build does not know are left out.
    public let options: [Option]
    /// Why the last choice did not take: `policy_disallowed`, `config_unknown`,
    /// `permission_refused`.
    public let errorCode: String?
    /// The Agent's own reason for `permission_refused`, in English.
    public let errorMessage: String?

    /// An id this build doesn't know, current or chosen, reads as none: the picker then checks nothing,
    /// and offers only the options it knows.
    init(_ permission: Meerkat_V1_Permission) {
        current = Self.id(permission.current); pending = Self.id(permission.pending)
        nativeMode = permission.hasNativeMode ? permission.nativeMode : nil
        nextTurn = permission.applies == .nextTurn
        options = permission.options.compactMap { option in
            guard let id = Self.id(option.id) else { return nil }
            return Option(id: id, available: option.available, reason: option.hasReason ? option.reason : nil, risk: option.risk)
        }
        let error = permission.hasError ? HostFailure(permission.error) : nil
        errorCode = error?.code; errorMessage = error?.message
    }

    /// Each `PermissionMode` id and the wire value that names it.
    private static let ids: [(Meerkat_V1_PermissionId, String)] = [
        (.default, "default"), (.acceptEdits, "acceptEdits"), (.plan, "plan"), (.auto, "auto"),
        (.ask, "ask"), (.autoReview, "auto_review"), (.fullAccess, "full_access"), (.config, "config"),
    ]
    /// The `PermissionMode` id of `id`; nil for none, or one this build doesn't know.
    static func id(_ id: Meerkat_V1_PermissionId) -> String? {
        ids.first { $0.0 == id }?.1
    }
    /// The wire value of `PermissionMode` id `id`; nil for one this build doesn't know.
    static func wire(_ id: String) -> Meerkat_V1_PermissionId? {
        ids.first { $0.1 == id }?.0
    }

    /// The option the picker checks: what was chosen, else what runs.
    public var selected: String? { pending ?? current }
    /// The last choice's failure, said in Chinese with the Agent's reason when it gave one.
    public var errorText: String? {
        guard let errorCode else { return nil }
        let text = BridgeFailure.host(errorCode).localizedDescription
        return errorMessage.map { "\(text)：\($0)" } ?? text
    }
}

/// A mode the Host names by `id`, as the two official apps word and draw them.
public struct PermissionMode: Equatable, Sendable {
    public let id: String
    public let title: String
    public let detail: String
    /// An SF Symbol.
    public let symbol: String

    public init?(_ id: String) {
        let known: (String, String, String)? = switch id {
        case "default": ("手动", "进行更改前始终询问", "hand.raised")
        case "acceptEdits": ("接受编辑", "自动接受所有文件编辑", "chevron.left.forwardslash.chevron.right")
        case "plan": ("规划", "在进行更改前先制定计划", "scroll")
        case "auto": ("自动", "由 Claude 处理权限决策", "bolt")
        case "ask": ("请求批准", "编辑外部文件和使用互联网前始终先询问", "hand.raised")
        case "auto_review": ("替我批准", "仅在检测到可能不安全的操作时进行询问", "checkmark.shield")
        case "full_access": ("完全访问", "完全访问计算机（风险较高）", "exclamationmark.shield")
        case "config": ("自定义 (config.toml)", "使用 config.toml 中定义的权限", Self.unchosenSymbol)
        default: nil
        }
        guard let (title, detail, symbol) = known else { return nil }
        self.id = id; self.title = title; self.detail = detail; self.symbol = symbol
    }

    /// The modes a new session of `provider` may start in, in display order.
    public static func choices(for provider: String) -> [PermissionMode] {
        let ids = provider == "claude" ? ["default", "acceptEdits", "plan", "auto"]
            : provider == "codex" ? ["ask", "auto_review", "full_access", "config"] : []
        return ids.compactMap(PermissionMode.init)
    }
    /// What a new session of `provider` runs under when no mode is chosen.
    public static func unchosen(for provider: String) -> String {
        provider == "codex" ? "自定义 (config.toml)" : "跟随设置"
    }
    /// Drawn for the Agent's own settings: a file rather than a gear, which beside the field
    /// reads as the app's Settings.
    public static let unchosenSymbol = "doc.text"
    /// Asked to confirm before it is chosen.
    public var risky: Bool { id == "full_access" }
    /// What the picker of `provider`'s modes is titled.
    public static func pickerTitle(for provider: String) -> String {
        provider == "codex" ? "应如何批准 Codex 操作？" : "选择模式"
    }
}
