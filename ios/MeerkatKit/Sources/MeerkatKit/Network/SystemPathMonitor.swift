import Foundation
import Network

/// `NWPathMonitor`, reduced to what reconnecting needs.
public struct SystemPathMonitor: NetworkPathMonitoring {
    public init() {}

    public func paths() -> AsyncStream<NetworkPath> {
        AsyncStream { continuation in
            let monitor = NWPathMonitor()
            monitor.pathUpdateHandler = { path in
                continuation.yield(NetworkPath(
                    isSatisfied: path.status == .satisfied,
                    // Wi-Fi, Ethernet or a VPN tunnel can reach a LAN address; cellular alone can't.
                    reachesLocalNetwork: path.availableInterfaces.contains { $0.type != .cellular && $0.type != .loopback }))
            }
            continuation.onTermination = { _ in monitor.cancel() }
            monitor.start(queue: DispatchQueue(label: "meerkat.path"))
        }
    }
}
