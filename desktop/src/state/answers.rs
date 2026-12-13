//! The answers the user puts together for an Agent's questions: what is picked and typed
//! for each question of a pending request, kept by its Host, session and request until the
//! Host drops the request, and what came of the last answer sent. Sending is
//! `answer_question` (`session_actions`).
use super::State;
use crate::drafts::Notice;
use crate::hosts::{OperationStatus, Ticket};
use meerkat_protocol::view::{
    ClientReplyPayload, HostId, OperationFailure, PendingKind, PendingQuestion, PendingRequest,
    QuestionAnswer, SessionAddress, SessionResource,
};

/// One change to the answer put together for a question.
#[derive(Clone, Debug, PartialEq)]
pub enum AnswerEdit {
    /// Option `n` of the question: a single choice's one answer, in place of words typed;
    /// one more of several picked, or let go when it was.
    Pick(usize),
    /// The words typed for it (a question that takes the user's own), in place of a single
    /// choice's option unless blank.
    Text(String),
}

/// What is picked and typed for one question.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answering {
    /// The options picked, by index, in their order.
    pub picked: Vec<usize>,
    pub typed: String,
}

/// The answer put together for the questions of a pending request.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnswerDraft {
    /// By the question's index; one not reached yet has nothing.
    pub questions: Vec<Answering>,
    /// The answer on its way to the Host: not sent again meanwhile.
    pub sending: Option<Ticket>,
    /// What came of the last answer sent, when it did not go through.
    pub problem: Option<Notice>,
}

/// Where an answer is kept: the Host, the session and its pending request.
pub(super) type AnswerKey = (HostId, SessionAddress, String);

/// The most UTF-8 bytes one answer may take, as the Host takes it.
const LONGEST: usize = 16384;

/// The words `typed` for `question` as they go: trimmed, but a secret's as typed (spaces may
/// be part of it); `None` when blank.
fn words<'a>(question: &PendingQuestion, typed: &'a str) -> Option<&'a str> {
    let trimmed = typed.trim();
    if trimmed.is_empty() {
        None
    } else if question.secret {
        Some(typed)
    } else {
        Some(trimmed)
    }
}

impl AnswerDraft {
    /// What is picked and typed for question `index`.
    pub fn question(&self, index: usize) -> Answering {
        self.questions.get(index).cloned().unwrap_or_default()
    }

    /// One answer for each of `questions`, in their order: the labels picked in their
    /// options' order, then the words typed (see [`words`]) unless they name an option
    /// picked; a single choice's one or the other. `None` while one has none, or one longer
    /// than the Host takes ([`LONGEST`]), or nothing is asked.
    pub fn answers(&self, questions: &[PendingQuestion]) -> Option<Vec<QuestionAnswer>> {
        if questions.is_empty() {
            return None;
        }
        questions
            .iter()
            .enumerate()
            .map(|(index, question)| {
                let answering = self.questions.get(index)?;
                let picked: Vec<String> = answering
                    .picked
                    .iter()
                    .filter_map(|n| question.options.get(*n))
                    .map(|option| option.label.clone())
                    .collect();
                let typed = words(question, &answering.typed).map(str::to_owned);
                let answers: Vec<String> = if question.multi_select {
                    let typed = typed.filter(|typed| !picked.contains(typed));
                    picked.into_iter().chain(typed).collect()
                } else {
                    typed
                        .or_else(|| picked.into_iter().next())
                        .into_iter()
                        .collect()
                };
                let fits = answers.iter().all(|answer| answer.len() <= LONGEST);
                (!answers.is_empty() && fits).then_some(QuestionAnswer {
                    index: index as u32,
                    answers,
                })
            })
            .collect()
    }

    /// The words typed for question `index` of `questions`, as they would go, are longer than
    /// the Host takes ([`LONGEST`]).
    pub fn too_long(&self, questions: &[PendingQuestion], index: usize) -> bool {
        let (Some(question), Some(answering)) = (questions.get(index), self.questions.get(index))
        else {
            return false;
        };
        words(question, &answering.typed).is_some_and(|words| words.len() > LONGEST)
    }

    /// Applies `edit` to question `index` of `questions`; an option or a question not asked,
    /// or words for a question that takes none, change nothing.
    fn edit(&mut self, questions: &[PendingQuestion], index: usize, edit: AnswerEdit) {
        let Some(question) = questions.get(index) else {
            return;
        };
        let applies = match &edit {
            AnswerEdit::Pick(n) => *n < question.options.len(),
            AnswerEdit::Text(_) => question.other,
        };
        if !applies {
            return;
        }
        if self.questions.len() < questions.len() {
            self.questions
                .resize_with(questions.len(), Default::default);
        }
        let answering = &mut self.questions[index];
        match edit {
            AnswerEdit::Pick(n) if question.multi_select => {
                match answering.picked.binary_search(&n) {
                    Ok(at) => {
                        answering.picked.remove(at);
                    }
                    Err(at) => answering.picked.insert(at, n),
                }
            }
            AnswerEdit::Pick(n) => {
                answering.picked = vec![n];
                answering.typed.clear();
            }
            AnswerEdit::Text(text) => {
                if !question.multi_select && !text.trim().is_empty() {
                    answering.picked.clear();
                }
                answering.typed = text;
            }
        }
    }

    /// Keeps `answers` to `questions` as picked and typed: an answer naming an option picks
    /// it, any other is the words typed.
    pub(super) fn hold(&mut self, questions: &[PendingQuestion], answers: &[QuestionAnswer]) {
        if self.questions.len() < questions.len() {
            self.questions
                .resize_with(questions.len(), Default::default);
        }
        for answer in answers {
            let index = answer.index as usize;
            let (Some(question), Some(answering)) =
                (questions.get(index), self.questions.get_mut(index))
            else {
                continue;
            };
            *answering = Answering::default();
            for text in &answer.answers {
                match question.options.iter().position(|o| o.label == *text) {
                    Some(n) if !answering.picked.contains(&n) => answering.picked.push(n),
                    Some(_) => {}
                    None => answering.typed = text.clone(),
                }
            }
            answering.picked.sort_unstable();
        }
    }
}

impl State {
    /// Where the answer to the session shown's pending request `pending_id` is kept, and the
    /// request; `None` unless it is a question waiting there.
    pub(super) fn question_asked(&self, pending_id: &str) -> Option<(AnswerKey, &PendingRequest)> {
        let shown = self.shown()?;
        let address = shown.address?;
        let request =
            shown.detail?.pending.iter().find(|request| {
                request.id == pending_id && request.kind == PendingKind::Question
            })?;
        let key = (
            shown.host_id.clone(),
            address.clone(),
            pending_id.to_owned(),
        );
        Some((key, request))
    }

    /// The answer put together for the session shown's pending request `pending_id`.
    #[cfg(test)]
    pub fn answer_draft(&self, pending_id: &str) -> Option<&AnswerDraft> {
        let shown = self.shown()?;
        let key = (
            shown.host_id.clone(),
            shown.address?.clone(),
            pending_id.to_owned(),
        );
        self.chat.answers.get(&key)
    }

    /// Changes the answer to question `question` of the session shown's pending request
    /// `pending_id`; nothing changes while an answer to it is on its way.
    pub(super) fn edit_answer(&mut self, pending_id: String, question: usize, edit: AnswerEdit) {
        let Some((key, request)) = self.question_asked(&pending_id) else {
            return;
        };
        let questions = request.questions.clone();
        let draft = self.chat.answers.entry(key).or_default();
        if draft.sending.is_none() {
            draft.edit(&questions, question, edit);
        }
    }

    /// Takes the Host's reply to the answer `ticket` carried: why it did not go through,
    /// when it did not. False when `ticket` carried none.
    pub(super) fn answer_replied(&mut self, ticket: Ticket, status: &OperationStatus) -> bool {
        let Some(draft) = self
            .chat
            .answers
            .values_mut()
            .find(|draft| draft.sending == Some(ticket))
        else {
            return false;
        };
        draft.sending = None;
        draft.problem = match status {
            OperationStatus::Replied(payload) => match payload.as_ref() {
                ClientReplyPayload::Failure(failure) => Some(Notice::Refused((**failure).clone())),
                _ => None,
            },
            OperationStatus::Failed(failure) => Some(Notice::Refused(failure.clone())),
            OperationStatus::NotSent(_) => Some(Notice::Offline),
            // The reply was lost: it may have gone, and the Host then drops the question.
            OperationStatus::Unknown { .. } | OperationStatus::Unresolved(_) => {
                Some(Notice::Unknown)
            }
            OperationStatus::Error(message) => Some(Notice::Refused(OperationFailure {
                code: "internal".into(),
                message: message.clone(),
            })),
            OperationStatus::Queued | OperationStatus::Resolved(_) => None,
        };
        true
    }

    /// Lets go of the answers to the requests no longer pending, as far as their
    /// conversations are read: the request answered here or elsewhere, or withdrawn.
    pub(super) fn prune_answers(&mut self) {
        let gone: Vec<AnswerKey> = self
            .chat
            .answers
            .keys()
            .filter(|(host, session, id)| {
                match self.session_resource(host, session, SessionResource::Conversation) {
                    Some(ClientReplyPayload::Conversation(detail)) => {
                        !detail.pending.iter().any(|pending| pending.id == *id)
                    }
                    _ => false,
                }
            })
            .cloned()
            .collect();
        for key in gone {
            self.chat.answers.remove(&key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_protocol::view::QuestionOption;

    /// A question with `options`, taking words of the user's own.
    fn asked(options: &[&str], multi_select: bool, secret: bool) -> PendingQuestion {
        PendingQuestion {
            header: String::new(),
            question: "Which?".into(),
            options: options
                .iter()
                .map(|label| QuestionOption {
                    label: (*label).into(),
                    description: String::new(),
                })
                .collect(),
            multi_select,
            other: true,
            secret,
        }
    }

    /// A draft for one question: options `picked`, and `typed`.
    fn draft(picked: &[usize], typed: &str) -> AnswerDraft {
        AnswerDraft {
            questions: vec![Answering {
                picked: picked.to_vec(),
                typed: typed.into(),
            }],
            ..Default::default()
        }
    }

    fn one(answers: &[&str]) -> Option<Vec<QuestionAnswer>> {
        Some(vec![QuestionAnswer {
            index: 0,
            answers: answers.iter().map(|a| (*a).to_owned()).collect(),
        }])
    }

    #[test]
    fn words_over_the_hosts_limit_are_no_answer() {
        let single = [asked(&["Red"], false, false)];
        let longest = "é".repeat(16384 / 2);
        assert_eq!(draft(&[], &longest).answers(&single), one(&[&longest]));
        // Spaces around them don't go, so they don't count.
        let spaced = format!(" {longest}\n");
        assert_eq!(draft(&[], &spaced).answers(&single), one(&[&longest]));
        assert!(!draft(&[], &spaced).too_long(&single, 0));
        let over = format!("{longest}x");
        assert!(draft(&[], &over).answers(&single).is_none(), "too long");
        assert!(draft(&[], &over).too_long(&single, 0));
        // Beside options picked too.
        let several = [asked(&["S", "M"], true, false)];
        assert!(draft(&[0], &over).answers(&several).is_none(), "too long");
        assert!(draft(&[0], &over).too_long(&several, 0));
    }

    #[test]
    fn a_secret_goes_as_typed() {
        let secret = [asked(&[], false, true)];
        assert_eq!(
            draft(&[], "  pass word ").answers(&secret),
            one(&["  pass word "])
        );
        assert_eq!(draft(&[], " \t ").answers(&secret), None, "blank is none");
        // Other words go trimmed.
        let plain = [asked(&[], false, false)];
        assert_eq!(
            draft(&[], "  pass word ").answers(&plain),
            one(&["pass word"])
        );
    }

    #[test]
    fn words_naming_an_option_picked_go_once() {
        let several = [asked(&["S", "M", "L"], true, false)];
        assert_eq!(draft(&[0, 1], " M ").answers(&several), one(&["S", "M"]));
        // Naming one not picked, they go as words.
        assert_eq!(draft(&[0], "L").answers(&several), one(&["S", "L"]));
    }
}
