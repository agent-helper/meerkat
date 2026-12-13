//! `[Image #N]`: where Claude Code and Codex mark an image sent with a prompt in its text.
//! `N` counts the images pasted in the session, so the message's images, in the order they
//! were pasted, go with its placeholders by ascending `N`.
use std::ops::Range;

const OPEN: &str = "[Image #";

/// Each placeholder in `text`: its byte range and `N`.
pub fn find(text: &str) -> Vec<(Range<usize>, u32)> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(start) = text[at..].find(OPEN).map(|offset| at + offset) {
        let digits = start + OPEN.len();
        let end = digits
            + text[digits..]
                .bytes()
                .take_while(u8::is_ascii_digit)
                .count();
        match text[digits..end].parse() {
            Ok(n) if text[end..].starts_with(']') => {
                found.push((start..end + 1, n));
                at = end + 1;
            }
            _ => at = digits,
        }
    }
    found
}

/// The `N`s that `text` names, ascending: the place of an `N` here is the place of its image
/// among the message's.
pub fn numbers(text: &str) -> Vec<u32> {
    let mut numbers: Vec<u32> = find(text).into_iter().map(|(_, n)| n).collect();
    numbers.sort_unstable();
    numbers.dedup();
    numbers
}

/// `text` without whitespace and placeholders at its ends, where they stand for the images
/// shown with it.
pub fn trim(text: &str) -> &str {
    let mut text = text.trim();
    loop {
        let found = find(text);
        let start = found
            .first()
            .filter(|(range, _)| range.start == 0)
            .map_or(0, |(range, _)| range.end);
        let end = found
            .last()
            .filter(|(range, _)| range.end == text.len() && range.start >= start)
            .map_or(text.len(), |(range, _)| range.start);
        if (start, end) == (0, text.len()) {
            return text;
        }
        text = text[start..end].trim();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_are_found_with_their_numbers() {
        let text = "compare [Image #12] with [Image #3], not [Image #x] or [Image #4";
        assert_eq!(find(text), [(8..19, 12), (25..35, 3)]);
        assert_eq!(numbers("[Image #4] [Image #2] [Image #4]"), [2, 4]);
    }

    #[test]
    fn placeholders_at_the_ends_are_trimmed_and_those_inside_kept() {
        assert_eq!(trim("[Image #3] 这个数据格式"), "这个数据格式");
        assert_eq!(
            trim("\n[Image #1][Image #2]\nlook [Image #1] here\n[Image #3] "),
            "look [Image #1] here"
        );
        assert_eq!(trim("[Image #1]\n\n"), "");
        assert_eq!(trim("plain"), "plain");
    }
}
