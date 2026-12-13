use meerkat_presentation::highlight::{Token, extension, highlight};

/// The colored slices of `code`, in order.
fn colored<'a>(language: &str, code: &'a str) -> Vec<(&'a str, Token)> {
    highlight(language, code)
        .into_iter()
        .map(|(range, token)| (&code[range], token))
        .collect()
}

#[test]
fn rust_keywords_strings_comments_and_numbers() {
    assert_eq!(
        colored(
            "rust",
            "fn main() {\n    let s = \"fn\"; // let\n    let n = 42;\n}"
        ),
        vec![
            ("fn", Token::Keyword),
            ("main", Token::Function),
            ("let", Token::Keyword),
            ("\"fn\"", Token::String),
            ("// let", Token::Comment),
            ("let", Token::Keyword),
            ("42", Token::Number),
        ]
    );
}

#[test]
fn keywords_and_numbers_must_stand_alone() {
    assert_eq!(
        colored("rust", "letter x1 format_fn 0x1F 3.14 1..10"),
        vec![
            ("0x1F", Token::Number),
            ("3.14", Token::Number),
            ("1", Token::Number),
            ("10", Token::Number),
        ]
    );
}

#[test]
fn unknown_or_missing_languages_stay_plain() {
    for language in ["", "text", "console", "brainfuck"] {
        assert!(
            highlight(language, "let x = \"y\"; // z").is_empty(),
            "{language:?}"
        );
    }
}

#[test]
fn info_strings_resolve_case_aliases_and_attributes() {
    for (language, keyword) in [
        ("Rust", "let"),
        ("rust,ignore", "let"),
        ("tsx", "const"),
        ("py", "def"),
        ("zsh", "fi"),
        ("yml", "true"),
        ("json", "null"),
        ("go", "func"),
        ("kotlin", "fun"),
        ("cpp", "template"),
        ("html", "div"),
    ] {
        let code = if language == "html" { "<div>" } else { keyword };
        assert_eq!(
            colored(language, code),
            vec![(keyword, Token::Keyword)],
            "{language:?}"
        );
    }
}

#[test]
fn strings_end_at_the_line_but_block_comments_and_long_strings_do_not() {
    assert_eq!(
        colored("python", "print(\"open\nx = 1"),
        vec![
            ("print", Token::Function),
            ("\"open", Token::String),
            ("1", Token::Number)
        ]
    );
    assert_eq!(
        colored("rust", "/* a\nb */ let"),
        vec![("/* a\nb */", Token::Comment), ("let", Token::Keyword)]
    );
    assert_eq!(
        colored("python", "\"\"\"doc\nstill\"\"\"\ndef f(): pass"),
        vec![
            ("\"\"\"doc\nstill\"\"\"", Token::String),
            ("def", Token::Keyword),
            ("f", Token::Function),
            ("pass", Token::Keyword),
        ]
    );
    assert_eq!(
        colored("ts", "const s = `a\n${b}`;"),
        vec![("const", Token::Keyword), ("`a\n${b}`", Token::String)]
    );
}

#[test]
fn escaped_quotes_stay_inside_the_string() {
    assert_eq!(
        colored("js", r#"x = "a\"b"; y"#),
        vec![(r#""a\"b""#, Token::String)]
    );
}

#[test]
fn hash_comments_need_a_word_boundary() {
    assert_eq!(
        colored("bash", "echo a#b # note"),
        vec![("echo", Token::Keyword), ("# note", Token::Comment)]
    );
}

#[test]
fn rust_char_literals_are_strings_but_lifetimes_are_not() {
    assert_eq!(
        colored(
            "rust",
            "fn f<'a>(c: &'a str) -> bool { c == '\"' || c == '中' }"
        ),
        vec![
            ("fn", Token::Keyword),
            ("'\"'", Token::String),
            ("'中'", Token::String),
        ]
    );
}

#[test]
fn sql_keywords_ignore_case() {
    assert_eq!(
        colored("sql", "SELECT name FROM users where id = 1 -- x"),
        vec![
            ("SELECT", Token::Keyword),
            ("FROM", Token::Keyword),
            ("where", Token::Keyword),
            ("1", Token::Number),
            ("-- x", Token::Comment),
        ]
    );
}

#[test]
fn diff_lines_color_by_their_prefix() {
    assert_eq!(
        colored("diff", "@@ -1 +1 @@\n-old\n+new\n ctx\n"),
        vec![
            ("@@ -1 +1 @@", Token::Keyword),
            ("-old", Token::Removed),
            ("+new", Token::Added),
        ]
    );
}

#[test]
fn non_ascii_text_keeps_ranges_on_char_boundaries() {
    assert_eq!(
        colored("rust", "let s = \"中文\"; // 注释\n变量1 = 'é';"),
        vec![
            ("let", Token::Keyword),
            ("\"中文\"", Token::String),
            ("// 注释", Token::Comment),
            ("'é'", Token::String),
        ]
    );
    // Unterminated input of any shape must not panic.
    for code in ["\"", "'", "'\\", "/*", "\"\\", "r#\"中"] {
        highlight("rust", code);
        highlight("python", code);
    }
}

#[test]
fn file_extensions_follow_the_fence_language() {
    for (language, want) in [
        ("Rust", "rs"),
        ("rust,ignore", "rs"),
        ("typescript", "ts"),
        ("tsx", "tsx"),
        ("python", "py"),
        ("bash", "sh"),
        ("yml", "yaml"),
        ("c#", "cs"),
        ("diff", "diff"),
        ("markdown", "md"),
        // Not colored, but a plain name is a good guess for the editor.
        ("lua", "lua"),
        ("", "txt"),
        // Model output names the file: nothing but a plain name gets through.
        ("../../etc/passwd", "txt"),
        ("a b", "txt"),
        (".bashrc", "txt"),
    ] {
        assert_eq!(extension(language), want, "{language:?}");
    }
}

#[test]
fn calls_and_capitalized_names_color_as_functions_and_types() {
    assert_eq!(
        colored(
            "rust",
            "fn main() { let v: Vec<String> = Vec::new(); println!(\"x\"); if (MAX_SIZE > T) {} }"
        ),
        vec![
            ("fn", Token::Keyword),
            ("main", Token::Function),
            ("let", Token::Keyword),
            ("Vec", Token::Type),
            ("String", Token::Type),
            ("Vec", Token::Type),
            ("new", Token::Function),
            ("println!", Token::Function),
            ("\"x\"", Token::String),
            ("if", Token::Keyword),
        ]
    );
    // Shell arguments and data formats are not code to read that way.
    assert_eq!(
        colored("bash", "echo Hello world(1)"),
        vec![("echo", Token::Keyword), ("1", Token::Number)]
    );
}

#[test]
fn more_languages_are_colored() {
    for (language, code, keyword) in [
        ("lua", "local x = 1", "local"),
        ("php", "function f() {}", "function"),
        ("dockerfile", "FROM rust:1", "FROM"),
        ("makefile", "include a.mk", "include"),
    ] {
        assert_eq!(
            colored(language, code).first(),
            Some(&(keyword, Token::Keyword)),
            "{language:?}"
        );
    }
    // Lua's block comment starts like its line comment.
    assert_eq!(
        colored("lua", "--[[ a\nb ]] local"),
        vec![("--[[ a\nb ]]", Token::Comment), ("local", Token::Keyword)]
    );
}
