//! GPUI presentation of transient attention, separate from session activity.
use super::{Conversation, DesktopAction};
use crate::state::{MissionTarget, Selection};
use gpui_kit::{component::ActiveTheme, prelude::FluentBuilder, *};
use meerkat_presentation::language::Locale;
use meerkat_protocol::view::{AttentionNotice, NoticeKind, SessionSummary};

fn current(notice: &AttentionNotice, summary: Option<&SessionSummary>) -> bool {
    if notice.handled || matches!(notice.kind, NoticeKind::Unknown(_)) {
        return false;
    }
    // Do not interpret ordinary running as approval. Conversely, a running parent
    // can still have a subagent waiting, and an older catalog cannot dismiss a new ask.
    let Some(summary) = summary.filter(|s| s.updated_ms > notice.at_ms) else {
        return true;
    };
    if notice.agent.is_some() {
        return true;
    }
    match notice.kind {
        NoticeKind::Approval => summary.state.waiting_approval,
        NoticeKind::Input => summary.state.waiting_input,
        _ => true,
    }
}

fn label(kind: NoticeKind, locale: Locale) -> &'static str {
    match kind {
        NoticeKind::Approval => locale.text("Needs approval", "需要审批"),
        NoticeKind::Input => locale.text("Needs an answer", "需要回答"),
        NoticeKind::Completed => locale.text("Turn finished", "已完成"),
        NoticeKind::Failed => locale.text("Stopped on error", "执行失败"),
        NoticeKind::Unknown(_) => locale.text("Session update", "会话更新"),
    }
}

pub(super) fn render(view: &Conversation, cx: &mut Context<Conversation>) -> AnyElement {
    let locale = view.state.locale();
    let cards = view
        .state
        .toasts
        .cards()
        .filter(|toast| {
            current(
                &toast.notice,
                view.state.summary(&toast.host, &toast.notice.session),
            )
        })
        .map(|toast| {
            let target = MissionTarget::Outside(toast.host.clone(), toast.notice.id.clone());
            let selection = Selection::session(&toast.host, &toast.notice.session);
            let tone = match toast.notice.kind {
                NoticeKind::Approval | NoticeKind::Input => cx.theme().warning,
                NoticeKind::Completed => cx.theme().success,
                NoticeKind::Failed => cx.theme().danger,
                NoticeKind::Unknown(_) => cx.theme().muted_foreground,
            };
            div()
                .id(SharedString::from(format!(
                    "toast/{}/{}",
                    toast.host.as_str(),
                    toast.notice.id
                )))
                .occlude()
                .w(px(360.))
                .max_w_full()
                .flex_none()
                .flex()
                .flex_col()
                .gap_1()
                .p_3()
                .rounded_lg()
                .shadow_lg()
                .bg(cx.theme().popover)
                .border_1()
                .border_color(tone)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(super::agent_icon(toast.notice.session.provider, 14.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .child(view.state.pane_title(&selection)),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(tone)
                        .child(label(toast.notice.kind, locale)),
                )
                .child(
                    div()
                        .text_xs()
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .child(toast.notice.summary.clone()),
                )
                .when(
                    toast.notice.location == meerkat_protocol::view::NoticeLocation::Meerkat,
                    |card| {
                        card.cursor_pointer()
                            .role(Role::Button)
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.dispatch(
                                    DesktopAction::MissionOpen(target.clone()),
                                    window,
                                    cx,
                                );
                            }))
                    },
                )
        });
    deferred(
        div()
            .absolute()
            .top_2()
            .left_0()
            .right_0()
            .px_3()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .children(cards)
            .when_some(view.state.toasts.message.as_ref(), |stack, (message, _)| {
                stack.child(
                    div()
                        .id("operation-toast")
                        .occlude()
                        .w(px(360.))
                        .max_w_full()
                        .p_3()
                        .rounded_lg()
                        .shadow_lg()
                        .bg(cx.theme().popover)
                        .border_1()
                        .border_color(cx.theme().warning)
                        .text_sm()
                        .child(message.clone()),
                )
            }),
    )
    .with_priority(4)
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::fixtures;
    use meerkat_protocol::view::NoticeLocation;

    #[::core::prelude::v1::test]
    fn resumed_work_dismisses_old_approval_but_not_a_real_or_new_wait() {
        let address = fixtures::address("work");
        let mut notice = fixtures::notice(
            "ask",
            &address,
            NoticeKind::Approval,
            NoticeLocation::Meerkat,
        );
        let mut summary = fixtures::summary(&address, "Work");
        summary.updated_ms = notice.at_ms + 1;
        summary.state.running = true;
        assert!(!current(&notice, Some(&summary)));
        summary.state.waiting_approval = true;
        assert!(current(&notice, Some(&summary)));
        summary.state.waiting_approval = false;
        notice.agent = Some("child".into());
        assert!(current(&notice, Some(&summary)));
        notice.agent = None;
        summary.updated_ms = notice.at_ms - 1;
        assert!(current(&notice, Some(&summary)));
        assert!(current(&notice, None));
        notice.handled = true;
        assert!(!current(&notice, None));
    }

    #[::core::prelude::v1::test]
    fn answer_waits_and_completion_are_not_mislabeled_as_approval() {
        assert_eq!(label(NoticeKind::Input, Locale::Chinese), "需要回答");
        assert_eq!(label(NoticeKind::Completed, Locale::Chinese), "已完成");
        assert_eq!(label(NoticeKind::Failed, Locale::Chinese), "执行失败");
        let address = fixtures::address("work");
        let mut notice =
            fixtures::notice("ask", &address, NoticeKind::Input, NoticeLocation::Meerkat);
        let mut summary = fixtures::summary(&address, "Work");
        summary.updated_ms = notice.at_ms + 1;
        summary.state.running = true;
        assert!(!current(&notice, Some(&summary)));
        summary.state.waiting_input = true;
        assert!(current(&notice, Some(&summary)));
        notice.kind = NoticeKind::Completed;
        summary.state.waiting_input = false;
        assert!(current(&notice, Some(&summary)));
        notice.kind = NoticeKind::Unknown(99);
        assert!(!current(&notice, Some(&summary)));
    }
}
