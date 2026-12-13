use meerkat_presentation::paths::{is_image, plain_path, same_dir};
use std::path::Path;

#[test]
fn plain_path_drops_the_verbatim_prefix() {
    assert_eq!(plain_path(r"\\?\C:\work\app"), r"C:\work\app");
    assert_eq!(
        plain_path(r"\\?\UNC\server\share\app"),
        r"\\server\share\app"
    );
    assert_eq!(plain_path("/Users/me/app"), "/Users/me/app");
    assert_eq!(plain_path(r"\\?\Volume{x}\app"), r"\\?\Volume{x}\app");
}

#[test]
fn same_dir_ignores_trailing_separators_only() {
    assert!(same_dir("/a/repo", "/a/repo/"));
    assert!(same_dir(r"C:\work\app\", r"C:\work\app"));
    assert!(!same_dir("/a/repo", "/a/repo2"));
    assert!(!same_dir("/a/Repo", "/a/repo"));
}

#[test]
fn images_are_known_by_extension_in_any_case() {
    for name in ["a.png", "b.JPG", "c.jpeg", "d.heic", "e.WebP", "f.tiff"] {
        assert!(is_image(Path::new(name)), "{name}");
    }
    for name in ["a.md", "b.rs", "png", "c.png.txt", "d"] {
        assert!(!is_image(Path::new(name)), "{name}");
    }
}
