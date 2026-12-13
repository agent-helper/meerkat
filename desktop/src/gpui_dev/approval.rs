use super::{Conversation, DesktopAction};
use crate::gpui_dev::monospace_font;
use crate::state::Selection;
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme, Disableable, Icon, StyledExt, button::Button, scroll::ScrollableElement,
    },
    prelude::FluentBuilder,
    *,
};

pub(super) fn render(
    view: &Conversation,
    key: &Selection,
    cx: &mut Context<Conversation>,
) -> Option<AnyElement> {
    let shown = view.state.shown_of(key)?;
    if shown.external() || shown.resumable() {
        return None;
    }
    let detail = shown.detail?;
    if detail.pending.is_empty() {
        return None;
    }
    let mut pending = super::reading_column()
        .id("pending")
        .flex_none()
        .flex()
        .flex_col()
        .gap_2();
    for request in &detail.pending {
        let whole = view
            .state
            .chat
            .pending_texts
            .get(&(
                shown.host_id.clone(),
                detail.session.clone(),
                request.id.clone(),
            ))
            .filter(|text| text.complete);
        let has_token =
            request.review_token.is_some() || whole.is_some_and(|text| text.review_token.is_some());
        let request_text = whole
            .map(|text| text.text.as_str())
            .or(request.detail_json.as_deref())
            .unwrap_or(&request.summary);
        let mono = monospace_font();
        let palette = super::palette(cx);
        let head_icon = match request.kind {
            meerkat_protocol::view::PendingKind::Approval => IconName::Shield,
            _ => IconName::Info,
        };
        let mut card = div()
            .id(SharedString::from(request.id.clone()))
            .flex_none()
            .flex()
            .flex_col()
            .gap_2p5()
            .p_3()
            .border_1()
            .rounded(px(10.))
            .border_color(cx.theme().warning.opacity(0.65))
            .bg(cx.theme().popover)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .font_semibold()
                    .text_color(cx.theme().warning)
                    .child(Icon::new(head_icon).size(px(15.)).flex_none())
                    .child(match request.kind {
                        meerkat_protocol::view::PendingKind::Approval => {
                            view.state.locale().text("Needs approval", "需要审批")
                        }
                        meerkat_protocol::view::PendingKind::Question => {
                            view.state.locale().text("Needs an answer", "需要回答")
                        }
                        meerkat_protocol::view::PendingKind::Plan => {
                            view.state.locale().text("Review plan", "确认计划")
                        }
                        _ => view.state.locale().text("Waiting for you", "等待你处理"),
                    }),
            )
            .when(request.questions.is_empty(), |card| {
                card.child(div().text_sm().child(request.summary.clone()))
            });
        if request.questions.is_empty() && request_text != request.summary {
            card = card.child(
                div()
                    .id(SharedString::from(format!("pending-detail/{}", request.id)))
                    .px_2p5()
                    .py_2()
                    .rounded(px(7.))
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(super::color(palette.code_bg))
                    .font_family(mono)
                    .text_xs()
                    .line_height(relative(1.45))
                    .max_h_48()
                    .overflow_y_scrollbar()
                    .child(request_text.to_owned()),
            );
        }
        if let Some(reason) = request.unavailable_reason.as_ref() {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(reason.clone()),
            );
        }
        if !request.questions.is_empty() {
            card = card.child(super::answers::render(
                view,
                key,
                request,
                !shown.online || shown.external(),
                cx,
            ));
        }
        let buttons = request.choices.iter().map(|choice| {
            let key = key.clone();
            let pending_id = request.id.clone();
            let choice_id = choice.id.clone();
            let disabled =
                !shown.online || shown.external() || (choice.requires_review && !has_token);
            Button::new(SharedString::from(choice.id.clone()))
                .outline()
                .label(choice.label.clone())
                .disabled(disabled)
                .when(!choice.detail.is_empty(), |button| {
                    button.tooltip(choice.detail.clone())
                })
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.pane_action(
                        &key,
                        DesktopAction::Respond {
                            pending_id: pending_id.clone(),
                            choice_id: choice_id.clone(),
                            feedback: None,
                        },
                        window,
                        cx,
                    );
                }))
        });
        pending = pending.child(card.child(div().flex().flex_wrap().gap_2().children(buttons)));
    }
    Some(
        super::reading_container()
            .py_2()
            .child(pending)
            .into_any_element(),
    )
}
