import Foundation
import CryptoKit

// Compiled with the pinned official IrohLib.swift and native XCFramework.
func runProbe(hostID: String, relay: String?, addresses: [String], bytes: Int = 1_048_576, secretKey: Data? = nil, qadPort: UInt16? = nil, paced: Bool = false, progress: ((String) async -> Void)? = nil) async throws -> String {
    let mode = try relay.map { url in
        let map = RelayMap.empty()
        try map.insert(config: RelayConfig(url: url, quicPort: qadPort))
        return RelayMode.custom(map: map)
    }
    let endpoint = try await Endpoint.bind(options: EndpointOptions(preset: presetMinimal(), disablePortMapping: true, secretKey: secretKey, alpns: [Data("meerkat-probe/1".utf8)], relayMode: mode))
    let watchdog = Task {
        do { try await Task.sleep(for: .seconds(paced ? 420 : 60)) }
        catch { return }
        try? await endpoint.close()
    }
    defer { watchdog.cancel() }
    do {
        let addr = EndpointAddr(id: try EndpointId.fromString(s: hostID), relayUrl: relay, addresses: addresses)
        let conn = try await endpoint.connect(addr: addr, alpn: Data("meerkat-probe/1".utf8))
        let initialPaths = String(describing: conn.paths())
        // Allow asynchronous hole punching to settle before this short transfer.
        if qadPort != nil { try await Task.sleep(for: .seconds(15)) }
        print("PROBE_LOCAL_ADDR \(endpoint.addr())")
        let bi = try await conn.openBi()
        let tx = bi.send(), rx = bi.recv()
        var done = 0
        var digest = SHA256()
        while done < bytes {
            let n = min(65_536, bytes - done)
            var length = UInt32(n).bigEndian
            try await tx.writeAll(buf: withUnsafeBytes(of: &length) { Data($0) })
            let payload = Data((done..<done+n).map { UInt8($0 % 251) })
            try await tx.writeAll(buf: payload)
            let header = try await rx.readExact(size: 4)
            let echoed = header.reduce(UInt32(0)) { ($0 << 8) | UInt32($1) }
            guard echoed == n else { throw NSError(domain: "length mismatch", code: 1) }
            let got = try await rx.readExact(size: UInt32(n))
            guard got == payload else { throw NSError(domain: "payload mismatch", code: 2) }
            digest.update(data: got)
            done += n
            if paced {
                await progress?("PROGRESS time=\(Date().ISO8601Format()) bytes=\(done) paths=\(conn.paths())")
                try await Task.sleep(for: .seconds(1))
            }
        }
        try await tx.writeAll(buf: Data(repeating: 0, count: 4))
        try await tx.finish()
        let peerExporter = try await rx.readExact(size: 32)
        let label = Data("meerkat-probe".utf8), context = Data("v1".utf8)
        let exporter = try conn.exportKeyingMaterial(label: label, context: context, length: 32)
        guard exporter == peerExporter else { throw NSError(domain: "exporter mismatch", code: 3) }
        let other = try conn.exportKeyingMaterial(label: label, context: Data("wrong-context".utf8), length: 32)
        guard other != exporter else { throw NSError(domain: "exporter context not bound", code: 4) }
        let paths = String(describing: conn.paths())
        try conn.close(errorCode: 0, reason: Data("probe done".utf8))
        try await endpoint.close()
        return "PASS time=\(Date().ISO8601Format()) bytes=\(done) sha256=\(digest.finalize().map { String(format: "%02x", $0) }.joined()) initialPaths=\(initialPaths) paths=\(paths) exporter=MATCH context_separation=PASS"
    } catch {
        try? await endpoint.close()
        throw error
    }
}
