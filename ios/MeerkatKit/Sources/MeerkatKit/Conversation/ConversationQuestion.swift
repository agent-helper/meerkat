import Foundation

/// Questions an Agent asked and ended its turn on (Codex's `request_user_input_async`), as the
/// Host's catalog detail gives them; a later user turn answers them by `id`.
public struct ConversationQuestions: Equatable, Sendable {
    public struct Item: Equatable, Sendable {
        public var title: String
        /// Choices offered; empty when the answer is to be written.
        public var options: [String]

        public init(title: String, options: [String]) {
            self.title = title
            self.options = options
        }
    }

    public var id: String
    public var items: [Item]
    /// The message as sent, which lists the options too; what copying the question gives.
    public var text: String

    public init(id: String, items: [Item], text: String) {
        self.id = id
        self.items = items
        self.text = text
    }

    /// `nil` without any question.
    init?(_ questions: Meerkat_V1_Questions, text: String) {
        let items = questions.items.map { Item(title: $0.title, options: $0.options) }
        guard !items.isEmpty else { return nil }
        self.init(id: questions.id, items: items, text: text)
    }
}

/// A user turn that answers such questions, as the Codex app sends it, read as desktop's
/// `agent_history::answers`: `<send_user_message_question_reply>` around a JSON list.
public struct ConversationAnswers: Equatable, Sendable {
    public struct Answer: Equatable, Sendable {
        /// The asking item's id and the question's position in it, when the reply names them.
        public var questionID: String?
        public var index: Int?
        public var question: String
        public var answer: String

        public init(questionID: String?, index: Int?, question: String, answer: String) {
            self.questionID = questionID
            self.index = index
            self.question = question
            self.answer = answer
        }
    }

    public var answers: [Answer]

    /// What the turn says: its answers, one per line.
    public var text: String { answers.map(\.answer).joined(separator: "\n") }

    public init(answers: [Answer]) {
        self.answers = answers
    }

    /// The structured answers read by the Host; nil without any.
    init?(_ answers: Meerkat_V1_Answers) {
        guard !answers.items.isEmpty else { return nil }
        self.init(answers: answers.items.map {
            Answer(questionID: $0.hasQuestionID ? $0.questionID : nil,
                   index: $0.hasIndex ? Int(exactly: $0.index) : nil,
                   question: $0.question, answer: $0.answer)
        })
    }
}

extension ConversationTimeline {
    /// What the user answered to each of `questions`, as a later user turn says; `nil` where
    /// nothing answers it yet.
    public func answers(to questions: ConversationQuestions) -> [String?] {
        let given = items.flatMap { item -> [ConversationAnswers.Answer] in
            guard case let .answers(answers) = item.content else { return [] }
            return answers.answers
        }
        return questions.items.enumerated().map { index, item in
            given.last { answer in
                if let id = answer.questionID { return id == questions.id && answer.index == index }
                return answer.question.trimmingCharacters(in: .whitespaces) == item.title.trimmingCharacters(in: .whitespaces)
            }?.answer
        }
    }
}
