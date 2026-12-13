pub const TEXT_FOLD_AT: usize = 16;
const FOLDED_LINES: usize = 12;
const FOLDED_BYTES: usize = 1024;
pub struct Folded<'a> {
    /// A prefix of the source: all of it, or its first [`FOLDED_LINES`] lines while folded.
    pub shown: &'a str,
}

pub fn folded_text(source: &str, fold_at: usize, max_bytes: usize, open: bool) -> Folded<'_> {
    let lines = source.lines().count();
    let big = source.len() > max_bytes;
    let long = lines > fold_at || big;
    let mut end = source.len();
    if long && !open {
        end = source
            .match_indices('\n')
            .nth(FOLDED_LINES - 1)
            .map_or(end, |(at, _)| at);
        if big {
            end = end.min(FOLDED_BYTES);
            while !source.is_char_boundary(end) {
                end -= 1;
            }
        }
    }
    Folded {
        shown: &source[..end],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folding_keeps_utf8_boundaries_and_expansion_restores_source() {
        for source in ["x".repeat(5000), "中".repeat(1000)] {
            let folded = folded_text(&source, TEXT_FOLD_AT, 2048, false);
            assert!(folded.shown.len() <= 1024 && folded.shown.len() > 900);
            assert!(source.starts_with(folded.shown));
            assert_eq!(folded_text(&source, TEXT_FOLD_AT, 2048, true).shown, source);
        }
    }
    #[test]
    fn long_text_folds_after_twelve_lines() {
        let source = (0..30).map(|n| format!("line {n}\n")).collect::<String>();
        let folded = folded_text(&source, TEXT_FOLD_AT, usize::MAX, false);
        assert_eq!(folded.shown.lines().count(), 12);
    }
}
