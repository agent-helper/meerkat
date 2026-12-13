import MeerkatKit
import SwiftUI

/// A single quiet status line; only confirmed processing receives the turning star, and only
/// a running turn the sweep. Given the Host's start time it also says how long the turn or wait has run,
/// ticking each second.
struct ConversationActivityView: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.scenePhase) private var scenePhase
    let activity: ConversationActivity
    var waitingForApproval = false
    /// When what the line shows began, on the Host's clock.
    var since: Date? = nil
    /// How far the Host's clock is ahead of this one. Read on each tick: it isn't observed,
    /// and comes back with the first reply after a reconnect.
    var hostOffset: () -> TimeInterval? = { nil }

    var body: some View {
        if let since {
            if scenePhase == .active {
                TimelineView(.periodic(from: .now, by: 1)) { context in
                    line(elapsed: elapsed(since: since, now: context.date))
                }
            } else {
                line(elapsed: elapsed(since: since, now: .now))
            }
        } else {
            line(elapsed: nil)
        }
    }

    private func elapsed(since: Date, now: Date) -> TimeInterval? {
        hostOffset().map { ActivityClock.elapsed(since: since, now: now, hostOffset: $0) }
    }

    @ViewBuilder private func line(elapsed: TimeInterval?) -> some View {
        if let title = activity.title(elapsed: elapsed, waitingForApproval: waitingForApproval) {
            HStack(spacing: 0) {
                if activity == .running || activity == .background {
                    ThinkingStar(turning: !reduceMotion && scenePhase == .active).padding(.trailing, 6)
                }
                Text(title).overlay { sweep(title) }
                if let elapsed {
                    Text(" · " + ActivityClock.text(elapsed)).monospacedDigit()
                }
            }
            .font(.footnote)
            .foregroundStyle(.secondary)
            .accessibilityElement(children: .combine)
        }
    }

    /// Over the words only, not the duration.
    @ViewBuilder private func sweep(_ title: String) -> some View {
        if activity == .running && !reduceMotion && scenePhase == .active {
            GeometryReader { geometry in
                TimelineView(.animation(minimumInterval: 1.0 / 30)) { context in
                    let phase = context.date.timeIntervalSinceReferenceDate
                        .truncatingRemainder(dividingBy: 2.4) / 2.4
                    LinearGradient(colors: [.clear, .primary, .clear],
                                   startPoint: .leading, endPoint: .trailing)
                        .frame(width: geometry.size.width * 0.7)
                        .offset(x: geometry.size.width * (phase * 2.4 - 0.7))
                }
            }
            .mask(Text(title).font(.footnote))
            .accessibilityHidden(true)
            .allowsHitTesting(false)
        }
    }
}

/// The task list the Agent keeps, under the last message and above the status line: a row a
/// step, done ones faded, as on desktop. Nothing to tap; each reply replaces it.
struct AgentPlanCard: View {
    let plan: AgentPlan

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Array(plan.steps.enumerated()), id: \.offset) { _, step in
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Image(systemName: Self.icon(step.status))
                        .foregroundStyle(step.status == .inProgress ? Color.primary : Color.secondary)
                    Text(verbatim: step.text)
                        .fontWeight(step.status == .inProgress ? .medium : nil)
                        .foregroundStyle(step.status == .completed ? Color.secondary : Color.primary)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel("\(step.statusText)：\(step.text)")
            }
        }
        .font(.subheadline)
        .padding(.horizontal, InterfaceStyle.Spacing.inset).padding(.vertical, InterfaceStyle.Spacing.medium)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(InterfaceStyle.contentSurface, in: RoundedRectangle(cornerRadius: InterfaceStyle.Radius.tool))
        .overlay(RoundedRectangle(cornerRadius: InterfaceStyle.Radius.tool).strokeBorder(.primary.opacity(0.08)))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("任务列表")
    }

    private static func icon(_ status: AgentPlan.Step.Status) -> String {
        switch status {
        case .completed: "checkmark.circle.fill"
        case .inProgress: "ellipsis.circle"
        case .pending: "circle.dashed"
        }
    }
}

/// Claude Code's terminal spinner, there and back, in front of a running turn's words; one
/// pass takes as long as the sweep. Holds still under Reduce Motion and in the background.
private struct ThinkingStar: View {
    let turning: Bool
    /// Wide enough for the widest frame, so the words don't shift as it turns.
    @ScaledMetric(relativeTo: .footnote) private var width: CGFloat = 17
    /// VS15 keeps each a glyph rather than an emoji.
    private static let frames = ["·", "✢", "✳", "✶", "✻", "✽", "✻", "✶", "✳", "✢"].map { $0 + "\u{FE0E}" }
    private static let interval = 0.24

    var body: some View {
        TimelineView(.animation(minimumInterval: Self.interval, paused: !turning)) { context in
            let step = Int(context.date.timeIntervalSinceReferenceDate / Self.interval)
            Text(Self.frames[turning ? step % Self.frames.count : 4])
        }
        .frame(width: width)
        .accessibilityHidden(true)
    }
}
