import XCTest
@testable import MeerkatKit

@MainActor final class PhotoTransferTests: XCTestCase {
    func testUploadSendsRawChunksAndRetriesStably() async throws {
        let data = Data((0..<300_000).map { UInt8(truncatingIfNeeded: $0 * 7) })
        let photo = DraftPhoto(data: data, mediaType: "image/jpeg")
        var puts: [Meerkat_V1_AttachmentRequest] = []
        var fail = true
        let transfer = PhotoTransfer(send: controlSend { kind in
            guard case let .attachment(request) = kind, let put = kind.put else { throw BridgeFailure.host("unsupported") }
            puts.append(request)
            if fail { fail = false; throw BridgeFailure.timedOut }
            return ControlFixture.put(data, next: Int(put.offset) + put.chunk.count)
        })
        do { _ = try await transfer.upload(photo, epoch: "e", chunk: 262_144); XCTFail() } catch {}
        let result = try await transfer.upload(photo, epoch: "e", chunk: 262_144)
        XCTAssertEqual(result.id, "image-1")
        XCTAssertEqual(puts[0], puts[1])
        XCTAssertEqual(puts.count, 3)
        XCTAssertEqual(puts.map(\.epoch), ["e", "e", "e"])
        let first = try XCTUnwrap(Meerkat_V1_ControlRequest.OneOf_Kind.attachment(puts[1]).put)
        let last = try XCTUnwrap(Meerkat_V1_ControlRequest.OneOf_Kind.attachment(puts[2]).put)
        // The photo's own bytes, not base64 of them.
        XCTAssertEqual(first.chunk, data.prefix(262_144))
        XCTAssertEqual(last.offset, 262_144)
        XCTAssertEqual(last.chunk, data.suffix(from: 262_144))
        XCTAssertEqual([first.uploadID, first.mediaType, first.sha256], [photo.id, "image/jpeg", photo.sha256])
        XCTAssertEqual(first.bytes, 300_000)
    }
    func testPhotoLimitsTakeTheAdvertisedChunk() {
        XCTAssertEqual(PhotoLimits(ControlFixture.caps())?.chunk, 262_144)
        XCTAssertNil(PhotoLimits(ControlFixture.caps(chunk: 0)))
        XCTAssertNil(PhotoLimits(ControlFixture.options()), "no attachments: no photos")
        XCTAssertEqual(PhotoLimits(ControlFixture.options(attachments: ControlFixture.caps(image: 300)))?.image, 300)
    }
    func testRejectsNonAdvancingUploadOffset() async {
        let transfer = PhotoTransfer(send: controlSend { _ in ControlFixture.put(Data([1, 2]), next: 0) })
        do { _ = try await transfer.upload(DraftPhoto(data: Data([1]), mediaType: "image/png"), epoch: "e", chunk: 262_144); XCTFail() }
        catch { XCTAssertEqual(error as? BridgeFailure, .host("invalid_response")) }
    }
    func testRefusalsAndUnknownRepliesFailTheUpload() async {
        let photo = DraftPhoto(data: Data([1]), mediaType: "image/jpeg")
        let refused = PhotoTransfer(send: { _ in throw BridgeFailure.host("host_restarted") })
        do { _ = try await refused.upload(photo, epoch: "old", chunk: 262_144); XCTFail() }
        catch { XCTAssertEqual(error as? BridgeFailure, .host("host_restarted")) }
        var failure = Meerkat_V1_Failure()
        failure.code = "attachment_capacity"
        let failed = PhotoTransfer(send: controlSend { _ in .failure(failure) })
        do { _ = try await failed.upload(photo, epoch: "e", chunk: 262_144); XCTFail() }
        catch { XCTAssertEqual(error as? BridgeFailure, .host("attachment_capacity")) }
        // A newer Host's reply this app doesn't know: no kind once decoded.
        let unknown = PhotoTransfer(send: { _ in .control(Meerkat_V1_ControlReply()) })
        do { _ = try await unknown.upload(photo, epoch: "e", chunk: 262_144); XCTFail() }
        catch { XCTAssertEqual(error as? BridgeFailure, .host("invalid_response")) }
    }
}

/// A `send` taking photo puts: each answered whole, as `data`'s, under "image-1".
private func photoSend(_ data: Data, options: Meerkat_V1_OptionsResult? = nil) -> BridgeSendHandler {
    controlSend { kind in
        switch kind {
        case .options:
            guard let options else { throw BridgeFailure.host("unsupported") }
            return .options(options)
        case .attachment: return ControlFixture.put(data, next: data.count)
        default: throw BridgeFailure.host("unsupported")
        }
    }
}

@MainActor final class PhotoConversationTests: XCTestCase {
    private func snapshot(images: Bool = true) -> JSONValue {
        .object(["epoch": .string("e"), "session": .object(["provider": .string("codex"), "session_id": .string("s"), "kind": .string("owned")]),
            "messages": .array([]), "capabilities": .object(["send": .bool(true), "images": .bool(images)])])
    }
    func testImageOnlyTimeoutRetriesSameMutationAndPreservesLocalOriginal() async throws {
        let data = Data([1, 2, 3])
        let draft = ConversationDraft()
        var sends: [[String: JSONValue]] = []
        let store = ControlledConversation(session: CatalogSession(snapshot()["session"])!, draft: draft, json: { body in
            switch body["type"]?.string {
            case "send":
                sends.append(body)
                if sends.count == 1 { throw BridgeFailure.timedOut }
                return self.snapshot()
            default: return self.snapshot()
            }
        }, others: photoSend(data, options: ControlFixture.options(attachments: ControlFixture.caps(chunk: 24576))))
        await store.refresh()
        store.addPhotos([DraftPhoto(data: data, mediaType: "image/jpeg")])
        await store.send()
        XCTAssertTrue(store.hasUnconfirmedMutation)
        XCTAssertEqual(store.photos.count, 1)
        XCTAssertEqual(sends.first?["text"], .string(""))
        XCTAssertEqual(sends.first?["attachments"], .array([.string("image-1")]))
        await store.retryMutation()
        XCTAssertEqual(sends[0], sends[1])
        XCTAssertTrue(store.photos.isEmpty)
    }
    func testSessionWithoutImageCapabilityDoesNotDiscoverOrSendAttachments() async {
        var commands: [String] = []
        let store = ControlledConversation(session: CatalogSession(snapshot()["session"])!, json: { body in
            commands.append(body["type"]!.string!)
            XCTAssertNil(body["attachments"])
            return self.snapshot(images: false)
        })
        await store.refresh()
        XCTAssertFalse(store.supportsPhotos)
        store.text = "text"
        await store.send()
        XCTAssertEqual(commands, ["conversation", "send"])
    }
    func testPhotoBudgetIsWhatTheHostAdvertises() async {
        let store = ControlledConversation(session: CatalogSession(snapshot()["session"])!, json: { _ in self.snapshot() },
            others: optionsSend { ControlFixture.options(attachments: ControlFixture.caps(chunk: 24576, image: 300, message: 500)) })
        await store.refresh()
        XCTAssertTrue(store.supportsPhotos)
        XCTAssertEqual(store.photoBudget(adding: 1), 300)
        XCTAssertEqual(store.photoBudget(adding: 2), 250)
        store.addPhotos([DraftPhoto(data: Data(count: 301), mediaType: "image/jpeg")])
        XCTAssertTrue(store.photos.isEmpty, "larger than one photo may be")
        store.addPhotos([DraftPhoto(data: Data(count: 300), mediaType: "image/jpeg"), DraftPhoto(data: Data(count: 200), mediaType: "image/jpeg")])
        XCTAssertEqual(store.photos.count, 2)
        XCTAssertEqual(store.photoBudget(adding: 1), 0)
        store.addPhotos([DraftPhoto(data: Data(count: 1), mediaType: "image/jpeg")])
        XCTAssertEqual(store.photos.count, 2, "more than one message may carry")
    }
    func testHostsCurrentLimitOffersPhotos() async {
        let store = ControlledConversation(session: CatalogSession(snapshot()["session"])!, json: { _ in self.snapshot() },
            others: optionsSend { ControlFixture.options(attachments: ControlFixture.caps(chunk: 24576)) })
        await store.refresh()
        XCTAssertTrue(store.supportsPhotos)
        XCTAssertEqual(store.photoBudget(adding: 1), 512_000)
    }
    func testPhotoDraftSurvivesRecreation() {
        let suite = "photos-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let photo = DraftPhoto(data: Data([1]), mediaType: "image/jpeg")
        ConversationDraftStore(defaults: defaults).draft(host: "h", provider: "p", sessionID: "s").photos = [photo]
        XCTAssertEqual(ConversationDraftStore(defaults: defaults).draft(host: "h", provider: "p", sessionID: "s").photos, [photo])
    }
}

extension PhotoTransferTests {
    func testRetryCanReturnAlreadyCompletedUploadOnFirstChunk() async throws {
        let data = Data(repeating: 1, count: 30_000)
        var calls = 0
        let transfer = PhotoTransfer(send: controlSend { _ in
            calls += 1
            return ControlFixture.put(data, next: 30_000)
        })
        let attachment = try await transfer.upload(DraftPhoto(data: data, mediaType: "image/jpeg"), epoch: "e", chunk: 262_144)
        XCTAssertEqual(attachment.bytes, 30_000)
        XCTAssertEqual(calls, 1)
    }
}

extension PhotoConversationTests {
    func testMergedPhotoOnlyDraftSwitchesWithoutMixingSelections() {
        let suite = "photo-merge-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let drafts = ConversationDraftStore(defaults: defaults)
        let first = drafts.draft(host: "h", provider: "p", sessionID: "external")
        let second = drafts.draft(host: "h", provider: "p", sessionID: "owned")
        let firstPhoto = DraftPhoto(data: Data([1]), mediaType: "image/jpeg")
        let secondPhoto = DraftPhoto(data: Data([2]), mediaType: "image/jpeg")
        first.photos = [firstPhoto]; second.photos = [secondPhoto]
        drafts.link(first, host: "h", provider: "p", sessionID: "owned")
        XCTAssertEqual(first.alternativeCount, 1)
        first.switchAlternative()
        XCTAssertEqual(first.photos, [secondPhoto])
        first.switchAlternative()
        XCTAssertEqual(first.photos, [firstPhoto])
    }
}

extension PhotoConversationTests {
    func testUploadLocksApprovalEntryAndRetainsNewText() async {
        var continuation: CheckedContinuation<Meerkat_V1_ControlReply.OneOf_Kind, Error>?
        let data = Data([1, 2, 3])
        var response = snapshot()
        if case var .object(fields) = response {
            fields["pending"] = .array([.object(["id": .string("p"), "kind": .string("approval"), "operations": .array([.string("approve"), .string("reject")])])])
            response = .object(fields)
        }
        let reply = response
        let store = ControlledConversation(session: CatalogSession(reply["session"])!, json: { _ in reply }, others: controlSend { kind in
            switch kind {
            case .options: return .options(ControlFixture.options(attachments: ControlFixture.caps(chunk: 24576)))
            default: return try await withCheckedThrowingContinuation { continuation = $0 }
            }
        })
        await store.refresh()
        store.text = "old"
        store.addPhotos([DraftPhoto(data: data, mediaType: "image/jpeg")])
        let send = Task { await store.send() }
        await eventually { continuation != nil }
        XCTAssertTrue(store.uploadingPhotos)
        store.openApprovalReview("p")
        XCTAssertNil(store.approvalReview)
        XCTAssertFalse(store.canPerform(.interrupt))
        store.text = "new draft"
        continuation?.resume(returning: ControlFixture.put(data, next: 3))
        await send.value
        XCTAssertEqual(store.text, "new draft")
        XCTAssertTrue(store.photos.isEmpty)
    }
}

@MainActor final class PhotoComposerTests: XCTestCase {
    private func options(attachments: Bool) -> Meerkat_V1_OptionsResult {
        ControlFixture.options(projects: [("/project", "Project", false)], agents: [("codex", "Codex")],
                               attachments: attachments ? ControlFixture.caps(image: 300, message: 500) : nil)
    }
    private let created = JSONValue.object(["session": .object(["provider": .string("codex"), "session_id": .string("live-1"),
        "cwd": .string("/project"), "title": .string(""), "kind": .string("owned")])])

    func testNewSessionStartsWithUploadedPhotos() async {
        let data = Data([1, 2, 3])
        var creates: [[String: JSONValue]] = []
        let composer = SessionComposer(send: ControlJSON.send({ body in
            creates.append(body)
            if creates.count == 1 { throw BridgeFailure.timedOut }
            return self.created
        }, others: photoSend(data, options: options(attachments: true))))
        await composer.loadOptions()
        XCTAssertTrue(composer.supportsPhotos)
        XCTAssertEqual(composer.photoBudget(adding: 2), 250)
        composer.addPhotos([DraftPhoto(data: data, mediaType: "image/jpeg")])
        XCTAssertTrue(composer.valid, "a photo alone starts a session")
        let first = await composer.submit()
        XCTAssertNil(first)
        XCTAssertEqual(composer.photos.count, 1, "kept until the Host accepts")
        XCTAssertEqual(creates.first?["text"], .string(""))
        XCTAssertEqual(creates.first?["attachments"], .array([.string("image-1")]))
        let session = await composer.submit()
        XCTAssertEqual(session?.sessionID, "live-1")
        XCTAssertEqual(creates[0], creates[1])
        XCTAssertTrue(composer.photos.isEmpty)
    }

    func testHostWithoutAttachmentsTakesNoPhotos() async {
        let composer = SessionComposer(send: ControlJSON.send({ _ in throw BridgeFailure.host("unsupported") }, others: optionsSend { self.options(attachments: false) }))
        await composer.loadOptions()
        XCTAssertFalse(composer.supportsPhotos)
        composer.addPhotos([DraftPhoto(data: Data([1]), mediaType: "image/jpeg")])
        XCTAssertTrue(composer.photos.isEmpty)
    }
}
