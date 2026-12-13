use crate::state::{Preview, PreviewContent as Content, PreviewPanel};
use crate::system::{self, App, Editor, Opener};
use meerkat_presentation::{
    language::Locale,
    links::{Lines, Target, classify},
};
use std::path::Path;
const MAX_LINE_CHARS: usize = 2000;
pub(crate) fn line_text<'t>(text: &'t str, starts: &[usize], index: usize) -> &'t str {
    let start = starts.get(index).copied().unwrap_or(text.len());
    let end = starts.get(index + 1).copied().unwrap_or(text.len());
    let line = &text[start..end];
    let line = line.strip_suffix('\n').unwrap_or(line);
    let line = line.strip_suffix('\r').unwrap_or(line);
    match line.char_indices().nth(MAX_LINE_CHARS) {
        Some((cut, _)) => &line[..cut],
        None => line,
    }
}

/// Choose the row the virtual list measures, using the displayed monospace columns.
pub(crate) fn widest_line(text: &str, starts: &[usize]) -> Option<usize> {
    (0..starts.len())
        .max_by_key(|&index| unicode_width::UnicodeWidthStr::width(line_text(text, starts, index)))
}

pub(crate) fn line_notice(
    lines: Option<Lines>,
    line_count: usize,
    truncated: bool,
    locale: Locale,
) -> Option<String> {
    let line = lines?.start;
    if line <= line_count {
        return None;
    }
    Some(match (truncated, locale) {
        (true, Locale::Chinese) => format!("第 {line} 行超出已读取的范围"),
        (true, Locale::English) => format!("Line {line} is past what was read"),
        (false, Locale::Chinese) => format!("文件只有 {line_count} 行"),
        (false, Locale::English) => format!("The file has only {line_count} lines"),
    })
}

pub(crate) fn title(panel: &PreviewPanel, cwd: &str) -> (String, String) {
    // Until it is read, the file is what the link names, decoded.
    let path = match (&panel.preview, classify(&panel.target)) {
        (Some(preview), _) => preview.path.clone(),
        (None, Target::File(link)) => link.path,
        (None, _) => panel.target.clone(),
    };
    let shown = super::progress::shown_path(&path, cwd);
    match shown.rsplit_once(['/', '\\']) {
        Some((dir, name)) => (name.to_owned(), dir.to_owned()),
        None => (shown, String::new()),
    }
}

pub(crate) fn offered<'a>(preview: &Preview, apps: &'a [App]) -> Vec<&'a App> {
    let text = matches!(
        preview.content,
        Content::Markdown { .. } | Content::Text { .. }
    );
    let folder = matches!(preview.content, Content::Directory);
    let views = match preview.content {
        Content::Image(_) => true,
        Content::Directory | Content::Missing | Content::Failed(_) => false,
        _ => system::views_by_default(Path::new(&preview.path)),
    };
    let read = !matches!(preview.content, Content::Missing | Content::Failed(_));
    apps.iter()
        .filter(|app| match app.opener {
            Opener::Editor(Editor::NotepadPlusPlus | Editor::System) => text,
            Opener::Editor(_) => text || folder,
            Opener::DefaultApp => views,
            Opener::Terminal => read,
            Opener::Reveal => false,
        })
        .collect()
}

pub(crate) fn primary(offered: &[&App], chosen: Option<Opener>) -> Opener {
    let openers = || offered.iter().map(|app| app.opener);
    chosen
        .filter(|&chosen| openers().any(|opener| opener == chosen))
        .or_else(|| openers().find(|&opener| opener != Opener::Terminal))
        .unwrap_or(Opener::Reveal)
}

pub(crate) fn reveal_label(locale: Locale) -> &'static str {
    if cfg!(target_os = "windows") {
        locale.text("Show in Explorer", "在资源管理器中显示")
    } else {
        locale.text("Show in Finder", "在 Finder 中显示")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_presentation::highlight::Token;
    use std::sync::Arc;
    fn panel(preview: Preview, line_starts: Vec<usize>) -> PreviewPanel {
        PreviewPanel {
            request: 1,
            host_id: crate::state::fixtures::host(),
            session: crate::state::fixtures::address("s"),
            ticket: None,
            image_ticket: None,
            target: "x".into(),
            base: "/p".into(),
            preview: Some(Arc::new(preview)),
            line_starts,
            source: false,
            back: Vec::new(),
        }
    }

    fn text(text: String, tokens: Vec<(std::ops::Range<usize>, Token)>) -> Preview {
        Preview {
            path: "/p/a.js".into(),
            lines: None,
            content: Content::Text {
                text,
                tokens,
                truncated: false,
                large_markdown: false,
            },
        }
    }

    fn found(openers: &[Opener]) -> Vec<App> {
        openers
            .iter()
            .map(|&opener| App { opener, icon: None })
            .collect()
    }

    fn at(path: &str, content: Content) -> Preview {
        Preview {
            path: path.into(),
            lines: None,
            content,
        }
    }
    #[test]
    fn the_open_menu_offers_what_suits_the_file() {
        use Editor::{System, VsCode, Zed};
        let apps = found(&[
            Opener::Editor(VsCode),
            Opener::Editor(Zed),
            Opener::Editor(System),
            Opener::DefaultApp,
            Opener::Terminal,
        ]);
        let offers = |preview: Preview| -> Vec<Opener> {
            offered(&preview, &apps)
                .into_iter()
                .map(|app| app.opener)
                .collect()
        };
        let editors = [VsCode, Zed, System].map(Opener::Editor);
        let markdown = Content::Markdown {
            text: String::new(),
            blocks: Vec::new(),
        };
        let script = text(String::new(), Vec::new()).content;
        // Text goes to the editors; the default app only views what it cannot run.
        let mut all = editors.to_vec();
        all.extend([Opener::DefaultApp, Opener::Terminal]);
        assert_eq!(offers(at("/p/a.md", markdown)), all);
        let mut code = editors.to_vec();
        code.push(Opener::Terminal);
        assert_eq!(offers(at("/p/run.command", script)), code);
        // A folder opens in the editors that open folders.
        assert_eq!(
            offers(at("/p/src", Content::Directory)),
            [
                Opener::Editor(VsCode),
                Opener::Editor(Zed),
                Opener::Terminal
            ]
        );
        assert_eq!(
            offers(at("/p/a.png", Content::Image(None))),
            [Opener::DefaultApp, Opener::Terminal]
        );
        assert_eq!(
            offers(at("/p/a.pdf", Content::Binary)),
            [Opener::DefaultApp, Opener::Terminal]
        );
        assert_eq!(offers(at("/p/a.app", Content::Binary)), [Opener::Terminal]);
        assert!(offers(at("/p/gone", Content::Missing)).is_empty());
    }

    #[test]
    fn the_open_button_uses_the_app_last_chosen_where_offered() {
        let apps = found(&[
            Opener::Editor(Editor::VsCode),
            Opener::Editor(Editor::Zed),
            Opener::Terminal,
        ]);
        let all: Vec<&App> = apps.iter().collect();
        let zed = Opener::Editor(Editor::Zed);
        assert_eq!(primary(&all, Some(zed)), zed);
        assert_eq!(primary(&all, Some(Opener::Terminal)), Opener::Terminal);
        assert_eq!(primary(&all, None), Opener::Editor(Editor::VsCode));
        // Chosen for another kind of file, or not installed here.
        assert_eq!(
            primary(&all, Some(Opener::DefaultApp)),
            Opener::Editor(Editor::VsCode)
        );
        // Only a terminal: the button shows the file in its folder.
        assert_eq!(primary(&all[2..], None), Opener::Reveal);
        assert_eq!(primary(&[], None), Opener::Reveal);
    }

    #[test]
    fn titles_read_the_link_until_the_file_is_read() {
        let mut loading = panel(text(String::new(), Vec::new()), vec![0]);
        loading.preview = None;
        loading.target = "docs/my%20file.md:3".into();
        assert_eq!(
            title(&loading, "/p"),
            ("my file.md".to_owned(), "docs".to_owned())
        );
        loading.target = "C:\\repo\\main.rs".into();
        assert_eq!(
            title(&loading, ""),
            ("main.rs".to_owned(), "C:\\repo".to_owned())
        );
    }

    #[test]
    fn lines_drop_their_ending_and_stay_short() {
        let text = "a\r\nb\n";
        let starts = [0, 3];
        assert_eq!(line_text(text, &starts, 0), "a");
        assert_eq!(line_text(text, &starts, 1), "b");
        let long = "x".repeat(MAX_LINE_CHARS + 50) + "\n";
        assert_eq!(line_text(&long, &[0], 0).chars().count(), MAX_LINE_CHARS);
        let wide = "设".repeat(MAX_LINE_CHARS + 1);
        assert_eq!(line_text(&wide, &[0], 0).chars().count(), MAX_LINE_CHARS);
    }

    #[test]
    fn lines_past_the_end_are_told() {
        let lines = |n| Some(Lines { start: n, end: n });
        assert_eq!(line_notice(lines(3), 5, false, Locale::Chinese), None);
        assert_eq!(
            line_notice(lines(9), 5, false, Locale::Chinese).as_deref(),
            Some("文件只有 5 行")
        );
        assert_eq!(
            line_notice(lines(9), 5, true, Locale::Chinese).as_deref(),
            Some("第 9 行超出已读取的范围")
        );
        assert_eq!(line_notice(None, 5, true, Locale::Chinese), None);
    }
}
