import XCTest
@testable import MeerkatKit

@MainActor
final class UpdateSubscriptionTests: XCTestCase {
    private func frame(_ transport: FakeTransport, _ index: Int = 0) throws -> JSONValue {
        try sentValue(transport.sent[index])
    }

    func testWireMessages() throws {
        let subscribe = ClientMessage.updatesSubscribe(id: "s", scope: .conversation(provider: "codex", sessionID: "native"))
        let request = try clientMessage(subscribe.frame()).request
        XCTAssertEqual(request.id, "s")
        XCTAssertEqual(request.updatesSubscribe.conversation.provider, .codex)
        XCTAssertEqual(request.updatesSubscribe.conversation.sessionID, "native")
        XCTAssertEqual(try clientMessage(ClientMessage.updatesSubscribe(id: "c", scope: .catalog).frame()).request.kind,
                       .updatesSubscribe(UpdateScope.catalog.wire))
        XCTAssertEqual(try clientMessage(ClientMessage.updatesUnsubscribe(id: "s").frame()).updatesUnsubscribe.id, "s")
        XCTAssertEqual(try HostMessage(frame: Frames.updates("s")), .updates(id: "s"))
        XCTAssertEqual(try HostMessage(frame: Frames.subscribed("s")),
                       .reply(id: "s", result: .subscribed(updatesVersion: 1), hostNow: Date(timeIntervalSince1970: 1_761_350_400.123)))
    }

    func testTypedRepliesSettleSubscriptions() async throws {
        let transport = FakeTransport(); let client = BridgeClient(); client.connect(transport)
        var refreshes = 0
        let task = Task { try await client.observeUpdates(scope: .catalog) { refreshes += 1 } }
        await eventually { transport.sent.count == 1 }
        let id = try XCTUnwrap(frame(transport)["id"].string)
        client.receive(id: id, result: ReplyResult.subscribed(updatesVersion: 1))
        await eventually { refreshes == 1 }
        client.receive(id: id, result: ReplyResult.error("unavailable"))
        do { try await task.value; XCTFail("must terminate") }
        catch { XCTAssertEqual(error as? BridgeFailure, .host("unavailable")) }

        let rejected = Task { try await client.observeUpdates(scope: .catalog) {} }
        await eventually { transport.sent.count == 3 }
        let rejectedID = try XCTUnwrap(frame(transport, 2)["id"].string)
        client.receive(id: rejectedID, result: ReplyResult.error("unsupported"))
        do { try await rejected.value; XCTFail("must reject") }
        catch { XCTAssertEqual(error as? BridgeFailure, .host("updates_unsupported")) }
    }

    func testACKThenInitialRefreshAndScopedCoalescingDuringRefresh() async throws {
        let transport = FakeTransport(); let client = BridgeClient(); client.connect(transport)
        var refreshes = 0
        var release: CheckedContinuation<Void, Never>?
        let task = Task {
            try await client.observeUpdates(scope: .catalog) {
                refreshes += 1
                if refreshes == 1 { await withCheckedContinuation { release = $0 } }
            }
        }
        await eventually { transport.sent.count == 1 }
        XCTAssertEqual(refreshes, 0)
        let id = try XCTUnwrap(frame(transport)["id"].string)
        client.receive(id: id, result: .subscribed(updatesVersion: 1))
        await eventually { refreshes == 1 }
        client.receiveUpdate(id: "other")
        for _ in 0..<100 { client.receiveUpdate(id: id) }
        release?.resume()
        await eventually { refreshes == 2 }
        XCTAssertEqual(refreshes, 2)
        XCTAssertEqual(transport.sent.count, 1, "no periodic requests")
        task.cancel()
        _ = await task.result
        await eventually { transport.sent.count == 2 }
        XCTAssertEqual(try frame(transport, 1)["type"].string, "updates_unsubscribe")
    }

    func testRejectedSubscriptionNeverRefreshes() async throws {
        let transport = FakeTransport(); let client = BridgeClient(); client.connect(transport)
        var refreshes = 0
        let task = Task { try await client.observeUpdates(scope: .catalog) { refreshes += 1 } }
        await eventually { transport.sent.count == 1 }
        let id = try XCTUnwrap(frame(transport)["id"].string)
        client.receive(id: id, result: .error("unsupported"))
        do { try await task.value; XCTFail("must reject") }
        catch { XCTAssertEqual(error as? BridgeFailure, .host("updates_unsupported")) }
        XCTAssertEqual(refreshes, 0)
    }

    func testDisconnectFinishesWatchAndOldIDCannotWakeNewConnection() async throws {
        let old = FakeTransport(); let client = BridgeClient(); client.connect(old)
        let task = Task { try await client.observeUpdates(scope: .catalog) {} }
        await eventually { old.sent.count == 1 }
        let oldID = try XCTUnwrap(frame(old)["id"].string)
        client.receive(id: oldID, result: .subscribed(updatesVersion: 1))
        client.disconnect()
        do { try await task.value; XCTFail("must disconnect") }
        catch { XCTAssertEqual(error as? BridgeFailure, .disconnected) }
        let new = FakeTransport(); client.connect(new)
        var count = 0
        let next = Task { try await client.observeUpdates(scope: .catalog) { count += 1 } }
        await eventually { new.sent.count == 1 }
        let id = try XCTUnwrap(frame(new)["id"].string)
        client.receive(id: id, result: .subscribed(updatesVersion: 1))
        await eventually { count == 1 }
        client.receiveUpdate(id: oldID)
        XCTAssertEqual(count, 1)
        next.cancel(); _ = await next.result
    }
    func testTimeoutAndCancelledHandshakeNeverStartRefresh() async throws {
        let transport = FakeTransport(); let client = BridgeClient(); client.connect(transport)
        var count = 0
        do {
            try await client.observeUpdates(scope: .catalog, timeout: .milliseconds(5)) { count += 1 }
            XCTFail("must time out")
        } catch { XCTAssertEqual(error as? BridgeFailure, .host("updates_timeout")) }
        await eventually { transport.sent.count == 2 }
        let task = Task { try await client.observeUpdates(scope: .catalog) { count += 1 } }
        await eventually { transport.sent.count == 3 }
        task.cancel()
        do { try await task.value; XCTFail("must cancel") } catch is CancellationError {} catch { XCTFail("\(error)") }
        await eventually { transport.sent.count == 4 }
        XCTAssertEqual(count, 0)
    }

    func testSameScopeSubscriptionsAreIndependentAndServerCanEndOne() async throws {
        let transport = FakeTransport(); let client = BridgeClient(); client.connect(transport)
        var a = 0; var b = 0
        let first = Task { try await client.observeUpdates(scope: .catalog) { a += 1 } }
        await eventually { transport.sent.count == 1 }
        let firstID = try XCTUnwrap(frame(transport)["id"].string)
        client.receive(id: firstID, result: .subscribed(updatesVersion: 1))
        let second = Task { try await client.observeUpdates(scope: .catalog) { b += 1 } }
        await eventually { transport.sent.count == 2 }
        let secondID = try XCTUnwrap(frame(transport, 1)["id"].string)
        client.receive(id: secondID, result: .subscribed(updatesVersion: 1))
        await eventually { a == 1 && b == 1 }
        first.cancel(); _ = await first.result
        client.receiveUpdate(id: firstID)
        client.receiveUpdate(id: secondID)
        await eventually { b == 2 }
        XCTAssertEqual(a, 1)
        client.receive(id: secondID, result: .error("unavailable"))
        do { try await second.value; XCTFail("must terminate") }
        catch { XCTAssertEqual(error as? BridgeFailure, .host("unavailable")) }
    }

    /// The sole business reader starts after peer authentication/service handoff.
    private func connectedController() async -> (ConnectionController, FakeTransport) {
        let (controller, _, connector) = try! ConnectionControllerReconnectTests().fixture()
        controller.activate()
        await eventually { controller.phase == .connected(hostName: "Mac") }
        return (controller, connector.transport)
    }

    func testTheConnectionHoldsTheCatalogSubscription() async throws {
        let (controller, transport) = await connectedController()
        await eventually { transport.sent.count == 1 }
        let subscribe = try frame(transport, 0)
        XCTAssertEqual(subscribe["type"].string, "updates_subscribe")
        XCTAssertEqual(subscribe["scope"]["type"].string, "catalog")
        let id = try XCTUnwrap(subscribe["id"].string)
        transport.push(Frames.subscribed(id))
        await eventually { transport.sent.count >= 2 }
        XCTAssertEqual(try frame(transport, 1)["type"].string, "catalog", "the ACK reads the catalog")
        XCTAssertNil(controller.catalogUpdateError)
        controller.deactivate()
        XCTAssertTrue(transport.isClosed)
        XCTAssertNil(controller.catalogUpdateError, "leaving is not a failure")
    }

    func testARejectedCatalogSubscriptionIsShownAndRetried() async throws {
        let (controller, transport) = await connectedController()
        await eventually { transport.sent.count == 1 }
        let id = try XCTUnwrap(frame(transport, 0)["id"].string)
        transport.push(Frames.reply(id, .error("unsupported")))
        await eventually { controller.catalogUpdateError != nil }
        controller.retryCatalogUpdates()
        XCTAssertNil(controller.catalogUpdateError)
        let resubscribed = {
            (1..<transport.sent.count).contains { (try? self.frame(transport, $0)["type"].string) == "updates_subscribe" }
        }
        await eventually { resubscribed() }
        controller.deactivate()
    }

    func testSoleConnectionReaderRoutesNotifications() async throws {
        let (controller, transport) = await connectedController()
        // The connection's own catalog subscription comes first.
        await eventually { transport.sent.count == 1 }
        var count = 0
        let task = Task { try await controller.bridge.observeUpdates(scope: .catalog) { count += 1 } }
        await eventually { transport.sent.count == 2 }
        let id = try XCTUnwrap(frame(transport, 1)["id"].string)
        transport.push(Frames.subscribed(id))
        await eventually { count == 1 }
        transport.push(Frames.updates(id))
        await eventually { count == 2 }
        task.cancel(); _ = await task.result
        controller.deactivate()
    }

}
