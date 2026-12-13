import Foundation
import MeerkatIroh
import Security

struct ManagedConnection: Equatable, Sendable {
    let origin: String
    let deploymentID: String

    init(origin: String, deploymentID: String) throws {
        guard origin.utf8.count <= 512, !origin.contains("%"), try normalizeRelay(origin) == origin + "/",
              Self.validToken(deploymentID, limit: 128) else { throw PairingLinkError.malformed }
        self.origin = origin
        self.deploymentID = deploymentID
    }

    static func validToken(_ value: String, limit: Int) -> Bool {
        (1...limit).contains(value.utf8.count) && value.utf8.allSatisfy {
            (48...57).contains($0) || (65...90).contains($0) || (97...122).contains($0) || $0 == 45 || $0 == 95
        }
    }
}

struct ManagedInvitation: Equatable, Sendable {
    let configuration: ManagedConnection
    let ticket: String?

    init(encoded: String) throws {
        let json = try StrictJSON.parse(Data.decodeBase64URL(encoded), limit: 2048)
        guard case let .object(fields) = json else { throw PairingLinkError.malformed }
        let root = try json.object(keys: fields["ticket"] == nil ? ["origin", "deployment_id"] : ["origin", "deployment_id", "ticket"])
        configuration = try ManagedConnection(origin: root["origin"]!.string(), deploymentID: root["deployment_id"]!.string())
        if let value = root["ticket"], case .null = value {
            ticket = nil
        } else {
            ticket = try root["ticket"]?.string()
        }
        if let ticket, !ManagedConnection.validToken(ticket, limit: 256) { throw PairingLinkError.malformed }
    }
}

struct ManagedRoute: Sendable {
    let addresses: [HostAddress]
    let relays: [String]
    let revision: UInt64

    static func verify(_ response: Data, configuration: ManagedConnection, endpoint: Data,
                       minimumRevision: UInt64, now: Date = Date()) throws -> Self {
        let root = try StrictJSON.parse(response, limit: 16 * 1024).object(keys: ["record", "signature"])
        let record = try root["record"]!.string()
        let signature = try Signature.fromBytes(bytes: Data.decodeBase64URL(root["signature"]!.string(), count: 64))
        let id = try EndpointId.fromBytes(bytes: endpoint)
        let transcript = ["meerkat-managed-route-v1", configuration.origin, configuration.deploymentID, record]
        try id.verify(message: Data(transcript.joined(separator: "\n").utf8), signature: signature)
        let fields = try StrictJSON.parse(Data.decodeBase64URL(record), limit: 8192)
            .object(keys: ["endpoint_id", "revision", "expires_unix_ms", "direct", "relays"])
        let revision = try fields["revision"]!.integer()
        let expiry = try fields["expires_unix_ms"]!.integer()
        let nowMS = now.timeIntervalSince1970 * 1000
        guard try fields["endpoint_id"]!.string() == ManagedControl.endpointHex(endpoint),
              revision > 0, revision >= minimumRevision, Double(expiry) > nowMS, Double(expiry) - nowMS <= 120_000 else {
            throw PairingLinkError.malformed
        }
        let direct = try fields["direct"]!.array()
        guard direct.count <= 8 else { throw PairingLinkError.malformed }
        let addresses = try direct.map { try PeerPairingLink.directAddress($0.string()) }
        let relays = try PeerHostRecord.relays(fields["relays"]!)
        guard Set(addresses).count == addresses.count, !addresses.isEmpty || !relays.isEmpty else { throw PairingLinkError.malformed }
        return Self(addresses: addresses, relays: relays, revision: revision)
    }
}

struct ManagedControl: Sendable {
    enum Error: Swift.Error { case unavailable }
    private let send: @Sendable (URLRequest, URLSession) async throws -> Data

    init(send: @escaping @Sendable (URLRequest, URLSession) async throws -> Data = readResponse) {
        self.send = send
    }

    final class RelaySessionDelegate: NSObject, URLSessionTaskDelegate {
        let origin: URL
        let root: Data?
        init(origin: URL, root: Data?) {
            self.origin = origin
            self.root = root
        }

        func urlSession(_ session: URLSession, didReceive challenge: URLAuthenticationChallenge,
                        completionHandler: @escaping @Sendable (URLSession.AuthChallengeDisposition, URLCredential?) -> Void) {
            let space = challenge.protectionSpace
            guard space.authenticationMethod == NSURLAuthenticationMethodServerTrust, root != nil else {
                completionHandler(.performDefaultHandling, nil)
                return
            }
            guard let trust = space.serverTrust, accepts(trust: trust, space: space) else {
                completionHandler(.cancelAuthenticationChallenge, nil)
                return
            }
            completionHandler(.useCredential, URLCredential(trust: trust))
        }

        func accepts(trust: SecTrust, space: URLProtectionSpace) -> Bool {
            let brackets = CharacterSet(charactersIn: "[]")
            guard let root, !space.isProxy(), space.protocol?.lowercased() == "https",
                  let host = origin.host(percentEncoded: false),
                  host.trimmingCharacters(in: brackets).lowercased() == space.host.trimmingCharacters(in: brackets).lowercased(),
                  space.port == (origin.port ?? 443),
                  let ca = SecCertificateCreateWithData(nil, root as CFData),
                  SecTrustSetAnchorCertificates(trust, [ca] as CFArray) == errSecSuccess,
                  SecTrustSetAnchorCertificatesOnly(trust, true) == errSecSuccess else { return false }
            // URLSession's server trust already carries its TLS policy with the
            // requested hostname or IP. Only the permitted anchor changes.
            return SecTrustEvaluateWithError(trust, nil)
        }

        func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                        newRequest request: URLRequest, completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
            completionHandler(nil)
        }
    }

    static func endpointHex(_ endpoint: Data) -> String { endpoint.map { String(format: "%02x", $0) }.joined() }

    private func post(_ fields: [String: String], origin: String, operation: String, session: URLSession) async throws -> Data {
        guard let url = URL(string: origin + "/v1/managed/" + operation) else { throw Error.unavailable }
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = try JSONEncoder().encode(fields)
        return try await send(request, session)
    }

    private static func readResponse(_ request: URLRequest, _ session: URLSession) async throws -> Data {
        let (bytes, response) = try await session.bytes(for: request)
        guard let response = response as? HTTPURLResponse, (200..<300).contains(response.statusCode),
              response.expectedContentLength <= 16 * 1024 else { throw Error.unavailable }
        var data = Data()
        for try await byte in bytes {
            guard data.count < 16 * 1024 else { throw Error.unavailable }
            data.append(byte)
        }
        return data
    }

    private func request(_ configuration: ManagedConnection, operation: String, fields: [String: String],
                         secret: Data) async throws -> Data {
        let options = URLSessionConfiguration.ephemeral
        options.timeoutIntervalForRequest = 4
        options.timeoutIntervalForResource = 4
        options.requestCachePolicy = .reloadIgnoringLocalCacheData
        options.httpShouldSetCookies = false
        options.urlCredentialStorage = nil
        guard let origin = URL(string: configuration.origin) else { throw Error.unavailable }
        let trustedRoot = try RelayTrustStore.shared.certificates()[configuration.origin]
        if trustedRoot != nil {
            // A nil dictionary inherits the system proxy settings. Override
            // those settings for this private origin only.
            options.connectionProxyDictionary = [:]
        }
        let session = URLSession(configuration: options, delegate: RelaySessionDelegate(origin: origin, root: trustedRoot), delegateQueue: nil)
        defer { session.invalidateAndCancel() }
        let key = try SecretKey.fromBytes(bytes: secret)
        let endpoint = Self.endpointHex(key.public().toBytes())
        let challenge = try await post(["endpoint_id": endpoint], origin: configuration.origin, operation: "challenge", session: session)
        let root = try StrictJSON.parse(challenge, limit: 1024).object(keys: ["nonce", "deployment_id"])
        let nonce = try root["nonce"]!.string()
        guard try root["deployment_id"]!.string() == configuration.deploymentID else { throw Error.unavailable }
        _ = try Data.decodeBase64URL(nonce, count: 32)
        let payload = try JSONEncoder().encode(fields).base64URLEncoded
        let transcript = ["meerkat-managed-v1", configuration.origin, configuration.deploymentID, operation, endpoint, nonce, payload]
        let signature = key.sign(message: Data(transcript.joined(separator: "\n").utf8)).toBytes().base64URLEncoded
        return try await post(["endpoint_id": endpoint, "nonce": nonce, "payload": payload, "signature": signature],
                              origin: configuration.origin, operation: operation, session: session)
    }

    func redeem(_ ticket: String, configuration: ManagedConnection, endpoint: Data, secret: Data) async throws {
        _ = try await request(configuration, operation: "redeem",
            fields: ["ticket": ticket, "host_endpoint_id": Self.endpointHex(endpoint)], secret: secret)
    }

    func lookup(_ configuration: ManagedConnection, endpoint: Data, minimumRevision: UInt64, secret: Data) async throws -> ManagedRoute {
        let response = try await request(configuration, operation: "lookup",
            fields: ["host_endpoint_id": Self.endpointHex(endpoint)], secret: secret)
        return try ManagedRoute.verify(response, configuration: configuration, endpoint: endpoint, minimumRevision: minimumRevision)
    }
}
