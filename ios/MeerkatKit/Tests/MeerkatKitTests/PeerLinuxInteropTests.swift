#if os(macOS)
import Foundation
import Darwin
import MeerkatIroh
import XCTest
@testable import MeerkatKit

/// Opt-in external isolated Linux fixture. Python owns its process and secrets.
/// This is Apple SDK acceptance on macOS, not an iPhone/UI platform claim.
@MainActor
final class PeerLinuxInteropTests: XCTestCase {
    func testExternalLinuxMobileDirectResourcesMutationsAndSavedCredentials() async throws {
        let environment = ProcessInfo.processInfo.environment
        guard let input = environment["MEERKAT_APPLE_LINUX_FIXTURE"],
              let output = environment["MEERKAT_APPLE_LINUX_RESULT"],
              let bind = environment["MEERKAT_APPLE_LINUX_BIND"] else {
            throw XCTSkip("requires owned external Linux fixture and private evidence paths")
        }
        struct Fixture: Decodable {
            let pairingLink: String
            let serviceProfile: String
            let imageSession: String
            let imageID: String
            let imageBytes: Int
            let imageSHA256: String
        }
        let fixture = try JSONDecoder().decode(Fixture.self, from: Data(contentsOf: URL(fileURLWithPath: input)))
        XCTAssertEqual(fixture.serviceProfile, "mobile")
        let link = try PeerPairingLink.parse(fixture.pairingLink)
        XCTAssertTrue(link.relays.isEmpty)
        let store = PeerMemoryStore()
        store.secret = Data((0..<32).map { _ in UInt8.random(in: 0...255) })
        // Existing test injection preserves all production transport/handshake code.
        let pool = PeerEndpointPool(bind: { configuration in
            try await PeerEndpointConfiguration(networkSecret: configuration.networkSecret, bindAddress: bind).bind()
        }, insert: { endpoint, config in try await endpoint.insertRelay(config: config) })
        func controller() -> ConnectionController {
            ConnectionController(store: store,
                device: DeviceInfo(name: "Apple Linux acceptance", model: "macOS SDK"),
                peerConnector: PeerConnector(pool: pool, resolver: PeerDNSResolver()))
        }
        var active = controller()
        defer { active.deactivate() }
        var phases: [[String: String]] = []
        func observe(_ name: String) async throws {
            try await until { if case .direct = active.currentRoute { true } else { false } }
            guard case let .direct(address) = active.currentRoute else { throw TransportError.failed("expected Direct route") }
            phases.append(["phase": name, "actualPath": "Direct(\(address))"])
        }
        active.pair(with: link)
        try await connected(active)
        XCTAssertEqual(active.authenticatedRole, .controller)
        XCTAssertNil(active.pairingFailure)
        try await observe("authenticated-mobile-control")
        let options = try await loadOptions { try await active.bridge.send($0) }
        XCTAssertFalse(options.epoch.isEmpty)
        XCTAssertFalse(options.projects.isEmpty)
        let image = ConversationImage(id: fixture.imageID, provider: "claude", sessionID: fixture.imageSession,
            messageIndex: 0, mediaType: "image/png", bytes: fixture.imageBytes, width: 300, height: 300, unavailable: false)
        try await until {
            guard case let .catalog(reply) = try await active.bridge.send(.catalog(.with { $0.sessions = .init() })),
                  case let .sessions(page) = reply.kind else { return false }
            return page.sessions.contains { $0.sessionID == fixture.imageSession }
        }
        let original = try await ConversationImageLoader(bridge: active.bridge).load(image, variant: .original)
        XCTAssertEqual(original.count, fixture.imageBytes)
        XCTAssertEqual(DraftPhoto.hash(original), fixture.imageSHA256)
        XCTAssertEqual(Array(original.prefix(8)), [137, 80, 78, 71, 13, 10, 26, 10])
        try await observe("download-png-sha256")
        let composer = SessionComposer(bridge: active.bridge)
        await composer.loadOptions()
        composer.text = "Apple cross-device accepted input"
        let photo = DraftPhoto(data: original, mediaType: "image/png")
        try Self.accept(photo, into: composer)
        // Real resource completion validates grant, terminal hash/bytes and EOF.
        // The create below names this exact completed attachment.
        let uploaded = try await active.bridge.uploadPhoto(photo, epoch: options.epoch)
        let completedUpload = try XCTUnwrap(uploaded)
        XCTAssertEqual(completedUpload.sha256, photo.sha256)
        XCTAssertEqual(completedUpload.bytes, photo.data.count)
        XCTAssertEqual(completedUpload.mediaType, "image/png")
        var create = Meerkat_V1_Create()
        create.id = UUID().uuidString; create.epoch = options.epoch; create.provider = .codex
        create.project = composer.project; create.text = composer.text; create.attachments = [completedUpload.id]
        guard case let .receipt(receipt) = try await sendControl({ try await active.bridge.send($0) }, .create(create)),
              receipt.snapshot.hasSession, let session = CatalogSession(receipt.snapshot.session) else {
            throw TransportError.failed("photo create missing session receipt")
        }
        try await observe("upload-png-and-create")
        var pendingID: String?
        try await until {
            pendingID = try await self.snapshot(active.bridge, session.sessionID).pending.first?.id
            return pendingID != nil
        }
        var approval = Meerkat_V1_Respond()
        approval.id = UUID().uuidString; approval.epoch = options.epoch; approval.provider = .codex
        approval.sessionID = session.sessionID; approval.pendingID = try XCTUnwrap(pendingID); approval.operation = .approve
        guard case .receipt = try await sendControl({ try await active.bridge.send($0) }, .respond(approval)) else {
            throw TransportError.failed("approval missing receipt")
        }
        try await until { let state = try await self.snapshot(active.bridge, session.sessionID); return state.pending.isEmpty && state.running }
        try await observe("successful-approval")
        var interrupt = Meerkat_V1_Interrupt()
        interrupt.id = UUID().uuidString; interrupt.epoch = options.epoch; interrupt.provider = .codex; interrupt.sessionID = session.sessionID
        guard case .receipt = try await sendControl({ try await active.bridge.send($0) }, .interrupt(interrupt)) else {
            throw TransportError.failed("interrupt missing receipt")
        }
        try await until { try await !self.snapshot(active.bridge, session.sessionID).running }
        var send = Meerkat_V1_Send()
        send.id = UUID().uuidString; send.epoch = options.epoch; send.provider = .codex; send.sessionID = session.sessionID; send.text = "second accepted input"
        guard case .receipt = try await sendControl({ try await active.bridge.send($0) }, .send(send)) else {
            throw TransportError.failed("input missing receipt")
        }
        try await until { let state = try await self.snapshot(active.bridge, session.sessionID); return state.running && !state.pending.isEmpty }
        try await observe("successful-input")
        let deviceID = try XCTUnwrap(store.records.last?.deviceID)
        let secret = store.secret
        active.deactivate()
        active = controller()
        active.activate()
        try await connected(active)
        XCTAssertEqual(active.authenticatedRole, .controller)
        XCTAssertEqual(store.records.last?.deviceID, deviceID)
        XCTAssertEqual(store.secret, secret)
        _ = try await loadOptions { try await active.bridge.send($0) }
        try await observe("saved-credentials-new-controller")
        let evidence: [String: Any] = ["status": "PASS", "actualPath": "Direct", "serviceProfile": "mobile",
            "scope": "Apple SDK on macOS to real Linux Host; no physical iPhone/UI claim", "phases": phases,
            "payloadBytes": ["download": original.count, "upload": completedUpload.bytes], "sha256": DraftPhoto.hash(original)]
        let bytes = try JSONSerialization.data(withJSONObject: evidence, options: [.prettyPrinted, .sortedKeys])
        // Exclusive create: an existing evidence file must never become a false pass.
        let descriptor = open(output, O_WRONLY | O_CREAT | O_EXCL, 0o600)
        guard descriptor >= 0 else { throw TransportError.failed("cannot exclusively create private result") }
        let file = FileHandle(fileDescriptor: descriptor, closeOnDealloc: true)
        try file.write(contentsOf: bytes)
        try file.close()
    }
    static func accept(_ photo: DraftPhoto, into composer: SessionComposer) throws {
        guard composer.supportsPhotos else { throw TransportError.failed("Host does not advertise photo support") }
        composer.addPhotos([photo])
        guard composer.photos == [photo] else { throw TransportError.failed("composer rejected intended photo") }
    }
    func testPhotoAdmissionRejectsSilentTextOnlyFallback() async throws {
        // Real legal PNG bytes, rather than arbitrary bytes labeled as an image.
        let png = try XCTUnwrap(Data(base64Encoded: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+j0wAAAABJRU5ErkJggg=="))
        let photo = DraftPhoto(data: png, mediaType: "image/png")
        for limit in [0, png.count - 1, png.count] {
            let composer = SessionComposer(send: controlSend { _ in
                .options(ControlFixture.options(attachments: limit == 0 ? nil : ControlFixture.caps(image: UInt64(limit))))
            })
            await composer.loadOptions()
            if limit < png.count {
                XCTAssertThrowsError(try Self.accept(photo, into: composer))
                XCTAssertTrue(composer.photos.isEmpty)
            } else {
                try Self.accept(photo, into: composer)
                XCTAssertEqual(composer.photos, [photo])
            }
        }
    }
    private func snapshot(_ bridge: BridgeClient, _ sessionID: String) async throws -> Meerkat_V1_Snapshot {
        var request = Meerkat_V1_Conversation(); request.provider = .codex; request.sessionID = sessionID
        guard case let .conversation(snapshot) = try await sendControl({ try await bridge.send($0) }, .conversation(request)) else { throw MessageDecodingError() }
        return snapshot
    }
    private func connected(_ controller: ConnectionController) async throws {
        try await until {
            if controller.pairingFailure != nil { throw TransportError.failed("pairing failed") }
            if case .connected = controller.phase { return true }
            return false
        }
    }
    private func until(_ predicate: @MainActor () async throws -> Bool) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(25))
        while ContinuousClock.now < deadline {
            if try await predicate() { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        throw TransportError.timedOut
    }
}
#endif
