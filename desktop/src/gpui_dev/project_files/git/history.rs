use super::*;
use crate::project_files::git::history::{self as repository, Commit, Page};
use gpui_kit::base::{VirtualListScrollHandle, v_virtual_list};

pub(super) fn open(root: PathBuf, locale: Locale, window: &mut Window, cx: &mut App) {
    let history = cx.new(|cx| {
        let mut history = History {
            root,
            locale,
            offset: 0,
            page: Load::Loading,
            commit: None,
            file: None,
            pending: None,
            sizes: Rc::default(),
            cursor: 0,
            focus: cx.focus_handle(),
            scroll: VirtualListScrollHandle::new(),
            revision: 0,
        };
        history.load_page(None, 0, cx);
        history
    });
    let focus = history.read(cx).focus.clone();
    window.open_dialog(cx, move |dialog, window, _| {
        dialog
            .title(locale.text("Commit history", "提交历史"))
            .width((window.viewport_size().width - px(32.)).min(px(860.)))
            .child(history.clone())
    });
    window.defer(cx, move |window, cx| window.focus(&focus, cx));
}

struct ChangedFiles {
    index: usize,
    commit: Commit,
    files: Load<Vec<(char, PathBuf)>>,
}

struct FileDiff {
    path: PathBuf,
    content: Load<DiffContent>,
    selection: Option<Rc<super::super::SourceSelection>>,
    scroll: UniformListScrollHandle,
}

struct History {
    root: PathBuf,
    locale: Locale,
    offset: usize,
    page: Load<Page>,
    commit: Option<ChangedFiles>,
    file: Option<FileDiff>,
    pending: Option<Task<()>>,
    sizes: Rc<Vec<Size<Pixels>>>,
    cursor: usize,
    focus: FocusHandle,
    scroll: VirtualListScrollHandle,
    revision: u64,
}

impl History {
    fn list_size(&mut self, count: usize) {
        self.sizes = Rc::new(vec![size(px(0.), px(32.)); count]);
        self.cursor = 0;
        self.scroll = VirtualListScrollHandle::new();
    }

    fn load_page(&mut self, head: Option<String>, offset: usize, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let read =
            cx.background_spawn(async move { repository::page(&root, head.as_deref(), offset) });
        self.offset = offset;
        self.page = Load::Loading;
        self.list_size(0);
        self.pending = Some(cx.spawn(async move |view, cx| {
            let result = read.await;
            let _ = view.update(cx, |view, cx| {
                view.list_size(result.as_ref().map_or(0, |page| page.commits.len()));
                view.page = result.into();
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn open_commit(&mut self, commit: Commit, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let id = commit.id.clone();
        let read = cx.background_spawn(async move { repository::files(&root, &id) });
        self.commit = Some(ChangedFiles {
            index: self.cursor,
            commit,
            files: Load::Loading,
        });
        self.list_size(0);
        self.pending = Some(cx.spawn(async move |view, cx| {
            let result = read.await;
            let _ = view.update(cx, |view, cx| {
                view.list_size(result.as_ref().map_or(0, Vec::len));
                if let Some(detail) = &mut view.commit {
                    detail.files = result.into();
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn open_file(&mut self, id: String, path: PathBuf, cx: &mut Context<Self>) {
        let root = self.root.clone();
        self.revision += 1;
        self.file = Some(FileDiff {
            path: path.clone(),
            content: Load::Loading,
            selection: None,
            scroll: UniformListScrollHandle::new(),
        });
        let read = cx.background_spawn(async move {
            repository::diff(&root, &id, &path).map(|patch| parse_patch(patch, &path))
        });
        self.pending = Some(cx.spawn(async move |view, cx| {
            let result = read.await;
            let _ = view.update(cx, |view, cx| {
                if let Some(file) = &mut view.file {
                    if let Ok(DiffContent::Parsed(parsed)) = &result
                        && !parsed.text.is_empty()
                    {
                        file.selection =
                            Some(super::super::SourceSelection::new(parsed.text.clone(), cx));
                    }
                    file.content = result.into();
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        self.pending = None;
        if self.file.take().is_none()
            && let Some(detail) = self.commit.take()
            && let Load::Ready(page) = &self.page
        {
            self.list_size(page.commits.len());
            self.cursor = detail.index;
            self.scroll
                .scroll_to_item(self.cursor, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    fn select(&mut self, i: usize, cx: &mut Context<Self>) {
        self.cursor = i;
        if let Some(detail) = &self.commit {
            if let Load::Ready(files) = &detail.files
                && let Some((_, path)) = files.get(i)
            {
                self.open_file(detail.commit.id.clone(), path.clone(), cx);
            }
        } else if let Load::Ready(page) = &self.page
            && let Some(commit) = page.commits.get(i)
        {
            self.open_commit(commit.clone(), cx);
        }
    }

    fn rows(&self, cx: &mut Context<Self>) -> AnyElement {
        let list = v_virtual_list(
            cx.entity(),
            "history-list",
            self.sizes.clone(),
            |view, range, _, cx| {
                range
                    .filter_map(|i| {
                        let (id, label, contents) = if let Some(detail) = &view.commit {
                            let Load::Ready(files) = &detail.files else {
                                return None;
                            };
                            let (status, path) = files.get(i)?;
                            (
                                ElementId::from(Arc::<Path>::from(path.as_path())),
                                format!("{status} {}", path.display()),
                                h_flex()
                                    .gap_2()
                                    .min_w_0()
                                    .child(super::badge(*status, cx))
                                    .child(div().truncate().child(path.display().to_string())),
                            )
                        } else {
                            let Load::Ready(page) = &view.page else {
                                return None;
                            };
                            let commit = page.commits.get(i)?;
                            (
                                ElementId::from(SharedString::from(commit.id.clone())),
                                format!(
                                    "{}   {}   {}   {}",
                                    &commit.id[..8],
                                    commit.subject,
                                    commit.author,
                                    commit.date
                                ),
                                h_flex()
                                    .gap_2()
                                    .w_full()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .font_family(monospace_font())
                                            .child(commit.id[..8].to_owned()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .child(commit.subject.clone()),
                                    )
                                    .child(
                                        div()
                                            .max_w(px(120.))
                                            .truncate()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(commit.author.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(commit.date.clone()),
                                    ),
                            )
                        };
                        Some(
                            sidebar_row_button(id, i == view.cursor, cx)
                                .accessibility_label(label.clone())
                                .child(contents)
                                .tooltip(label)
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    window.focus(&view.focus, cx);
                                    view.select(i, cx);
                                })),
                        )
                    })
                    .collect()
            },
        )
        .track_scroll(&self.scroll)
        .size_full();
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(list)
            .child(Scrollbar::vertical(&self.scroll))
            .into_any_element()
    }

    fn body(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(file) = &self.file {
            return render_patch_content(
                self.locale,
                &file.content,
                &file.path,
                self.revision,
                file.selection.clone(),
                &file.scroll,
                cx,
            );
        }
        let message = if let Some(detail) = &self.commit {
            match &detail.files {
                Load::Loading => self
                    .locale
                    .text("Loading changed files…", "正在读取变更文件…"),
                Load::Failed(error) => return div().child(error.to_string()).into_any_element(),
                Load::Ready(files) if files.is_empty() => {
                    self.locale.text("No changed files", "没有变更文件")
                }
                Load::Ready(_) => return self.rows(cx),
            }
        } else {
            match &self.page {
                Load::Loading => self.locale.text("Loading commits…", "正在读取提交…"),
                Load::Failed(error) => return div().child(error.to_string()).into_any_element(),
                Load::Ready(page) if page.commits.is_empty() => {
                    self.locale.text("No commits", "没有提交")
                }
                Load::Ready(_) => return self.rows(cx),
            }
        };
        div()
            .p_2()
            .text_color(cx.theme().muted_foreground)
            .child(message)
            .into_any_element()
    }
}

impl Render for History {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = self
            .file
            .as_ref()
            .map(|file| file.path.display().to_string())
            .or_else(|| {
                self.commit
                    .as_ref()
                    .map(|detail| format!("{}   {}", &detail.commit.id[..8], detail.commit.subject))
            })
            .unwrap_or_else(|| self.root.display().to_string());
        let mut header = h_flex().gap_2();
        if self.commit.is_some() {
            header = header.child(
                small_action_button("history-back", cx)
                    .label(self.locale.text("Back", "返回"))
                    .on_click(cx.listener(|view, _, window, cx| {
                        window.focus(&view.focus, cx);
                        view.back(cx);
                    })),
            );
        }
        header = header.child(div().min_w_0().flex_1().truncate().child(label));
        if self.commit.is_none()
            && let Load::Ready(page) = &self.page
        {
            for (forward, label, enabled) in [
                (
                    false,
                    self.locale.text("Previous", "上一页"),
                    self.offset > 0,
                ),
                (true, self.locale.text("Next", "下一页"), page.more),
            ] {
                let head = page.head.clone();
                let offset = if forward {
                    self.offset.saturating_add(repository::PAGE_SIZE)
                } else {
                    self.offset.saturating_sub(repository::PAGE_SIZE)
                };
                header = header.child(
                    small_action_button(
                        if forward {
                            "history-next"
                        } else {
                            "history-previous"
                        },
                        cx,
                    )
                    .label(label)
                    .disabled(!enabled)
                    .on_click(cx.listener(move |view, _, window, cx| {
                        window.focus(&view.focus, cx);
                        view.load_page(head.clone(), offset, cx);
                    })),
                );
            }
        }
        v_flex()
            .id("commit-history")
            .track_focus(&self.focus)
            .h((window.viewport_size().height * 0.65).min(px(580.)))
            .min_h_0()
            .min_w_0()
            .gap_2()
            .text_sm()
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                if !view.focus.is_focused(window)
                    || view.file.is_some()
                    || view.sizes.is_empty()
                    || event.keystroke.modifiers != Modifiers::default()
                {
                    return;
                }
                let len = view.sizes.len();
                match event.keystroke.key.as_str() {
                    "home" => view.cursor = 0,
                    "end" => view.cursor = len - 1,
                    "up" => view.cursor = view.cursor.saturating_sub(1),
                    "down" => view.cursor = (view.cursor + 1).min(len - 1),
                    "enter" => {
                        view.select(view.cursor, cx);
                        cx.stop_propagation();
                        return;
                    }
                    _ => return,
                }
                view.scroll
                    .scroll_to_item(view.cursor, ScrollStrategy::Nearest);
                cx.stop_propagation();
                cx.notify();
            }))
            .child(header)
            .child(self.body(cx))
    }
}
