import SwiftUI
import Network
@main struct ProbeApp: App {
    init() {
        if ProcessInfo.processInfo.arguments.contains("--debug-network") { setLogLevel(level: .debug) }
    }
    var body: some Scene { WindowGroup { ProbeView() } }
}
struct ProbeView: View {
    @Environment(\.scenePhase) private var scenePhase
    @State private var bootstrap = ""
    @State private var status = "Ready"
    @State private var running = false
    @State private var configuration: Config?
    @State private var network = "unknown"
    @State private var monitor = NWPathMonitor()
    @State private var lifecycleEnabled = false
    @State private var lifecycleRunning = false
    @State private var lifecycleGeneration = 0
    @State private var lifecycleTask: Task<Void, Never>?
    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Meerkat Connectivity Probe").font(.headline)
            TextField("Bootstrap URL", text: $bootstrap).textInputAutocapitalization(.never).autocorrectionDisabled()
            Button("Run 1 MiB probe") { Task { await run() } }.disabled(running)
            ScrollView { Text(status).font(.system(.caption, design: .monospaced)).textSelection(.enabled) }
        }.padding().task {
            monitor.pathUpdateHandler = { path in
                let kind = path.usesInterfaceType(.wifi) ? "wifi" : path.usesInterfaceType(.cellular) ? "cellular" : "other"
                Task { @MainActor in network = "\(kind)/\(path.status)" }
            }
            monitor.start(queue: .main)
            let args = ProcessInfo.processInfo.arguments
            if args.contains("--performance-auto") {
                do { status = try await checkPerformance() }
                catch { status = "FAIL performance: \(error)" }
                save(status); return
            }
            if args.contains("--lifecycle-auto") {
                lifecycleEnabled = true
                startLifecycle()
                return
            }
            if args.contains("--explicit-cancel-auto") || args.contains("--full-cancel-auto") {
                do {
                    status = try await checkExplicitCancellation(hostID: TestIdentity.host)
                    save(status)
                    if args.contains("--full-cancel-auto") {
                        for kind in ["dial", "write", "background"] {
                            status = try await checkFailureCleanup(hostID: TestIdentity.host, kind: kind)
                            save(status)
                        }
                    }
                }
                catch { status = "FAIL explicit cancellation: \(error)" }
                save(status); return
            }
            if args.contains("--cancel-auto") {
                do { status = try await checkSwiftCancellation(hostID: TestIdentity.host) }
                catch { status = "FAIL cancellation probe: \(error)" }
                save(status); return
            }
            if let i = args.firstIndex(of: "--direct"), args.count > i+2 {
                bootstrap="https://api.creativeresolve.net:18443/"
                configuration=Config(id:args[i+1],relay:nil,addresses:[args[i+2]],resultURL:nil,secretKey:TestIdentity.key)
                await run(); return
            }
            if args.contains("--public-auto") {
                bootstrap="https://api.creativeresolve.net:18443/"
                configuration=Config(id:TestIdentity.host,relay:bootstrap,addresses:[],resultURL:nil,secretKey:TestIdentity.key)
                await run(); return
            }
            if let i = args.firstIndex(of: "--bootstrap"), args.count > i+1 { bootstrap=args[i+1]; await run() }
        }.onChange(of: scenePhase) { _, phase in
            guard lifecycleEnabled else { return }
            if phase == .background {
                save("LIFECYCLE_BACKGROUND generation=\(lifecycleGeneration) time=\(Date().ISO8601Format())")
                lifecycleTask?.cancel()
            } else if phase == .active { startLifecycle() }
        }
    }
    func startLifecycle() {
        guard !lifecycleRunning else { return }
        lifecycleRunning = true
        lifecycleGeneration += 1
        let generation = lifecycleGeneration
        lifecycleTask = Task {
            defer { lifecycleRunning = false }
            do {
                let result = try await checkBackgroundCancellation {
                    status = "READY lifecycle generation=\(generation); return to Home for 15 seconds, then reopen"
                    save("LIFECYCLE_READY generation=\(generation) time=\(Date().ISO8601Format())")
                }
                status = result
                save("\(result) generation=\(generation) time=\(Date().ISO8601Format())")
            } catch {
                status = "FAIL lifecycle generation=\(generation): \(error)"
                save(status)
            }
        }
    }
    func run() async {
        running=true;status="Connecting…"
        save("RUNNING \(Date().ISO8601Format()) network=\(network)")
        defer { running=false }
        do {
            save(try verifyBindingFixture(Data(bindingFixtureJSON.utf8)))
            guard let url=URL(string:bootstrap) else { throw URLError(.badURL) }
            let c: Config
            if let cached=configuration { c=cached } else {
                let (data,_)=try await URLSession.shared.data(from:url)
                c=try JSONDecoder().decode(Config.self,from:data);configuration=c
            }
            let paced = ProcessInfo.processInfo.arguments.contains("--sustain")
            let result=try await runProbe(hostID:c.id,relay:c.relay,addresses:c.addresses, bytes: paced ? 16*1_048_576 : 1_048_576, secretKey:c.secretKey, qadPort: ProcessInfo.processInfo.arguments.contains("--qad") ? 18443 : nil, paced: paced) { value in
                let line="\(value) network=\(network)"
                status=line; save(line)
            }
            status=result; save(result)
            print("PROBE_RESULT \(result)")
            let output=FileManager.default.urls(for:.documentDirectory,in:.userDomainMask)[0].appendingPathComponent("result.txt")
            try result.write(to:output,atomically:true,encoding:.utf8)
            if let resultURL=c.resultURL, let u=URL(string:resultURL) {
                var req=URLRequest(url:u);req.httpMethod="POST";req.httpBody=Data(result.utf8)
                req.timeoutInterval=3
                _=try? await URLSession.shared.data(for:req)
            }
        } catch {
            status="FAIL \(Date().ISO8601Format()) \(error)";save(status);print("PROBE_RESULT \(status)")
            let output=FileManager.default.urls(for:.documentDirectory,in:.userDomainMask)[0].appendingPathComponent("result.txt")
            try? status.write(to:output,atomically:true,encoding:.utf8)
        }
    }
    func save(_ value: String) {
        let directory=FileManager.default.urls(for:.documentDirectory,in:.userDomainMask)[0]
        try? value.write(to:directory.appendingPathComponent("result.txt"),atomically:true,encoding:.utf8)
        let log=directory.appendingPathComponent("events.log")
        if !FileManager.default.fileExists(atPath:log.path) { FileManager.default.createFile(atPath:log.path,contents:nil) }
        if let handle=try? FileHandle(forWritingTo:log) {
            defer { try? handle.close() }; try? handle.seekToEnd(); try? handle.write(contentsOf:Data((value+"\n").utf8))
        }
    }
    struct Config: Decodable { let id:String; let relay:String?;let addresses:[String];let resultURL:String?;let secretKey:Data? }
}
