import XCTest
@testable import MeerkatKit

final class ConversationQuestionTests: XCTestCase {
    private static let reply = #"<send_user_message_question_reply>\#n[{"answer":"猫","question":"猫还是狗？","questionItemId":"[\"request_user_input_async\",\"call_1\",0]"}]\#n</send_user_message_question_reply>"#

    func testHostQuestionsReadWithTheirOptions() throws {
        let value = try Meerkat_V1_Questions(jsonString: #"{"id":"call_1","items":[{"title":"猫还是狗？","options":["猫","狗"]},{"title":"为什么？","options":[]}]}"#)
        let questions = try XCTUnwrap(ConversationQuestions(value, text: "猫还是狗？\n- 猫\n- 狗"))
        XCTAssertEqual(questions.id, "call_1")
        XCTAssertEqual(questions.items, [.init(title: "猫还是狗？", options: ["猫", "狗"]), .init(title: "为什么？", options: [])])
        XCTAssertNil(ConversationQuestions(Meerkat_V1_Questions(), text: "x"))
        XCTAssertNil(ConversationQuestions(try Meerkat_V1_Questions(jsonString: #"{"id":"call_1","items":[]}"#), text: "x"))
    }

    func testTimelineFindsTheAnswerByQuestionIDOrTitle() {
        let questions = ConversationQuestions(id: "call_1", items: [.init(title: "猫还是狗？", options: ["猫", "狗"]), .init(title: "颜色？", options: ["红"])],
                                              text: "")
        var timeline = ConversationTimeline()
        timeline.upsert(ConversationItem(content: .questions(questions)))
        XCTAssertEqual(timeline.answers(to: questions), [nil, nil])
        timeline.upsert(ConversationItem(content: .answers(ConversationAnswers(answers: [.init(questionID: "call_1", index: 0, question: "猫还是狗？", answer: "猫")]))))
        timeline.upsert(ConversationItem(content: .answers(ConversationAnswers(answers: [.init(questionID: nil, index: nil, question: "颜色？", answer: "红")]))))
        XCTAssertEqual(timeline.answers(to: questions), ["猫", "红"])
        // Another question's answer is not this one's.
        let other = ConversationQuestions(id: "call_2", items: [.init(title: "猫还是狗？", options: ["猫"])], text: "")
        XCTAssertEqual(timeline.answers(to: other), [nil])
    }

    func testHostAnswersReadFromProtobuf() throws {
        let host = try Meerkat_V1_Answers(jsonString: #"{"items":[{"questionId":"call_1","index":"0","question":"猫还是狗？","answer":"猫"},{"question":"Q","answer":"a"}]}"#)
        XCTAssertEqual(ConversationAnswers(host)?.answers,
                       [.init(questionID: "call_1", index: 0, question: "猫还是狗？", answer: "猫"), .init(questionID: nil, index: nil, question: "Q", answer: "a")])
        XCTAssertNil(ConversationAnswers(Meerkat_V1_Answers()))
    }
}
