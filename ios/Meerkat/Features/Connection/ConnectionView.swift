import MeerkatKit
import SwiftUI
import UIKit

struct ConnectionView: View {
    @Environment(ConnectionController.self) private var connection
    @State private var scanning = false
    @State private var showingConnection = false
    /// The quick switch of hosts the sidebar's host card opens.
    @State private var showingHostSwitcher = false
    @State private var scanAfterConnectionDismisses = false
    @State private var showingDrawer = false
    @State private var drawerDragOffset: CGFloat?
    /// The main panel's menu and search buttons, in window coordinates. The drawer's header lines
    /// up with the menu button while both share a row: in the vertical bar of iPhone Duo they don't.
    @State private var menuButtonMidY: CGFloat?
    @State private var searchButtonMidY: CGFloat?
    @State private var showingSettings = false
    @State private var selectedProjectID: String?
    @AccessibilityFocusState private var sidebarFocused: Bool
    @State private var showingSearch = false
    @State private var showingComposer = false
    @State private var search = ""
    @FocusState private var searchFocused: Bool
    @State private var composer: SessionComposer?
    @AppStorage("recentComposerAgent") private var recentComposerAgent = "codex"
    @State private var sessionPath: [String] = []
    @State private var notificationDestination: CatalogSession?
    @State private var sessionsRootVisible = false
    @State private var sessionsPageWidth: CGFloat = 0
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        // The reader keeps the horizontal safe areas so it can report them; only what it lays
        // out ignores them. A reader that ignores them itself reads them as zero.
        GeometryReader { geometry in
            let insets = geometry.safeAreaInsets
            let fullWidth = geometry.size.width + insets.leading + insets.trailing
            // The drawer starts at the screen's edge, where a landscape iPhone has its sensor
            // housing and iPhone Duo its camera and side controls: it widens by the leading
            // safe area and keeps its rows inside it.
            let sidebarWidth = insets.leading + min(geometry.size.width * 0.80, 320, foldEdge(geometry))
            // The bar places the menu button below its own top margin, which a landscape phone
            // keeps though it has no status bar; the header follows it rather than a bar height.
            // 22 is half the header's 44 pt row.
            let headerInset = barRowMidY.map { max(0, $0 - geometry.frame(in: .global).minY - 22) } ?? 0
            let drawerOffset = drawerDragOffset ?? (showingDrawer ? sidebarWidth : 0)
            let drawerExposed = showingDrawer || drawerDragOffset != nil
            let drawerProgress = drawerOffset / max(1, sidebarWidth)
            let panelShape = UnevenRoundedRectangle(
                topLeadingRadius: 24 * drawerProgress,
                bottomLeadingRadius: 24 * drawerProgress)
            ZStack(alignment: .topLeading) {
                InterfaceStyle.sidebarBackground.ignoresSafeArea()
                settingsDrawer(headerInset: headerInset)
                    .padding(.leading, insets.leading)
                    .frame(width: sidebarWidth, height: geometry.size.height)
                    .accessibilityHidden(!showingDrawer || drawerDragOffset != nil || showingSettings)
                    .allowsHitTesting(showingDrawer && drawerDragOffset == nil && !showingSettings)
                mainNavigation
                    .frame(width: fullWidth)
                    .background(InterfaceStyle.readingBackground.ignoresSafeArea())
                    .accessibilityHidden(drawerExposed || showingSettings || showingComposer)
                    .allowsHitTesting(!drawerExposed && !showingSettings)
                    .overlay {
                        if drawerExposed {
                            Button { setDrawer(false) } label: {
                                // Dismissal target only; opening the drawer must
                                // not change the main panel's colors.
                                Color.clear.ignoresSafeArea()
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel("收起侧边栏，返回会话")
                            .transition(.identity)
                        }
                    }
                    .clipShape(panelShape)
                    .background {
                        // Shadow a single opaque silhouette, rather than the
                        // NavigationStack's independently composited surfaces.
                        // It also runs on behind the keyboard, where the clip cuts off the
                        // panel's own background: the keyboard's rounded corners, and its
                        // space while it is slow to appear, show the reading surface.
                        panelShape.fill(InterfaceStyle.readingBackground)
                            .shadow(color: .black.opacity(0.06), radius: 2, x: -1)
                            .shadow(color: .black.opacity(0.10), radius: 12, x: -4)
                            .ignoresSafeArea(edges: .bottom)
                    }
                    .offset(x: drawerOffset)
                    // Expand the navigation container, including its clip, to the
                    // window edges. NavigationStack manages its own safe areas.
                    .ignoresSafeArea(.container, edges: .vertical)
                SidebarPanInstaller(isEnabled: drawerGestureEnabled, isOpen: showingDrawer,
                    onChanged: { translation in
                        updateDrawerDrag(translation: translation, width: sidebarWidth)
                    },
                    onEnded: { translation, velocity, cancelled in
                        finishDrawerDrag(translation: translation, velocity: velocity,
                                         cancelled: cancelled, width: sidebarWidth)
                    })
                // Give the installer a real full-screen host so SwiftUI keeps it
                // attached for the lifetime of the session screen. Its UIKit view
                // has interaction disabled; the recognizer is installed on UIWindow.
                .frame(width: fullWidth, height: geometry.size.height)
                .accessibilityHidden(true)
                if showingComposer, let composer {
                    NewConversationView(store: composer, onCreated: { session in
                        recentComposerAgent = session.provider
                        Task { await connection.catalog.refresh() }
                    }, onClose: closeComposer)
                    .background {
                        // Swiping right goes back as the back button does. The screen fades
                        // out rather than following the finger, as it faded in.
                        SidebarPanInstaller(isEnabled: !composer.sending, isOpen: false, yieldsToContent: true,
                            onChanged: { _ in },
                            onEnded: { translation, velocity, cancelled in
                                if !cancelled && translation + velocity * 0.18 > fullWidth / 4 { closeComposer() }
                            })
                    }
                    .background(InterfaceStyle.readingBackground.ignoresSafeArea())
                    .frame(width: fullWidth)
                    .ignoresSafeArea(.container, edges: .vertical)
                    .zIndex(1)
                    .transition(.opacity)
                }
                if showingSettings {
                    SettingsView(
                        phase: connection.phase,
                        onClose: closeSettings,
                        hostDetails: { hostDetails(inSheet: false) }
                    )
                    .frame(width: fullWidth)
                    .ignoresSafeArea(.container, edges: .vertical)
                    .zIndex(2)
                    .transition(reduceMotion ? .opacity : .move(edge: .bottom))
                }
            }
            .frame(width: fullWidth, height: geometry.size.height, alignment: .topLeading)
            // Let NavigationStack handle horizontal safe areas inside the full-width
            // panel; clipping a panel sized to the safe area exposed the drawer on Duo.
            .ignoresSafeArea(.container, edges: .horizontal)
        }
        // The list stays at its full height while search owns the keyboard. Conversation
        // and composer screens keep their normal keyboard avoidance.
        .ignoresSafeArea(sessionsRootVisible && !showingComposer && !showingSettings ? .keyboard : [], edges: .bottom)
        .safeAreaInset(edge: .top) {
            if connection.credentialStorageFailed {
                VStack(alignment: .leading, spacing: 8) {
                    Text("无法读取配对配置。")
                        .font(.footnote)
                    Button("重试读取") { connection.retryCredentialStorage() }
                }
                .padding().frame(maxWidth: .infinity, alignment: .leading)
                .background(.regularMaterial)
            }
        }
        .overlay {
            if showingHostSwitcher {
                HostSwitcher(
                    phase: connection.phase,
                    hosts: connection.savedHosts,
                    activeID: connection.activeHostID,
                    onDismiss: closeHostSwitcher,
                    onSwitch: { connection.switchHost(id: $0) },
                    onShowDetails: { closeHostSwitcher(); openConnection() },
                    onAddHost: { closeHostSwitcher(); startScanning() },
                    onCancelPairing: { connection.cancelPairing() },
                    onRename: { try connection.renameHost(id: $0, alias: $1) }
                )
                .zIndex(3)
            }
        }
        .sheet(isPresented: $showingConnection, onDismiss: {
            if scanAfterConnectionDismisses {
                scanAfterConnectionDismisses = false
                startScanning()
            }
        }) {
            NavigationStack {
                Group {
                    if case let .unpaired(notice) = connection.phase, connection.savedHosts.isEmpty {
                        PairingView(notice: notice, onScan: scanFromConnection)
                    } else {
                        hostDetails(inSheet: true)
                    }
                }
                .navigationTitle("主机")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .topBarTrailing) {
                        Button("完成") { showingConnection = false }
                    }
                }
            }
            .presentationDetents([.large])
            .presentationDragIndicator(.visible)
        }
        .sheet(isPresented: $scanning) {
            ScannerSheet(endpointID: connection.localEndpointID) { link in
                scanning = false
                connection.pair(with: link)
            }
        }
        .alert("配对失败", isPresented: failureShown, presenting: connection.pairingFailure) { failure in
            if failure == .relayUnavailable, let endpointID = connection.localEndpointID {
                Button("拷贝 EndpointId") { UIPasteboard.general.string = endpointID }
            }
            Button("好", role: .cancel) {}
        } message: { failure in
            Text(failure.message)
        }
        .onChange(of: connection.phase) { _, phase in
            if case .unpaired = phase {
                showingDrawer = false; showingSettings = false; showingComposer = false
                drawerDragOffset = nil
                composer = nil; search = ""; showingSearch = false; selectedProjectID = nil
            }
        }
        .modifier(AttentionToastOverlay(onOpen: openNotification))
        .onChange(of: connection.sessionSourceFilter) { _, _ in
            sessionPath.removeAll()
            notificationDestination = nil
        }
        .onChange(of: connection.activeHostID) { _, _ in
            sessionPath.removeAll()
            notificationDestination = nil
            connection.notifications.setViewedSession(nil)
        }
        .onAppear {
            Log.connection.info("ConnectionView appeared")
        }
        // A screenshot takes the keyboard down without the field letting go, and SwiftUI keeps
        // the keyboard's space below the composer. Let go of it here, as the system apps end up.
        .onReceive(NotificationCenter.default.publisher(for: UIApplication.userDidTakeScreenshotNotification)) { _ in
            UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
        }
    }

    private var mainNavigation: some View {
        NavigationStack(path: $sessionPath) {
            LiveSessionsView(bridge: connection.bridge, store: connection.catalog,
                search: $search,
                selectedProjectID: selectedProjectID, onConnect: openConnection,
                onCreateSession: openComposer(projectID:))
            .background(InterfaceStyle.readingBackground.ignoresSafeArea())
            // Searching leaves the space above the keyboard to the results.
            .modifier(NewSessionBar(isVisible: !showingSearch, draft: composer?.text ?? "", onOpen: { openComposer() }))
            // The row rides in the bar, which stays put in both search states. A hidden bar here
            // is shown again by every push, and that animation keeps the pushed page's top edge
            // effect transparent until the push ends: a long transcript showed through unblurred.
            .toolbar { ToolbarItem(placement: .principal) { sessionsTopBar } }
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { sessionsPageWidth = $0 }
            .navigationTitle("会话")
            .navigationDestination(for: String.self) { id in
                if let session = connection.catalog.projects.flatMap(\.sessions).first(where: { $0.id == id })
                    ?? (notificationDestination?.id == id ? notificationDestination : nil) {
                    SessionConversationView(session: session, bridge: connection.bridge, cache: connection.catalogCache)
                } else {
                    ContentUnavailableView("会话已不可用", systemImage: "bubble.left.and.bubble.right")
                }
            }
            .onAppear { sessionsRootVisible = true }
            .onDisappear { sessionsRootVisible = false; searchFocused = false }
            .navigationBarTitleDisplayMode(.inline)
        }
        // A new host catalog also starts a new navigation and polling lifetime.
        // Keep cached rows and conversation destinations scoped to that host.
        .id(ObjectIdentifier(connection.catalog))
    }

    private func openNotification(_ session: CatalogSession) {
        showingConnection = false
        showingHostSwitcher = false
        scanning = false
        showingSettings = false
        showingComposer = false
        showingSearch = false
        searchFocused = false
        setDrawer(false)
        notificationDestination = session
        sessionPath = [session.id]
        connection.notifications.setViewedSession(session.id)
    }

    private var sessionsTopBar: some View {
        GeometryReader { geometry in
            ZStack(alignment: .trailing) {
                ZStack {
                    Text("会话").font(.headline)
                    HStack {
                        Button { setDrawer(true) } label: {
                            Image(systemName: "line.3.horizontal")
                                .frame(width: 44, height: 44)
                                .modifier(FloatingGlassSurface(shape: Circle()))
                                .background(MidYReader { menuButtonMidY = $0 })
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("打开侧边栏")
                        .accessibilityValue(showingDrawer ? "已展开" : "已收起")
                        Spacer(minLength: 44)
                    }
                }
                .opacity(showingSearch ? 0 : 1)
                .allowsHitTesting(!showingSearch)
                .accessibilityHidden(showingSearch)

                HStack(spacing: 12) {
                    HStack(spacing: 8) {
                        Image(systemName: "magnifyingglass")
                            .foregroundStyle(.secondary)
                            .accessibilityHidden(true)
                        TextField("搜索项目或已加载的会话", text: $search)
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                            .focused($searchFocused)
                            .submitLabel(.search)
                    }
                    .padding(.horizontal, 16)
                    .frame(width: max(0, geometry.size.width - 56), height: 44)
                    .modifier(FloatingGlassSurface(shape: Capsule()))
                    .opacity(showingSearch ? 1 : 0)
                    .accessibilityHidden(!showingSearch)

                    Button {
                        if showingSearch {
                            searchFocused = false
                            search = ""
                        }
                        showingSearch.toggle()
                    } label: {
                        Image(systemName: showingSearch ? "xmark" : "magnifyingglass")
                            .contentTransition(.symbolEffect(.replace))
                            .frame(width: 44, height: 44)
                            .modifier(FloatingGlassSurface(shape: Circle()))
                            .background(MidYReader { searchButtonMidY = $0 })
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(showingSearch ? "关闭搜索" : "搜索会话")
                }
                // Reveal from, and retract to, the original trailing search button.
                // Only this overlay animates; the row and the list never resize.
                .frame(width: showingSearch ? geometry.size.width : 44, alignment: .trailing)
                .clipped()
            }
            .animation(reduceMotion ? nil : .easeInOut(duration: 0.25), value: showingSearch)
        }
        // The bar sizes the row at its ideal width, so it asks for the page's and gets all the
        // room inside the bar's margins.
        .frame(idealWidth: sessionsPageWidth > 0 ? sessionsPageWidth : nil, maxWidth: .infinity)
        .frame(height: 44)
        // The bar enlarges the symbols of its items; these keep the page's size.
        .imageScale(.medium)
        .onChange(of: showingSearch) { _, visible in
            searchFocused = visible
            // In the bar, the field takes focus from this but reads back as unfocused, so
            // clearing it changes nothing and the keyboard stays: let go of it directly.
            if !visible {
                UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
            }
        }
    }

    /// The midline of a horizontal bar's row, when the menu and search buttons share one.
    private var barRowMidY: CGFloat? {
        guard let menuButtonMidY, let searchButtonMidY, abs(menuButtonMidY - searchButtonMidY) < 1 else { return nil }
        return menuButtonMidY
    }

    /// Where a partially folded iPhone Duo divides its inner display, measured from the safe
    /// area's leading edge, so the drawer stops short of the fold instead of straddling it.
    /// The system moves its own components; this one is ours.
    private func foldEdge(_ geometry: GeometryProxy) -> CGFloat {
        guard #available(iOS 27.1, *) else { return .infinity }
        return geometry.reservedRegions(kind: .division)
            .filter { $0.isActive && $0.frame.height > $0.frame.width && $0.frame.minX > 0 }
            .map(\.frame.minX).min() ?? .infinity
    }

    private func setDrawer(_ visible: Bool) {
        if visible {
            UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
        }
        withAnimation(reduceMotion ? nil : .spring(response: 0.32, dampingFraction: 0.9)) {
            showingDrawer = visible
            drawerDragOffset = nil
        }
        sidebarFocused = visible
    }

    private func updateDrawerDrag(translation: CGFloat, width: CGFloat) {
        if drawerDragOffset == nil && !showingDrawer {
            UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
        }
        var transaction = Transaction()
        transaction.disablesAnimations = true
        withTransaction(transaction) {
            drawerDragOffset = min(width, max(0, (showingDrawer ? width : 0) + translation))
        }
    }

    private func finishDrawerDrag(translation: CGFloat, velocity: CGFloat, cancelled: Bool, width: CGFloat) {
        guard drawerDragOffset != nil else { return }
        guard !cancelled else { setDrawer(showingDrawer); return }
        let offset = min(width, max(0, (showingDrawer ? width : 0) + translation))
        setDrawer(offset + velocity * 0.18 > width / 2)
    }

    private func setSettings(_ visible: Bool) {
        if visible {
            UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
        }
        withAnimation(reduceMotion ? nil : .spring(response: 0.38, dampingFraction: 0.92)) {
            showingSettings = visible
        }
    }

    private func closeSettings() { setSettings(false) }

    private var drawerGestureEnabled: Bool {
        sessionsRootVisible && !showingSettings && !showingComposer && !showingConnection
            && !scanning
    }

    private func openComposer(projectID: String? = nil) {
        guard connection.phase.looksConnected else {
            openConnection()
            return
        }
        setDrawer(false)
        if composer == nil {
            composer = SessionComposer(bridge: connection.bridge)
        }
        // A retained draft keeps the project it was written for.
        if composer?.text.isEmpty == true {
            composer?.provider = recentComposerAgent
            if let projectID {
                composer?.project = projectID
            } else if let selectedProjectID {
                composer?.project = selectedProjectID == CatalogProject.temporaryID ? "" : selectedProjectID
            }
        }
        withAnimation(composerFade) { showingComposer = true }
    }

    /// The opening reversed: the keyboard goes down as the screen fades back to the list.
    private func closeComposer() {
        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
        withAnimation(composerFade) { showingComposer = false }
    }

    private var composerFade: Animation { .easeInOut(duration: 0.25) }

    private func selectProject(_ id: String?) {
        selectedProjectID = id
        setDrawer(false)
    }

    private func settingsDrawer(headerInset: CGFloat) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            // Closing is the visible main panel's job: a tap or a swipe on it.
            Text("Meerkat").font(.title2.weight(.semibold))
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                .accessibilityAddTraits(.isHeader)
                .accessibilityFocused($sidebarFocused)
                .padding(.horizontal, 20).padding(.top, headerInset).padding(.bottom, 16)

            ScrollView {
                VStack(alignment: .leading, spacing: 8) {
                    Button(action: openHostSwitcher) {
                        HStack(alignment: .top, spacing: 12) {
                            Image(systemName: "desktopcomputer").foregroundStyle(.secondary)
                                .accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 6) {
                                Text(hostName).font(.subheadline.weight(.medium))
                                if case .unpaired = connection.phase {
                                    Text("连接与管理主机").font(.caption).foregroundStyle(.secondary)
                                } else {
                                    ConnectionStatusLabel(indicator: ConnectionIndicator(connection.phase))
                                        .font(.caption)
                                }
                            }
                            Spacer(minLength: 0)
                            Image(systemName: "chevron.right")
                                .font(.caption.weight(.semibold)).foregroundStyle(.tertiary)
                                .accessibilityHidden(true)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(16)
                        .background(InterfaceStyle.surface, in: RoundedRectangle(cornerRadius: 16))
                        .contentShape(RoundedRectangle(cornerRadius: 16))
                    }
                    .buttonStyle(.plain)
                    .accessibilityHint("切换主机")
                    .padding(.bottom, 12)
                    sidebarRow("新会话", symbol: "square.and.pencil", action: { openComposer() })
                    Text("项目").font(.caption).foregroundStyle(.secondary)
                        .padding(.horizontal, 12).padding(.top, 16).padding(.bottom, 4)
                    sidebarRow("全部会话", symbol: "bubble.left.and.bubble.right",
                        count: connection.catalog.projects.reduce(0) { $0 + $1.total },
                        selected: selectedProjectID == nil) { selectProject(nil) }
                    ForEach(connection.catalog.projects) { project in
                        sidebarRow(project.name,
                            symbol: project.isTemporary ? "bubble.left.and.bubble.right" : "folder",
                            detail: project.isTemporary ? nil : project.workspace, count: project.total,
                            selected: selectedProjectID == project.id) { selectProject(project.id) }
                    }
                }.padding(.horizontal, 16)
            }
            sidebarSettingsButton
                .padding(.horizontal, 16)
                .padding(.top, 10)
                .padding(.bottom, 12)
        }
        .background(InterfaceStyle.sidebarBackground.ignoresSafeArea())
        .accessibilityAddTraits(.isModal)
        .accessibilityAction(.escape) { setDrawer(false) }
    }

    @ViewBuilder
    private var sidebarSettingsButton: some View {
        let button = Button { setSettings(true) } label: {
            Label("设置", systemImage: "gearshape")
                .font(.subheadline.weight(.semibold))
                .frame(maxWidth: .infinity, minHeight: 48)
                .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .foregroundStyle(Color.primary)

        if #available(iOS 26.0, *) {
            button.glassEffect(.regular, in: Capsule())
        } else {
            button
                .background(.ultraThinMaterial, in: Capsule())
                .overlay {
                    Capsule().strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.75)
                }
        }
    }

    private func sidebarRow(_ title: String, symbol: String, detail: String? = nil,
                            count: Int? = nil, selected: Bool = false, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(alignment: .firstTextBaseline, spacing: 12) {
                Image(systemName: symbol).frame(width: 20).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 4) {
                    Text(title).font(.subheadline.weight(.medium)).fixedSize(horizontal: false, vertical: true)
                    if let detail {
                        Text(detail).font(.caption).foregroundStyle(.secondary)
                            .lineLimit(2).truncationMode(.middle)
                    }
                }
                Spacer(minLength: 4)
                if let count { Text("\(count)").font(.caption.monospacedDigit()).foregroundStyle(.secondary) }
            }
            .foregroundStyle(Color.primary)
            .fontWeight(selected ? .semibold : .regular)
            .padding(12).frame(maxWidth: .infinity, minHeight: 48, alignment: .leading)
            .background {
                if selected {
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .fill(Color.primary.opacity(colorScheme == .dark ? 0.12 : 0.08))
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private var hostName: String {
        switch connection.phase {
        case let .connected(name), let .resuming(name), let .connecting(name), let .disconnected(name, _), let .pairing(name): name
        case .unpaired: "未配对主机"
        }
    }

    private func openConnection() {
        setDrawer(false)
        showingConnection = true
    }

    private func openHostSwitcher() {
        withAnimation(.spring(response: 0.34, dampingFraction: 0.88)) {
            showingHostSwitcher = true
        }
    }

    private func closeHostSwitcher() {
        withAnimation(.spring(response: 0.34, dampingFraction: 0.9)) {
            showingHostSwitcher = false
        }
    }

    /// The current host's page: in the connection sheet, or pushed from Settings, where
    /// adding a host scans at once and forgetting one leaves Settings open.
    private func hostDetails(inSheet: Bool) -> ConnectionManagerView {
        ConnectionManagerView(phase: connection.phase, hosts: connection.savedHosts,
            activeID: connection.activeHostID, managedRelayReady: connection.managedRelayReady,
            onCancel: { connection.cancelPairing() },
            onAddHost: inSheet ? scanFromConnection : { startScanning() },
            onSwitch: { connection.switchHost(id: $0) },
            onForget: { id in
                let wasActive = connection.activeHostID == id
                try connection.forgetHost(id: id)
                if inSheet && wasActive { showingConnection = false }
            },
            onRename: { try connection.renameHost(id: $0, alias: $1) },
            usage: connection.accountUsage, github: connection.supportsGithub && connection.canManageHost ? connection.bridge : nil)
    }

    private func scanFromConnection() {
        scanAfterConnectionDismisses = true
        showingConnection = false
    }

    private var failureShown: Binding<Bool> {
        Binding(get: { connection.pairingFailure != nil },
                set: { if !$0 { connection.dismissPairingFailure() } })
    }

    private func startScanning() {
        guard !connection.credentialStorageFailed else { return }
        connection.dismissNotice()
        connection.prepareForPairing()
        scanning = true
    }
}

extension PairingFailure {
    var message: String {
        switch self {
        case .codeRejected: "主机拒绝了配对请求。请在主机上生成新的配对码，然后重新扫码。"
        case .identityMismatch: "无法验证主机身份，已停止连接"
        case .unreachable: "连不上主机，请确认手机与主机在同一网络"
        case .storageFailed: "无法在这台手机上保存配对信息，请重试。"
        case .incompatibleHost: "主机的连接协议不兼容，请更新主机和 Meerkat App 后重新配对。"
        case .relayUnavailable: "无法通过中继连接。请检查网络和中继地址。使用有准入限制的中继时，请让管理员确认此设备的 EndpointId 已获授权，再重新扫码。"
        }
    }
}

/// Register the floating control as a bar so the list can scroll beneath it
/// with the system's progressive edge blur rather than an opaque footer.
private struct NewSessionBar: ViewModifier {
    let isVisible: Bool
    let draft: String
    let onOpen: () -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    @ViewBuilder
    func body(content: Content) -> some View {
        if #available(iOS 26.0, *) {
            content.safeAreaBar(edge: .bottom, spacing: 0) { bar }
        } else {
            content.safeAreaInset(edge: .bottom, spacing: 0) { bar }
        }
    }

    /// Fades with the search field's reveal; the list is not animated.
    private var bar: some View {
        VStack(spacing: 0) {
            if isVisible {
                ConversationInputBar(text: .constant(draft), state: .ready, connected: true,
                    placeholder: "开始一个新会话…",
                    sendLabel: "开始一个新会话",
                    onOpen: onOpen,
                    onSend: onOpen)
                .transition(.opacity)
            }
        }
        .animation(reduceMotion ? nil : .easeInOut(duration: 0.25), value: isVisible)
    }

}

private struct SettingsView: View {
    @Environment(ConnectionController.self) private var connection
    @ScaledMetric(relativeTo: .body) private var settingsIconSize: CGFloat = 22
    @AppStorage("appearancePreference") private var appearancePreference = AppearancePreference.system.rawValue
    @AppStorage("accentPreference") private var accentPreference = AccentPreference.defaultValue.rawValue
    /// Empty follows the system language; otherwise a supported language's maximal identifier.
    @AppStorage("translationTarget") private var translationTarget = ""
    @Environment(TranslationLanguages.self) private var translationLanguages

    let phase: ConnectionPhase
    let onClose: () -> Void
    /// The current host's page, pushed from 连接: its hosts, relay and account usage.
    let hostDetails: () -> ConnectionManagerView

    var body: some View {
        NavigationStack {
            Form {
                CloudAccountSection()

                Section("主题") {
                    Menu {
                        ForEach(AppearancePreference.allCases) { option in
                            Button {
                                appearancePreference = option.rawValue
                            } label: {
                                if option.rawValue == appearancePreference {
                                    Label(option.title, systemImage: "checkmark")
                                } else {
                                    Text(option.title)
                                }
                            }
                        }
                    } label: {
                        settingsChoice(title: "外观", symbol: "moon", value: appearanceTitle)
                    }

                    Menu {
                        ForEach(AccentPreference.allCases) { option in
                            Button {
                                accentPreference = option.rawValue
                            } label: {
                                Label {
                                    Text(option.title)
                                } icon: {
                                    Circle().fill(option.color).frame(width: 12, height: 12)
                                }
                            }
                        }
                    } label: {
                        settingsChoice(title: "强调色", symbol: "paintpalette", value: accentTitle,
                                       valueColor: selectedAccent, showsColor: true)
                    }
                }

                Section("应用设置") {
                    if translationLanguages.isAvailable {
                        Menu {
                            Button {
                                translationTarget = ""
                            } label: {
                                choice("跟随系统（\(systemTargetName)）", selected: followsSystemTarget)
                            }
                            ForEach(translationChoices, id: \.maximalIdentifier) { language in
                                Button {
                                    translationTarget = language.maximalIdentifier
                                } label: {
                                    choice(TranslationLanguages.name(language),
                                           selected: !followsSystemTarget && language.maximalIdentifier == translationTarget)
                                }
                            }
                        } label: {
                            settingsChoice(title: "翻译目标语言", symbol: "translate",
                                           value: translationLanguages.target(stored: translationTarget).map(TranslationLanguages.name) ?? "")
                        }
                    }

                    NavigationLink {
                        AboutView()
                    } label: {
                        Label("关于 Meerkat", systemImage: "info.circle")
                    }
                }

                Section("会话") {
                    Toggle("显示外部会话", isOn: Binding(
                        get: { connection.showExternalSessions },
                        set: { connection.setShowExternalSessions($0) }
                    ))
                    .tint(selectedAccent)

                    NavigationLink("外部会话来源") {
                        ExternalSessionSourcesView()
                            .tint(selectedAccent)
                    }
                    .disabled(!connection.showExternalSessions)
                }

                Section("连接") {
                    NavigationLink("中继证书") { RelayTrustView() }
                    NavigationLink {
                        hostDetails()
                            .navigationTitle("主机")
                            .navigationBarTitleDisplayMode(.inline)
                    } label: {
                        LabeledContent("主机") {
                            HStack(spacing: 6) {
                                ConnectionDot(indicator: indicator)
                                Text(connectedHostName)
                                    .lineLimit(1)
                            }
                        }
                    }
                    .accessibilityLabel("主机，当前：\(connectedHostName)，\(indicator.title)")
                }
            }
            .scrollContentBackground(.hidden)
            .background(InterfaceStyle.background)
            .navigationTitle("设置")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    Button(action: onClose) {
                        Image(systemName: "xmark")
                    }
                    .accessibilityLabel("关闭设置")
                }
            }
        }
        .background(InterfaceStyle.background.ignoresSafeArea())
        .accessibilityAddTraits(.isModal)
        .accessibilityAction(.escape, onClose)
    }

    private func settingsChoice(title: String, symbol: String, value: String,
                                valueColor: Color = .secondary, showsColor: Bool = false) -> some View {
        HStack(spacing: 12) {
            Image(systemName: symbol)
                .resizable()
                .scaledToFit()
                .fontWeight(.medium)
                .frame(width: settingsIconSize, height: settingsIconSize)
                .frame(width: settingsIconSize + 2)
                .accessibilityHidden(true)
                .foregroundStyle(.primary)
            Text(title).foregroundStyle(.primary)
            Spacer(minLength: 12)
            if showsColor {
                Circle().fill(selectedAccent).frame(width: 12, height: 12)
            }
            Text(value).foregroundStyle(valueColor)
            Image(systemName: "chevron.up.chevron.down")
                .font(.caption.weight(.semibold))
                .foregroundStyle(.tertiary)
        }
        .contentShape(Rectangle())
    }

    private var appearanceTitle: String {
        switch AppearancePreference(rawValue: appearancePreference) ?? .system {
        case .system: "系统"
        case .light: "浅色"
        case .dark: "深色"
        }
    }

    private var accentTitle: String {
        (AccentPreference(rawValue: accentPreference) ?? .defaultValue).title
    }

    /// A stored language this phone no longer offers falls back to the system one, as `target(stored:)` does.
    private var followsSystemTarget: Bool {
        !translationLanguages.supported.contains { $0.maximalIdentifier == translationTarget }
    }

    private var systemTargetName: String {
        translationLanguages.target(stored: "").map(TranslationLanguages.name) ?? ""
    }

    private var translationChoices: [Locale.Language] { TranslationLanguage.byName(translationLanguages.supported) }

    @ViewBuilder private func choice(_ title: String, selected: Bool) -> some View {
        if selected { Label(title, systemImage: "checkmark") } else { Text(title) }
    }

    private var selectedAccent: Color {
        (AccentPreference(rawValue: accentPreference) ?? .defaultValue).color
    }

    private var connectedHostName: String {
        switch phase {
        case let .connected(name), let .resuming(name), let .connecting(name), let .disconnected(name, _), let .pairing(name): name
        case .unpaired: "未配对"
        }
    }

    private var indicator: ConnectionIndicator { ConnectionIndicator(phase) }
}

private struct AboutView: View {
    private var version: String {
        Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "—"
    }
    private var build: String {
        Bundle.main.infoDictionary?["CFBundleVersion"] as? String ?? "—"
    }

    var body: some View {
        VStack(spacing: 16) {
            Image("AppLogo")
                .resizable()
                .scaledToFit()
                .frame(width: 96, height: 96)
                .clipShape(RoundedRectangle(cornerRadius: 22, style: .continuous))
                .accessibilityHidden(true)
            Text("Meerkat").font(.title2.weight(.semibold))
            Text("随时查看主机上的 agent 会话。")
                .font(.subheadline).foregroundStyle(.secondary)
            HStack(spacing: 0) {
                versionValue(title: "版本", value: version)
                Rectangle()
                    .fill(Color.primary.opacity(0.1))
                    .frame(width: 1, height: 34)
                    .padding(.horizontal, 18)
                versionValue(title: "Build", value: build)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 18)
            .padding(.vertical, 16)
            .background(InterfaceStyle.surface, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
            .padding(.top, 8)
            Spacer(minLength: 0)
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(InterfaceStyle.background)
        .navigationTitle("关于")
        .navigationBarTitleDisplayMode(.inline)
    }

    private func versionValue(title: String, value: String) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(title)
                .font(.caption)
                .foregroundStyle(.secondary)
            Text(value)
                .font(.subheadline.weight(.semibold).monospacedDigit())
                .foregroundStyle(.primary)
                .accessibilityLabel("\(title) \(value)")
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// Reports where a view's midline sits in the window, as it moves with rotation and resizing.
private struct MidYReader: View {
    let onChange: (CGFloat) -> Void

    var body: some View {
        GeometryReader { proxy in
            Color.clear.onChange(of: proxy.frame(in: .global).midY, initial: true) { _, midY in onChange(midY) }
        }
    }
}

private struct SidebarPanInstaller: UIViewRepresentable {
    let isEnabled: Bool
    let isOpen: Bool
    /// Lets a sheet above, a page pushed in its own stack, or a strip scrolled off its leading
    /// edge take the drag, as the new session page needs; the session list has none of them.
    var yieldsToContent = false
    let onChanged: (CGFloat) -> Void
    let onEnded: (CGFloat, CGFloat, Bool) -> Void

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> WindowPanAnchorView {
        let view = WindowPanAnchorView()
        view.isUserInteractionEnabled = false
        let coordinator = context.coordinator
        view.windowDidChange = { [weak coordinator] window in
            coordinator?.attach(to: window)
        }
        return view
    }

    func updateUIView(_ uiView: WindowPanAnchorView, context: Context) {
        context.coordinator.isEnabled = isEnabled
        context.coordinator.isOpen = isOpen
        context.coordinator.yieldsToContent = yieldsToContent
        context.coordinator.onChanged = onChanged
        context.coordinator.onEnded = onEnded
        context.coordinator.attach(to: uiView.window)
    }

    static func dismantleUIView(_ uiView: WindowPanAnchorView, coordinator: Coordinator) {
        coordinator.attach(to: nil)
    }

    final class Coordinator: NSObject, UIGestureRecognizerDelegate {
        private let pan = SidebarPanGestureRecognizer()
        private weak var attachedWindow: UIWindow?
        var isEnabled = false {
            didSet {
                if pan.isEnabled != isEnabled { pan.isEnabled = isEnabled }
            }
        }
        var isOpen = false
        var yieldsToContent = false
        var onChanged: (CGFloat) -> Void = { _ in }
        var onEnded: (CGFloat, CGFloat, Bool) -> Void = { _, _, _ in }

        override init() {
            super.init()
            pan.addTarget(self, action: #selector(handlePan(_:)))
            pan.delegate = self
            pan.maximumNumberOfTouches = 1
            // Once a horizontal drag wins, cancel the row/button touch so
            // lifting the finger cannot also activate its click action.
            pan.cancelsTouchesInView = true
            pan.delaysTouchesBegan = false
            pan.delaysTouchesEnded = true
        }

        func attach(to window: UIWindow?) {
            guard attachedWindow !== window else { return }
            attachedWindow?.removeGestureRecognizer(pan)
            attachedWindow = window
            window?.addGestureRecognizer(pan)
        }

        func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool {
            guard isEnabled,
                  let pan = gestureRecognizer as? UIPanGestureRecognizer,
                  let view = gestureRecognizer.view else { return false }
            let velocity = pan.velocity(in: view)
            let directionalVelocity = isOpen ? -velocity.x : velocity.x
            guard directionalVelocity > abs(velocity.y) * 1.3 else { return false }
            return !yieldsToContent || !contentClaims(pan.location(in: view), in: view)
        }

        private func contentClaims(_ point: CGPoint, in window: UIView) -> Bool {
            if (window as? UIWindow)?.rootViewController?.presentedViewController != nil { return true }
            var responder: UIResponder? = window.hitTest(point, with: nil)
            while let current = responder {
                if let scroll = current as? UIScrollView,
                   scroll.contentOffset.x > -scroll.adjustedContentInset.left + 0.5 { return true }
                if let navigation = current as? UINavigationController {
                    return navigation.viewControllers.count > 1
                }
                responder = current.next
            }
            return false
        }

        @objc private func handlePan(_ recognizer: UIPanGestureRecognizer) {
            guard let view = recognizer.view else { return }
            let translation = recognizer.translation(in: view)
            switch recognizer.state {
            case .began, .changed:
                onChanged(translation.x)
            case .ended:
                onEnded(translation.x, recognizer.velocity(in: view).x, false)
            case .cancelled, .failed:
                onEnded(translation.x, 0, true)
            default:
                break
            }
        }
    }
}

/// The delegate rejects taps, vertical drags, and drags away from the current
/// open/close direction. Horizontal drags survive SwiftUI's aggregate recognizers, whose concrete
/// types aren't public API. Once begun, the normal prevention/cancellation rules
/// let this recognizer take over the touch sequence and cancel row activation.
private final class SidebarPanGestureRecognizer: UIPanGestureRecognizer {
    override func canBePrevented(by preventingGestureRecognizer: UIGestureRecognizer) -> Bool {
        false
    }
}

private final class WindowPanAnchorView: UIView {
    var windowDidChange: ((UIWindow?) -> Void)?

    override func didMoveToWindow() {
        super.didMoveToWindow()
        windowDidChange?(window)
    }
}


private struct ExternalSessionSourcesView: View {
    @Environment(ConnectionController.self) private var connection

    var body: some View {
        Form {
            Section("Claude") {
                sourceToggle("显示 Claude 外部会话", sources: [.claudeOfficial, .claudeThirdParty])
                sourceToggle("官方", sources: .claudeOfficial)
                sourceToggle("第三方", sources: .claudeThirdParty)
            }
            Section("Codex") {
                sourceToggle("显示 Codex 外部会话", sources: [.codexOfficial, .codexThirdParty])
                sourceToggle("官方", sources: .codexOfficial)
                sourceToggle("第三方", sources: .codexThirdParty)
            }
            Section("Antigravity") {
                sourceToggle("显示 Antigravity 外部会话", sources: [.antigravityOfficial, .antigravityThirdParty])
                sourceToggle("官方", sources: .antigravityOfficial)
                sourceToggle("第三方", sources: .antigravityThirdParty)
            }
        }
        .scrollContentBackground(.hidden)
        .background(InterfaceStyle.background)
        .navigationTitle("外部会话来源")
        .navigationBarTitleDisplayMode(.inline)
    }

    private func sourceToggle(_ title: String, sources: SessionSourceFilter) -> some View {
        Toggle(title, isOn: Binding(
            get: { !connection.hiddenSessionSources.isSuperset(of: sources) },
            set: { connection.setSessionSources(sources, visible: $0) }
        ))
    }
}
