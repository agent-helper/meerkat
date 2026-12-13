import XCTest
@testable import MeerkatKit

/// Questions an Agent waits on (Claude's AskUserQuestion, Codex's requestUserInput): read from
/// the pending list, answered through a form that checks what the Host checks, and sent as
/// `Respond { operation: ANSWER, answers }`.
@MainActor
final class PendingQuestionTests: XCTestCase {
    private func question(_ text: String, header: String = "", options: [(String, String)] = [],
                          multi: Bool = false, other: Bool = false, secret: Bool = false) -> Meerkat_V1_PendingQuestion {
        var question = Meerkat_V1_PendingQuestion()
        question.header = header; question.question = text
        question.options = options.map { label, description in
            var option = Meerkat_V1_PendingQuestion.Option()
            option.label = label; option.description_p = description
            return option
        }
        question.multiSelect = multi; question.other = other; question.secret = secret
        return question
    }
    private func pending(_ questions: [Meerkat_V1_PendingQuestion], id: String = "q",
                         operations: [Meerkat_V1_Operation] = [.answer]) -> Meerkat_V1_Pending {
        var pending = Meerkat_V1_Pending()
        pending.id = id; pending.kind = .question; pending.content = "AskUserQuestion\n{…}"
        pending.operations = operations; pending.questions = questions
        return pending
    }
    /// A session's snapshot with `pending`, the Host offering an answer while one waits.
    private func snapshot(_ pending: [Meerkat_V1_Pending], answer: Bool? = nil, epoch: String = "host-1") -> Meerkat_V1_Snapshot {
        var snapshot = ControlJSON.snapshot(.object([
            "epoch": .string(epoch), "messages": .array([]),
            "session": .object(["provider": .string("claude"), "session_id": .string("native"), "kind": .string("owned"),
                                "cwd": .string("/project")]),
            "capabilities": .object(["answer": .bool(answer ?? !pending.isEmpty)]),
        ]))
        snapshot.pending = pending
        return snapshot
    }
    private var session: CatalogSession {
        CatalogSession(provider: "claude", sessionID: "native", title: "", cwd: "/project", status: "needs_input",
                       kind: "owned", projectID: nil, projectName: nil, temporary: nil, updated: nil)
    }
    private func form(_ questions: [Meerkat_V1_PendingQuestion]) -> QuestionForm {
        QuestionForm(questions.map(PendingQuestion.init))
    }
    /// A store showing `waiting`; each answer it sends is kept in `sent` and answered by `reply`,
    /// by default a receipt whose snapshot has nothing waiting.
    private func store(_ waiting: Meerkat_V1_Snapshot, draft: ConversationDraft? = nil,
                       sent: @escaping (Meerkat_V1_Respond) -> Void,
                       reply: (@MainActor (Meerkat_V1_Respond) throws -> Meerkat_V1_ControlReply.OneOf_Kind)? = nil) -> ControlledConversation {
        let answered = snapshot([])
        return ControlledConversation(session: session, draft: draft, send: controlSend { kind in
            switch kind {
            case .conversation: return .conversation(waiting)
            case let .respond(respond):
                sent(respond)
                if let reply { return try reply(respond) }
                var receipt = Meerkat_V1_Receipt()
                receipt.result = .accepted; receipt.snapshot = answered
                return .receipt(receipt)
            default: throw BridgeFailure.host("unsupported")
            }
        })
    }

    // MARK: Reading the pending list

    func testAQuestionRequestReadsWhatItAsks() throws {
        let request = try XCTUnwrap(SessionPendingRequest(pending([
            question("Which color do you prefer?", header: "Color", options: [("Red", "Warm"), ("Blue", "")], other: true),
            question("Password?", other: true, secret: true),
            question("Toppings?", options: [("Cheese", ""), ("Olives", "Salty")], multi: true),
        ])))
        XCTAssertEqual(request.kind, "question")
        XCTAssertEqual(request.operations, ["answer"])
        XCTAssertEqual(request.questions, [
            PendingQuestion(header: "Color", question: "Which color do you prefer?",
                            options: [.init(label: "Red", description: "Warm"), .init(label: "Blue")],
                            multiSelect: false, other: true, secret: false),
            PendingQuestion(header: nil, question: "Password?", options: [], multiSelect: false, other: true, secret: true),
            PendingQuestion(header: nil, question: "Toppings?",
                            options: [.init(label: "Cheese"), .init(label: "Olives", description: "Salty")],
                            multiSelect: true, other: false, secret: false),
        ])
        XCTAssertTrue(request.actionable)
        XCTAssertTrue(request.answerable)
    }

    func testAnswerIsNamedBothWays() {
        for name in ["approve", "reject", "start_auto", "start_accept_edits", "start", "answer"] {
            let operation = SessionPendingRequest.operation(name)
            XCTAssertNotNil(operation, name)
            XCTAssertEqual(operation.flatMap(SessionPendingRequest.name), name)
        }
        XCTAssertEqual(SessionPendingRequest.operation("answer"), .answer)
    }

    /// Only a question the Host offers to answer, and says what it asks, gets the card; one
    /// without either is left to the computer.
    func testOnlyAQuestionTheHostOffersIsPrompted() async {
        let asked = [question("Color?", options: [("Red", "")])]
        let cases: [(Meerkat_V1_Pending, Bool)] = [
            (pending(asked), true),
            (pending(asked, operations: []), false),
            (pending([]), false),
        ]
        for (waiting, prompted) in cases {
            let store = store(snapshot([waiting]), sent: { _ in })
            await store.refresh()
            XCTAssertEqual(store.promptedRequest?.id, prompted ? "q" : nil, "\(waiting.operations) \(waiting.questions.count)")
            XCTAssertEqual(store.canAnswer("q"), prompted)
            // A question is answered, never approved or rejected.
            XCTAssertFalse(store.canPerform(.respond("q", "approve")))
            XCTAssertFalse(store.canPerform(.respond("q", "reject")))
        }
        // An approval is still prompted as before, and is no question to answer.
        var approval = Meerkat_V1_Pending()
        approval.id = "a"; approval.kind = .approval; approval.content = "Bash pwd"; approval.operations = [.approve, .reject]
        let store = store(snapshot([approval]), sent: { _ in })
        await store.refresh()
        XCTAssertEqual(store.promptedRequest?.id, "a")
        XCTAssertFalse(store.canAnswer("a"))
    }

    // MARK: The form, checked as the Host checks it

    func testTheFormIsIncompleteUntilEveryQuestionIsAnswered() {
        var form = form([question("Color?", options: [("Red", ""), ("Blue", "")]),
                         question("Size?", options: [("S", ""), ("M", "")])])
        XCTAssertFalse(form.complete)
        XCTAssertEqual(form.unanswered, 2)
        form.pick(1, in: 0)
        XCTAssertFalse(form.complete)
        XCTAssertEqual(form.unanswered, 1)
        XCTAssertNil(form.wire)
        form.pick(0, in: 1)
        XCTAssertTrue(form.complete)
        XCTAssertEqual(form.unanswered, 0)
        XCTAssertEqual(form.wire?.map(\.index), [0, 1])
        XCTAssertEqual(form.wire?.map(\.answers), [["Blue"], ["S"]])
    }

    func testASingleChoiceTakesOneAnswer() {
        var form = form([question("Color?", options: [("Red", ""), ("Blue", "")])])
        form.pick(0, in: 0)
        form.pick(1, in: 0)
        XCTAssertFalse(form.isPicked(0, in: 0))
        XCTAssertTrue(form.isPicked(1, in: 0))
        XCTAssertEqual(form.answers(to: 0), ["Blue"])
        // Picking it again keeps it picked: a single choice is changed, not emptied.
        form.pick(1, in: 0)
        XCTAssertEqual(form.answers(to: 0), ["Blue"])
    }

    func testAMultipleChoiceTakesSeveralInTheAgentsOrder() {
        var form = form([question("Toppings?", options: [("Cheese", ""), ("Olives", ""), ("Ham, smoked", "")], multi: true)])
        form.pick(2, in: 0)
        form.pick(0, in: 0)
        // A label with a comma goes as it is.
        XCTAssertEqual(form.answers(to: 0), ["Cheese", "Ham, smoked"])
        form.pick(2, in: 0)
        form.pick(0, in: 0)
        XCTAssertNil(form.answers(to: 0), "at least one")
        XCTAssertFalse(form.complete)
    }

    func testOwnWordsOnlyWhereTheQuestionTakesThem() {
        var closed = form([question("Color?", options: [("Red", ""), ("Blue", "")])])
        closed.setText("Green", in: 0)
        XCTAssertFalse(closed.takesOwnWords(0))
        XCTAssertNil(closed.answers(to: 0))

        // A single choice is either an option or the user's words: typing takes the place of the
        // option, picking one sets the words aside (kept, should the user come back to them).
        var open = form([question("Color?", options: [("Red", ""), ("Blue", "")], other: true)])
        XCTAssertTrue(open.takesOwnWords(0))
        open.pick(0, in: 0)
        open.setText("Green", in: 0)
        XCTAssertFalse(open.isPicked(0, in: 0))
        XCTAssertTrue(open.writes(in: 0))
        XCTAssertEqual(open.answers(to: 0), ["Green"])
        open.pick(1, in: 0)
        XCTAssertFalse(open.writes(in: 0))
        XCTAssertEqual(open.text(in: 0), "Green")
        XCTAssertEqual(open.answers(to: 0), ["Blue"])
        open.chooseOwnWords(in: 0)
        XCTAssertFalse(open.isPicked(1, in: 0))
        XCTAssertEqual(open.answers(to: 0), ["Green"])
        // Chosen but blank is no answer.
        open.setText("  ", in: 0)
        XCTAssertNil(open.answers(to: 0))

        // A multiple choice takes the words beside the options picked, while there are any.
        var several = form([question("Toppings?", options: [("Cheese", ""), ("Olives", "")], multi: true, other: true)])
        several.pick(1, in: 0)
        several.setText("Basil", in: 0)
        XCTAssertEqual(several.answers(to: 0), ["Olives", "Basil"])
        several.setText("", in: 0)
        XCTAssertEqual(several.answers(to: 0), ["Olives"])

        // With nothing to pick, the words are the answer.
        var written = form([question("Name?", other: true)])
        XCTAssertTrue(written.writes(in: 0))
        XCTAssertNil(written.answers(to: 0))
        written.setText("Zed", in: 0)
        XCTAssertEqual(written.answers(to: 0), ["Zed"])
    }

    func testOwnWordsNamingAnOptionPickedGoOnce() {
        var several = form([question("Toppings?", options: [("Cheese", ""), ("Olives", "")], multi: true, other: true)])
        several.pick(1, in: 0)
        several.setText(" Olives ", in: 0)
        XCTAssertEqual(several.answers(to: 0), ["Olives"])
        // Naming one not picked, they go as words.
        several.setText("Cheese", in: 0)
        XCTAssertEqual(several.answers(to: 0), ["Olives", "Cheese"])
    }

    func testOwnWordsAreTrimmedButASecretGoesAsTyped() {
        var form = form([question("Name?", other: true), question("Password?", other: true, secret: true)])
        form.setText("  Zed \n", in: 0)
        form.setText(" pa ss ", in: 1)
        XCTAssertEqual(form.wire?.map(\.answers), [["Zed"], [" pa ss "]])
        form.setText(" \n ", in: 1)
        XCTAssertNil(form.answers(to: 1), "a blank secret is no answer")
    }

    func testAnAnswerOverTheLimitCannotGo() {
        var form = form([question("Name?", other: true)])
        form.setText(String(repeating: "é", count: 8_192), in: 0) // 16384 bytes
        XCTAssertNotNil(form.answers(to: 0))
        XCTAssertNil(form.problem(in: 0))
        form.setText(String(repeating: "é", count: 8_192) + "x", in: 0)
        XCTAssertNil(form.answers(to: 0))
        XCTAssertEqual(form.problem(in: 0), "答案过长（最多 16,384 字节）")
        XCTAssertFalse(form.complete)
    }

    func testOutOfRangeIsHarmless() {
        var form = form([question("Color?", options: [("Red", "")])])
        form.pick(5, in: 0)
        form.pick(0, in: 3)
        form.setText("x", in: 3)
        XCTAssertNil(form.answers(to: 0))
        XCTAssertNil(form.answers(to: 3))
        XCTAssertFalse(form.isPicked(5, in: 0))
    }

    // MARK: Sending the answers

    func testAnswersGoAsRespondAnswerWithoutAReviewToken() async throws {
        let asked = [question("Color?", options: [("Red", ""), ("Blue", "")], other: true),
                     question("Toppings?", options: [("Cheese", ""), ("Olives", "")], multi: true)]
        var sent: [Meerkat_V1_Respond] = []
        let store = store(snapshot([pending(asked)]), sent: { sent.append($0) })
        await store.refresh()
        var form = form(asked)
        form.setText("Green", in: 0)
        form.pick(1, in: 1); form.pick(0, in: 1)
        let failure = await store.answer("q", with: form)
        XCTAssertNil(failure)
        let respond = try XCTUnwrap(sent.first)
        XCTAssertEqual(sent.count, 1)
        XCTAssertEqual(respond.pendingID, "q")
        XCTAssertEqual(respond.operation, .answer)
        XCTAssertEqual(respond.epoch, "host-1")
        XCTAssertEqual(respond.provider, .claude)
        XCTAssertEqual(respond.sessionID, "native")
        XCTAssertFalse(respond.id.isEmpty)
        XCTAssertEqual(respond.answers.map(\.index), [0, 1])
        XCTAssertEqual(respond.answers.map(\.answers), [["Green"], ["Cheese", "Olives"]])
        XCTAssertFalse(respond.hasReviewToken)
        XCTAssertFalse(respond.hasFeedback)
        // The receipt's snapshot is taken: nothing waits any more.
        XCTAssertTrue(store.pendingRequests.isEmpty)
        XCTAssertNil(store.promptedRequest)
        XCTAssertFalse(store.sending)
        XCTAssertNil(store.error)
    }

    func testNothingGoesUntilTheFormIsCompleteAndTheHostOffersAnAnswer() async {
        let asked = [question("Color?", options: [("Red", "")])]
        var sent: [Meerkat_V1_Respond] = []
        let incomplete = store(snapshot([pending(asked)]), sent: { sent.append($0) })
        await incomplete.refresh()
        let unanswered = await incomplete.answer("q", with: form(asked))
        XCTAssertNotNil(unanswered)

        var form = form(asked)
        form.pick(0, in: 0)
        let unoffered = store(snapshot([pending(asked)], answer: false), sent: { sent.append($0) })
        await unoffered.refresh()
        XCTAssertFalse(unoffered.canAnswer("q"))
        let refused = await unoffered.answer("q", with: form)
        XCTAssertNotNil(refused)

        // A form for other questions than the request asks now.
        let changed = store(snapshot([pending([question("Size?", options: [("S", "")])])]), sent: { sent.append($0) })
        await changed.refresh()
        let stale = await changed.answer("q", with: form)
        XCTAssertNotNil(stale)
        XCTAssertTrue(sent.isEmpty)
    }

    /// A refusal says why, in words for answers, and leaves nothing to retry: the form keeps the
    /// user's choices for another go.
    func testARefusedAnswerSaysWhy() async {
        let asked = [question("Color?", options: [("Red", "")])]
        var form = form(asked)
        form.pick(0, in: 0)
        for (code, text) in [("invalid_input", "主机未接受这些答案，请检查每个问题的回答后重试"),
                             ("stale_pending", "这个问题已在别处回答或已被撤回"),
                             ("control_unavailable", "Agent 当前无法接收回答"),
                             ("not_a_question", "这项请求不是问题，请刷新状态")] {
            let store = store(snapshot([pending(asked)]), sent: { _ in }, reply: { _ in
                var failure = Meerkat_V1_Failure(); failure.code = code
                return .failure(failure)
            })
            await store.refresh()
            let failure = await store.answer("q", with: form)
            XCTAssertEqual(failure, text, code)
            XCTAssertFalse(store.hasUnconfirmedMutation, code)
            XCTAssertFalse(store.sending, code)
            XCTAssertEqual(store.pendingRequests.map(\.id), ["q"], code)
        }
    }

    /// An answer that may have reached the Host goes again under the same id, so the Host
    /// replays its receipt instead of answering twice; it is never saved with the draft, since
    /// an answer may be secret.
    func testAnAnswerThatTimedOutGoesAgainUnderTheSameID() async {
        let asked = [question("Password?", other: true, secret: true)]
        let defaults = UserDefaults(suiteName: "answers-\(UUID().uuidString)")!
        let draft = ConversationDraftStore(defaults: defaults).draft(host: "mac", provider: "claude", sessionID: "native")
        var sent: [Meerkat_V1_Respond] = []
        var fail = true
        let answered = snapshot([])
        let store = store(snapshot([pending(asked)]), draft: draft, sent: { sent.append($0) }, reply: { _ in
            if fail { throw BridgeFailure.timedOut }
            var receipt = Meerkat_V1_Receipt()
            receipt.result = .accepted; receipt.snapshot = answered
            return .receipt(receipt)
        })
        await store.refresh()
        var form = form(asked)
        form.setText("hunter2", in: 0)
        let timedOut = await store.answer("q", with: form)
        XCTAssertEqual(timedOut, BridgeFailure.timedOut.localizedDescription)
        XCTAssertNil(draft.pendingMutation)
        XCTAssertFalse(store.hasUnconfirmedMutation)
        XCTAssertFalse(defaults.dictionaryRepresentation().values.contains { "\($0)".contains("hunter2") })
        _ = await store.answer("q", with: form)
        // Other words are another answer, under another id.
        form.setText("hunter3", in: 0)
        _ = await store.answer("q", with: form)
        fail = false
        let done = await store.answer("q", with: form)
        XCTAssertNil(done)
        XCTAssertEqual(sent.count, 4)
        XCTAssertEqual(sent[1].id, sent[0].id, "the same answers again go under the same id")
        XCTAssertNotEqual(sent[2].id, sent[0].id)
        XCTAssertEqual(sent[3].id, sent[2].id)
        XCTAssertTrue(store.pendingRequests.isEmpty)
    }

    /// Answers held for a retry are let go once they can't go again: their question no longer
    /// waits, or the Host restarted. Nothing typed, secrets and all, stays in memory for nothing.
    func testAnAnswerHeldForARetryIsForgottenOnceItCannotGoAgain() async {
        let asked = [question("Password?", other: true, secret: true)]
        var current = snapshot([pending(asked)])
        var sent: [Meerkat_V1_Respond] = []
        let store = ControlledConversation(session: session, send: controlSend { kind in
            switch kind {
            case .conversation: return .conversation(current)
            case let .respond(respond):
                sent.append(respond)
                throw BridgeFailure.timedOut
            default: throw BridgeFailure.host("unsupported")
            }
        })
        await store.refresh()
        var form = form(asked)
        form.setText("hunter2", in: 0)
        _ = await store.answer("q", with: form)
        XCTAssertNotNil(store.answerAttempt)
        // Answered elsewhere, or withdrawn.
        current = snapshot([])
        await store.refresh()
        XCTAssertNil(store.answerAttempt)
        // Asked again under the same id, the same answers are another answer.
        current = snapshot([pending(asked)])
        await store.refresh()
        _ = await store.answer("q", with: form)
        XCTAssertEqual(sent.count, 2)
        XCTAssertNotEqual(sent[1].id, sent[0].id)
        XCTAssertNotNil(store.answerAttempt)
        // The Host restarted: the question waiting is another run's.
        current = snapshot([pending(asked)], epoch: "host-2")
        await store.refresh()
        XCTAssertNil(store.answerAttempt)
    }

    func testAnswerCodesAreExplained() {
        for code in ["not_a_question", "operation_unsupported", "no_pending_question"] {
            XCTAssertNotNil(BridgeFailure.explanation(of: code), code)
        }
    }
}
