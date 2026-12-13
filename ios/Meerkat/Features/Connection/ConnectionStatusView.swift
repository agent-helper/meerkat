import MeerkatKit
import SwiftUI

struct ConnectionManagerView: View {
    @Environment(\.colorScheme) private var colorScheme
    let phase: ConnectionPhase
    let hosts: [PairingRecord]
    let activeID: String?
    var managedRelayReady: Bool? = nil
    var onCancel: () -> Void = {}
    var onAddHost: () -> Void = {}
    var onSwitch: (String) -> Void = { _ in }
    var onForget: (String) throws -> Void = { _ in }
    /// Saves the alias for this Host ID. A blank alias clears it.
    var onRename: (String, String) throws -> Void = { _, _ in }

    /// Each Agent's plan usage on the connected computer, asked for while connected and shown.
    var usage: AccountUsage? = nil
    var github: BridgeClient? = nil
    @State private var forgetting: PairingRecord?
    @State private var forgetFailed = false
    @State private var renaming: PairingRecord?
    @State private var connectionDetailsID: String?

    var body: some View {
        List {
            Section("已配对主机") {
                if hosts.isEmpty {
                    Text("还没有已配对的主机")
                        .foregroundStyle(.secondary)
                }
                ForEach(hosts, id: \.id) { host in
                    let isActive = host.id == activeID
                    HStack(spacing: 4) {
                        // Enabled even for the current computer, which tapping leaves as is:
                        // disabled, its row looked unavailable.
                        Button { if !isActive { onSwitch(host.id) } } label: {
                            HStack(spacing: 12) {
                                Image(systemName: "desktopcomputer")
                                    .foregroundStyle(.secondary)
                                    .frame(width: 28)
                                VStack(alignment: .leading, spacing: 4) {
                                    Text(host.displayName)
                                        .fontWeight(isActive ? .semibold : .regular)
                                        .foregroundStyle(.primary)
                                    Text(host.subtitle)
                                        .font(.caption).foregroundStyle(.secondary)
                                }
                                Spacer()
                            }
                            .frame(minHeight: 44)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .disabled(isPairing)
                        .accessibilityValue(isActive ? "当前主机，\(ConnectionIndicator(phase).title)" : "未选择")
                        .accessibilityAddTraits(isActive ? .isSelected : [])
                        .accessibilityAction(named: "备注") { renaming = host }
                        Button { connectionDetailsID = host.id } label: {
                            Image(systemName: "info.circle")
                                .foregroundStyle(.secondary)
                                .frame(width: 44, height: 44)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.borderless)
                        .accessibilityLabel("查看「\(host.displayName)」的连接详情")
                    }
                    .listRowBackground(
                        Color(uiColor: .secondarySystemGroupedBackground)
                            .overlay {
                                if isActive {
                                    Color.primary.opacity(colorScheme == .dark ? 0.12 : 0.08)
                                }
                            }
                    )
                    .contextMenu {
                        Button { renaming = host } label: { Label("备注", systemImage: "pencil") }
                    }
                    .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                        // The swipe opens confirmation; a destructive role would animate
                        // the row away before the user confirms removal.
                        Button("移除") { forgetting = host }
                            .tint(.red)
                            .disabled(isPairing)
                        Button("备注") { renaming = host }.tint(InterfaceStyle.accent)
                    }
                }
                Button(action: onAddHost) {
                    Label("添加另一台主机", systemImage: "qrcode.viewfinder")
                }
                .disabled(isPairing)
            }

            Section("当前连接") {
                LabeledContent("状态") {
                    ConnectionStatusLabel(indicator: ConnectionIndicator(phase))
                }
                if case .connected = phase, managedRelayReady == false {
                    LabeledContent("远程接入", value: "待就绪")
                }
                if case let .disconnected(_, reason) = phase {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(reason.title).font(.subheadline.weight(.medium))
                        Text(reason.detail).font(.footnote).foregroundStyle(.secondary)
                    }
                    .padding(.vertical, 2)
                }
                if isPairing {
                    Button("取消配对", action: onCancel)
                }
                if activeID != nil {
                    Button("忘记当前主机", role: .destructive) {
                        forgetting = hosts.first { $0.id == activeID }
                    }
                    .disabled(isPairing)
                }
            }

            if let github, let host = usageHost, let budget = github.githubBudgetState(host: host) {
                GithubBudgetSection(bridge: github, host: host, budget: budget)
            }
            if let usage, usageHost != nil {
                AccountUsageSection(usage: usage)
            }
        }
        .listStyle(.insetGrouped)
        .navigationDestination(item: $connectionDetailsID) { id in
            HostConnectionDetailsView(hostID: id)
        }
        // Asked when shown and connected, again for another computer; it stops on leaving.
        .task(id: usageHost) {
            guard let usage else { return }
            usage.clear()
            guard usageHost != nil else { return }
            await usage.follow()
        }
        .refreshable {
            if let github, let host = usageHost { await github.refreshGithubBudget(host: host, force: true) }
            if let usage, usageHost != nil { await usage.follow(refresh: true) }
        }
        .hostAliasAlert(for: $renaming, onSave: onRename)
        .confirmationDialog("移除主机？", isPresented: Binding(
            get: { forgetting != nil }, set: { if !$0 { forgetting = nil } }),
            titleVisibility: .visible, presenting: forgetting) { host in
            Button("移除", role: .destructive) {
                do { try onForget(host.id) } catch { forgetFailed = true }
                forgetting = nil
            }
            Button("取消", role: .cancel) { forgetting = nil }
        } message: { host in
            Text("手机将删除「\(host.displayName)」的配对信息。其他已保存的主机仍可使用。")
        }
        .alert("未能移除主机", isPresented: $forgetFailed) {
            Button("好", role: .cancel) {}
        } message: {
            Text("配对信息未能保存，请重试。")
        }
    }

    private var isPairing: Bool {
        if case .pairing = phase { return true }
        return false
    }

    /// The computer whose usage shows: the current one, while connected.
    private var usageHost: String? {
        if case .connected = phase { return activeID }
        return nil
    }

}

private struct HostConnectionDetailsView: View {
    @Environment(ConnectionController.self) private var connection
    @State private var editingRoutes = false
    let hostID: String

    private var host: PairingRecord? {
        connection.savedHosts.first { $0.id == hostID }
    }

    var body: some View {
        List {
            if let host {
                Section("主机") {
                    Text(host.displayName)
                }

                if connection.activeHostID == hostID, case .connected = connection.phase {
                    Section("当前连接路径") {
                        switch connection.currentRoute {
                        case let .direct(address):
                            LabeledContent("直连") { Text(address).textSelection(.enabled) }
                        case let .relay(relay):
                            LabeledContent("中继") { Text(relay).textSelection(.enabled) }
                        case .unknown:
                            Text("路由未知").foregroundStyle(.secondary)
                        }
                    }
                }

                Section("已保存的直连地址") {
                    if host.peer.addresses.isEmpty {
                        Text("无").foregroundStyle(.secondary)
                    }
                    ForEach(host.peer.addresses, id: \.self) { address in
                        VStack(alignment: .leading, spacing: 4) {
                            Text(address.host)
                            Text("UDP 端口 \(String(address.port))")
                                .font(.subheadline)
                                .foregroundStyle(.secondary)
                        }
                        .textSelection(.enabled)
                    }
                }

                Section("已保存的中继地址") {
                    if host.peer.relays.isEmpty {
                        Text("无").foregroundStyle(.secondary)
                    }
                    ForEach(host.peer.relays, id: \.self) { relay in
                        Text(relay).textSelection(.enabled)
                    }
                }
            } else {
                Text("主机已移除").foregroundStyle(.secondary)
            }
        }
        .listStyle(.insetGrouped)
        .navigationTitle("连接详情")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if host != nil {
                ToolbarItem(placement: .topBarTrailing) {
                    Button("编辑") { editingRoutes = true }
                        .accessibilityLabel("编辑连接地址")
                }
            }
        }
        .sheet(isPresented: $editingRoutes) {
            if let host { EditHostRoutesView(host: host) }
        }
    }
}

private struct EditHostRoutesView: View {
    @Environment(ConnectionController.self) private var connection
    @Environment(\.dismiss) private var dismiss
    @State private var direct: String
    @State private var relays: String
    @State private var saveError: String?
    let hostID: String

    init(host: PairingRecord) {
        hostID = host.id
        _direct = State(initialValue: host.peer.addresses.map { address in
            let host = address.host.contains(":") ? "[\(address.host)]" : address.host
            return "\(host):\(address.port)"
        }.joined(separator: "\n"))
        _relays = State(initialValue: host.peer.relays.joined(separator: "\n"))
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextField("192.168.50.20:47616", text: $direct, axis: .vertical)
                        .accessibilityLabel("直连地址")
                } header: {
                    Text("直连地址")
                } footer: {
                    Text("每行一个 IP 或主机名，须带 UDP 端口。IPv6 地址用方括号括起。")
                }
                Section {
                    TextField("https://relay.example/", text: $relays, axis: .vertical)
                        .accessibilityLabel("中继地址")
                } header: {
                    Text("中继地址")
                } footer: {
                    Text("每行一个 HTTPS 地址。至少保留一个直连或中继地址。")
                }
                if let saveError {
                    Text(saveError).foregroundStyle(InterfaceStyle.failure)
                }
            }
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
            .navigationTitle("编辑连接地址")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("取消") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("保存", action: save)
                }
            }
        }
    }

    private func save() {
        do {
            try connection.updateHostRoutes(id: hostID, direct: direct, relays: relays)
            dismiss()
        } catch is PairingLinkError {
            saveError = "请检查地址格式、UDP 端口和重复项。最多可保存 8 个直连地址和 4 个中继地址。"
        } catch {
            saveError = "未能保存连接地址，请重试。"
        }
    }
}

extension PairingRecord {
    /// The line under a paired computer's name: its own name when an alias is shown, then
    /// how the phone last reached it — the one address it used, or the relay.
    var subtitle: String {
        let route = switch lastRoute {
        case let .direct(address)?: address
        case let .relay(host)?: "经中继 \(host)"
        case .unknown?, nil: "路由未知"
        }
        return alias == nil ? route : "\(hostName) · \(route)"
    }
}

/// The visible way to name a paired computer, at the end of its row; long press
/// (and swipe in the list) offer the same.
struct HostAliasButton: View {
    let host: PairingRecord
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: "pencil")
                .font(.body)
                .foregroundStyle(.secondary)
                .frame(width: 44, height: 44)
                .contentShape(Rectangle())
        }
        .buttonStyle(.borderless)
        .accessibilityLabel("备注「\(host.displayName)」")
    }
}

extension View {
    /// Names `host` on this phone while it is set: an alert with the alias field.
    func hostAliasAlert(for host: Binding<PairingRecord?>,
                        onSave: @escaping (String, String) throws -> Void) -> some View {
        modifier(HostAliasAlert(host: host, onSave: onSave))
    }
}

/// The alias of a paired computer, saved only on this phone and never sent to it.
private struct HostAliasAlert: ViewModifier {
    @Binding var host: PairingRecord?
    let onSave: (String, String) throws -> Void
    @State private var draft = ""
    @State private var saveFailed = false

    func body(content: Content) -> some View {
        content
            .onChange(of: host?.id) { _, _ in draft = host?.alias ?? "" }
            .alert("备注", isPresented: Binding(get: { host != nil }, set: { if !$0 { host = nil } }),
                   presenting: host) { host in
                TextField(host.hostName, text: $draft)
                Button("保存") {
                    do { try onSave(host.id, draft) } catch { saveFailed = true }
                }
                Button("取消", role: .cancel) {}
            } message: { host in
                Text("留空则显示主机名称「\(host.hostName)」。")
            }
            .alert("备注未能保存", isPresented: $saveFailed) {
                Button("好", role: .cancel) {}
            }
    }
}

/// The connection at a glance, the same in the sidebar, settings and the
/// connection sheet. A word always goes with the dot.
enum ConnectionIndicator: Equatable {
    case connected, connecting, offline, needsAction, unpaired

    init(_ phase: ConnectionPhase) {
        switch phase {
        case .connected, .resuming: self = .connected
        case .connecting, .pairing: self = .connecting
        case let .disconnected(_, reason): self = reason.needsUserAction ? .needsAction : .offline
        case .unpaired: self = .unpaired
        }
    }

    var title: String {
        switch self {
        case .connected: "已连接"
        case .connecting: "正在连接"
        case .offline: "离线"
        case .needsAction: "需要处理"
        case .unpaired: "未配对"
        }
    }
}

struct ConnectionStatusLabel: View {
    let indicator: ConnectionIndicator

    var body: some View {
        HStack(spacing: 6) {
            ConnectionDot(indicator: indicator)
            Text(indicator.title)
        }
        .foregroundStyle(.secondary)
        .accessibilityElement(children: .combine)
    }
}

/// Green when connected, amber when the user has to act, a hollow ring while
/// offline; connecting pulses unless Reduce Motion is on.
struct ConnectionDot: View {
    let indicator: ConnectionIndicator
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @ScaledMetric(relativeTo: .caption) private var size: CGFloat = 8

    var body: some View {
        dot
            .frame(width: size, height: size)
            .accessibilityHidden(true)
    }

    @ViewBuilder
    private var dot: some View {
        switch indicator {
        case .connected:
            Circle().fill(InterfaceStyle.success)
        case .needsAction:
            Circle().fill(InterfaceStyle.warning)
        case .offline, .unpaired:
            Circle().strokeBorder(Color.secondary, lineWidth: 1.5)
        case .connecting:
            if reduceMotion {
                Circle().fill(Color.secondary)
            } else {
                Circle().fill(Color.secondary)
                    .phaseAnimator([1, 0.3]) { dot, opacity in dot.opacity(opacity) } animation: { _ in .easeInOut(duration: 0.8) }
            }
        }
    }
}

extension DisconnectReason {
    var title: String {
        switch self {
        case .hostNotFound: "暂时找不到主机"
        case .remoteDisabled: "远程控制已关闭"
        case .relayUnavailable: "暂时无法通过中继连接"
        case .identityMismatch: "主机身份不匹配"
        case .credentialsMissing: "设备密钥缺失"
        case .credentialsUnavailable: "无法读取设备密钥"
        case .incompatibleHost: "主机需要更新"
        }
    }

    var detail: String {
        switch self {
        case .hostNotFound:
            "请确认主机在线、Meerkat 已开启远程控制，且手机与主机在同一网络。主机上线后会自动连接。"
        case .remoteDisabled:
            "在主机的 Meerkat 设置中重新开启远程控制后，会自动连接。"
        case .relayUnavailable:
            "请检查中继地址、网络连接，以及主机的中继连接和设备授权。配对信息已保留，主机上线后会自动连接。"
        case .credentialsMissing:
            "配对记录已保留。请在主机上生成新的配对码，然后重新扫码。"
        case .credentialsUnavailable:
            "配对记录已保留。请确认手机已解锁，再重新打开 Meerkat 重试。"
        case .incompatibleHost:
            "主机不支持当前连接协议，请更新主机后重试。"
        case .identityMismatch:
            "对方身份与配对记录不一致，连接已停止。请先确认主机身份和网络设置。"
        }
    }
}

/// Each Agent's plan usage on the connected computer: for each window the share used, as a
/// bar and in words, and when it starts over. The computer reads it at most every five
/// minutes unless pulled to refresh; it says when it last did.
private struct AccountUsageSection: View {
    let usage: AccountUsage

    var body: some View {
        Section {
            if usage.agents.isEmpty {
                if let error = usage.error {
                    Text(error).font(.footnote).foregroundStyle(.secondary)
                } else {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text("正在读取…").foregroundStyle(.secondary)
                    }
                }
            }
            ForEach(usage.agents) { agent in
                AgentUsageRow(agent: agent)
            }
        } header: {
            Text("账号用量")
        } footer: {
            Text("由主机上的 Agent 用它自己的登录读取，最多每 5 分钟更新一次；下拉可立即刷新。")
        }
    }
}

private struct AgentUsageRow: View {
    let agent: AgentAccountUsage

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            header
            if agent.isAgentMissing {
                Text("主机未安装此 Agent").font(.footnote).foregroundStyle(.secondary)
            } else if !agent.hasPlanLimits {
                Text("当前登录方式没有套餐额度（例如使用 API key 登录）。")
                    .font(.footnote).foregroundStyle(.secondary)
            } else if agent.windows.isEmpty, agent.state != .failed {
                Text("正在读取…").font(.footnote).foregroundStyle(.secondary)
            }
            ForEach(Array(agent.windows.enumerated()), id: \.offset) { _, window in
                WindowRow(window: window)
            }
            if let error = agent.error, agent.state == .failed, !agent.isAgentMissing {
                Text("读取失败：\(error)").font(.footnote).foregroundStyle(InterfaceStyle.failure)
            }
        }
        .padding(.vertical, 4)
    }

    private var header: some View {
        HStack(spacing: 8) {
            if let asset = AgentMark.asset(agent.provider) {
                Image(asset).resizable().scaledToFit().frame(width: 20, height: 20)
            }
            Text(agent.agentLabel).font(.subheadline.weight(.semibold))
            if let plan = agent.plan {
                Text(plan)
                    .font(.caption.weight(.medium))
                    .padding(.horizontal, 6).padding(.vertical, 1)
                    .background(.quaternary, in: Capsule())
            }
            Spacer(minLength: 8)
            if agent.state == .reading {
                ProgressView().controlSize(.mini).accessibilityLabel("正在读取")
            } else if let updated = agent.updatedText(now: .now) {
                Text(updated).font(.caption).foregroundStyle(.secondary)
            }
        }
        .accessibilityElement(children: .combine)
    }
}

private struct WindowRow: View {
    let window: UsageWindow

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text(window.title).font(.footnote)
                Spacer()
                Text(window.percentText).font(.footnote.monospacedDigit())
                    .foregroundStyle(window.usedPercent >= 80 ? tint : .primary)
            }
            ProgressView(value: min(window.usedPercent, 100), total: 100).tint(tint)
            if let reset = window.resetText(now: .now) {
                Text(reset).font(.caption2).foregroundStyle(.secondary)
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(window.title)
        .accessibilityValue(["已用 \(window.percentText)", window.resetText(now: .now)].compactMap { $0 }.joined(separator: "，"))
    }

    /// The bar's colour: the accent, the warning one from 80%, the failure one at the limit.
    private var tint: Color {
        window.usedPercent >= 100 ? InterfaceStyle.failure
            : window.usedPercent >= 80 ? InterfaceStyle.warning : InterfaceStyle.accent
    }
}

private struct GithubBudgetSection: View {
    let bridge: BridgeClient
    let host: String
    let budget: GithubBudgetState

    var body: some View {
        Section("GitHub API 额度") {
            if let value = budget.value {
                if !value.account.isEmpty { LabeledContent("GitHub 账号", value: "@\(value.account)") }
                ForEach(value.buckets, id: \.name) { bucket in
                    LabeledContent(bucket.name) {
                        VStack(alignment: .trailing, spacing: 4) {
                            Text("\(bucket.remaining) / \(bucket.limit)").monospacedDigit()
                            Text("重置于 \(bucket.reset.formatted(date: .abbreviated, time: .shortened))").font(.caption)
                        }
                    }
                }
                if !value.message.isEmpty { Text(value.message).font(.footnote) }
            }
            if let error = budget.error { Text(error).foregroundStyle(.secondary) }
            if let updated = budget.updated { LabeledContent("更新于", value: updated.formatted(date: .abbreviated, time: .standard)) }
            Button("刷新额度", systemImage: "arrow.clockwise") {
                Task { await bridge.refreshGithubBudget(host: host, force: true) }
            }
            .disabled(budget.loading)
        }
        .task(id: ObjectIdentifier(budget)) {
            await bridge.refreshGithubBudget(host: host)
        }
    }
}
