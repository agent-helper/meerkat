import XCTest
@testable import MeerkatKit

@MainActor
final class ApprovalReviewTests: XCTestCase {
    private let payload = "{\"content\":\"执行📷\\n确认\",\"detail\":{\"command\":\"echo \\\"你好\\\"\"}}"
    private func pending(_ text: String = "摘要", id: String = "p1") -> SessionPendingRequest {
        SessionPendingRequest(json: .object(["id": .string(id), "kind": .string("approval"),
            "content": .string(text), "truncated": .bool(true), "operations": .array([.string("reject")])]))!
    }
    private func snapshot(epoch: String = "e1", text: String = "摘要", hasPending: Bool = true, approve: Bool = true) -> JSONValue {
        .object(["epoch": .string(epoch), "session": .object(["provider": .string("codex"),
            "session_id": .string("s1"), "kind": .string("owned"), "cwd": .string("/project")]),
            "messages": .array([]), "capabilities": .object(["approve": .bool(approve)]),
            "pending": .array(hasPending ? [.object(["id": .string("p1"), "kind": .string("approval"),
                "content": .string(text), "truncated": .bool(true), "operations": .array([.string("reject")])])] : [])])
    }
    private func page(chunk: String, offset: UInt64 = 0, total: UInt64? = nil, complete: Bool = true, token: String = "review-1", operations: [String] = ["approve", "reject"]) -> JSONValue {
        let next = offset + UInt64(chunk.utf8.count)
        return .object(["epoch": .string("e1"), "pending_id": .string("p1"), "review_token": .string(token),
            "offset": .number(offset), "next_offset": .number(next), "total_bytes": .number(total ?? next),
            "chunk": .string(chunk), "complete": .bool(complete), "operations": .array(operations.map(JSONValue.string))])
    }

    func testApprovalDetailLoadsDirectlyWithoutOptionsProbe() async {
        var commands: [String] = []
        let review = ApprovalReview(pending: pending(), epoch: "e1", provider: "codex", sessionID: "s1", json: { body in
            commands.append(body["type"]?.string ?? "")
            return self.page(chunk: self.payload)
        })
        await review.load()
        XCTAssertEqual(commands, ["pending_detail"])
        XCTAssertTrue(review.canApprove)
        XCTAssertNil(review.error)
    }

    func testUTF8PagesReassembleBeforeApprovalAndUseByteOffsets() async {
        let chunks = ["{\"content\":\"执行📷", "\\n确认\",\"detail\":{\"command\":\"echo \\\"你好\\\"\"}}"]
        var reads: [[String: JSONValue]] = []
        var review: ApprovalReview!
        review = ApprovalReview(pending: pending(), epoch: "e1", provider: "codex", sessionID: "s1", json: { body in
            XCTAssertFalse(review.canApprove)
            reads.append(body)
            if reads.count == 1 { return self.page(chunk: chunks[0], total: UInt64(self.payload.utf8.count), complete: false, operations: []) }
            return self.page(chunk: chunks[1], offset: UInt64(chunks[0].utf8.count), total: UInt64(self.payload.utf8.count))
        })
        await review.load()
        XCTAssertEqual(review.content, "执行📷\n确认")
        XCTAssertEqual(review.detail["command"].string, "echo \"你好\"")
        XCTAssertTrue(review.canApprove)
        XCTAssertNil(reads[0]["review_token"])
        XCTAssertEqual(reads[1]["review_token"]?.string, "review-1")
        XCTAssertEqual(reads[1]["offset"]?.uint, UInt64(chunks[0].utf8.count))
    }

    func testMalformedOrOversizedPagesNeverEnableApproval() async {
        var invalid: [JSONValue] = []
        for (key, value) in [("epoch", JSONValue.string("other")), ("pending_id", .string("other")),
                             ("offset", .number(1)), ("next_offset", .number(0)),
                             ("total_bytes", .number(262145)), ("complete", .bool(false)),
                             ("review_token", .string(""))] {
            guard case var .object(fields) = page(chunk: payload) else { return XCTFail("fixture") }
            fields[key] = value; invalid.append(.object(fields))
        }
        invalid.append(page(chunk: "not JSON"))
        invalid.append(page(chunk: "{\"detail\":null}"))
        for response in invalid {
            let review = ApprovalReview(pending: pending(), epoch: "e1", provider: "codex", sessionID: "s1", json: { body in
                response
            })
            await review.load()
            XCTAssertFalse(review.canApprove)
            XCTAssertFalse(review.complete)
            XCTAssertNotNil(review.error)
        }
    }

    func testReadFailuresKeepRejectPathAvailable() async {
        for failure in [BridgeFailure.host("unavailable"), BridgeFailure.timedOut] {
            let store = ControlledConversation(session: CatalogSession(snapshot()["session"])!, json: { body in
                switch body["type"]?.string {
                case "conversation": return self.snapshot()
                default: throw failure
                }
            })
            await store.refresh(); store.openApprovalReview("p1")
            let review = try! XCTUnwrap(store.approvalReview)
            await review.load()
            XCTAssertNotNil(review.error)
            XCTAssertFalse(store.canApproveReviewedRequest("p1"))
            XCTAssertTrue(store.canPerform(.respond("p1", "reject")))
        }
    }

    func testProviderAllowlistAndExpiryAreRespected() async {
        var now = Date()
        let start = now
        let review = ApprovalReview(pending: pending(), epoch: "e1", provider: "codex", sessionID: "s1", now: { now }, json: { body in
            self.page(chunk: self.payload)
        })
        await review.load(); XCTAssertTrue(review.canApprove)
        now = start.addingTimeInterval(600)
        XCTAssertFalse(review.canApprove)
        let rejectOnly = ApprovalReview(pending: pending(), epoch: "e1", provider: "codex", sessionID: "s1", json: { body in
            self.page(chunk: self.payload, operations: ["reject"])
        })
        await rejectOnly.load(); XCTAssertTrue(rejectOnly.complete); XCTAssertFalse(rejectOnly.canApprove)
    }

    func testCloseDiscardsTokenAndLateReplyCannotRestoreApproval() async {
        var continuation: CheckedContinuation<JSONValue, Error>?
        let review = ApprovalReview(pending: pending(), epoch: "e1", provider: "codex", sessionID: "s1", json: { body in
            return try await withCheckedThrowingContinuation { continuation = $0 }
        })
        let loading = Task { await review.load() }
        await eventually { continuation != nil }
        review.invalidate()
        continuation?.resume(returning: page(chunk: payload))
        await loading.value
        XCTAssertFalse(review.canApprove); XCTAssertFalse(review.complete)
        XCTAssertNil(review.token); XCTAssertEqual(review.content, "")
    }

    func testChangedSnapshotOrRefreshFailureInvalidatesReview() async {
        for condition in ["epoch", "content", "resolved", "failure"] {
            var polls = 0
            let store = ControlledConversation(session: CatalogSession(snapshot()["session"])!, json: { body in
                switch body["type"]?.string {
                case "pending_detail": return self.page(chunk: self.payload)
                default:
                    polls += 1
                    if polls > 1 && condition == "failure" { throw BridgeFailure.disconnected }
                    return self.snapshot(epoch: polls > 1 && condition == "epoch" ? "e2" : "e1",
                        text: polls > 1 && condition == "content" ? "新摘要" : "摘要",
                        hasPending: !(polls > 1 && condition == "resolved"))
                }
            })
            await store.refresh(); store.openApprovalReview("p1")
            await store.approvalReview?.load()
            XCTAssertTrue(store.canApproveReviewedRequest("p1"))
            await store.refresh()
            XCTAssertFalse(store.canApproveReviewedRequest("p1"), condition)
            XCTAssertNil(store.approvalReview?.token)
        }
    }

    func testReviewedApprovalUsesTokenAndExactRetryWithoutClearingDraft() async {
        var mutations: [[String: JSONValue]] = []
        let store = ControlledConversation(session: CatalogSession(snapshot()["session"])!, json: { body in
            switch body["type"]?.string {
            case "conversation": return self.snapshot()
            case "pending_detail": return self.page(chunk: self.payload)
            default:
                mutations.append(body)
                if mutations.count == 1 { throw BridgeFailure.timedOut }
                return self.snapshot(hasPending: false)
            }
        })
        await store.refresh(); store.text = "保留草稿"
        await store.approveReviewedRequest("p1")
        XCTAssertTrue(mutations.isEmpty)
        store.openApprovalReview("p1"); await store.approvalReview?.load()
        await store.approveReviewedRequest("p1")
        XCTAssertEqual(mutations.first?["review_token"]?.string, "review-1")
        XCTAssertEqual(mutations.first?["operation"]?.string, "approve")
        XCTAssertEqual(mutations.first?["pending_id"]?.string, "p1")
        XCTAssertTrue(store.hasUnconfirmedMutation)
        XCTAssertFalse(store.canApproveReviewedRequest("p1"))
        store.closeApprovalReview()
        await store.retryMutation()
        XCTAssertEqual(mutations.count, 2); XCTAssertEqual(mutations.first, mutations.last)
        XCTAssertFalse(store.hasUnconfirmedMutation)
        XCTAssertEqual(store.text, "保留草稿")
    }

    func testApprovalOfferedUntilTheFullTextSaysOtherwise() async {
        for (operations, offered) in [(["approve", "reject"], true), (["reject"], false)] {
            let store = ControlledConversation(session: CatalogSession(snapshot()["session"])!, json: { body in
                switch body["type"]?.string {
                case "pending_detail": return self.page(chunk: self.payload, operations: operations)
                default: return self.snapshot()
                }
            })
            await store.refresh(); store.openApprovalReview("p1")
            XCTAssertTrue(store.approvalOffered("p1"), "unknown until the full text arrives")
            await store.approvalReview?.load()
            XCTAssertEqual(store.approvalOffered("p1"), offered, "\(operations)")
        }
    }

    func testHostWithoutApprovalNeverOffersIt() async {
        let store = ControlledConversation(session: CatalogSession(snapshot()["session"])!, json: { body in
            self.snapshot(approve: false)
        })
        await store.refresh(); store.openApprovalReview("p1")
        XCTAssertFalse(store.approvalOffered("p1"))
    }
}
