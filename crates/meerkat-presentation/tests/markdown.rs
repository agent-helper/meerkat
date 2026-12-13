use meerkat_presentation::highlight::Token;
use meerkat_presentation::markdown::{
    Alignment, Block, Callout, Item, Span, parse, plain_text, without_annotations,
};

fn text(s: &str) -> Span {
    Span::plain(s)
}

#[test]
fn paragraphs_and_headings_keep_inline_styles() {
    let blocks = parse(
        "# Title `x`\n\nHello **bold** *it* ~~old~~ `code` [link](https://a.b)\nnext line  \nbreak",
    );
    assert_eq!(
        blocks,
        vec![
            Block::Heading {
                level: 1,
                spans: vec![
                    text("Title "),
                    Span {
                        code: true,
                        ..text("x")
                    }
                ],
            },
            Block::Paragraph(vec![
                text("Hello "),
                Span {
                    strong: true,
                    ..text("bold")
                },
                text(" "),
                Span {
                    emphasis: true,
                    ..text("it")
                },
                text(" "),
                Span {
                    strike: true,
                    ..text("old")
                },
                text(" "),
                Span {
                    code: true,
                    ..text("code")
                },
                text(" "),
                Span {
                    link: Some("https://a.b".into()),
                    ..text("link")
                },
                text(" next line\nbreak"),
            ]),
        ]
    );
}

#[test]
fn nested_ordered_and_task_lists() {
    let blocks = parse("3. three\n4. four\n   - nested\n\n- [x] done\n- [ ] todo\n");
    assert_eq!(
        blocks,
        vec![
            Block::List {
                start: Some(3),
                items: vec![
                    Item {
                        checked: None,
                        blocks: vec![Block::Paragraph(vec![text("three")])],
                    },
                    Item {
                        checked: None,
                        blocks: vec![
                            Block::Paragraph(vec![text("four")]),
                            Block::List {
                                start: None,
                                items: vec![Item {
                                    checked: None,
                                    blocks: vec![Block::Paragraph(vec![text("nested")])],
                                }],
                            },
                        ],
                    },
                ],
            },
            Block::List {
                start: None,
                items: vec![
                    Item {
                        checked: Some(true),
                        blocks: vec![Block::Paragraph(vec![text("done")])],
                    },
                    Item {
                        checked: Some(false),
                        blocks: vec![Block::Paragraph(vec![text("todo")])],
                    },
                ],
            },
        ]
    );
}

#[test]
fn code_blocks_keep_language_and_raw_text() {
    assert_eq!(
        parse("```rust title\nfn a() {}\n  let x = 1;\n```\n\n    indented\n"),
        vec![
            Block::Code {
                language: "rust".into(),
                text: "fn a() {}\n  let x = 1;".into(),
                tokens: vec![
                    (0..2, Token::Keyword),
                    (3..4, Token::Function),
                    (12..15, Token::Keyword),
                    (20..21, Token::Number),
                ],
            },
            Block::Code {
                language: String::new(),
                text: "indented".into(),
                tokens: vec![],
            },
        ]
    );
}

#[test]
fn unterminated_fence_runs_to_end_of_message() {
    assert_eq!(
        parse("before\n\n```\nlet a = 1;\n**not bold**"),
        vec![
            Block::Paragraph(vec![text("before")]),
            Block::Code {
                language: String::new(),
                text: "let a = 1;\n**not bold**".into(),
                tokens: vec![],
            },
        ]
    );
}

#[test]
fn tables_quotes_rules_and_images() {
    let blocks = parse(
        "| A | **B** |\n|---|:-:|\n| 1 | `2` |\n| 3 |\n\n> quoted *text*\n\n---\n\n![alt text](x.png)",
    );
    assert_eq!(
        blocks,
        vec![
            Block::Table {
                alignments: vec![Alignment::Left, Alignment::Center],
                header: vec![
                    vec![text("A")],
                    vec![Span {
                        strong: true,
                        ..text("B")
                    }],
                ],
                rows: vec![
                    vec![
                        vec![text("1")],
                        vec![Span {
                            code: true,
                            ..text("2")
                        }],
                    ],
                    vec![vec![text("3")], vec![]],
                ],
            },
            Block::Quote {
                callout: None,
                blocks: vec![Block::Paragraph(vec![
                    text("quoted "),
                    Span {
                        emphasis: true,
                        ..text("text")
                    },
                ])],
            },
            Block::Rule,
            Block::Paragraph(vec![Span {
                link: Some("x.png".into()),
                ..text("alt text")
            }]),
        ]
    );
}

#[test]
fn table_columns_keep_their_alignment() {
    let blocks = parse("| a | b | c | d |\n|:--|:-:|--:|---|\n| 1 | 2 | 3 | 4 |");
    let [Block::Table { alignments, .. }] = blocks.as_slice() else {
        panic!("{blocks:?}");
    };
    assert_eq!(
        alignments,
        &[
            Alignment::Left,
            Alignment::Center,
            Alignment::Right,
            Alignment::Left
        ]
    );
}

#[test]
fn gfm_alerts_become_callouts_and_lose_their_marker() {
    assert_eq!(
        parse("> [!WARNING]\n> Careful\n\n> [!TIP]\n> Try"),
        vec![
            Block::Quote {
                callout: Some(Callout::Warning),
                blocks: vec![Block::Paragraph(vec![text("Careful")])],
            },
            Block::Quote {
                callout: Some(Callout::Tip),
                blocks: vec![Block::Paragraph(vec![text("Try")])],
            },
        ]
    );
}

#[test]
fn raw_html_and_cjk_stay_visible_as_text() {
    assert_eq!(
        parse("<div>原样</div>\n\n中文 <b>粗</b> mixed"),
        vec![
            Block::Paragraph(vec![text("<div>原样</div>")]),
            Block::Paragraph(vec![text("中文 <b>粗</b> mixed")]),
        ]
    );
}

#[test]
fn blank_messages_have_no_blocks() {
    assert!(parse("").is_empty());
    assert!(parse("  \n\n").is_empty());
}

#[test]
fn email_autolinks_get_mailto() {
    let blocks = parse("write <x@y.z>");
    let Block::Paragraph(spans) = &blocks[0] else {
        panic!("{blocks:?}")
    };
    assert_eq!(spans[1].link.as_deref(), Some("mailto:x@y.z"));
}

#[test]
fn claude_desktop_session_links_are_plain_text() {
    let blocks = parse("[protobuf 阶段](#local_c45e631b) 已开始，见 [这里](#notes)");
    let Block::Paragraph(spans) = &blocks[0] else {
        panic!("{blocks:?}")
    };
    assert_eq!(spans[0], text("protobuf 阶段 已开始，见 "));
    assert_eq!(spans[1].link.as_deref(), Some("#notes"));
}

#[test]
fn bare_urls_link_to_themselves() {
    let blocks = parse(
        "# See https://a.b\n\nOpen **https://c.d/e_f_g**, not `https://code.x` nor [this](https://x.y).\n\n| a |\n|---|\n| https://t.u |",
    );
    let link = |url: &str| Span {
        link: Some(url.into()),
        ..text(url)
    };
    assert_eq!(
        blocks,
        vec![
            Block::Heading {
                level: 1,
                spans: vec![text("See "), link("https://a.b")],
            },
            Block::Paragraph(vec![
                text("Open "),
                Span {
                    strong: true,
                    ..link("https://c.d/e_f_g")
                },
                text(", not "),
                Span {
                    code: true,
                    ..text("https://code.x")
                },
                text(" nor "),
                Span {
                    link: Some("https://x.y".into()),
                    ..text("this")
                },
                text("."),
            ]),
            Block::Table {
                alignments: vec![Alignment::Left],
                header: vec![vec![text("a")]],
                rows: vec![vec![vec![link("https://t.u")]]],
            },
        ]
    );
}

#[test]
fn codex_annotation_directives_become_their_own_spans() {
    let note = |n: u32| Span {
        annotation: Some(n),
        ..text(&format!(":codex-annotation{{index=\"{n}\"}}"))
    };
    assert_eq!(
        parse(
            ":codex-annotation{index=\"1\"} `--bin x` is **the target**, see :codex-annotation{index=\"12\"}."
        ),
        vec![Block::Paragraph(vec![
            note(1),
            text(" "),
            Span {
                code: true,
                ..text("--bin x")
            },
            text(" is "),
            Span {
                strong: true,
                ..text("the target")
            },
            text(", see "),
            note(12),
            text("."),
        ])]
    );
    // In a heading, a table and a list item too, beside a URL.
    let blocks = parse(
        "## :codex-annotation{index=\"2\"} Why\n\n| a |\n|---|\n| :codex-annotation{index=\"3\"} |\n\n\
         - :codex-annotation{index=\"4\"} https://a.b",
    );
    let Block::Heading { spans, .. } = &blocks[0] else {
        panic!("{blocks:?}")
    };
    assert_eq!(spans, &[note(2), text(" Why")]);
    let Block::Table { rows, .. } = &blocks[1] else {
        panic!("{blocks:?}")
    };
    assert_eq!(rows[0][0], [note(3)]);
    let Block::List { items, .. } = &blocks[2] else {
        panic!("{blocks:?}")
    };
    assert_eq!(
        items[0].blocks,
        [Block::Paragraph(vec![
            note(4),
            text(" "),
            Span {
                link: Some("https://a.b".into()),
                ..text("https://a.b")
            },
        ])]
    );
}

#[test]
fn codex_annotation_directives_stay_text_where_they_name_none() {
    for markdown in [
        // In code they are what the reply quotes.
        "`:codex-annotation{index=\"1\"}`",
        // Not an index Codex would name.
        ":codex-annotation{index=\"0\"}",
        ":codex-annotation{index=\"01\"}",
        ":codex-annotation{index=\"x\"}",
        ":codex-annotation{index=\"1\" extra}",
        ":codex-annotation{index=\"1\"",
        ":codex-annotation",
    ] {
        let blocks = parse(markdown);
        let Block::Paragraph(spans) = &blocks[0] else {
            panic!("{blocks:?}")
        };
        assert!(
            spans.iter().all(|span| span.annotation.is_none()),
            "{markdown}: {spans:?}"
        );
    }
}

#[test]
fn previews_drop_codex_annotation_directives() {
    assert_eq!(
        without_annotations(
            ":codex-annotation{index=\"1\"} `--bin` names a target; :codex-annotation{index=\"2\"}"
        ),
        " `--bin` names a target; "
    );
    let kept = ":codex-annotation{index=\"0\"} stays";
    assert_eq!(without_annotations(kept), kept);
    assert!(matches!(
        without_annotations("plain"),
        std::borrow::Cow::Borrowed("plain")
    ));
}

#[test]
fn plain_text_keeps_the_words_and_drops_the_marks() {
    let reply = "切换 Agent 后，最近会话会**同步刷新**。\n\n## 检查项\n1. 侧栏按 `今天` 分组\n- [x] 代码块可复制\n- [ ] 表格不溢出\n\n| 项目 | 状态 |\n|---|---|\n| 字体 | 苹方 |\n\n> 引用内容\n\n```rust\nfn main() {}\n```";
    assert_eq!(
        plain_text(reply),
        "切换 Agent 后，最近会话会同步刷新。 检查项 侧栏按 今天 分组 代码块可复制 表格不溢出 引用内容"
    );
    assert_eq!(plain_text("  "), "");
    assert_eq!(plain_text("just words"), "just words");
}
