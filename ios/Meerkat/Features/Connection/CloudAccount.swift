import AuthenticationServices
import MeerkatKit
import SwiftUI

@MainActor
@Observable
final class CloudAccount: NSObject, ASWebAuthenticationPresentationContextProviding {
    typealias Provider = CloudAccountAPI.Provider

    private let api: CloudAccountAPI?
    private let credentials: KeychainCredentialStore?
    private let wechat = WeChatAuthorization()
    private let apple = AppleAuthorization()
    private var token: String?
    private var webSession: ASWebAuthenticationSession?
    private var webResult: CheckedContinuation<URL, any Error>?
    private var githubBinding: CloudAccountAPI.Authorization?
    private(set) var busy = false
    private(set) var message: String?
    private(set) var providers: [Provider]?

    var available: Bool { api != nil }
    var signedIn: Bool { token != nil }
    var allowsWeChat: Bool { wechat.configured }
    var canCancelWeChat: Bool { wechat.waiting }
    var awaitingGitHubBinding: Bool { githubBinding != nil }

    override init() {
        let value = Bundle.main.object(forInfoDictionaryKey: "MeerkatAccountOrigin") as? String ?? ""
        if let url = URL(string: value), url.scheme == "https", url.host != nil,
           url.user == nil, url.password == nil, url.query == nil, url.fragment == nil,
           url.path.isEmpty || url.path == "/" {
            api = CloudAccountAPI(origin: url)
            credentials = KeychainCredentialStore(service: "com.meerkat.ios.cloud.\(url.absoluteString)")
        } else {
            api = nil
            credentials = nil
        }
        super.init()
        do {
            token = try credentials?.loadAccountToken()
        } catch {
            message = "无法读取云账号登录状态。"
        }
    }

    func refreshProviders() async {
        guard !busy, let api, let token, providers == nil else { return }
        busy = true
        message = nil
        defer { busy = false }
        await loadProviders(api, token: token)
    }

    private func loadProviders(_ api: CloudAccountAPI, token: String) async {
        do {
            providers = try await api.providers(bearer: token)
        } catch CloudAccountAPI.Failure.unauthorized {
            do {
                try credentials?.deleteAccountToken()
                self.token = nil
                providers = nil
                githubBinding = nil
                message = "云账号会话已失效，请重新登录。"
            } catch {
                message = "无法清理已失效的云账号会话。"
            }
        } catch {
            providers = nil
            message = "无法加载已绑定的登录方式，请重试。"
        }
    }

    func signIn(_ provider: Provider) async {
        guard !busy, token == nil, let api, let credentials else { return }
        busy = true
        message = nil
        defer { busy = false }

        do {
            if provider == .wechat { try wechat.requireInstalled() }
            let authorization = try await api.startLogin(provider)
            switch provider {
            case .github:
                let callback = try await authenticate(api.browserURL(for: authorization, binding: false))
                guard callback.scheme == "meerkat-account", callback.host == "login", callback.path == "/complete",
                      callback.user == nil, callback.password == nil, callback.port == nil, callback.fragment == nil,
                      let items = URLComponents(url: callback, resolvingAgainstBaseURL: false)?.queryItems,
                      items.count == 1, items[0].name == "id", let id = items[0].value,
                      UUID(uuidString: id) == authorization.id else {
                    throw CloudAccountAPI.Failure.invalidResponse
                }
            case .wechat:
                try await authorizeWeChat(api, authorization)
            case .apple:
                try await authorizeApple(api, authorization)
            }
            guard let session = try await api.claimLogin(provider, authorization: authorization) else {
                throw CloudAccountAPI.Failure.invalidResponse
            }
            do {
                _ = try await api.accountID(bearer: session)
                try credentials.saveAccountToken(session)
            } catch {
                try? await api.revoke(bearer: session)
                throw error
            }
            token = session
            await loadProviders(api, token: session)
        } catch let error as ASWebAuthenticationSessionError where error.code == .canceledLogin {
            return
        } catch is CancellationError {
            return
        } catch {
            let fallback: String = switch provider {
            case .github: "GitHub 登录未完成，请重试。"
            case .wechat: "微信登录未完成，请重试。"
            case .apple: "Apple 登录未完成，请重试。"
            }
            message = Self.failureMessage(error, fallback: fallback)
        }
    }

    func bind(_ provider: Provider) async {
        guard !busy, githubBinding == nil, let api, let token else { return }
        busy = true
        message = nil
        defer { busy = false }

        do {
            if provider == .wechat { try wechat.requireInstalled() }
            let authorization = try await api.startBinding(provider, bearer: token)
            switch provider {
            case .github:
                let url = try api.browserURL(for: authorization, binding: true)
                guard await UIApplication.shared.open(url) else { throw URLError(.cannotOpenFile) }
                githubBinding = authorization
                return
            case .wechat:
                try await authorizeWeChat(api, authorization)
            case .apple:
                try await authorizeApple(api, authorization)
            }
            guard try await api.claimBinding(provider, authorization: authorization, bearer: token) else {
                throw CloudAccountAPI.Failure.invalidResponse
            }
            await loadProviders(api, token: token)
        } catch is CancellationError {
            return
        } catch {
            message = Self.failureMessage(error, fallback: "绑定未完成，请重试。")
        }
    }

    func finishGitHubBinding() async {
        guard !busy, let authorization = githubBinding, let api, let token else { return }
        busy = true
        message = nil
        defer { busy = false }
        do {
            guard try await api.claimBinding(.github, authorization: authorization, bearer: token) else {
                message = "GitHub 授权尚未完成。"
                return
            }
            githubBinding = nil
            await loadProviders(api, token: token)
        } catch {
            switch error {
            case CloudAccountAPI.Failure.throttled, is URLError: break
            default: githubBinding = nil
            }
            message = Self.failureMessage(error, fallback: "GitHub 绑定未完成，请重试。")
        }
    }

    func cancelGitHubBinding() {
        guard !busy else { return }
        githubBinding = nil
        message = nil
    }

    func signOut() async {
        guard !busy, let api, let token, let credentials else { return }
        busy = true
        message = nil
        defer { busy = false }
        do {
            try await api.signOut(bearer: token) { try credentials.deleteAccountToken() }
            self.token = nil
            providers = nil
            githubBinding = nil
        } catch {
            message = "退出云账号失败，请重试。"
        }
    }

    func deleteAccount() async {
        guard !busy, let api, let token, let credentials else { return }
        busy = true
        message = nil
        defer { busy = false }
        do {
            try await api.deleteAccount(bearer: token) { try credentials.deleteAccountToken() }
            self.token = nil
            providers = nil
            githubBinding = nil
        } catch {
            message = Self.failureMessage(error, fallback: "注销云账号失败，请重试。")
        }
    }

    func cancelWeChat() { wechat.cancel() }
    func handleOpenURL(_ url: URL) { wechat.handle(url) }
    func handleActivity(_ activity: NSUserActivity) { wechat.handle(activity) }

    private func authorizeWeChat(_ api: CloudAccountAPI, _ authorization: CloudAccountAPI.Authorization) async throws {
        guard let state = authorization.state else { throw CloudAccountAPI.Failure.invalidResponse }
        let code = try await wechat.authorize(state: state, timeout: min(authorization.expiresIn, 600))
        try await api.completeWeChat(authorization, code: code, state: state)
    }

    private func authorizeApple(_ api: CloudAccountAPI, _ authorization: CloudAccountAPI.Authorization) async throws {
        guard let nonce = authorization.nonce else { throw CloudAccountAPI.Failure.invalidResponse }
        let credential = try await apple.authorize(nonce: nonce)
        try await api.completeApple(
            authorization,
            authorizationCode: credential.authorizationCode,
            identityToken: credential.identityToken
        )
    }

    private static func failureMessage(_ error: any Error, fallback: String) -> String {
        switch error {
        case WeChatAuthorization.Failure.notInstalled: "请安装微信后重试。"
        case CloudAccountAPI.Failure.expired: "授权已过期，请重试。"
        case CloudAccountAPI.Failure.identityConflict: "此登录身份已关联其他账号，或当前账号已有同平台的身份。"
        case CloudAccountAPI.Failure.denied: "授权已拒绝，请重试。"
        case CloudAccountAPI.Failure.missingUnionID: "微信未返回账号标识，请重试。"
        case CloudAccountAPI.Failure.throttled: "请求过于频繁，请稍后重试。"
        case CloudAccountAPI.Failure.unavailable: "此登录方式暂不可用，请稍后重试。"
        case CloudAccountAPI.Failure.unauthorized: "云账号会话已失效，请重新登录。"
        default: fallback
        }
    }

    private func authenticate(_ url: URL) async throws -> URL {
        try await withCheckedThrowingContinuation { continuation in
            webResult = continuation
            let session = ASWebAuthenticationSession(
                url: url, callback: .customScheme("meerkat-account")
            ) { [weak self] callback, error in
                Task { @MainActor in
                    if let callback {
                        self?.finishWeb(.success(callback))
                    } else {
                        self?.finishWeb(.failure(error ?? URLError(.badServerResponse)))
                    }
                }
            }
            session.presentationContextProvider = self
            webSession = session
            if !session.start() { finishWeb(.failure(URLError(.cannotOpenFile))) }
        }
    }

    private func finishWeb(_ result: Result<URL, any Error>) {
        let continuation = webResult
        webResult = nil
        webSession = nil
        continuation?.resume(with: result)
    }

    func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
        UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
            .first(where: { $0.activationState == .foregroundActive })?.keyWindow ?? ASPresentationAnchor()
    }
}

struct CloudAccountSection: View {
    @Environment(CloudAccount.self) private var account
    @State private var confirmingDeletion = false

    var body: some View {
        if account.available {
            Section("Meerkat Cloud") {
                Group {
                    if account.signedIn {
                        Label("已登录云账号", systemImage: "person.crop.circle")
                        if account.awaitingGitHubBinding {
                            Text("在浏览器授权 GitHub 后，返回这里完成绑定。").foregroundStyle(.secondary)
                            Button("完成绑定") { Task { await account.finishGitHubBinding() } }
                            Button("取消绑定") { account.cancelGitHubBinding() }
                        } else if let providers = account.providers {
                            if providers.contains(.apple) {
                                Label("已绑定 Apple", systemImage: "checkmark")
                            } else {
                                Button("绑定 Apple") { Task { await account.bind(.apple) } }
                            }
                            if providers.contains(.github) {
                                Label("已绑定 GitHub", systemImage: "checkmark")
                            } else {
                                Button("绑定 GitHub") { Task { await account.bind(.github) } }
                            }
                            if providers.contains(.wechat) {
                                Label("已绑定微信", systemImage: "checkmark")
                            } else if account.allowsWeChat {
                                Button("绑定微信") { Task { await account.bind(.wechat) } }
                            }
                        } else if !account.busy {
                            Button("刷新登录方式") { Task { await account.refreshProviders() } }
                        }
                        Button("退出云账号") { Task { await account.signOut() } }
                        Button("注销云账号", role: .destructive) { confirmingDeletion = true }
                    } else {
                        Button("通过 Apple 登录") { Task { await account.signIn(.apple) } }
                        Button("使用 GitHub 登录") { Task { await account.signIn(.github) } }
                        if account.allowsWeChat {
                            Button("使用微信登录") { Task { await account.signIn(.wechat) } }
                        }
                    }
                }
                .disabled(account.busy)
                if account.busy { ProgressView() }
                if account.canCancelWeChat {
                    Button("取消微信授权") { account.cancelWeChat() }
                }
                if let message = account.message {
                    Text(message).font(.footnote)
                }
            }
            .task { await account.refreshProviders() }
            .alert("注销云账号？", isPresented: $confirmingDeletion) {
                Button("取消", role: .cancel) {}
                Button("永久注销", role: .destructive) {
                    Task { await account.deleteAccount() }
                }
            } message: {
                Text("将永久删除你的 Meerkat Cloud 账号、所有云会话及云端 Host 认领，并撤销 Apple 登录授权。此操作不可恢复，但不影响本机及已配对的自托管 Host 连接。")
            }
        }
    }
}
