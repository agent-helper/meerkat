//! Render-neutral message presentation, independent of Host execution and GUI frameworks.

pub mod devices;
pub mod highlight;
pub mod image_refs;
pub mod images;
pub mod language;
pub mod links;
pub mod markdown;
pub mod pasted;
pub mod paths;
pub mod time;

/// Hunk lines a file change keeps; a diff cut there says so (`FileChange.truncated`). Its
/// added and removed counts stay whole.
pub const MAX_FILE_LINES: usize = 2000;
