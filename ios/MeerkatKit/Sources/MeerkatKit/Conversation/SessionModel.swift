import Foundation

/// A model an Agent offers, as the Host lists it in `options.agents[].models`: the Agent's own id,
/// name and one line of what it is, worded by the Agent (in English).
public struct ModelChoice: Identifiable, Equatable, Sendable {
    public let id: String
    public let name: String
    public let detail: String
    /// The reasoning effort levels it takes, in the Agent's order; none when it takes none.
    public let efforts: [String]
    /// What the Agent runs when none is chosen: Claude's `default`, Codex's default model.
    public let isDefault: Bool

    init?(_ option: Meerkat_V1_ModelOption) {
        guard !option.id.isEmpty else { return nil }
        id = option.id; name = option.name.isEmpty ? option.id : option.name; detail = option.description_p
        efforts = option.efforts; isDefault = option.default
    }
    public init(id: String, name: String, detail: String, efforts: [String] = [], isDefault: Bool = false) {
        self.id = id; self.name = name; self.detail = detail; self.efforts = efforts; self.isDefault = isDefault
    }
    /// The models an `options` reply lists for `provider`, in display order; nil while the Host
    /// is still reading them.
    static func list(_ options: Meerkat_V1_OptionsResult, provider: String) -> [ModelChoice]? {
        guard let agent = options.agents.first(where: { CatalogSession.provider($0.provider) == provider }), agent.hasModels else { return nil }
        return agent.models.items.compactMap(ModelChoice.init)
    }
}

/// Which model a session runs, as the Host reports it (snapshot `model`). Only sessions the phone
/// may drive carry it.
public struct SessionModel: Equatable, Sendable {
    /// The option in use; nil when unknown or none stands for it.
    public let current: String?
    /// What to call the model in use: its option's name, else the Agent's own id; nil when unknown.
    public let name: String?
    /// Chosen and not in effect yet.
    public let pending: String?
    /// A choice made now waits for the next message (Codex) rather than taking at once.
    public let nextTurn: Bool
    /// The last choice did not take (`model_refused`).
    public let refused: Bool
    /// The Agent's own reason it did not, in English.
    public let errorMessage: String?

    init(_ model: Meerkat_V1_Model) {
        current = model.hasCurrent ? model.current : nil; name = model.hasName ? model.name : nil
        pending = model.hasPending ? model.pending : nil
        nextTurn = model.applies == .nextTurn
        let error = model.hasError ? HostFailure(model.error) : nil
        refused = error != nil; errorMessage = error?.message
    }

    /// The option the picker checks: what was chosen, else what runs.
    public var selected: String? { pending ?? current }
    /// The last choice's failure, said in Chinese with the Agent's reason when it gave one.
    public var errorText: String? {
        guard refused else { return nil }
        let text = BridgeFailure.host("model_refused").localizedDescription
        return errorMessage.map { "\(text)：\($0)" } ?? text
    }
    /// What the composer calls the model: the one chosen, named from `choices`, else the one in use.
    public func title(in choices: [ModelChoice]?) -> String {
        if let pending { return choices?.first { $0.id == pending }?.name ?? pending }
        return name ?? "默认模型"
    }
}

/// The reasoning effort a session runs at, as the Host reports it (snapshot `effort`). Only sessions
/// the phone may drive carry it.
public struct SessionEffort: Equatable, Sendable {
    /// The level in use; nil when unknown, or under a model that takes none.
    public let current: String?
    /// Chosen and not in effect yet.
    public let pending: String?
    /// A choice made now waits for the next message (Codex) rather than taking at once.
    public let nextTurn: Bool
    /// The levels that may be chosen: those the model chosen or in use takes. None hides the choice.
    public let options: [String]
    /// The last choice did not take (`effort_refused`).
    public let refused: Bool
    /// The reason it did not, in English (such as the level Claude Code still runs at).
    public let errorMessage: String?

    init(_ effort: Meerkat_V1_Effort) {
        current = effort.hasCurrent ? effort.current : nil; pending = effort.hasPending ? effort.pending : nil
        nextTurn = effort.applies == .nextTurn
        options = effort.options
        let error = effort.hasError ? HostFailure(effort.error) : nil
        refused = error != nil; errorMessage = error?.message
    }

    /// The level the picker checks: what was chosen, else what runs, if it may be chosen.
    public var selected: String? { (pending ?? current).flatMap { options.contains($0) ? $0 : nil } }
    /// The last choice's failure, said in Chinese with the reason when there is one.
    public var errorText: String? {
        guard refused else { return nil }
        let text = BridgeFailure.host("effort_refused").localizedDescription
        return errorMessage.map { "\(text)：\($0)" } ?? text
    }
}

/// What reasoning effort levels are called; one not known here keeps the Agent's name.
public enum EffortLevel {
    public static func name(_ level: String) -> String {
        switch level {
        case "low": "低"
        case "medium": "中"
        case "high": "高"
        case "xhigh": "超高"
        case "max": "最高"
        case "ultra": "极限"
        default: level
        }
    }
}
