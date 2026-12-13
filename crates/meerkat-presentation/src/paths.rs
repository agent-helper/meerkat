//! Paths as sessions record and Meerkat shows them, compared and classified by their text
//! alone: nothing here reads the file system.
use std::path::Path;

/// Extensions of images, which a preview leaves to their default app.
const IMAGES: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "heic", "heif", "bmp", "tif", "tiff", "ico", "avif",
];

/// `path` without the verbatim prefix Windows' `canonicalize` gives: `\\?\C:\x` is
/// `C:\x` and `\\?\UNC\server\share\x` is `\\server\share\x`, as sessions record
/// them. Other paths are unchanged.
pub fn plain_path(path: &str) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = path
        .strip_prefix(r"\\?\")
        .filter(|rest| rest.as_bytes().first().is_some_and(u8::is_ascii_alphabetic))
        .filter(|rest| rest.as_bytes().get(1) == Some(&b':'))
    {
        rest.to_owned()
    } else {
        path.to_owned()
    }
}

/// A native filesystem path formatted for user-facing labels and messages.
pub fn display_path(path: &Path) -> String {
    plain_path(&path.to_string_lossy())
}

/// Whether two working directories name one folder, trailing separators aside.
pub fn same_dir(a: &str, b: &str) -> bool {
    a.trim_end_matches(['/', '\\']) == b.trim_end_matches(['/', '\\'])
}

/// Whether `path` names an image, by its extension.
pub fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| IMAGES.contains(&extension.to_ascii_lowercase().as_str()))
}
