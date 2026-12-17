import Foundation
import Testing
@testable import MeerkatKit

@Test func cloudProviderUsesNativeWeChatChannel() {
    #expect(CloudAccountAPI.Provider.wechat.channel == "wechat_ios")
    #expect(CloudAccountAPI.Provider.github.channel == "github")
    #expect(CloudAccountAPI.Provider.apple.channel == "apple_ios")
}

private actor CloudFixture {
    struct Reply: Sendable {
        let status: Int
        var body = ""
    }

    private var replies: [Reply]
    private(set) var requests: [URLRequest] = []

    init(_ replies: [Reply]) { self.replies = replies }

    func send(_ request: URLRequest) throws -> (Data, HTTPURLResponse) {
        requests.append(request)
        guard !replies.isEmpty, let url = request.url else { throw URLError(.badServerResponse) }
        let reply = replies.removeFirst()
        return (Data(reply.body.utf8), HTTPURLResponse(url: url, statusCode: reply.status,
                                                       httpVersion: nil, headerFields: nil)!)
    }
}

@Test func wechatLoginAndBindingUseSeparateBearers() async throws {
    let id = "00000000-0000-0000-0000-000000000001"
    let claim = String(repeating: "c", count: 43)
    let session = String(repeating: "s", count: 43)
    let grant = """
    {"id":"\(id)","claim_token":"\(claim)","state":"nonce","expires_in":600}
    """
    let fixture = CloudFixture([
        .init(status: 200, body: grant), .init(status: 204),
        .init(status: 200, body: #"{"access_token":"\#(session)"}"#),
        .init(status: 200, body: grant), .init(status: 204),
        .init(status: 202), .init(status: 200, body: #"{"provider":"wechat"}"#),
    ])
    let api = CloudAccountAPI(origin: URL(string: "https://accounts.example.com")!) { try await fixture.send($0) }
    let login = try await api.startLogin(.wechat)
    await #expect(throws: CloudAccountAPI.Failure.invalidResponse) {
        try await api.completeWeChat(login, code: "code", state: "wrong")
    }
    try await api.completeWeChat(login, code: "code", state: "nonce")
    #expect(try await api.claimLogin(.wechat, authorization: login) == session)
    let link = try await api.startBinding(.wechat, bearer: session)
    try await api.completeWeChat(link, code: "bind-code", state: "nonce")
    #expect(try await api.claimBinding(.wechat, authorization: link, bearer: session) == false)
    #expect(try await api.claimBinding(.wechat, authorization: link, bearer: session))

    let requests = await fixture.requests
    #expect(requests.map { $0.url?.path } == [
        "/v1/account-auth/login/start", "/v1/account-auth/wechat/ios/complete",
        "/v1/account-auth/login/claim", "/v1/account-auth/bind/start",
        "/v1/account-auth/wechat/ios/complete", "/v1/account-auth/bind/claim", "/v1/account-auth/bind/claim",
    ])
    #expect(requests.allSatisfy { $0.httpMethod == "POST" })
    #expect(requests.map { $0.value(forHTTPHeaderField: "Authorization") } == [
        nil, "Bearer \(claim)", "Bearer \(claim)", "Bearer \(session)",
        "Bearer \(claim)", "Bearer \(session)", "Bearer \(session)",
    ])
    let body = try #require(requests[0].httpBody)
    #expect(try JSONSerialization.jsonObject(with: body) as? [String: String] == ["channel": "wechat_ios"])
    let bindingBody = try #require(requests[6].httpBody)
    #expect(try JSONSerialization.jsonObject(with: bindingBody) as? [String: String] == ["claim_token": claim])
}

@Test func githubLoginKeepsItsCallbackAndBindingUsesCloudRoute() async throws {
    let id = "00000000-0000-0000-0000-000000000001"
    let claim = String(repeating: "c", count: 43)
    let session = String(repeating: "s", count: 43)
    let origin = URL(string: "https://accounts.example.com")!
    func grant(_ path: String) -> String {
        """
        {"id":"\(id)","claim_token":"\(claim)","browser_url":"\(origin.absoluteString)/\(path)?id=\(id)","expires_in":600}
        """
    }
    let fixture = CloudFixture([
        .init(status: 200, body: grant("v1/login/browser")),
        .init(status: 200, body: #"{"access_token":"\#(session)"}"#),
        .init(status: 200, body: grant("v1/account-auth/browser")),
        .init(status: 409, body: #"{"error":"identity_conflict"}"#),
        .init(status: 200, body: grant("v1/account-auth/browser")),
        .init(status: 200, body: #"{"provider":"github"}"#),
    ])
    let api = CloudAccountAPI(origin: origin) { try await fixture.send($0) }
    let login = try await api.startLogin(.github)
    #expect(try api.browserURL(for: login, binding: false).query == "id=\(id)&return_to=ios")
    #expect(try await api.claimLogin(.github, authorization: login) == session)
    let first = try await api.startBinding(.github, bearer: session)
    #expect(try api.browserURL(for: first, binding: true).query == "id=\(id)")
    await #expect(throws: CloudAccountAPI.Failure.identityConflict) {
        try await api.claimBinding(.github, authorization: first, bearer: session)
    }
    let retry = try await api.startBinding(.github, bearer: session)
    #expect(try await api.claimBinding(.github, authorization: retry, bearer: session))
    let requests = await fixture.requests
    #expect(requests.map { $0.url?.path } == [
        "/v1/login/start", "/v1/login/claim", "/v1/account-auth/bind/start", "/v1/account-auth/bind/claim",
        "/v1/account-auth/bind/start", "/v1/account-auth/bind/claim",
    ])
    let body = try #require(requests[2].httpBody)
    #expect(try JSONSerialization.jsonObject(with: body) as? [String: String] == ["channel": "github"])
}

@Test func appleLoginBindingAndAccountDeletion() async throws {
    let id = "00000000-0000-0000-0000-000000000002"
    let claim = String(repeating: "a", count: 43)
    let session = String(repeating: "s", count: 43)
    let grant = """
    {"id":"\(id)","claim_token":"\(claim)","nonce":"apple-nonce","expires_in":600}
    """
    let fixture = CloudFixture([
        .init(status: 200, body: grant),
        .init(status: 204),
        .init(status: 200, body: #"{"access_token":"\#(session)"}"#),
        .init(status: 200, body: grant),
        .init(status: 204),
        .init(status: 200, body: #"{"provider":"apple"}"#),
        .init(status: 200, body: #"{"providers":["github","wechat","apple"]}"#),
        .init(status: 503, body: #"{"error":"provider_unavailable"}"#),
        .init(status: 204),
    ])
    let api = CloudAccountAPI(origin: URL(string: "https://accounts.example.com")!) { try await fixture.send($0) }

    let login = try await api.startLogin(.apple)
    #expect(login.nonce == "apple-nonce")
    await #expect(throws: CloudAccountAPI.Failure.invalidResponse) {
        try await api.completeApple(login, authorizationCode: "", identityToken: "jwt")
    }
    try await api.completeApple(login, authorizationCode: "auth-code", identityToken: "id-jwt")
    #expect(try await api.claimLogin(.apple, authorization: login) == session)

    let link = try await api.startBinding(.apple, bearer: session)
    try await api.completeApple(link, authorizationCode: "bind-code", identityToken: "bind-jwt")
    #expect(try await api.claimBinding(.apple, authorization: link, bearer: session))
    #expect(try await api.providers(bearer: session) == [.github, .wechat, .apple])

    var forgotten = false
    await #expect(throws: CloudAccountAPI.Failure.unavailable) {
        try await api.deleteAccount(bearer: session) { forgotten = true }
    }
    #expect(!forgotten)

    try await api.deleteAccount(bearer: session) { forgotten = true }
    #expect(forgotten)

    let requests = await fixture.requests
    #expect(requests.map { $0.url?.path } == [
        "/v1/account-auth/login/start", "/v1/account-auth/apple/ios/complete", "/v1/account-auth/login/claim",
        "/v1/account-auth/bind/start", "/v1/account-auth/apple/ios/complete", "/v1/account-auth/bind/claim",
        "/v1/account-auth/identities", "/v1/account-auth/account", "/v1/account-auth/account",
    ])
    #expect(requests.last?.httpMethod == "DELETE")
    #expect(requests.last?.value(forHTTPHeaderField: "Authorization") == "Bearer \(session)")
    let startBody = try #require(requests[0].httpBody)
    #expect(try JSONSerialization.jsonObject(with: startBody) as? [String: String] == ["channel": "apple_ios"])
    let completeBody = try #require(requests[1].httpBody)
    #expect(try JSONSerialization.jsonObject(with: completeBody) as? [String: String] == [
        "id": id.uppercased(),
        "authorization_code": "auth-code",
        "identity_token": "id-jwt",
    ])
}

@Test func profileIdentitiesAndPrimarySwitchDecodeCloudPayloads() async throws {
    let accountId = UUID(uuidString: "00000000-0000-0000-0000-000000000042")!
    let session = String(repeating: "s", count: 43)
    let fixture = CloudFixture([
        .init(status: 200, body: """
        {
          "account_id": "\(accountId.uuidString)",
          "name": "The Octocat",
          "avatar_url": "https://avatars.githubusercontent.com/u/42",
          "primary_provider": "github"
        }
        """),
        .init(status: 200, body: """
        {
          "providers": ["github", "apple"],
          "primary_provider": "github",
          "identities": [
            {
              "provider": "github",
              "display_name": "The Octocat",
              "avatar_url": "https://avatars.githubusercontent.com/u/42",
              "is_primary": true
            },
            {
              "provider": "apple",
              "display_name": "Octo Apple",
              "avatar_url": null,
              "is_primary": false
            }
          ]
        }
        """),
        .init(status: 200, body: """
        {
          "primary_provider": "apple",
          "name": "Octo Apple",
          "avatar_url": null
        }
        """),
    ])
    let api = CloudAccountAPI(origin: URL(string: "https://accounts.example.com")!) { try await fixture.send($0) }

    let profile = try await api.profile(bearer: session)
    #expect(profile.accountId == accountId)
    #expect(profile.displayName == "The Octocat")
    #expect(profile.validAvatarURL?.absoluteString == "https://avatars.githubusercontent.com/u/42")
    #expect(profile.primaryProvider == .github)

    let identities = try await api.identities(bearer: session)
    #expect(identities.providers == [.github, .apple])
    #expect(identities.primaryProvider == .github)
    #expect(identities.identities?.count == 2)
    #expect(identities.identities?[0].isPrimary == true)
    #expect(identities.identities?[1].displayName == "Octo Apple")

    let updated = try await api.setPrimaryIdentity(.apple, bearer: session)
    #expect(updated.primaryProvider == .apple)
    #expect(updated.name == "Octo Apple")
    #expect(updated.avatarUrl == nil)

    let requests = await fixture.requests
    #expect(requests.map { $0.url?.path } == [
        "/v1/me",
        "/v1/account-auth/identities",
        "/v1/account-auth/primary-identity",
    ])
    #expect(requests[2].httpMethod == "PUT")
    let switchBody = try #require(requests[2].httpBody)
    #expect(try JSONSerialization.jsonObject(with: switchBody) as? [String: String] == ["provider": "apple"])
}
