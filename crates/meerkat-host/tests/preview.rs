//! The Host's read of the file a link in a message points to, as a client's
//! `ReadFilePreview` has it read off the Host's thread: found, and read unparsed (the client
//! parses and colors it).

use meerkat_host::preview::{MARKDOWN_RENDER_LIMIT, MAX_BYTES, Raw, RawPreview, read_raw};
use meerkat_presentation::links::Lines;
use std::path::Path;

/// A folder holding one of each kind of file the preview tells apart.
fn fixtures() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let put = |name: &str, bytes: &[u8]| {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    };
    put("docs/a.md", b"# A\n\nsee [b](b.md)\n");
    put("src/main.rs", b"fn main() {}\n");
    put("my file.md", b"# spaced\n");
    put("设计.md", "# 设计\n".as_bytes());
    put("pic.png", b"\x89PNG not really");
    put("bin.dat", b"ab\0cd");
    put("Dockerfile", b"FROM rust\n");
    put("odd:12", b"x\n");
    put(
        "big.rs",
        "let x = 1;\n".repeat(MAX_BYTES / 11 + 10).as_bytes(),
    );
    put(
        "big.md",
        "word\n".repeat(MARKDOWN_RENDER_LIMIT / 5 + 2).as_bytes(),
    );
    dir
}

/// Text named as Markdown, which the client renders.
fn markdown(content: &Raw) -> bool {
    matches!(content, Raw::Text { markdown: true, .. })
}

fn base(dir: &Path) -> String {
    dir.to_string_lossy().into_owned()
}

/// `name`'s `/`s in the platform's separator, as `read_raw` gives the path.
fn at(dir: &Path, name: &str) -> String {
    name.split('/')
        .fold(dir.to_path_buf(), |path, part| path.join(part))
        .to_string_lossy()
        .into_owned()
}

#[test]
fn reads_markdown_and_code_relative_to_base() {
    let dir = fixtures();
    let preview = read_raw("docs/a.md", &base(dir.path()), None);
    assert_eq!(
        preview,
        RawPreview {
            path: at(dir.path(), "docs/a.md"),
            lines: None,
            content: Raw::Text {
                text: "# A\n\nsee [b](b.md)\n".into(),
                language: "md".into(),
                truncated: false,
                markdown: true,
            },
        }
    );

    let preview = read_raw("src/main.rs:1", &base(dir.path()), None);
    assert_eq!(preview.path, at(dir.path(), "src/main.rs"));
    assert_eq!(preview.lines, Some(Lines { start: 1, end: 1 }));
    assert_eq!(
        preview.content,
        Raw::Text {
            text: "fn main() {}\n".into(),
            language: "rs".into(),
            truncated: false,
            markdown: false,
        }
    );

    let absolute = at(dir.path(), "src/main.rs");
    let preview = read_raw(&absolute, "/elsewhere", None);
    assert_eq!(preview.path, absolute);
    assert!(matches!(preview.content, Raw::Text { .. }));
}

#[test]
fn decodes_spaces_and_unicode_and_expands_home() {
    let dir = fixtures();
    for (target, name) in [
        ("my%20file.md", "my file.md"),
        ("%E8%AE%BE%E8%AE%A1.md", "设计.md"),
    ] {
        let preview = read_raw(target, &base(dir.path()), None);
        assert_eq!(preview.path, at(dir.path(), name), "{target}");
        assert!(markdown(&preview.content), "{target}");
    }
    let preview = read_raw("~/docs/a.md", "/elsewhere", Some(dir.path()));
    assert_eq!(preview.path, at(dir.path(), "docs/a.md"));
    assert!(markdown(&preview.content));
}

#[test]
fn tells_what_cannot_be_previewed() {
    let dir = fixtures();
    let content = |target: &str| read_raw(target, &base(dir.path()), None).content;
    assert_eq!(content("pic.png"), Raw::Image);
    assert_eq!(content("bin.dat"), Raw::Binary);
    assert_eq!(content("src"), Raw::Directory);
    assert_eq!(content("./src/../src"), Raw::Directory);
    let missing = read_raw("nope.md", &base(dir.path()), None);
    assert_eq!(missing.path, at(dir.path(), "nope.md"));
    assert_eq!(missing.content, Raw::Missing);
    // A conversation without a folder: a relative link finds nothing.
    let unknown = read_raw("docs/a.md", "", None);
    assert_eq!(unknown.content, Raw::Missing);
    assert!(matches!(content("crate::x"), Raw::Failed(_)));
}

/// A large Markdown file is read whole; that it shows as source is the Host's reply (see
/// `client_deferred::file_previews_are_read_off_the_host_thread`).
#[test]
fn truncates_large_files_and_reads_large_markdown_whole() {
    let dir = fixtures();
    let Raw::Text {
        text, truncated, ..
    } = read_raw("big.rs", &base(dir.path()), None).content
    else {
        panic!("big.rs is text")
    };
    assert!(truncated);
    assert!(text.len() <= MAX_BYTES && text.ends_with('\n'));
    assert_eq!(
        read_raw("big.md", &base(dir.path()), None).content,
        Raw::Text {
            text: "word\n".repeat(MARKDOWN_RENDER_LIMIT / 5 + 2),
            language: "md".into(),
            truncated: false,
            markdown: true,
        }
    );
}

#[test]
fn finds_files_by_name_and_with_colons() {
    let dir = fixtures();
    let docker = read_raw("Dockerfile", &base(dir.path()), None);
    assert!(
        matches!(&docker.content, Raw::Text { language, .. } if language == "dockerfile"),
        "{docker:?}"
    );
    let odd = read_raw("odd:12", &base(dir.path()), None);
    assert_eq!(odd.path, at(dir.path(), "odd:12"));
    assert_eq!(odd.lines, None);
    assert!(matches!(odd.content, Raw::Text { .. }));
}

/// What a link calls an image must be one: opening an image hands it to its default app,
/// which for a `.command` behind the name is Terminal.
#[cfg(unix)]
#[test]
fn image_names_on_other_files_are_not_images() {
    let dir = fixtures();
    std::fs::write(dir.path().join("run.command"), "#!/bin/sh\necho hi\n").unwrap();
    std::os::unix::fs::symlink(dir.path().join("run.command"), dir.path().join("shot.png"))
        .unwrap();
    std::os::unix::fs::symlink(dir.path().join("pic.png"), dir.path().join("alias.png")).unwrap();
    assert!(matches!(
        read_raw("shot.png", &base(dir.path()), None).content,
        Raw::Text { .. }
    ));
    assert_eq!(
        read_raw("alias.png", &base(dir.path()), None).content,
        Raw::Image
    );
}

#[test]
fn names_with_a_hash_are_found_whole() {
    let dir = fixtures();
    std::fs::create_dir_all(dir.path().join("notes")).unwrap();
    std::fs::write(dir.path().join("notes/#42.md"), "# 42\n").unwrap();
    let preview = read_raw("notes/#42.md", &base(dir.path()), None);
    assert_eq!(preview.path, at(dir.path(), "notes/#42.md"));
    assert!(markdown(&preview.content));
    // A real fragment still opens the file it follows.
    let heading = read_raw("docs/a.md#a", &base(dir.path()), None);
    assert_eq!(heading.path, at(dir.path(), "docs/a.md"));
}

#[test]
fn angle_bracket_links_open_the_spaced_file() {
    let dir = fixtures();
    let blocks = meerkat_presentation::markdown::parse("see [it](<my file.md>)");
    let meerkat_presentation::markdown::Block::Paragraph(spans) = &blocks[0] else {
        panic!("{blocks:?}")
    };
    let target = spans[1].link.as_deref().unwrap();
    let preview = read_raw(target, &base(dir.path()), None);
    assert_eq!(preview.path, at(dir.path(), "my file.md"));
    assert!(markdown(&preview.content));
}

/// Opening a pipe waits for a writer: the read would never end.
#[cfg(unix)]
#[test]
fn pipes_and_other_special_files_are_not_read() {
    let dir = fixtures();
    let fifo = dir.path().join("pipe");
    let made = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap();
    assert!(made.success());
    assert!(matches!(
        read_raw("pipe", &base(dir.path()), None).content,
        Raw::Failed(_)
    ));
}
