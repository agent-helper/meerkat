import XCTest
import SwiftProtobuf
@testable import MeerkatKit

@MainActor
final class GithubTests: XCTestCase {
    func testBudgetShowsPreviousValueAndRefreshesOnExpiryOrRequest() async {
        var date = Date()
        let cache = GithubBudgetState(now: { date })
        var reads = 0
        func read() -> GithubBudget {
            reads += 1
            return GithubBudget(account: "account-\(reads)", message: "", buckets: [])
        }
        await cache.load(force: false) { read() }
        let original = cache.updated
        date.addTimeInterval(299)
        await cache.load(force: false) { read() }
        XCTAssertEqual(reads, 1)
        XCTAssertEqual(cache.updated, original)
        date.addTimeInterval(1)
        await cache.load(force: false) {
            XCTAssertEqual(cache.value?.account, "account-1")
            XCTAssertTrue(cache.loading)
            await cache.load(force: true) { XCTFail("Duplicate refresh"); return read() }
            throw BridgeFailure.timedOut
        }
        XCTAssertNotNil(cache.error)
        XCTAssertEqual(cache.value?.account, "account-1")
        XCTAssertEqual(cache.updated, original)
        await cache.load(force: false) { XCTFail("Repeated failed request"); return read() }
        await cache.load(force: true) { read() }
        XCTAssertEqual(cache.value?.account, "account-2")
        XCTAssertEqual(cache.updated, date)
        XCTAssertNil(cache.error)
    }

    func testBudgetCacheFollowsTheSelectedHostAndEpoch() {
        let bridge = BridgeClient()
        let transport = FakeTransport()
        bridge.connect(transport, peer: .init(hostID: "studio", epoch: "one", generation: 1))
        let studio = bridge.githubBudgetState(host: "studio")
        XCTAssertNotNil(studio)
        bridge.connect(transport, peer: .init(hostID: "laptop", epoch: "one", generation: 2))
        XCTAssertNil(bridge.githubBudgetState(host: "studio"))
        XCTAssertFalse(bridge.githubBudgetState(host: "laptop") === studio)
        bridge.connect(transport, peer: .init(hostID: "studio", epoch: "one", generation: 3))
        XCTAssertTrue(bridge.githubBudgetState(host: "studio") === studio)
        bridge.connect(transport, peer: .init(hostID: "studio", epoch: "two", generation: 4))
        XCTAssertFalse(bridge.githubBudgetState(host: "studio") === studio)
    }

    func testSelectedHostAndUpstreamStayBoundToIssueDetail() async throws {
        let transport = FakeTransport()
        let bridge = BridgeClient()
        bridge.connect(transport, peer: .init(hostID: "studio", epoch: "current", generation: 1))
        do {
            _ = try await bridge.githubIssue(host: "other", project: "project", number: 42, upstream: true)
            XCTFail("A stale project sheet cannot send to a different host")
        } catch { XCTAssertEqual(error as? BridgeFailure, .disconnected) }
        XCTAssertTrue(transport.sent.isEmpty)

        let result = Task { try await bridge.githubIssue(host: "studio", project: "project", number: 42, upstream: true) }
        defer { bridge.disconnect() }
        for _ in 0..<100 where transport.sent.isEmpty { try await Task.sleep(for: .milliseconds(5)) }
        let frame = try Meerkat_V1_Frame(serializedBytes: XCTUnwrap(transport.sent.first))
        let request = try Meerkat_V1_ClientMessage(serializedBytes: frame.body).desktopRequest
        XCTAssertEqual(request.epoch, "current")
        XCTAssertEqual(request.projects.workspace.githubIssue.projectID, "project")
        XCTAssertTrue(request.projects.workspace.githubIssue.upstream)
        XCTAssertEqual(request.projects.workspace.githubIssue.number, 42)
        var reply = Meerkat_V1_DesktopReply()
        reply.id = request.id
        reply.identity.hostID = "studio"; reply.identity.epoch = "previous"
        reply.workspace.githubIssue = .with {
            $0.number = 42; $0.title = "Fix rendering"; $0.body = "Repro steps"
            $0.url = "https://github.com/team/app/issues/42"
        }
        XCTAssertFalse(bridge.receiveResource(reply, generation: 1))
        reply.identity.epoch = "current"
        XCTAssertTrue(bridge.receiveResource(reply, generation: 1))
        let issue = try await result.value
        XCTAssertEqual(issue.prompt, "Fix rendering\nhttps://github.com/team/app/issues/42\n\nRepro steps")
    }
}
