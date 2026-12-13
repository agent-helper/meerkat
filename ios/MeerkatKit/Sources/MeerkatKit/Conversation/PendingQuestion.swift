import Foundation

/// A question an Agent waits on the user to answer (Claude's `AskUserQuestion`, Codex's
/// `requestUserInput`): one of a question request's `questions`, in the Agent's order.
public struct PendingQuestion: Equatable, Sendable {
    public struct Option: Equatable, Sendable {
        /// What the answer says when this option is picked.
        public let label: String
        /// What picking it means; nil when the Agent says nothing.
        public let description: String?

        public init(label: String, description: String? = nil) {
            self.label = label
            self.description = description
        }
    }

    /// A short heading; nil when the Agent gives none.
    public let header: String?
    public let question: String
    /// The answers offered, in the Agent's order; none when the user writes the answer.
    public let options: [Option]
    /// Several options may be picked.
    public let multiSelect: Bool
    /// Words of the user's own are taken besides the options (always, when there are none).
    public let other: Bool
    /// The answer is a password or the like: typed masked, and never shown back.
    public let secret: Bool

    public init(header: String?, question: String, options: [Option], multiSelect: Bool, other: Bool, secret: Bool) {
        self.header = header
        self.question = question
        self.options = options
        self.multiSelect = multiSelect
        self.other = other
        self.secret = secret
    }

    init(_ question: Meerkat_V1_PendingQuestion) {
        self.init(header: question.header.isEmpty ? nil : question.header, question: question.question,
                  options: question.options.map {
                      Option(label: $0.label, description: $0.description_p.isEmpty ? nil : $0.description_p)
                  },
                  multiSelect: question.multiSelect, other: question.other, secret: question.secret)
    }
}

/// What the user has answered so far to a question request, and the answers it makes, checked
/// as the Host checks them: one answer per question, each the labels of the options picked and
/// any words of the user's own; a single choice exactly one of these, a multiple choice at least
/// one; words of one's own only where the question takes them; each non-blank and at most
/// ``longest`` bytes.
///
/// A single choice is either an option or the user's words: typing takes the place of the
/// option, and picking one sets the words aside, kept should the user come back to them. A
/// multiple choice takes the words beside the options picked, while there are any, and once
/// should they name one picked.
public struct QuestionForm: Equatable, Sendable {
    /// The most bytes one answer may take.
    public static let longest = 16_384

    public let questions: [PendingQuestion]
    /// The options picked, by index, per question.
    private var picked: [Set<Int>]
    /// A single choice answered in the user's own words rather than an option, per question.
    private var writing: [Bool]
    private var texts: [String]

    public init(_ questions: [PendingQuestion]) {
        self.questions = questions
        picked = Array(repeating: [], count: questions.count)
        writing = Array(repeating: false, count: questions.count)
        texts = Array(repeating: "", count: questions.count)
    }

    public func isPicked(_ option: Int, in question: Int) -> Bool {
        questions.indices.contains(question) && picked[question].contains(option)
    }

    /// Question `question` takes words of the user's own.
    public func takesOwnWords(_ question: Int) -> Bool {
        questions.indices.contains(question) && questions[question].other
    }

    /// The user's words are (part of) the answer to `question`.
    public func writes(in question: Int) -> Bool {
        guard takesOwnWords(question) else { return false }
        let asked = questions[question]
        if asked.options.isEmpty { return true }
        return asked.multiSelect ? !Self.blank(texts[question]) : writing[question]
    }

    /// The words typed for `question`, whether or not they answer it now.
    public func text(in question: Int) -> String {
        questions.indices.contains(question) ? texts[question] : ""
    }

    /// Picks option `option` of `question`: alone, for a single choice, else picked or put back.
    public mutating func pick(_ option: Int, in question: Int) {
        guard questions.indices.contains(question), questions[question].options.indices.contains(option) else { return }
        if questions[question].multiSelect {
            if picked[question].remove(option) == nil { picked[question].insert(option) }
        } else {
            picked[question] = [option]
            writing[question] = false
        }
    }

    /// Answers single choice `question` with the user's words instead of an option.
    public mutating func chooseOwnWords(in question: Int) {
        guard takesOwnWords(question), !questions[question].multiSelect else { return }
        picked[question] = []
        writing[question] = true
    }

    /// Sets the user's words for `question`; typing any answers a single choice with them.
    public mutating func setText(_ text: String, in question: Int) {
        guard takesOwnWords(question) else { return }
        texts[question] = text
        if !text.isEmpty { chooseOwnWords(in: question) }
    }

    /// What answers `question`, as the Host takes it; nil while it is unanswered, or answered
    /// in a way the Host would refuse.
    public func answers(to question: Int) -> [String]? {
        guard questions.indices.contains(question) else { return nil }
        let asked = questions[question]
        var answers = asked.options.indices.filter { picked[question].contains($0) }.map { asked.options[$0].label }
        if writes(in: question) {
            guard let words = ownWords(question) else { return nil }
            // Naming an option picked, they are that option, once.
            if !answers.contains(words) { answers.append(words) }
        }
        guard !answers.isEmpty, asked.multiSelect || answers.count == 1,
              answers.allSatisfy({ !Self.blank($0) && $0.utf8.count <= Self.longest }) else { return nil }
        return answers
    }

    /// Why what the user wrote for `question` can't go, beyond its being unanswered.
    public func problem(in question: Int) -> String? {
        guard writes(in: question), let words = ownWords(question), words.utf8.count > Self.longest else { return nil }
        return "答案过长（最多 16,384 字节）"
    }

    /// How many questions have no answer yet.
    public var unanswered: Int { questions.indices.filter { answers(to: $0) == nil }.count }
    /// Every question has an answer the Host takes.
    public var complete: Bool { !questions.isEmpty && unanswered == 0 }

    /// One answer per question, by its index, as `Respond.answers` carries them; nil until complete.
    var wire: [Meerkat_V1_QuestionAnswer]? {
        guard !questions.isEmpty else { return nil }
        var all: [Meerkat_V1_QuestionAnswer] = []
        for index in questions.indices {
            guard let texts = answers(to: index) else { return nil }
            var answer = Meerkat_V1_QuestionAnswer()
            answer.index = UInt32(index); answer.answers = texts
            all.append(answer)
        }
        return all
    }

    /// The user's words for `question` as they go: trimmed, but a secret as typed (spaces may be
    /// part of it); nil when blank.
    private func ownWords(_ question: Int) -> String? {
        let text = texts[question]
        guard !Self.blank(text) else { return nil }
        return questions[question].secret ? text : text.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func blank(_ text: String) -> Bool {
        text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
}
