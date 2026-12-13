import MeerkatKit
import SwiftUI

/// Live session controls remain unavailable until the Host defines the business protocol.
struct SessionsUnavailableView: View {
    let hostName: String
    let onDemo: () -> Void

    var body: some View {
        ContentUnavailableView {
            Label("已连接 \(hostName)", systemImage: "desktopcomputer")
        } description: {
            Text("配对与连接已就绪。会话控制尚未接入，你可以先体验会话界面。")
        } actions: {
            Button("体验会话 UI", action: onDemo).buttonStyle(.borderedProminent)
                .tint(InterfaceStyle.accent)
        }
    }
}

struct SessionsDemoView: View {
    @Environment(\.dismiss) private var dismiss
    @State private var sessions = ConversationDemo.samples()
    @State private var search = ""

    private var filtered: [ConversationDemo] {
        sessions.filter { search.isEmpty || $0.title.localizedCaseInsensitiveContains(search)
            || $0.agent.localizedCaseInsensitiveContains(search)
            || $0.workspace.localizedCaseInsensitiveContains(search) }
    }

    var body: some View {
        NavigationStack {
            List {
                Section {
                    Label {
                        VStack(alignment: .leading, spacing: 5) {
                            Text("会话界面演示").font(.subheadline.weight(.medium))
                            Text("本地示例，可体验输入、流式回复和审批。")
                                .font(.caption).foregroundStyle(.secondary)
                        }
                    } icon: {
                        Image(systemName: "iphone.gen3").foregroundStyle(.secondary)
                    }.padding(.vertical, 4)
                }
                ForEach(SessionProjectGroup.group(filtered, workspace: { $0.workspace })) { group in
                    Section {
                        ForEach(group.sessions) { session in
                            NavigationLink {
                                ConversationView(session: session)
                            } label: {
                                CompactSessionRow(title: session.title, agent: session.agent,
                                    isRunning: session.running && !session.pendingApproval,
                                    waitingForInput: session.pendingApproval)
                            }
                            .listRowInsets(EdgeInsets(top: 4, leading: 20, bottom: 4, trailing: 16))
                            .listRowSeparator(.hidden)
                        }
                    } header: {
                        SessionProjectHeader(name: HostPath.lastComponent(of: group.id) ?? group.id, workspace: group.id, count: group.sessions.count)
                    }
                }
            }
            .listStyle(.plain)
            .overlay {
                if filtered.isEmpty { ContentUnavailableView.search(text: search) }
            }
            .searchable(text: $search, prompt: "搜索项目、会话或 agent")
            .navigationTitle("会话")
            .toolbar {
                ToolbarItem(placement: .topBarLeading) { Button("关闭") { dismiss() } }
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        sessions.insert(ConversationDemo(title: "新的演示会话", agent: "Codex", workspace: "~/Projects/meerkat-ios", empty: true), at: 0)
                    } label: { Image(systemName: "square.and.pencil") }
                    .accessibilityLabel("新建演示会话")
                }
            }
        }
    }
}

/// Keep projects in catalog order and preserve session order within each project.
/// Full paths are the identity so equally named folders remain separate projects.
struct SessionProjectGroup<Session>: Identifiable {
    let id: String
    var sessions: [Session]

    static func group(_ sessions: [Session], workspace: (Session) -> String) -> [Self] {
        var groups: [Self] = []
        var indices: [String: Int] = [:]
        for session in sessions {
            let path = workspace(session)
            if let index = indices[path] {
                groups[index].sessions.append(session)
            } else {
                indices[path] = groups.count
                groups.append(Self(id: path, sessions: [session]))
            }
        }
        return groups
    }
}

struct SessionProjectHeader: View {
    let name: String
    @Environment(\.dynamicTypeSize) private var typeSize
    let workspace: String
    let count: Int
    var repoIcon: UIImage? = nil
    var onCreateSession: (() -> Void)? = nil
    var extraTopPadding: CGFloat = 0
    var extraBottomPadding: CGFloat = 0

    var body: some View {
        Group {
            if let onCreateSession {
                Button(action: onCreateSession) {
                    content
                }
                .buttonStyle(.plain)
                .accessibilityHint("为此项目创建新会话")
            } else {
                content
            }
        }
        .textCase(nil)
    }

    private var content: some View {
        HStack(spacing: 8) {
            VStack(alignment: .leading, spacing: 4) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Label {
                        Text(name)
                    } icon: {
                        if let repoIcon { Image(uiImage: repoIcon).resizable().scaledToFit().frame(width: 20, height: 20) }
                        else { Image(systemName: "folder") }
                    }
                        .font(.headline).foregroundStyle(.primary).lineLimit(typeSize.isAccessibilitySize ? nil : 2)
                    Text("\(count)").font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                }
                Text(workspace).font(.caption).foregroundStyle(.secondary)
                    .lineLimit(typeSize.isAccessibilitySize ? nil : 1).truncationMode(.middle)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if onCreateSession != nil {
                Image(systemName: "chevron.right")
                    .font(.caption.weight(.semibold)).foregroundStyle(.tertiary)
                    .accessibilityHidden(true)
            }
        }
        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
        .padding(.top, 4 + extraTopPadding)
        .padding(.bottom, 4 + extraBottomPadding)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }
}

struct CompactSessionRow: View {
    @Environment(\.dynamicTypeSize) private var typeSize
    let title: String
    let agent: String
    var isRunning = false
    var waitingForInput = false

    var body: some View {
        HStack(spacing: 10) {
            if !typeSize.isAccessibilitySize {
                agentIcon
                    .frame(width: 32, height: 32)
                    .background(InterfaceStyle.contentSurface, in: RoundedRectangle(cornerRadius: 10))
                    .accessibilityHidden(true)
            }
            information
        }
        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
        .accessibilityElement(children: .combine)
    }

    private var information: some View {
        HStack(alignment: .center, spacing: 8) {
            Text(title).font(.body.weight(.medium)).foregroundStyle(.primary)
                .lineLimit(1)
                .truncationMode(.tail)
                .frame(maxWidth: .infinity, alignment: .leading)
            metadata
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder private var agentIcon: some View {
        if let asset = AgentMark.asset(agent) {
            Image(asset).resizable().scaledToFit().padding(6)
        } else {
            Image(systemName: "sparkle")
                .font(.body)
                .foregroundStyle(.secondary)
        }
    }

    @ViewBuilder private var metadata: some View {
        if waitingForInput {
            Text("等待输入")
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize()
        } else if isRunning {
            ProgressView()
                .progressViewStyle(.circular)
                .controlSize(.mini)
                .frame(width: 12, height: 12)
                .accessibilityLabel("执行中")
        }
    }
}

/// An Agent's mark: transparent artwork that sits directly on any surface.
enum AgentMark {
    /// The asset for an Agent id or label; nil for an Agent without a mark.
    static func asset(_ agent: String) -> String? {
        switch agent.lowercased() {
        case "codex": "CodexAgent"
        case "antigravity", "agy": "AntigravityAgent"
        case "claude code", "claude": "ClaudeCodeAgent"
        default: nil
        }
    }

    /// Menus draw an image at its own size and tint it, so hand them one already sized and in colour.
    static func menuImage(_ agent: String, size: CGFloat) -> UIImage? {
        guard let asset = asset(agent), let image = UIImage(named: asset) else { return nil }
        return UIGraphicsImageRenderer(size: CGSize(width: size, height: size)).image { _ in
            image.draw(in: CGRect(x: 0, y: 0, width: size, height: size))
        }.withRenderingMode(.alwaysOriginal)
    }
}
