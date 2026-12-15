import MeerkatKit
import SwiftUI

@main
struct MeerkatApp: App {
    @Environment(\.scenePhase) private var scenePhase
    @AppStorage("appearancePreference") private var appearancePreference = AppearancePreference.system.rawValue
    @State private var connection = ConnectionController(store: KeychainCredentialStore(),
                                                         device: .current, visibilityDefaults: .standard)
    @State private var cloudAccount = CloudAccount()
    @State private var translationLanguages = TranslationLanguages()

    init() {
        let info = Bundle.main.infoDictionary
        let version = info?["CFBundleShortVersionString"] as? String ?? "?"
        let build = info?["CFBundleVersion"] as? String ?? "?"
        let osVersion = ProcessInfo.processInfo.operatingSystemVersionString
        Log.app.info("launch version=\(version, privacy: .public) build=\(build, privacy: .public) os=\(osVersion, privacy: .public)")
    }

    var body: some Scene {
        WindowGroup {
            ConnectionView()
                .environment(connection)
                .environment(cloudAccount)
                .onOpenURL { cloudAccount.handleOpenURL($0) }
                .onContinueUserActivity(NSUserActivityTypeBrowsingWeb) { cloudAccount.handleActivity($0) }
                .environment(translationLanguages)
                .modifier(ConversationImagesHost(bridge: connection.bridge, sourceFilter: connection.sessionSourceFilter))
                .task { await translationLanguages.load() }
                .preferredColorScheme(AppearancePreference(rawValue: appearancePreference)?.colorScheme)
                .tint(.primary)
        }
        .onChange(of: scenePhase, initial: true) { _, phase in
            Log.app.info("scenePhase=\(String(describing: phase), privacy: .public)")
            switch phase {
            case .active:
                connection.updateDeviceInfo(.current)
                connection.activate()
            case .background: connection.deactivate()
            default: break
            }
        }
    }
}
