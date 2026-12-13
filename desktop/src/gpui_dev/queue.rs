//! The pending-input queue belongs to its pane, including while a Fork offer is shown.
use super::{Conversation, DesktopAction};
use crate::state::{Selection, sessions::Shown};
use gpui_kit::{
    component::{
        ActiveTheme, Disableable, Sizable,
        button::{Button, ButtonVariants},
        scroll::ScrollableElement,
    },
    prelude::FluentBuilder,
    *,
};
use meerkat_presentation::language::Locale;
use meerkat_protocol::view::{QueuePage, QueuedInput, SessionSummary};

#[derive(Clone, Copy)]
enum Command {
    Edit,
    Delete,
    Steer,
    Resume,
}

#[derive(Debug, PartialEq)]
struct Controls {
    edit: bool,
    delete: bool,
    steer: bool,
    resume: bool,
}

impl Controls {
    fn new(online: bool, external: bool, summary: &SessionSummary) -> Self {
        let held = summary
            .presentation
            .as_ref()
            .is_some_and(|p| p.elsewhere || p.fork_offer);
        let writable =
            online && !external && !held && !summary.state.closing && !summary.state.read_only;
        Self {
            // Editing only copies into the local draft. Held sessions keep their queue
            // available for editing/deleting before the user takes a Fork.
            edit: !external,
            delete: online && !external,
            steer: writable && summary.capabilities.steer,
            resume: writable,
        }
    }

    fn permits(&self, command: Command) -> bool {
        match command {
            Command::Edit => self.edit,
            Command::Delete => self.delete,
            Command::Steer => self.steer,
            Command::Resume => self.resume,
        }
    }
}

fn controls(shown: &Shown<'_>) -> Option<Controls> {
    if shown.draft.is_some() || shown.resumable() {
        return None;
    }
    Some(Controls::new(
        shown.online,
        shown.external(),
        shown.summary?,
    ))
}

fn pause_text(page: &QueuePage, locale: Locale, cwd: &str) -> Option<String> {
    if !page.paused || page.items.is_empty() {
        return None;
    }
    Some(match &page.pause_error {
        Some(error) => format!(
            "{}{}",
            locale.text("Queue paused: ", "队列已暂停："),
            crate::ui_support::texts::failure(error, locale, cwd, true),
        ),
        None => locale
            .text(
                "Queue paused because you stopped the response",
                "由于你中断了当前响应，队列已暂停",
            )
            .into(),
    })
}

fn image_count(locale: Locale, count: usize) -> String {
    match (locale, count) {
        (Locale::Chinese, count) => format!("{count} 张图片"),
        (Locale::English, 1) => "1 image".into(),
        (Locale::English, count) => format!("{count} images"),
    }
}

fn caption(item: &QueuedInput, locale: Locale) -> String {
    let text = item.text.split_whitespace().collect::<Vec<_>>().join(" ");
    if item.attachments.is_empty() {
        text
    } else if text.is_empty() {
        image_count(locale, item.attachments.len())
    } else {
        format!("{text} · {}", image_count(locale, item.attachments.len()))
    }
}

fn perform(
    view: &mut Conversation,
    key: &Selection,
    command: Command,
    id: &str,
    window: &mut Window,
    cx: &mut Context<Conversation>,
) {
    // Re-read permissions and IDs at activation time: a Host event can invalidate a
    // previously rendered button while its pointer/keyboard event is queued.
    let Some(shown) = view.state.shown_of(key) else {
        return;
    };
    let Some(controls) = controls(&shown) else {
        return;
    };
    let Some(page) = shown.queue else { return };
    if !controls.permits(command)
        || match command {
            Command::Resume => !page.paused || page.items.is_empty(),
            _ => !page.items.iter().any(|item| item.id == id),
        }
    {
        return;
    }
    let action = match command {
        Command::Edit => DesktopAction::EditQueued(id.into()),
        Command::Delete => DesktopAction::DeleteQueued(id.into()),
        Command::Steer => DesktopAction::SteerQueued(id.into()),
        Command::Resume => DesktopAction::ResumeQueue,
    };
    view.pane_action(key, action, window, cx);
    if matches!(command, Command::Edit)
        && let Some(pane) = view.panes.get(key)
    {
        pane.input.update(cx, |input, cx| input.focus(window, cx));
    }
}

pub(super) fn render(
    view: &Conversation,
    key: &Selection,
    cx: &mut Context<Conversation>,
) -> Option<AnyElement> {
    let shown = view.state.shown_of(key)?;
    let controls = controls(&shown)?;
    let page = shown.queue?;
    if page.items.is_empty() {
        return None;
    }
    let locale = view.state.locale();
    let queue_header = match locale {
        Locale::Chinese => format!("排队中的消息 · {}", page.items.len()),
        Locale::English => format!("Queued messages · {}", page.items.len()),
    };
    let mut tray = div()
        .id("queued-inputs")
        .flex()
        .flex_col()
        .min_w_0()
        .rounded(px(10.))
        .overflow_hidden()
        .border_1()
        .border_color(cx.theme().border)
        .bg(super::color(super::palette(cx).group))
        .child(
            div()
                .px_3()
                .py_1p5()
                .border_b_1()
                .border_color(cx.theme().border)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().muted_foreground)
                .child(queue_header),
        );
    if let Some(reason) = pause_text(page, locale, shown.cwd()) {
        let key = key.clone();
        tray = tray.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(div().flex_1().min_w_0().text_sm().child(reason))
                .child(
                    Button::new("resume-queue")
                        .small()
                        .outline()
                        .label(locale.text("Continue", "继续"))
                        .disabled(!controls.resume)
                        .on_click(cx.listener(move |view, _, window, cx| {
                            perform(view, &key, Command::Resume, "", window, cx);
                        })),
                ),
        );
    }
    let mut rows = div()
        .id("queue-rows")
        .flex()
        .flex_col()
        .max_h(px(180.))
        .overflow_y_scrollbar();
    for (row_index, item) in page.items.iter().enumerate() {
        let title = caption(item, locale);
        let full_text = item.text.clone();
        let named: String = title.chars().take(40).collect();
        let mut actions = div().flex().flex_none().items_center().gap_1();
        for (command, action_id, label) in [
            (Command::Steer, "steer", locale.text("Steer", "引导")),
            (Command::Edit, "edit", locale.text("Edit", "编辑")),
            (Command::Delete, "delete", locale.text("Delete", "删除")),
        ] {
            let key = key.clone();
            let id = item.id.clone();
            actions = actions.child(
                Button::new(action_id)
                    .xsmall()
                    .text()
                    .label(label)
                    .accessibility_label(format!("{label}: {named}"))
                    .disabled(!controls.permits(command))
                    .on_click(cx.listener(move |view, _, window, cx| {
                        perform(view, &key, command, &id, window, cx);
                    })),
            );
        }
        rows = rows.child(
            div()
                .id(SharedString::from(item.id.clone()))
                .flex_none()
                .flex()
                .flex_col()
                .px_3()
                .py_1p5()
                .when(row_index > 0, |row| {
                    row.border_t_1().border_color(cx.theme().border)
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .id("queue-text")
                                .flex_1()
                                .min_w_0()
                                .text_sm()
                                .truncate()
                                .tooltip(move |window, cx| {
                                    gpui_kit::component::tooltip::Tooltip::new(full_text.clone())
                                        .build(window, cx)
                                })
                                .child(title),
                        )
                        .child(actions),
                )
                .when_some(item.error.as_ref(), |row, error| {
                    row.child(div().text_sm().text_color(cx.theme().danger).child(format!(
                        "{}{}",
                        locale.text("Couldn't steer: ", "引导失败："),
                        error.message,
                    )))
                }),
        );
    }
    tray = tray.child(rows);
    if view
        .state
        .chat
        .composers
        .get(key)
        .is_some_and(|composer| composer.editing.is_some())
    {
        tray = tray.child(div().px_2().py_1().text_sm().child(locale.text(
            "Editing a queued message: sending changes it where it waits.",
            "正在编辑排队中的消息：发送后会在原位置更新它。",
        )));
    }
    Some(tray.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::{Controls, caption, pause_text};
    use crate::state::fixtures;
    use meerkat_presentation::language::Locale;
    use meerkat_protocol::view::{ImageReference, OperationFailure};

    #[test]
    fn a_held_session_keeps_edit_and_delete_but_cannot_execute_queued_input() {
        let mut summary = fixtures::summary(&fixtures::address("held"), "Held");
        summary.presentation.as_mut().unwrap().elsewhere = true;
        assert_eq!(
            Controls::new(true, false, &summary),
            Controls {
                edit: true,
                delete: true,
                steer: false,
                resume: false
            }
        );
        summary.presentation.as_mut().unwrap().elsewhere = false;
        summary.presentation.as_mut().unwrap().fork_offer = true;
        assert!(!Controls::new(true, false, &summary).resume);
    }

    #[test]
    fn offline_and_external_views_cannot_write_to_the_queue() {
        let summary = fixtures::summary(&fixtures::address("offline"), "Offline");
        assert_eq!(
            Controls::new(false, false, &summary),
            Controls {
                edit: true,
                delete: false,
                steer: false,
                resume: false
            }
        );
        assert_eq!(
            Controls::new(true, true, &summary),
            Controls {
                edit: false,
                delete: false,
                steer: false,
                resume: false
            }
        );
    }

    #[test]
    fn steer_respects_the_agent_capability_and_closing_session() {
        let mut summary = fixtures::summary(&fixtures::address("agent"), "Agent");
        assert!(Controls::new(true, false, &summary).steer);
        summary.capabilities.steer = false;
        assert!(!Controls::new(true, false, &summary).steer);
        summary.state.closing = true;
        assert!(!Controls::new(true, false, &summary).resume);
    }

    #[test]
    fn an_empty_queue_never_shows_a_stale_pause() {
        let mut page = fixtures::queue(&fixtures::address("queue"), 1, &[]);
        page.paused = true;
        assert!(pause_text(&page, Locale::Chinese, "").is_none());
        page = fixtures::queue(&fixtures::address("queue"), 1, &[("q", "queued")]);
        page.paused = true;
        assert_eq!(
            pause_text(&page, Locale::Chinese, "").as_deref(),
            Some("由于你中断了当前响应，队列已暂停")
        );
        page.paused = false;
        assert!(pause_text(&page, Locale::Chinese, "").is_none());
    }

    #[test]
    fn a_failed_turn_uses_the_same_localized_reason_as_the_conversation() {
        let mut page = fixtures::queue(&fixtures::address("queue"), 1, &[("q", "queued")]);
        page.paused = true;
        page.pause_error = Some(OperationFailure {
            code: "agent_exited".into(),
            message: "Agent exited (code 17)".into(),
        });
        assert_eq!(
            pause_text(&page, Locale::Chinese, "").as_deref(),
            Some("队列已暂停：Agent 进程已退出（退出码 17）")
        );
    }

    #[test]
    fn queued_images_remain_visible_in_the_caption_even_without_text() {
        let page = fixtures::queue(&fixtures::address("queue"), 1, &[("q", "第一行\n第二行")]);
        let mut item = page.items[0].clone();
        item.attachments.push(ImageReference {
            id: "image".into(),
            metadata: None,
        });
        assert_eq!(caption(&item, Locale::Chinese), "第一行 第二行 · 1 张图片");
        item.text.clear();
        assert_eq!(caption(&item, Locale::English), "1 image");
        item.attachments.push(ImageReference {
            id: "image2".into(),
            metadata: None,
        });
        assert_eq!(caption(&item, Locale::English), "2 images");
    }
}
