import ImageIO
import MeerkatKit
import SwiftUI

struct GithubProjectHeader: View {
    let project: CatalogProject
    let bridge: BridgeClient
    let host: String?
    let create: (() -> Void)?
    @State private var icon: UIImage?
    @State private var repo: GithubRepository?
    @State private var issues = false
    @State private var iconRead = 0

    private struct RepositoryRequest: Equatable { let host: String?; let revision: Int }

    var body: some View {
        HStack {
            SessionProjectHeader(name: project.name, workspace: project.isTemporary ? "未关联项目" : (project.isGone ? "目录已删除" : project.workspace),
                                 count: project.total, repoIcon: icon, onCreateSession: create, extraTopPadding: 12, extraBottomPadding: 8)
            if host != nil, let repo, !repo.slug.isEmpty {
                Button { issues = true } label: { Image(systemName: "list.bullet.rectangle").frame(width: 44, height: 44) }
                    .accessibilityLabel("浏览 GitHub Issues")
            }
        }
        .contextMenu {
            if host != nil {
                if repo == nil { Button("浏览 GitHub Issues", systemImage: "list.bullet.rectangle") { issues = true } }
                Button("重新读取仓库信息", systemImage: "arrow.clockwise") { iconRead += 1 }
            }
        }
        .task(id: RepositoryRequest(host: host, revision: iconRead)) {
            icon = nil; repo = nil
            guard let host, let result = try? await bridge.githubRepository(host: host, project: project.id), !Task.isCancelled else { return }
            repo = result
            if let source = CGImageSourceCreateWithData(result.icon as CFData, nil),
               let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
               let width = properties[kCGImagePropertyPixelWidth] as? Int,
               let height = properties[kCGImagePropertyPixelHeight] as? Int,
               (1...128).contains(width), (1...128).contains(height) {
                icon = UIImage(data: result.icon)
            }
        }
        .sheet(isPresented: $issues) {
            if let host {
                GithubIssueBrowser(bridge: bridge, host: host, project: project, repo: repo)
                    .id(host + "/" + project.id)
            }
        }
    }
}

private struct GithubIssueBrowser: View {
    let bridge: BridgeClient
    let host: String
    let project: CatalogProject
    let repo: GithubRepository?
    @State private var upstream = false
    @State private var issues: [GithubIssue] = []
    @State private var query = ""
    @State private var search = ""
    @State private var revision = 0
    @State private var error: String?
    @State private var loading = false

    var body: some View {
        NavigationStack {
            List {
                if let repo, !repo.upstream.isEmpty {
                    Picker("来源仓库", selection: $upstream) {
                        Text(repo.slug).tag(false)
                        Text(repo.upstream).tag(true)
                    }.onChange(of: upstream) { revision += 1 }
                } else { Text(repo?.slug ?? project.name).foregroundStyle(.secondary) }
                if loading { ProgressView("正在读取 Issues…") }
                if let error { Text(error).foregroundStyle(.secondary) }
                if issues.isEmpty && !loading && error == nil { Text("没有匹配的 Issue").foregroundStyle(.secondary) }
                ForEach(issues) { issue in
                    NavigationLink(value: issue.id) { Text("#\(issue.id) · \(issue.title)") }
                }
            }
            .navigationTitle("GitHub Issues")
            .navigationBarTitleDisplayMode(.inline)
            .searchable(text: $query, prompt: "搜索此仓库")
            .onSubmit(of: .search) { search = query; revision += 1 }
            .onChange(of: query) { _, text in if text.isEmpty && !search.isEmpty { search = ""; revision += 1 } }
            .toolbar { Button("刷新", systemImage: "arrow.clockwise") { revision += 1 }.disabled(loading) }
            .navigationDestination(for: UInt32.self) { number in GithubIssuePage(bridge: bridge, host: host, project: project.id, number: number, upstream: upstream) }
            .task(id: revision) {
                loading = true; error = nil; issues = []
                defer { if !Task.isCancelled { loading = false } }
                do {
                    let list = try await bridge.githubIssues(host: host, project: project.id, query: search, upstream: upstream)
                    try Task.checkCancellation(); issues = list
                } catch where !Task.isCancelled { self.error = error.localizedDescription }
                catch {}
            }
        }
    }
}

private struct GithubIssuePage: View {
    let bridge: BridgeClient
    let host: String
    let project: String
    let number: UInt32
    let upstream: Bool
    @State private var issue: GithubIssue?
    @State private var composer: SessionComposer?
    @State private var error: String?
    @State private var revision = 0

    var body: some View {
        List {
            if let issue {
                Section {
                    Text(issue.title).font(.headline)
                    Text(issue.body).textSelection(.enabled)
                    if let url = URL(string: issue.url), url.scheme == "https", url.host == "github.com" {
                        Link("在 GitHub 查看完整 Issue", destination: url)
                    }
                }
                Button("用此 Issue 新建会话", systemImage: "square.and.pencil") {
                    let draft = SessionComposer(bridge: bridge)
                    draft.project = project; draft.text = issue.prompt; composer = draft
                }
                if !issue.comments.isEmpty {
                    Section("评论") {
                        ForEach(Array(issue.comments.enumerated()), id: \.offset) { Text($0.element).textSelection(.enabled) }
                    }
                }
            } else if let error {
                Text(error); Button("重试") { revision += 1 }
            } else { ProgressView() }
        }
        .navigationTitle("Issue #\(number)")
        .task(id: revision) {
            error = nil
            do { let item = try await bridge.githubIssue(host: host, project: project, number: number, upstream: upstream)
                try Task.checkCancellation(); issue = item
            } catch where !Task.isCancelled { self.error = error.localizedDescription }
            catch {}
        }
        .sheet(isPresented: Binding(get: { composer != nil }, set: { if !$0 { composer = nil } })) {
            if let composer { NewConversationView(store: composer, onCreated: { _ in }, onClose: { self.composer = nil }) }
        }
    }
}

struct GithubPullSheet: View {
    let bridge: BridgeClient
    let host: String
    let project: String
    let checkout: String
    let fix: (String) -> Void
    @State private var pull: GithubPull?
    @State private var loading = true
    @State private var error: String?
    @State private var revision = 0

    var body: some View {
        NavigationStack {
            List {
                if loading { ProgressView() }
                else if let error { Text(error) }
                else if let pull {
                    Text(pull.title).font(.headline)
                    Text([pull.state, pull.checks].filter { !$0.isEmpty }.joined(separator: " · "))
                    if let url = pull.url { Link("在 GitHub 打开", destination: url) }
                    if !pull.failures.isEmpty {
                        Section("失败的检查") {
                            ForEach(Array(pull.failures.enumerated()), id: \.offset) { Text($0.element) }
                            Button("让当前 Agent 修复") { fix("请修复 \(pull.title) 的失败检查。\n\(pull.url?.absoluteString ?? "")\n" + pull.failures.joined(separator: "\n")) }
                        }
                    }
                } else { Text("当前分支没有关联的 PR") }
            }
            .navigationTitle("当前分支的 PR").navigationBarTitleDisplayMode(.inline)
            .toolbar { Button("刷新", systemImage: "arrow.clockwise") { revision += 1 }.disabled(loading) }
            .task(id: revision) {
                loading = true; error = nil
                defer { if !Task.isCancelled { loading = false } }
                do { let result = try await bridge.githubPull(host: host, project: project, checkout: checkout)
                    try Task.checkCancellation(); pull = result
                } catch where !Task.isCancelled { self.error = error.localizedDescription }
                catch {}
            }
        }
    }
}
