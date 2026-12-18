//! The document owns the selection offsets even when its rows scroll out of view.
use super::{code_token_style, panel};
use gpui_kit::{base::TestSupportExt, component::ActiveTheme, *};
use meerkat_presentation::highlight::Token;
use std::{cell::Cell, ops::Range, rc::Rc};

pub(super) struct Selection {
    text: String,
    anchor: Cell<usize>,
    cursor: Cell<usize>,
    dragging: Cell<bool>,
    focus: FocusHandle,
}

impl Selection {
    pub(super) fn new(text: String, cx: &App) -> Rc<Self> {
        Rc::new(Self {
            text,
            anchor: Cell::new(0),
            cursor: Cell::new(0),
            dragging: Cell::new(false),
            focus: cx.focus_handle(),
        })
    }

    fn range(&self) -> Range<usize> {
        let (a, b) = (self.anchor.get(), self.cursor.get());
        a.min(b)..a.max(b)
    }

    /// Returns the currently selected excerpt and its 1-based inclusive line range, if non-empty.
    pub(super) fn selected_excerpt(&self) -> Option<(String, (usize, usize))> {
        let range = self.range();
        if range.is_empty() || range.end > self.text.len() {
            return None;
        }
        let excerpt = self.text[range.clone()].to_owned();
        if excerpt.trim().is_empty() {
            return None;
        }
        let start_line = self.text[..range.start].matches('\n').count() + 1;
        let end_line = self.text[..range.end].matches('\n').count() + 1;
        Some((excerpt, (start_line, end_line.max(start_line))))
    }

    pub(super) fn surface(self: &Rc<Self>, surface: Div) -> Div {
        let selection = self.clone();
        let release = self.clone();
        let all = self.clone();
        surface
            .track_focus(&self.focus)
            .key_context("ProjectPreviewText")
            .on_action(move |_: &gpui_kit::base::input::SelectAll, window, _| {
                all.anchor.set(0);
                all.cursor.set(all.text.len());
                window.refresh();
            })
            .on_mouse_up(MouseButton::Left, move |_, _, _| {
                release.dragging.set(false)
            })
            .on_action(move |_: &gpui_kit::base::input::Copy, _, cx| {
                let range = selection.range();
                if range.is_empty() {
                    cx.propagate();
                } else {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        selection.text[range].to_owned(),
                    ));
                }
            })
    }

    pub(super) fn line(
        self: &Rc<Self>,
        start: usize,
        line: &str,
        tokens: &[(Range<usize>, Token)],
        markdown: bool,
        cx: &App,
    ) -> impl IntoElement {
        let selected = self.range();
        let mut highlights = Vec::new();
        for (span, token) in panel::line_spans(tokens, start, line.len()) {
            let normal = code_token_style(token, markdown, cx);
            let lo = selected
                .start
                .saturating_sub(start)
                .clamp(span.start, span.end);
            let hi = selected
                .end
                .saturating_sub(start)
                .clamp(span.start, span.end);
            for (range, style) in [
                (span.start..lo, normal),
                (
                    lo..hi,
                    HighlightStyle {
                        background_color: Some(cx.theme().selection),
                        ..normal
                    },
                ),
                (hi..span.end, normal),
            ] {
                if !range.is_empty() {
                    highlights.push((range, style));
                }
            }
        }
        let text = StyledText::new(line.to_owned()).with_highlights(highlights);
        let down_layout = text.layout().clone();
        let move_layout = down_layout.clone();
        let down = self.clone();
        let drag = self.clone();
        let len = line.len();
        let offset = move |layout: &TextLayout, position| {
            start
                + layout
                    .index_for_position(position)
                    .unwrap_or_else(|edge| edge)
                    .min(len)
        };
        div()
            .id(("preview-source", start))
            .test_support()
            .flex()
            .flex_1()
            .min_w(px(1.))
            .h_full()
            .items_center()
            .cursor_text()
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                let index = offset(&down_layout, event.position);
                if !event.modifiers.shift || !down.focus.is_focused(window) {
                    down.anchor.set(index);
                }
                down.cursor.set(index);
                if event.click_count >= 3 {
                    down.anchor.set(start);
                    down.cursor.set(start + len);
                } else if event.click_count == 2 && index < start + len {
                    let word = |c: char| c.is_alphanumeric() || c == '_';
                    let line = &down.text[start..start + len];
                    let i = index - start;
                    let ch = line[i..].chars().next().unwrap();
                    if word(ch) {
                        let left = line[..i].trim_end_matches(word).len();
                        let right = len - line[i..].trim_start_matches(word).len();
                        down.anchor.set(start + left);
                        down.cursor.set(start + right);
                    } else {
                        down.anchor.set(index);
                        down.cursor.set(index + ch.len_utf8());
                    }
                }
                down.dragging.set(true);
                down.focus.focus(window, cx);
                window.refresh();
            })
            .on_mouse_move(move |event, window, _| {
                if drag.dragging.get() && event.dragging() && drag.focus.is_focused(window) {
                    let index = offset(&move_layout, event.position);
                    if drag.cursor.replace(index) != index {
                        window.refresh();
                    }
                } else {
                    drag.dragging.set(false);
                }
            })
            .child(text)
    }
}
