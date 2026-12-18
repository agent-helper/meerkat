//! Slash command popup menu for the conversation composer (RM-004).

use super::{Conversation, DesktopAction, Selection};
use gpui_kit::{
    component::{
        ActiveTheme, Sizable,
        button::{Button, ButtonVariants},
        scroll::ScrollableElement,
    },
    prelude::FluentBuilder,
    *,
};
use meerkat_presentation::language::Locale;
use meerkat_protocol::view::{Provider, SlashCommandOption};

/// Extracts the slash command query prefix when the user is typing a leading `/command`
/// (before any whitespace or newline).
pub(super) fn slash_query(draft: &str) -> Option<&str> {
    let trimmed = draft.trim_start();
    let rest = trimmed.strip_prefix('/')?;
    if rest.chars().any(char::is_whitespace) {
        return None;
    }
    Some(rest)
}

/// Filters available slash commands by `query` (prefix matches first, then substring matches).
pub(super) fn filter_commands(
    commands: &[SlashCommandOption],
    query: &str,
) -> Vec<SlashCommandOption> {
    let needle = query.to_ascii_lowercase();
    let mut prefix = Vec::new();
    let mut contains = Vec::new();
    for cmd in commands {
        let name_lower = cmd.name.to_ascii_lowercase();
        let desc_lower = cmd.description.to_ascii_lowercase();
        if needle.is_empty() || name_lower.starts_with(&needle) {
            prefix.push(cmd.clone());
        } else if name_lower.contains(&needle) || desc_lower.contains(&needle) {
            contains.push(cmd.clone());
        }
    }
    prefix.extend(contains);
    prefix
}

/// Returns the slash commands available for the pane's active session or draft.
pub(super) fn available_commands(
    view: &Conversation,
    key: &Selection,
    include_image: bool,
    locale: Locale,
) -> Vec<SlashCommandOption> {
    let mut commands = Vec::new();
    if let Some(shown) = view.state.shown_of(key) {
        if let Some(config) = shown.configuration
            && !config.slash_commands.is_empty()
        {
            commands = config.slash_commands.clone();
        } else {
            let provider = shown
                .summary
                .map(|s| s.address.provider)
                .or_else(|| shown.draft.map(|d| d.provider));
            if let Some(provider) = provider {
                commands = fallback_commands(provider);
            }
        }
    }
    if include_image && !commands.iter().any(|c| c.name == "image") {
        commands.push(SlashCommandOption {
            name: "image".into(),
            description: locale.text("Upload images", "上传图片").to_owned(),
            argument_hint: String::new(),
            builtin: true,
        });
    }
    commands
}

fn fallback_commands(provider: Provider) -> Vec<SlashCommandOption> {
    match provider {
        Provider::Claude => vec![
            SlashCommandOption {
                name: "compact".into(),
                description: "Compact conversation history to free context".into(),
                argument_hint: "[instructions]".into(),
                builtin: true,
            },
            SlashCommandOption {
                name: "review".into(),
                description: "Review code changes".into(),
                argument_hint: "[target]".into(),
                builtin: true,
            },
            SlashCommandOption {
                name: "init".into(),
                description: "Initialize project instructions (CLAUDE.md)".into(),
                argument_hint: String::new(),
                builtin: true,
            },
            SlashCommandOption {
                name: "context".into(),
                description: "Inspect current context usage".into(),
                argument_hint: String::new(),
                builtin: true,
            },
            SlashCommandOption {
                name: "cost".into(),
                description: "Show token and cost summary".into(),
                argument_hint: String::new(),
                builtin: true,
            },
        ],
        Provider::Codex => vec![
            SlashCommandOption {
                name: "compact".into(),
                description: "Compact conversation history to free context".into(),
                argument_hint: String::new(),
                builtin: true,
            },
            SlashCommandOption {
                name: "review".into(),
                description: "Review uncommitted changes or custom instructions".into(),
                argument_hint: "[instructions]".into(),
                builtin: true,
            },
            SlashCommandOption {
                name: "rename".into(),
                description: "Rename the current session".into(),
                argument_hint: "<name>".into(),
                builtin: true,
            },
            SlashCommandOption {
                name: "init".into(),
                description: "Create or update AGENTS.md for this repository".into(),
                argument_hint: String::new(),
                builtin: true,
            },
        ],
        Provider::Antigravity => Vec::new(),
    }
}

/// Renders the inline slash command completion panel above the composer input when active.
pub(super) fn render(
    view: &Conversation,
    key: &Selection,
    draft: &str,
    chat_style: bool,
    cx: &mut Context<Conversation>,
) -> Option<AnyElement> {
    let query = slash_query(draft)?;
    let locale = view.state.locale();
    let all = available_commands(view, key, !chat_style, locale);
    let matches = filter_commands(&all, query);
    if matches.is_empty() {
        return None;
    }

    let muted_fg = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let popover_bg = cx.theme().popover;
    let fg = cx.theme().foreground;
    let accent = cx.theme().primary;

    Some(
        div()
            .id("composer-slash-menu")
            .flex()
            .flex_col()
            .gap_0p5()
            .p_1()
            .rounded_md()
            .border_1()
            .border_color(border)
            .bg(popover_bg)
            .max_h(px(220.))
            .overflow_y_scrollbar()
            .children(matches.into_iter().take(12).map(|cmd| {
                let target = key.clone();
                let name = cmd.name.clone();
                let hint = cmd.argument_hint.clone();
                let description = cmd.description.clone();
                let is_skill = !cmd.builtin;
                let needs_args = !hint.is_empty();

                Button::new(SharedString::from(format!("slash-cmd/{name}")))
                    .small()
                    .ghost()
                    .w_full()
                    .h_auto()
                    .py_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .w_full()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .font_family(super::monospace_font())
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(accent)
                                            .child(format!("/{name}")),
                                    )
                                    .when(!hint.is_empty(), |row| {
                                        row.child(
                                            div()
                                                .font_family(super::monospace_font())
                                                .text_xs()
                                                .text_color(muted_fg)
                                                .child(hint),
                                        )
                                    })
                                    .when(!description.is_empty(), |row| {
                                        row.child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_xs()
                                                .text_color(fg)
                                                .text_ellipsis()
                                                .child(description),
                                        )
                                    }),
                            )
                            .when(is_skill, |row| {
                                row.child(
                                    div()
                                        .flex_none()
                                        .px_1p5()
                                        .rounded_sm()
                                        .bg(cx.theme().muted)
                                        .text_xs()
                                        .text_color(muted_fg)
                                        .child(locale.text("skill", "技能")),
                                )
                            }),
                    )
                    .on_click(cx.listener(move |view, _, window, cx| {
                        let text = if needs_args {
                            format!("/{name} ")
                        } else {
                            format!("/{name}")
                        };
                        if let Some(pane) = view.panes.get(&target) {
                            let input = pane.input.clone();
                            input.update(cx, |state, cx| {
                                state.set_value(text.clone(), window, cx);
                            });
                            let focus = input.read(cx).focus_handle(cx);
                            focus.focus(window, cx);
                        }
                        view.pane_action(&target, DesktopAction::SetAgentDraft(text), window, cx);
                        if !needs_args {
                            view.submit_composer(&target, window, cx);
                        }
                    }))
            }))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::{filter_commands, slash_query};
    use meerkat_protocol::view::SlashCommandOption;

    #[test]
    fn slash_query_matches_leading_command_token_only() {
        assert_eq!(slash_query("/"), Some(""));
        assert_eq!(slash_query("/com"), Some("com"));
        assert_eq!(slash_query("  /rev"), Some("rev"));
        assert_eq!(slash_query("/rename new name"), None);
        assert_eq!(slash_query("hello /compact"), None);
        assert_eq!(slash_query(""), None);
    }

    #[test]
    fn filter_commands_prefers_prefix_over_substring() {
        let cmds = vec![
            SlashCommandOption {
                name: "review".into(),
                description: "Review changes".into(),
                argument_hint: String::new(),
                builtin: true,
            },
            SlashCommandOption {
                name: "compact".into(),
                description: "Compact review context".into(),
                argument_hint: String::new(),
                builtin: true,
            },
        ];
        let matched = filter_commands(&cmds, "rev");
        assert_eq!(matched.len(), 2);
        assert_eq!(matched[0].name, "review");
        assert_eq!(matched[1].name, "compact");
    }
}
