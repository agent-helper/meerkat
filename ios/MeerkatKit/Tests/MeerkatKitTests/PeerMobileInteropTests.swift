#if os(macOS)
import Foundation
import XCTest
@testable import MeerkatKit

/// Explicitly enabled real production Rust Host fixture. The fixture owns temp
/// config and has no provider runtime; mutation refusals are not execution proof.
@MainActor
final class PeerMobileInteropTests: XCTestCase {
    func testRealRustHostPairsCatalogInputApprovalRefusalsAndForegroundReconnectOnSameService() async throws {
        guard let binary = ProcessInfo.processInfo.environment["MEERKAT_PEER_MOBILE_HARNESS"] else {
            throw XCTSkip("set MEERKAT_PEER_MOBILE_HARNESS to isolated peer-mobile-harness")
        }
        let output = URL(fileURLWithPath: "/private/tmp/meerkat-task9e-\(UUID().uuidString).json")
        let process = Process(), stdin = Pipe()
        process.executableURL = URL(fileURLWithPath: binary)
        process.arguments = ["--private-output", output.path, "--lifetime-seconds", "60"]
        process.standardInput = stdin
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        var configDir: URL?
        do {
            struct Export: Decodable { let pairingLink: String; let configDir: String }
            let startup = ContinuousClock.now.advanced(by: .seconds(10))
            var ready: Export?
            while process.isRunning, ContinuousClock.now < startup {
                if let data = try? Data(contentsOf: output), let parsed = try? JSONDecoder().decode(Export.self, from: data) { ready = parsed; break }
                try await Task.sleep(for: .milliseconds(10))
            }
            let exported = try XCTUnwrap(ready, "Host fixture did not publish its private invitation")
            configDir = URL(fileURLWithPath: exported.configDir)
            let link = try PeerPairingLink.parse(exported.pairingLink)
            let store = PeerMemoryStore()
            let controller = ConnectionController(store: store, device: DeviceInfo(name: "Swift fixture", model: "macOS test"))
            controller.pair(with: link)
            try await connected(controller)
            XCTAssertEqual(store.records.last?.peer.binding.endpointID, link.endpointID)
            XCTAssertEqual(controller.activeHostID, store.records.last?.id)
            XCTAssertEqual(controller.authenticatedRole, .controller)
            XCTAssertNil(controller.pairingFailure)
            let options = try await controller.bridge.send(.control(Meerkat_V1_ControlRequest.with { $0.options = .init() }), timeout: .seconds(5))
            guard case let .control(control) = options, case let .options(configuration) = control.kind else { throw MessageDecodingError() }
            XCTAssertFalse(configuration.epoch.isEmpty)
            let catalog = try await controller.bridge.send(.catalog(Meerkat_V1_CatalogRequest.with { $0.sessions = .init() }), timeout: .seconds(5))
            guard case let .catalog(page) = catalog, case .sessions = page.kind else { throw MessageDecodingError() }
            // Both mutation families reach the real authenticated MOBILE service.
            // Its empty fixture has no session, so these must be typed refusals.
            var input = Meerkat_V1_Send(); input.id = "fixture-input"; input.epoch = configuration.epoch
            input.provider = .codex; input.sessionID = "absent-session"; input.text = "fixture input"
            try await refusal(controller.bridge, .send(input))
            var approval = Meerkat_V1_Respond(); approval.id = "fixture-approval"; approval.epoch = configuration.epoch
            approval.provider = .codex; approval.sessionID = "absent-session"; approval.pendingID = "absent-approval"; approval.operation = .approve
            try await refusal(controller.bridge, .respond(approval))
            // Control remains healthy after both refusals, on this same session.
            _ = try await controller.bridge.send(.control(Meerkat_V1_ControlRequest.with { $0.options = .init() }), timeout: .seconds(5))
            if case .direct = controller.currentRoute {} else { XCTFail("expected actual selected direct route") }
            let preLogoutPairing = store.records
            let preLogoutKey = store.secret
            var cloudToken: String? = "fixture-cloud-token"
            let account = CloudAccountAPI(origin: URL(string: "https://accounts.example.com")!) { request in
                XCTAssertEqual(request.url?.path, "/v1/logout")
                XCTAssertEqual(request.value(forHTTPHeaderField: "Authorization"), "Bearer fixture-cloud-token")
                return (Data(), HTTPURLResponse(url: try XCTUnwrap(request.url), statusCode: 204,
                                                httpVersion: nil, headerFields: nil)!)
            }
            try await account.signOut(bearer: try XCTUnwrap(cloudToken)) { cloudToken = nil }
            XCTAssertNil(cloudToken)
            XCTAssertEqual(store.records, preLogoutPairing)
            XCTAssertEqual(store.secret, preLogoutKey)
            if case .direct = controller.currentRoute {} else { XCTFail("cloud logout changed the direct route") }
            _ = try await controller.bridge.send(.control(Meerkat_V1_ControlRequest.with { $0.options = .init() }),
                                                 timeout: .seconds(5))

            let deviceID = store.records.last?.deviceID
            controller.deactivate()
            XCTAssertEqual(controller.currentRoute, .unknown)
            controller.activate(); try await connected(controller)
            XCTAssertEqual(store.records.last?.deviceID, deviceID)
            _ = try await controller.bridge.send(.catalog(Meerkat_V1_CatalogRequest.with { $0.sessions = .init() }), timeout: .seconds(5))
            controller.deactivate()
        } catch {
            await stop(process, stdin)
            throw error
        }
        await stop(process, stdin)
        XCTAssertEqual(process.terminationStatus, 0)
        XCTAssertFalse(FileManager.default.fileExists(atPath: output.path))
        if let configDir { XCTAssertFalse(FileManager.default.fileExists(atPath: configDir.path)) }
    }
    private func refusal(_ bridge: BridgeClient, _ kind: Meerkat_V1_ControlRequest.OneOf_Kind) async throws {
        var request = Meerkat_V1_ControlRequest(); request.kind = kind
        do {
            let reply = try await bridge.send(.control(request), timeout: .seconds(5))
            guard case let .control(control) = reply, case let .failure(failure) = control.kind else { return XCTFail("mutation unexpectedly accepted") }
            XCTAssertFalse(failure.code.isEmpty)
        } catch let BridgeFailure.host(code) {
            XCTAssertTrue(["not_found", "session_not_found"].contains(code), "unexpected refusal code")
        }
    }
    private func connected(_ controller: ConnectionController) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(25))
        while ContinuousClock.now < deadline {
            if case .connected = controller.phase { return }
            if controller.pairingFailure != nil { throw TransportError.failed("fixture pairing failed") }
            try await Task.sleep(for: .milliseconds(10))
        }
        throw TransportError.timedOut
    }
    private func stop(_ process: Process, _ stdin: Pipe) async {
        try? stdin.fileHandleForWriting.write(contentsOf: Data("stop\n".utf8))
        try? stdin.fileHandleForWriting.close()
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        while process.isRunning && ContinuousClock.now < deadline { try? await Task.sleep(for: .milliseconds(10)) }
        if process.isRunning { process.terminate(); XCTFail("Host harness did not shut down gracefully") }
        process.waitUntilExit()
    }
}
#endif

#if os(macOS)
@MainActor
final class PeerMobileResourceInteropTests: XCTestCase {
    func testSuccessfulInputApprovalUploadOriginalAndThumbnailThroughRealController() async throws {
        guard let binary = ProcessInfo.processInfo.environment["MEERKAT_PEER_MOBILE_HARNESS"] else { throw XCTSkip("requires isolated Rust mobile harness") }
        let output = URL(fileURLWithPath: "/private/tmp/meerkat-task9f-\(UUID().uuidString).json")
        let process = Process(), input = Pipe()
        process.executableURL = URL(fileURLWithPath: binary)
        process.arguments = ["--private-output", output.path, "--lifetime-seconds", "120"]
        process.standardInput = input; process.standardOutput = FileHandle.nullDevice; process.standardError = FileHandle.nullDevice
        try process.run()
        struct Export: Decodable { let pairingLink: String; let configDir: String; let imageSession: String?; let imageID: String?; let imageBytes: Int?; let imageSHA256: String? }
        var configDir: String?
        let controller = ConnectionController(store: PeerMemoryStore(), device: DeviceInfo(name: "resource fixture", model: "macOS"), peerConnector: PeerConnector(pool: .init(), resolver: PeerDNSResolver(), timeout: .seconds(20), capabilities: .init(maxFrameBytes: PeerFraming.maxFrameBytes, maxBulkStreams: 4)))
        do {
            var exported: Export?
            let deadline = ContinuousClock.now.advanced(by: .seconds(10))
            while process.isRunning, ContinuousClock.now < deadline {
                if let data = try? Data(contentsOf: output), let value = try? JSONDecoder().decode(Export.self, from: data) { exported = value; break }
                try await Task.sleep(for: .milliseconds(10))
            }
            let fixture = try XCTUnwrap(exported); configDir = fixture.configDir
            controller.pair(with: try PeerPairingLink.parse(fixture.pairingLink))
            try await until { if case .connected = controller.phase { true } else { false } }
            let options = try await loadOptions { try await controller.bridge.send($0) }
            XCTAssertFalse(options.epoch.isEmpty)
            XCTAssertFalse(options.projects.isEmpty, "successful fixture must publish an authorized project")
            let image = ConversationImage(id: try XCTUnwrap(fixture.imageID), provider: "claude", sessionID: try XCTUnwrap(fixture.imageSession), messageIndex: 0,
                mediaType: "image/png", bytes: try XCTUnwrap(fixture.imageBytes), width: 300, height: 300, unavailable: false)
            // Wait for the real imported-history catalog before reading its image.
            try await until {
                guard case let .catalog(reply) = try await controller.bridge.send(.catalog(.with { $0.sessions = .init() })) else { return false }
                guard case let .sessions(sessions) = reply.kind else { return false }
                return sessions.sessions.contains { $0.sessionID == image.sessionID }
            }
            let loader = ConversationImageLoader(bridge: controller.bridge)
            let original = try await loader.load(image, variant: .original)
            XCTAssertEqual(original.count, fixture.imageBytes)
            XCTAssertEqual(DraftPhoto.hash(original), fixture.imageSHA256)
            let cached = try await loader.load(image, variant: .original)
            XCTAssertEqual(cached, original)
            let thumbnail = try await loader.load(image, variant: .thumbnail)
            XCTAssertFalse(thumbnail.isEmpty)
            XCTAssertLessThanOrEqual(thumbnail.count, original.count)
            let photo = DraftPhoto(data: original, mediaType: "image/png")
            let composer = SessionComposer(bridge: controller.bridge)
            await composer.loadOptions()
            composer.text = "Swift successful input with resource photo"; composer.addPhotos([photo])
            let submitted = await composer.submit()
            let session = try XCTUnwrap(submitted, composer.error ?? "missing created session")
            var snapshot: Meerkat_V1_Snapshot?
            try await until {
                snapshot = try await self.snapshot(controller.bridge, sessionID: session.sessionID)
                return snapshot?.pending.isEmpty == false
            }
            let pending = try XCTUnwrap(snapshot?.pending.first)
            var approval = Meerkat_V1_Respond(); approval.id = UUID().uuidString; approval.epoch = options.epoch
            approval.provider = .codex; approval.sessionID = session.sessionID; approval.pendingID = pending.id; approval.operation = .approve
            guard case .receipt = try await sendControl({ try await controller.bridge.send($0) }, .respond(approval)) else { return XCTFail("approval did not return receipt") }
            try await until { let state = try await self.snapshot(controller.bridge, sessionID: session.sessionID); return state.pending.isEmpty && state.running }
            var interrupt = Meerkat_V1_Interrupt(); interrupt.id = UUID().uuidString; interrupt.epoch = options.epoch; interrupt.provider = .codex; interrupt.sessionID = session.sessionID
            guard case .receipt = try await sendControl({ try await controller.bridge.send($0) }, .interrupt(interrupt)) else { return XCTFail("interrupt did not return receipt") }
            try await until { try await !self.snapshot(controller.bridge, sessionID: session.sessionID).running }
            var send = Meerkat_V1_Send(); send.id = UUID().uuidString; send.epoch = options.epoch; send.provider = .codex; send.sessionID = session.sessionID; send.text = "second accepted input"
            guard case .receipt = try await sendControl({ try await controller.bridge.send($0) }, .send(send)) else { return XCTFail("input did not return receipt") }
            _ = try await loadOptions { try await controller.bridge.send($0) }
            // Actual allocated pressure leaves the one-MiB control reserve. A
            // fresh upload must fail admission while options still round-trips.
            let pressureBytes = 256 * 1024 * 1024 - 1024 * 1024 - PeerBufferBudget.shared.usedBytes - 32768
            let pressure = try PeerOwnedBuffer(count: pressureBytes)
            let block = Data(repeating: 3, count: 65536)
            var filled = 0
            while filled < pressureBytes {
                let count = min(block.count, pressureBytes - filled)
                try pressure.append(block.prefix(count)); filled += count
            }
            var held: Data? = try pressure.finish()
            do {
                _ = try await controller.bridge.uploadPhoto(DraftPhoto(data: original, mediaType: "image/png"), epoch: options.epoch)
                XCTFail("bulk allocation must fail under actual byte-buffer pressure")
            } catch { XCTAssertEqual(error as? BridgeFailure, .host("resource_limit")) }
            _ = try await loadOptions { try await controller.bridge.send($0) }
            XCTAssertEqual(held?.count, pressureBytes)
            held = nil
            controller.deactivate()
        } catch {
            controller.deactivate(); await stop(process, input); throw error
        }
        await stop(process, input)
        XCTAssertEqual(process.terminationStatus, 0)
        XCTAssertFalse(FileManager.default.fileExists(atPath: output.path))
        if let configDir { XCTAssertFalse(FileManager.default.fileExists(atPath: configDir)) }
    }
    private func until(_ predicate: @MainActor () async throws -> Bool) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(25))
        while ContinuousClock.now < deadline {
            if try await predicate() { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        throw TransportError.timedOut
    }
    private func snapshot(_ bridge: BridgeClient, sessionID: String) async throws -> Meerkat_V1_Snapshot {
        var request = Meerkat_V1_Conversation(); request.provider = .codex; request.sessionID = sessionID
        guard case let .conversation(snapshot) = try await sendControl({ try await bridge.send($0) }, .conversation(request)) else { throw MessageDecodingError() }
        return snapshot
    }
    private func stop(_ process: Process, _ input: Pipe) async {
        try? input.fileHandleForWriting.write(contentsOf: Data("stop\n".utf8)); try? input.fileHandleForWriting.close()
        let deadline = ContinuousClock.now.advanced(by: .seconds(15))
        while process.isRunning, ContinuousClock.now < deadline { try? await Task.sleep(for: .milliseconds(10)) }
        if process.isRunning { process.terminate(); XCTFail("fixture shutdown exceeded deadline") }
        process.waitUntilExit()
    }
}
#endif
