use super::{Conversation, DesktopAction};
use crate::gpui_dev::monospace_font;
use crate::state::Selection;
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme, Disableable, Icon, Sizable, StyledExt,
        button::{Button, ButtonVariants},
        input::{Input, InputState},
        popover::Popover,
        scroll::ScrollableElement,
    },
    prelude::FluentBuilder,
    *,
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct ApprovalChange {
    path: String,
    lines: Vec<(char, String)>,
}

impl ApprovalChange {
    fn excerpt(&self) -> String {
        self.lines
            .iter()
            .take(40)
            .map(|(prefix, text)| {
                if *prefix == ' ' {
                    text.clone()
                } else {
                    format!("{prefix}{text}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn extract_approval_change(raw: &str) -> Option<ApprovalChange> {
    let value: serde_json::Value = serde_json::from_str(raw).ok()?;
    let input = value.get("input").unwrap_or(&value);
    let path = input
        .get("file_path")
        .or_else(|| input.get("path"))
        .and_then(|v| v.as_str())
        .map(str::to_owned);

    if let Some(patch) = input
        .get("patch")
        .or_else(|| input.get("diff"))
        .and_then(|v| v.as_str())
    {
        let lines = patch
            .lines()
            .take(120)
            .map(|line| {
                if let Some(rest) = line.strip_prefix('+') {
                    ('+', rest.to_owned())
                } else if let Some(rest) = line.strip_prefix('-') {
                    ('-', rest.to_owned())
                } else if line.starts_with("@@") {
                    ('@', line.to_owned())
                } else {
                    (' ', line.to_owned())
                }
            })
            .collect::<Vec<_>>();
        if !lines.is_empty() {
            return Some(ApprovalChange {
                path: path.unwrap_or_else(|| "patch".into()),
                lines,
            });
        }
    }

    let path = path?;
    if let (Some(old), Some(new)) = (
        input.get("old_string").and_then(|v| v.as_str()),
        input.get("new_string").and_then(|v| v.as_str()),
    ) {
        let mut lines = Vec::new();
        for line in old.lines().take(60) {
            lines.push(('-', line.to_owned()));
        }
        for line in new.lines().take(60) {
            lines.push(('+', line.to_owned()));
        }
        if !lines.is_empty() {
            return Some(ApprovalChange { path, lines });
        }
    }

    if let Some(content) = input.get("content").and_then(|v| v.as_str()) {
        let lines: Vec<_> = content
            .lines()
            .take(80)
            .map(|line| ('+', line.to_owned()))
            .collect();
        if !lines.is_empty() {
            return Some(ApprovalChange { path, lines });
        }
    }

    None
}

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
        let structured_change = request
            .questions
            .is_empty()
            .then(|| extract_approval_change(request_text))
            .flatten();
        if let Some(change) = structured_change.clone() {
            let locale = view.state.locale();
            let add_bg = cx.theme().success.opacity(0.14);
            let del_bg = cx.theme().danger.opacity(0.14);
            let add_fg = cx.theme().success;
            let del_fg = cx.theme().danger;
            let muted_fg = cx.theme().muted_foreground;
            let project_root = shown.summary.map(|s| s.cwd.clone()).unwrap_or_default();
            let annotate_path = change.path.clone();
            let annotate_excerpt = change.excerpt();
            let annotate_key = key.clone();
            let conversation = cx.weak_entity();
            let req_id = request.id.clone();

            card = card.child(
                div()
                    .flex()
                    .flex_col()
                    .rounded(px(7.))
                    .border_1()
                    .border_color(cx.theme().border)
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .px_2p5()
                            .py_1()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .bg(cx.theme().muted)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .min_w_0()
                                    .child(Icon::new(IconName::Diff).size(px(13.)).text_color(muted_fg))
                                    .child(
                                        div()
                                            .font_family(mono)
                                            .text_xs()
                                            .truncate()
                                            .child(change.path.clone()),
                                    ),
                            )
                            .child(
                                Popover::new(SharedString::from(format!(
                                    "approval-annotate-pop/{req_id}"
                                )))
                                .anchor(Anchor::BottomRight)
                                .w(px(320.))
                                .p_2()
                                .trigger(
                                    Button::new(SharedString::from(format!(
                                        "approval-annotate/{req_id}"
                                    )))
                                    .xsmall()
                                    .ghost()
                                    .icon(IconName::Pencil)
                                    .label(locale.text("Annotate", "批注")),
                                )
                                .content(move |_, window, cx| {
                                    let popover = cx.entity();
                                    let input = window.use_keyed_state(
                                        SharedString::from(format!(
                                            "approval-annotate-input/{req_id}"
                                        )),
                                        cx,
                                        |window, cx| {
                                            InputState::new(window, cx).placeholder(locale.text(
                                                "Leave a note for this change…",
                                                "写下对这处改动的意见…",
                                            ))
                                        },
                                    );
                                    let conv = conversation.clone();
                                    let target = annotate_key.clone();
                                    let root = project_root.clone();
                                    let path = annotate_path.clone();
                                    let excerpt = annotate_excerpt.clone();
                                    let input_ref = input.clone();
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap_2()
                                        .child(Input::new(&input).small())
                                        .child(
                                            div().flex().justify_end().child(
                                                Button::new(SharedString::from(format!(
                                                    "approval-annotate-save/{req_id}"
                                                )))
                                                .xsmall()
                                                .primary()
                                                .label(locale.text(
                                                    "Save & attach",
                                                    "保存并加入发送区",
                                                ))
                                                .on_click(move |_, window, cx| {
                                                    let comment = input_ref
                                                        .read(cx)
                                                        .value()
                                                        .trim()
                                                        .to_owned();
                                                    if comment.is_empty() {
                                                        return;
                                                    }
                                                    let _ = conv.update(cx, |view, cx| {
                                                        view.pane_action(
                                                            &target,
                                                            DesktopAction::AddReviewAnnotation {
                                                                project_root: root.clone(),
                                                                path: path.clone(),
                                                                lines: None,
                                                                is_diff: true,
                                                                excerpt: excerpt.clone(),
                                                                comment,
                                                            },
                                                            window,
                                                            cx,
                                                        );
                                                        if let Some(last) =
                                                            view.state.annotations.items().last()
                                                        {
                                                            let id = last.id;
                                                            view.pane_action(
                                                                &target,
                                                                DesktopAction::AttachAnnotationToDraft(id),
                                                                window,
                                                                cx,
                                                            );
                                                        }
                                                    });
                                                    popover.update(cx, |s, cx| {
                                                        s.dismiss(window, cx)
                                                    });
                                                }),
                                            ),
                                        )
                                        .into_any_element()
                                }),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("pending-diff/{}", request.id)))
                            .py_1()
                            .bg(super::color(palette.code_bg))
                            .font_family(mono)
                            .text_xs()
                            .line_height(relative(1.45))
                            .max_h_56()
                            .overflow_y_scrollbar()
                            .children(change.lines.into_iter().map(|(prefix, text)| {
                                let (bg, fg) = match prefix {
                                    '+' => (Some(add_bg), Some(add_fg)),
                                    '-' => (Some(del_bg), Some(del_fg)),
                                    '@' => (None, Some(muted_fg)),
                                    _ => (None, None),
                                };
                                div()
                                    .px_2p5()
                                    .when_some(bg, |row, bg| row.bg(bg))
                                    .when_some(fg, |row, fg| row.text_color(fg))
                                    .child(if prefix == '@' {
                                        text
                                    } else {
                                        format!("{prefix} {text}")
                                    })
                            })),
                    ),
            );
        } else if request.questions.is_empty() && request_text != request.summary {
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

#[cfg(test)]
mod tests {
    use super::extract_approval_change;

    #[test]
    fn extracts_edit_tool_diff_from_pending_json() {
        let raw = r#"{"tool":"Edit","input":{"file_path":"src/main.rs","old_string":"let x = 1;","new_string":"let count = 1;"}}"#;
        let change = extract_approval_change(raw).expect("should parse Edit change");
        assert_eq!(change.path, "src/main.rs");
        assert_eq!(
            change.lines,
            vec![
                ('-', "let x = 1;".to_owned()),
                ('+', "let count = 1;".to_owned()),
            ]
        );
    }

    #[test]
    fn extracts_patch_from_pending_json() {
        let raw = r#"{"input":{"path":"README.md","patch":"@@ -1,1 +1,1 @@\n-old\n+new"}}"#;
        let change = extract_approval_change(raw).expect("should parse patch");
        assert_eq!(change.path, "README.md");
        assert_eq!(change.lines.len(), 3);
        assert_eq!(change.lines[0].0, '@');
        assert_eq!(change.lines[1], ('-', "old".to_owned()));
        assert_eq!(change.lines[2], ('+', "new".to_owned()));
    }
}
