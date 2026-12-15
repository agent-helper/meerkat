import MeerkatKit
import Observation
import UIKit

@MainActor
@Observable
final class WeChatAuthorization: NSObject {
    enum Failure: Error { case unavailable, notInstalled }

    private var appID: String?
    private var universalLink: URL?
    private var state: String?
    private var result: CheckedContinuation<String, any Error>?
    private var timeoutTask: Task<Void, Never>?

    var configured: Bool { appID != nil }
    var waiting: Bool { state != nil }

    override init() {
        super.init()
        #if MEERKAT_WECHAT_SDK
        guard let id = Bundle.main.object(forInfoDictionaryKey: "MeerkatWeChatAppID") as? String,
              id.hasPrefix("wx"), id.count > 2,
              id.utf8.allSatisfy({ (48...57).contains($0) || (97...122).contains($0) }),
              let value = Bundle.main.object(forInfoDictionaryKey: "MeerkatWeChatUniversalLink") as? String,
              let link = URL(string: value), link.scheme == "https", link.host != nil,
              link.user == nil, link.password == nil, link.query == nil, link.fragment == nil,
              value.hasSuffix("/"),
              WXApi.registerApp(id, universalLink: value) else { return }
        appID = id
        universalLink = link
        #endif
    }

    func requireInstalled() throws {
        guard configured else { throw Failure.unavailable }
        #if MEERKAT_WECHAT_SDK
        guard WXApi.isWXAppInstalled() else { throw Failure.notInstalled }
        #endif
    }

    func authorize(state: String, timeout: Int) async throws -> String {
        try requireInstalled()
        #if MEERKAT_WECHAT_SDK
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                guard !Task.isCancelled else { continuation.resume(throwing: CancellationError()); return }
                self.state = state
                self.result = continuation
                timeoutTask = Task { [weak self] in
                    do { try await Task.sleep(for: .seconds(timeout)) } catch { return }
                    self?.finish(state: state, .failure(CloudAccountAPI.Failure.expired))
                }
                let request = SendAuthReq()
                request.scope = "snsapi_userinfo"
                request.state = state
                request.nonautomatic = true
                WXApi.send(request) { [weak self] opened in
                    if !opened {
                        Task { @MainActor in self?.finish(state: state, .failure(Failure.unavailable)) }
                    }
                }
            }
        } onCancel: { [weak self] in
            Task { @MainActor in self?.finish(state: state, .failure(CancellationError())) }
        }
        #else
        throw Failure.unavailable
        #endif
    }

    func handle(_ url: URL) {
        #if MEERKAT_WECHAT_SDK
        guard let appID else { return }
        if url.scheme == appID {
            _ = WXApi.handleOpen(url, delegate: self)
        } else if url.scheme == "https" {
            let activity = NSUserActivity(activityType: NSUserActivityTypeBrowsingWeb)
            activity.webpageURL = url
            handle(activity)
        }
        #endif
    }

    func handle(_ activity: NSUserActivity) {
        #if MEERKAT_WECHAT_SDK
        guard activity.activityType == NSUserActivityTypeBrowsingWeb, let url = activity.webpageURL,
              let universalLink, url.scheme == "https", url.host == universalLink.host,
              url.port == universalLink.port, url.user == nil, url.password == nil,
              let path = URLComponents(url: url, resolvingAgainstBaseURL: false)?.percentEncodedPath,
              let prefix = URLComponents(url: universalLink, resolvingAgainstBaseURL: false)?.percentEncodedPath,
              path.hasPrefix(prefix) else { return }
        _ = WXApi.handleOpenUniversalLink(activity, delegate: self)
        #endif
    }

    func cancel() {
        if let state { finish(state: state, .failure(CancellationError())) }
    }

    private func finish(state: String, _ value: Result<String, any Error>) {
        guard self.state == state else { return }
        let continuation = result
        result = nil
        self.state = nil
        timeoutTask?.cancel()
        timeoutTask = nil
        continuation?.resume(with: value)
    }
}

#if MEERKAT_WECHAT_SDK
extension WeChatAuthorization: WXApiDelegate {
    nonisolated func onResp(_ response: BaseResp) {
        guard let auth = response as? SendAuthResp, let state = auth.state else { return }
        let result: Result<String, any Error>
        switch auth.errCode {
        case 0:
            if let code = auth.code, !code.isEmpty {
                result = .success(code)
            } else {
                result = .failure(CloudAccountAPI.Failure.invalidResponse)
            }
        case -2: result = .failure(CancellationError())
        case -4: result = .failure(CloudAccountAPI.Failure.denied)
        default: result = .failure(Failure.unavailable)
        }
        Task { @MainActor in finish(state: state, result) }
    }
}
#endif
