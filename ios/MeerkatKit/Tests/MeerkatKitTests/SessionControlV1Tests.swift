import XCTest
@testable import MeerkatKit

@MainActor
final class SessionControlV1Tests: XCTestCase {
    private func reply(id: String = "native", epoch: String = "host-1", capabilities: [String: JSONValue] = [:], extra: [String: JSONValue] = [:]) -> JSONValue {
        var value: [String: JSONValue] = ["epoch": .string(epoch), "messages": .array([]), "session": .object([
            "provider": .string("codex"), "session_id": .string(id), "kind": .string("owned"), "cwd": .string("/project")
        ]), "capabilities": .object(capabilities)]
        value.merge(extra) { _, new in new }; return .object(value)
    }
    private var session: CatalogSession { CatalogSession(reply()["session"])! }

    func testApprovalResultStatusText() {
        func text(_ json: [String: JSONValue]) -> String { SessionApprovalResult(json: .object(json))!.statusText }
        XCTAssertEqual(text(["pending_id": .string("p"), "status": .string("resolved")]), "已处理")
        XCTAssertEqual(text(["pending_id": .string("p"), "status": .string("failed"), "error": .string("x")]), "处理失败")
    }

    func testFailuresReadAsTheirCodeWithTheAgentsWords() {
        XCTAssertEqual(HostFailure(.object(["code": .string("agent_error"), "message": .string("Overloaded")]))?.text, "Agent 报错\nOverloaded")
        XCTAssertEqual(HostFailure(.object(["code": .string("agent_exited"), "message": .null]))?.text, "Agent 进程已退出")
        // A code this build does not know shows the Agent's words, else the code itself.
        XCTAssertEqual(HostFailure(.object(["code": .string("later"), "message": .string("Try again")]))?.text, "Try again")
        XCTAssertEqual(HostFailure(.object(["code": .string("later"), "message": .null]))?.text, "later")
        // Bare strings are not the current error representation.
        XCTAssertNil(HostFailure(.string("send_failed")))
        XCTAssertNil(HostFailure(.string("Overloaded")))
        XCTAssertNil(HostFailure(.null))
    }

    func testSnapshotMessageImages() async throws {
        let image = JSONValue.object(["id": .string("a"), "media_type": .string("image/png"), "bytes": .number(10), "width": .number(4), "height": .number(3)])
        let store = ControlledConversation(session: session, json: { _ in
            self.reply(extra: ["messages": .array([.object(["index": .number(0), "role": .string("user"), "text": .string("t"), "images": .array([image])])])])
        })
        await store.refresh()
        XCTAssertEqual(store.messages.first?.images.count, 1)
    }

    func testFailedInputAndTurnShowTheHostsFailure() async {
        let store = ControlledConversation(session: session, json: { _ in
            self.reply(extra: ["queue": .array([.object(["id": .string("phone:s"), "text": .string("go"), "text_truncated": .bool(false), "image_count": .number(0), "status": .string("failed"),
                                                         "error": .object(["code": .string("provider_execution_failed"), "message": .string("Overloaded")])])]),
                               "execution_error": .object(["code": .string("agent_error"), "message": .string("Overloaded")])])
        })
        await store.refresh()
        XCTAssertEqual(store.queue.first?.errorText, "Provider 执行失败，请查看主机上的详细错误\nOverloaded")
        XCTAssertEqual(store.error, "Agent 报错\nOverloaded")
    }

    func testInlineThinkingRequiresConfirmedControlState() async {
        let active = ControlledConversation(session: session, json: { _ in
            self.reply(capabilities: ["interrupt": .bool(true)], extra: ["running": .bool(true)])
        })
        await active.refresh()
        XCTAssertEqual(active.inlineActivity(connected: true), .running)
        XCTAssertNil(active.inlineActivity(connected: false))
        let waiting = ControlledConversation(session: session, json: { _ in
            self.reply(extra: ["running": .bool(true), "states": .object(["needs_approval": .bool(true)])])
        })
        await waiting.refresh()
        XCTAssertEqual(waiting.inlineActivity(connected: true), .waiting)
        let legacy = ControlledConversation(session: session, external: true, json: { _ in throw BridgeFailure.host("read_only") })
        await legacy.refresh()
        XCTAssertNil(legacy.inlineActivity(connected: true))
    }

    // A history session the Host has not joined takes a message as it is: sending joins it.
    func testHistorySessionJoinsOnSend() async {
        var sent: [[String: JSONValue]] = []
        let store = ControlledConversation(session: session, external: true, json: { body in
            if body["type"]?.string != "conversation" { sent.append(body) }
            return self.reply(capabilities: ["send": .bool(true), "resume": .bool(true), "images": .bool(true)],
                              extra: ["states": .object(["read_only": .bool(true)])])
        })
        await store.refresh()
        XCTAssertTrue(store.joinsOnSend)
        XCTAssertNil(store.access)
        XCTAssertNil(store.unavailableReason)
        XCTAssertTrue(store.canPerform(.send))
        store.text = "go on"
        await store.send()
        let mutations = sent.filter { $0["id"] != nil }
        XCTAssertEqual(mutations.map { $0["type"]?.string }, ["send"])
        XCTAssertEqual(mutations.first?["text"]?.string, "go on")
        let joined = ControlledConversation(session: session, json: { _ in self.reply(capabilities: ["send": .bool(true)]) })
        await joined.refresh()
        XCTAssertFalse(joined.joinsOnSend)
    }

    func testExplicitCapabilitiesAndUnknownActionsStayDisabled() async {
        let store = ControlledConversation(session: session, json: { _ in self.reply(capabilities: ["send": .bool(false), "enqueue": .bool(true)]) })
        await store.refresh()
        XCTAssertFalse(store.canSend)
        XCTAssertTrue(store.canPerform(.enqueue))
        store.text = "next"
        await store.send()
        XCTAssertEqual(store.text, "next")
    }

    func testActionsUseExactProtocolAndCanonicalID() async {
        var requests: [[String: JSONValue]] = []
        let caps: [String: JSONValue] = ["send": .bool(true), "enqueue": .bool(true), "interrupt": .bool(true), "approve": .bool(true)]
        let extra: [String: JSONValue] = ["queue_paused": .bool(true), "queue": .array([.object(["id": .string("opaque:q"), "status": .string("queued"), "text": .string("next")])]), "pending": .array([.object(["id": .string("opaque:p"), "kind": .string("approval"), "content": .string("Bash pwd"), "operations": .array([.string("reject")]), "truncated": .bool(true)])])]
        let store = ControlledConversation(session: session, json: { body in
            requests.append(body)
            return self.reply(id: "canonical", capabilities: caps, extra: extra)
        })
        await store.refresh()
        store.text = "go"
        await store.perform(.send)
        XCTAssertEqual(store.session.sessionID, "canonical")
        store.text = "next"
        await store.perform(.enqueue)
        XCTAssertEqual(store.text, "")
        await store.perform(.interrupt)
        await store.perform(.cancelQueued("opaque:q"))
        await store.perform(.resumeQueue)
        await store.perform(.respond("opaque:p", "approve")) // not permitted
        await store.perform(.respond("opaque:p", "reject"))
        let mutations = requests.filter { $0["id"] != nil }
        XCTAssertEqual(mutations.map { $0["type"]?.string }, ["send", "enqueue", "interrupt", "cancel_queued", "resume_queue", "respond"])
        XCTAssertTrue(mutations.allSatisfy { $0["session_id"]?.string == "canonical" && $0["epoch"]?.string == "host-1" })
        XCTAssertEqual(mutations[1]["text"]?.string, "next")
        XCTAssertEqual(mutations[3]["queue_id"]?.string, "opaque:q")
        XCTAssertEqual(mutations[5]["pending_id"]?.string, "opaque:p")
        XCTAssertEqual(mutations[5]["operation"]?.string, "reject")
        XCTAssertNil(mutations[5]["answers"])
    }

    func testTimeoutSurvivesReopenAndRetriesExactBodyAfterEpochAndIDChange() async {
        let defaults = UserDefaults(suiteName: "v1-\(UUID().uuidString)")!
        let draftStore = ConversationDraftStore(defaults: defaults)
        let draft = draftStore.draft(host: "mac", provider: "codex", sessionID: "native")
        var sent: [[String: JSONValue]] = []
        let first = ControlledConversation(session: session, draft: draft, json: { body in
            if body["type"]?.string == "conversation" { return self.reply(capabilities: ["send": .bool(true)]) }
            sent.append(body); throw BridgeFailure.timedOut
        })
        await first.refresh(); first.text = "hello"; await first.send()
        XCTAssertTrue(first.hasUnconfirmedMutation)
        let reopenedDraft = ConversationDraftStore(defaults: defaults).draft(host: "mac", provider: "codex", sessionID: "native")
        let reopened = ControlledConversation(session: session, draft: reopenedDraft, json: { body in
            if body["type"]?.string == "conversation" { return self.reply(id: "new-id", epoch: "host-2") }
            sent.append(body); throw BridgeFailure.host("host_restarted")
        })
        await reopened.refresh()
        await reopened.retryMutation()
        XCTAssertEqual(sent.count, 2)
        XCTAssertEqual(sent[0], sent[1])
        XCTAssertEqual(reopened.text, "hello")
        XCTAssertTrue(reopened.hasUnconfirmedMutation)
        XCTAssertNotNil(reopened.restartWarning)
    }

    func testRestartWithNothingLeftOpenDoesNotWarn() async {
        let defaults = UserDefaults(suiteName: "v1-\(UUID().uuidString)")!
        let draft = ConversationDraftStore(defaults: defaults).draft(host: "mac", provider: "codex", sessionID: "native")
        var epoch = "host-1"
        let store = ControlledConversation(session: session, draft: draft, json: { _ in
            self.reply(epoch: epoch, extra: ["queue": .array([self.queueItem("completed")])])
        })
        await store.refresh(); epoch = "host-2"; await store.refresh()
        XCTAssertNil(store.restartWarning)
        let reopenedDraft = ConversationDraftStore(defaults: defaults).draft(host: "mac", provider: "codex", sessionID: "native")
        let reopened = ControlledConversation(session: session, draft: reopenedDraft, json: { _ in self.reply(epoch: "host-3") })
        await reopened.refresh()
        XCTAssertNil(reopened.restartWarning)
    }

    func testRestartWarnsWhileAnEarlierMessageIsUnresolved() async {
        for status in ["queued", "accepted"] {
            let reopened = await restarted(lastSeen: status)
            XCTAssertNotNil(reopened.restartWarning, status)
        }
    }

    // One the provider took is in the session's history, whatever became of its turn.
    func testRestartDoesNotWarnOfAMessageTheProviderTook() async {
        let reopened = await restarted(lastSeen: "sent")
        XCTAssertNil(reopened.restartWarning)
    }

    func testRestartWarningGoesOnceDismissedOrANewMessageGoes() async {
        let dismissed = await restarted(lastSeen: "queued")
        dismissed.dismissRestartWarning()
        XCTAssertNil(dismissed.restartWarning)
        let sending = await restarted(lastSeen: "queued")
        sending.text = "again"
        await sending.send()
        XCTAssertEqual(sending.text, "")
        XCTAssertNil(sending.restartWarning)
    }

    /// Reopened after the computer restarted, the phone's last message last seen as `status`.
    private func restarted(lastSeen status: String) async -> ControlledConversation {
        let defaults = UserDefaults(suiteName: "v1-\(UUID().uuidString)")!
        let draft = ConversationDraftStore(defaults: defaults).draft(host: "mac", provider: "codex", sessionID: "native")
        let first = ControlledConversation(session: session, draft: draft, json: { _ in
            self.reply(extra: ["queue": .array([self.queueItem(status)])])
        })
        await first.refresh()
        let reopenedDraft = ConversationDraftStore(defaults: defaults).draft(host: "mac", provider: "codex", sessionID: "native")
        let reopened = ControlledConversation(session: session, draft: reopenedDraft, json: { _ in
            self.reply(epoch: "host-2", capabilities: ["send": .bool(true)])
        })
        await reopened.refresh()
        return reopened
    }

    func testCheckedUnconfirmedMutationClearsRestartWarning() async {
        let defaults = UserDefaults(suiteName: "v1-\(UUID().uuidString)")!
        let draft = ConversationDraftStore(defaults: defaults).draft(host: "mac", provider: "codex", sessionID: "native")
        let first = ControlledConversation(session: session, draft: draft, json: { body in
            if body["type"]?.string == "conversation" { return self.reply(capabilities: ["send": .bool(true)]) }
            throw BridgeFailure.timedOut
        })
        await first.refresh(); first.text = "hello"; await first.send()
        let reopenedDraft = ConversationDraftStore(defaults: defaults).draft(host: "mac", provider: "codex", sessionID: "native")
        let reopened = ControlledConversation(session: session, draft: reopenedDraft, json: { _ in self.reply(epoch: "host-2") })
        await reopened.refresh()
        XCTAssertNotNil(reopened.restartWarning)
        reopened.discardUnconfirmedMutation()
        XCTAssertNil(reopened.restartWarning)
    }

    func testControlFailureDoesNotExposeControls() async {
        let store = ControlledConversation(session: session, external: true, json: { _ in throw BridgeFailure.host("read_only") })
        await store.refresh()
        XCTAssertEqual(store.inputState, .unavailable)
        XCTAssertNotNil(store.error)
        XCTAssertFalse(store.canPerform(.send))
        XCTAssertNil(store.access)
    }

    func testSinceReadsHostTimes() async {
        let store = ControlledConversation(session: session, json: { _ in
            self.reply(extra: ["running": .bool(true), "states": .object([
                "running": .bool(true), "running_since_ms": .number(1_761_350_400_123),
                "waiting_since_ms": .number(1_761_350_460_000)])])
        })
        await store.refresh()
        XCTAssertEqual(store.since(.running), Date(timeIntervalSince1970: 1_761_350_400.123))
        XCTAssertEqual(store.since(.waiting), Date(timeIntervalSince1970: 1_761_350_460))
        XCTAssertNil(store.since(.stopping))
    }

    // An older Host says it runs but not since when: no number rather than a guess.
    func testSinceIsNilWithoutHostTimes() async {
        let store = ControlledConversation(session: session, json: { _ in
            self.reply(extra: ["running": .bool(true), "states": .object(["running": .bool(true)])])
        })
        await store.refresh()
        XCTAssertTrue(store.running)
        XCTAssertNil(store.since(.running))
    }

    // The composer gives way only when writing waits on the computer, not while sending is
    // just briefly unavailable; a session not joined yet takes a message as it is.
    func testAccessExplainsWhyThePhoneCannotWrite() async {
        func access(_ capabilities: [String: JSONValue], states: [String: JSONValue] = [:]) async -> ConversationAccess? {
            let store = ControlledConversation(session: session, external: true, json: { _ in
                self.reply(capabilities: capabilities, extra: ["states": .object(states)])
            })
            await store.refresh()
            return store.access
        }
        func reasons(_ values: [String: String]) -> JSONValue { .object(values.mapValues(JSONValue.string)) }
        let joinable = await access(["send": .bool(true), "resume": .bool(true)], states: ["read_only": .bool(true)])
        XCTAssertNil(joinable)
        let held = await access(["send": .bool(false), "resume": .bool(false),
            "reasons": reasons(["send": "external_control_unsupported", "resume": "external_control_unsupported"])],
            states: ["read_only": .bool(true)])
        XCTAssertEqual(held, .heldElsewhere(.unknown))
        let inClaudeApp = await access(["send": .bool(false), "resume": .bool(false),
            "reasons": reasons(["send": "external_control_unsupported", "resume": "external_control_unsupported"])],
            states: ["read_only": .bool(true), "held_in": .string("claude_desktop")])
        XCTAssertEqual(inClaudeApp, .heldElsewhere(.claudeDesktop))
        let gone = await access(["send": .bool(false), "resume": .bool(false),
            "reasons": reasons(["send": "project_unavailable", "resume": "project_unavailable"])],
            states: ["read_only": .bool(true)])
        XCTAssertEqual(gone, .unavailable(BridgeFailure.host("project_unavailable").localizedDescription))
        let yielded = await access(["send": .bool(false), "enqueue": .bool(false),
            "reasons": reasons(["send": "external_control_unsupported"])], states: ["read_only": .bool(true), "running": .bool(true)])
        XCTAssertEqual(yielded, .heldElsewhere(.unknown))
        let queueing = await access(["send": .bool(false), "enqueue": .bool(true), "reasons": reasons(["send": "session_running"])],
            states: ["running": .bool(true)])
        XCTAssertNil(queueing)
        let preparing = await access(["send": .bool(false), "reasons": reasons(["send": "environment_pending"])])
        XCTAssertNil(preparing)
        let ready = await access(["send": .bool(true)])
        XCTAssertNil(ready)
    }
}

extension SessionControlV1Tests {
    func testCanonicalDraftAliasRestoresTextAndPendingIdentity() async {
        let name = "alias-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: name)!
        defer { defaults.removePersistentDomain(forName: name) }
        let drafts = ConversationDraftStore(defaults: defaults)
        let draft = drafts.draft(host: "mac", provider: "codex", sessionID: "remote:host-1:live-0")
        draft.text = "继续"
        drafts.link(draft, host: "mac", provider: "codex", sessionID: "native")
        XCTAssertTrue(draft === drafts.draft(host: "mac", provider: "codex", sessionID: "native"))
        XCTAssertEqual(ConversationDraftStore(defaults: defaults).draft(host: "mac", provider: "codex", sessionID: "native").text, "继续")
    }

    func testCanonicalCollisionKeepsBothDraftsAndPendingMutations() {
        let defaults = UserDefaults(suiteName: "collision-\(UUID().uuidString)")!
        let drafts = ConversationDraftStore(defaults: defaults)
        let alias = drafts.draft(host: "mac", provider: "codex", sessionID: "remote:alias")
        let native = drafts.draft(host: "mac", provider: "codex", sessionID: "native")
        alias.text = "new draft"
        native.text = "old draft"
        var send = Meerkat_V1_Send(); send.id = "old-request"
        native.pendingMutation = PendingControlMutation(.send(send), draftRevision: native.revision)
        drafts.link(alias, host: "mac", provider: "codex", sessionID: "native")
        let restored = ConversationDraftStore(defaults: defaults).draft(host: "mac", provider: "codex", sessionID: "native")
        XCTAssertEqual(restored.text, "new draft")
        XCTAssertEqual(restored.alternativeCount, 1)
        restored.switchAlternative()
        XCTAssertEqual(restored.text, "old draft")
        guard case let .send(kept)? = restored.pendingMutation?.change else { return XCTFail("the change is kept") }
        XCTAssertEqual(kept.id, "old-request")
        restored.switchAlternative()
        XCTAssertEqual(restored.text, "new draft")
    }

    /// A change an older build saved, its body JSON, can't be sent again; its draft's text stays.
    func testLegacyPendingMutationIsDroppedKeepingDraft() throws {
        let defaults = UserDefaults(suiteName: "legacy-\(UUID().uuidString)")!
        let key = "Meerkat.ConversationDraft.v1." + (try JSONEncoder().encode(["mac", "codex", "native"])).base64EncodedString()
        let legacy = #"{"body":{"type":"send","id":"old","epoch":"e","provider":"codex","session_id":"native","text":"继续"},"draftRevision":1}"#
        defaults.set("继续", forKey: key)
        defaults.set("1", forKey: key + ".revision")
        defaults.set(Data(legacy.utf8), forKey: key + ".mutation")
        defaults.set(Data(#"[{"text":"另一份","revision":4,"pending":\#(legacy)}]"#.utf8), forKey: key + ".alternatives")
        let draft = ConversationDraftStore(defaults: defaults).draft(host: "mac", provider: "codex", sessionID: "native")
        XCTAssertEqual(draft.text, "继续")
        XCTAssertNil(draft.pendingMutation)
        XCTAssertNil(defaults.data(forKey: key + ".mutation"), "the unreadable change is forgotten")
        XCTAssertEqual(draft.alternativeCount, 1)
        draft.switchAlternative()
        XCTAssertEqual(draft.text, "另一份")
        XCTAssertNil(draft.pendingMutation)
        // A store over it takes a change again.
        let store = ControlledConversation(session: session, draft: draft, json: { _ in throw BridgeFailure.timedOut })
        XCTAssertFalse(store.hasUnconfirmedMutation)
    }

    func testPushedRefreshWaitsForMutationInsteadOfDroppingFinalState() async {
        var mutation: CheckedContinuation<JSONValue, Error>?
        var reads = 0
        let store = ControlledConversation(session: session, json: { body in
            if body["type"]?.string == "conversation" {
                reads += 1
                return self.reply(capabilities: ["send": .bool(true)], extra: ["running": .bool(reads > 1)])
            }
            return try await withCheckedThrowingContinuation { mutation = $0 }
        })
        await store.refresh()
        store.text = "work"
        let send = Task { await store.send() }
        await eventually { mutation != nil }
        let pushed = Task { await store.refresh() }
        await Task.yield()
        XCTAssertEqual(reads, 1)
        mutation?.resume(returning: reply(capabilities: ["send": .bool(true)]))
        await send.value
        await pushed.value
        XCTAssertEqual(reads, 2)
        XCTAssertTrue(store.running)
    }

    func testRefreshStartedBeforeMutationCannotOverwriteItsSnapshot() async {
        var queries = 0
        var stale: CheckedContinuation<JSONValue, Error>?
        let store = ControlledConversation(session: session, json: { body in
            if body["type"]?.string == "conversation" {
                queries += 1
                if queries > 1 { return try await withCheckedThrowingContinuation { stale = $0 } }
                return self.reply(capabilities: ["send": .bool(true)])
            }
            return self.reply(capabilities: ["enqueue": .bool(true)], extra: ["running": .bool(true)])
        })
        await store.refresh()
        let refresh = Task { await store.refresh() }
        await eventually { stale != nil }
        store.text = "work"
        await store.send()
        stale?.resume(returning: reply(capabilities: ["send": .bool(true)]))
        await refresh.value
        XCTAssertTrue(store.running)
        XCTAssertFalse(store.canSend)
    }

    func testTruncatedSnapshotReconcilesPreviouslyAcceptedMessageByOpaqueID() async {
        var messageReads: [[String: JSONValue]] = []
        var polls = 0
        let store = ControlledConversation(session: session, json: { body in
            if body["type"]?.string == "message" {
                messageReads.append(body)
                return .object(["epoch": .string("host-1"), "message": .object(["id": .string("opaque:m"), "status": .string("failed"), "error": .string("provider_execution_failed")])])
            }
            polls += 1
            return self.reply(extra: ["queue_truncated": .bool(polls > 1), "queue": polls == 1 ? .array([.object(["id": .string("opaque:m"), "status": .string("accepted"), "text": .string("work")])]) : .array([])])
        })
        await store.refresh(); await store.refresh()
        XCTAssertEqual(messageReads.count, 1)
        XCTAssertEqual(messageReads.first?["message_id"]?.string, "opaque:m")
        XCTAssertEqual(store.queue.first?.status, "failed")
    }
}

extension SessionControlV1Tests {
    func testAcceptedButMalformedReplyRetainsExactMutationForRetry() async {
        var mutations: [[String: JSONValue]] = []
        let store = ControlledConversation(session: session, json: { body in
            if body["type"]?.string == "conversation" { return self.reply(capabilities: ["send": .bool(true)]) }
            mutations.append(body)
            if mutations.count == 1 { return .object(["result": .string("accepted")]) }
            return self.reply(capabilities: ["send": .bool(true)])
        })
        await store.refresh(); store.text = "once"; await store.send()
        XCTAssertTrue(store.hasUnconfirmedMutation)
        await store.retryMutation()
        XCTAssertEqual(mutations.count, 2)
        XCTAssertEqual(mutations.first, mutations.last)
        XCTAssertEqual(store.text, "")
    }
}

extension SessionControlV1Tests {
    func testInterruptProgressEndsOnTimeoutWithoutPretendingExecutionStopped() async {
        let value = reply(capabilities: ["interrupt": .bool(true)], extra: ["running": .bool(true)])
        var completion: CheckedContinuation<JSONValue, Error>?
        let store = ControlledConversation(session: session, json: { body in
            if body["type"]?.string == "conversation" { return value }
            return try await withCheckedThrowingContinuation { completion = $0 }
        })
        await store.refresh()
        let task = Task { await store.perform(.interrupt) }
        await eventually { completion != nil }
        XCTAssertEqual(store.activeOperation, "interrupt")
        XCTAssertFalse(store.canPerform(.interrupt))
        XCTAssertEqual(ConversationActivity(inputState: store.inputState, running: store.running, connected: true,
                                           operation: store.activeOperation, hasUnconfirmedMutation: store.hasUnconfirmedMutation), .stopping)
        completion?.resume(throwing: BridgeFailure.timedOut)
        await task.value
        XCTAssertNil(store.activeOperation)
        XCTAssertTrue(store.running)
        XCTAssertTrue(store.hasUnconfirmedMutation)
        XCTAssertEqual(ConversationActivity(inputState: store.inputState, running: store.running, connected: true,
                                           operation: store.activeOperation, hasUnconfirmedMutation: store.hasUnconfirmedMutation), .unknown)
    }
}

extension SessionControlV1Tests {
    func testV1JoinableActivityKeepsControlStateAndUnconfirmedSendAheadOfCatalog() async {
        let value = reply(capabilities: ["send": .bool(true), "resume": .bool(true)], extra: ["states": .object(["read_only": .bool(true)])])
        let store = ControlledConversation(session: session, external: true, json: { body in
            if body["type"]?.string == "conversation" { return value }
            throw BridgeFailure.timedOut
        })
        await store.refresh()
        XCTAssertEqual(store.inputState, .ready)
        // A stale catalog must not override an authoritative idle V1 snapshot.
        XCTAssertEqual(store.activity(connected: true), .idle)
        store.text = "go on"
        await store.perform(.send)
        XCTAssertTrue(store.hasUnconfirmedMutation)
        XCTAssertEqual(store.activity(connected: true), .unknown)
        XCTAssertEqual(store.activity(connected: false), .offline)
    }

    func testUnsupportedControlActivityRemainsUnknown() async {
        let store = ControlledConversation(session: session, external: true, json: { _ in throw BridgeFailure.host("unsupported") })
        await store.refresh()
        XCTAssertEqual(store.activity(connected: true), .unknown)
        XCTAssertEqual(store.activity(connected: false), .offline)
    }
}

extension SessionControlV1Tests {
    private func questionExtra(operations: [String]) -> [String: JSONValue] {
        ["pending": .array([.object(["id": .string("q"), "kind": .string("question"), "content": .string("Color?"),
            "operations": .array(operations.map { .string($0) })])])]
    }

    /// A question is answered (see `PendingQuestionTests`), never approved or rejected; one that
    /// lists no questions is left to the computer.
    func testQuestionsAreNotApprovedOrRejected() async {
        for ops in [["answer", "reject"], ["reject"]] {
            let store = ControlledConversation(session: session, json: { _ in
                self.reply(capabilities: ["approve": .bool(true)], extra: self.questionExtra(operations: ops))
            })
            await store.refresh()
            XCTAssertFalse(store.canPerform(.respond("q", "reject")), "\(ops)")
            XCTAssertFalse(store.canPerform(.respond("q", "approve")), "\(ops)")
            XCTAssertNil(store.promptedRequest, "\(ops)")
        }
    }

    func testQuestionWithoutOperationsCannotBeRejected() async {
        let store = ControlledConversation(session: session, json: { _ in
            self.reply(capabilities: ["answer": .bool(true)], extra: self.questionExtra(operations: []))
        })
        await store.refresh()
        XCTAssertFalse(store.canPerform(.respond("q", "reject")))
    }
}

extension SessionControlV1Tests {
    private func queueItem(_ status: String) -> JSONValue {
        .object(["id": .string("dev:7"), "status": .string(status), "text": .string("hi")])
    }
}

/// Queued messages steered, edited in place, and the queue's pause.
extension SessionControlV1Tests {
    private func waiting(_ id: String, text: String = "next", truncated: Bool = false, images: UInt64 = 0) -> JSONValue {
        .object(["id": .string(id), "text": .string(text), "text_truncated": .bool(truncated), "image_count": .number(images),
                 "status": .string("queued"), "error": .null])
    }
    /// A running session whose queue the Host lists as `queue`, and the mutations sent to it.
    private func queueing(_ queue: @escaping () -> [JSONValue], steer: Bool = true, extra: [String: JSONValue] = [:], draft: ConversationDraft? = nil,
                          answer: @escaping ([String: JSONValue]) -> JSONValue? = { _ in nil }) -> (ControlledConversation, () -> [[String: JSONValue]]) {
        var mutations: [[String: JSONValue]] = []
        let store = ControlledConversation(session: session, draft: draft, json: { body in
            if body["id"] != nil {
                mutations.append(body)
                if let answer = answer(body) { return answer }
            }
            var fields: [String: JSONValue] = ["running": .bool(true), "queue": .array(queue())]
            fields.merge(extra) { _, new in new }
            return self.reply(capabilities: ["steer": .bool(steer), "enqueue": .bool(true)], extra: fields)
        })
        return (store, { mutations })
    }

    func testSteerQueuedSendsQueueId() async {
        let (store, mutations) = queueing({ [self.waiting("dev:1")] })
        await store.refresh()
        XCTAssertTrue(store.canPerform(.steerQueued("dev:1")))
        XCTAssertFalse(store.canPerform(.steerQueued("dev:2")))
        await store.perform(.steerQueued("dev:1"))
        XCTAssertEqual(mutations().map { $0["type"]?.string }, ["steer"])
        XCTAssertEqual(mutations().first?["queue_id"]?.string, "dev:1")
        XCTAssertNil(mutations().first?["text"])
        let (unsteerable, _) = queueing({ [self.waiting("dev:1")] }, steer: false)
        await unsteerable.refresh()
        XCTAssertFalse(unsteerable.canPerform(.steerQueued("dev:1")))
    }

    func testEditQueuedSendsTextAndQueueId() async {
        let (store, mutations) = queueing({ [self.waiting("dev:1", text: "old")] })
        await store.refresh()
        XCTAssertTrue(store.canBeginEditing("dev:1"))
        store.beginEditing("dev:1")
        XCTAssertEqual(store.text, "old")
        XCTAssertEqual(store.editingQueued?.id, "dev:1")
        store.text = "new"
        await store.perform(.editQueued("dev:1", store.text))
        XCTAssertEqual(mutations().map { $0["type"]?.string }, ["edit_queued"])
        XCTAssertEqual(mutations().first?["queue_id"]?.string, "dev:1")
        XCTAssertEqual(mutations().first?["text"]?.string, "new")
        // Saved: the composer is empty and no longer editing.
        XCTAssertEqual(store.text, "")
        XCTAssertNil(store.editingQueueID)
        XCTAssertNil(store.editNotice)
    }

    func testEditUnavailableForTruncatedItem() async {
        let (store, _) = queueing({ [self.waiting("dev:1", truncated: true)] })
        await store.refresh()
        XCTAssertFalse(store.canPerform(.editQueued("dev:1", "new")))
        XCTAssertFalse(store.canBeginEditing("dev:1"))
        XCTAssertTrue(store.canPerform(.cancelQueued("dev:1")))
        store.beginEditing("dev:1")
        XCTAssertNil(store.editingQueueID)
    }

    // An edit waits for an empty composer: it would replace what is there.
    func testEditWaitsForAnEmptyComposer() async {
        let (store, _) = queueing({ [self.waiting("dev:1")] })
        await store.refresh()
        store.text = "draft"
        XCTAssertFalse(store.canBeginEditing("dev:1"))
        store.beginEditing("dev:1")
        XCTAssertEqual(store.text, "draft")
        XCTAssertNil(store.editingQueueID)
        // Photos still being prepared are on their way into it.
        store.text = ""
        store.preparingPhotos = true
        XCTAssertFalse(store.canBeginEditing("dev:1"))
        store.preparingPhotos = false
        XCTAssertTrue(store.canBeginEditing("dev:1"))
    }

    func testCancelledEditEmptiesTheComposer() async {
        let (store, mutations) = queueing({ [self.waiting("dev:1", text: "old")] })
        await store.refresh()
        store.beginEditing("dev:1")
        store.text = "changed"
        store.cancelEditing()
        XCTAssertEqual(store.text, "")
        XCTAssertNil(store.editingQueueID)
        XCTAssertTrue(mutations().isEmpty)
    }

    // The message went before the edit reached it: the text stays to be sent on its own.
    func testEditOfAMessageAlreadySentKeepsTheText() async {
        let (store, _) = queueing({ [self.waiting("dev:1", text: "old")] },
                                  answer: { $0["type"]?.string == "edit_queued" ? .object(["error": .string("queue_item_not_pending")]) : nil })
        await store.refresh()
        store.beginEditing("dev:1")
        store.text = "new"
        await store.perform(.editQueued("dev:1", store.text))
        XCTAssertEqual(store.text, "new")
        XCTAssertNil(store.editingQueueID)
        XCTAssertEqual(store.editNotice, "已发出，未修改")
        XCTAssertNil(store.error)
        XCTAssertFalse(store.hasUnconfirmedMutation)
        store.text = ""
        XCTAssertNil(store.editNotice)
    }

    // Seen leaving the queue while being edited, it says so at once rather than leave a send that can't go.
    func testEditedMessageLeavingTheQueueEndsTheEdit() async {
        var queue = [waiting("dev:1", text: "old")]
        let (store, _) = queueing({ queue })
        await store.refresh()
        store.beginEditing("dev:1")
        store.text = "new"
        queue = []
        await store.refresh()
        XCTAssertNil(store.editingQueueID)
        XCTAssertEqual(store.editNotice, "已发出，未修改")
        XCTAssertEqual(store.text, "new")
    }

    // A restarted computer lost its queue rather than sent it, as the restart warning says.
    func testEditEndsWithoutSayingSentWhenTheComputerRestarts() async {
        var epoch = "host-1"
        let store = ControlledConversation(session: session, json: { _ in
            self.reply(epoch: epoch, capabilities: ["steer": .bool(true)],
                       extra: ["running": .bool(true), "queue": .array(epoch == "host-1" ? [self.waiting("dev:1", text: "old")] : [])])
        })
        await store.refresh()
        store.beginEditing("dev:1")
        epoch = "host-2"
        await store.refresh()
        XCTAssertNil(store.editingQueueID)
        XCTAssertNil(store.editNotice)
        XCTAssertNotNil(store.restartWarning)
        XCTAssertEqual(store.text, "old")
    }

    // The computer numbers its queue afresh each run: the same id may name another message.
    func testEditEndsWhenTheComputerRestartsWithTheSameID() async {
        var epoch = "host-1"
        var mutations: [[String: JSONValue]] = []
        let store = ControlledConversation(session: session, json: { body in
            if body["id"] != nil { mutations.append(body) }
            return self.reply(epoch: epoch, capabilities: ["steer": .bool(true)],
                              extra: ["running": .bool(true), "queue": .array([self.waiting("dev:1", text: epoch == "host-1" ? "old" : "other")])])
        })
        await store.refresh()
        store.beginEditing("dev:1")
        epoch = "host-2"
        await store.refresh()
        XCTAssertNil(store.editingQueueID)
        XCTAssertNil(store.editingQueued)
        XCTAssertNil(store.editNotice)
        XCTAssertTrue(mutations.isEmpty)
    }

    // The draft keeps the edit with its text: back in the conversation, sending still saves it in place.
    func testEditRestoredFromASavedDraftSavesInPlace() async {
        let defaults = UserDefaults(suiteName: "edit-\(UUID().uuidString)")!
        var mutations: [[String: JSONValue]] = []
        let request: BridgeRequestHandler = { body in
            if body["id"] != nil { mutations.append(body) }
            return self.reply(capabilities: ["steer": .bool(true)], extra: ["running": .bool(true), "queue": .array([self.waiting("dev:1", text: "old")])])
        }
        let first = ControlledConversation(session: session,
            draft: ConversationDraftStore(defaults: defaults).draft(host: "mac", provider: "codex", sessionID: "native"), json: request)
        await first.refresh()
        first.beginEditing("dev:1")
        first.text = "new"
        let reopened = ControlledConversation(session: session,
            draft: ConversationDraftStore(defaults: defaults).draft(host: "mac", provider: "codex", sessionID: "native"), json: request)
        await reopened.refresh()
        XCTAssertEqual(reopened.editingQueued?.id, "dev:1")
        XCTAssertEqual(reopened.text, "new")
        await reopened.perform(.editQueued("dev:1", reopened.text))
        XCTAssertEqual(mutations.map { $0["type"]?.string }, ["edit_queued"])
        XCTAssertNil(reopened.editingQueueID)
        XCTAssertNil(ConversationDraftStore(defaults: defaults).draft(host: "mac", provider: "codex", sessionID: "native").editingQueueID)
    }

    // Another draft's text is not the edit's: switching to it ends the edit.
    func testSwitchingDraftsEndsTheEdit() async {
        let drafts = ConversationDraftStore(defaults: UserDefaults(suiteName: "switch-\(UUID().uuidString)")!)
        let alias = drafts.draft(host: "mac", provider: "codex", sessionID: "remote:alias")
        drafts.draft(host: "mac", provider: "codex", sessionID: "native").text = "other draft"
        drafts.link(alias, host: "mac", provider: "codex", sessionID: "native")
        let (store, _) = queueing({ [self.waiting("dev:1", text: "old")] }, draft: alias)
        await store.refresh()
        store.beginEditing("dev:1")
        store.switchAlternativeDraft()
        XCTAssertNil(store.editingQueueID)
        XCTAssertEqual(store.text, "other draft")
    }

    // An edit that took and then went at once says nothing went unedited, even when the composer
    // kept text typed while it was saved.
    func testSavedEditLeavesNoNotice() async {
        var queue = [waiting("dev:1", text: "old")]
        var typing: ControlledConversation?
        let (store, _) = queueing({ queue }, answer: { body in
            guard body["type"]?.string == "edit_queued" else { return nil }
            queue = []
            typing?.text = "new, and more"
            return nil
        })
        typing = store
        await store.refresh()
        store.beginEditing("dev:1")
        store.text = "new"
        await store.perform(.editQueued("dev:1", store.text))
        XCTAssertNil(store.editingQueueID)
        XCTAssertNil(store.editNotice)
        XCTAssertEqual(store.text, "new, and more")
    }

    // A steer goes whether or not the queue is paused.
    func testSteerAllowedWhileQueuePaused() async {
        let (store, mutations) = queueing({ [self.waiting("dev:1")] }, extra: [
            "running": .bool(false), "queue_paused": .bool(true), "queue_pause": .object(["code": .string("stopped"), "message": .null])])
        await store.refresh()
        XCTAssertTrue(store.queuePaused)
        XCTAssertTrue(store.canPerform(.steerQueued("dev:1")))
        await store.perform(.steerQueued("dev:1"))
        XCTAssertEqual(mutations().map { $0["type"]?.string }, ["steer"])
    }

    // A message queued on the computer has no receipt: once sent it is listed nowhere, and goes.
    func testMessageQueuedOnTheComputerLeavesOnceSent() async {
        var queue = [waiting("dev:1")]
        var reads: [String] = []
        let store = ControlledConversation(session: session, json: { body in
            if body["type"]?.string == "message" {
                reads.append(body["message_id"]?.string ?? "")
                return .object(["error": .string("message_not_found")])
            }
            return self.reply(capabilities: ["steer": .bool(true)], extra: ["running": .bool(true), "queue": .array(queue)])
        })
        await store.refresh()
        queue = []
        await store.refresh()
        XCTAssertTrue(store.queue.isEmpty)
        XCTAssertFalse(store.canPerform(.steerQueued("dev:1")))
        XCTAssertTrue(reads.isEmpty)
        XCTAssertNil(store.error)
    }

    func testQueuePauseReasonParses() async {
        func pause(_ value: JSONValue, paused: Bool = true) async -> ControlledConversation {
            let (store, _) = queueing({ [self.waiting("dev:1")] }, extra: ["queue_paused": .bool(paused), "queue_pause": value])
            await store.refresh()
            return store
        }
        let stopped = await pause(.object(["code": .string("stopped"), "message": .null]))
        XCTAssertEqual(stopped.queuePause?.code, "stopped")
        XCTAssertEqual(stopped.queuePauseText, "由于你中断了当前响应，队列已暂停")
        XCTAssertTrue(stopped.canPerform(.resumeQueue))
        let failed = await pause(.object(["code": .string("agent_exited"), "message": .null]))
        XCTAssertEqual(failed.queuePause?.code, "agent_exited")
        XCTAssertEqual(failed.queuePauseText, "队列已暂停：Agent 进程已退出")
        let refused = await pause(.object(["code": .string("agent_error"), "message": .string("Overloaded")]))
        XCTAssertEqual(refused.queuePauseText, "队列已暂停：Agent 报错\nOverloaded")
        let running = await pause(.null, paused: false)
        XCTAssertNil(running.queuePause)
        XCTAssertNil(running.queuePauseText)
    }

    func testQueueItemsReadImageCount() async {
        let (store, _) = queueing({ [self.waiting("dev:1", text: "", images: 2), self.waiting("dev:2", truncated: true)] })
        await store.refresh()
        XCTAssertEqual(store.queue.map(\.id), ["dev:1", "dev:2"])
        XCTAssertEqual(store.queue.map(\.imageCount), [2, 0])
        XCTAssertEqual(store.queue.map(\.textTruncated), [false, true])
    }

    // As with `enqueue`, a message with images may go without text; one without may not.
    func testBlankEditNeedsImages() async {
        let (store, mutations) = queueing({ [self.waiting("dev:1", images: 2), self.waiting("dev:2")] })
        await store.refresh()
        await store.perform(.editQueued("dev:2", "  "))
        XCTAssertTrue(mutations().isEmpty)
        await store.perform(.editQueued("dev:1", ""))
        XCTAssertEqual(mutations().map { $0["queue_id"]?.string }, ["dev:1"])
    }

    // A newer Host's snapshot: values this build doesn't know read as unknown, never as blanks or
    // a crash, and what it knows still works.
    func testUnknownSnapshotValuesFallBack() async throws {
        var snapshot = ControlJSON.snapshot(reply(capabilities: ["approve": .bool(true)]))
        snapshot.session.status = .UNRECOGNIZED(9); snapshot.session.kind = .UNRECOGNIZED(9)
        var queued = Meerkat_V1_QueueItem()
        queued.id = "phone:q"; queued.text = "later"; queued.status = .UNRECOGNIZED(9)
        snapshot.queue = [queued]
        var pending = Meerkat_V1_Pending()
        pending.id = "p"; pending.kind = .approval; pending.content = "Bash pwd"
        pending.operations = [.UNRECOGNIZED(9), .reject]
        pending.detail = "not json"
        var other = Meerkat_V1_Pending()
        other.id = "o"; other.kind = .UNRECOGNIZED(9); other.content = "Something new"
        snapshot.pending = [pending, other]
        snapshot.worktree.state = .UNRECOGNIZED(9)
        var result = Meerkat_V1_ApprovalResult()
        result.pendingID = "old"; result.status = .UNRECOGNIZED(9)
        snapshot.approvalResults = [result]
        var message = Meerkat_V1_Message()
        message.role = .UNRECOGNIZED(9); message.text = "from a newer Host"
        var item = Meerkat_V1_Item()
        item.index = 0; item.kind = .message(message)
        snapshot.messages = [item]
        let store = ControlledConversation(session: session, send: controlSend { _ in
            .conversation(snapshot)
        })
        await store.refresh()
        XCTAssertNil(store.error)
        XCTAssertEqual(store.session.status, "done")
        XCTAssertEqual(store.queue.first?.statusText, "未知状态（unknown）")
        XCTAssertEqual(store.pendingRequests.map(\.operations), [["reject"], []])
        XCTAssertEqual(store.pendingRequests.first?.detail, .null)
        XCTAssertEqual(store.pendingRequests.last?.kind, "unknown")
        XCTAssertFalse(store.pendingRequests.last!.actionable)
        XCTAssertTrue(store.canPerform(.respond("p", "reject")))
        XCTAssertNil(store.worktree)
        XCTAssertEqual(store.approvalResults.first?.status, "unknown")
        XCTAssertEqual(store.messages.map(\.text), ["from a newer Host"])
        XCTAssertEqual(store.messages.map(\.user), [false])
    }

    func testAReceiptWithoutItsSnapshotIsNotTakenAsDone() async {
        let snapshot = ControlJSON.snapshot(reply(capabilities: ["send": .bool(true)]))
        let store = ControlledConversation(session: session, send: controlSend { kind in
            if case .conversation = kind { return .conversation(snapshot) }
            var receipt = Meerkat_V1_Receipt(); receipt.result = .accepted
            return .receipt(receipt)
        })
        await store.refresh()
        store.text = "go"
        await store.send()
        XCTAssertEqual(store.error, BridgeFailure.host("invalid_response").localizedDescription)
        XCTAssertTrue(store.hasUnconfirmedMutation, "kept to retry")
        XCTAssertEqual(store.text, "go")
    }

    /// A change the Host read and did not carry out (`Failure`) shows as a refusal did: the text
    /// stays, the change is not kept to retry.
    func testAFailedChangeKeepsTheTextAndIsNotRetried() async {
        var sent: [[String: JSONValue]] = []
        let store = ControlledConversation(session: session, json: { body in
            guard body["type"]?.string == "conversation" else {
                sent.append(body)
                return .object(["error": .string("session_busy"), "result": .string("rejected")])
            }
            return self.reply(capabilities: ["send": .bool(true)])
        })
        await store.refresh()
        store.text = "go"
        await store.send()
        XCTAssertEqual(sent.map { $0["type"]?.string }, ["send"])
        XCTAssertEqual(sent.first?["text"]?.string, "go")
        XCTAssertEqual(store.error, BridgeFailure.host("session_busy").localizedDescription)
        XCTAssertFalse(store.hasUnconfirmedMutation)
        XCTAssertEqual(store.text, "go")
    }
}
