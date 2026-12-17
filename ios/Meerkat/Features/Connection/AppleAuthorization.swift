import AuthenticationServices
import CryptoKit
import MeerkatKit
import UIKit

@MainActor
final class AppleAuthorization: NSObject {
    struct Credentials: Sendable {
        let authorizationCode: String
        let identityToken: String
        let displayName: String?
    }

    private var controller: ASAuthorizationController?
    private var result: CheckedContinuation<Credentials, any Error>?

    func authorize(nonce: String) async throws -> Credentials {
        try await withCheckedThrowingContinuation { continuation in
            let request = ASAuthorizationAppleIDProvider().createRequest()
            request.requestedScopes = [.fullName]
            request.nonce = Self.sha256Hex(nonce)
            let controller = ASAuthorizationController(authorizationRequests: [request])
            controller.delegate = self
            controller.presentationContextProvider = self
            self.controller = controller
            self.result = continuation
            controller.performRequests()
        }
    }

    private func finish(_ value: Result<Credentials, any Error>) {
        let continuation = result
        result = nil
        controller = nil
        continuation?.resume(with: value)
    }

    private static func sha256Hex(_ input: String) -> String {
        SHA256.hash(data: Data(input.utf8)).map { String(format: "%02x", $0) }.joined()
    }
}

extension AppleAuthorization: ASAuthorizationControllerDelegate {
    nonisolated func authorizationController(
        controller: ASAuthorizationController,
        didCompleteWithAuthorization authorization: ASAuthorization
    ) {
        let outcome: Result<Credentials, any Error>
        if let credential = authorization.credential as? ASAuthorizationAppleIDCredential,
           let codeData = credential.authorizationCode,
           let tokenData = credential.identityToken,
           let code = String(data: codeData, encoding: .utf8), !code.isEmpty,
           let token = String(data: tokenData, encoding: .utf8), !token.isEmpty {
            let displayName: String? = credential.fullName.flatMap { components in
                let formatted = PersonNameComponentsFormatter.localizedString(from: components, style: .default)
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                return formatted.isEmpty ? nil : formatted
            }
            outcome = .success(Credentials(
                authorizationCode: code,
                identityToken: token,
                displayName: displayName
            ))
        } else {
            outcome = .failure(CloudAccountAPI.Failure.invalidResponse)
        }
        Task { @MainActor in finish(outcome) }
    }

    nonisolated func authorizationController(
        controller: ASAuthorizationController,
        didCompleteWithError error: any Error
    ) {
        let outcome: Result<Credentials, any Error>
        if let authError = error as? ASAuthorizationError, authError.code == .canceled {
            outcome = .failure(CancellationError())
        } else {
            outcome = .failure(error)
        }
        Task { @MainActor in finish(outcome) }
    }
}

extension AppleAuthorization: ASAuthorizationControllerPresentationContextProviding {
    func presentationAnchor(for controller: ASAuthorizationController) -> ASPresentationAnchor {
        UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
            .first(where: { $0.activationState == .foregroundActive })?.keyWindow ?? ASPresentationAnchor()
    }
}
