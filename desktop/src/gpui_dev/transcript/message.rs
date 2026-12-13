//! Message semantics and retained text views. Business actions stay with the pane owner.
use super::*;
use crate::gpui_dev::monospace_font;
use crate::tray::Action;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Icon, WindowExt,
    text::{RangeHighlight, RenderedText, TextView, TextViewState, TextViewStyle},
};
use meerkat_presentation::{links, pasted};
use meerkat_protocol::view::{Annotation, Answer, MessageNotice, TurnUsage};

pub(super) type ActionHandler = Arc<dyn Fn(Action, &mut Window, &mut App) + Send + Sync>;
pub(super) type TextCache = Rc<RefCell<HashMap<(u64, usize), CachedText>>>;
type HighlightKey = (RenderedText, String, Option<Range<usize>>, Hsla, Hsla);

pub(super) struct CachedText {
    source: String,
    state: Entity<TextViewState>,
    highlighted: Option<HighlightKey>,
}

pub(super) fn searchable(row: &Row) -> String {
    match &row.body {
        MessageBody::Answers(answers) => answers
            .iter()
            .map(|a| literal_text(&a.answer))
            .collect::<Vec<_>>()
            .join("\n\n"),
        MessageBody::Questions { .. } => String::new(),
        MessageBody::Plain if row.markdown => rendered_markdown(&annotation_source(&row.text)),
        MessageBody::Plain => {
            let text = literal_text(&row.text);
            pasted::plain(&text).unwrap_or_else(|| text.trim().to_string())
        }
        _ => String::new(),
    }
}

/// Search the same rendered text as TextView, without measuring offscreen messages.
fn rendered_markdown(source: &str) -> String {
    use gpui_kit::base::text::editor_host::{BlockNode, parse_markdown};
    fn append(node: &BlockNode, out: &mut String) {
        let start = out.len();
        match node {
            BlockNode::Root { children, .. } | BlockNode::Blockquote { children, .. } => {
                for child in children {
                    append(child, out);
                }
            }
            BlockNode::Surface { children, .. }
            | BlockNode::List { children, .. }
            | BlockNode::ListItem { children, .. } => {
                for child in children {
                    append(child, out);
                }
                return;
            }
            BlockNode::Paragraph(paragraph)
            | BlockNode::Heading {
                children: paragraph,
                ..
            } => {
                for child in paragraph.children() {
                    out.push_str(child.text());
                }
            }
            BlockNode::CodeBlock(code) => out.push_str(&code.code()),
            BlockNode::Table(table) => {
                for row in table.rows() {
                    let mut has_cells = false;
                    for cell in row {
                        if has_cells {
                            out.push(' ');
                        }
                        for child in cell.children() {
                            out.push_str(child.text());
                        }
                        has_cells = true;
                    }
                    if has_cells {
                        out.push('\n');
                    }
                }
            }
            BlockNode::Custom { node, .. } => out.push_str(node.as_text()),
            _ => {}
        }
        if out.len() > start {
            out.push('\n');
        }
    }
    let Ok(blocks) = parse_markdown(source, Arc::default()) else {
        return source.to_owned();
    };
    let mut out = String::new();
    for block in &blocks {
        append(block, &mut out);
    }
    out
}

fn matches(text: &str, query: &str) -> Vec<Range<usize>> {
    crate::ui_support::find::matches(
        text,
        &query
            .chars()
            .map(crate::ui_support::find::fold)
            .collect::<Vec<_>>(),
    )
}

/// A literal paragraph: markup and leading indentation never become Markdown syntax.
fn literal_text(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains('\r') {
        text.replace('\r', "").into()
    } else {
        text.into()
    }
}

fn literal_source(text: &str) -> String {
    let mut source = String::with_capacity(text.len());
    let normalized = literal_text(text);
    let mut characters = normalized.chars().peekable();
    let mut line_start = true;
    while let Some(character) = characters.next() {
        match character {
            '\n' => {
                source.push_str("<br>");
                line_start = true;
                continue;
            }
            ' ' if !line_start && !matches!(characters.peek(), Some(' ' | '\t')) => {
                source.push_str("&#32;");
            }
            ' ' | '\t' => {
                // CommonMark code spans preserve all-whitespace runs verbatim.
                source.push('`');
                source.push(character);
                while let Some(space) = characters.next_if(|next| matches!(next, ' ' | '\t')) {
                    source.push(space);
                }
                source.push('`');
            }
            character if character.is_ascii_punctuation() => {
                source.push('\\');
                source.push(character);
            }
            character => source.push(character),
        }
        line_start = false;
    }
    source
}

#[allow(clippy::too_many_arguments)]
fn plain(
    id: (u64, usize),
    text: &str,
    query: &str,
    active: Option<Range<usize>>,
    cache: &TextCache,
    action: ActionHandler,
    locale: Locale,
    cx: &mut App,
) -> AnyElement {
    markdown(
        id,
        &literal_source(text),
        true,
        query,
        active,
        cache,
        action,
        Vec::new(),
        locale,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn markdown(
    id: (u64, usize),
    text: &str,
    literal: bool,
    query: &str,
    active: Option<Range<usize>>,
    cache: &TextCache,
    action: ActionHandler,
    notes: Vec<Annotation>,
    locale: Locale,
    cx: &mut App,
) -> AnyElement {
    let mut cache = cache.borrow_mut();
    let entry = cache.entry(id).or_insert_with(|| CachedText {
        source: text.into(),
        state: cx.new(|cx| TextViewState::markdown(text, cx)),
        highlighted: Default::default(),
    });
    if entry.source != text {
        entry.source = text.to_owned();
        entry.state.update(cx, |state, cx| state.set_text(text, cx));
    }
    let parsed = entry.state.read(cx).rendered_text();
    let normal = cx.theme().warning.opacity(0.25);
    let selected = cx.theme().primary.opacity(0.4);
    let signature = Some((
        parsed.clone(),
        query.to_owned(),
        active.clone(),
        normal,
        selected,
    ));
    if entry.highlighted != signature {
        entry.highlighted = signature;
        let ranges = matches(parsed.as_str(), query)
            .into_iter()
            .map(|range| {
                let selected = active.as_ref() == Some(&range);
                (range, selected)
            })
            .collect::<Vec<_>>();
        let current = ranges
            .iter()
            .find(|(_, selected)| *selected)
            .map(|(range, _)| range.clone());
        entry.state.update(cx, |state, cx| {
            let _ = state.set_range_highlights(
                ranges.into_iter().map(|(range, active)| {
                    RangeHighlight::new(range, if active { selected } else { normal })
                }),
                cx,
            );
            if let Some(range) = current {
                let _ = state.reveal_range(range, cx);
            }
        });
    }
    let theme = cx.theme();
    let palette = crate::gpui_dev::palette(cx);
    let body_size = crate::gpui_dev::content_font_size(cx);
    let code_action = action.clone();
    let mut style = TextViewStyle::default();
    let inline_code_style = if literal {
        style = style.inline_code(HighlightStyle {
            background_color: Some(transparent_black()),
            ..Default::default()
        });
        StyleRefinement::default()
            .font_family(theme.font_family.clone())
            .text_size(body_size)
    } else {
        StyleRefinement::default()
            .text_size(theme.mono_font_size)
            .bg(crate::gpui_dev::color(palette.inline_code))
            .text_color(crate::gpui_dev::color(palette.inline_code_text))
            .rounded(px(4.))
            .px_1p5()
    };
    TextView::new(&entry.state)
        .style(
            style
                .paragraph_gap(rems(0.75))
                .heading_font_size(move |level, _| {
                    body_size
                        * match level {
                            1 => 1.43,
                            2 => 1.22,
                            3 => 1.08,
                            _ => 1.,
                        }
                })
                .code_block(
                    crate::gpui_dev::code_theme::block(cx)
                        .pt(px(36.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(theme.border),
                ),
        )
        .inline_code_style(inline_code_style)
        .blockquote_style(
            StyleRefinement::default()
                .border_l_2()
                .border_color(theme.border)
                .pl_3()
                .text_color(theme.muted_foreground),
        )
        .selectable(true)
        .image_source(|_| ImageSource::Custom(Arc::new(|_, _| None)))
        .on_link_click(move |url, _, window, cx| {
            if let Some(index) = url
                .strip_prefix("meerkat-annotation:")
                .and_then(|index| index.parse::<usize>().ok())
            {
                let note = index
                    .checked_sub(1)
                    .and_then(|index| notes.get(index))
                    .cloned();
                window.open_dialog(cx, move |dialog, _, cx| {
                    dialog
                        .title(annotation_title(index.saturating_sub(1), locale))
                        .child(match &note {
                            Some(note) => div()
                                .flex()
                                .flex_col()
                                .gap_3()
                                .child(
                                    div()
                                        .border_l_2()
                                        .border_color(cx.theme().border)
                                        .pl_3()
                                        .child(note.text.clone()),
                                )
                                .children(note.comment.iter().cloned()),
                            None => {
                                div().child(locale.text("Annotation unavailable", "批注不可用"))
                            }
                        })
                });
                return;
            }
            match links::classify(url) {
                links::Target::Web | links::Target::Mail => {
                    action(Action::OpenUrl(url.to_string()), window, cx)
                }
                links::Target::File(_) => action(
                    Action::PreviewFile {
                        target: url.to_string(),
                        base: None,
                    },
                    window,
                    cx,
                ),
                links::Target::Other => {}
            }
        })
        .code_block_actions(move |block, _, _| {
            let code = block.code();
            let open = code.clone();
            let language = block
                .lang()
                .map(|lang| lang.to_string())
                .unwrap_or_default();
            let action = code_action.clone();
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    Button::new("copy-code")
                        .xsmall()
                        .ghost()
                        .icon(IconName::Copy)
                        .label(locale.text("Copy", "复制"))
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(code.to_string()))
                        }),
                )
                .child(
                    Button::new("open-code")
                        .xsmall()
                        .ghost()
                        .icon(IconName::ExternalLink)
                        .label(locale.text("Open in editor", "在编辑器中打开"))
                        .on_click(move |_, window, cx| {
                            action(
                                Action::OpenInEditor {
                                    language: language.clone(),
                                    code: open.to_string(),
                                },
                                window,
                                cx,
                            )
                        }),
                )
        })
        .into_any_element()
}

pub(super) fn hidden(row: &Row, rows: &[Row]) -> bool {
    match &row.body {
        MessageBody::Questions { id, items } => {
            !items.is_empty()
                && items
                    .iter()
                    .enumerate()
                    .all(|(ix, question)| answer_for(id, ix, &question.title, rows).is_some())
        }
        MessageBody::Notice(MessageNotice::Output(output)) => output.is_empty(),
        _ => false,
    }
}

fn answer_for<'a>(id: &str, index: usize, question: &str, rows: &'a [Row]) -> Option<&'a Answer> {
    rows.iter()
        .filter_map(|row| match &row.body {
            MessageBody::Answers(answers) => Some(answers),
            _ => None,
        })
        .flatten()
        .find(|answer| match &answer.target {
            Some(target) => target.id == id && target.index == index as u64,
            None => answer.question.trim() == question.trim(),
        })
}

fn annotation_title(index: usize, locale: Locale) -> String {
    match locale {
        Locale::Chinese => format!("批注 {}", index + 1),
        Locale::English => format!("Annotation {}", index + 1),
    }
}

fn annotation_cards(
    id: u64,
    notes: &[Annotation],
    expanded: &Rc<RefCell<HashSet<(u64, usize)>>>,
    list: &TranscriptList,
    row: usize,
    locale: Locale,
    cx: &App,
) -> AnyElement {
    let key = (id, usize::MAX);
    let open = expanded.borrow().contains(&key);
    let state = expanded.clone();
    let list = list.clone();
    let title = match locale {
        Locale::Chinese => format!("{} 条批注", notes.len()),
        Locale::English => format!("{} annotations", notes.len()),
    };
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            Button::new("annotations")
                .small()
                .text()
                .label(title)
                .icon(if open {
                    gpui_kit::component::IconName::ChevronDown
                } else {
                    gpui_kit::component::IconName::ChevronRight
                })
                .on_click(move |_, window, _| {
                    toggle(&state, key);
                    list.remeasure_items(row..row + 1);
                    window.refresh();
                }),
        )
        .when(open, |column| {
            column.children(notes.iter().enumerate().map(|(index, note)| {
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .border_l_2()
                    .border_color(cx.theme().border)
                    .pl_3()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(annotation_title(index, locale)),
                    )
                    .child(note.text.clone())
                    .children(note.comment.iter().cloned())
            }))
        })
        .into_any_element()
}

fn toggle(expanded: &Rc<RefCell<HashSet<(u64, usize)>>>, key: (u64, usize)) {
    let mut expanded = expanded.borrow_mut();
    if !expanded.remove(&key) {
        expanded.insert(key);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn body(
    row: &Row,
    rows: &[Row],
    locale: Locale,
    query: &str,
    active: Option<Range<usize>>,
    expanded: &Rc<RefCell<HashSet<(u64, usize)>>>,
    list: &TranscriptList,
    row_ix: usize,
    cache: &TextCache,
    action: ActionHandler,
    _window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let mut column = div().w_full().flex().flex_col().gap_2().min_w_0();
    if !row.annotations.is_empty() {
        column = column.child(annotation_cards(
            row.id,
            &row.annotations,
            expanded,
            list,
            row_ix,
            locale,
            cx,
        ));
    }
    let palette = crate::gpui_dev::palette(cx);
    let mono = monospace_font();
    match &row.body {
        MessageBody::Questions { id, items } => {
            let answered = items
                .iter()
                .enumerate()
                .map(|(ix, question)| answer_for(id, ix, &question.title, rows))
                .collect::<Vec<_>>();
            if !items.is_empty() && answered.iter().all(Option::is_some) {
                return div().into_any_element();
            }
            column = column
                .p_3()
                .rounded(px(10.))
                .border_1()
                .border_color(cx.theme().border)
                .bg(crate::gpui_dev::color(palette.group))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(Icon::new(IconName::Info).size(px(13.)).flex_none())
                        .child(locale.text("Questions", "提问")),
                );
            for (index, question) in items.iter().enumerate() {
                column = column.child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(question.title.clone()),
                );
                for (option_ix, option) in question.options.iter().enumerate() {
                    let selected = answered[index].is_some_and(|answer| answer.answer == *option);
                    column = column.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_sm()
                            .when(selected, |line| line.text_color(cx.theme().primary))
                            .child(if selected {
                                Icon::new(IconName::Check)
                                    .size(px(13.))
                                    .flex_none()
                                    .into_any_element()
                            } else {
                                div()
                                    .w(px(16.))
                                    .flex_none()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!("{}.", option_ix + 1))
                                    .into_any_element()
                            })
                            .child(div().min_w_0().flex_1().child(option.clone())),
                    );
                }
            }
        }
        MessageBody::Answers(answers) => {
            let mut offset = 0;
            for (index, answer) in answers.iter().enumerate() {
                let text = literal_text(&answer.answer);
                if !answer.question.trim().is_empty() {
                    column = column.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(answer.question.clone()),
                    );
                }
                let picked = active
                    .clone()
                    .filter(|range| range.start >= offset && range.end <= offset + text.len())
                    .map(|range| range.start - offset..range.end - offset);
                column = column.child(plain(
                    (row.id, index),
                    &text,
                    query,
                    picked,
                    cache,
                    action.clone(),
                    locale,
                    cx,
                ));
                offset += text.len() + 2;
            }
        }
        MessageBody::Review(review) => {
            let tone = review_tone(review.status, cx);
            column = column
                .p_3()
                .rounded(px(10.))
                .border_1()
                .border_color(cx.theme().border)
                .bg(crate::gpui_dev::color(palette.group))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tone)
                        .child(Icon::new(IconName::Shield).size(px(14.)).flex_none())
                        .child(review_label(review, locale)),
                )
                .child(
                    div()
                        .px_2p5()
                        .py_1p5()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(crate::gpui_dev::color(palette.code_bg))
                        .font_family(mono)
                        .text_size(cx.theme().mono_font_size)
                        .child(review.action.clone()),
                )
                .children(review.rationale.iter().cloned().map(|rationale| {
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(rationale)
                }));
        }
        MessageBody::Notice(notice) => match notice {
            MessageNotice::Command { name, args } => {
                let text = format!("/{name} {args}").trim().to_owned();
                column = column.items_start().child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .max_w_full()
                        .px_2p5()
                        .py_1()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(crate::gpui_dev::color(palette.code_bg))
                        .text_size(cx.theme().mono_font_size)
                        .child(
                            Icon::new(IconName::SquareTerminal)
                                .size(px(13.))
                                .flex_none()
                                .text_color(cx.theme().muted_foreground),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .font_family(mono)
                                .text_color(cx.theme().foreground)
                                .child(text),
                        ),
                );
            }
            MessageNotice::Interrupted => {
                column = column.items_start().child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(Icon::new(IconName::CircleX).size(px(13.)).flex_none())
                        .child(locale.text("Interrupted", "已中断")),
                );
            }
            MessageNotice::Task(text) => {
                column = column.child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(crate::gpui_dev::color(palette.group))
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(text.clone()),
                );
            }
            MessageNotice::Output(text) => {
                column = column.child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(crate::gpui_dev::color(palette.code_bg))
                        .font_family(mono)
                        .text_size(cx.theme().mono_font_size)
                        .line_height(relative(1.45))
                        .text_color(cx.theme().muted_foreground)
                        .child(text.clone()),
                );
            }
            MessageNotice::Warning | MessageNotice::Unknown => {
                let warn = cx.theme().warning;
                column = column.child(
                    div()
                        .flex()
                        .items_start()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(warn.opacity(0.35))
                        .bg(warn.opacity(0.08))
                        .text_sm()
                        .text_color(warn)
                        .child(Icon::new(IconName::Info).size(px(14.)).mt_0p5().flex_none())
                        .child(div().min_w_0().flex_1().child(row.text.clone())),
                );
            }
            MessageNotice::Sessions(reports) => {
                for report in reports {
                    column = column.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .px_3()
                            .py_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(cx.theme().border)
                            .bg(crate::gpui_dev::color(palette.group))
                            .text_sm()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap_2()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(cx.theme().foreground)
                                            .child(report.title.clone()),
                                    )
                                    .when_some(report.branch.clone(), |head, branch| {
                                        head.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .font_family(mono)
                                                .text_size(cx.theme().mono_font_size)
                                                .text_color(cx.theme().muted_foreground)
                                                .child(
                                                    Icon::new(IconName::GitBranch)
                                                        .size(px(11.))
                                                        .flex_none(),
                                                )
                                                .child(branch),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(report.report.clone()),
                            ),
                    );
                }
            }
        },
        MessageBody::Plain if row.markdown => {
            let notes = rows[..row_ix]
                .iter()
                .rfind(|row| row.role == MessageRole::User)
                .map(|row| row.annotations.clone())
                .unwrap_or_default();
            column = column.child(markdown(
                (row.id, 0),
                &annotation_source(&row.text),
                false,
                query,
                active,
                cache,
                action,
                notes,
                locale,
                cx,
            ));
        }
        MessageBody::Plain => {
            let text = literal_text(&row.text);
            let parts = pasted::parts(&text);
            let mut offset = 0;
            for (index, part) in parts.iter().enumerate() {
                let (text, paste) = match part {
                    pasted::Part::Typed(text) => (*text, false),
                    pasted::Part::Pasted(text) => (*text, true),
                };
                let key = (row.id, index);
                let open = expanded.borrow().contains(&key);
                let long = text.lines().count() > crate::ui_support::markdown::TEXT_FOLD_AT;
                let picked = active
                    .clone()
                    .filter(|range| range.start >= offset && range.end <= offset + text.len())
                    .map(|range| range.start - offset..range.end - offset);
                let searching = picked.is_some();
                let shown = if paste && long && !open && !searching {
                    text.lines().next().unwrap_or("")
                } else {
                    crate::ui_support::markdown::folded_text(
                        text,
                        crate::ui_support::markdown::TEXT_FOLD_AT,
                        usize::MAX,
                        open || searching,
                    )
                    .shown
                };
                let mut part = div().flex().flex_col().gap_1().when(paste, |part| {
                    part.px_2p5()
                        .py_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(crate::gpui_dev::color(palette.code_bg))
                        .text_size(crate::gpui_dev::content_font_size(cx))
                });
                if paste {
                    let title = match locale {
                        Locale::Chinese => format!("粘贴的文本 · {} 行", text.lines().count()),
                        Locale::English => format!("Pasted text · {} lines", text.lines().count()),
                    };
                    part = part.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(Icon::new(IconName::FileText).size(px(12.)).flex_none())
                            .child(title),
                    );
                }
                part = part.child(plain(
                    (row.id, index),
                    shown,
                    query,
                    picked.filter(|range| range.end <= shown.len()),
                    cache,
                    action.clone(),
                    locale,
                    cx,
                ));
                if long {
                    let state = expanded.clone();
                    let list = list.clone();
                    part = part.child(
                        Button::new(("expand-message", index))
                            .xsmall()
                            .text()
                            .label(if open || searching {
                                locale.text("Show less", "收起")
                            } else {
                                locale.text("Show more", "展开")
                            })
                            .on_click(move |_, window, _| {
                                toggle(&state, key);
                                list.remeasure_items(row_ix..row_ix + 1);
                                window.refresh();
                            }),
                    );
                }
                column = column.child(part);
                offset += text.len() + 2;
            }
        }
    }
    column.into_any_element()
}

fn review_tone(status: meerkat_protocol::view::ReviewStatus, cx: &App) -> Hsla {
    use meerkat_protocol::view::ReviewStatus;
    match status {
        ReviewStatus::Approved => cx.theme().success,
        ReviewStatus::Denied => cx.theme().danger,
        ReviewStatus::Reviewing | ReviewStatus::TimedOut | ReviewStatus::Aborted => {
            cx.theme().warning
        }
        ReviewStatus::Unknown(_) => cx.theme().foreground,
    }
}

fn review_label(review: &meerkat_protocol::view::ReviewDetails, locale: Locale) -> String {
    use meerkat_protocol::view::{ReviewRisk, ReviewStatus};
    let status = match review.status {
        ReviewStatus::Reviewing => locale.text("Reviewing", "审核中"),
        ReviewStatus::Approved => locale.text("Approved", "已批准"),
        ReviewStatus::Denied => locale.text("Denied", "已拒绝"),
        ReviewStatus::TimedOut => locale.text("Review timed out", "审核超时"),
        ReviewStatus::Aborted => locale.text("Review aborted", "审核已中止"),
        ReviewStatus::Unknown(_) => locale.text("Review", "审核"),
    };
    let risk = match review.risk {
        ReviewRisk::Low => locale.text("Low risk", "低风险"),
        ReviewRisk::Medium => locale.text("Medium risk", "中风险"),
        ReviewRisk::High => locale.text("High risk", "高风险"),
        ReviewRisk::Critical => locale.text("Critical risk", "严重风险"),
        ReviewRisk::Unknown(_) => locale.text("Unknown risk", "未知风险"),
    };
    format!("{status} · {risk}")
}

pub(super) const ACTION_HOVER_GROUP: &str = "message-actions";

fn action_button(
    id: &'static str,
    icon: gpui_kit::assets::IconName,
    label: &'static str,
) -> Button {
    Button::new(id)
        .small()
        .ghost()
        .icon(icon)
        .tooltip(label)
        .accessibility_label(label)
        .opacity(0.)
        .group_hover(ACTION_HOVER_GROUP, |style| style.opacity(1.))
        .focus_visible(|style| style.opacity(1.))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn turn_duration(
    first_id: u64,
    duration_ms: Option<u64>,
    collapsible: bool,
    expanded: bool,
    toggles: &Rc<RefCell<HashMap<u64, bool>>>,
    list: &TranscriptList,
    range: Range<usize>,
    locale: Locale,
    cx: &App,
) -> AnyElement {
    let label = match duration_ms {
        Some(ms) => crate::ui_support::progress::turn_duration_words(ms, locale),
        None => locale.text("Process", "过程").to_owned(),
    };
    if !collapsible {
        return div()
            .id("turn-duration")
            .test_support()
            .flex()
            .items_center()
            .gap_1p5()
            .pb_1()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(Icon::new(IconName::Clock).size(px(12.)).flex_none())
            .child(label)
            .into_any_element();
    }
    let toggles = toggles.clone();
    let list = list.clone();
    let chevron = if expanded {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    let a11y_label = if expanded {
        format!("{label}, {}", locale.text("collapse process", "收起过程"))
    } else {
        format!("{label}, {}", locale.text("expand process", "展开过程"))
    };
    div()
        .flex()
        .items_center()
        .pb_1()
        .child(
            Button::new(("turn-duration", first_id))
                .xsmall()
                .text()
                .text_color(cx.theme().muted_foreground)
                .accessibility_label(a11y_label)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .when(duration_ms.is_some(), |row| {
                            row.child(Icon::new(IconName::Clock).size(px(12.)).flex_none())
                        })
                        .child(label)
                        .child(Icon::new(chevron).size(px(12.)).flex_none()),
                )
                .on_click(move |_, window, _| {
                    toggles.borrow_mut().insert(first_id, !expanded);
                    list.pause_following_tail();
                    list.remeasure_items(range.clone());
                    window.refresh();
                }),
        )
        .into_any_element()
}

pub(super) fn turn_files_card(
    first_id: u64,
    files: &[meerkat_protocol::view::FileChange],
    cwd: &str,
    locale: Locale,
    action: ActionHandler,
    cx: &App,
) -> AnyElement {
    use meerkat_protocol::view::{ActivityKind, ActivityStep, FileChangeKind};
    let palette = crate::gpui_dev::palette(cx);
    let mono = monospace_font();
    let total_added: u64 = files.iter().map(|file| file.added).sum();
    let total_removed: u64 = files.iter().map(|file| file.removed).sum();
    let mut unique_paths: Vec<&str> = Vec::new();
    for file in files {
        if !unique_paths.contains(&file.path.as_str()) {
            unique_paths.push(&file.path);
        }
    }
    let title = if unique_paths.len() == 1 {
        let file = &files[0];
        let shown = crate::ui_support::progress::shown_path(&file.path, cwd);
        let name = shown.rsplit(['/', '\\']).next().unwrap_or(&shown);
        let verb = match file.change {
            FileChangeKind::Create => locale.text("Created", "已创建"),
            FileChangeKind::Delete => locale.text("Deleted", "已删除"),
            FileChangeKind::Edit | FileChangeKind::Unknown(_) => locale.text("Edited", "已编辑"),
        };
        format!("{verb} {name}")
    } else {
        let steps: Vec<_> = files
            .iter()
            .cloned()
            .map(|file| ActivityStep {
                summary: String::new(),
                kind: ActivityKind::File(file),
            })
            .collect();
        crate::ui_support::activity::summary(&steps, locale)
    };
    let files_to_show = files.to_vec();
    div()
        .id(("turn-files-card", first_id))
        .test_support()
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .gap_2p5()
        .px_3()
        .py_2()
        .rounded(px(10.))
        .border_1()
        .border_color(cx.theme().border)
        .bg(crate::gpui_dev::color(palette.group))
        .child(
            div()
                .size(px(26.))
                .flex_none()
                .rounded(px(6.))
                .border_1()
                .border_color(cx.theme().border)
                .bg(crate::gpui_dev::color(palette.code_header))
                .flex()
                .items_center()
                .justify_center()
                .text_color(cx.theme().muted_foreground)
                .child(Icon::new(IconName::Diff).size(px(14.))),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().foreground)
                        .truncate()
                        .child(title),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .font_family(mono)
                        .text_size(cx.theme().mono_font_size)
                        .child(
                            div()
                                .text_color(crate::gpui_dev::color(palette.code_added))
                                .child(format!("+{total_added}")),
                        )
                        .child(
                            div()
                                .text_color(crate::gpui_dev::color(palette.code_removed))
                                .child(format!("−{total_removed}")),
                        ),
                ),
        )
        .child(
            Button::new(("turn-files-open", first_id))
                .small()
                .outline()
                .label(locale.text("View changes", "查看变更"))
                .on_click(move |_, window, cx| {
                    action(Action::ShowFiles(files_to_show.clone()), window, cx)
                }),
        )
        .into_any_element()
}

pub(super) fn actions(
    row: &Row,
    usage: Option<&TurnUsage>,
    can_fork: bool,
    locale: Locale,
    action: ActionHandler,
    cx: &App,
) -> AnyElement {
    let text = pasted::plain(&row.text).unwrap_or_else(|| row.text.to_string());
    let tokens = usage.and_then(|usage| usage.tokens);
    div()
        .flex()
        .items_center()
        .gap_1()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(
            action_button(
                "copy-message",
                gpui_kit::assets::IconName::Copy,
                locale.text("Copy message", "复制消息"),
            )
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
            }),
        )
        .when_some(row.fork_id.clone().filter(|_| can_fork), |line, fork| {
            line.child(
                action_button(
                    "fork-message",
                    gpui_kit::assets::IconName::GitFork,
                    locale.text("Fork from here", "从这里 Fork"),
                )
                .on_click(move |_, window, cx| {
                    action(Action::ForkThrough(fork.clone()), window, cx)
                }),
            )
        })
        .when_some(tokens, |line, tokens| {
            let label = crate::ui_support::progress::turn_token_words(tokens);
            let detail = crate::ui_support::progress::turn_detail(tokens, locale);
            line.child(
                Button::new("turn-usage")
                    .xsmall()
                    .text()
                    .text_color(cx.theme().muted_foreground)
                    .label(label)
                    .tooltip(detail)
                    .opacity(0.)
                    .group_hover(ACTION_HOVER_GROUP, |style| style.opacity(1.))
                    .focus_visible(|style| style.opacity(1.)),
            )
        })
        .into_any_element()
}

/// Turn annotation directives into local links, leaving code examples untouched.
fn annotation_source(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut fence: Option<(char, usize)> = None;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        let marker = trimmed.chars().next().filter(|c| *c == '`' || *c == '~');
        let run = marker.map_or(0, |marker| {
            trimmed.chars().take_while(|c| *c == marker).count()
        });
        if run >= 3 {
            if let Some((kind, len)) = fence {
                if marker == Some(kind) && run >= len {
                    fence = None;
                }
            } else {
                fence = marker.map(|kind| (kind, run));
            }
            out.push_str(line);
            continue;
        }
        if fence.is_some() {
            out.push_str(line);
            continue;
        }
        let mut code = 0;
        let mut at = 0;
        while at < line.len() {
            if line[at..].starts_with('`') {
                let run = line[at..].bytes().take_while(|b| *b == b'`').count();
                if code == run {
                    code = 0;
                } else if code == 0 {
                    code = run;
                }
                out.push_str(&line[at..at + run]);
                at += run;
                continue;
            }
            if code == 0
                && line[at..].starts_with(":codex-annotation{")
                && let Some(end) = line[at..].find('}')
            {
                let directive = &line[at..at + end + 1];
                let inner = directive
                    .trim_start_matches(":codex-annotation{")
                    .trim_end_matches('}')
                    .trim();
                if let Some(index) = inner
                    .strip_prefix("index=")
                    .map(|index| index.trim_matches(['\"', '\'']))
                    .and_then(|index| index.parse::<u32>().ok())
                    .filter(|index| *index > 0)
                {
                    out.push_str(&format!("[#{index}](meerkat-annotation:{index})"));
                    at += end + 1;
                    continue;
                }
            }
            let c = line[at..].chars().next().unwrap();
            out.push(c);
            at += c.len_utf8();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(body: MessageBody, text: &str) -> Row {
        Row {
            id: 3,
            role: MessageRole::User,
            text: text.to_owned().into(),
            markdown: false,
            images: vec![],
            body,
            annotations: vec![],
            fork_id: None,
            duration_ms: None,
        }
    }
    #[::core::prelude::v1::test]
    fn answers_search_only_the_answers_not_question_captions() {
        let row = row(
            MessageBody::Answers(vec![
                Answer {
                    target: None,
                    question: "needle question".into(),
                    answer: "first needle".into(),
                },
                Answer {
                    target: None,
                    question: String::new(),
                    answer: "second needle".into(),
                },
            ]),
            "wire response",
        );
        assert_eq!(searchable(&row), "first needle\n\nsecond needle");
        assert_eq!(matches(&searchable(&row), "needle"), vec![6..12, 21..27]);
    }
    #[::core::prelude::v1::test]
    fn crlf_search_offsets_match_literal_rendering_for_plain_and_answers() {
        let plain = row(MessageBody::Plain, "first\r\nneedle");
        let answer = row(
            MessageBody::Answers(vec![Answer {
                target: None,
                question: "question".into(),
                answer: "first\r\nneedle".into(),
            }]),
            "",
        );
        for row in [plain, answer] {
            assert_eq!(searchable(&row), "first\nneedle");
            assert_eq!(matches(&searchable(&row), "needle"), vec![6..12]);
            assert_eq!(
                rendered_markdown(&literal_source("first\r\nneedle")),
                "first\nneedle\n"
            );
        }
    }

    #[::core::prelude::v1::test]
    fn literal_text_keeps_indentation_newlines_and_markup_as_plain_text() {
        let text = "    indent\n\t# [a](file.rs) & 中文\n\nlast  two";
        assert_eq!(
            rendered_markdown(&literal_source(text)),
            format!("{text}\n")
        );
    }

    #[::core::prelude::v1::test]
    fn markdown_search_uses_visible_labels_code_and_table_cells() {
        let mut row = row(
            MessageBody::Plain,
            "**hello** [world](https://hidden.example)\n\n```rust\nlet needle = 1;\n```\n\n| A | B |\n| - | - |\n| needle | yes |\n",
        );
        row.markdown = true;
        let text = searchable(&row);
        assert_eq!(matches(&text, "hello world").len(), 1);
        assert_eq!(matches(&text, "needle").len(), 2);
        assert!(matches(&text, "hidden.example").is_empty());
        assert!(matches(&text, "**").is_empty());
    }

    #[::core::prelude::v1::test]
    fn unicode_ranges_are_source_boundaries_and_each_occurrence_counts() {
        let text = "会话 İ 会话 i";
        assert_eq!(matches(text, "会话"), vec![0..6, 10..16]);
        assert_eq!(matches(text, "i"), vec![7..9, 17..18]);
        for range in matches(text, "会话") {
            assert_eq!(&text[range], "会话");
        }
    }
    #[::core::prelude::v1::test]
    fn answered_questions_match_ids_before_titles() {
        let rows = vec![row(
            MessageBody::Answers(vec![Answer {
                target: Some(meerkat_protocol::view::QuestionTarget {
                    id: "q".into(),
                    index: 1,
                }),
                question: "Same title".into(),
                answer: "chosen".into(),
            }]),
            "",
        )];
        assert!(answer_for("other", 1, "Same title", &rows).is_none());
        assert!(answer_for("q", 0, "Same title", &rows).is_none());
        assert_eq!(
            answer_for("q", 1, "Same title", &rows).unwrap().answer,
            "chosen"
        );
    }
    #[::core::prelude::v1::test]
    fn completed_questions_leave_no_empty_card_but_partial_questions_remain() {
        let question = row(
            MessageBody::Questions {
                id: "q".into(),
                items: vec![meerkat_protocol::view::Question {
                    title: "Which?".into(),
                    options: vec!["A".into()],
                }],
            },
            "",
        );
        assert!(!hidden(&question, &[]));
        let answer = row(
            MessageBody::Answers(vec![Answer {
                target: Some(meerkat_protocol::view::QuestionTarget {
                    id: "q".into(),
                    index: 0,
                }),
                question: "Which?".into(),
                answer: "A".into(),
            }]),
            "",
        );
        assert!(hidden(&question, &[answer]));
    }

    #[::core::prelude::v1::test]
    fn annotation_links_leave_code_examples_intact() {
        let directive = ":codex-annotation{index=\"2\"}";
        let text = format!("Answer {directive}\n`{directive}`\n```text\n{directive}\n```\n");
        assert_eq!(
            annotation_source(&text),
            format!(
                "Answer [#2](meerkat-annotation:2)\n`{directive}`\n```text\n{directive}\n```\n"
            )
        );
    }
    #[::core::prelude::v1::test]
    fn pasted_text_search_excludes_storage_tags() {
        let row = row(
            MessageBody::Plain,
            "before\n<pasted_content id=\"x\">\nline one\nline two\n</pasted_content>\nafter",
        );
        assert_eq!(searchable(&row), "before\n\nline one\nline two\n\nafter");
    }
}

#[cfg(test)]
mod integration_tests {
    use super::{
        Action, Locale, MessageBody, MessageRole, MessageView, Transcript, rendered_markdown,
    };
    use gpui_kit::{
        AppContext, Context, IntoElement, ParentElement, Render, Styled, TestAppContext, Window,
        div, px, size, test::TestWindowExt,
    };
    use std::sync::{Arc, Mutex};

    // Fractional rem lengths are snapped to the display's physical pixel grid.
    fn assert_layout_length(actual: gpui_kit::Pixels, expected: gpui_kit::Pixels, window: &Window) {
        assert!(
            (actual - expected).abs() <= px(1.) / window.scale_factor(),
            "{actual:?} vs {expected:?}"
        );
    }

    struct MessagePane {
        transcript: Transcript,
        events: Arc<Mutex<Vec<String>>>,
        can_fork: bool,
    }

    impl Render for MessagePane {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let events = self.events.clone();
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(self.transcript.element(
                    None,
                    cx,
                    self.can_fork,
                    Arc::new(move |action, _, _| {
                        if let Action::ForkThrough(id) = action {
                            events.lock().unwrap().push(id);
                        }
                    }),
                    |_, _| div().into_any_element(),
                ))
        }
    }

    #[gpui_kit::test]
    fn steered_turn_shows_one_duration_header_and_keeps_steered_user_message_visible(
        cx: &mut TestAppContext,
    ) {
        use meerkat_protocol::view::{ActivityKind, ActivityStep, CommandActivity};
        use std::rc::Rc;

        cx.update(crate::gpui_dev::init_test_theme);
        let msg = |role, text: &str, duration_ms| MessageView {
            role,
            text: text.into(),
            images: vec![],
            annotations: vec![],
            fork_id: None,
            turn_start: false,
            turn_end: false,
            duration_ms,
            body: MessageBody::Plain,
        };
        let prompt = msg(MessageRole::User, "没有显示啊", None);
        let before_steer = msg(MessageRole::Assistant, "先排查当前版本。", None);
        let steered_user = msg(MessageRole::User, "这是菜单截图", None);
        // Host mirrors the turn's duration_ms onto the final reply as well as TurnUsage.
        let final_reply = msg(
            MessageRole::Assistant,
            "上一轮漏改了 Agent 菜单。",
            Some(154_000),
        );
        let (handle, _pane) =
            crate::gpui_test::open_window(cx, Some(size(px(800.), px(600.))), |_, cx| {
                cx.new(|_| {
                    let mut transcript = Transcript::new();
                    transcript.turns = vec![meerkat_protocol::view::TurnUsage {
                        after: 5,
                        native_turn_id: None,
                        duration_ms: Some(154_000),
                        tokens: None,
                    }];
                    transcript.activities = Rc::new(vec![(
                        3,
                        Arc::new(ActivityStep {
                            summary: "Ran command".into(),
                            kind: ActivityKind::Command(CommandActivity {
                                command: "git log -n 1".into(),
                                description: None,
                                failed: false,
                            }),
                        }),
                    )]);
                    transcript.update_messages(
                        [
                            (1, &prompt),
                            (2, &before_steer),
                            (3, &steered_user),
                            (4, &final_reply),
                        ]
                        .into_iter(),
                        Locale::Chinese,
                    );
                    MessagePane {
                        transcript,
                        events: Arc::default(),
                        can_fork: false,
                    }
                })
            });
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            // Only ONE duration header exists (at id 2), never duplicated at id 4.
            let toggle = window.find(("turn-duration", 2u64)).bounds();
            assert!(window.try_find(("turn-duration", 4u64)).is_none());
            // Pre-steer assistant message and its command activity are folded.
            assert!(window.try_find(("message-content", 2u64)).is_none());
            assert!(window.try_find("toggle").is_none());
            // Steered user message and final reply stay visible below the single toggle.
            let steered = window.find(("message-content", 3u64)).bounds();
            let reply = window.find(("message-content", 4u64)).bounds();
            assert!(toggle.bottom() < steered.top());
            assert!(steered.bottom() < reply.top());

            // Expanding reveals the pre-steer assistant reply and command activity tightly spaced.
            window.click(("turn-duration", 2u64), cx);
            window.render_frame(cx);
            let pre_steer = window.find(("message-content", 2u64)).bounds();
            let activity = window.find("toggle").bounds();
            assert!(window.try_find(("turn-duration", 4u64)).is_none());
            // Intermediate process reply has no reserved 24px hover-action bar, so the gap to its activity stays tight.
            assert_layout_length(
                activity.top() - pre_steer.bottom(),
                window.rem_size() * 0.625,
                window,
            );
            assert_eq!(window.find_all("copy-message").len(), 1);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn turn_duration_toggle_folds_intermediate_replies_and_find_reveals_them(
        cx: &mut TestAppContext,
    ) {
        use meerkat_protocol::view::{ActivityKind, ActivityStep, FileChange, FileChangeKind};
        use std::rc::Rc;

        cx.update(crate::gpui_dev::init_test_theme);
        let msg = |role, text: &str| MessageView {
            role,
            text: text.into(),
            images: vec![],
            annotations: vec![],
            fork_id: None,
            turn_start: false,
            turn_end: false,
            duration_ms: None,
            body: MessageBody::Plain,
        };
        let user = msg(MessageRole::User, "Add provider icons");
        let step1 = msg(MessageRole::Assistant, "Checking composer_bar.rs first.");
        let final_reply = msg(MessageRole::Assistant, "Added provider icons.");
        let (handle, pane) =
            crate::gpui_test::open_window(cx, Some(size(px(800.), px(600.))), |_, cx| {
                cx.new(|_| {
                    let mut transcript = Transcript::new();
                    transcript.turns = vec![meerkat_protocol::view::TurnUsage {
                        after: 4,
                        native_turn_id: None,
                        duration_ms: Some(161_000),
                        tokens: None,
                    }];
                    transcript.activities = Rc::new(vec![(
                        3,
                        Arc::new(ActivityStep {
                            summary: "Edited composer_bar.rs".into(),
                            kind: ActivityKind::File(FileChange {
                                path: "desktop/src/gpui_dev/composer_bar.rs".into(),
                                from: None,
                                change: FileChangeKind::Edit,
                                added: 1,
                                removed: 0,
                                hunks: vec![],
                                truncated: false,
                            }),
                        }),
                    )]);
                    transcript.update_messages(
                        [(1, &user), (2, &step1), (3, &final_reply)].into_iter(),
                        Locale::Chinese,
                    );
                    MessagePane {
                        transcript,
                        events: Arc::default(),
                        can_fork: false,
                    }
                })
            });
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            // Default collapsed: intermediate reply hidden, toggle and file card shown around final reply.
            assert!(window.try_find(("message-content", 2u64)).is_none());
            let toggle = window.find(("turn-duration", 2u64)).bounds();
            let final_box = window.find(("message-content", 3u64)).bounds();
            let files_card = window.find(("turn-files-card", 2u64)).bounds();
            assert!(toggle.bottom() < final_box.top());
            assert!(files_card.top() > final_box.bottom());

            // Click toggle to expand intermediate process replies.
            window.click(("turn-duration", 2u64), cx);
            window.render_frame(cx);
            let step_box = window.find(("message-content", 2u64)).bounds();
            let expanded_toggle = window.find(("turn-duration", 2u64)).bounds();
            assert!(expanded_toggle.bottom() < step_box.top());
            assert!(window.try_find(("turn-files-card", 2u64)).is_none());

            // Click toggle again to collapse back.
            window.click(("turn-duration", 2u64), cx);
            window.render_frame(cx);
            assert!(window.try_find(("message-content", 2u64)).is_none());
            assert!(window.try_find(("turn-files-card", 2u64)).is_some());
        })
        .unwrap();

        // Finding text inside a folded process message reveals it automatically.
        pane.update(cx, |pane, cx| {
            assert_eq!(pane.transcript.find("composer_bar.rs", Some(0), true), 1);
            cx.notify();
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(("message-content", 2u64)).is_some());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn expanded_commands_scroll_with_the_transcript(cx: &mut TestAppContext) {
        use gpui_kit::{InputEvent, ScrollDelta, ScrollEvent, point};
        use meerkat_protocol::view::{ActivityKind, ActivityStep, CommandActivity};
        use std::rc::Rc;

        cx.update(crate::gpui_dev::init_test_theme);
        let message = MessageView {
            role: MessageRole::Assistant,
            text: "Done".into(),
            images: vec![],
            annotations: vec![],
            fork_id: None,
            turn_start: false,
            turn_end: false,
            duration_ms: None,
            body: MessageBody::Plain,
        };
        let (handle, pane) =
            crate::gpui_test::open_window(cx, Some(size(px(800.), px(600.))), |_, cx| {
                cx.new(|_| {
                    let mut transcript = Transcript::new();
                    transcript.update_messages([(42, &message)].into_iter(), Locale::English);
                    transcript.activities = Rc::new(
                        (0..2)
                            .map(|index| {
                                (
                                    42,
                                    Arc::new(ActivityStep {
                                        summary: format!("Command {index}"),
                                        kind: ActivityKind::Command(CommandActivity {
                                            command: if index == 0 {
                                                "echo hello".into()
                                            } else {
                                                "  echo hello\n".repeat(80)
                                            },
                                            description: None,
                                            failed: index == 0,
                                        }),
                                    }),
                                )
                            })
                            .collect(),
                    );
                    MessagePane {
                        transcript,
                        events: Arc::default(),
                        can_fork: false,
                    }
                })
            });

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let list = pane.read(cx).transcript.list.clone();
            let toggle = window.find("toggle").bounds();
            let message = window.find(("message-content", 42u64)).bounds();
            assert_eq!(toggle.left(), message.left());
            assert_layout_length(
                message.top() - toggle.bottom(),
                window.rem_size() * 0.5,
                window,
            );
            window.click("toggle", cx);
            assert_eq!(window.find("toggle").bounds().top(), toggle.top());
            let card = window.find(("activity-command-card", 0usize)).bounds();
            let header = window.find(("activity-command-header", 0usize)).bounds();
            assert_layout_length(
                card.top() - toggle.bottom(),
                window.rem_size() * 0.5,
                window,
            );
            assert!(card.left() > toggle.left());
            assert!(header.top() >= card.top() && header.bottom() < card.bottom());
            assert!(
                window
                    .try_find(("activity-command-footer", 0usize))
                    .is_none()
            );
            window.click(("copy-command", 0usize), cx);
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                Some("echo hello")
            );

            let position = point(toggle.left() + px(40.), toggle.bottom() + px(60.));
            let mut scroll = |delta| {
                window.dispatch_event(
                    ScrollEvent {
                        position,
                        delta: ScrollDelta::Pixels(point(px(0.), delta)),
                        ..Default::default()
                    }
                    .to_platform_input(),
                    cx,
                );
                window.render_frame(cx);
            };
            let max_offset = list.max_offset_for_scrollbar().y;
            assert!(max_offset > px(240.));
            for step in 1..=3 {
                scroll(px(-80.));
                assert_eq!(
                    list.scroll_px_offset_for_scrollbar().y,
                    px(-80. * step as f32)
                );
            }
            scroll(-max_offset);
            assert_eq!(list.scroll_px_offset_for_scrollbar().y, -max_offset);
            scroll(px(80.));
            assert_eq!(
                list.scroll_px_offset_for_scrollbar().y,
                -max_offset + px(80.)
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn switching_long_transcripts_settles_without_continuous_redraw(cx: &mut TestAppContext) {
        use gpui_kit::base::ScrollbarHandle as _;
        cx.update(|cx| {
            crate::gpui_dev::init_test_theme(cx);
            cx.set_reduce_motion(true);
        });
        let messages: Vec<_> = (0..10_000)
            .map(|index| {
                crate::state::fixtures::said(
                    if index % 2 == 0 {
                        MessageRole::User
                    } else {
                        MessageRole::Assistant
                    },
                    format!("Message {index}\n\nA paragraph with **formatted text**."),
                )
            })
            .collect();
        let make_transcript = || {
            let mut transcript = Transcript::new();
            transcript.update_messages(
                messages.iter().enumerate().map(|(i, m)| (i as u64, m)),
                Locale::English,
            );
            transcript
        };
        let mut standby = make_transcript();
        let (handle, pane) =
            crate::gpui_test::open_window(cx, Some(size(px(1200.), px(700.))), |_, cx| {
                cx.new(|_| MessagePane {
                    transcript: make_transcript(),
                    events: Default::default(),
                    can_fork: false,
                })
            });
        let mut displayed_heights = [None, None];
        for turn in 0..12 {
            cx.update_window(handle, |_, window, cx| {
                pane.update(cx, |pane, cx| {
                    std::mem::swap(&mut pane.transcript, &mut standby);
                    pane.transcript.list.scroll_to(gpui_kit::ListOffset {
                        item_ix: if turn % 3 == 0 {
                            0
                        } else if turn % 3 == 1 {
                            5000
                        } else {
                            9999
                        },
                        offset_in_item: px(0.),
                    });
                    cx.notify();
                });
                let mut settled = false;
                for _ in 0..8 {
                    window.render_frame(cx);
                    if window.simulate_next_frame(cx) == 0 {
                        settled = true;
                        break;
                    }
                }
                assert!(settled, "switch {turn} kept requesting frames");
                let list = &pane.read(cx).transcript.list;
                let height = list.content_size().height;
                assert_eq!(*displayed_heights[turn % 2].get_or_insert(height), height);
                if turn == 11 {
                    let range = height - list.viewport_bounds().size.height;
                    list.start_drag();
                    list.set_offset(gpui_kit::point(px(0.), -range / 2.));
                    assert!((list.offset().y + range / 2.).abs() < px(1.));
                    list.set_offset(gpui_kit::point(px(0.), -range));
                    assert!(list.is_following_tail());
                    list.end_drag();
                }
                assert!(
                    window.find_all("message-content").len() < 100,
                    "offscreen messages were laid out"
                );
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn search_document_matches_native_rendered_text_for_nested_markdown(cx: &mut TestAppContext) {
        use gpui_kit::component::text::TextViewState;
        cx.update(crate::gpui_dev::init_test_theme);
        for source in [
            "> quote **words**\n>\n> - first\n> - second",
            "| A | B |\n| - | - |\n| one | two |",
            "```rust\nlet value = 1;\n```\n\n# Heading\n\nnext &amp; more",
        ] {
            let state = cx.update(|cx| cx.new(|cx| TextViewState::markdown(source, cx)));
            cx.run_until_parked();
            state.read_with(cx, |state, _| {
                assert_eq!(rendered_markdown(source), state.rendered_text().as_str())
            });
        }
    }

    #[gpui_kit::test]
    fn attachment_thumbnails_and_scrollable_previews_respect_image_size(cx: &mut TestAppContext) {
        use gpui_kit::{InputEvent, MouseMoveEvent, ScrollDelta, ScrollEvent, point};

        cx.update(|cx| {
            crate::gpui_dev::init_test_theme(cx);
            cx.set_reduce_motion(true);
        });
        let message = MessageView {
            role: MessageRole::User,
            text: "Inspect this image".into(),
            images: ["image-a", "image-tall"]
                .into_iter()
                .map(|id| meerkat_protocol::view::ImageReference {
                    id: id.into(),
                    metadata: None,
                })
                .collect(),
            annotations: vec![],
            fork_id: None,
            turn_start: false,
            turn_end: false,
            duration_ms: None,
            body: MessageBody::Plain,
        };
        let mut tall = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(900, 1800)
            .write_to(&mut tall, image::ImageFormat::Png)
            .unwrap();
        let (handle, _pane) =
            crate::gpui_test::open_window(cx, Some(size(px(800.), px(600.))), |_, cx| {
                cx.new(|_| {
                    let mut transcript = Transcript::new();
                    transcript.update_messages([(42, &message)].into_iter(), Locale::English);
                    transcript.attachments = std::rc::Rc::new(std::collections::HashMap::from([
                        (
                            "image-a".into(),
                            crate::gpui_dev::transcript::Attachment {
                                image: Arc::new(gpui_kit::Image::from_bytes(
                                    gpui_kit::ImageFormat::Png,
                                    include_bytes!(concat!(
                                        env!("CARGO_MANIFEST_DIR"),
                                        "/assets/agents/codex.png"
                                    ))
                                    .to_vec(),
                                )),
                                size: size(px(128.), px(128.)),
                            },
                        ),
                        (
                            "image-tall".into(),
                            crate::gpui_dev::transcript::Attachment {
                                image: Arc::new(gpui_kit::Image::from_bytes(
                                    gpui_kit::ImageFormat::Png,
                                    tall.into_inner(),
                                )),
                                size: size(px(900.), px(1800.)),
                            },
                        ),
                    ]));
                    MessagePane {
                        transcript,
                        events: Default::default(),
                        can_fork: false,
                    }
                })
            });
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let small = window.find("open-image/image-a").bounds();
            let tall = window.find("open-image/image-tall").bounds();
            let bubble = window.find(("message-content", 42u64)).bounds();
            assert_eq!(small.size, size(px(128.), px(128.)));
            assert_layout_length(tall.size.width, window.rem_size() * 8., window);
            assert_layout_length(tall.size.height, window.rem_size() * 16., window);
            assert!(small.bottom() <= tall.top() && tall.bottom() < bubble.bottom());
            assert_layout_length(
                small.right(),
                bubble.right() - window.rem_size() * 0.75,
                window,
            );
            assert_eq!(tall.right(), small.right());
            window.click("open-image/image-a", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let bounds = window.find("image-viewer").bounds();
            assert!(bounds.size.width < px(384.));
            assert!(bounds.bottom() <= window.viewport_size().height);
            let image = window.find("image-viewer-image").bounds();
            assert_eq!(image.size, size(px(128.), px(128.)));
            assert!(image.bottom() <= bounds.bottom());
            assert!(
                image.right() <= bounds.right(),
                "image={image:?}, container={bounds:?}"
            );
            assert!(image.size.height <= bounds.size.height);
            window.press("escape", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("image-viewer").is_none());
            window.click("open-image/image-tall", cx);
            window.render_frame(cx);
            let view = window.find("image-viewer").bounds();
            let fitted = window.find("image-viewer-image").bounds();
            assert!(fitted.size.width <= view.size.width);
            assert!(fitted.size.height > view.size.height);
            let scroll = |window: &mut Window, cx: &mut gpui_kit::App, delta| {
                window.dispatch_event(
                    ScrollEvent {
                        position: view.center(),
                        delta: ScrollDelta::Pixels(delta),
                        ..Default::default()
                    }
                    .to_platform_input(),
                    cx,
                );
                window.render_frame(cx);
            };
            scroll(window, cx, point(px(0.), px(-100.)));
            assert!(window.find("image-viewer-image").bounds().top() < fitted.top());

            window.click("image-viewer-scale", cx);
            window.render_frame(cx);
            let original = window.find("image-viewer-image").bounds();
            assert_eq!(original.size, size(px(900.), px(1800.)));
            scroll(window, cx, point(px(-100.), px(0.)));
            assert!(window.find("image-viewer-image").bounds().left() < original.left());

            window.click("image-viewer-scale", cx);
        })
        .unwrap();
        cx.simulate_window_resize(handle, size(px(380.), px(420.)));
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let narrow_view = window.find("image-viewer").bounds();
            let narrow_image = window.find("image-viewer-image").bounds();
            assert!(narrow_view.size.width < px(380.));
            assert!(narrow_view.right() <= window.viewport_size().width);
            assert!(narrow_image.right() <= narrow_view.right());
            assert_eq!(narrow_image.size.height / narrow_image.size.width, 2.);
            let target = window.find("image-viewer-close");
            assert!(!target.visible());
            let close = target.bounds();
            assert!(close.top() >= narrow_view.top() && close.bottom() < narrow_view.center().y);
            assert!(close.left() > narrow_view.center().x && close.right() <= narrow_view.right());
            window.dispatch_event(
                MouseMoveEvent {
                    position: close.center(),
                    pressed_button: None,
                    modifiers: Default::default(),
                }
                .to_platform_input(),
                cx,
            );
            window.render_frame(cx);
            assert!(window.find("image-viewer-close").visible());
            window.click("image-viewer-close", cx);
            window.render_frame(cx);
            assert!(window.try_find("image-viewer").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn rendered_message_copy_and_fork_preserve_message_identity(cx: &mut TestAppContext) {
        use gpui_kit::{AssetSource, InputEvent, MouseMoveEvent, assets::IconName, point};

        for icon in [IconName::Copy, IconName::GitFork] {
            let path = icon.path();
            assert!(
                crate::gpui_dev::WorkspaceAssets
                    .load(&path)
                    .unwrap()
                    .is_some(),
                "missing bundled icon: {path}"
            );
        }

        cx.update(crate::gpui_dev::init_test_theme);
        let events = Arc::new(Mutex::new(Vec::new()));
        let message = MessageView {
            role: MessageRole::Assistant,
            text: "**needle** and needle 中文".into(),
            images: vec![],
            annotations: vec![],
            fork_id: Some("turn-a".into()),
            turn_start: false,
            turn_end: true,
            duration_ms: Some(1000),
            body: MessageBody::Plain,
        };
        let observed = events.clone();
        let (handle, pane) =
            crate::gpui_test::open_window(cx, Some(size(px(800.), px(600.))), |_, cx| {
                cx.new(|_| {
                    let mut transcript = Transcript::new();
                    transcript.turns = vec![meerkat_protocol::view::TurnUsage {
                        after: 43,
                        native_turn_id: None,
                        duration_ms: Some(1000),
                        tokens: Some(meerkat_protocol::view::TokenUsage {
                            input: 1200,
                            cache_read: 0,
                            cache_write: 0,
                            output: 300,
                            reasoning: 0,
                        }),
                    }];
                    transcript.update_messages([(42, &message)].into_iter(), Locale::English);
                    assert_eq!(transcript.find("needle", Some(1), true), 2);
                    MessagePane {
                        transcript,
                        events: observed,
                        can_fork: true,
                    }
                })
            });
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let duration = window.find("turn-duration");
            assert!(duration.visible());
            let content = window.find(("message-content", 42u64)).bounds();
            assert!(duration.bounds().bottom() < content.top());
            assert!(!window.find("copy-message").visible());
            assert!(!window.find("fork-message").visible());
            assert!(!window.find("turn-usage").visible());
            let hidden_copy = window.find("copy-message").bounds();
            assert_eq!(
                hidden_copy.top(),
                window.find("fork-message").bounds().top()
            );
            let hidden_usage = window.find("turn-usage").bounds();
            assert!(hidden_usage.left() > window.find("fork-message").bounds().right());
            assert!(
                hidden_usage.top() >= hidden_copy.top()
                    && hidden_usage.bottom() <= hidden_copy.bottom()
            );
            window.hover(("message-content", 42u64), cx);
            let copy = window.find("copy-message");
            assert!(copy.visible());
            assert_eq!(copy.bounds(), hidden_copy);
            let target_size = window.rem_size() * 1.5;
            assert_layout_length(copy.bounds().size.width, target_size, window);
            assert_layout_length(copy.bounds().size.height, target_size, window);
            assert!(window.find("fork-message").visible());
            assert!(window.find("turn-usage").visible());
            window.click("copy-message", cx);
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                Some("**needle** and needle 中文")
            );
            window.click("fork-message", cx);
            window.dispatch_event(
                MouseMoveEvent {
                    position: point(px(1.), px(1.)),
                    pressed_button: None,
                    modifiers: Default::default(),
                }
                .to_platform_input(),
                cx,
            );
            window.render_frame(cx);
            assert!(window.find("turn-duration").visible());
            assert!(!window.find("copy-message").visible());
            assert!(!window.find("fork-message").visible());
            assert!(!window.find("turn-usage").visible());
        })
        .unwrap();
        assert_eq!(*events.lock().unwrap(), ["turn-a"]);
        pane.update(cx, |pane, cx| {
            pane.can_fork = false;
            cx.notify();
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("fork-message").is_none());
        })
        .unwrap();

        // Messages share a symmetric bounded reading column without a sender gutter.
        for width in [400., 1040.] {
            cx.update_window(handle, |_, window, cx| {
                window.resize(size(px(width), px(600.)));
                window.render_frame(cx);
            })
            .unwrap();
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                let column = window.find(("message-column", 42u64)).bounds();
                assert!(window.try_find(("message-avatar", 42u64)).is_none());
                let content = window.find(("message-content", 42u64)).bounds();
                assert!(column.size.width <= px(720.));
                assert_eq!(column.left(), window.viewport_size().width - column.right());
                assert_eq!(content.left(), column.left());
                assert!(content.right() <= column.right());
            })
            .unwrap();
        }

        pane.read_with(cx, |pane, cx| {
            let cache = pane.transcript.text_cache.borrow();
            let text = cache.get(&(42, 0)).unwrap().state.read(cx).rendered_text();
            assert_eq!(rendered_markdown(&message.text), text.as_str());
        });
        // Message layout regressions: a short bubble hugs its text; long input wraps
        // inside the same right edge, including narrow split panes.
        for width in [400., 1040.] {
            for text in ["Hi".to_string(), "Long input 中文 ".repeat(80)] {
                let mut user = message.clone();
                user.role = MessageRole::User;
                user.text = text.clone();
                pane.update(cx, |pane, cx| {
                    pane.transcript
                        .update_messages([(43, &user)].into_iter(), Locale::English);
                    cx.notify();
                });
                cx.update_window(handle, |_, window, cx| {
                    window.resize(size(px(width), px(600.)));
                    window.render_frame(cx);
                })
                .unwrap();
                cx.run_until_parked();
                cx.update_window(handle, |_, window, cx| {
                    window.render_frame(cx);
                    let column = window.find(("message-column", 43u64)).bounds();
                    let bubble = window.find(("message-content", 43u64)).bounds();
                    assert_eq!(bubble.right(), column.right(), "{bubble:?} {column:?}");
                    assert!(bubble.size.width <= column.size.width * 0.85 + px(1.));
                    if text == "Hi" {
                        assert!(bubble.size.width < px(80.), "{bubble:?}");
                    }
                })
                .unwrap();
            }
        }
    }
}
