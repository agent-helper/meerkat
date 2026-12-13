//! Fork offers use the shared deferred request and dismissal state.
use super::{Conversation, DesktopAction, Selection};
use crate::state::State;
use gpui_kit::{
    component::{ActiveTheme, Disableable, Sizable, button::Button},
    prelude::FluentBuilder,
    *,
};

#[derive(Debug, PartialEq)]
struct Offer {
    ready: bool,
    waiting: bool,
    running: bool,
    can_wait: bool,
    dismissible: bool,
}

fn offer(state: &State, key: &Selection) -> Option<Offer> {
    let shown = state.shown_of(key)?;
    // A Fork draft reads its source transcript, but has its own writable composer.
    if shown.draft.is_some() {
        return None;
    }
    let summary = shown.summary?;
    let dismissible = state.fork_offered(shown.host_id, summary);
    if !shown.external()
        && !dismissible
        && !summary.presentation.as_ref().is_some_and(|p| p.elsewhere)
    {
        return None;
    }
    let waiting = state
        .chat
        .deferred
        .as_ref()
        .is_some_and(|d| &d.host_id == shown.host_id && Some(&d.source) == shown.address);
    Some(Offer {
        ready: shown.online && shown.detail.is_some() && summary.capabilities.fork,
        waiting,
        running: summary.state.running
            || summary.state.waiting_input
            || summary.state.waiting_approval,
        can_wait: state.chat.deferred.is_none(),
        dismissible,
    })
}

pub(super) fn readonly(state: &State, key: &Selection) -> bool {
    offer(state, key).is_some()
}

pub(super) fn render(
    view: &Conversation,
    key: &Selection,
    cx: &mut Context<Conversation>,
) -> Option<AnyElement> {
    let offer = offer(&view.state, key)?;
    let locale = view.state.locale();
    let mut actions = Vec::new();
    if offer.waiting {
        actions.push((
            "cancel-wait",
            locale.text("Cancel", "取消"),
            DesktopAction::CancelPendingFork,
            true,
        ));
    } else {
        actions.push((
            "fork-now",
            if offer.running {
                locale.text("Fork now", "立即 Fork")
            } else {
                locale.text("Fork to a new thread", "Fork 到新会话")
            },
            DesktopAction::ForkExternal,
            offer.ready,
        ));
        if offer.running && offer.can_wait && !offer.dismissible {
            actions.push((
                "fork-later",
                locale.text("Fork when it finishes", "等它跑完再 Fork"),
                DesktopAction::ForkWhenFinished,
                offer.ready,
            ));
        }
        if offer.dismissible {
            actions.push((
                "dismiss-fork",
                locale.text("Cancel", "取消"),
                DesktopAction::DismissFork,
                true,
            ));
        }
    }
    Some(
        div()
            .px_4()
            .py_2()
            .child(
                super::reading_column()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .p_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().popover)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(180.))
                            .text_sm()
                            .child(locale.text(
                                "Read only. Fork to continue here.",
                                "当前会话仅供查看。Fork 后可在这里继续。",
                            ))
                            .when(offer.running, |body| {
                                body.child(div().mt_1().text_color(cx.theme().muted_foreground)
                .child(locale.text(
                    "The original session is active. Both sessions may edit the same files.",
                    "原会话仍在进行，两个会话可能同时修改相同的文件。")))
                            })
                            .when(offer.waiting, |body| {
                                body.child(
                                    div().mt_1().text_color(cx.theme().muted_foreground).child(
                                        locale.text(
                                            "Waiting for the original conversation to finish…",
                                            "正在等待原会话跑完…",
                                        ),
                                    ),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .children(actions.into_iter().map(|(id, label, action, enabled)| {
                                let key = key.clone();
                                Button::new(id)
                                    .small()
                                    .outline()
                                    .label(label)
                                    .disabled(!enabled)
                                    .on_click(cx.listener(move |view, _, window, cx| {
                                        view.pane_action(&key, action.clone(), window, cx)
                                    }))
                            })),
                    ),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::offer;
    use crate::{
        state::{Selection, fixtures},
        tray::Action,
    };

    #[test]
    fn a_fork_draft_does_not_inherit_its_sources_readonly_offer() {
        let summary = fixtures::held_summary(&fixtures::address("held"), "Held");
        let (mut state, _dir) = fixtures::showing(summary, vec![]);
        state.apply(Action::ForkExternal);
        let key = state.chat.selection.as_ref().unwrap();
        assert!(matches!(key, Selection::Draft(_)));
        assert!(offer(&state, key).is_none());
        assert!(super::super::composer_enabled(&state, key));
    }

    #[test]
    fn dismissal_restores_composer_without_changing_other_sessions() {
        let mut summary = fixtures::held_summary(&fixtures::address("a"), "A");
        summary.presentation.as_mut().unwrap().fork_offer = true;
        let (mut state, _dir) = fixtures::showing(summary, vec![]);
        let key = Selection::session(&fixtures::host(), &fixtures::address("a"));
        assert!(offer(&state, &key).unwrap().dismissible);
        assert!(!super::super::composer_enabled(&state, &key));
        state.apply(Action::DismissFork);
        assert!(offer(&state, &key).is_none());
        assert!(
            super::super::composer_enabled(&state, &key),
            "dismissing a held offer lets the next message retry"
        );
    }
}
