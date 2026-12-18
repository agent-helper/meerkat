//! Remote workspace navigation uses Host-relative names throughout.
use super::*;
use crate::state::workspace_git::{
    Action as GitAction,
    browser::{Browse, Browser},
};
use gpui_kit::base::Selectable;

fn command(
    id: &'static str,
    label: &'static str,
    action: Browse,
    cx: &mut Context<Conversation>,
) -> Button {
    Button::new(id)
        .small()
        .ghost()
        .label(label)
        .on_click(cx.listener(move |view, _, window, cx| {
            view.dispatch(
                DesktopAction::WorkspaceGit(GitAction::Browse(action.clone())),
                window,
                cx,
            );
        }))
}

pub(in crate::gpui_dev) fn render(
    view: &Conversation,
    browser: &Browser,
    cx: &mut Context<Conversation>,
) -> Div {
    let locale = view.state.locale();
    let host = HostId::new(browser.binding.key().0).expect("validated workspace binding");
    let online = view.state.workspace_owner(&host);
    let names = host_names(&view.state);
    let host = host_label(&names, &browser.binding);
    let mut bar = div()
        .flex()
        .items_center()
        .gap_1()
        .border_b_1()
        .border_color(cx.theme().border)
        .p_2()
        .child(
            command(
                "remote-files-back",
                locale.text("Workspace", "工作区"),
                Browse::Close,
                cx,
            )
            .icon(IconName::ChevronLeft),
        )
        .child(div().flex_1().min_w_0().truncate().text_sm().child(format!(
            "{} · {}",
            host,
            plain_path(browser.binding.path())
        )));
    bar = bar.child(
        command(
            "remote-files-refresh",
            locale.text("Refresh", "刷新"),
            Browse::Refresh,
            cx,
        )
        .disabled(!online || browser.loading()),
    );
    let toolbar = div()
        .flex()
        .items_center()
        .gap_1()
        .p_1()
        .child(
            command(
                "remote-tree",
                locale.text("Files", "文件"),
                Browse::Files,
                cx,
            )
            .selected(!browser.changes)
            .disabled(!online),
        )
        .child(
            command(
                "remote-changes",
                locale.text("Changes", "变更"),
                Browse::Changes,
                cx,
            )
            .selected(browser.changes)
            .disabled(!online),
        );
    let rows = browser.rows.clone();
    let selected = browser.selected.clone();
    let owner = cx.weak_entity();
    let list = uniform_list(
        "remote-workspace-entries",
        rows.len(),
        move |range, _, _| {
            range
                .map(|index| {
                    let row = &rows[index];
                    let action = if row.folder {
                        Browse::Toggle(row.path.clone())
                    } else {
                        Browse::Preview(row.path.clone())
                    };
                    let icon = if !row.folder {
                        IconName::File
                    } else if row.expanded {
                        IconName::FolderOpen
                    } else {
                        IconName::Folder
                    };
                    let owner = owner.clone();
                    Button::new(SharedString::from(format!("remote-entry/{}", row.path)))
                        .small()
                        .ghost()
                        .w_full()
                        .justify_start()
                        .disabled(!online)
                        .selected(selected.as_ref() == Some(&row.path))
                        .pl(px(6. + 12. * row.depth.min(12) as f32))
                        .accessibility_label(row.label.clone())
                        .tooltip(row.path.clone())
                        .child(Icon::new(icon).size_3p5())
                        .child(div().min_w_0().truncate().child(row.label.clone()))
                        .on_click(move |_, window, cx| {
                            let _ = owner.update(cx, |view, cx| {
                                view.dispatch(
                                    DesktopAction::WorkspaceGit(GitAction::Browse(action.clone())),
                                    window,
                                    cx,
                                );
                            });
                        })
                })
                .collect()
        },
    )
    .flex_1()
    .min_h_0();
    let mut nav = div()
        .w(rems(14.))
        .flex_none()
        .h_full()
        .min_h_0()
        .flex()
        .flex_col()
        .border_r_1()
        .border_color(cx.theme().border)
        .child(toolbar)
        .child(list);
    if browser.rows.is_empty() && !browser.loading() && browser.error.is_none() {
        nav = nav.child(div().px_2().py_1().text_sm().child(if browser.changes {
            locale.text("No changes", "没有变更")
        } else {
            locale.text("Empty folder", "空文件夹")
        }));
    }
    let mut detail = div()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .h_full()
        .flex()
        .flex_col();
    if let Some(path) = &browser.selected {
        let copy_path = path.clone();
        let copy_path_label = locale.text("Copy path", "复制路径");
        let copy_content = browser.document.as_ref().map(|doc| doc.text.clone());
        let copy_content_label = if browser.changes {
            locale.text("Copy diff", "复制 Diff")
        } else {
            locale.text("Copy content", "复制内容")
        };
        detail = detail.child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap_1()
                .border_b_1()
                .border_color(cx.theme().border)
                .px_2()
                .py_1()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .truncate()
                        .child(path.clone()),
                )
                .child(
                    Button::new("remote-copy-path")
                        .xsmall()
                        .ghost()
                        .icon(IconName::Copy)
                        .tooltip(copy_path_label)
                        .accessibility_label(copy_path_label)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_path.clone()));
                        }),
                )
                .when_some(copy_content, |header, text| {
                    header.child(
                        Button::new("remote-copy-content")
                            .xsmall()
                            .ghost()
                            .label(copy_content_label)
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                            }),
                    )
                }),
        );
    }
    if let Some(document) = browser.document.clone() {
        if document.lines.is_empty() {
            detail = detail.child(div().p_2().text_sm().child(if browser.changes {
                locale.text("No diff", "没有差异")
            } else {
                locale.text("Empty file", "空文件")
            }));
        } else {
            let widest = document.widest_line;
            let diff = browser.changes;
            let path = browser.selected.as_deref().unwrap_or("");
            let line_count = document.lines.len();
            let digits = line_count.max(1).ilog10() + 1;
            let gutter_width =
                (cx.theme().mono_font_size * (digits as f32 * 0.67) + px(16.)).max(px(44.));
            detail = detail.child(
                uniform_list(
                    SharedString::from(format!("remote-preview/{}/{path}", browser.changes)),
                    line_count,
                    move |range, _, cx| {
                        range
                            .map(|index| {
                                let line = crate::ui_support::preview::line_text(
                                    &document.text,
                                    &document.lines,
                                    index,
                                );
                                let content: AnyElement = if !diff && !document.tokens.is_empty() {
                                    let spans = crate::gpui_dev::panel::line_spans(
                                        &document.tokens,
                                        document.lines[index],
                                        line.len(),
                                    );
                                    let highlights: Vec<_> = spans
                                        .into_iter()
                                        .filter_map(|(span, token)| {
                                            token.map(|t| {
                                                (
                                                    span,
                                                    HighlightStyle {
                                                        color: Some(
                                                            crate::gpui_dev::panel::token_color(
                                                                Some(t),
                                                                cx,
                                                            ),
                                                        ),
                                                        ..Default::default()
                                                    },
                                                )
                                            })
                                        })
                                        .collect();
                                    StyledText::new(line.to_owned())
                                        .with_highlights(highlights)
                                        .into_any_element()
                                } else {
                                    line.to_owned().into_any_element()
                                };
                                div()
                                    .flex()
                                    .gap_2()
                                    .px_2()
                                    .min_w_full()
                                    .whitespace_nowrap()
                                    .text_size(cx.theme().mono_font_size)
                                    .font_family(crate::gpui_dev::monospace_font())
                                    .when(diff && line.starts_with('+'), |row| {
                                        row.text_color(cx.theme().success)
                                    })
                                    .when(diff && line.starts_with('-'), |row| {
                                        row.text_color(cx.theme().danger)
                                    })
                                    .when(diff && line.starts_with("@@"), |row| {
                                        row.text_color(cx.theme().info)
                                    })
                                    .child(
                                        div()
                                            .w(gutter_width)
                                            .flex_none()
                                            .pr_2()
                                            .text_right()
                                            .text_color(cx.theme().muted_foreground)
                                            .child((index + 1).to_string()),
                                    )
                                    .child(content)
                            })
                            .collect()
                    },
                )
                .with_width_from_item(widest)
                .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                .flex_1()
                .min_h_0(),
            );
        }
    }
    let notice = if !online {
        Some(locale.text(
            "Host disconnected or owner access unavailable",
            "主机已断开或缺少所有者权限",
        ))
    } else if let Some(error) = &browser.error {
        Some(error.as_str())
    } else if browser.loading() {
        Some(locale.text("Loading…", "正在读取…"))
    } else {
        None
    };
    div()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .child(bar)
        .children(notice.map(|text| div().px_2().py_1().text_sm().child(text.to_owned())))
        .child(
            div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .flex()
                .items_stretch()
                .child(nav)
                .child(detail),
        )
}
