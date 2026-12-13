use meerkat_protocol::view::FileChange;
#[derive(Debug, PartialEq)]
pub(crate) enum DiffRow {
    /// Between hunks: the lines of the new file the next one covers.
    Separator { from: usize, to: usize },
    Line {
        number: usize,
        mark: char,
        text: String,
    },
}

pub(crate) fn diff_rows(file: &FileChange) -> Vec<DiffRow> {
    let mut rows = Vec::new();
    for hunk in &file.hunks {
        let separator = (file.hunks.len() > 1).then(|| {
            rows.push(DiffRow::Separator {
                from: hunk.new_start as usize,
                to: hunk.new_start as usize,
            });
            rows.len() - 1
        });
        let (mut old, mut new) = (hunk.old_start as usize, hunk.new_start as usize);
        for line in &hunk.lines {
            let mark = line.chars().next().unwrap_or(' ');
            // `\ No newline at end of file` belongs to no line.
            if mark == '\\' {
                continue;
            }
            let text = line.get(mark.len_utf8()..).unwrap_or("").to_owned();
            let number = if mark == '-' { old } else { new };
            match mark {
                '-' => old += 1,
                '+' => new += 1,
                _ => {
                    old += 1;
                    new += 1;
                }
            }
            if mark != '-'
                && let Some(DiffRow::Separator { to, .. }) = separator.map(|at| &mut rows[at])
            {
                *to = number;
            }
            rows.push(DiffRow::Line { number, mark, text });
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_protocol::view::{DiffHunk as Hunk, FileChangeKind as Change};
    fn hunk(old_start: u64, new_start: u64, lines: &[&str]) -> Hunk {
        Hunk {
            old_start,
            new_start,
            lines: lines.iter().map(|l| (*l).into()).collect(),
        }
    }

    fn file_change(path: &str, change: Change, hunks: Vec<Hunk>) -> FileChange {
        let count = |mark| {
            hunks
                .iter()
                .flat_map(|h| &h.lines)
                .filter(|l| l.starts_with(mark))
                .count() as u64
        };
        FileChange {
            path: path.into(),
            from: None,
            change,
            added: count('+'),
            removed: count('-'),
            hunks,
            truncated: false,
        }
    }
    #[test]
    fn diff_rows_number_lines_by_their_side() {
        let file = file_change(
            "/p/a.rs",
            Change::Edit,
            vec![
                hunk(10, 10, &[" a", "-b", "+c", "+d", " e"]),
                hunk(40, 41, &["-x", "\\ No newline at end of file", "+y"]),
            ],
        );
        let line = |number, mark, text: &str| DiffRow::Line {
            number,
            mark,
            text: text.into(),
        };
        assert_eq!(
            diff_rows(&file),
            vec![
                DiffRow::Separator { from: 10, to: 13 },
                line(10, ' ', "a"),
                line(11, '-', "b"),
                line(11, '+', "c"),
                line(12, '+', "d"),
                line(13, ' ', "e"),
                DiffRow::Separator { from: 41, to: 41 },
                line(40, '-', "x"),
                line(41, '+', "y"),
            ]
        );
    }
}
