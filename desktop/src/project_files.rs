//! Bounded, read-only access to a locally registered project directory.
pub(crate) mod git;

use meerkat_presentation::highlight::{Token, highlight};
use std::{
    ffi::OsString,
    fs,
    io::{self, Read},
    ops::Range,
    path::{Component, Path, PathBuf},
};

pub(crate) const MAX_BYTES: u64 = 256 * 1024;

pub(crate) struct Entry {
    pub(crate) name: OsString,
    pub(crate) directory: bool,
}

pub(crate) enum FilePreview {
    Text {
        text: String,
        lines: Vec<usize>,
        tokens: Vec<(Range<usize>, Token)>,
        widest_line: Option<usize>,
    },
    Binary {
        bytes: u64,
    },
    TooLarge {
        bytes: u64,
    },
}

fn blocked() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Path is outside the project or is a symbolic link",
    )
}

fn is_git(name: &std::ffi::OsStr) -> bool {
    name.to_string_lossy().eq_ignore_ascii_case(".git")
}

fn resolve(root: &Path, relative: &Path) -> io::Result<PathBuf> {
    let root = root.canonicalize()?;
    let mut target = root.clone();
    for part in relative.components() {
        let Component::Normal(name) = part else {
            return Err(blocked());
        };
        if is_git(name) {
            return Err(blocked());
        }
        target.push(name);
        if target.symlink_metadata()?.file_type().is_symlink() {
            return Err(blocked());
        }
    }
    let target = target.canonicalize()?;
    if target.starts_with(root) {
        Ok(target)
    } else {
        Err(blocked())
    }
}

pub(crate) fn list(root: &Path, relative: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for item in fs::read_dir(resolve(root, relative)?)? {
        let item = item?;
        let name = item.file_name();
        let kind = item.file_type()?;
        if !is_git(&name) && (kind.is_dir() || kind.is_file()) {
            entries.push(Entry {
                name,
                directory: kind.is_dir(),
            });
        }
    }
    entries.sort_unstable_by(|a, b| b.directory.cmp(&a.directory).then(a.name.cmp(&b.name)));
    Ok(entries)
}

pub(crate) fn read(root: &Path, relative: &Path) -> io::Result<FilePreview> {
    let target = resolve(root, relative)?;
    if !target.symlink_metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected a regular file",
        ));
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(target)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected a regular file",
        ));
    }
    let size = metadata.len();
    if size > MAX_BYTES {
        return Ok(FilePreview::TooLarge { bytes: size });
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    let size = bytes.len() as u64;
    if size > MAX_BYTES {
        return Ok(FilePreview::TooLarge { bytes: size });
    }
    let Ok(mut text) = String::from_utf8(bytes) else {
        return Ok(FilePreview::Binary { bytes: size });
    };
    if text
        .chars()
        .any(|ch| ch.is_control() && !matches!(ch, '\t' | '\n' | '\r'))
    {
        return Ok(FilePreview::Binary { bytes: size });
    }
    if text.starts_with('\u{feff}') {
        text.drain(..3);
    }
    Ok(text_preview(text, relative))
}

pub(crate) fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
}

pub(crate) fn highlight_path(relative: &Path, text: &str) -> Vec<(Range<usize>, Token)> {
    if is_markdown(relative) {
        highlight_markdown(text)
    } else {
        let language = relative
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("");
        highlight(language, text)
    }
}

pub(crate) fn format_size(bytes: u64) -> String {
    const KIB: f64 = 1024.;
    const MIB: f64 = 1024. * 1024.;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if (bytes as f64) < MIB {
        let kib = bytes as f64 / KIB;
        if kib < 10. {
            format!("{kib:.1} KiB")
        } else {
            format!("{kib:.0} KiB")
        }
    } else {
        format!("{:.1} MiB", bytes as f64 / MIB)
    }
}

pub(crate) fn text_preview(text: String, relative: &Path) -> FilePreview {
    let lines = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(index, _)| index + 1))
        .collect();
    let tokens = highlight_path(relative, &text);
    // The virtual list measures one row to size its horizontal scroll range.
    let widest_line = text
        .split('\n')
        .enumerate()
        .max_by_key(|(_, line)| line.len())
        .map(|(index, _)| index);
    FilePreview::Text {
        text,
        lines,
        tokens,
        widest_line,
    }
}

fn highlight_markdown(text: &str) -> Vec<(Range<usize>, Token)> {
    let mut tokens = Vec::new();
    let mut offset = 0;
    let mut fence = None;
    for line in text.split_inclusive('\n') {
        let source = line.trim_end_matches(['\r', '\n']);
        let end = offset + source.len();
        let trimmed = source.trim_start_matches(' ');
        let marker = trimmed
            .as_bytes()
            .first()
            .copied()
            .filter(|byte| matches!(byte, b'`' | b'~'));
        let delimiter = marker.and_then(|marker| {
            let count = trimmed.bytes().take_while(|byte| *byte == marker).count();
            (source.len() - trimmed.len() <= 3 && count >= 3).then_some((marker, count))
        });
        match (fence, delimiter) {
            (None, Some(delimiter)) => {
                fence = Some(delimiter);
                tokens.push((offset..end, Token::Comment));
            }
            (Some((marker, length)), Some((end_marker, end_length)))
                if marker == end_marker
                    && end_length >= length
                    && trimmed[end_length..].trim().is_empty() =>
            {
                fence = None;
                tokens.push((offset..end, Token::Comment));
            }
            (Some(_), _) => {}
            (None, None) => {
                let hashes = trimmed.bytes().take_while(|byte| *byte == b'#').count();
                if (1..=6).contains(&hashes)
                    && trimmed
                        .as_bytes()
                        .get(hashes)
                        .is_some_and(u8::is_ascii_whitespace)
                {
                    tokens.push((offset..end, Token::Keyword));
                } else {
                    let mut backticks = source.match_indices('`').map(|(index, _)| index);
                    while let (Some(start), Some(end)) = (backticks.next(), backticks.next()) {
                        tokens.push((offset + start..offset + end + 1, Token::String));
                    }
                }
            }
        }
        offset += line.len();
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_the_requested_directory_or_text_file() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("src")).unwrap();
        fs::create_dir(root.path().join(".git")).unwrap();
        fs::write(root.path().join("README.md"), "# Hello\n项目").unwrap();
        fs::write(root.path().join("src/main.rs"), "fn main() {}\n").unwrap();

        let entries = list(root.path(), Path::new("")).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "src");
        assert!(entries[0].directory);
        assert_eq!(entries[1].name, "README.md");
        assert_eq!(
            list(root.path(), Path::new("src")).unwrap()[0].name,
            "main.rs"
        );
        assert!(matches!(read(root.path(), Path::new("README.md")).unwrap(),
            FilePreview::Text { ref text, ref lines, ref tokens, .. }
                if text == "# Hello\n项目" && lines.len() == 2
                    && tokens == &vec![(0..7, Token::Keyword)]));
    }

    #[test]
    fn rejects_paths_outside_the_project_and_reports_unsupported_files() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let outside = other.path().join("outside.txt");
        fs::write(&outside, "outside").unwrap();
        fs::write(root.path().join("data.bin"), b"text\0binary").unwrap();
        fs::File::create(root.path().join("large.txt"))
            .unwrap()
            .set_len(MAX_BYTES + 1)
            .unwrap();
        assert!(read(root.path(), &outside).is_err());
        assert!(list(root.path(), Path::new("..")).is_err());
        assert!(matches!(
            read(root.path(), Path::new("data.bin")).unwrap(),
            FilePreview::Binary { bytes: 11 }
        ));
        assert!(matches!(
            read(root.path(), Path::new("large.txt")).unwrap(),
            FilePreview::TooLarge { .. }
        ));
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(32 * 1024), "32 KiB");
        assert_eq!(format_size(1258291), "1.2 MiB");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, root.path().join("link.txt")).unwrap();
            assert!(read(root.path(), Path::new("link.txt")).is_err());
            assert!(
                !list(root.path(), Path::new(""))
                    .unwrap()
                    .iter()
                    .any(|entry| entry.name == "link.txt")
            );
        }
    }
}
