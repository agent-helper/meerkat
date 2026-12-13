use meerkat_presentation::links::{
    FileLink, Lines, Reach, Suspicion, Target, bare_urls, classify, reach, suspicions,
};

fn file(path: &str, whole: &str, lines: Option<(usize, usize)>) -> Target {
    Target::File(FileLink {
        path: path.into(),
        whole: whole.into(),
        lines: lines.map(|(start, end)| Lines { start, end }),
    })
}

#[test]
fn classifies_link_targets() {
    for (target, expected) in [
        ("https://a.b/c", Target::Web),
        ("HTTP://a.b", Target::Web),
        ("mailto:x@y.z", Target::Mail),
        ("#section", Target::Other),
        ("", Target::Other),
        ("vscode://file/a", Target::Other),
        ("crate::state::ImageJob", Target::Other),
        ("Self::reread", Target::Other),
        ("javascript:alert(1)", Target::Other),
        ("docs/a.md", file("docs/a.md", "docs/a.md", None)),
        (
            "/abs/app.py:12",
            file("/abs/app.py", "/abs/app.py:12", Some((12, 12))),
        ),
        (
            "src/a.rs:42:5",
            file("src/a.rs", "src/a.rs:42:5", Some((42, 42))),
        ),
        (
            "src/a.rs:42-51",
            file("src/a.rs", "src/a.rs:42-51", Some((42, 51))),
        ),
        ("src/a.rs#L42", file("src/a.rs", "src/a.rs", Some((42, 42)))),
        (
            "src/a.rs#L42-L51",
            file("src/a.rs", "src/a.rs", Some((42, 51))),
        ),
        (
            "src/a.rs#L42C5",
            file("src/a.rs", "src/a.rs", Some((42, 42))),
        ),
        ("a.rs:42", file("a.rs", "a.rs:42", Some((42, 42)))),
        (
            "docs/x.md#heading",
            file("docs/x.md", "docs/x.md#heading", None),
        ),
        ("C#/x.cs", file("C", "C#/x.cs", None)),
        ("file://server/share/x", Target::Other),
        ("my%20file.md", file("my file.md", "my file.md", None)),
        ("%E8%AE%BE%E8%AE%A1.md", file("设计.md", "设计.md", None)),
        ("file:///tmp/a.txt", file("/tmp/a.txt", "/tmp/a.txt", None)),
        (
            "file://localhost/tmp/a.txt",
            file("/tmp/a.txt", "/tmp/a.txt", None),
        ),
        ("~/notes.md", file("~/notes.md", "~/notes.md", None)),
        (
            "C:\\repo\\main.rs:12",
            file("C:\\repo\\main.rs", "C:\\repo\\main.rs:12", Some((12, 12))),
        ),
    ] {
        assert_eq!(classify(target), expected, "{target}");
    }
}

#[test]
fn tells_where_web_links_reach() {
    for (url, expected) in [
        ("http://localhost:5173/", Some(Reach::Loopback)),
        ("http://app.localhost", Some(Reach::Loopback)),
        ("http://127.0.0.1:8080", Some(Reach::Loopback)),
        ("http://[::1]:3000", Some(Reach::Loopback)),
        ("http://10.0.0.42", Some(Reach::Lan)),
        ("http://10.0.0.5", Some(Reach::Lan)),
        ("http://172.20.1.1", Some(Reach::Lan)),
        ("http://172.32.0.1", Some(Reach::Public)),
        ("http://pi.local:8000", Some(Reach::Lan)),
        ("http://[fe80::1]", Some(Reach::Lan)),
        ("https://user@docs.rs/x", Some(Reach::Public)),
        ("mailto:x@y.z", None),
        ("docs/a.md", None),
    ] {
        assert_eq!(reach(url), expected, "{url}");
    }
}

#[test]
fn flags_suspicious_web_links() {
    assert_eq!(suspicions("docs", "https://docs.rs"), []);
    assert_eq!(suspicions("github.com/foo", "https://github.com/foo"), []);
    assert_eq!(suspicions("github.com", "https://docs.github.com/x"), []);
    assert_eq!(suspicions("www.rust-lang.org", "https://rust-lang.org"), []);
    assert_eq!(
        suspicions("github.com/foo", "https://evil.example/foo"),
        [Suspicion::TextMismatch]
    );
    assert_eq!(
        suspicions("x", "https://xn--80ak6aa92e.com"),
        [Suspicion::Idn]
    );
    assert_eq!(suspicions("x", "http://8.8.8.8/a"), [Suspicion::PublicIp]);
    assert_eq!(suspicions("x", "http://192.168.1.2/a"), []);
}

#[test]
fn finds_bare_web_urls_in_text() {
    fn found(text: &str) -> Vec<&str> {
        bare_urls(text)
            .into_iter()
            .map(|range| &text[range])
            .collect()
    }
    assert_eq!(
        found("see https://a.b/c and HTTP://x.y"),
        ["https://a.b/c", "HTTP://x.y"]
    );
    assert_eq!(
        found("https://a.b/c?q=1&r=2#top"),
        ["https://a.b/c?q=1&r=2#top"]
    );
    // Punctuation ending a sentence and brackets left unopened stay out.
    assert_eq!(found("Go to https://a.b/c."), ["https://a.b/c"]);
    assert_eq!(found("(see https://a.b/c), then"), ["https://a.b/c"]);
    assert_eq!(found("**https://a.b**!"), ["https://a.b"]);
    assert_eq!(
        found("https://en.wikipedia.org/wiki/Rust_(programming_language)"),
        ["https://en.wikipedia.org/wiki/Rust_(programming_language)"]
    );
    // Chinese running on after a URL, full-width punctuation included, is not part of it.
    assert_eq!(found("打开https://a.b/c查看"), ["https://a.b/c"]);
    assert_eq!(found("（https://a.b）。"), ["https://a.b"]);
    assert_eq!(
        found("<https://a.b> `https://c.d`"),
        ["https://a.b", "https://c.d"]
    );
    assert_eq!(found(r#"href="https://a.b""#), ["https://a.b"]);
    // A scheme alone, with no host, or inside a word is not a link.
    assert!(found("http:// and https://. and xhttps://a.b and ftp://a.b").is_empty());
    assert!(found("plain text").is_empty());
}
