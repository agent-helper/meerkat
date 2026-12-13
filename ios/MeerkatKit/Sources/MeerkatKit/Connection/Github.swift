import Foundation
import Observation

struct GithubReadError: LocalizedError {
    let message: String
    var errorDescription: String? { message }
}

public enum GithubRead: Equatable, Sendable {
    case budget
    case repository(String)
    case issues(project: String, query: String, upstream: Bool)
    case issue(project: String, number: UInt32, upstream: Bool)
    case pull(project: String, checkout: String)

    var wire: Meerkat_V1_DesktopWorkspaceOperation.OneOf_Operation {
        switch self {
        case .budget: .githubStatus(true)
        case let .repository(project): .githubRepo(project)
        case let .issues(project, query, upstream): .githubIssues(.with { $0.projectID = project; $0.query = query; $0.upstream = upstream })
        case let .issue(project, number, upstream): .githubIssue(.with { $0.projectID = project; $0.number = number; $0.upstream = upstream })
        case let .pull(project, checkout): .githubPull(.with { $0.projectID = project; $0.checkout = checkout })
        }
    }
}

public struct GithubBudget: Sendable {
    public struct Bucket: Sendable {
        public let name: String
        public let remaining: UInt32
        public let limit: UInt32
        public let reset: Date
    }
    public let account: String
    public let message: String
    public let buckets: [Bucket]
}

@MainActor @Observable
public final class GithubBudgetState {
    public private(set) var value: GithubBudget?
    public private(set) var updated: Date?
    public private(set) var error: String?
    public private(set) var loading = false
    private static let lifetime: TimeInterval = 5 * 60
    private var lastAttempt: Date?
    private let now: () -> Date

    init(now: @escaping () -> Date) { self.now = now }

    func load(force: Bool, read: () async throws -> GithubBudget) async {
        guard !loading else { return }
        let started = now()
        if !force, let lastAttempt, (0..<Self.lifetime).contains(started.timeIntervalSince(lastAttempt)) { return }
        loading = true
        defer { loading = false }
        do {
            value = try await read()
            updated = now()
            lastAttempt = updated
            error = nil
        } catch is CancellationError {
            lastAttempt = nil
        } catch {
            lastAttempt = now()
            self.error = error.localizedDescription
        }
    }
}

public struct GithubRepository: Sendable {
    public let slug: String
    public let upstream: String
    public let icon: Data
}

public struct GithubIssue: Identifiable, Hashable, Sendable {
    public let id: UInt32
    public let title: String
    public let url: String
    public let body: String
    public let comments: [String]

    init(_ issue: Meerkat_V1_GithubIssue) {
        id = issue.number; title = issue.title; url = issue.url; body = issue.body
        comments = issue.comments.map { "@\($0.author)\n\($0.body)" }
    }
    public var prompt: String { "\(title)\n\(url)\n\n\(body)" }
}

public struct GithubPull: Sendable {
    public let title: String
    public let url: URL?
    public let state: String
    public let checks: String
    public let failures: [String]
}

extension BridgeClient {
    public func githubBudget(host: String) async throws -> GithubBudget {
        guard case let .githubStatus(value) = try await githubRead(.budget, host: host).result else { throw BridgeFailure.host("invalid_response") }
        return GithubBudget(account: value.account, message: value.message, buckets: value.buckets.map {
            .init(name: $0.name, remaining: $0.remaining, limit: $0.limit, reset: Date(timeIntervalSince1970: Double($0.resetUnixSeconds)))
        })
    }
    public func githubRepository(host: String, project: String) async throws -> GithubRepository {
        guard case let .githubRepo(value) = try await githubRead(.repository(project), host: host).result else { throw BridgeFailure.host("invalid_response") }
        return GithubRepository(slug: value.slug, upstream: value.parentSlug, icon: value.iconPng)
    }
    public func githubIssues(host: String, project: String, query: String, upstream: Bool) async throws -> [GithubIssue] {
        guard case let .githubIssues(value) = try await githubRead(.issues(project: project, query: query, upstream: upstream), host: host).result else { throw BridgeFailure.host("invalid_response") }
        return value.issues.map(GithubIssue.init)
    }
    public func githubIssue(host: String, project: String, number: UInt32, upstream: Bool) async throws -> GithubIssue {
        guard case let .githubIssue(value) = try await githubRead(.issue(project: project, number: number, upstream: upstream), host: host).result else { throw BridgeFailure.host("invalid_response") }
        return GithubIssue(value)
    }
    public func githubPull(host: String, project: String, checkout: String) async throws -> GithubPull? {
        guard case let .githubPull(value) = try await githubRead(.pull(project: project, checkout: checkout), host: host).result else { throw BridgeFailure.host("invalid_response") }
        guard value.number > 0 else { return nil }
        let url = URL(string: value.url)
        return GithubPull(title: "PR #\(value.number) · \(value.title)", url: url?.scheme == "https" ? url : nil,
                          state: value.state, checks: value.checksState, failures: value.failedChecks.map { "\($0.name) \($0.url)" })
    }
}
