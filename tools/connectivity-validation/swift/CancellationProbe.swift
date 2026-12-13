import Foundation
import Darwin

private actor CompletionFlag {
    var completed = false
    func finish() { completed = true }
}

// Real pending FFI dial to a bound UDP sink: no relay or external traffic.
func checkSwiftCancellation(hostID: String) async throws -> String {
    let fd = socket(AF_INET, SOCK_DGRAM, 0)
    guard fd >= 0 else { throw NSError(domain: "socket", code: Int(errno)) }
    defer { Darwin.close(fd) }
    var address = sockaddr_in()
    address.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
    address.sin_family = sa_family_t(AF_INET)
    address.sin_addr.s_addr = inet_addr("127.0.0.1")
    let bound = withUnsafePointer(to: &address) {
        $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.bind(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) }
    }
    guard bound == 0 else { throw NSError(domain: "bind", code: Int(errno)) }
    var length = socklen_t(MemoryLayout<sockaddr_in>.size)
    _ = withUnsafeMutablePointer(to: &address) {
        $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { getsockname(fd, $0, &length) }
    }
    let ep = try await Endpoint.bind(options: EndpointOptions(preset: presetMinimal(), bindAddr: "127.0.0.1:0", disablePortMapping: true, alpns: [Data("meerkat-probe/1".utf8)]))
    let peer = EndpointAddr(id: try EndpointId.fromString(s: hostID), relayUrl: nil, addresses: ["127.0.0.1:\(UInt16(bigEndian: address.sin_port))"])
    let flag = CompletionFlag()
    let pending = Task {
        _ = try? await ep.connect(addr: peer, alpn: Data("meerkat-probe/1".utf8))
        await flag.finish()
    }
    try await Task.sleep(for: .milliseconds(100))
    guard !(await flag.completed) else { throw NSError(domain: "dial was not pending", code: 1) }
    pending.cancel()
    try await Task.sleep(for: .seconds(1))
    let cancelled = await flag.completed
    let start = ContinuousClock.now
    try await ep.close()
    await pending.value
    return "\(cancelled ? "PASS" : "FAIL") Swift Task.cancel completed_within_1s=\(cancelled) explicit_close_duration=\(start.duration(to: .now)); socket/task inventory not asserted"
}

#if !os(iOS)
@main struct CancellationCLI {
    static func main() async throws {
        print(try await checkSwiftCancellation(hostID: CommandLine.arguments[1]))
    }
}
#endif
