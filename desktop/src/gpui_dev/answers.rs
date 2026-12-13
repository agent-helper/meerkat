use super::{Conversation, DesktopAction};
use crate::state::{Selection, State, answers::AnswerEdit};
use gpui_kit::{
    base::Selectable,
    component::{
        ActiveTheme, Disableable,
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
    },
    prelude::FluentBuilder,
    *,
};
use meerkat_protocol::view::PendingRequest;
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Inputs(HashMap<(String, usize), (Entity<InputState>, Subscription)>);

impl Inputs {
    pub(super) fn sync(
        &mut self,
        state: &State,
        key: &Selection,
        window: &mut Window,
        cx: &mut Context<Conversation>,
    ) {
        let shown = state.shown_of(key);
        let pending = shown
            .as_ref()
            .and_then(|shown| shown.detail)
            .map_or(&[][..], |detail| &detail.pending);
        self.0.retain(|(id, index), _| {
            pending.iter().any(|request| {
                request.id == *id
                    && request
                        .questions
                        .get(*index)
                        .is_some_and(|question| question.other)
            })
        });
        for request in pending {
            let draft = shown.as_ref().and_then(|shown| {
                state.chat.answers.get(&(
                    shown.host_id.clone(),
                    shown.address?.clone(),
                    request.id.clone(),
                ))
            });
            for (index, question) in request
                .questions
                .iter()
                .enumerate()
                .filter(|(_, question)| question.other)
            {
                let text = draft.map_or_else(String::new, |draft| draft.question(index).typed);
                let field = self
                    .0
                    .entry((request.id.clone(), index))
                    .or_insert_with(|| {
                        let input =
                            cx.new(|cx| InputState::new(window, cx).masked(question.secret));
                        let key = key.clone();
                        let pending_id = request.id.clone();
                        let subscription = cx.subscribe_in(
                            &input,
                            window,
                            move |view, input, event, window, cx| {
                                if matches!(event, InputEvent::Change) {
                                    view.pane_action(
                                        &key,
                                        DesktopAction::EditAnswer {
                                            pending_id: pending_id.clone(),
                                            question: index,
                                            edit: AnswerEdit::Text(
                                                input.read(cx).unmask_value().to_string(),
                                            ),
                                        },
                                        window,
                                        cx,
                                    );
                                }
                            },
                        );
                        (input, subscription)
                    });
                if field.0.read(cx).unmask_value().as_str() != text {
                    field
                        .0
                        .update(cx, |input, cx| input.set_value(text, window, cx));
                }
            }
        }
    }
}

pub(super) fn render(
    view: &Conversation,
    key: &Selection,
    request: &PendingRequest,
    disabled: bool,
    cx: &mut Context<Conversation>,
) -> impl IntoElement {
    let locale = view.state.locale();
    let draft = view.state.shown_of(key).and_then(|shown| {
        view.state.chat.answers.get(&(
            shown.host_id.clone(),
            shown.address?.clone(),
            request.id.clone(),
        ))
    });
    let disabled = disabled
        || request.unavailable_reason.is_some()
        || draft.is_some_and(|draft| draft.sending.is_some());
    let fields = &view.panes[key].answers.0;
    let mut form = div().flex().flex_col().gap_2();
    for (index, question) in request.questions.iter().enumerate() {
        let picked = draft
            .map(|draft| draft.question(index).picked)
            .unwrap_or_default();
        let options = question.options.iter().enumerate().map(|(option, choice)| {
            let key = key.clone();
            let pending_id = request.id.clone();
            Button::new(("option", option))
                .outline()
                .selected(picked.contains(&option))
                .disabled(disabled)
                .label(choice.label.clone())
                .when(!choice.description.is_empty(), |button| {
                    button.tooltip(choice.description.clone())
                })
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.pane_action(
                        &key,
                        DesktopAction::EditAnswer {
                            pending_id: pending_id.clone(),
                            question: index,
                            edit: AnswerEdit::Pick(option),
                        },
                        window,
                        cx,
                    );
                }))
        });
        form = form.child(
            div()
                .id(("question", index))
                .flex()
                .flex_col()
                .gap_1()
                .when(!question.header.is_empty(), |row| {
                    row.child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().primary)
                            .child(question.header.clone()),
                    )
                })
                .child(question.question.clone())
                .child(div().flex().flex_wrap().gap_1().children(options))
                .when_some(
                    fields.get(&(request.id.clone(), index)),
                    |row, (input, _)| {
                        row.child(
                            Input::new(input)
                                .disabled(disabled)
                                .aria_label(question.question.clone()),
                        )
                    },
                )
                .when(
                    draft.is_some_and(|draft| draft.too_long(&request.questions, index)),
                    |row| {
                        row.child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().danger)
                                .child(locale.text("Answer is too long", "回答过长")),
                        )
                    },
                ),
        );
    }
    let answers = draft.and_then(|draft| draft.answers(&request.questions));
    let key = key.clone();
    let pending_id = request.id.clone();
    form.when_some(
        draft.and_then(|draft| draft.problem.as_ref()),
        |form, problem| {
            form.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(super::composer_notice(problem, locale)),
            )
        },
    )
    .child(
        Button::new("answer")
            .primary()
            .label(if draft.is_some_and(|draft| draft.sending.is_some()) {
                locale.text("Sending…", "正在发送…")
            } else {
                locale.text("Send answers", "发送回答")
            })
            .disabled(disabled || answers.is_none())
            .on_click(cx.listener(move |view, _, window, cx| {
                if let Some(answers) = answers.clone() {
                    view.pane_action(
                        &key,
                        DesktopAction::AnswerQuestion {
                            pending_id: pending_id.clone(),
                            answers,
                        },
                        window,
                        cx,
                    );
                }
            })),
    )
}
