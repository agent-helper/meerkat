//! Markdown → render-neutral blocks, parsed once off the UI thread.
use crate::highlight::{Token, highlight};
use crate::links::bare_urls;
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Paragraph(Vec<Span>),
    Heading {
        level: u8,
        spans: Vec<Span>,
    },
    List {
        start: Option<u64>,
        items: Vec<Item>,
    },
    Quote {
        /// A GFM alert, `> [!NOTE]` and the like.
        callout: Option<Callout>,
        blocks: Vec<Block>,
    },
    Code {
        language: String,
        text: String,
        /// Colored byte ranges of `text`.
        tokens: Vec<(Range<usize>, Token)>,
    },
    Table {
        alignments: Vec<Alignment>,
        header: Vec<Vec<Span>>,
        rows: Vec<Vec<Vec<Span>>>,
    },
    Rule,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Callout {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

/// A table column's alignment; GFM's unmarked columns are `Left`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alignment {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub checked: Option<bool>,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Span {
    pub text: String,
    pub strong: bool,
    pub emphasis: bool,
    pub strike: bool,
    pub code: bool,
    pub link: Option<String>,
    /// A Codex reply's `:codex-annotation{index="N"}`: it names the `N`th text the user picked
    /// out of earlier replies for the message it answers. `text` keeps the directive; a
    /// client shows its own label for it.
    pub annotation: Option<u32>,
}

impl Span {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }
    fn same_style(&self, other: &Self) -> bool {
        (
            self.strong,
            self.emphasis,
            self.strike,
            self.code,
            &self.link,
            self.annotation,
        ) == (
            other.strong,
            other.emphasis,
            other.strike,
            other.code,
            &other.link,
            other.annotation,
        )
    }
}

pub fn parse(text: &str) -> Vec<Block> {
    // GFM adds only the alerts, which drop their `[!NOTE]` marker line.
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM;
    let mut builder = Builder::default();
    for event in Parser::new_ext(text, options) {
        builder.event(event);
    }
    builder.finish()
}

enum Container {
    Quote(Option<Callout>, Vec<Block>),
    List {
        start: Option<u64>,
        items: Vec<Item>,
    },
    Item(Item),
    Table {
        alignments: Vec<Alignment>,
        header: Vec<Vec<Span>>,
        rows: Vec<Vec<Vec<Span>>>,
        row: Vec<Vec<Span>>,
    },
}

#[derive(Default)]
struct Builder {
    root: Vec<Block>,
    stack: Vec<Container>,
    spans: Vec<Span>,
    strong: u32,
    emphasis: u32,
    strike: u32,
    link: Option<String>,
    heading: Option<u8>,
    code: Option<(String, String)>,
    image: Option<(String, String)>,
}

impl Builder {
    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => {
                if let Some((_, code)) = &mut self.code {
                    code.push_str(&text);
                } else if let Some((alt, _)) = &mut self.image {
                    alt.push_str(&text);
                } else {
                    self.push(&text, false);
                }
            }
            Event::Code(text) => self.push(&text, true),
            Event::Html(text) | Event::InlineHtml(text) => self.push(&text, false),
            Event::InlineMath(text) | Event::DisplayMath(text) => self.push(&text, true),
            Event::FootnoteReference(name) => self.push(&format!("[^{name}]"), false),
            Event::SoftBreak => self.push(" ", false),
            Event::HardBreak => self.push("\n", false),
            Event::Rule => {
                self.flush();
                self.block(Block::Rule);
            }
            Event::TaskListMarker(checked) => {
                if let Some(Container::Item(item)) = self.stack.last_mut() {
                    item.checked = Some(checked);
                }
            }
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Heading { level, .. } => {
                self.flush();
                self.heading = Some(level as u8);
            }
            Tag::BlockQuote(kind) => {
                use pulldown_cmark::BlockQuoteKind as Kind;
                self.flush();
                let callout = kind.map(|kind| match kind {
                    Kind::Note => Callout::Note,
                    Kind::Tip => Callout::Tip,
                    Kind::Important => Callout::Important,
                    Kind::Warning => Callout::Warning,
                    Kind::Caution => Callout::Caution,
                });
                self.stack.push(Container::Quote(callout, Vec::new()));
            }
            Tag::CodeBlock(kind) => {
                self.flush();
                let language = match kind {
                    CodeBlockKind::Fenced(info) => {
                        info.split_whitespace().next().unwrap_or("").to_owned()
                    }
                    CodeBlockKind::Indented => String::new(),
                };
                self.code = Some((language, String::new()));
            }
            Tag::List(start) => {
                self.flush();
                self.stack.push(Container::List {
                    start,
                    items: Vec::new(),
                });
            }
            Tag::Item => self.stack.push(Container::Item(Item {
                checked: None,
                blocks: Vec::new(),
            })),
            Tag::Table(alignments) => {
                self.flush();
                self.stack.push(Container::Table {
                    alignments: alignments
                        .into_iter()
                        .map(|alignment| match alignment {
                            pulldown_cmark::Alignment::Center => Alignment::Center,
                            pulldown_cmark::Alignment::Right => Alignment::Right,
                            _ => Alignment::Left,
                        })
                        .collect(),
                    header: Vec::new(),
                    rows: Vec::new(),
                    row: Vec::new(),
                });
            }
            Tag::Emphasis => self.emphasis += 1,
            Tag::Strong => self.strong += 1,
            Tag::Strikethrough => self.strike += 1,
            // `<x@y.z>` comes without its scheme.
            Tag::Link {
                link_type: pulldown_cmark::LinkType::Email,
                dest_url,
                ..
            } => self.link = Some(format!("mailto:{dest_url}")),
            // A session Claude Desktop names by its own id, which nothing here can open.
            Tag::Link { dest_url, .. } if dest_url.starts_with("#local_") => self.link = None,
            Tag::Link { dest_url, .. } => self.link = Some(dest_url.into_string()),
            Tag::Image { dest_url, .. } => {
                self.image = Some((String::new(), dest_url.into_string()))
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::HtmlBlock => self.flush(),
            TagEnd::Heading(_) => {
                let spans = inline(std::mem::take(&mut self.spans));
                let level = self.heading.take().unwrap_or(1);
                self.block(Block::Heading { level, spans });
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                if let Some(Container::Quote(callout, blocks)) = self.stack.pop() {
                    self.block(Block::Quote { callout, blocks });
                }
            }
            TagEnd::CodeBlock => {
                if let Some((language, mut text)) = self.code.take() {
                    if text.ends_with('\n') {
                        text.pop();
                    }
                    let tokens = highlight(&language, &text);
                    self.block(Block::Code {
                        language,
                        text,
                        tokens,
                    });
                }
            }
            TagEnd::List(_) => {
                if let Some(Container::List { start, items }) = self.stack.pop() {
                    self.block(Block::List { start, items });
                }
            }
            TagEnd::Item => {
                self.flush();
                if let Some(Container::Item(item)) = self.stack.pop()
                    && let Some(Container::List { items, .. }) = self.stack.last_mut()
                {
                    items.push(item);
                }
            }
            TagEnd::TableCell => {
                let cell = inline(std::mem::take(&mut self.spans));
                if let Some(Container::Table { row, .. }) = self.stack.last_mut() {
                    row.push(cell);
                }
            }
            TagEnd::TableHead => {
                if let Some(Container::Table { header, row, .. }) = self.stack.last_mut() {
                    *header = std::mem::take(row);
                }
            }
            TagEnd::TableRow => {
                if let Some(Container::Table { rows, row, .. }) = self.stack.last_mut() {
                    rows.push(std::mem::take(row));
                }
            }
            TagEnd::Table => {
                if let Some(Container::Table {
                    alignments,
                    header,
                    rows,
                    ..
                }) = self.stack.pop()
                {
                    self.block(Block::Table {
                        alignments,
                        header,
                        rows,
                    });
                }
            }
            TagEnd::Emphasis => self.emphasis = self.emphasis.saturating_sub(1),
            TagEnd::Strong => self.strong = self.strong.saturating_sub(1),
            TagEnd::Strikethrough => self.strike = self.strike.saturating_sub(1),
            TagEnd::Link => self.link = None,
            TagEnd::Image => {
                if let Some((alt, url)) = self.image.take() {
                    let link = self.link.replace(url);
                    self.push(if alt.is_empty() { "Image" } else { &alt }, false);
                    self.link = link;
                }
            }
            _ => {}
        }
    }

    fn push(&mut self, text: &str, code: bool) {
        if text.is_empty() {
            return;
        }
        let span = Span {
            text: text.to_owned(),
            strong: self.strong > 0,
            emphasis: self.emphasis > 0,
            strike: self.strike > 0,
            code,
            link: self.link.clone(),
            annotation: None,
        };
        match self.spans.last_mut() {
            Some(last) if last.same_style(&span) => last.text.push_str(text),
            _ => self.spans.push(span),
        }
    }

    /// Ends the current inline run; tight list items and HTML blocks have no paragraph tag.
    fn flush(&mut self) {
        if let Some(last) = self.spans.last_mut() {
            let kept = last.text.trim_end_matches('\n').len();
            last.text.truncate(kept);
        }
        self.spans.retain(|span| !span.text.is_empty());
        if !self.spans.is_empty() {
            let spans = inline(std::mem::take(&mut self.spans));
            self.block(Block::Paragraph(spans));
        }
    }

    fn block(&mut self, block: Block) {
        match self.stack.last_mut() {
            Some(Container::Quote(_, blocks)) => blocks.push(block),
            Some(Container::Item(item)) => item.blocks.push(block),
            _ => self.root.push(block),
        }
    }

    fn finish(mut self) -> Vec<Block> {
        self.flush();
        debug_assert!(self.stack.is_empty(), "pulldown-cmark balances containers");
        self.root
    }
}

/// What pulldown-cmark leaves as text and means more: annotation directives, bare URLs.
fn inline(spans: Vec<Span>) -> Vec<Span> {
    autolink(annotate(spans))
}

const ANNOTATION: &str = ":codex-annotation{";

/// Codex's annotation directives in text, each its own span; code shows them as written.
fn annotate(spans: Vec<Span>) -> Vec<Span> {
    if !spans.iter().any(|span| span.text.contains(ANNOTATION)) {
        return spans;
    }
    let mut split = Vec::with_capacity(spans.len());
    for span in spans {
        if span.code || span.link.is_some() {
            split.push(span);
            continue;
        }
        let part = |text: &str, annotation| Span {
            text: text.to_owned(),
            annotation,
            ..span.clone()
        };
        let mut rest = span.text.as_str();
        // Where to look on from: past the directives that name nothing.
        let mut at = 0;
        while let Some(found) = rest[at..].find(ANNOTATION).map(|found| at + found) {
            let Some((index, len)) = annotation_at(&rest[found..]) else {
                at = found + ANNOTATION.len();
                continue;
            };
            if found > 0 {
                split.push(part(&rest[..found], None));
            }
            split.push(part(&rest[found..found + len], Some(index)));
            rest = &rest[found + len..];
            at = 0;
        }
        if !rest.is_empty() {
            split.push(part(rest, None));
        }
    }
    split
}

/// Markdown as one line of plain words, for a preview: headings, quotes, list and task-box
/// marks, emphasis and code ticks dropped; code blocks, table rows and annotation directives
/// left out; runs of white space made single spaces.
pub fn plain_text(text: &str) -> String {
    let mut words: Vec<String> = Vec::new();
    let mut fenced = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced || line.is_empty() || line.starts_with('|') {
            continue;
        }
        let mut line = line.trim_start_matches(['#', '>', '-', '*', '+', ' ']);
        // An ordered item's number, then a task box.
        let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if digits > 0 && line[digits..].starts_with(['.', ')']) {
            line = line[digits + 1..].trim_start();
        }
        for mark in ["[ ]", "[x]", "[X]"] {
            if let Some(rest) = line.strip_prefix(mark) {
                line = rest.trim_start();
            }
        }
        let line = without_annotations(line);
        let line: String = line.chars().filter(|&c| c != '`' && c != '*').collect();
        words.extend(line.split_whitespace().map(str::to_owned));
    }
    words.join(" ")
}

/// `text` without Codex's annotation directives, for a plain preview that cannot show what
/// they name; whatever space they leave is the caller's to fold.
pub fn without_annotations(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains(ANNOTATION) {
        return text.into();
    }
    let mut kept = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(found) = rest.find(ANNOTATION) {
        let len = annotation_at(&rest[found..]).map_or(ANNOTATION.len(), |(_, len)| len);
        kept.push_str(&rest[..found]);
        if len == ANNOTATION.len() {
            kept.push_str(ANNOTATION);
        }
        rest = &rest[found + len..];
    }
    kept.push_str(rest);
    kept.into()
}

/// The index `text` starts naming as `:codex-annotation{index="N"}` (or `'N'`, or bare `N`),
/// and the directive's length; `None` for any other attributes or an index Codex would not
/// write, as `0` or `01`.
fn annotation_at(text: &str) -> Option<(u32, usize)> {
    let inside = text.strip_prefix(ANNOTATION)?;
    let end = inside.find('}')?;
    let value = inside[..end].trim().strip_prefix("index=")?;
    let digits = match value.as_bytes().first()? {
        quote @ (b'"' | b'\'') => value[1..].strip_suffix(*quote as char)?,
        _ => value,
    };
    if digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let index = digits.parse().ok()?;
    Some((index, ANNOTATION.len() + end + 1))
}

/// Bare URLs in text, which pulldown-cmark leaves as text, link to themselves as in GFM;
/// code, links and annotations keep theirs.
fn autolink(spans: Vec<Span>) -> Vec<Span> {
    let mut linked = Vec::with_capacity(spans.len());
    for span in spans {
        let urls = if span.code || span.link.is_some() || span.annotation.is_some() {
            Vec::new()
        } else {
            bare_urls(&span.text)
        };
        if urls.is_empty() {
            linked.push(span);
            continue;
        }
        let part = |range: Range<usize>, link: bool| Span {
            text: span.text[range.clone()].to_owned(),
            link: link.then(|| span.text[range].to_owned()),
            ..span.clone()
        };
        let mut at = 0;
        for url in urls {
            if at < url.start {
                linked.push(part(at..url.start, false));
            }
            at = url.end;
            linked.push(part(url, true));
        }
        if at < span.text.len() {
            linked.push(part(at..span.text.len(), false));
        }
    }
    linked
}

/// Image destinations in Markdown order, excluding code and ordinary links.
pub fn image_sources(text: &str) -> Vec<String> {
    Parser::new_ext(text, Options::all())
        .filter_map(|event| match event {
            Event::Start(Tag::Image { dest_url, .. }) => Some(dest_url.into_string()),
            _ => None,
        })
        .collect()
}
