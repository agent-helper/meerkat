import XCTest
@testable import MeerkatKit

@MainActor final class ConversationImageTests: XCTestCase {
    private func image(bytes: Int = 30_000) throws -> ConversationImage {
        let message = try CatalogFixture.message(#"{"images":[{"id":"a","media_type":"image/jpeg","bytes":\#(bytes),"width":8,"height":6}]}"#)
        return ConversationImage.list(message, index: 7, provider: "codex", sessionID: "s")[0]
    }

    /// A `send` that answers each image read with `answer`; anything else is unsupported.
    private func imageSend(_ answer: @escaping @MainActor (Meerkat_V1_ImageRequest) async throws -> Meerkat_V1_ImageResult) -> BridgeSendHandler {
        catalogSend { read in
            guard case let .image(request) = read else { throw BridgeFailure.host("unsupported") }
            return .image(try await answer(request))
        }
    }

    /// The chunk of `data` from `offset`, `size` bytes at most, as the Host sends it.
    private func chunk(_ data: Data, from offset: Int, size: Int, variant: Meerkat_V1_ImageVariant = .original) -> Meerkat_V1_ImageResult {
        let end = min(offset + size, data.count)
        var reply = Meerkat_V1_ImageResult()
        reply.imageID = "a"; reply.variant = variant; reply.mediaType = "image/jpeg"
        reply.bytes = UInt64(data.count); reply.width = 8; reply.height = 6
        reply.offset = UInt64(offset); reply.nextOffset = UInt64(end); reply.complete = end == data.count
        reply.data = data.subdata(in: offset..<end)
        return reply
    }

    private func failing(_ code: String) -> BridgeSendHandler { { _ in throw BridgeFailure.host(code) } }

    func testListReadsImagesAndUnavailable() throws {
        let message = try CatalogFixture.message(#"{"images":[{"id":"a","media_type":"image/png","bytes":10,"width":4,"height":3},{"id":"b","unavailable":true},{"media_type":"image/png"}]}"#)
        let list = ConversationImage.list(message, index: 3, provider: "codex", sessionID: "s")
        XCTAssertEqual(list.map(\.id), ["a", "b"])
        XCTAssertEqual(list[0].mediaType, "image/png"); XCTAssertEqual(list[0].bytes, 10)
        XCTAssertEqual(list[0].width, 4); XCTAssertEqual(list[0].height, 3)
        XCTAssertFalse(list[0].unavailable); XCTAssertEqual(list[0].messageIndex, 3)
        XCTAssertTrue(list[1].unavailable); XCTAssertNil(list[1].bytes); XCTAssertEqual(list[1].provider, "codex")
        XCTAssertTrue(ConversationImage.list(Meerkat_V1_Message(), index: 1, provider: "p", sessionID: "s").isEmpty)
    }

    func testLoaderReadsChunksAndCaches() async throws {
        // The Host's 256 KiB chunks, as raw bytes: two for this image.
        let data = Data((0..<300_000).map { UInt8($0 % 251) })
        var calls = 0
        let loader = ConversationImageLoader(send: imageSend { request in
            calls += 1
            XCTAssertEqual(request.variant, .original); XCTAssertEqual(request.provider, .codex)
            XCTAssertEqual(request.index, 7); XCTAssertEqual(request.sessionID, "s"); XCTAssertEqual(request.imageID, "a")
            return self.chunk(data, from: Int(request.offset), size: 262_144)
        })
        let first = try await loader.load(image(bytes: data.count), variant: .original)
        let second = try await loader.load(image(bytes: data.count), variant: .original)
        XCTAssertEqual(first, data); XCTAssertEqual(second, data)
        XCTAssertEqual(calls, 2)
    }

    func testLoaderRejectsInconsistentChunk() async throws {
        let loader = ConversationImageLoader(send: imageSend { _ in
            var reply = self.chunk(Data([1, 2, 3]), from: 0, size: 3, variant: .thumbnail)
            reply.nextOffset = 2
            return reply
        })
        do { _ = try await loader.load(image(bytes: 3), variant: .thumbnail); XCTFail() }
        catch { XCTAssertEqual(error as? BridgeFailure, .host("invalid_response")) }
        // A chunk of the other variant.
        let other = ConversationImageLoader(send: imageSend { _ in self.chunk(Data([1, 2, 3]), from: 0, size: 3, variant: .original) })
        do { _ = try await other.load(image(bytes: 3), variant: .thumbnail); XCTFail() }
        catch { XCTAssertEqual(error as? BridgeFailure, .host("invalid_response")) }
    }

    func testLoaderSurfacesHostError() async throws {
        let loader = ConversationImageLoader(send: failing("image_not_found"))
        do { _ = try await loader.load(image(), variant: .original); XCTFail() }
        catch { XCTAssertEqual(error as? BridgeFailure, .host("image_not_found")) }
    }

    func testImageNotFoundAsksForTheMessagesOnceAndRethrows() async throws {
        let loader = ConversationImageLoader(send: failing("image_not_found"))
        var stale = 0
        for variant in [ConversationImageVariant.thumbnail, .thumbnail, .original] {
            do { _ = try await loader.load(image(), variant: variant, stale: { stale += 1 }); XCTFail() }
            catch { XCTAssertEqual(error as? BridgeFailure, .host("image_not_found")) }
        }
        XCTAssertEqual(stale, 1, "once per image, not on every retry")
        let other = ConversationImageLoader(send: failing("read_failed"))
        do { _ = try await other.load(image(), variant: .thumbnail, stale: { stale += 1 }); XCTFail() } catch {}
        XCTAssertEqual(stale, 1, "other failures are retried by hand")
    }

    func testImageNotFoundReadsTheMessageAgainForTheImagesCurrentID() async throws {
        func page(_ id: String) throws -> Meerkat_V1_DetailResult {
            try CatalogFixture.detail(#"""
                {"messages":[{"index":0,"message":{"role":"ROLE_USER","text":"t","images":[{"id":"\#(id)","media_type":"image/png","bytes":10,"width":4,"height":3}]}}],"total":1}
                """#)
        }
        let session = try XCTUnwrap(CatalogSession(.object(["provider": .string("codex"), "session_id": .string("s"),
            "title": .string("task"), "cwd": .string("/tmp"), "status": .string("idle"), "kind": .string("owned")])))
        var details = 0
        let store = CatalogConversation(session: session, send: detailSend { _ in
            details += 1
            return try page(details == 1 ? "old" : "new")
        })
        await store.synchronize()
        guard case let .user(_, shown) = store.transcript.timeline.items[0].content else { return XCTFail() }
        let loader = ConversationImageLoader(send: failing("image_not_found"))
        var refresh: Task<Void, Never>?
        do {
            _ = try await loader.load(shown[0], variant: .thumbnail, stale: { refresh = Task { await store.refreshChanges() } })
            XCTFail()
        } catch {}
        await refresh?.value
        guard case let .user(_, current) = store.transcript.timeline.items[0].content else { return XCTFail() }
        XCTAssertEqual(current.map(\.id), ["new"])
    }

    func testConcurrentLoadsShareOneRead() async throws {
        let data = Data((0..<30_000).map { UInt8($0 % 251) })
        var calls = 0
        let loader = ConversationImageLoader(send: imageSend { request in
            calls += 1
            await Task.yield()
            return self.chunk(data, from: Int(request.offset), size: 24576)
        })
        let target = try image()
        async let first = loader.load(target, variant: .original)
        async let second = loader.load(target, variant: .original)
        let (a, b) = try await (first, second)
        XCTAssertEqual(a, data); XCTAssertEqual(b, data)
        XCTAssertEqual(calls, 2, "two chunks read once, not twice")
    }

    func testUnavailableImageThrowsWithoutRequest() async throws {
        let message = try CatalogFixture.message(#"{"images":[{"id":"u","unavailable":true}]}"#)
        let gone = ConversationImage.list(message, index: 1, provider: "codex", sessionID: "s")[0]
        var calls = 0
        let loader = ConversationImageLoader(send: { _ in calls += 1; throw BridgeFailure.host("unsupported") })
        do { _ = try await loader.load(gone, variant: .thumbnail); XCTFail() }
        catch { XCTAssertEqual(error as? BridgeFailure, .host("image_unavailable")) }
        XCTAssertEqual(calls, 0)
    }
}
