import Foundation
@main struct CLI {
    static func main() async {
        let a = CommandLine.arguments
        guard a.count >= 3 else { print("usage: swift-probe ENDPOINT_ID RELAY_OR_- [DIRECT_ADDRESS]"); exit(2) }
        do {
            let result = try await runProbe(hostID: a[1], relay: a[2] == "-" ? nil : a[2], addresses: Array(a.dropFirst(3)))
            print(result)
        } catch { print("FAIL \(error)"); exit(1) }
    }
}
