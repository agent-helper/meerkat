import Foundation

/// An authenticated peer control connection carrying protobuf `Frame` messages.
public protocol Transport: AnyObject, Sendable {
    func send(_ data: Data) async throws
    /// The next binary message; `timeout == nil` waits as long as it takes.
    func receive(timeout: Duration?) async throws -> Data
    func close()
    /// The address the connection really reached, for showing how the computer was
    /// reached; nil when there is none to show (a relay, a test).
    var remoteAddress: String? { get }
}

public extension Transport {
    var remoteAddress: String? { nil }
}

public enum TransportError: Error, Equatable {
    /// The computer closed the connection.
    case closed
    case timedOut
    case failed(String)
}

// A typed-message transport owns pre-encoding admission. Wrappers preserve this
// boundary when delegating.
protocol PeerMessageTransport: Transport {
    func sendMessage(_ message: ClientMessage) async throws
}

// Product requests enter the peer encoder before any encoded Data exists.
// Test transports may use the existing standalone frame encoder.
extension Transport {
    func sendMessage(_ message: ClientMessage) async throws {
        if let peer = self as? any PeerMessageTransport { try await peer.sendMessage(message) }
        else {
            let frame = message.frame()
            guard frame.count <= MessageLimits.maximumWireBytes else { throw BridgeFailure.host("invalid_input") }
            try await send(frame)
        }
    }
}
