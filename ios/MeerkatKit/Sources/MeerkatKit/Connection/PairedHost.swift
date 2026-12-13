import Foundation

public struct PairedHost: Equatable, Sendable {
    public var deviceID: String
    /// The computer's own name, as it reports it now.
    public var hostName: String
    public var role: HostRole = .controller
}
