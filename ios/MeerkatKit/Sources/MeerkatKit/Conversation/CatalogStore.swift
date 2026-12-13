import Foundation
import Observation

public enum SessionSourceCategory: String, Equatable, Sendable, Codable {
    case meerkat
    case official
    case thirdParty
}

public struct SessionSourceInfo: Equatable, Sendable, Codable {
    public let category: SessionSourceCategory
    public let rawValue: String
    public let displayName: String

    public init(category: SessionSourceCategory, rawValue: String, displayName: String) {
        self.category = category
        self.rawValue = rawValue
        self.displayName = displayName
    }

    init?(_ pb: Meerkat_V1_SessionSourceInfo) {
        let category: SessionSourceCategory
        switch pb.category {
        case .meerkat: category = .meerkat
        case .official: category = .official
        case .thirdParty: category = .thirdParty
        case .unspecified, .UNRECOGNIZED: return nil
        }
        guard !pb.displayName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        self.category = category
        self.rawValue = pb.rawValue
        self.displayName = pb.displayName
    }
}

/// Identified by provider + native ID, matching the desktop sidebar's merge key.
public struct CatalogSession: Identifiable, Equatable, Sendable, Codable {
    public let provider: String
    public let sessionID: String
    public let title: String
    public let workspace: String
    private let hasWorkspace: Bool
    public var canBrowse: Bool {
        hasWorkspace && !sessionID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
    public let status: String
    public let kind: String
    public let projectID: String?
    public let projectName: String?
    public let temporary: Bool?
    public var isTemporary: Bool { temporary ?? false }
    /// Last updated, in unix milliseconds on the Host's clock; nil when the Host gives none.
    public let updated: UInt64?
    /// Its turn has ended while a command it started in the background (a Bash run in the
    /// background, a Monitor) still runs; nil when the Host did not say.
    public let background: Bool?
    /// Structured provenance of this session, when reported by the Host.
    public let source: SessionSourceInfo?
    /// Running, or not running a turn but still running a background command. Its status
    /// stays the turn's: Fork goes by that alone.
    public var isActive: Bool { status == "running" || (background ?? false) }
    /// The project name, or the workspace name for an ungrouped session.
    public var projectLabel: String {
        isTemporary ? "临时会话" : projectName ?? HostPath.lastComponent(of: workspace) ?? workspace
    }
    public var id: String { "\(provider):\(sessionID)" }
    public var agentLabel: String { Self.agentLabel(provider) }

    static func agentLabel(_ provider: String) -> String {
        switch provider {
        case "claude": "Claude Code"
        case "codex": "Codex"
        case "antigravity": "Antigravity"
        default: provider
        }
    }
    public var online: Bool { kind != "history" }
    public var statusText: String {
        switch status {
        case "running": "执行中"
        case "needs_input": "待处理"
        case "to_review": "待查看"
        case "archived": "已归档"
        default: "已完成"
        }
    }
    /// A session as a catalog list or detail gives it. A status or kind this build doesn't know reads
    /// as done history.
    init?(_ pb: Meerkat_V1_Session) {
        guard let provider = Self.provider(pb.provider) else { return nil }
        self.init(provider: provider, sessionID: pb.sessionID, title: pb.title, cwd: pb.cwd, status: Self.status(pb.status),
                  kind: Self.kind(pb.kind), projectID: pb.hasProjectID ? pb.projectID : nil,
                  projectName: pb.hasProjectName ? pb.projectName : nil, temporary: pb.temporary,
                  updated: Self.updated(pb.updatedMs), background: pb.states.background,
                  source: pb.hasSource ? SessionSourceInfo(pb.source) : nil)
    }

    /// A session as a conversation snapshot gives it, as ``init(_:)-(Meerkat_V1_Session)`` reads a listed one.
    init?(_ pb: Meerkat_V1_Snapshot.Session) {
        guard let provider = Self.provider(pb.provider) else { return nil }
        self.init(provider: provider, sessionID: pb.sessionID, title: pb.title, cwd: pb.cwd, status: Self.status(pb.status),
                  kind: Self.kind(pb.kind), projectID: nil, projectName: nil, temporary: nil,
                  updated: Self.updated(pb.updatedMs))
    }

    private static func updated(_ ms: Int64) -> UInt64? { ms > 0 ? UInt64(ms) : nil }

    private static func status(_ status: Meerkat_V1_SessionStatus) -> String {
        switch status {
        case .running: "running"
        case .needsInput: "needs_input"
        case .toReview: "to_review"
        case .archived: "archived"
        case .readOnly: "read_only"
        case .done, .unspecified, .UNRECOGNIZED: "done"
        }
    }

    private static func kind(_ kind: Meerkat_V1_SessionKind) -> String {
        switch kind {
        case .owned: "owned"
        case .shared: "shared"
        case .external: "external"
        case .history, .unspecified, .UNRECOGNIZED: "history"
        }
    }

    init(provider: String, sessionID id: String, title: String, cwd: String, status: String, kind: String,
                 projectID: String?, projectName: String?, temporary: Bool?, updated: UInt64?, background: Bool? = nil,
                 source: SessionSourceInfo? = nil) {
        self.provider = provider; sessionID = id
        let directory = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        hasWorkspace = !directory.isEmpty
        workspace = directory.isEmpty ? "未提供工作目录" : directory
        let title = title.trimmingCharacters(in: .whitespacesAndNewlines)
        let fallback = HostPath.lastComponent(of: directory)
            ?? "\(provider == "claude" ? "Claude" : Self.agentLabel(provider)) · \(id.prefix(8))"
        self.title = title.isEmpty ? fallback : title
        self.status = status; self.kind = kind
        self.projectID = projectID; self.projectName = projectName
        self.temporary = temporary
        self.updated = updated
        self.background = background
        self.source = source
    }

    /// The wire name of a provider this build knows; nil for any other.
    static func provider(_ provider: Meerkat_V1_Provider) -> String? {
        switch provider {
        case .claude: "claude"
        case .codex: "codex"
        case .antigravity: "antigravity"
        case .unspecified, .UNRECOGNIZED: nil
        }
    }
}

extension Meerkat_V1_Provider {
    /// The provider of a wire name; nil for one this build doesn't know.
    init?(wire: String) {
        switch wire {
        case "claude": self = .claude
        case "codex": self = .codex
        case "antigravity": self = .antigravity
        default: return nil
        }
    }
}

/// A catalog list read through `send`; a reply of another kind, or of a kind this build
/// doesn't know, is `invalid_response`.
@MainActor
func readCatalog(_ send: BridgeSendHandler, _ kind: Meerkat_V1_CatalogRequest.OneOf_Kind,
                 sourceFilter: SessionSourceFilter = []) async throws -> Meerkat_V1_CatalogReply.OneOf_Kind {
    try Task.checkCancellation()
    var request = Meerkat_V1_CatalogRequest()
    request.kind = kind
    if !sourceFilter.isEmpty { request.sourceFilter = sourceFilter.wire }
    guard case let .catalog(reply) = try await send(.catalog(request)), let result = reply.kind else {
        throw BridgeFailure.host("invalid_response")
    }
    return result
}

/// Bounded, host-scoped snapshots. Credentials are never stored here.
@MainActor
public final class CatalogCache {
    /// Raised whenever what is saved changes shape; a file of another version is dropped,
    /// and the lists are read again. 2: lists from protobuf, project times in milliseconds.
    /// 3: detail pages as encoded protobuf.
    nonisolated static let formatVersion = 3
    private struct Header: Decodable { var version: Int? }
    private struct Snapshot: Codable, Equatable {
        var version = CatalogCache.formatVersion
        var sessions: [CatalogSession] = []
        var projects: [CatalogProject]?
        var next: UInt64?
        var pages = 0
        /// Encoded `DetailResult`s.
        var details: [String: Data] = [:]
        var recent: [String] = []
    }
    private let url: URL?
    private var snapshot = Snapshot()

    public init(url: URL? = nil) {
        self.url = url
        guard let url, let data = try? Data(contentsOf: url) else { return }
        guard data.count <= 4 * 1024 * 1024,
              (try? JSONDecoder().decode(Header.self, from: data))?.version == Self.formatVersion,
              let saved = try? JSONDecoder().decode(Snapshot.self, from: data) else {
            try? FileManager.default.removeItem(at: url)
            return
        }
        snapshot = saved
    }
    public static func forHost(_ fingerprint: String) -> CatalogCache {
        let name = fingerprint.utf8.map { String(format: "%02x", $0) }.joined()
        let folder = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first
        return CatalogCache(url: folder?.appendingPathComponent("MeerkatCatalog", isDirectory: true)
            .appendingPathComponent(name + ".json"))
    }
    /// Each projection owns its pagination cursors, totals and cached detail pages.
    func scoped(to filter: SessionSourceFilter) -> CatalogCache {
        guard !filter.isEmpty else { return self }
        return CatalogCache(url: filteredURL(filter.rawValue))
    }

    private func filteredURL(_ mask: Int) -> URL? {
        url?.deletingPathExtension().appendingPathExtension("sources-\(mask).json")
    }

    func clearAllFilters() {
        clear()
        for mask in 1...SessionSourceFilter.all.rawValue {
            if let variant = filteredURL(mask) { try? FileManager.default.removeItem(at: variant) }
        }
    }

    fileprivate var sessions: [CatalogSession] { snapshot.sessions.filter(\.canBrowse) }
    fileprivate var next: UInt64? { snapshot.next }
    fileprivate var pages: Int { snapshot.pages }
    fileprivate func save(sessions: [CatalogSession], next: UInt64?, pages: Int) {
        let old = snapshot
        snapshot.sessions = sessions; snapshot.next = next; snapshot.pages = pages
        if snapshot != old { persist() }
    }
    fileprivate var projects: [CatalogProject]? { snapshot.projects }
    fileprivate func saveProjects(_ projects: [CatalogProject]) {
        guard snapshot.projects != projects else { return }
        snapshot.projects = projects
        persist()
    }
    fileprivate func detail(_ id: String) -> Meerkat_V1_DetailResult? {
        snapshot.details[id].flatMap { try? Meerkat_V1_DetailResult(serializedBytes: $0) }
    }
    fileprivate func saveDetail(_ page: Meerkat_V1_DetailResult, id: String) {
        guard let value = try? page.serializedData() else { return }
        let old = snapshot
        snapshot.details[id] = value
        snapshot.recent.removeAll { $0 == id }; snapshot.recent.append(id)
        while snapshot.recent.count > 20 {
            let removed = snapshot.recent.removeFirst(); snapshot.details.removeValue(forKey: removed)
        }
        if snapshot != old { persist() }
    }
    public func clear() {
        snapshot = Snapshot()
        if let url { try? FileManager.default.removeItem(at: url) }
    }
    private func persist() {
        guard let url else { return }
        // Evict old detail pages first rather than writing a snapshot we cannot restore.
        var data = (try? JSONEncoder().encode(snapshot)) ?? Data()
        while data.count > 4 * 1024 * 1024, !snapshot.recent.isEmpty {
            let removed = snapshot.recent.removeFirst()
            snapshot.details.removeValue(forKey: removed)
            data = (try? JSONEncoder().encode(snapshot)) ?? Data()
        }
        guard !data.isEmpty, data.count <= 4 * 1024 * 1024 else { return }
        do {
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try data.write(to: url, options: .atomic)
        } catch { Log.connection.error("Could not save session cache") }
    }
}

@MainActor @Observable
public final class CatalogSessions {
    public private(set) var sessions: [CatalogSession] = []
    public private(set) var loading = false
    public private(set) var hostLoading = false
    public private(set) var loaded = false
    public private(set) var error: String?
    public private(set) var warning: String?
    public var canLoadMore: Bool { next != nil }
    @ObservationIgnored private let send: BridgeSendHandler
    @ObservationIgnored private let cache: CatalogCache?
    @ObservationIgnored private let sourceFilter: SessionSourceFilter
    private var next: UInt64?
    @ObservationIgnored private var pages = 0

    init(cache: CatalogCache? = nil, sourceFilter: SessionSourceFilter = [], send: @escaping BridgeSendHandler) {
        self.sourceFilter = sourceFilter
        self.cache = cache; self.send = send
        if let cache, cache.pages > 0 {
            sessions = cache.sessions; next = cache.next; pages = cache.pages; loaded = true
        }
    }
    /// Refresh only the window already requested, publishing atomically to avoid flashes.
    public func refresh() async {
        guard !loading else { return }
        loading = true; defer { loading = false }
        do {
            var rows: [CatalogSession] = []; var cursor: UInt64 = 0; var count = 0
            var upcoming: UInt64?; var latest = Meerkat_V1_SessionsResult()
            for _ in 0..<max(1, pages) {
                latest = try await page(offset: cursor)
                rows.append(contentsOf: latest.sessions.compactMap(CatalogSession.init).filter(\.canBrowse))
                count += 1; upcoming = latest.hasNext ? latest.next : nil
                guard let more = upcoming else { break }
                cursor = more
            }
            commit(rows, next: upcoming, pages: count, result: latest)
        } catch is CancellationError {} catch {
            if !Task.isCancelled { self.error = error.localizedDescription }
        }
    }
    public func loadMore() async {
        guard loaded else { return await refresh() }
        guard !loading, let next else { return }
        loading = true; defer { loading = false }
        do {
            let result = try await page(offset: next)
            let rows = result.sessions.compactMap(CatalogSession.init).filter(\.canBrowse)
            commit(sessions + rows, next: result.hasNext ? result.next : nil, pages: pages + 1, result: result)
        } catch is CancellationError {} catch {
            if !Task.isCancelled { self.error = error.localizedDescription }
        }
    }
    private func page(offset: UInt64) async throws -> Meerkat_V1_SessionsResult {
        var request = Meerkat_V1_SessionsRequest()
        request.offset = offset; request.limit = 50
        let reply = try await readCatalog(send, .sessions(request), sourceFilter: sourceFilter)
        try Task.checkCancellation()
        guard case let .sessions(result) = reply else { throw BridgeFailure.host("invalid_response") }
        if result.hasNext, result.next <= offset { throw BridgeFailure.host("invalid_cursor") }
        return result
    }
    private func commit(_ rows: [CatalogSession], next: UInt64?, pages: Int, result: Meerkat_V1_SessionsResult) {
        var seen = Set<String>()
        sessions = rows.filter { seen.insert($0.id).inserted }
        self.next = next; self.pages = pages
        hostLoading = result.loading; warning = result.hasWarning ? result.warning : nil
        loaded = true; error = nil
        cache?.save(sessions: sessions, next: next, pages: pages)
    }
}

/// Host supplies the canonical project identity, merging worktrees before pagination.
public struct CatalogProject: Identifiable, Equatable, Sendable, Codable {
    private let displayName: String?
    public static let temporaryID = "meerkat:temporary"
    public var name: String { isTemporary ? "临时会话" : (displayName ?? workspace) }
    public var isTemporary: Bool { temporary ?? false }
    private enum CodingKeys: String, CodingKey {
        case id, workspace, total, sessions, next, agents, temporary, gone
        case displayName = "name"
        case updated
    }
    public let id: String
    public let workspace: String
    public var total: Int
    public let updated: UInt64?
    public var sessions: [CatalogSession]
    public var next: UInt64?
    public let agents: [String]?
    public let temporary: Bool?
    /// The project's folder no longer exists on the Host.
    public let gone: Bool?
    public var isGone: Bool { gone ?? false }

    /// Selection is a canonical identity, independent of the user's text search.
    /// Filtering never changes the server's totals or pagination cursor.
    public static func filtered(_ projects: [Self], selectedID: String?, query: String) -> [Self] {
        projects.compactMap { project in
            guard selectedID == nil || project.id == selectedID else { return nil }
            guard !query.isEmpty else { return project }
            if project.name.localizedCaseInsensitiveContains(query) || project.workspace.localizedCaseInsensitiveContains(query) { return project }
            var matching = project
            matching.sessions = project.sessions.filter {
                $0.title.localizedCaseInsensitiveContains(query)
                    || $0.id.localizedCaseInsensitiveContains(query)
                    || $0.agentLabel.localizedCaseInsensitiveContains(query)
                    || $0.workspace.localizedCaseInsensitiveContains(query)
            }
            return matching.sessions.isEmpty ? nil : matching
        }
    }

    init?(_ pb: Meerkat_V1_Project) {
        guard !pb.id.isEmpty, pb.temporary || !pb.workspace.isEmpty,
              let count = Int(exactly: pb.total) else { return nil }
        id = pb.id; workspace = pb.workspace; total = count
        updated = UInt64(max(0, pb.updatedMs))
        displayName = pb.name.isEmpty ? nil : pb.name
        sessions = pb.sessions.compactMap(CatalogSession.init).filter(\.canBrowse)
        next = pb.hasNext ? pb.next : nil
        agents = pb.agents.compactMap(CatalogSession.provider)
        temporary = pb.temporary
        gone = pb.gone
    }
}

@MainActor @Observable
public final class CatalogProjects {
    @ObservationIgnored private let refreshGate = RefreshGate()
    public private(set) var projects: [CatalogProject] = []
    public private(set) var loading = false
    public private(set) var loaded = false
    public private(set) var hostLoading = false
    /// The Host's project list is empty; sessions then all sit in the temporary group.
    public private(set) var noProjects = false
    public private(set) var error: String?
    public private(set) var warning: String?
    public private(set) var projectErrors: [String: String] = [:]
    public private(set) var loadingProjects = Set<String>()
    @ObservationIgnored private let send: BridgeSendHandler
    @ObservationIgnored private let cache: CatalogCache?
    @ObservationIgnored private let sourceFilter: SessionSourceFilter

    init(cache: CatalogCache? = nil, sourceFilter: SessionSourceFilter = [], send: @escaping BridgeSendHandler) {
        self.sourceFilter = sourceFilter
        self.send = send; self.cache = cache
        if let projects = cache?.projects {
            self.projects = projects.map { cached in
                var project = cached
                if project.sessions.count > 5 {
                    project.sessions = Array(project.sessions.prefix(5))
                    project.next = 5
                }
                return project
            }
            loaded = true
        }
    }
    @ObservationIgnored private var retired = false

    func retire() { retired = true }

    private func read(_ kind: Meerkat_V1_CatalogRequest.OneOf_Kind) async throws -> Meerkat_V1_CatalogReply.OneOf_Kind {
        guard !retired else { throw CancellationError() }
        let reply = try await readCatalog(send, kind, sourceFilter: sourceFilter)
        guard !retired else { throw CancellationError() }
        return reply
    }

    public func refresh() async {
        do { try await refreshGate.acquire() } catch { return }
        defer { refreshGate.release() }
        guard !loading, loadingProjects.isEmpty else { return }
        loading = true; defer { loading = false }
        do {
            var incoming: [CatalogProject] = []; var offset: UInt64 = 0
            var seen = Set<String>()
            var latestWarning: String?
            var hostLoading = false
            var noProjects = false
            // A pushed refresh must not fold back the sessions the reader opened.
            let opened = Dictionary(projects.map { ($0.id, $0.sessions.count) }, uniquingKeysWith: max)
            while true {
                var request = Meerkat_V1_ProjectsRequest()
                request.offset = offset; request.limit = 20
                let reply = try await read(.projects(request))
                try Task.checkCancellation()
                guard case let .projects(result) = reply else { throw BridgeFailure.host("invalid_response") }
                for value in result.projects {
                    guard var project = CatalogProject(value), seen.insert(project.id).inserted else {
                        throw BridgeFailure.host("invalid_response")
                    }
                    let window = opened[project.id] ?? 0
                    while project.sessions.count < window, let next = project.next {
                        let more = try await projectPage(project.id, offset: next, limit: min(100, window - project.sessions.count))
                        append(more, to: &project)
                    }
                    incoming.append(project)
                }
                if result.hasWarning { latestWarning = result.warning }
                hostLoading = hostLoading || result.loading
                noProjects = noProjects || result.noProjects
                guard result.hasNext else { break }
                let next = result.next
                guard next > offset else { throw BridgeFailure.host("invalid_cursor") }
                offset = next
            }
            incoming.sort { lhs, rhs in
                if lhs.updated != rhs.updated { return (lhs.updated ?? 0) > (rhs.updated ?? 0) }
                if lhs.name != rhs.name { return lhs.name < rhs.name }
                return lhs.id < rhs.id
            }
            self.hostLoading = hostLoading
            if hostLoading && incoming.isEmpty && !projects.isEmpty { return }
            projects = incoming; self.noProjects = noProjects; warning = latestWarning; loaded = true; error = nil
            projectErrors = [:]
            cache?.saveProjects(projects)
        } catch is CancellationError {} catch {
            if !Task.isCancelled { self.error = error.localizedDescription }
        }
    }
    public func loadMore(project id: String) async {
        do { try await refreshGate.acquire() } catch { return }
        defer { refreshGate.release() }
        guard !loading, !loadingProjects.contains(id),
              let index = projects.firstIndex(where: { $0.id == id }), let next = projects[index].next else { return }
        loadingProjects.insert(id); defer { loadingProjects.remove(id) }
        do {
            let result = try await projectPage(id, offset: next)
            append(result, to: &projects[index])
            projectErrors[id] = nil
            cache?.saveProjects(projects)
        } catch is CancellationError {} catch {
            if !Task.isCancelled { projectErrors[id] = error.localizedDescription }
        }
    }
    private func projectPage(_ id: String, offset: UInt64, limit: Int = 5) async throws -> Meerkat_V1_ProjectSessionsResult {
        var request = Meerkat_V1_ProjectSessionsRequest()
        request.project = id; request.offset = offset; request.limit = UInt32(clamping: limit)
        let reply = try await read(.projectSessions(request))
        try Task.checkCancellation()
        guard case let .projectSessions(result) = reply else { throw BridgeFailure.host("invalid_response") }
        if result.hasNext, result.next <= offset { throw BridgeFailure.host("invalid_cursor") }
        return result
    }
    private func append(_ result: Meerkat_V1_ProjectSessionsResult, to project: inout CatalogProject) {
        var seen = Set(project.sessions.map(\.id))
        project.sessions += result.sessions.compactMap(CatalogSession.init)
            .filter { $0.canBrowse && seen.insert($0.id).inserted }
        project.next = result.hasNext ? result.next : nil
        if let count = Int(exactly: result.total) { project.total = count }
    }
}

/// What a catalog conversation shows: its messages, and whether its session is online,
/// running, or had its history cut short.
public struct CatalogTranscript: Equatable, Sendable {
    public var timeline = ConversationTimeline()
    public var subagents = SubagentSnapshot()
    public var plan: AgentPlan?
    public var online = false
    public var running = false
    public var historyTruncated = false
    public init() {}
}

@MainActor @Observable
public final class CatalogConversation {
    @ObservationIgnored private let refreshGate = RefreshGate()
    public private(set) var session: CatalogSession
    public private(set) var transcript = CatalogTranscript()
    public private(set) var loading = false
    public private(set) var error: String?
    public private(set) var retryAutomatically = false
    public private(set) var notice: String?
    public private(set) var canLoadEarlier = false
    @ObservationIgnored private let send: BridgeSendHandler
    @ObservationIgnored private let cache: CatalogCache?
    @ObservationIgnored private let sourceFilter: SessionSourceFilter
    @ObservationIgnored private var identities: [UInt64: UUID] = [:]
    @ObservationIgnored private var messages: [Meerkat_V1_Item] = []
    @ObservationIgnored private var before: UInt64?
    @ObservationIgnored private var displayCount = 0
    /// Where the newest page read begins; nil until a page is read.
    @ObservationIgnored private var newestStart: UInt64?

    public convenience init(session: CatalogSession, cache: CatalogCache? = nil, sourceFilter: SessionSourceFilter = [], bridge: BridgeClient) {
        self.init(session: session, cache: cache, sourceFilter: sourceFilter, send: { try await bridge.send($0) })
    }
    init(session: CatalogSession, cache: CatalogCache? = nil, sourceFilter: SessionSourceFilter = [], send: @escaping BridgeSendHandler) {
        self.sourceFilter = sourceFilter
        self.session = session; self.cache = cache; self.send = send
        if let saved = cache?.detail(session.id) {
            transcript.subagents = SubagentSnapshot(saved.subagents)
            transcript.plan = AgentPlan(saved.plan)
            messages = saved.messages
            before = saved.hasBefore ? saved.before : nil; canLoadEarlier = before != nil
            notice = saved.hasWarning ? saved.warning : nil
            rebuild()
        }
    }
    public func synchronize() async { await refresh() }
    public func refreshChanges() async { await refresh() }
    private func page(before: UInt64? = nil, since: Meerkat_V1_Since? = nil) async throws -> Meerkat_V1_DetailResult {
        guard let provider = Meerkat_V1_Provider(wire: session.provider) else { throw BridgeFailure.host("invalid") }
        var read = Meerkat_V1_DetailRequest()
        read.provider = provider; read.sessionID = session.sessionID; read.limit = 50
        if let before { read.before = before }
        read.activity = true
        if let since { read.since = since }
        let reply = try await readCatalog(send, .detail(read), sourceFilter: sourceFilter)
        try Task.checkCancellation()
        guard case let .detail(result) = reply else { throw BridgeFailure.host("invalid_response") }
        return result
    }
    private func refresh() async {
        do { try await refreshGate.acquire() } catch { return }
        defer { refreshGate.release() }
        guard !loading else { return }
        loading = true; defer { loading = false }
        do {
            if try await refreshNewest() { return }
            var result = try await page()
            if result.hasSession, let latest = CatalogSession(result.session) {
                session = latest
            }
            let latestPage = result
            transcript.subagents = SubagentSnapshot(latestPage.subagents)
            transcript.plan = AgentPlan(latestPage.plan)
            notice = result.hasWarning ? result.warning : nil
            var rows = result.messages
            var next = result.hasBefore ? result.before : nil
            while rows.count < displayCount, let cursor = next {
                result = try await page(before: cursor)
                rows = result.messages + rows
                let earlier = result.hasBefore ? result.before : nil
                guard earlier == nil || earlier! < cursor else { throw BridgeFailure.host("invalid_cursor") }
                next = earlier
            }
            messages = rows; before = next; canLoadEarlier = next != nil
            newestStart = latestPage.messagesStart
            rebuild(); error = nil
            save(latestPage)
        } catch is CancellationError {} catch {
            if !Task.isCancelled { recordFailure(error) }
        }
    }
    /// Reads the newest page again for only what changed since it was read; false when
    /// there is nothing to name yet or the reply does not continue it, and it is read whole.
    private func refreshNewest() async throws -> Bool {
        guard let start = newestStart, let since = IncrementalRead.since(messages, from: start) else { return false }
        let result = try await page(since: since)
        let from = result.messagesFrom
        guard result.hasSession, let latest = CatalogSession(result.session),
              // Earlier pages were read apart: they stand only while the newest still begins as it did.
              from > start || !messages.contains(where: { $0.index < start }),
              let rows = IncrementalRead.merge(held: messages, reply: result, keepingEarlier: true) else { return false }
        session = latest; notice = result.hasWarning ? result.warning : nil
        transcript.subagents = SubagentSnapshot(result.subagents)
        transcript.plan = AgentPlan(result.plan)
        messages = rows; newestStart = result.messagesStart
        rebuild(); error = nil
        var page = result
        page.messages = rows.filter { $0.index >= result.messagesStart }
        page.messagesFrom = result.messagesStart
        save(page)
        return true
    }
    /// Keeps the newest page for the next launch; not while the session runs, which would
    /// rewrite the cache on every change.
    private func save(_ newest: Meerkat_V1_DetailResult) {
        if session.status != "running" { cache?.saveDetail(newest, id: session.id) }
    }
    public func loadEarlier() async {
        do { try await refreshGate.acquire() } catch { return }
        defer { refreshGate.release() }
        guard !loading, let cursor = before else { return }
        loading = true; defer { loading = false }
        do {
            let result = try await page(before: cursor)
            let next = result.hasBefore ? result.before : nil
            guard next == nil || next! < cursor else { throw BridgeFailure.host("invalid_cursor") }
            transcript.subagents = SubagentSnapshot(result.subagents)
            transcript.plan = AgentPlan(result.plan)
            messages = result.messages + messages
            before = next; canLoadEarlier = next != nil; displayCount = max(displayCount, messages.count)
            rebuild(); error = nil
        } catch is CancellationError {} catch {
            if !Task.isCancelled { recordFailure(error) }
        }
    }
    private func recordFailure(_ failure: Error) {
        error = failure.localizedDescription
        switch failure as? BridgeFailure {
        case .host("unavailable")?, .host("not_found")?, .host("unsupported")?, .host("invalid")?:
            retryAutomatically = false
        default:
            retryAutomatically = true
        }
    }
    private func rebuild() {
        var timeline = ConversationTimeline(); var seen = Set<UInt64>()
        let turns = ConversationReplyTurn.collect(messages)
        for item in messages {
            let content: ConversationItem.Content
            var forkID: String?
            var annotations: [ConversationAnnotation] = []
            switch item.kind {
            case let .activity(activity)?:
                // Steps this build can show nothing of, not even a summary.
                guard let activity = ToolActivity(activity) else { continue }
                content = .toolActivity(activity)
            case let .message(message)?:
                let text = message.text
                if message.hasForkID { forkID = message.forkID }
                switch (message.role, message.body) {
                case let (.user, .notice(notice)?) where ConversationMarker(notice) != nil:
                    content = .marker(ConversationMarker(notice)!)
                case let (.user, .answers(answers)?) where ConversationAnswers(answers) != nil:
                    content = .answers(ConversationAnswers(answers)!)
                case (.user, _):
                    content = .user(text, ConversationImage.list(message, index: item.index, provider: session.provider,
                                                                 sessionID: session.sessionID))
                    annotations = message.annotations.map(ConversationAnnotation.init)
                case let (_, .questions(questions)?) where ConversationQuestions(questions, text: text) != nil:
                    content = .questions(ConversationQuestions(questions, text: text)!)
                // A reply, or a role or body this build does not know: its text says it all.
                default:
                    content = .assistant(text)
                }
            // An append is merged into the item it grows; an entry of a kind this build
            // does not know has nothing to show.
            case .append?, nil:
                continue
            }
            guard seen.insert(item.index).inserted else { continue }
            let id = identities[item.index] ?? UUID(); identities[item.index] = id
            var entry = ConversationItem(id: id, content: content, forkID: forkID)
            entry.replyTurn = turns[item.index]
            entry.annotations = annotations
            timeline.upsert(entry)
        }
        transcript.timeline = timeline
        transcript.online = session.online; transcript.running = session.status == "running"
        transcript.historyTruncated = messages.contains(where: \.truncated)
    }
}
