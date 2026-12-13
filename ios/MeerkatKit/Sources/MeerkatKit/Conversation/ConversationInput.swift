import Foundation
import Observation

private struct SavedDraftAlternative: Codable {
    let text: String
    let revision: UInt64
    let pending: PendingControlMutation?
    var photos: [DraftPhoto]? = nil

    init(text: String, revision: UInt64, pending: PendingControlMutation?, photos: [DraftPhoto]?) {
        self.text = text; self.revision = revision; self.pending = pending; self.photos = photos
    }
    /// A change an older build saved can't be read; the draft keeps its text without it.
    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        text = try container.decode(String.self, forKey: .text)
        revision = try container.decode(UInt64.self, forKey: .revision)
        pending = try? container.decodeIfPresent(PendingControlMutation.self, forKey: .pending)
        photos = try container.decodeIfPresent([DraftPhoto].self, forKey: .photos)
    }
}

/// Local drafts are scoped to the authenticated Host, provider and session.
/// No draft is transmitted until the user explicitly sends it.
@MainActor @Observable
public final class ConversationDraft {
    public var text: String {
        didSet {
            revision &+= 1
            defaults?.set(String(revision), forKey: key + ".revision")
            if text.isEmpty { defaults?.removeObject(forKey: key) }
            else { defaults?.set(text, forKey: key) }
        }
    }
    public var photos: [DraftPhoto] = [] {
        didSet { defaults?.set(try? JSONEncoder().encode(photos), forKey: key + ".photos") }
    }
    var pendingMutation: PendingControlMutation? {
        didSet {
            if let pendingMutation, let data = try? JSONEncoder().encode(pendingMutation) {
                defaults?.set(data, forKey: key + ".mutation")
            } else { defaults?.removeObject(forKey: key + ".mutation") }
        }
    }
    private var alternatives: [SavedDraftAlternative] = [] {
        didSet { defaults?.set(try? JSONEncoder().encode(alternatives), forKey: key + ".alternatives") }
    }
    public var alternativeCount: Int { alternatives.count }
    /// Another draft's text is not the queued message being edited, so the edit ends.
    public func switchAlternative() {
        guard !alternatives.isEmpty else { return }
        editingQueueID = nil
        let next = alternatives.removeFirst()
        alternatives.append(SavedDraftAlternative(text: text, revision: revision, pending: pendingMutation, photos: photos))
        text = next.text; revision = next.revision; pendingMutation = next.pending; photos = next.photos ?? []
        defaults?.set(String(revision), forKey: key + ".revision")
    }
    fileprivate func preserve(_ other: ConversationDraft) {
        if !other.text.isEmpty || !other.photos.isEmpty || other.pendingMutation != nil {
            alternatives.append(SavedDraftAlternative(text: other.text, revision: other.revision, pending: other.pendingMutation, photos: other.photos))
        }
        alternatives.append(contentsOf: other.alternatives)
    }
    var trackedRecords: [JSONValue] = [] {
        didSet { defaults?.set(try? JSONEncoder().encode(trackedRecords), forKey: key + ".records") }
    }
    var trackedEpoch = "" {
        didSet { defaults?.set(trackedEpoch, forKey: key + ".records-epoch") }
    }
    /// The queued message, of the Host run `trackedEpoch` names, whose text `text` holds for
    /// editing in place; kept with the text, so leaving the conversation doesn't turn the edit
    /// into a new message.
    var editingQueueID: String? {
        didSet {
            if let editingQueueID { defaults?.set(editingQueueID, forKey: key + ".editing") }
            else { defaults?.removeObject(forKey: key + ".editing") }
        }
    }
    public private(set) var revision: UInt64 = 0
    @ObservationIgnored private let defaults: UserDefaults?
    @ObservationIgnored private let key: String

    public init() { text = ""; defaults = nil; key = "" }
    fileprivate init(defaults: UserDefaults, key: String) {
        self.defaults = defaults; self.key = key
        photos = defaults.data(forKey: key + ".photos").flatMap { try? JSONDecoder().decode([DraftPhoto].self, from: $0) } ?? []
        text = defaults.string(forKey: key) ?? ""
        revision = UInt64(defaults.string(forKey: key + ".revision") ?? "0") ?? 0
        alternatives = defaults.data(forKey: key + ".alternatives").flatMap { try? JSONDecoder().decode([SavedDraftAlternative].self, from: $0) } ?? []
        trackedRecords = defaults.data(forKey: key + ".records").flatMap { try? JSONDecoder().decode([JSONValue].self, from: $0) } ?? []
        trackedEpoch = defaults.string(forKey: key + ".records-epoch") ?? ""
        editingQueueID = defaults.string(forKey: key + ".editing")
        // A change an older build saved can't be read and is dropped (setting nil forgets it); the text stays.
        pendingMutation = defaults.data(forKey: key + ".mutation").flatMap { try? JSONDecoder().decode(PendingControlMutation.self, from: $0) }
    }
}

@MainActor
public final class ConversationDraftStore {
    private let defaults: UserDefaults
    private var drafts: [String: ConversationDraft] = [:]
    public init(defaults: UserDefaults = .standard) { self.defaults = defaults }
    public func draft(host: String, provider: String, sessionID: String) -> ConversationDraft {
        // Encoding the tuple prevents separator collisions in native IDs.
        let data = try! JSONEncoder().encode([host, provider, sessionID])
        let key = "Meerkat.ConversationDraft.v1." + data.base64EncodedString()
        if let draft = drafts[key] { return draft }
        if let original = defaults.string(forKey: key + ".alias"), original != key {
            if let draft = drafts[original] { drafts[key] = draft; return draft }
            let draft = ConversationDraft(defaults: defaults, key: original)
            drafts[key] = draft; drafts[original] = draft; return draft
        }
        let draft = ConversationDraft(defaults: defaults, key: key)
        drafts[key] = draft
        return draft
    }
    public func link(_ draft: ConversationDraft, host: String, provider: String, sessionID: String) {
        let data = try! JSONEncoder().encode([host, provider, sessionID])
        let key = "Meerkat.ConversationDraft.v1." + data.base64EncodedString()
        guard let original = drafts.first(where: { $0.value === draft && defaults.string(forKey: $0.key + ".alias") == nil })?.key else { return }
        guard original != key else { return }
        let existing = self.draft(host: host, provider: provider, sessionID: sessionID)
        if existing !== draft { draft.preserve(existing) }
        drafts[key] = draft
        defaults.set(original, forKey: key + ".alias")
    }

}

/// Shared input presentation. Protocol permissions are owned by ControlledConversation;
/// running alone never implies steer or enqueue.
public enum ConversationInputState: Equatable, Sendable {
    case checking, ready, running, queueAvailable, needsInput, readOnly, readOnlyRunning, blocked, unavailable

    public var canSend: Bool { self == .ready }
}
