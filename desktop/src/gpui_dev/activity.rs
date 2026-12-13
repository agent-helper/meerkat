use crate::gpui_dev::monospace_font;
use crate::ui_support::progress;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme, Icon, Sizable,
        button::{Button, ButtonVariants},
        text::{TextView, TextViewStyle},
    },
    prelude::FluentBuilder,
    *,
};
use meerkat_presentation::language::Locale;
use meerkat_presentation::paths::plain_path;
use meerkat_protocol::view::{
    ActivityKind, ActivityStep, FileChangeKind, SubagentState, ToolState,
};
use std::{cell::RefCell, collections::HashSet, rc::Rc, sync::Arc};

pub(super) type Expanded = Rc<RefCell<HashSet<(u64, usize)>>>;

type ActionHandler = Arc<dyn Fn(crate::tray::Action, &mut Window, &mut App) + Send + Sync>;

fn tool_state_meta(state: ToolState, locale: Locale, cx: &App) -> (&'static str, Hsla) {
    match state {
        ToolState::Running => (locale.text("Running", "运行中"), cx.theme().primary),
        ToolState::Completed => (locale.text("Done", "已完成"), cx.theme().success),
        ToolState::Failed => (locale.text("Failed", "失败"), cx.theme().danger),
        ToolState::Cancelled => (
            locale.text("Cancelled", "已取消"),
            cx.theme().muted_foreground,
        ),
        ToolState::Unknown(_) => (
            locale.text("Unknown", "状态未知"),
            cx.theme().muted_foreground,
        ),
    }
}

fn file_change_badge(change: FileChangeKind, locale: Locale, cx: &App) -> Div {
    let palette = super::palette(cx);
    let (label, fg, bg) = match change {
        FileChangeKind::Create => {
            let color = super::color(palette.code_added);
            (locale.text("Added", "新增"), color, color.opacity(0.16))
        }
        FileChangeKind::Delete => {
            let color = super::color(palette.code_removed);
            (locale.text("Deleted", "删除"), color, color.opacity(0.16))
        }
        FileChangeKind::Edit | FileChangeKind::Unknown(_) => {
            let color = cx.theme().primary;
            (locale.text("Edited", "修改"), color, color.opacity(0.14))
        }
    };
    div()
        .flex_none()
        .px_1p5()
        .py_0p5()
        .rounded(px(4.))
        .bg(bg)
        .text_color(fg)
        .text_xs()
        .line_height(relative(1.2))
        .child(label)
}

fn subagent_icon(state: progress::AgentState, cx: &App) -> (IconName, Hsla) {
    match state {
        progress::AgentState::Running => (IconName::LoaderCircle, cx.theme().primary),
        progress::AgentState::Finished(SubagentState::Failed) => {
            (IconName::CircleX, cx.theme().danger)
        }
        progress::AgentState::Finished(SubagentState::Stopped) => {
            (IconName::Square, cx.theme().muted_foreground)
        }
        progress::AgentState::Finished(_) => (IconName::Check, cx.theme().success),
        progress::AgentState::Unknown => (IconName::Info, cx.theme().muted_foreground),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn group(
    id: (u64, usize),
    steps: &[(u64, Arc<ActivityStep>)],
    cwd: &str,
    locale: Locale,
    cx: &App,
    expanded: &Expanded,
    list: &super::transcript::TranscriptList,
    row: usize,
    action: &ActionHandler,
) -> AnyElement {
    let steps: Vec<_> = steps
        .iter()
        .map(|(_, step)| step)
        .filter(|step| !matches!(step.kind, ActivityKind::Unknown))
        .collect();
    if steps.is_empty() {
        return div().into_any_element();
    }
    let open = expanded.borrow().contains(&id);
    let label =
        crate::ui_support::activity::summary(steps.iter().map(|step| step.as_ref()), locale);
    let label = if label.is_empty() {
        locale.text("Tool activity", "工具操作").to_owned()
    } else {
        label
    };
    let files: Vec<_> = steps
        .iter()
        .filter_map(|step| match &step.kind {
            ActivityKind::File(file) => Some(file.clone()),
            _ => None,
        })
        .collect();
    let total_added: u64 = files.iter().map(|file| file.added).sum();
    let total_removed: u64 = files.iter().map(|file| file.removed).sum();
    let has_commands = steps
        .iter()
        .any(|step| matches!(step.kind, ActivityKind::Command(_)));
    let category_icon = if !files.is_empty() {
        IconName::Diff
    } else if has_commands {
        IconName::SquareTerminal
    } else {
        IconName::SlidersHorizontal
    };
    let palette = super::palette(cx);
    let show_files = action.clone();
    let expanded = expanded.clone();
    let list = list.clone();
    div()
        .id(SharedString::from(format!("activity/{}/{}", id.0, id.1)))
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x_2()
                .gap_y_1()
                .child(
                    Button::new("toggle")
                        .small()
                        .text()
                        .text_color(cx.theme().muted_foreground)
                        .accessibility_label(label.clone())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    Icon::new(if open {
                                        IconName::ChevronDown
                                    } else {
                                        IconName::ChevronRight
                                    })
                                    .size(px(12.)),
                                )
                                .child(Icon::new(category_icon).size(px(13.)))
                                .child(label)
                                .when(
                                    !files.is_empty() && (total_added > 0 || total_removed > 0),
                                    |line| {
                                        line.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .pl_0p5()
                                                .font_family(monospace_font())
                                                .text_size(cx.theme().mono_font_size)
                                                .when(total_added > 0, |counts| {
                                                    counts.child(
                                                        div()
                                                            .text_color(super::color(
                                                                palette.code_added,
                                                            ))
                                                            .child(format!("+{total_added}")),
                                                    )
                                                })
                                                .when(total_removed > 0, |counts| {
                                                    counts.child(
                                                        div()
                                                            .text_color(super::color(
                                                                palette.code_removed,
                                                            ))
                                                            .child(format!("−{total_removed}")),
                                                    )
                                                }),
                                        )
                                    },
                                ),
                        )
                        .on_click(move |_, window, _| {
                            let mut expanded = expanded.borrow_mut();
                            if !expanded.remove(&id) {
                                expanded.insert(id);
                                list.pause_following_tail();
                            }
                            list.remeasure_items(row..row + 1);
                            window.refresh();
                        }),
                )
                .when(!files.is_empty(), |header| {
                    header.child(
                        Button::new("activity-files")
                            .small()
                            .ghost()
                            .icon(IconName::Diff)
                            .label(locale.text("View file changes", "查看文件变更"))
                            .on_click(move |_, window, cx| {
                                show_files(
                                    crate::tray::Action::ShowFiles(files.clone()),
                                    window,
                                    cx,
                                )
                            }),
                    )
                }),
        )
        .when(open, |group| {
            group.child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .ml_1p5()
                    .border_l_1()
                    .border_color(cx.theme().border)
                    .pl_3()
                    .children(
                        steps.into_iter().enumerate().map(|(index, step)| {
                            detail(index, &step.kind, cwd, locale, cx, action)
                        }),
                    ),
            )
        })
        .into_any_element()
}

fn detail(
    index: usize,
    kind: &ActivityKind,
    cwd: &str,
    locale: Locale,
    cx: &App,
    action: &ActionHandler,
) -> AnyElement {
    let palette = super::palette(cx);
    let mono = monospace_font();
    match kind {
        ActivityKind::File(file) => {
            let shown_path = progress::shown_path(&file.path, cwd);
            let display_path = match &file.from {
                Some(from) => format!("{} → {shown_path}", progress::shown_path(from, cwd)),
                None => shown_path,
            };
            let full_path = plain_path(&file.path);
            let open_file = file.clone();
            let show = action.clone();
            let mut card = div()
                .id(("activity-file-card", index))
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .rounded(px(8.))
                .overflow_hidden()
                .border_1()
                .border_color(cx.theme().border)
                .bg(super::code_theme::background(cx))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_1()
                        .min_h(px(28.))
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .bg(super::color(palette.code_header))
                        .child(file_change_badge(file.change, locale, cx))
                        .child(
                            div()
                                .id(("activity-file-path", index))
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(mono)
                                .text_size(cx.theme().mono_font_size)
                                .text_color(cx.theme().foreground)
                                .tooltip(move |window, cx| {
                                    gpui_kit::component::tooltip::Tooltip::new(full_path.clone())
                                        .build(window, cx)
                                })
                                .child(display_path),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap_1()
                                .font_family(mono)
                                .text_size(cx.theme().mono_font_size)
                                .child(
                                    div()
                                        .text_color(super::color(palette.code_added))
                                        .child(format!("+{}", file.added)),
                                )
                                .child(
                                    div()
                                        .text_color(super::color(palette.code_removed))
                                        .child(format!("−{}", file.removed)),
                                ),
                        )
                        .child(
                            Button::new(("open-file-diff", index))
                                .xsmall()
                                .ghost()
                                .label(locale.text("Diff", "查看差异"))
                                .on_click(move |_, window, cx| {
                                    show(
                                        crate::tray::Action::ShowFiles(vec![open_file.clone()]),
                                        window,
                                        cx,
                                    )
                                }),
                        ),
                );
            if !file.hunks.is_empty() || file.truncated {
                let mut diff = div()
                    .id(("activity-file-diff", index))
                    .flex()
                    .flex_col()
                    .py_1()
                    .max_h_64()
                    .overflow_y_scrollbar();
                for hunk in &file.hunks {
                    diff = diff.child(
                        div()
                            .px_3()
                            .py_0p5()
                            .bg(cx.theme().muted)
                            .font_family(mono)
                            .text_size(cx.theme().mono_font_size)
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("@@ -{} +{} @@", hunk.old_start, hunk.new_start)),
                    );
                    diff = diff.children(hunk.lines.iter().map(|line| {
                        let (fg, bg) = if line.starts_with('+') {
                            (
                                super::color(palette.code_added),
                                Some(super::color(palette.diff_added_bg)),
                            )
                        } else if line.starts_with('-') {
                            (
                                super::color(palette.code_removed),
                                Some(super::color(palette.diff_removed_bg)),
                            )
                        } else {
                            (super::code_theme::foreground(cx), None)
                        };
                        div()
                            .px_3()
                            .py_0p5()
                            .font_family(mono)
                            .text_size(cx.theme().mono_font_size)
                            .line_height(relative(1.45))
                            .text_color(fg)
                            .when_some(bg, |row, bg| row.bg(bg))
                            .child(line.clone())
                    }));
                }
                if file.truncated {
                    diff = diff.child(
                        div()
                            .px_3()
                            .py_1()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(locale.text("Diff preview is truncated.", "Diff 预览已截断。")),
                    );
                }
                card = card.child(diff);
            }
            card.into_any_element()
        }
        ActivityKind::Command(command) => {
            // Keep the transcript as the scroll owner for expanded commands.
            let description = command
                .description
                .as_ref()
                .filter(|text| *text != &command.command && !text.trim().is_empty())
                .cloned();
            let line_count = command.command.lines().count();
            let copy_text = command.command.clone();
            let title_text = description
                .clone()
                .unwrap_or_else(|| locale.text("Shell command", "终端命令").to_owned());
            let title_tooltip = description.clone();
            let lines_badge = (line_count > 1).then(|| match locale {
                Locale::Chinese => format!("{line_count} 行"),
                Locale::English => format!("{line_count} lines"),
            });
            div()
                .id(("activity-command-card", index))
                .test_support()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .rounded(px(8.))
                .overflow_hidden()
                .border_1()
                .border_color(cx.theme().border)
                .bg(super::code_theme::background(cx))
                .child(
                    div()
                        .id(("activity-command-header", index))
                        .test_support()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_1()
                        .min_h(px(28.))
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .bg(super::color(palette.code_header))
                        .child(
                            Icon::new(IconName::SquareTerminal)
                                .size(px(13.))
                                .flex_none()
                                .text_color(cx.theme().muted_foreground),
                        )
                        .child(
                            div()
                                .id(("activity-command-title", index))
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .when(description.is_some(), |title| {
                                    title
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(cx.theme().foreground)
                                })
                                .when(description.is_none(), |title| {
                                    title.text_color(cx.theme().muted_foreground)
                                })
                                .when_some(title_tooltip, |title, tip| {
                                    title.tooltip(move |window, cx| {
                                        gpui_kit::component::tooltip::Tooltip::new(tip.clone())
                                            .build(window, cx)
                                    })
                                })
                                .child(title_text),
                        )
                        .when_some(lines_badge, |header, badge| {
                            header.child(
                                div()
                                    .flex_none()
                                    .font_family(mono)
                                    .text_size(cx.theme().mono_font_size)
                                    .text_color(cx.theme().muted_foreground)
                                    .child(badge),
                            )
                        })
                        .child(
                            Button::new(("copy-command", index))
                                .xsmall()
                                .ghost()
                                .icon(IconName::Copy)
                                .tooltip(locale.text("Copy command", "复制命令"))
                                .accessibility_label(locale.text("Copy command", "复制命令"))
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copy_text.clone(),
                                    ))
                                }),
                        ),
                )
                .child(
                    TextView::markdown(
                        ("activity-command", index),
                        command_markdown(&command.command),
                    )
                    .style(
                        TextViewStyle::default().code_block(
                            super::code_theme::block(cx)
                                .border_0()
                                .rounded_none()
                                .px_3()
                                .py_2()
                                .line_height(relative(1.5)),
                        ),
                    )
                    .code_block_actions(|_, _, _| div())
                    .selectable(true),
                )
                .into_any_element()
        }
        ActivityKind::Subagent(agent) => {
            let show = action.clone();
            let id = agent.tool_use_id.clone();
            let state = progress::agent_state(agent);
            let (status_icon, status_color) = subagent_icon(state, cx);
            let title = agent
                .title
                .as_ref()
                .or(agent.agent_type.as_ref())
                .filter(|text| !text.is_empty())
                .cloned()
                .unwrap_or_else(|| locale.text("Background agent", "后台 Agent").to_owned());
            let mut meta = vec![progress::agent_words(state, locale).to_owned()];
            if let Some(kind) = agent.agent_type.as_ref().filter(|_| agent.title.is_some()) {
                meta.push(kind.clone());
            }
            if let Some(ms) = agent.duration_ms {
                meta.push(progress::clock(std::time::Duration::from_millis(ms)));
            }
            if let Some(tokens) = agent.total_tokens {
                meta.push(format!("{} tokens", progress::compact(tokens)));
            }
            if let Some(count) = agent.tool_count {
                meta.push(format!(
                    "{count} {}",
                    locale.text("tool calls", "次工具调用")
                ));
            }
            let summary = agent.summary.as_ref().filter(|s| !s.trim().is_empty());
            div()
                .id(("activity-agent-card", index))
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1p5()
                .rounded(px(8.))
                .border_1()
                .border_color(cx.theme().border)
                .bg(super::color(palette.group))
                .px_3()
                .py_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Icon::new(status_icon)
                                .size(px(14.))
                                .flex_none()
                                .text_color(status_color),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(cx.theme().foreground)
                                .child(title),
                        )
                        .child(
                            Button::new(("show-agent", index))
                                .xsmall()
                                .ghost()
                                .label(locale.text("Details", "查看详情"))
                                .on_click(move |_, window, cx| {
                                    show(
                                        crate::tray::Action::ShowAgents(Some(id.clone())),
                                        window,
                                        cx,
                                    )
                                }),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(meta.join(" · ")),
                )
                .when_some(summary, |card, text| {
                    card.child(
                        div()
                            .pt_1p5()
                            .border_t_1()
                            .border_color(cx.theme().border)
                            .text_xs()
                            .line_height(relative(1.45))
                            .text_color(cx.theme().muted_foreground)
                            .line_clamp(3)
                            .child(text.clone()),
                    )
                })
                .into_any_element()
        }
        ActivityKind::Tool(tool) => {
            let (state_label, state_color) = tool_state_meta(tool.state, locale, cx);
            let failed = tool.state == ToolState::Failed;
            let has_input = !tool.input.trim().is_empty();
            let output = tool.output.as_ref().filter(|s| !s.is_empty());
            let mut body = div()
                .id(("activity-detail-scroll", index))
                .flex()
                .flex_col()
                .max_h_64()
                .overflow_y_scrollbar();
            if has_input {
                body = body.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .px_3()
                        .py_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(locale.text("Input", "输入")),
                        )
                        .child(
                            div()
                                .font_family(mono)
                                .text_size(cx.theme().mono_font_size)
                                .line_height(relative(1.45))
                                .text_color(super::code_theme::foreground(cx))
                                .child(tool.input.clone()),
                        ),
                );
            }
            if let Some(output) = output {
                body = body.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .px_3()
                        .py_2()
                        .when(has_input, |section| {
                            section.border_t_1().border_color(cx.theme().border)
                        })
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(locale.text("Output", "输出")),
                        )
                        .child(
                            div()
                                .font_family(mono)
                                .text_size(cx.theme().mono_font_size)
                                .line_height(relative(1.45))
                                .text_color(super::code_theme::foreground(cx))
                                .child(output.clone()),
                        ),
                );
            }
            if tool.output_truncated {
                body = body.child(
                    div()
                        .px_3()
                        .pb_2()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(locale.text("Output preview is truncated.", "输出预览已截断。")),
                );
            }
            div()
                .id(("activity-body", index))
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .rounded(px(8.))
                .overflow_hidden()
                .border_1()
                .border_color(if failed {
                    cx.theme().danger.opacity(0.45)
                } else {
                    cx.theme().border
                })
                .bg(super::code_theme::background(cx))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_1()
                        .min_h(px(28.))
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .bg(super::color(palette.code_header))
                        .child(
                            Icon::new(IconName::SlidersHorizontal)
                                .size(px(13.))
                                .flex_none()
                                .text_color(cx.theme().muted_foreground),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(mono)
                                .text_size(cx.theme().mono_font_size)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(cx.theme().foreground)
                                .child(tool.name.clone()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .px_1p5()
                                .py_0p5()
                                .rounded(px(4.))
                                .bg(state_color.opacity(0.14))
                                .text_color(state_color)
                                .text_xs()
                                .line_height(relative(1.15))
                                .child(state_label),
                        ),
                )
                .when(
                    has_input || output.is_some() || tool.output_truncated,
                    |card| card.child(body),
                )
                .into_any_element()
        }
        ActivityKind::Unknown => div().into_any_element(),
    }
}

fn command_markdown(command: &str) -> String {
    // A heredoc can contain Markdown fences. Keep all of its text inside one code block.
    let longest_run = command.split(|c| c != '~').map(str::len).max().unwrap_or(0);
    let fence = "~".repeat(3.max(longest_run + 1));
    format!("{fence}sh\n{command}\n{fence}")
}

#[cfg(test)]
mod tests {
    use super::command_markdown;
    use gpui_kit::base::text::editor_host::{BlockNode, parse_markdown};

    #[test]
    fn shell_code_block_preserves_indentation_and_heredoc_contents() {
        let command = "python3 - <<'PY'\n    print('中文')\n\n~~~\n```\nPY";
        let blocks = parse_markdown(&command_markdown(command), Default::default()).unwrap();
        let [BlockNode::CodeBlock(block)] = blocks.as_slice() else {
            panic!("expected one code block");
        };
        assert_eq!(block.lang().as_deref(), Some("sh"));
        assert_eq!(block.code().as_ref(), command);
    }

    #[test]
    fn session_ui_icons_are_available_in_workspace_assets() {
        use gpui_kit::{AssetSource, assets::IconName};

        for icon in [
            IconName::Check,
            IconName::ChevronDown,
            IconName::ChevronRight,
            IconName::CircleX,
            IconName::Clock,
            IconName::Copy,
            IconName::Diff,
            IconName::ExternalLink,
            IconName::FileText,
            IconName::GitBranch,
            IconName::GitFork,
            IconName::Info,
            IconName::LoaderCircle,
            IconName::Shield,
            IconName::SlidersHorizontal,
            IconName::Square,
            IconName::SquareTerminal,
        ] {
            let path = icon.path();
            assert!(
                crate::gpui_dev::WorkspaceAssets
                    .load(&path)
                    .unwrap()
                    .is_some(),
                "missing bundled icon: {path}"
            );
        }
    }
}
