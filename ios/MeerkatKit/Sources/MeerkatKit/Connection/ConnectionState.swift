import Foundation

/// What the connection screen shows.
public enum ConnectionPhase: Equatable, Sendable {
    case unpaired(UnpairedNotice?)
    case pairing(hostName: String)
    case connecting(hostName: String)
    /// Back from the background, getting the connection it had again. Screens
    /// keep looking connected; it turns into `connecting` if it takes long.
    case resuming(hostName: String)
    case connected(hostName: String)
    case disconnected(hostName: String, reason: DisconnectReason)

    /// What screens show; requests still wait for `connected`.
    public var looksConnected: Bool {
        switch self {
        case .connected, .resuming: true
        case .unpaired, .pairing, .connecting, .disconnected: false
        }
    }

    /// The same phase of the current computer, now called `name` on this phone. A pairing
    /// is of another computer, and keeps its name.
    func named(_ name: String) -> ConnectionPhase {
        switch self {
        case .connecting: .connecting(hostName: name)
        case .resuming: .resuming(hostName: name)
        case .connected: .connected(hostName: name)
        case let .disconnected(_, reason): .disconnected(hostName: name, reason: reason)
        case .unpaired, .pairing: self
        }
    }
}

/// Why the phone is no longer paired, shown once.
public enum UnpairedNotice: Equatable, Sendable {
    case revoked(hostName: String)
    case authFailed
    case forgotten
}

public enum DisconnectReason: Equatable, Sendable {
    case hostNotFound
    /// The computer turned remote control off or quit Meerkat.
    case remoteDisabled
    case relayUnavailable
    case identityMismatch
    case credentialsMissing
    case credentialsUnavailable
    case incompatibleHost

    /// Only the user can clear it; otherwise the phone keeps trying until the computer is back.
    public var needsUserAction: Bool {
        switch self {
        case .identityMismatch, .credentialsMissing, .credentialsUnavailable, .incompatibleHost: true
        case .hostNotFound, .remoteDisabled, .relayUnavailable: false
        }
    }
}

/// Why a scan didn't pair; the screen it started from stays as it was.
public enum PairingFailure: Equatable, Sendable, Identifiable {
    case codeRejected
    case identityMismatch
    case unreachable
    case storageFailed
    case incompatibleHost
    case relayUnavailable

    public var id: Self { self }
}
