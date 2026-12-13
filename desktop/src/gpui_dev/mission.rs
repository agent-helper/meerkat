use super::{Conversation, DesktopAction, selection_id};
use crate::state::{MissionStatus, MissionTarget, PaneTone, WaitKind};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::{
    base::StyledExt,
    component::{
        ActiveTheme, Disableable, Sizable,
        button::{Button, ButtonVariants},
    },
    prelude::FluentBuilder,
    *,
};
use meerkat_presentation::language::Locale;

fn content_width(window: &Window, sidebar: bool) -> f32 {
    let sidebar = if sidebar {
        super::history::SIDEBAR_WIDTH
    } else {
        0.
    };
    (f32::from(window.viewport_size().width) - sidebar).max(1.)
}

pub(super) fn columns(window: &Window, sidebar: bool) -> usize {
    if content_width(window, sidebar) < 1000. {
        2
    } else {
        3
    }
}

pub(super) fn render(
    view: &Conversation,
    window: &Window,
    cx: &Context<Conversation>,
) -> impl IntoElement {
    let locale = view.state.locale();
    let palette = super::palette(cx);
    let sidebar = view.state.config.show_history;
    let columns = columns(window, sidebar);
    let content_width = content_width(window, sidebar);
    let width = ((content_width - 44. - 16. * (columns - 1) as f32) / columns as f32).max(1.);
    let (reference_width, reference_height) = if columns == 2 {
        (860., 636.)
    } else {
        (1180., 716.)
    };
    let sidebar_width = if sidebar {
        super::history::SIDEBAR_WIDTH
    } else {
        0.
    };
    let height = width * reference_height / (reference_width - sidebar_width);
    let live = view.state.mission.is_some();
    let selected = view.state.mission_index();
    let mut index = 0;
    let mut tabs = Vec::new();
    let mut outside = Vec::new();

    let card = |label: Div, current: bool, thumbnail: Div| {
        div()
            .w(px(width))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(label.h(px(18.)).flex().items_center().gap_1().text_xs())
            .child(
                div()
                    .rounded(px(8.))
                    .bg(cx.theme().background)
                    .border_1()
                    .border_color(if current {
                        super::color(palette.mission_text).opacity(0.52)
                    } else {
                        cx.theme().border
                    })
                    .child(
                        thumbnail
                            .relative()
                            .h(px(height))
                            .rounded(px(7.))
                            .overflow_hidden(),
                    ),
            )
    };
    let grid = |cards: Vec<Div>| {
        let rows = cards.len().div_ceil(columns);
        let mut cards = cards.into_iter();
        div()
            .flex()
            .flex_col()
            .gap(px(18.))
            .children((0..rows).map(|_| {
                div()
                    .flex()
                    .gap(px(16.))
                    .children(cards.by_ref().take(columns))
            }))
    };
    for tab in view.state.mission_cards() {
        let count = tab.panes.len();
        let mut thumbnail = div();
        for pane in tab.panes {
            let rect = pane.rect;
            let provider = view
                .state
                .shown_of(&pane.pane)
                .and_then(|shown| shown.provider());
            let target = MissionTarget::Pane(pane.pane.clone());
            thumbnail = thumbnail.child(
                div()
                    .absolute()
                    .left(relative(rect.x))
                    .top(relative(rect.y))
                    .w(relative(rect.w))
                    .h(relative(rect.h))
                    .p(px(1.))
                    .child(tile(
                        selection_id(&pane.pane),
                        pane.title,
                        provider,
                        status(&pane.status, locale),
                        pane.last,
                        pane.tone,
                        index == selected,
                        live.then_some(target),
                        cx,
                    )),
            );
            index += 1;
        }
        let label = div()
            .when_some(
                crate::ui_support::mission::chip(&view.state, &tab.place, palette),
                |label, (name, color)| {
                    label.child(
                        div()
                            .flex_none()
                            .rounded(px(4.))
                            .px_1()
                            .text_xs()
                            .bg(super::color(color).opacity(0.22))
                            .text_color(cx.theme().foreground)
                            .child(name),
                    )
                },
            )
            .child(div().min_w_0().truncate().child(tab.title))
            .when(count > 1, |label| {
                label.child(
                    div()
                        .flex_none()
                        .rounded(px(4.))
                        .px_1()
                        .bg(super::color(palette.tab_count))
                        .text_color(cx.theme().foreground)
                        .child(count.to_string()),
                )
            });
        tabs.push(card(label, tab.current, thumbnail));
    }
    for item in view.state.mission_outside() {
        let id = SharedString::from(format!("{}/{}", item.host.as_str(), item.notice.id));
        let provider = item.notice.session.provider;
        let tone = if item.waiting {
            PaneTone::Waiting
        } else {
            PaneTone::Finished
        };
        let label = if item.waiting {
            locale.text("Waiting for you", "等待处理")
        } else {
            locale.text("Finished", "已结束")
        };
        let host = view.state.host_name(&item.host).to_string();
        outside.push(card(
            div().child(div().truncate().child(host)),
            false,
            div().child(tile(
                id,
                item.title,
                Some(provider),
                label.to_owned(),
                item.notice.summary,
                tone,
                index == selected,
                (live && item.reachable)
                    .then_some(MissionTarget::Outside(item.host, item.notice.id)),
                cx,
            )),
        ));
        index += 1;
    }
    let content = div()
        .id("mission-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scrollbar()
        .px(px(22.))
        .pt(px(18.))
        .pb_3()
        .flex()
        .flex_col()
        .gap(px(18.))
        .bg(cx.theme().background)
        .text_color(super::color(palette.mission_text))
        .child(grid(tabs))
        .when(!outside.is_empty(), |body| {
            body.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_t_1()
                    .border_color(super::color(palette.mission_text).opacity(0.24))
                    .pt_2()
                    .text_sm()
                    .child(locale.text("Sessions outside tabs", "不在标签里的会话"))
                    .child(
                        Button::new("dismiss")
                            .small()
                            .ghost()
                            .label(locale.text("Dismiss all", "忽略全部"))
                            .disabled(!live)
                            .on_click(cx.listener(|view, _, window, cx| {
                                view.dispatch(DesktopAction::DismissOutside, window, cx)
                            })),
                    ),
            )
            .child(grid(outside))
        })
        .when(index == 0, |body| {
            body.child(locale.text("No open conversations or alerts.", "没有打开的会话或提醒。"))
        });
    div()
        .id("mission")
        .key_context("MeerkatMission")
        .track_focus(&view.mission_focus)
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(content)
        .child(
            div()
                .h(px(30.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(locale.text(
                    "Click a pane or use arrow keys and Enter · Esc to return",
                    "点 pane 跳转并聚焦 · 方向键选择 · Enter 打开 · Esc 返回",
                )),
        )
}

#[allow(clippy::too_many_arguments)]
fn tile(
    id: SharedString,
    title: String,
    provider: Option<meerkat_protocol::view::Provider>,
    status: String,
    last: String,
    tone: PaneTone,
    selected: bool,
    target: Option<MissionTarget>,
    cx: &Context<Conversation>,
) -> impl IntoElement {
    let palette = super::palette(cx);
    let background = super::color(palette.mission_pane);
    let ink = match tone {
        PaneTone::Waiting => super::color(palette.waiting_surface),
        PaneTone::Finished => cx.theme().success,
        PaneTone::Plain => cx.theme().border,
    };
    div()
        .id(id)
        .size_full()
        .overflow_hidden()
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .text_xs()
        .text_color(cx.theme().foreground)
        .bg(background.blend(ink.opacity(if tone == PaneTone::Plain { 0. } else { 0.08 })))
        .border_color(if selected {
            cx.theme().foreground.opacity(0.52)
        } else {
            ink
        })
        .when(selected || tone != PaneTone::Plain, |pane| pane.border_2())
        .when(!selected && tone == PaneTone::Plain, |pane| pane.border_1())
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .children(provider.map(|provider| super::agent_icon(provider, 13.)))
                .child(div().truncate().min_w_0().font_semibold().child(title)),
        )
        .child(
            div()
                .truncate()
                .text_color(match tone {
                    PaneTone::Waiting => cx.theme().warning,
                    PaneTone::Finished => ink,
                    PaneTone::Plain => cx.theme().muted_foreground,
                })
                .child(status),
        )
        .child(
            div()
                .truncate()
                .text_color(cx.theme().muted_foreground)
                .child(last),
        )
        .when_some(target, |pane, target| {
            pane.cursor_pointer()
                .role(Role::Button)
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.dispatch(DesktopAction::MissionOpen(target.clone()), window, cx);
                }))
        })
}

fn status(status: &MissionStatus, locale: Locale) -> String {
    match status {
        MissionStatus::Running(elapsed) => {
            let running = locale.text("Running", "运行中");
            if let Some(elapsed) = elapsed {
                return format!(
                    "{running} · {}",
                    crate::ui_support::progress::clock(*elapsed)
                );
            }
            running
        }
        MissionStatus::Waiting(WaitKind::Approval) => locale.text("Needs approval", "等待批准"),
        MissionStatus::Waiting(WaitKind::Answer) => locale.text("Needs an answer", "等待回答"),
        MissionStatus::Waiting(WaitKind::Plan) => locale.text("Plan ready", "计划待确认"),
        MissionStatus::ToReview => locale.text("To review", "待审阅"),
        MissionStatus::Done(_) => locale.text("Done", "已完成"),
        MissionStatus::Draft => locale.text("Draft", "草稿"),
        MissionStatus::Gone => locale.text("Unavailable", "不可用"),
    }
    .to_owned()
}
