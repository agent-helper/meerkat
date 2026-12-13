import MeerkatKit
import SwiftUI

/// One-line summary of the file edits and commands between two messages; opens the full activity.
struct ToolActivityRow: View {
    let activity: ToolActivity
    let workspace: String
    var subagents: SubagentSnapshot? = nil
    /// How far the Host's clock is ahead of this one, for running tasks' clocks.
    var hostOffset: () -> TimeInterval? = { nil }
    @State private var showing = false
    /// Captured on open: a refresh can shift indices or replace this row's activity while the sheet is up.
    @State private var shown: ToolActivity?

    var body: some View {
        Button { shown = activity; showing = true } label: {
            HStack(spacing: 8) {
                Image(systemName: "list.bullet").accessibilityHidden(true)
                Text(activity.summary).lineLimit(2)
                if activity.hasFiles { ToolActivityTotals(added: activity.added, removed: activity.removed) }
                Spacer(minLength: 4)
                Image(systemName: "chevron.right").font(.caption.weight(.semibold)).accessibilityHidden(true)
            }
            .font(.footnote).foregroundStyle(.secondary)
            .frame(maxWidth: .infinity, alignment: .leading)
            .modifier(MinimumActionTarget())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("工具活动：\(activity.summary)")
        .sheet(isPresented: $showing) {
            ToolActivitySheet(activity: (shown ?? activity).replacingSubagents(from: subagents), workspace: workspace,
                              hostOffset: hostOffset)
                .presentationDetents([.medium, .large])
                // Opaque, as every half-height sheet: a glass one flexes and lights up under a drag.
                .presentationBackground(InterfaceStyle.readingBackground)
        }
    }
}

private extension ToolActivity {
    var hasFiles: Bool { steps.contains { if case .file = $0 { true } else { false } } }
}

private struct ToolActivityTotals: View {
    let added: Int
    let removed: Int

    var body: some View {
        HStack(spacing: 6) {
            Text("+\(added)").foregroundStyle(InterfaceStyle.success)
            Text("\u{2212}\(removed)").foregroundStyle(InterfaceStyle.failure)
        }
        .monospacedDigit()
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("新增 \(added) 行，删除 \(removed) 行")
    }
}

private struct ToolActivitySheet: View {
    let activity: ToolActivity
    let workspace: String
    let hostOffset: () -> TimeInterval?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(spacing: 0) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(activity.summary).font(.headline)
                    if activity.hasFiles { ToolActivityTotals(added: activity.added, removed: activity.removed).font(.subheadline) }
                }
                Spacer(minLength: 8)
                Button { dismiss() } label: {
                    Image(systemName: "xmark").font(.body.weight(.semibold)).modifier(MinimumActionTarget())
                }
                .buttonStyle(.plain).foregroundStyle(.secondary)
                .accessibilityLabel("关闭")
            }
            .padding(.leading, InterfaceStyle.Spacing.inset).padding(.trailing, 4).padding(.top, 8)
            ScrollView {
                LazyVStack(alignment: .leading, spacing: InterfaceStyle.Spacing.medium) {
                    ForEach(Array(activity.steps.enumerated()), id: \.offset) { _, step in
                        switch step {
                        case let .file(change): ToolActivityFileCard(change: change, workspace: workspace)
                        case let .command(command): ToolActivityCommandRow(command: command)
                        case let .subagent(agent): SubagentTaskCard(agent: agent, hostOffset: hostOffset)
                        // A step this build has no card for: the Host's summary of it.
                        case let .other(summary):
                            Text(verbatim: summary).font(.caption).foregroundStyle(.secondary)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                    }
                }
                .padding(InterfaceStyle.Spacing.inset)
            }
        }
    }
}

private struct ToolActivityFileCard: View {
    let change: ToolActivity.FileChange
    let workspace: String
    @State private var expanded = false
    private static let foldAt = 80

    private enum Item: Identifiable {
        case separator(id: Int, text: String)
        case row(id: Int, ToolActivity.DiffRow)
        var id: Int { switch self { case let .separator(id, _), let .row(id, _): id } }
    }

    private var title: String {
        let location = change.location(workspace: workspace)
        var title = location.name
        if let from = change.from, from != change.path {
            title = "\((from as NSString).lastPathComponent) → \(location.name)"
        }
        return change.change == .delete ? "\(title) 已删除" : title
    }

    private var items: [Item] {
        var items: [Item] = [], shown = 0, id = 0
        let limit = expanded ? Int.max : Self.foldAt
        for hunk in change.hunks where shown < limit {
            if change.hunks.count > 1 {
                let last = hunk.rows.last { $0.kind != .removed }?.number ?? hunk.newStart
                items.append(.separator(id: id, text: "第 \(hunk.newStart)-\(last) 行")); id += 1
            }
            for row in hunk.rows where shown < limit {
                items.append(.row(id: id, row)); id += 1; shown += 1
            }
        }
        return items
    }

    var body: some View {
        let directory = change.location(workspace: workspace).directory
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 2) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(verbatim: title).font(.subheadline.weight(.semibold)).fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 8)
                    ToolActivityTotals(added: change.added, removed: change.removed).font(.caption)
                }
                if !directory.isEmpty {
                    Text(verbatim: directory).font(.caption).foregroundStyle(.secondary)
                        .lineLimit(2).truncationMode(.middle)
                }
            }
            .padding(.horizontal, InterfaceStyle.Spacing.medium).padding(.vertical, 10)
            if change.change == .delete {
                Divider()
                Text("已删除整个文件（\(change.removed) 行）")
                    .font(.footnote).foregroundStyle(.secondary)
                    .padding(InterfaceStyle.Spacing.medium)
            } else if !change.hunks.isEmpty {
                Divider()
                diff
            }
            if change.truncated {
                Divider()
                Text("内容过长，仅显示前 2000 行")
                    .font(.caption).foregroundStyle(.secondary)
                    .padding(.horizontal, InterfaceStyle.Spacing.medium).padding(.vertical, 8)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(InterfaceStyle.contentSurface, in: RoundedRectangle(cornerRadius: InterfaceStyle.Radius.tool))
        .clipShape(RoundedRectangle(cornerRadius: InterfaceStyle.Radius.tool))
        .overlay(RoundedRectangle(cornerRadius: InterfaceStyle.Radius.tool).strokeBorder(.primary.opacity(0.08)))
    }

    @ViewBuilder private var diff: some View {
        let gutter = String(max(change.hunks.flatMap(\.rows).map(\.number).max() ?? 0, 1)).count
        let total = change.lineCount
        LazyVStack(alignment: .leading, spacing: 0) {
            ForEach(items) { item in
                switch item {
                case let .separator(_, text):
                    Text(text).font(.caption).foregroundStyle(.secondary)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, InterfaceStyle.Spacing.medium).padding(.vertical, 4)
                case let .row(_, row):
                    ToolActivityDiffRow(row: row, language: change.language, gutter: gutter)
                }
            }
        }
        if !expanded, total > Self.foldAt {
            Divider()
            Button { expanded = true } label: {
                Text("展开全部 \(total) 行")
                    .font(.caption.weight(.medium))
                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                    .padding(.horizontal, InterfaceStyle.Spacing.medium).contentShape(Rectangle())
            }
            .buttonStyle(.borderless).foregroundStyle(.secondary)
        }
    }
}

private struct ToolActivityDiffRow: View {
    let row: ToolActivity.DiffRow
    let language: String
    let gutter: Int

    var body: some View {
        HStack(alignment: .top, spacing: 8) {
            // The hidden zeros reserve the width; the number sits on the first visual line only.
            Text(String(repeating: "0", count: gutter)).hidden()
                .overlay(alignment: .topTrailing) { Text(verbatim: String(row.number)).foregroundStyle(.secondary) }
            Text(verbatim: mark).foregroundStyle(.secondary)
            Text(highlighted).fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .font(.system(.callout, design: .monospaced))
        .padding(.horizontal, InterfaceStyle.Spacing.medium).padding(.vertical, 2)
        .background(background)
        .textSelection(.enabled)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(label)第 \(row.number) 行：\(row.text)")
    }

    private var mark: String {
        switch row.kind {
        case .added: "+"
        case .removed: "\u{2212}"
        case .context: " "
        }
    }

    private var label: String {
        switch row.kind {
        case .added: "新增，"
        case .removed: "删除，"
        case .context: ""
        }
    }

    private var background: Color {
        switch row.kind {
        case .added: InterfaceStyle.diffAdded
        case .removed: InterfaceStyle.diffRemoved
        case .context: .clear
        }
    }

    private var highlighted: AttributedString {
        var result = AttributedString()
        for token in CodeSyntax.tokens(row.text, language: language) {
            var part = AttributedString(token.text)
            part.foregroundColor = SyntaxTheme.color(token.kind)
            result.append(part)
        }
        return result.characters.isEmpty ? AttributedString(" ") : result
    }
}

private struct ToolActivityCommandRow: View {
    let command: ToolActivity.Command
    @State private var expanded = false
    @State private var shownHeight: CGFloat = 0
    @State private var fullHeight: CGFloat = 0
    private static let foldAt = 4

    var body: some View {
        let long = fullHeight > shownHeight + 1
        VStack(alignment: .leading, spacing: 4) {
            if let description = command.description, !description.isEmpty {
                Text(verbatim: description).font(.caption).foregroundStyle(.secondary)
            }
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(verbatim: command.command).font(.caption.monospaced())
                    .lineLimit(expanded ? nil : Self.foldAt)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { shownHeight = $0 }
                    .background {
                        Text(verbatim: command.command).font(.caption.monospaced())
                            .fixedSize(horizontal: false, vertical: true).hidden()
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { fullHeight = $0 }
                    }
                if command.failed {
                    Text("失败").font(.caption.weight(.medium)).foregroundStyle(InterfaceStyle.failure)
                }
            }
            if long, !expanded {
                Button { expanded = true } label: {
                    Text("展开").font(.caption.weight(.medium))
                        .frame(minHeight: 44, alignment: .leading).contentShape(Rectangle())
                }
                .buttonStyle(.borderless).foregroundStyle(.secondary)
            }
        }
        .padding(InterfaceStyle.Spacing.medium)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(InterfaceStyle.contentSurface, in: RoundedRectangle(cornerRadius: InterfaceStyle.Radius.tool))
        .contextMenu {
            Button("复制", systemImage: "doc.on.doc") { UIPasteboard.general.string = command.command }
        }
    }
}


/// A stable entry beside the composer; task state updates do not move the transcript.
struct SubagentTasksButton: View {
    let snapshot: SubagentSnapshot
    var offline = false
    /// How far the Host's clock is ahead of this one; the running tasks' clock needs it.
    var hostOffset: () -> TimeInterval? = { nil }
    @State private var showing = false

    var body: some View {
        if snapshot.total > 0 {
            Button { showing = true } label: {
                HStack(spacing: 8) {
                    Image(systemName: "diamond").accessibilityHidden(true)
                    if snapshot.running.isEmpty || offline {
                        Text("\(snapshot.total) 个智能体任务")
                    } else {
                        // From the start of the longest-running one, as desktop's status line.
                        HostClock(since: snapshot.runningSince, hostOffset: hostOffset) { elapsed in
                            HStack(spacing: 0) {
                                Text("\(snapshot.running.count) 个正在运行的任务")
                                if let elapsed { Text(" · " + ActivityClock.text(elapsed)).monospacedDigit() }
                            }
                        }
                    }
                    Spacer(minLength: 4)
                    Image(systemName: "chevron.right").font(.caption.weight(.semibold)).accessibilityHidden(true)
                }
                .font(.footnote).foregroundStyle(.secondary)
                .frame(maxWidth: 820, minHeight: 44, alignment: .leading)
                .frame(maxWidth: .infinity)
                .padding(.horizontal, InterfaceStyle.Spacing.inset)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityHint("打开后台任务列表")
            .sheet(isPresented: $showing) {
                SubagentTasksSheet(snapshot: snapshot, offline: offline, hostOffset: hostOffset)
                    .presentationDetents([.medium, .large])
                    .presentationDragIndicator(.visible)
                    // Opaque, as every half-height sheet: a glass one flexes and lights up under a drag.
                    .presentationBackground(InterfaceStyle.readingBackground)
            }
        }
    }
}

private struct SubagentTasksSheet: View {
    let snapshot: SubagentSnapshot
    let offline: Bool
    let hostOffset: () -> TimeInterval?
    @Environment(\.dismiss) private var dismiss
    @State private var showRunning = true
    @State private var showFinished = true
    @State private var showUnknown = true

    var body: some View {
        NavigationStack {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: InterfaceStyle.Spacing.medium) {
                    if offline {
                        Label("连接已断开，显示最后记录", systemImage: "wifi.slash")
                            .font(.footnote).foregroundStyle(.secondary)
                    }
                    Text("任务状态以主机最近一次记录为准")
                        .font(.caption).foregroundStyle(.secondary)
                    if !snapshot.running.isEmpty {
                        DisclosureGroup(isExpanded: $showRunning) {
                            cards(snapshot.running)
                        } label: { Text("运行中 \(snapshot.running.count)").font(.subheadline) }
                    }
                    if !snapshot.finished.isEmpty {
                        DisclosureGroup(isExpanded: $showFinished) {
                            cards(snapshot.finished)
                        } label: { Text("已结束 \(snapshot.finished.count)").font(.subheadline) }
                    }
                    if !snapshot.unknown.isEmpty {
                        DisclosureGroup(isExpanded: $showUnknown) {
                            cards(snapshot.unknown)
                        } label: { Text("状态未知 \(snapshot.unknown.count)").font(.subheadline) }
                    }
                    if snapshot.truncated {
                        Text("共 \(snapshot.total) 个任务，当前显示 \(snapshot.items.count) 个")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                }
                .padding(InterfaceStyle.Spacing.inset)
            }
            .navigationTitle("后台任务").navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("完成") { dismiss() } }
            }
        }
        .tint(.primary)
    }

    private func cards(_ agents: [SubagentRun]) -> some View {
        LazyVStack(alignment: .leading, spacing: InterfaceStyle.Spacing.medium) {
            // Offline, the last record can't say a task still runs, nor for how long.
            ForEach(agents) { agent in SubagentTaskCard(agent: agent, hostOffset: offline ? { nil } : hostOffset) }
        }
        .padding(.top, 8)
    }
}

private struct SubagentTaskCard: View {
    let agent: SubagentRun
    let hostOffset: () -> TimeInterval?

    private var icon: String {
        switch agent.status {
        case .running: "diamond"
        case .completed: "checkmark.circle"
        case .failed: "exclamationmark.circle"
        case .stopped: "stop.circle"
        case .unknown: "questionmark.circle"
        }
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Image(systemName: icon).foregroundStyle(agent.status == .failed ? InterfaceStyle.failure : .secondary)
                    .accessibilityHidden(true)
                Text(agent.title).font(.body).fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            HStack(spacing: 10) {
                Text("智能体")
                Text(agent.statusText)
                if agent.status == .running {
                    HostClock(since: agent.startDate, hostOffset: hostOffset) { elapsed in
                        if let elapsed { Text(ActivityClock.text(elapsed)).monospacedDigit() }
                    }
                } else if let duration = agent.durationText {
                    Text(duration).monospacedDigit()
                }
            }
            .font(.caption).foregroundStyle(.secondary)
            if agent.totalTokens != nil || agent.toolCount != nil {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 12) { usage }
                    VStack(alignment: .leading, spacing: 4) { usage }
                }
                .font(.caption).foregroundStyle(.secondary)
            }
            if let summary = agent.summary, !summary.isEmpty {
                DisclosureGroup("结果摘要") {
                    Text(summary).font(.subheadline).textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading).padding(.top, 4)
                }
                .font(.caption).foregroundStyle(.secondary)
            }
        }
        .padding(InterfaceStyle.Spacing.medium)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(InterfaceStyle.contentSurface, in: RoundedRectangle(cornerRadius: InterfaceStyle.Radius.tool))
        .overlay(RoundedRectangle(cornerRadius: InterfaceStyle.Radius.tool).strokeBorder(.primary.opacity(0.08)))
    }
    @ViewBuilder private var usage: some View {
        if let tokens = agent.totalTokens { Text("\(tokens.formatted()) tokens") }
        if let tools = agent.toolCount { Text("\(tools.formatted()) 次工具调用") }
    }
}

/// `content` given the time since `since` on the Host's clock, again each second while the app
/// is in front; nil while either is unknown. A running task's clock, as the status line's.
private struct HostClock<Content: View>: View {
    @Environment(\.scenePhase) private var scenePhase
    let since: Date?
    let hostOffset: () -> TimeInterval?
    @ViewBuilder let content: (TimeInterval?) -> Content

    var body: some View {
        if let since, scenePhase == .active {
            TimelineView(.periodic(from: .now, by: 1)) { context in content(elapsed(since: since, now: context.date)) }
        } else {
            content(since.flatMap { elapsed(since: $0, now: .now) })
        }
    }

    private func elapsed(since: Date, now: Date) -> TimeInterval? {
        hostOffset().map { ActivityClock.elapsed(since: since, now: now, hostOffset: $0) }
    }
}
