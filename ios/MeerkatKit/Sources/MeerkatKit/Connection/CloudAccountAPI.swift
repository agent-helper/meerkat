import Foundation

/// The hosted account connection uses its own bearer and never uses a Host pairing.
public struct CloudAccountAPI: Sendable {
    public enum Provider: String, Codable, Sendable {
        case github, wechat, apple

        var channel: String {
            switch self {
            case .github: "github"
            case .wechat: "wechat_ios"
            case .apple: "apple_ios"
            }
        }
    }

    public struct Authorization: Decodable, Sendable {
        public let id: UUID
        public let claimToken: String
        public let browserUrl: URL?
        public let state: String?
        public let nonce: String?
        public let expiresIn: Int
    }

    public struct Profile: Decodable, Equatable, Sendable {
        public let accountId: UUID
        public let name: String?
        public let avatarUrl: String?
        public let primaryProvider: Provider?

        public var displayName: String? {
            let trimmed = name?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            return trimmed.isEmpty ? nil : trimmed
        }

        public var validAvatarURL: URL? {
            guard let raw = avatarUrl?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !raw.isEmpty,
                  let url = URL(string: raw),
                  url.scheme == "https",
                  url.host != nil else {
                return nil
            }
            return url
        }
    }

    public struct LinkedIdentity: Decodable, Equatable, Sendable {
        public let provider: Provider
        public let displayName: String?
        public let avatarUrl: String?
        public let isPrimary: Bool
    }

    public struct IdentitiesResponse: Decodable, Equatable, Sendable {
        public let providers: [Provider]
        public let primaryProvider: Provider?
        public let identities: [LinkedIdentity]?
    }

    public struct PrimaryIdentityResult: Decodable, Equatable, Sendable {
        public let primaryProvider: Provider
        public let name: String?
        public let avatarUrl: String?
    }

    public enum Failure: Error, Equatable {
        case invalidResponse, unauthorized, expired, identityConflict, denied, missingUnionID
        case throttled, unavailable, status(Int)
    }

    private struct Channel: Encodable { let channel: String }
    private struct MobileCode: Encodable { let id: String; let code: String; let state: String }
    private struct AppleCode: Encodable {
        let id: String
        let authorizationCode: String
        let identityToken: String
        let displayName: String?
    }
    private struct BindingClaim: Encodable { let claimToken: String }
    private struct PrimaryIdentityRequest: Encodable { let provider: Provider }
    private struct BindingResult: Decodable { let provider: Provider }
    private struct Session: Decodable { let accessToken: String }
    private struct Fault: Decodable { let error: String }

    let origin: URL
    private let send: @Sendable (URLRequest) async throws -> (Data, HTTPURLResponse)

    public init(origin: URL) {
        self.init(origin: origin) { request in
            let (data, response) = try await URLSession.shared.data(for: request, delegate: NoRedirects())
            guard let http = response as? HTTPURLResponse else { throw Failure.invalidResponse }
            return (data, http)
        }
    }

    init(origin: URL, send: @escaping @Sendable (URLRequest) async throws -> (Data, HTTPURLResponse)) {
        self.origin = origin
        self.send = send
    }

    public func startLogin(_ provider: Provider) async throws -> Authorization {
        if provider == .github {
            return try await start("v1/login/start", provider: provider, bearer: nil, body: nil)
        }
        return try await start("v1/account-auth/login/start", provider: provider, bearer: nil,
                               body: encode(Channel(channel: provider.channel)))
    }

    public func startBinding(_ provider: Provider, bearer: String) async throws -> Authorization {
        try await start("v1/account-auth/bind/start", provider: provider, bearer: bearer,
                        body: encode(Channel(channel: provider.channel)))
    }

    private func start(_ path: String, provider: Provider, bearer: String?, body: Data?) async throws -> Authorization {
        let reply = try await request(path, method: "POST", bearer: bearer, body: body)
        let authorization = try decode(Authorization.self, reply)
        guard validToken(authorization.claimToken), authorization.expiresIn > 0 else {
            throw Failure.invalidResponse
        }
        switch provider {
        case .wechat:
            guard let state = authorization.state, !state.isEmpty, state.utf8.count <= 1024,
                  authorization.browserUrl == nil else { throw Failure.invalidResponse }
        case .apple:
            guard let nonce = authorization.nonce, !nonce.isEmpty, nonce.utf8.count <= 1024,
                  authorization.browserUrl == nil else { throw Failure.invalidResponse }
        case .github:
            _ = try browserURL(for: authorization, binding: bearer != nil)
        }
        return authorization
    }

    public func browserURL(for authorization: Authorization, binding: Bool) throws -> URL {
        guard let url = authorization.browserUrl,
              var browser = URLComponents(url: url, resolvingAgainstBaseURL: false),
              browser.scheme == origin.scheme, browser.host == origin.host, browser.port == origin.port,
              browser.user == nil, browser.password == nil, browser.fragment == nil,
              browser.percentEncodedPath == (binding ? "/v1/account-auth/browser" : "/v1/login/browser"),
              let items = browser.queryItems, items.count == 1, items[0].name == "id",
              let id = items[0].value, UUID(uuidString: id) == authorization.id else {
            throw Failure.invalidResponse
        }
        if !binding { browser.queryItems?.append(URLQueryItem(name: "return_to", value: "ios")) }
        guard let result = browser.url else { throw Failure.invalidResponse }
        return result
    }

    public func completeWeChat(_ authorization: Authorization, code: String, state: String) async throws {
        guard !code.isEmpty, state == authorization.state else { throw Failure.invalidResponse }
        _ = try await request("v1/account-auth/wechat/ios/complete", method: "POST",
                              bearer: authorization.claimToken,
                              body: encode(MobileCode(id: authorization.id.uuidString,
                                                      code: code, state: state)), expected: 204)
    }

    public func completeApple(
        _ authorization: Authorization,
        authorizationCode: String,
        identityToken: String,
        displayName: String? = nil
    ) async throws {
        guard !authorizationCode.isEmpty, !identityToken.isEmpty else { throw Failure.invalidResponse }
        let trimmedName = displayName?.trimmingCharacters(in: .whitespacesAndNewlines)
        let normalizedName = (trimmedName?.isEmpty == false) ? trimmedName : nil
        _ = try await request(
            "v1/account-auth/apple/ios/complete",
            method: "POST",
            bearer: authorization.claimToken,
            body: encode(AppleCode(
                id: authorization.id.uuidString,
                authorizationCode: authorizationCode,
                identityToken: identityToken,
                displayName: normalizedName
            )),
            expected: 204
        )
    }

    public func claimLogin(_ provider: Provider, authorization: Authorization) async throws -> String? {
        let path = provider == .github ? "v1/login/claim" : "v1/account-auth/login/claim"
        let reply = try await request(path, method: "POST", id: authorization.id,
                                      bearer: authorization.claimToken, pending: true)
        guard let data = reply else { return nil }
        let token = try decode(Session.self, data).accessToken
        guard validToken(token) else { throw Failure.invalidResponse }
        return token
    }

    public func claimBinding(_ provider: Provider, authorization: Authorization, bearer: String) async throws -> Bool {
        let reply = try await request("v1/account-auth/bind/claim", method: "POST", id: authorization.id,
                                      bearer: bearer, body: encode(BindingClaim(claimToken: authorization.claimToken)),
                                      pending: true)
        guard let reply else { return false }
        guard try decode(BindingResult.self, reply).provider == provider else { throw Failure.invalidResponse }
        return true
    }

    public func profile(bearer: String) async throws -> Profile {
        try decode(Profile.self, await request("v1/me", bearer: bearer))
    }

    public func accountID(bearer: String) async throws -> UUID {
        try await profile(bearer: bearer).accountId
    }

    public func identities(bearer: String) async throws -> IdentitiesResponse {
        try decode(IdentitiesResponse.self, await request("v1/account-auth/identities", bearer: bearer))
    }

    public func providers(bearer: String) async throws -> [Provider] {
        try await identities(bearer: bearer).providers
    }

    public func setPrimaryIdentity(_ provider: Provider, bearer: String) async throws -> PrimaryIdentityResult {
        try decode(
            PrimaryIdentityResult.self,
            await request(
                "v1/account-auth/primary-identity",
                method: "PUT",
                bearer: bearer,
                body: encode(PrimaryIdentityRequest(provider: provider))
            )
        )
    }

    public func revoke(bearer: String) async throws {
        _ = try await request("v1/logout", method: "POST", bearer: bearer, expected: 204, acceptUnauthorized: true)
    }

    @MainActor
    public func signOut(bearer: String, forgetCredential: () throws -> Void) async throws {
        try await revoke(bearer: bearer)
        try forgetCredential()
    }

    @MainActor
    public func deleteAccount(bearer: String, forgetCredential: () throws -> Void) async throws {
        _ = try await request("v1/account-auth/account", method: "DELETE", bearer: bearer, expected: 204)
        try forgetCredential()
    }

    private func request(
        _ path: String, method: String = "GET", id: UUID? = nil, bearer: String? = nil,
        body: Data? = nil, expected: Int = 200, pending: Bool = false, acceptUnauthorized: Bool = false
    ) async throws -> Data? {
        guard var components = URLComponents(url: origin.appending(path: path), resolvingAgainstBaseURL: false)
        else { throw Failure.invalidResponse }
        if let id { components.queryItems = [URLQueryItem(name: "id", value: id.uuidString)] }
        guard let url = components.url else { throw Failure.invalidResponse }
        var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 20)
        request.httpMethod = method
        if let bearer { request.setValue("Bearer \(bearer)", forHTTPHeaderField: "Authorization") }
        if let body {
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = body
        }
        let (data, response) = try await send(request)
        guard response.url == url, data.count <= 1_048_576 else { throw Failure.invalidResponse }
        if response.statusCode == expected || (acceptUnauthorized && response.statusCode == 401) { return data }
        switch response.statusCode {
        case 202 where pending: return nil
        case 401: throw Failure.unauthorized
        case 409: throw Failure.identityConflict
        case 410: throw Failure.expired
        case 422:
            switch (try? decode(Fault.self, data))?.error {
            case "authorization_denied": throw Failure.denied
            case "unionid_unavailable": throw Failure.missingUnionID
            default: throw Failure.status(422)
            }
        case 429: throw Failure.throttled
        case 503: throw Failure.unavailable
        default: throw Failure.status(response.statusCode)
        }
    }

    private func encode(_ body: some Encodable) throws -> Data {
        let encoder = JSONEncoder()
        encoder.keyEncodingStrategy = .convertToSnakeCase
        return try encoder.encode(body)
    }

    private func decode<T: Decodable>(_ type: T.Type, _ data: Data?) throws -> T {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        guard let data, let decoded = try? decoder.decode(type, from: data) else { throw Failure.invalidResponse }
        return decoded
    }

    private func validToken(_ value: String) -> Bool {
        value.utf8.count == 43 && value.utf8.allSatisfy {
            (65...90).contains($0) || (97...122).contains($0) || (48...57).contains($0) || $0 == 45 || $0 == 95
        }
    }
}

private final class NoRedirects: NSObject, URLSessionTaskDelegate {
    func urlSession(
        _ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
        newRequest request: URLRequest, completionHandler: @escaping @Sendable (URLRequest?) -> Void
    ) {
        completionHandler(nil)
    }
}
