//! What a file link in a message shows in a client's side panel: the file it points to,
//! found from the session's folder and read off the Host's thread, unparsed; the client
//! parses and colors it.
use meerkat_presentation::links::{Lines, Target, classify};
use meerkat_presentation::paths::is_image;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// The most of a file read; the rest is left out, cut at a line end.
pub const MAX_BYTES: usize = 1 << 20;
/// The largest Markdown rendered; a larger one shows as source.
pub const MARKDOWN_RENDER_LIMIT: usize = 128 << 10;
/// How much of a file is checked for the NUL that marks it binary.
const SNIFF: usize = 8 << 10;

/// What a file read found before it is parsed or colored: what protocol clients are sent,
/// to parse and color themselves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Raw {
    Text {
        text: String,
        /// What `highlight` colors it as.
        language: String,
        /// Only the first `MAX_BYTES`, cut at a line end, were read.
        truncated: bool,
        /// Named as Markdown.
        markdown: bool,
    },
    Image,
    Directory,
    Binary,
    Missing,
    Failed(String),
}

/// A file read, unparsed (see [`Raw`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawPreview {
    pub path: String,
    pub lines: Option<Lines>,
    pub content: Raw,
}

/// The file `target` points to, a relative one from `base`; `~` is `home`. Bounded by
/// [`MAX_BYTES`]. Blocking: the Host calls it off its thread.
pub fn read_raw(target: &str, base: &str, home: Option<&Path>) -> RawPreview {
    let Some((path, lines)) = located(target, base, home) else {
        return RawPreview {
            path: target.to_owned(),
            lines: None,
            content: Raw::Failed("not a file link".into()),
        };
    };
    // A relative link of a conversation without a folder points nowhere.
    let content = if path.is_absolute() {
        content(&path)
    } else {
        Raw::Missing
    };
    RawPreview {
        path: path.to_string_lossy().into_owned(),
        lines,
        content,
    }
}

/// The file link `target` points to, a relative one from `base`, and the lines it names;
/// `None` for no file link.
fn located(target: &str, base: &str, home: Option<&Path>) -> Option<(PathBuf, Option<Lines>)> {
    let Target::File(link) = classify(target) else {
        return None;
    };
    let mut lines = link.lines;
    let mut path = resolve(&link.path, base, home);
    // `name:12` or `notes/#42.md` may name a file as written, not a line or an anchor of
    // a shorter path: a file of that whole name is the one meant.
    if link.whole != link.path {
        let whole = resolve(&link.whole, base, home);
        if whole.exists() {
            path = whole;
            lines = None;
        }
    }
    Some((path, lines))
}

/// What a read of the image file a link points to found.
#[derive(Clone, Debug)]
pub enum ImageFile {
    /// Read whole: `path` as the Host resolved it.
    Read {
        path: String,
        image: meerkat_presentation::images::Image,
    },
    Missing,
    /// No image file: not a file link, a folder, or a file not named as an image.
    NotAnImage,
    /// Larger than the preview reads ([`MAX_BYTES`]).
    TooLarge,
    Failed(String),
}

/// The image file `target` points to, found as [`read_raw`] finds it, read whole within the
/// preview's limit; whether it can be shown is determined from its header. Blocking: the
/// Host calls it off its thread.
pub fn read_image(target: &str, base: &str, home: Option<&Path>) -> ImageFile {
    let Some((path, _)) = located(target, base, home) else {
        return ImageFile::NotAnImage;
    };
    if !path.is_absolute() {
        return ImageFile::Missing;
    }
    let metadata = match std::fs::metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return ImageFile::Missing,
        Err(error) => return ImageFile::Failed(error.to_string()),
    };
    // By what the file is, not what a link to it is called, as the preview judges it.
    if !metadata.is_file() || !std::fs::canonicalize(&path).is_ok_and(|real| is_image(&real)) {
        return ImageFile::NotAnImage;
    }
    if metadata.len() > MAX_BYTES as u64 {
        return ImageFile::TooLarge;
    }
    let mut bytes = Vec::new();
    if let Err(error) = std::fs::File::open(&path)
        .and_then(|file| file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes))
    {
        return ImageFile::Failed(error.to_string());
    }
    // It grew since it was looked at.
    if bytes.len() > MAX_BYTES {
        return ImageFile::TooLarge;
    }
    ImageFile::Read {
        path: path.to_string_lossy().into_owned(),
        image: meerkat_presentation::images::Image::from_bytes(bytes.into()),
    }
}

fn resolve(path: &str, base: &str, home: Option<&Path>) -> PathBuf {
    let expanded = match (path.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => {
            home.join(rest.trim_start_matches('/'))
        }
        _ => PathBuf::from(path),
    };
    let joined = if expanded.is_absolute() || base.is_empty() {
        expanded
    } else {
        Path::new(base).join(expanded)
    };
    joined
        .components()
        .filter(|component| *component != Component::CurDir)
        .collect()
}

fn content(path: &Path) -> Raw {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Raw::Missing,
        Err(error) => return Raw::Failed(error.to_string()),
    };
    if metadata.is_dir() {
        return Raw::Directory;
    }
    // A pipe or device would block the read, or never end it.
    if !metadata.is_file() {
        return Raw::Failed("not a regular file".into());
    }
    // Its default app opens an image: by what the file is, not what a link to it is
    // called, or a `.png` link to a `.command` opens Terminal.
    if std::fs::canonicalize(path).is_ok_and(|real| is_image(&real)) {
        return Raw::Image;
    }
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut bytes = Vec::new();
    if let Err(error) = std::fs::File::open(path)
        .and_then(|file| file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes))
    {
        return Raw::Failed(error.to_string());
    }
    if bytes[..bytes.len().min(SNIFF)].contains(&0) {
        return Raw::Binary;
    }
    let truncated = bytes.len() > MAX_BYTES;
    if truncated {
        let end = bytes[..MAX_BYTES]
            .iter()
            .rposition(|&byte| byte == b'\n')
            .map_or(MAX_BYTES, |at| at + 1);
        bytes.truncate(end);
    }
    let text = String::from_utf8(bytes)
        .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned());
    Raw::Text {
        language: language(path, &extension),
        text,
        truncated,
        markdown: matches!(extension.as_str(), "md" | "markdown"),
    }
}

/// The language `highlight` colors the file as: by name for the few known that way, else
/// by extension.
fn language(path: &Path, extension: &str) -> String {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match name.as_str() {
        "dockerfile" | "containerfile" => "dockerfile".into(),
        "makefile" | "gnumakefile" => "makefile".into(),
        _ => extension.to_owned(),
    }
}
