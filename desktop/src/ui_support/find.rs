use std::ops::Range;
pub(crate) fn fold(c: char) -> char {
    if c.is_ascii() {
        c.to_ascii_lowercase()
    } else {
        c.to_lowercase().next().unwrap_or(c)
    }
}

pub(crate) fn matches(text: &str, needle: &[char]) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let Some(&first) = needle.first() else {
        return found;
    };
    let mut from = 0;
    for (start, c) in text.char_indices() {
        if start < from || fold(c) != first {
            continue;
        }
        let mut end = start;
        let mut rest = text[start..].chars();
        let whole = needle.iter().all(|&want| match rest.next() {
            Some(c) if fold(c) == want => {
                end += c.len_utf8();
                true
            }
            _ => false,
        });
        if whole {
            found.push(start..end);
            from = end;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn needle(text: &str) -> Vec<char> {
        text.chars().map(fold).collect()
    }
    #[test]
    fn matches_ignore_case_and_never_overlap() {
        assert_eq!(
            matches("Cargo test 和 cargo TEST", &needle("CARGO")),
            vec![0..5, 15..20]
        );
        assert_eq!(matches("会话里的会话", &needle("会话")), vec![0..6, 12..18]);
        assert_eq!(
            matches("Привет, ПРИВЕТ", &needle("привет")),
            vec![0..12, 14..26]
        );
        assert_eq!(matches("aaaa", &needle("aa")), vec![0..2, 2..4]);
        assert_eq!(matches("aaa", &needle("aa")), vec![0..2]);
        assert!(matches("partial", &needle("partials")).is_empty());
        assert!(matches("anything", &[]).is_empty());
    }
}
