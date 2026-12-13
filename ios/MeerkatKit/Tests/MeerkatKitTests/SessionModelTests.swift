import XCTest
@testable import MeerkatKit

@MainActor
final class SessionModelTests: XCTestCase {
    private func choice(_ id: String, _ name: String) -> Meerkat_V1_ModelOption {
        ControlFixture.model(id, name, description: "\(name), described")
    }
    /// An `options` reply whose Codex models are `codex` (unset while the Host reads them).
    private func options(codex: [Meerkat_V1_ModelOption]?) -> Meerkat_V1_OptionsResult {
        var models = ["claude": [choice("default", "Default (recommended)")]]
        models["codex"] = codex
        return ControlFixture.options(epoch: "e1", projects: [("/p", "P", false)],
                                      agents: [("codex", "Codex"), ("claude", "Claude Code")], models: models)
    }
    private var codexModels: [Meerkat_V1_ModelOption] { [choice("gpt-a", "GPT A"), choice("gpt-b", "GPT B"), ControlFixture.model("")] }
    private func model(current: String? = "gpt-a", pending: String? = nil, error: JSONValue = .null) -> JSONValue {
        .object(["current": current.map(JSONValue.string) ?? .null, "name": current.map { .string($0.uppercased()) } ?? .null,
                 "pending": pending.map(JSONValue.string) ?? .null, "applies": .string("next_turn"), "error": error])
    }
    private func snapshot(model: JSONValue = .null, capabilities: [String: JSONValue] = ["set_model": .bool(true)]) -> JSONValue {
        var value: [String: JSONValue] = ["epoch": .string("e1"), "messages": .array([]), "session": .object([
            "provider": .string("codex"), "session_id": .string("s1"), "kind": .string("owned"), "cwd": .string("/project")]),
            "capabilities": .object(capabilities), "pending": .array([])]
        if model != .null { value["model"] = model }
        return .object(value)
    }
    private var session: CatalogSession { CatalogSession(snapshot()["session"])! }

    func testModelReadsWhatRunsWhatWasChosenAndWhyItDidNotTake() {
        let running = SessionModel(ControlJSON.model(model()))
        XCTAssertEqual(running.selected, "gpt-a")
        XCTAssertTrue(running.nextTurn)
        XCTAssertEqual(running.title(in: nil), "GPT-A")
        XCTAssertNil(running.errorText)

        let chosen = SessionModel(ControlJSON.model(model(pending: "gpt-b")))
        XCTAssertEqual(chosen.selected, "gpt-b")
        let choices = ModelChoice.list(options(codex: codexModels), provider: "codex")
        XCTAssertEqual(choices?.map(\.id), ["gpt-a", "gpt-b"], "a row without an id is left out")
        XCTAssertEqual(chosen.title(in: choices), "GPT B")
        XCTAssertEqual(chosen.title(in: nil), "gpt-b")
        XCTAssertEqual(SessionModel(ControlJSON.model(model(current: nil))).title(in: nil), "默认模型")

        let refused = SessionModel(ControlJSON.model(model(error: .object(["code": .string("model_refused"), "message": .string("No such model")]))))
        XCTAssertEqual(refused.errorText, "Agent 未接受这个模型：No such model")
        XCTAssertNil(ModelChoice.list(options(codex: nil), provider: "codex"), "still being read")
    }

    func testSettingAModelNeedsTheCapabilityAndAListedModel() async {
        var requests: [[String: JSONValue]] = []
        var listed: [Meerkat_V1_ModelOption]?
        let store = ControlledConversation(session: session, json: { body in
            requests.append(body)
            return self.snapshot(model: self.model())
        }, others: optionsSend { self.options(codex: listed) })
        await store.refresh()
        XCTAssertEqual(store.model?.current, "gpt-a")
        XCTAssertFalse(store.canPerform(.setModel("gpt-b")), "the list is not read yet")
        await store.loadModels()
        XCTAssertNil(store.models, "the Host is still reading it")
        listed = codexModels
        await store.loadModels()
        XCTAssertEqual(store.models?.map(\.name), ["GPT A", "GPT B"])
        XCTAssertFalse(store.canPerform(.setModel("gpt-z")), "not offered")
        XCTAssertTrue(store.canPerform(.setModel("gpt-b")))
        await store.perform(.setModel("gpt-b"))
        let sent = requests.last!
        XCTAssertEqual(sent["type"], .string("set_model"))
        XCTAssertEqual(sent["option"], .string("gpt-b"))
        XCTAssertEqual(sent["session_id"], .string("s1"))

        // A session the phone may not drive offers no choice.
        let readOnly = ControlledConversation(session: session, json: { _ in self.snapshot(capabilities: [:]) },
                                              others: optionsSend { self.options(codex: self.codexModels) })
        await readOnly.refresh()
        await readOnly.loadModels()
        XCTAssertNil(readOnly.model)
        XCTAssertFalse(readOnly.canPerform(.setModel("gpt-a")))
    }

    func testANewSessionSendsAListedModelAndForgetsItWithAnotherAgent() async {
        var created: [String: JSONValue]?
        var listed: [Meerkat_V1_ModelOption]?
        let composer = SessionComposer(send: ControlJSON.send({ body in
            created = body
            return .object(["session": .object(["provider": .string("codex"), "session_id": .string("new"),
                "kind": .string("owned"), "cwd": .string("/p")])])
        }, others: optionsSend { self.options(codex: listed) }))
        await composer.loadOptions()
        XCTAssertNil(composer.models["codex"], "still being read")
        XCTAssertEqual(composer.models["claude"]?.map(\.id), ["default"])
        listed = codexModels
        await composer.loadModels()
        XCTAssertEqual(composer.models["codex"]?.map(\.id), ["gpt-a", "gpt-b"])
        composer.model = "gpt-b"
        composer.text = "hi"
        _ = await composer.submit()
        XCTAssertEqual(created?["model"], .string("gpt-b"))
        // Another Agent's model means nothing to this one.
        composer.provider = "claude"
        XCTAssertNil(composer.model)

        // One the list does not name is not sent.
        composer.provider = "codex"
        composer.model = "gpt-z"
        composer.text = "again"
        _ = await composer.submit()
        XCTAssertNil(created?["model"])
    }

    private func leveled(_ id: String, _ efforts: [String], isDefault: Bool = false) -> Meerkat_V1_ModelOption {
        ControlFixture.model(id, id.uppercased(), efforts: efforts, isDefault: isDefault)
    }

    func testEffortReadsItsLevelsAndWhatTheModelTakes() {
        let effort = SessionEffort(ControlJSON.effort(.object(["current": .string("high"), "pending": .null, "applies": .string("now"),
            "options": .array(["low", "high"].map(JSONValue.string)), "error": .null])))
        XCTAssertEqual(effort.selected, "high")
        XCTAssertFalse(effort.nextTurn)
        // A level the model in use does not take checks none.
        let stale = SessionEffort(ControlJSON.effort(.object(["current": .string("max"), "pending": .null, "applies": .string("now"),
            "options": .array([.string("low")]), "error": .object(["code": .string("effort_refused"),
                                                                   "message": .string("Claude Code runs at max")])])))
        XCTAssertNil(stale.selected)
        XCTAssertEqual(stale.errorText, "Agent 未接受这档推理强度：Claude Code runs at max")
        XCTAssertEqual(EffortLevel.name("xhigh"), "超高")
        XCTAssertEqual(EffortLevel.name("turbo"), "turbo")
        let choices = ModelChoice.list(options(codex: [leveled("gpt-a", ["low", "high"], isDefault: true)]), provider: "codex")
        XCTAssertEqual(choices?.first?.efforts, ["low", "high"])
        XCTAssertEqual(choices?.first?.isDefault, true)
    }

    func testSettingAnEffortNeedsTheCapabilityAndAnOfferedLevel() async {
        var requests: [[String: JSONValue]] = []
        let store = ControlledConversation(session: session, json: { body in
            requests.append(body)
            var value = self.snapshot(model: self.model(), capabilities: ["set_effort": .bool(true)])
            if case var .object(fields) = value {
                fields["effort"] = .object(["current": .string("low"), "pending": .null, "applies": .string("next_turn"),
                    "options": .array(["low", "high"].map(JSONValue.string)), "error": .null])
                value = .object(fields)
            }
            return value
        })
        await store.refresh()
        XCTAssertEqual(store.effort?.selected, "low")
        XCTAssertFalse(store.canPerform(.setEffort("max")), "not offered")
        XCTAssertTrue(store.canPerform(.setEffort("high")))
        await store.perform(.setEffort("high"))
        XCTAssertEqual(requests.last?["type"], .string("set_effort"))
        XCTAssertEqual(requests.last?["option"], .string("high"))
    }

    func testANewSessionStartsAtAnEffortItsModelTakes() async {
        var created: [String: JSONValue]?
        let composer = SessionComposer(send: ControlJSON.send({ body in
            created = body
            return .object(["session": .object(["provider": .string("codex"), "session_id": .string("new"),
                "kind": .string("owned"), "cwd": .string("/p")])])
        }, others: optionsSend {
            self.options(codex: [self.leveled("gpt-a", ["low", "high"], isDefault: true),
                                 self.leveled("gpt-b", ["low"]), self.leveled("gpt-c", [])])
        }))
        await composer.loadOptions()
        // No model chosen: the default's levels.
        XCTAssertEqual(composer.efforts, ["low", "high"])
        composer.effort = "high"
        composer.model = "gpt-b"
        XCTAssertNil(composer.effort, "gpt-b takes only low")
        composer.effort = "low"
        composer.model = "gpt-a"
        XCTAssertEqual(composer.effort, "low", "gpt-a takes it too")
        composer.text = "hi"
        _ = await composer.submit()
        XCTAssertEqual(created?["model"], .string("gpt-a"))
        XCTAssertEqual(created?["effort"], .string("low"))
        composer.model = "gpt-c"
        XCTAssertTrue(composer.efforts.isEmpty)
        XCTAssertNil(composer.effort)
    }
}
