//! Text pasted into a Claude Code prompt, which stores each paste between
//! `<pasted_content id="…">` and `</pasted_content id="…">` lines.

const OPEN: &str = "<pasted_content";
const CLOSE: &str = "</pasted_content";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part<'a> {
    /// What was typed around the pastes, without the blank lines at its ends.
    Typed(&'a str),
    Pasted(&'a str),
}

/// The typed and pasted parts of a prompt, in order; blank typed parts are left out.
pub fn parts(text: &str) -> Vec<Part<'_>> {
    let mut parts = Vec::new();
    let mut rest = text;
    while let Some((before, pasted, after)) = next(rest) {
        typed(&mut parts, before);
        parts.push(Part::Pasted(pasted));
        rest = after;
    }
    typed(&mut parts, rest);
    parts
}

/// The prompt without the tags around its pastes; `None` when nothing was pasted.
pub fn plain(text: &str) -> Option<String> {
    next(text)?;
    let parts = parts(text);
    let texts: Vec<&str> = parts
        .iter()
        .map(|part| match part {
            Part::Typed(text) | Part::Pasted(text) => *text,
        })
        .collect();
    Some(texts.join("\n\n"))
}

fn typed<'a>(parts: &mut Vec<Part<'a>>, text: &'a str) {
    let text = text.trim();
    if !text.is_empty() {
        parts.push(Part::Typed(text));
    }
}

/// The text before the first closed paste, the paste without the line breaks next to its
/// tags, and the text after it.
fn next(text: &str) -> Option<(&str, &str, &str)> {
    let start = text.find(OPEN)?;
    let opened = start + text[start..].find('>')? + 1;
    // Only attributes may follow the name, as in `<pasted_content id="85c2">`.
    let attributes = &text[start + OPEN.len()..opened - 1];
    if !(attributes.is_empty() || attributes.starts_with(char::is_whitespace)) {
        return None;
    }
    let close = opened + text[opened..].find(CLOSE)?;
    let closed = close + text[close..].find('>')? + 1;
    let pasted = &text[opened..close];
    let pasted = pasted.strip_prefix('\n').unwrap_or(pasted);
    let pasted = pasted.strip_suffix('\n').unwrap_or(pasted);
    Some((&text[..start], pasted, &text[closed..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pastes_split_from_what_was_typed_around_them() {
        let text = "这是 flow 配置\n\n\n<pasted_content id=\"85c2\">\nsources:\n  my_repo:\n    type: github\n</pasted_content id=\"85c2\">\n看下";
        assert_eq!(
            parts(text),
            [
                Part::Typed("这是 flow 配置"),
                Part::Pasted("sources:\n  my_repo:\n    type: github"),
                Part::Typed("看下"),
            ]
        );
        assert_eq!(
            plain(text).as_deref(),
            Some("这是 flow 配置\n\nsources:\n  my_repo:\n    type: github\n\n看下")
        );
    }

    #[test]
    fn several_pastes_and_a_bare_closing_tag() {
        let text = "\n\n<pasted_content id=\"a\">\none\n</pasted_content id=\"a\">\n<pasted_content>\ntwo\n</pasted_content>\n";
        assert_eq!(parts(text), [Part::Pasted("one"), Part::Pasted("two")]);
    }

    #[test]
    fn text_without_a_closed_paste_is_all_typed() {
        for text in [
            "mentions <pasted_content> in passing",
            "<pasted_content id=\"a\">\nnever closed",
            "<pasted_contents>\nx\n</pasted_contents>",
        ] {
            assert_eq!(parts(text), [Part::Typed(text)]);
            assert_eq!(plain(text), None);
        }
    }
}
