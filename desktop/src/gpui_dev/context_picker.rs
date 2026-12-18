//! Unified context reference chips and picker for the conversation composer (RM-009).

use super::{Conversation, DesktopAction, Selection};
use crate::drafts::{ContextReference, ReferenceSource};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme, Disableable, Icon, Sizable,
        button::{Button, ButtonVariants},
        popover::Popover,
        scroll::ScrollableElement,
    },
    prelude::FluentBuilder,
    *,
};
use meerkat_presentation::language::Locale;
use meerkat_protocol::view::{MessageBody, MessageRole};
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq)]
enum PickerTab {
    Messages,
    Files,
    Annotations,
}

#[derive(Clone)]
struct MessageOption {
    id: u64,
    role_label: String,
    preview: String,
    full_text: String,
}

#[derive(Clone)]
struct FileOption {
    project_root: String,
    rel_path: String,
    full_path: std::path::PathBuf,
    is_diff: bool,
    preview_text: Option<String>,
}

/// Renders attached context reference chips above the composer input.
pub(super) fn reference_chips(
    view: &Conversation,
    key: &Selection,
    cx: &mut Context<Conversation>,
) -> Option<AnyElement> {
    let references = &view.state.chat.composers.get(key)?.references;
    if references.is_empty() {
        return None;
    }
    let locale = view.state.locale();
    let muted = cx.theme().muted;
    let border = cx.theme().border;
    let fg = cx.theme().foreground;
    let muted_fg = cx.theme().muted_foreground;
    let count = references.len();
    let clear_key = key.clone();

    Some(
        div()
            .id("composer-references")
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .children(references.iter().map(|reference| {
                let ref_id = reference.id;
                let label = reference.label(locale);
                let excerpt = reference.excerpt.clone();
                let comment = reference.comment.clone();
                let icon = match reference.source {
                    ReferenceSource::Message { .. } => IconName::Info,
                    ReferenceSource::File { is_diff: true, .. } => IconName::Diff,
                    ReferenceSource::File { is_diff: false, .. } => IconName::File,
                    ReferenceSource::Annotation { .. } => IconName::Pencil,
                };
                let remove_key = key.clone();

                div()
                    .id(SharedString::from(format!("composer-ref/{ref_id}")))
                    .flex()
                    .items_center()
                    .gap_1()
                    .pl_2()
                    .pr_1()
                    .py_0p5()
                    .rounded_md()
                    .bg(muted)
                    .border_1()
                    .border_color(border)
                    .text_xs()
                    .text_color(fg)
                    .child(
                        Popover::new(SharedString::from(format!("ref-preview/{ref_id}")))
                            .anchor(Anchor::TopLeft)
                            .w(px(360.))
                            .p_2()
                            .trigger(
                                Button::new(SharedString::from(format!("ref-label/{ref_id}")))
                                    .xsmall()
                                    .ghost()
                                    .icon(icon)
                                    .label(label.clone()),
                            )
                            .content(move |_, _, cx| {
                                let preview = truncate_preview(&excerpt, 16);
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(cx.theme().foreground)
                                            .child(label.clone()),
                                    )
                                    .when_some(comment.clone(), |col, note| {
                                        col.child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().primary)
                                                .child(note),
                                        )
                                    })
                                    .child(
                                        div()
                                            .p_2()
                                            .rounded_sm()
                                            .bg(cx.theme().muted)
                                            .font_family(super::monospace_font())
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .max_h(px(180.))
                                            .overflow_y_scrollbar()
                                            .child(preview),
                                    )
                                    .into_any_element()
                            }),
                    )
                    .child(
                        Button::new(SharedString::from(format!("ref-remove/{ref_id}")))
                            .xsmall()
                            .ghost()
                            .icon(IconName::X)
                            .accessibility_label(locale.text("Remove reference", "移除引用"))
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.pane_action(
                                    &remove_key,
                                    DesktopAction::RemoveDraftReference(ref_id),
                                    window,
                                    cx,
                                );
                            })),
                    )
            }))
            .when(count >= 2, |row| {
                row.child(
                    Button::new("clear-draft-references")
                        .xsmall()
                        .ghost()
                        .label(locale.text("Clear", "清空"))
                        .text_color(muted_fg)
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.pane_action(
                                &clear_key,
                                DesktopAction::ClearDraftReferences,
                                window,
                                cx,
                            );
                        })),
                )
            })
            .into_any_element(),
    )
}

/// Renders the "Quote context" button with a popover picker for messages, project files,
/// and saved review annotations.
pub(super) fn picker_button(
    view: &Conversation,
    key: &Selection,
    disabled: bool,
    cx: &mut Context<Conversation>,
) -> impl IntoElement {
    let locale = view.state.locale();
    let label = locale.text("Quote context", "引用上下文");
    let trigger = Button::new("quote-context")
        .small()
        .ghost()
        .icon(IconName::File)
        .tooltip(label)
        .accessibility_label(label)
        .disabled(disabled);

    if disabled {
        return div().child(trigger).into_any_element();
    }

    let messages = collect_messages(view, key);
    let files = collect_files(view, key);
    let annotations = view.state.annotations.items().to_vec();
    let conversation = cx.weak_entity();
    let target = key.clone();

    Popover::new("context-picker-popover")
        .anchor(Anchor::TopRight)
        .w(px(380.))
        .p_2()
        .trigger(trigger)
        .content(move |_, window, cx| {
            let popover = cx.entity();
            let tab_state = window.use_keyed_state("context-picker-tab", cx, |_, _| {
                if !annotations.is_empty() {
                    PickerTab::Annotations
                } else if !messages.is_empty() {
                    PickerTab::Messages
                } else {
                    PickerTab::Files
                }
            });
            let active_tab = *tab_state.read(cx);
            let muted_fg = cx.theme().muted_foreground;
            let border = cx.theme().border;

            let tabs = div()
                .flex()
                .items_center()
                .gap_1()
                .pb_1p5()
                .border_b_1()
                .border_color(border)
                .children(
                    [
                        (
                            PickerTab::Messages,
                            format!("{} ({})", locale.text("Messages", "消息"), messages.len()),
                        ),
                        (
                            PickerTab::Files,
                            format!("{} ({})", locale.text("Files", "文件"), files.len()),
                        ),
                        (
                            PickerTab::Annotations,
                            format!("{} ({})", locale.text("Notes", "批注"), annotations.len()),
                        ),
                    ]
                    .into_iter()
                    .map(|(tab, title)| {
                        let tab_state = tab_state.clone();
                        let active = active_tab == tab;
                        let button = Button::new(SharedString::from(format!("ctx-tab/{title}")))
                            .xsmall()
                            .label(title)
                            .on_click(move |_, window, cx| {
                                tab_state.update(cx, |current, cx| {
                                    *current = tab;
                                    cx.notify();
                                });
                                window.refresh();
                            });
                        if active {
                            button.outline()
                        } else {
                            button.ghost()
                        }
                    }),
                );

            let body = match active_tab {
                PickerTab::Messages => render_messages_tab(
                    &messages,
                    locale,
                    conversation.clone(),
                    target.clone(),
                    popover.clone(),
                    muted_fg,
                ),
                PickerTab::Files => render_files_tab(
                    &files,
                    locale,
                    conversation.clone(),
                    target.clone(),
                    popover.clone(),
                    muted_fg,
                ),
                PickerTab::Annotations => render_annotations_tab(
                    &annotations,
                    locale,
                    conversation.clone(),
                    target.clone(),
                    popover.clone(),
                    muted_fg,
                ),
            };

            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(tabs)
                .child(
                    div()
                        .id("context-picker-body")
                        .flex()
                        .flex_col()
                        .gap_1()
                        .max_h(px(280.))
                        .overflow_y_scrollbar()
                        .child(body),
                )
                .into_any_element()
        })
        .into_any_element()
}

fn render_messages_tab(
    messages: &[MessageOption],
    locale: Locale,
    conversation: WeakEntity<Conversation>,
    target: Selection,
    popover: Entity<gpui_kit::component::popover::PopoverState>,
    muted_fg: Hsla,
) -> AnyElement {
    if messages.is_empty() {
        return div()
            .p_3()
            .text_xs()
            .text_color(muted_fg)
            .child(locale.text(
                "No messages in this conversation yet.",
                "当前会话暂无可引用的消息。",
            ))
            .into_any_element();
    }
    div()
        .flex()
        .flex_col()
        .gap_1()
        .children(messages.iter().rev().take(20).map(|item| {
            let item = item.clone();
            let conversation = conversation.clone();
            let target = target.clone();
            let popover = popover.clone();
            Button::new(SharedString::from(format!("ctx-msg/{}", item.id)))
                .small()
                .ghost()
                .w_full()
                .h_auto()
                .py_1()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_start()
                        .w_full()
                        .min_w_0()
                        .gap_0p5()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .child(format!("{} #{}", item.role_label, item.id)),
                        )
                        .child(
                            div()
                                .w_full()
                                .text_xs()
                                .text_color(muted_fg)
                                .text_ellipsis()
                                .child(item.preview.clone()),
                        ),
                )
                .on_click(move |_, window, cx| {
                    let excerpt = truncate_preview(&item.full_text, 40);
                    let reference = ContextReference {
                        id: 0,
                        source: ReferenceSource::Message {
                            role: item.role_label.clone(),
                            message_id: item.id,
                        },
                        excerpt,
                        comment: None,
                    };
                    let _ = conversation.update(cx, |view, cx| {
                        view.pane_action(
                            &target,
                            DesktopAction::AddDraftReference(reference),
                            window,
                            cx,
                        );
                    });
                    popover.update(cx, |state, cx| state.dismiss(window, cx));
                })
        }))
        .into_any_element()
}

fn render_files_tab(
    files: &[FileOption],
    locale: Locale,
    conversation: WeakEntity<Conversation>,
    target: Selection,
    popover: Entity<gpui_kit::component::popover::PopoverState>,
    muted_fg: Hsla,
) -> AnyElement {
    if files.is_empty() {
        return div()
            .p_3()
            .text_xs()
            .text_color(muted_fg)
            .child(locale.text(
                "No local project files available for this conversation.",
                "当前会话暂无可引用的本机项目文件。",
            ))
            .into_any_element();
    }
    div()
        .flex()
        .flex_col()
        .gap_1()
        .children(files.iter().map(|file| {
            let file = file.clone();
            let conversation = conversation.clone();
            let target = target.clone();
            let popover = popover.clone();
            Button::new(SharedString::from(format!("ctx-file/{}", file.rel_path)))
                .small()
                .ghost()
                .w_full()
                .child(
                    Icon::new(if file.is_diff {
                        IconName::Diff
                    } else {
                        IconName::File
                    })
                    .size(px(14.)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_ellipsis()
                        .child(file.rel_path.clone()),
                )
                .on_click(move |_, window, cx| {
                    let raw = file
                        .preview_text
                        .clone()
                        .or_else(|| std::fs::read_to_string(&file.full_path).ok())
                        .unwrap_or_default();
                    let (excerpt, lines) = take_first_lines(&raw, 40);
                    let reference = ContextReference {
                        id: 0,
                        source: ReferenceSource::File {
                            project_root: file.project_root.clone(),
                            path: file.rel_path.clone(),
                            lines,
                            is_diff: file.is_diff,
                        },
                        excerpt,
                        comment: None,
                    };
                    let _ = conversation.update(cx, |view, cx| {
                        view.pane_action(
                            &target,
                            DesktopAction::AddDraftReference(reference),
                            window,
                            cx,
                        );
                    });
                    popover.update(cx, |state, cx| state.dismiss(window, cx));
                })
        }))
        .into_any_element()
}

fn render_annotations_tab(
    annotations: &[crate::state::annotations::ReviewAnnotation],
    locale: Locale,
    conversation: WeakEntity<Conversation>,
    target: Selection,
    popover: Entity<gpui_kit::component::popover::PopoverState>,
    muted_fg: Hsla,
) -> AnyElement {
    if annotations.is_empty() {
        return div()
            .p_3()
            .text_xs()
            .text_color(muted_fg)
            .child(locale.text(
                "No saved review notes. Select lines in Files or Diff view to add one.",
                "暂无已保存批注。在文件或变更视图中选中代码即可添加批注。",
            ))
            .into_any_element();
    }
    let all_conv = conversation.clone();
    let all_target = target.clone();
    let all_popover = popover.clone();
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div().flex().justify_end().child(
                Button::new("ctx-attach-all-notes")
                    .xsmall()
                    .outline()
                    .label(locale.text("Attach all notes", "全部加入发送区"))
                    .on_click(move |_, window, cx| {
                        let _ = all_conv.update(cx, |view, cx| {
                            view.pane_action(
                                &all_target,
                                DesktopAction::AttachAllAnnotationsToDraft,
                                window,
                                cx,
                            );
                        });
                        all_popover.update(cx, |state, cx| state.dismiss(window, cx));
                    }),
            ),
        )
        .children(annotations.iter().map(|note| {
            let note_id = note.id;
            let title = note.to_reference().label(locale);
            let comment = note.comment.clone();
            let conversation = conversation.clone();
            let target = target.clone();
            let popover = popover.clone();
            Button::new(SharedString::from(format!("ctx-note/{note_id}")))
                .small()
                .ghost()
                .w_full()
                .h_auto()
                .py_1()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_start()
                        .w_full()
                        .min_w_0()
                        .gap_0p5()
                        .child(div().text_xs().font_weight(FontWeight::MEDIUM).child(title))
                        .child(
                            div()
                                .w_full()
                                .text_xs()
                                .text_color(muted_fg)
                                .text_ellipsis()
                                .child(comment),
                        ),
                )
                .on_click(move |_, window, cx| {
                    let _ = conversation.update(cx, |view, cx| {
                        view.pane_action(
                            &target,
                            DesktopAction::AttachAnnotationToDraft(note_id),
                            window,
                            cx,
                        );
                    });
                    popover.update(cx, |state, cx| state.dismiss(window, cx));
                })
        }))
        .into_any_element()
}

fn collect_messages(view: &Conversation, key: &Selection) -> Vec<MessageOption> {
    let Some(shown) = view.state.shown_of(key) else {
        return Vec::new();
    };
    let Some(detail) = shown.detail else {
        return Vec::new();
    };
    let locale = view.state.locale();
    let start = detail.transcript.start;
    detail
        .transcript
        .messages
        .iter()
        .enumerate()
        .filter_map(|(offset, msg)| {
            let text = match &msg.body {
                MessageBody::Plain => msg.text.trim(),
                _ => return None,
            };
            if text.is_empty() {
                return None;
            }
            let role_label = match msg.role {
                MessageRole::User => locale.text("User", "用户").to_owned(),
                MessageRole::Assistant | MessageRole::Unknown(_) => {
                    locale.text("Assistant", "助手").to_owned()
                }
            };
            let preview = text
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or(text)
                .chars()
                .take(80)
                .collect::<String>();
            Some(MessageOption {
                id: start + offset as u64 + 1,
                role_label,
                preview,
                full_text: text.to_owned(),
            })
        })
        .collect()
}

fn collect_files(view: &Conversation, key: &Selection) -> Vec<FileOption> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for tab in view.state.project_file_tabs() {
        let rel = tab
            .path()
            .strip_prefix(tab.root())
            .unwrap_or(tab.path())
            .to_string_lossy()
            .into_owned();
        if seen.insert(rel.clone()) {
            out.push(FileOption {
                project_root: tab.root().to_string_lossy().into_owned(),
                rel_path: rel,
                full_path: tab.path().to_path_buf(),
                is_diff: tab.diff.is_some(),
                preview_text: None,
            });
        }
    }

    let Some(shown) = view.state.shown_of(key) else {
        return out;
    };
    if !view.state.is_local(shown.host_id) {
        return out;
    }
    let folder = shown
        .summary
        .map(|s| s.cwd.as_str())
        .or_else(|| {
            shown.draft.and_then(|d| match &d.origin {
                crate::state::Origin::New {
                    location: meerkat_protocol::view::SessionLocation::Directory(path),
                    ..
                } => Some(path.as_str()),
                _ => None,
            })
        })
        .filter(|s| !s.is_empty());
    let Some(folder) = folder else {
        return out;
    };
    let root = Path::new(folder);
    if !root.is_dir() {
        return out;
    }
    collect_dir_files(root, root, 0, &mut seen, &mut out);
    out
}

fn collect_dir_files(
    root: &Path,
    dir: &Path,
    depth: usize,
    seen: &mut std::collections::HashSet<String>,
    out: &mut Vec<FileOption>,
) {
    if depth > 2 || out.len() >= 40 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<_> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if out.len() >= 40 {
            break;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with('.') || matches!(name, "target" | "node_modules" | "dist" | "build") {
            continue;
        }
        if path.is_dir() {
            collect_dir_files(root, &path, depth + 1, seen, out);
        } else if path.is_file() {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .into_owned();
            if seen.insert(rel.clone()) {
                out.push(FileOption {
                    project_root: root.to_string_lossy().into_owned(),
                    rel_path: rel,
                    full_path: path,
                    is_diff: false,
                    preview_text: None,
                });
            }
        }
    }
}

fn take_first_lines(text: &str, limit: usize) -> (String, Option<(usize, usize)>) {
    let lines: Vec<&str> = text.lines().take(limit).collect();
    if lines.is_empty() {
        return (String::new(), None);
    }
    let count = lines.len();
    (lines.join("\n"), Some((1, count)))
}

fn truncate_preview(text: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= max_lines {
        return text.to_owned();
    }
    let mut out = lines[..max_lines].join("\n");
    out.push_str("\n…");
    out
}
