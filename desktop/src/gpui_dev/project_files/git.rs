mod history;
use super::{
    Action as BrowserAction, Browser, Load, color, empty_state, files, mini_icon_button, palette,
    sidebar_row_button, small_action_button,
};
use crate::gpui_dev::monospace_font;
use crate::project_files::git::{
    self, Change, ChangeGroup, Diff, DiffLineKind, DiffRow, Operation, ParsedDiff, Patch, Snapshot,
};
use gpui_kit::{
    assets::IconName,
    base::{Selectable, TestSupportExt, h_flex, v_flex},
    component::{
        ActiveTheme, Disableable, Icon, Sizable, WindowExt,
        button::ButtonVariants,
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        menu::{DropdownMenu, PopupMenuItem},
        scroll::Scrollbar,
        select::{SearchableVec, Select, SelectState},
    },
    prelude::FluentBuilder,
    *,
};
use meerkat_presentation::language::Locale;
use meerkat_presentation::paths::display_path;
use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

pub(super) enum Action {
    ShowChanges(bool),
    SelectChange(PathBuf, Diff),
    OpenDiff(PathBuf),
    Refresh,
    Index(PathBuf, bool),
    Commit(String),
    Operate(Operation, Option<OsString>),
}

enum GitListRow {
    GroupHeader {
        group: ChangeGroup,
        count: usize,
    },
    ChangeItem {
        group: ChangeGroup,
        path: PathBuf,
        code: char,
        diff: Diff,
    },
}

enum DiffContent {
    Parsed(Arc<ParsedDiff>),
    Binary,
    TooLarge,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) snapshot: Option<Arc<Snapshot>>,
    rows: Arc<[GitListRow]>,
    change_count: usize,
    pub(super) showing_changes: bool,
    pub(super) previewing_diff: bool,
    has_staged: bool,
    loading: bool,
    dirty: bool,
    hidden: bool,
    visibility: Option<Subscription>,
    operation_error: Option<String>,
    error: Option<String>,
    operation_status: Option<&'static str>,
    commit_input: Option<Entity<TextareaState>>,
    _operation: Option<Task<()>>,
    patch: Option<PatchPreview>,
    _patch_load: Option<Task<()>>,
    revision: u64,
    changes_scroll: UniformListScrollHandle,
}

struct PatchPreview {
    path: PathBuf,
    kind: Diff,
    content: Load<DiffContent>,
    pub(super) selection: Option<std::rc::Rc<super::SourceSelection>>,
    scroll: UniformListScrollHandle,
}

impl State {
    pub(super) fn patch_selection(&self) -> Option<&std::rc::Rc<super::SourceSelection>> {
        self.patch
            .as_ref()
            .and_then(|patch| patch.selection.as_ref())
    }

    pub(super) fn changes_visible(&self) -> bool {
        self.showing_changes && self.snapshot.is_some()
    }
}

pub(super) fn badge(code: char, cx: &App) -> Div {
    let palette = palette(cx);
    let tone = match code {
        'M' | 'R' | 'C' => palette.warn,
        '?' | 'A' => palette.code_added,
        'D' => palette.code_removed,
        'U' => palette.error,
        _ => palette.glass_muted,
    };
    div()
        .flex_none()
        .min_w(px(16.))
        .text_center()
        .font_family(monospace_font())
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color(tone))
        .child(code.to_string())
}

fn group_label(group: ChangeGroup, locale: Locale) -> &'static str {
    match group {
        ChangeGroup::Conflicted => locale.text("Conflicted", "冲突"),
        ChangeGroup::Staged => locale.text("Staged", "已暂存"),
        ChangeGroup::Unstaged => locale.text("Unstaged", "未暂存"),
        ChangeGroup::Untracked => locale.text("Untracked", "未跟踪"),
    }
}

fn diff_group_label(kind: Diff, locale: Locale) -> &'static str {
    match kind {
        Diff::Staged => locale.text("Staged", "已暂存"),
        Diff::Unstaged => locale.text("Unstaged", "未暂存"),
        Diff::Untracked => locale.text("Untracked", "未跟踪"),
    }
}

fn build_rows(snapshot: Option<&Snapshot>) -> (Arc<[GitListRow]>, usize) {
    let Some(repo) = snapshot else {
        return (Arc::from([]), 0);
    };
    let mut conflicted = Vec::new();
    let mut staged = Vec::new();
    let mut unstaged = Vec::new();
    let mut untracked = Vec::new();
    for (path, change) in repo.changes() {
        if change.conflicted() {
            conflicted.push((path.clone(), 'U'));
        } else if change.untracked() {
            untracked.push((path.clone(), '?'));
        } else {
            if let Some(code) = change.staged_code() {
                staged.push((path.clone(), code));
            }
            if let Some(code) = change.unstaged_code() {
                unstaged.push((path.clone(), code));
            }
        }
    }
    for items in [&mut conflicted, &mut staged, &mut unstaged, &mut untracked] {
        items.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    }
    let mut rows = Vec::new();
    let mut total = 0usize;
    for (group, diff, items) in [
        (ChangeGroup::Conflicted, Diff::Unstaged, conflicted),
        (ChangeGroup::Staged, Diff::Staged, staged),
        (ChangeGroup::Unstaged, Diff::Unstaged, unstaged),
        (ChangeGroup::Untracked, Diff::Untracked, untracked),
    ] {
        if items.is_empty() {
            continue;
        }
        total += items.len();
        rows.push(GitListRow::GroupHeader {
            group,
            count: items.len(),
        });
        for (path, code) in items {
            rows.push(GitListRow::ChangeItem {
                group,
                path,
                code,
                diff,
            });
        }
    }
    (rows.into(), total)
}

impl Browser {
    pub(super) fn observe_git_visibility(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.git.visibility.is_none() {
            self.git.hidden = !window.visibility().is_visible();
            self.git.visibility = Some(cx.observe_window_visibility(
                window,
                |view, visibility, _, cx| {
                    view.git.hidden = !visibility.is_visible();
                    view.flush_git_changes(cx);
                },
            ));
        }
    }

    pub(super) fn git_changed(&mut self, cx: &mut Context<Self>) {
        self.git.dirty = true;
        self.flush_git_changes(cx);
    }

    fn flush_git_changes(&mut self, cx: &mut Context<Self>) {
        if self.git.dirty && !self.git.loading && !self.git.hidden {
            self.run_git(None, cx);
        }
    }

    pub(in crate::gpui_dev) fn refresh_git(&mut self, cx: &mut Context<Self>) {
        self.git.operation_error = None;
        self.git_changed(cx);
    }

    pub(super) fn git_action(&mut self, action: Action, cx: &mut Context<Self>) {
        match action {
            Action::ShowChanges(show) => {
                self.git.showing_changes = show;
                if show && !self.git.previewing_diff {
                    self.refresh_git(cx);
                }
            }
            Action::SelectChange(path, diff) => {
                self.git.previewing_diff = true;
                self.load_file(path, cx);
                self.load_patch(Some(diff), cx);
            }
            Action::OpenDiff(path) => {
                self.git.previewing_diff = true;
                self.git.showing_changes = true;
                let diff = self
                    .git
                    .snapshot
                    .as_ref()
                    .and_then(|repo| repo.change(&path))
                    .map(default_diff);
                if self.selected.as_ref().map(|(p, _)| p) != Some(&path) {
                    self.load_file(path.clone(), cx);
                }
                self.load_patch(diff, cx);
                if let Some(index) = self.git.rows.iter().position(|row| {
                    matches!(
                        row,
                        GitListRow::ChangeItem {
                            path: item_path,
                            diff: item_diff,
                            ..
                        } if *item_path == path && Some(*item_diff) == diff
                    )
                }) {
                    self.git
                        .changes_scroll
                        .scroll_to_item(index, ScrollStrategy::Center);
                }
            }
            Action::Refresh => {
                self.refresh_git_worktree(cx);
                self.refresh_git(cx);
            }
            operation @ (Action::Index(_, _) | Action::Commit(_) | Action::Operate(_, _)) => {
                self.run_git(Some(operation), cx)
            }
        }
    }

    fn refresh_git_worktree(&mut self, cx: &mut Context<Self>) {
        let expanded: Vec<_> = self
            .folders
            .iter()
            .filter(|(_, folder)| folder.expanded)
            .map(|(path, _)| path.clone())
            .collect();
        for path in expanded {
            self.load_folder(path, cx);
        }
        self.refresh_tree_rows();
        if let Some((path, _)) = &self.selected {
            self.load_file(path.clone(), cx);
        }
    }

    fn run_git(&mut self, operation: Option<Action>, cx: &mut Context<Self>) {
        if self.git.loading {
            return;
        }
        self.git.dirty = false;
        self.git.loading = true;
        if operation.is_some() {
            self.git.operation_error = None;
        }
        self.git.error = None;
        let locale = self.locale;
        self.git.operation_status = match &operation {
            Some(Action::Commit(_)) => Some(locale.text("Committing…", "正在提交…")),
            Some(Action::Operate(operation, _)) => Some(match operation {
                Operation::StageAll => locale.text("Staging changes…", "正在暂存改动…"),
                Operation::UnstageAll => locale.text("Unstaging changes…", "正在取消暂存…"),
                Operation::Fetch => locale.text("Fetching…", "正在获取…"),
                Operation::Pull => locale.text("Pulling…", "正在拉取…"),
                Operation::Push => locale.text("Pushing…", "正在推送…"),
                Operation::Publish(_) => locale.text("Publishing branch…", "正在发布分支…"),
                Operation::CreateBranch(_) => locale.text("Creating branch…", "正在创建分支…"),
                Operation::SwitchBranch(_) => locale.text("Switching branch…", "正在切换分支…"),
            }),
            _ => None,
        };
        let refresh_worktree = matches!(
            &operation,
            Some(Action::Operate(
                Operation::Pull | Operation::CreateBranch(_) | Operation::SwitchBranch(_),
                _
            ))
        );
        let root = self.root.clone();
        let work = cx.background_executor().spawn(async move {
            let submitted = match &operation {
                Some(Action::Commit(message)) => Some(message.clone()),
                _ => None,
            };
            let error = match operation {
                Some(Action::Index(path, stage)) => git::change_index(&root, &path, stage).err(),
                Some(Action::Commit(text)) => git::commit(&root, &text).err(),
                Some(Action::Operate(operation, branch)) => {
                    git::operate(&root, operation, branch.as_deref()).err()
                }
                _ => None,
            };
            let committed = submitted.filter(|_| error.is_none());
            let (snapshot, status_error) = match git::status(&root) {
                Ok(snapshot) => (snapshot, None),
                Err(error) => (None, Some(error)),
            };
            let (rows, change_count) = build_rows(snapshot.as_ref());
            let has_staged = snapshot
                .as_ref()
                .is_some_and(|repo| repo.changes().values().any(|change| change.staged()));
            let operation_error = error.map(|error| error.to_string());
            let error = status_error.map(|error| error.to_string());
            (
                snapshot.map(Arc::new),
                rows,
                change_count,
                has_staged,
                error,
                committed,
                operation_error,
            )
        });
        self.git._operation = Some(cx.spawn(async move |view, cx| {
            let (snapshot, rows, change_count, has_staged, error, committed, operation_error) =
                work.await;
            let _ = view.update(cx, |view, cx| {
                view.git.loading = false;
                view.git.operation_status = None;
                if let Some(message) = committed
                    && view
                        .git
                        .commit_input
                        .as_ref()
                        .is_some_and(|input| input.read(cx).value().as_ref() == message)
                {
                    view.git.commit_input = None;
                }
                if operation_error.is_some() {
                    view.git.operation_error = operation_error;
                }
                view.git.error = error;
                view.git.rows = rows;
                view.git.change_count = change_count;
                view.git.has_staged = has_staged;
                view.git.snapshot = snapshot;
                if refresh_worktree {
                    view.refresh_git_worktree(cx);
                }
                if view.git.previewing_diff {
                    let next_kind = view.selected_change().map(|change| {
                        view.git
                            .patch
                            .as_ref()
                            .filter(|patch| patch.kind.available(change))
                            .map_or_else(|| default_diff(change), |patch| patch.kind)
                    });
                    view.load_patch(next_kind, cx);
                }
                view.flush_git_changes(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn selected_change(&self) -> Option<Change> {
        let (path, _) = self.selected.as_ref()?;
        self.git.snapshot.as_ref()?.change(path)
    }

    pub(super) fn load_patch(&mut self, kind: Option<Diff>, cx: &mut Context<Self>) {
        self.git._patch_load = None;
        self.git.patch = None;
        let (Some(kind), Some((path, _))) = (kind, &self.selected) else {
            return;
        };
        self.git.revision += 1;
        let revision = self.git.revision;
        self.git.patch = Some(PatchPreview {
            path: path.clone(),
            kind,
            content: Load::Loading,
            selection: None,
            scroll: UniformListScrollHandle::new(),
        });
        let (root, path) = (self.root.clone(), path.clone());
        let work = cx.background_executor().spawn(async move {
            git::diff(&root, &path, kind).map(|patch| parse_patch(patch, &path))
        });
        self.git._patch_load = Some(cx.spawn(async move |view, cx| {
            let result = work.await;
            let _ = view.update(cx, |view, cx| {
                if view.git.revision == revision
                    && let Some(patch) = &mut view.git.patch
                {
                    if let Ok(DiffContent::Parsed(parsed)) = &result
                        && !parsed.text.is_empty()
                    {
                        patch.selection =
                            Some(super::SourceSelection::new(parsed.text.clone(), cx));
                    }
                    patch.content = result.into();
                    cx.notify();
                }
            });
        }));
    }

    pub(in crate::gpui_dev) fn titlebar_picker(&self, cx: &mut Context<Self>) -> Option<Div> {
        self.git.snapshot.as_ref()?;
        let buttons = [
            (
                false,
                "project-git-files",
                IconName::Folder,
                self.locale.text("Files", "文件").to_owned(),
            ),
            (
                true,
                "project-git-changes",
                IconName::GitBranch,
                format!("Git ({})", self.git.change_count),
            ),
        ]
        .map(|(changes, id, icon, label)| {
            super::topbar::picker_button(id, Icon::new(icon), label.clone(), cx)
                .tooltip(label)
                .selected(self.git.showing_changes == changes)
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.dispatch(BrowserAction::Git(Action::ShowChanges(changes)), cx)
                }))
        });
        let label = self.locale.text("Commit history", "提交历史");
        Some(
            h_flex().p_0p5().children(buttons).child(
                super::topbar::picker_button(
                    "project-git-history",
                    Icon::new(IconName::Clock),
                    label,
                    cx,
                )
                .tooltip(label)
                .on_click(cx.listener(|browser, _, window, cx| {
                    history::open(
                        browser
                            .history_worktree
                            .as_ref()
                            .unwrap_or(&browser.root)
                            .clone(),
                        browser.locale,
                        window,
                        cx,
                    );
                })),
            ),
        )
    }

    pub(super) fn render_branch_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let palette = palette(cx);
        let locale = self.locale;
        let repo = self.git.snapshot.as_deref();
        let branch = repo.map_or_else(String::new, |repo| {
            if repo.branch_ref().is_none() {
                locale.text("Detached HEAD", "分离 HEAD").to_owned()
            } else {
                repo.branch().to_owned()
            }
        });
        let tracking = [
            ("↑", repo.map_or(0, Snapshot::ahead), cx.theme().success),
            ("↓", repo.map_or(0, Snapshot::behind), cx.theme().warning),
        ];
        let repository_root = repo.is_some_and(Snapshot::is_repository_root);
        let upstream_branch = repo
            .filter(|repo| repository_root && repo.has_upstream())
            .and_then(Snapshot::branch_ref)
            .map(OsStr::to_os_string);
        let can_push = upstream_branch.is_some();
        let push_branch = upstream_branch.clone();
        let editor = repository_root.then(|| {
            let shortcut = if cx.platform_info().is_mac() {
                "⌘Enter"
            } else {
                "Ctrl+Enter"
            };
            let input = self.git.commit_input.get_or_insert_with(|| {
                let input = cx.new(|cx| {
                    TextareaState::new(window, cx)
                        .auto_grow(2, 4)
                        .placeholder(format!(
                            "{} ({shortcut})",
                            locale.text("Commit message", "提交信息")
                        ))
                });
                cx.subscribe(&input, |_, _, event, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                })
                .detach();
                input
            });
            div()
                .id("project-git-commit-message")
                .mb(px(6.))
                .test_support()
                .child(Textarea::new(input).small())
                .capture_action(cx.listener(
                    |view, action: &gpui_kit::base::input::Enter, _, cx| {
                        if action.secondary && !action.shift {
                            cx.stop_propagation();
                            view.submit_commit(cx);
                        }
                    },
                ))
        });
        v_flex()
            .flex_none()
            .min_w_0()
            .mx_3()
            .px_2()
            .pt_1()
            .pb_2()
            .gap_1()
            .border_b_1()
            .border_color(color(palette.border))
            .child(
                h_flex()
                    .min_w_0()
                    .gap(px(6.))
                    .child(
                        Icon::new(IconName::GitBranch)
                            .size(px(14.))
                            .flex_none()
                            .text_color(color(palette.glass_muted)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(monospace_font())
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color(palette.strong))
                            .child(branch),
                    )
                    .children(tracking.into_iter().filter(|(_, count, _)| *count > 0).map(
                        |(arrow, count, tint)| {
                            div()
                                .flex_none()
                                .px(px(6.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .bg(tint.opacity(0.15))
                                .text_color(tint)
                                .font_family(monospace_font())
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("{arrow} {count}"))
                        },
                    )),
            )
            .children(editor)
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .when(repository_root, |row| {
                        row.child(
                            small_action_button("project-git-commit", cx)
                                .label(locale.text("Commit", "提交"))
                                .tooltip(if self.git.has_staged {
                                    locale.text("Commit staged changes", "提交已暂存的改动")
                                } else {
                                    locale.text("Stage changes before committing", "请先暂存改动")
                                })
                                .disabled(!self.can_commit(cx))
                                .on_click(cx.listener(|view, _, _, cx| view.submit_commit(cx))),
                        )
                        .child(
                            small_action_button("project-git-push", cx)
                                .label(locale.text("Push", "推送"))
                                .tooltip(if can_push {
                                    locale.text("Push to upstream", "推送到上游分支")
                                } else {
                                    locale.text(
                                        "Push requires an upstream branch",
                                        "推送需要设置上游分支",
                                    )
                                })
                                .disabled(self.git.loading || !can_push)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.dispatch(
                                        BrowserAction::Git(Action::Operate(
                                            Operation::Push,
                                            push_branch.clone(),
                                        )),
                                        cx,
                                    );
                                })),
                        )
                    })
                    .when_some(upstream_branch, |row, branch| {
                        row.child(
                            mini_icon_button(
                                "project-git-pull",
                                IconName::ArrowDown,
                                locale.text("Pull (fast-forward only)", "拉取（仅快进）"),
                                cx,
                            )
                            .disabled(self.git.loading)
                            .on_click(cx.listener(
                                move |view, _, _, cx| {
                                    view.dispatch(
                                        BrowserAction::Git(Action::Operate(
                                            Operation::Pull,
                                            Some(branch.clone()),
                                        )),
                                        cx,
                                    );
                                },
                            )),
                        )
                    })
                    .when(repository_root, |row| row.child(self.git_menu(cx)))
                    .child(
                        mini_icon_button(
                            "project-git-refresh",
                            IconName::RefreshCw,
                            locale.text("Refresh Git status", "刷新 Git 状态"),
                            cx,
                        )
                        .disabled(self.git.loading)
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.dispatch(BrowserAction::Git(Action::Refresh), cx)
                        })),
                    ),
            )
    }

    fn git_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let locale = self.locale;
        let owner = cx.weak_entity();
        let repo = self.git.snapshot.clone();
        mini_icon_button(
            "project-git-more",
            IconName::Ellipsis,
            locale.text("Git operations", "Git 操作"),
            cx,
        )
        .disabled(self.git.loading)
        .dropdown_menu(move |menu, _, _| {
            let Some(repo) = &repo else { return menu };
            let branch = repo.branch_ref().map(OsStr::to_os_string);
            let item = |label, operation: Operation, enabled: bool| {
                let owner = owner.clone();
                let branch = branch.clone();
                PopupMenuItem::new(label)
                    .disabled(!enabled)
                    .on_click(move |_, _, cx| {
                        let _ = owner.update(cx, |view, cx| {
                            view.dispatch(
                                BrowserAction::Git(Action::Operate(
                                    operation.clone(),
                                    branch.clone(),
                                )),
                                cx,
                            );
                        });
                    })
            };
            let choose = |label, options: Vec<String>, operation: fn(String) -> Operation| {
                let owner = owner.clone();
                let branch = branch.clone();
                PopupMenuItem::new(label)
                    .disabled(options.is_empty())
                    .on_click(move |_, window, cx| {
                        let _ = owner.update(cx, |view, cx| {
                            if !view.git.loading {
                                view.open_git_choice(
                                    label,
                                    options.clone(),
                                    operation,
                                    branch.clone(),
                                    window,
                                    cx,
                                );
                            }
                        });
                    })
            };
            let no_conflicts = !repo.changes().values().any(|change| change.conflicted());
            let mut menu = menu
                .item(item(
                    locale.text("Fetch all remotes", "获取所有远程更新"),
                    Operation::Fetch,
                    !repo.remotes().is_empty(),
                ))
                .item(item(
                    locale.text("Push", "推送"),
                    Operation::Push,
                    repo.has_upstream(),
                ));
            if repo.can_publish() && !repo.remotes().is_empty() {
                menu = menu.item(choose(
                    locale.text("Publish branch…", "发布分支…"),
                    repo.remotes().to_vec(),
                    Operation::Publish,
                ));
            }
            let create_owner = owner.clone();
            let branches = repo
                .branches()
                .iter()
                .filter(|name| *name != repo.branch())
                .cloned()
                .collect();
            menu.separator()
                .item(
                    PopupMenuItem::new(locale.text("Create branch…", "创建分支…")).on_click(
                        move |_, window, cx| {
                            let _ = create_owner.update(cx, |view, cx| {
                                if !view.git.loading {
                                    view.open_create_git_branch(window, cx);
                                }
                            });
                        },
                    ),
                )
                .item(choose(
                    locale.text("Switch branch…", "切换分支…"),
                    branches,
                    Operation::SwitchBranch,
                ))
                .separator()
                .item(item(
                    locale.text("Stage all changes", "暂存所有改动"),
                    Operation::StageAll,
                    no_conflicts
                        && repo
                            .changes()
                            .values()
                            .any(|change| change.untracked() || change.unstaged()),
                ))
                .item(item(
                    locale.text("Unstage all changes", "取消暂存所有改动"),
                    Operation::UnstageAll,
                    no_conflicts && repo.changes().values().any(|change| change.staged()),
                ))
        })
    }

    pub(super) fn git_error_banner(&self, cx: &App) -> Option<Div> {
        let error = self
            .git
            .operation_error
            .as_deref()
            .or(self.git.error.as_deref());
        let text = error.or(self.git.operation_status)?;
        let palette = palette(cx);
        Some(
            div()
                .flex_none()
                .mx_3()
                .mt_1p5()
                .px_2()
                .py_1()
                .rounded(px(6.))
                .text_xs()
                .text_color(color(if error.is_some() {
                    palette.error
                } else {
                    palette.muted
                }))
                .when(error.is_some(), |banner| {
                    banner.bg(color(palette.error).opacity(0.10))
                })
                .child(text.to_owned()),
        )
    }

    pub(super) fn render_changes(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.git.snapshot.is_none() {
            return div().into_any_element();
        }
        let outer_palette = palette(cx);
        if self.git.rows.is_empty() {
            return div()
                .flex_1()
                .min_w_0()
                .px_5()
                .py_4()
                .text_xs()
                .text_color(color(outer_palette.glass_faint))
                .child(
                    self.locale
                        .text("Working tree clean", "工作区干净，没有改动"),
                )
                .into_any_element();
        }
        let rows = self.git.rows.clone();
        let locale = self.locale;
        let selected = self.selected.as_ref().map(|(path, _)| path.clone());
        let active_diff = self.git.patch.as_ref().map(|patch| patch.kind);
        let owner = cx.weak_entity();
        let loading = self.git.loading;
        let scroll = &self.git.changes_scroll;
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                uniform_list(
                    "project-git-changed-files",
                    rows.len(),
                    move |range, _, cx| {
                        let palette = palette(cx);
                        range
                            .map(|index| match &rows[index] {
                                GitListRow::GroupHeader { group, count } => h_flex()
                                    .w_full()
                                    .h(px(30.))
                                    .px_5()
                                    .items_end()
                                    .pb_1()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(color(palette.glass_muted))
                                            .child(group_label(*group, locale)),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(color(palette.glass_faint))
                                            .child(count.to_string()),
                                    )
                                    .into_any_element(),
                                GitListRow::ChangeItem {
                                    group,
                                    path,
                                    code,
                                    diff,
                                } => {
                                    let owner = owner.clone();
                                    let path = path.clone();
                                    let diff = *diff;
                                    let code = *code;
                                    let name = path
                                        .file_name()
                                        .unwrap_or_default()
                                        .to_string_lossy()
                                        .into_owned();
                                    let parent = path
                                        .parent()
                                        .filter(|dir| !dir.as_os_str().is_empty())
                                        .map(display_path);
                                    let full = display_path(&path);
                                    let active = selected.as_ref() == Some(&path)
                                        && active_diff.is_none_or(|current| current == diff);
                                    let icon_color = if active {
                                        color(palette.strong)
                                    } else {
                                        color(palette.glass_muted)
                                    };
                                    let stage = *group != ChangeGroup::Staged;
                                    let index_owner = owner.clone();
                                    let index_path = path.clone();
                                    let index_id = SharedString::from(format!(
                                        "project-git-index/{}/{path:?}",
                                        group.id()
                                    ));
                                    h_flex()
                                        .w_full()
                                        .h(px(30.))
                                        .px_3()
                                        .min_w_0()
                                        .child(
                                            sidebar_row_button(
                                                SharedString::from(format!(
                                                    "project-git-change/{}/{path:?}",
                                                    group.id()
                                                )),
                                                active,
                                                cx,
                                            )
                                            .flex_1()
                                            .accessibility_label(full.clone())
                                            .tooltip(full)
                                            .child(
                                                h_flex()
                                                    .w_full()
                                                    .min_w_0()
                                                    .items_center()
                                                    .gap(px(7.))
                                                    .child(
                                                        Icon::new(IconName::File)
                                                            .size(px(14.))
                                                            .flex_none()
                                                            .text_color(icon_color),
                                                    )
                                                    .child(
                                                        h_flex()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .items_baseline()
                                                            .overflow_hidden()
                                                            .child(
                                                                div()
                                                                    .flex_none()
                                                                    .max_w_full()
                                                                    .truncate()
                                                                    .text_sm()
                                                                    .child(name),
                                                            )
                                                            .children(parent.map(|dir| {
                                                                div()
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .pl_1()
                                                                    .truncate()
                                                                    .font_family(monospace_font())
                                                                    .text_xs()
                                                                    .font_weight(FontWeight::NORMAL)
                                                                    .text_color(color(
                                                                        palette.glass_faint,
                                                                    ))
                                                                    .child(dir)
                                                            })),
                                                    )
                                                    .child(badge(code, cx)),
                                            )
                                            .on_click(
                                                move |event, window, cx| {
                                                    let _ = owner.update(cx, |view, cx| {
                                                        view.select_preview(
                                                            BrowserAction::Git(
                                                                Action::SelectChange(
                                                                    path.clone(),
                                                                    diff,
                                                                ),
                                                            ),
                                                            event.click_count() == 2,
                                                            window,
                                                            cx,
                                                        )
                                                    });
                                                },
                                            ),
                                        )
                                        .child(
                                            mini_icon_button(
                                                index_id,
                                                if stage {
                                                    IconName::Plus
                                                } else {
                                                    IconName::Minus
                                                },
                                                if stage {
                                                    locale.text("Stage file", "暂存文件")
                                                } else {
                                                    locale.text("Unstage file", "取消暂存文件")
                                                },
                                                cx,
                                            )
                                            .flex_none()
                                            .disabled(loading)
                                            .on_click(
                                                move |_, _, cx| {
                                                    let _ = index_owner.update(cx, |view, cx| {
                                                        view.dispatch(
                                                            BrowserAction::Git(Action::Index(
                                                                index_path.clone(),
                                                                stage,
                                                            )),
                                                            cx,
                                                        );
                                                    });
                                                },
                                            ),
                                        )
                                        .into_any_element()
                                }
                            })
                            .collect()
                    },
                )
                .py_2()
                .flex_1()
                .min_h_0()
                .track_scroll(scroll),
            )
            .child(Scrollbar::vertical(scroll))
            .into_any_element()
    }

    pub(super) fn append_git_preview_tools(
        &self,
        mut tools: Div,
        path: Option<&Path>,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some(path) = path else {
            return tools;
        };
        let Some(change) = self.selected_change() else {
            return tools;
        };
        let palette = palette(cx);
        let locale = self.locale;
        if let Some(patch) = &self.git.patch {
            let mut stats = h_flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .text_xs()
                .child(
                    div()
                        .text_color(color(palette.muted))
                        .child(diff_group_label(patch.kind, locale)),
                );
            if let Load::Ready(DiffContent::Parsed(parsed)) = &patch.content {
                if parsed.added > 0 {
                    stats = stats.child(
                        div()
                            .text_color(color(palette.code_added))
                            .child(format!("+{}", parsed.added)),
                    );
                }
                if parsed.removed > 0 {
                    stats = stats.child(
                        div()
                            .text_color(color(palette.code_removed))
                            .child(format!("−{}", parsed.removed)),
                    );
                }
            }
            tools = tools.child(stats);
        }
        let viewing_staged = self
            .git
            .patch
            .as_ref()
            .is_some_and(|patch| patch.kind == Diff::Staged);
        if viewing_staged && change.staged() {
            let path = path.to_owned();
            tools = tools.child(
                small_action_button("project-git-unstage", cx)
                    .label(locale.text("Unstage", "取消暂存"))
                    .disabled(self.git.loading)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.dispatch(BrowserAction::Git(Action::Index(path.clone(), false)), cx)
                    })),
            );
        } else if change.unstaged() || change.untracked() {
            let path = path.to_owned();
            tools = tools.child(
                small_action_button("project-git-stage", cx)
                    .label(locale.text("Stage", "暂存"))
                    .disabled(self.git.loading)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.dispatch(BrowserAction::Git(Action::Index(path.clone(), true)), cx)
                    })),
            );
        } else if change.staged() {
            let path = path.to_owned();
            tools = tools.child(
                small_action_button("project-git-unstage", cx)
                    .label(locale.text("Unstage", "取消暂存"))
                    .disabled(self.git.loading)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.dispatch(BrowserAction::Git(Action::Index(path.clone(), false)), cx)
                    })),
            );
        }
        tools
    }

    pub(super) fn render_patch(&self, cx: &App) -> Option<AnyElement> {
        let locale = self.locale;
        let patch = self.git.patch.as_ref()?;
        Some(render_patch_content(
            locale,
            &patch.content,
            &patch.path,
            self.git.revision,
            patch.selection.clone(),
            &patch.scroll,
            cx,
        ))
    }

    fn can_commit(&self, cx: &App) -> bool {
        !self.git.loading
            && self.git.has_staged
            && self
                .git
                .commit_input
                .as_ref()
                .is_some_and(|input| !input.read(cx).value().trim().is_empty())
    }

    fn submit_commit(&mut self, cx: &mut Context<Self>) {
        if self.can_commit(cx)
            && let Some(input) = &self.git.commit_input
        {
            let message = input.read(cx).value().to_string();
            self.dispatch(BrowserAction::Git(Action::Commit(message)), cx);
        }
    }

    fn open_create_git_branch(&self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.locale;
        let label = locale.text("Branch name", "分支名称");
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(label));
        let focus = input.clone();
        let field = input.clone();
        self.open_git_form(
            locale.text("Create and switch to a branch", "创建并切换到新分支"),
            (
                "project-git-create-branch",
                locale.text("Create branch", "创建分支"),
            ),
            move || {
                Input::new(&field)
                    .id("project-git-branch-name")
                    .into_any_element()
            },
            move |cx| {
                let value = input.read(cx).value();
                let name = value.trim();
                (!name.is_empty())
                    .then(|| Action::Operate(Operation::CreateBranch(name.to_owned()), None))
            },
            window,
            cx,
        );
        window.defer(cx, move |window, cx| {
            focus.update(cx, |input, cx| input.focus(window, cx));
        });
    }

    fn open_git_choice(
        &self,
        title: &'static str,
        options: Vec<String>,
        operation: fn(String) -> Operation,
        branch: Option<OsString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let locale = self.locale;
        let selected = (options.len() == 1).then_some(gpui_kit::component::IndexPath::new(0));
        let select = cx.new(|cx| {
            SelectState::new(SearchableVec::new(options), selected, window, cx).searchable(true)
        });
        let field = select.clone();
        let focus = select.clone();
        self.open_git_form(
            title,
            ("project-git-choice-submit", locale.text("Continue", "继续")),
            move || {
                Select::new(&field)
                    .id("project-git-choice")
                    .accessibility_label(title)
                    .placeholder(locale.text("Select an option", "请选择"))
                    .into_any_element()
            },
            move |cx| {
                select
                    .read(cx)
                    .selected_value()
                    .cloned()
                    .map(operation)
                    .map(|operation| Action::Operate(operation, branch.clone()))
            },
            window,
            cx,
        );
        window.defer(cx, move |window, cx| {
            focus.update(cx, |select, cx| select.focus(window, cx));
        });
    }

    fn open_git_form(
        &self,
        title: &'static str,
        (submit_id, submit_label): (&'static str, &'static str),
        field: impl Fn() -> AnyElement + 'static,
        action: impl Fn(&App) -> Option<Action> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let locale = self.locale;
        let owner = cx.weak_entity();
        let action = Rc::new(action);
        window.open_dialog(cx, move |dialog, _, _| {
            let action = action.clone();
            let owner = owner.clone();
            let submit = move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                let Some(action) = action(cx) else {
                    return false;
                };
                owner
                    .update(cx, |view, cx| {
                        if view.git.loading {
                            return false;
                        }
                        view.dispatch(BrowserAction::Git(action), cx);
                        true
                    })
                    .unwrap_or(false)
            };
            dialog
                .title(title)
                .child(field())
                .on_ok(submit.clone())
                .footer(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            super::super::dialog_button(
                                "project-git-cancel",
                                locale.text("Cancel", "取消"),
                                &gpui_kit::base::actions::Cancel,
                            )
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            super::super::dialog_button(
                                submit_id,
                                submit_label,
                                &gpui_kit::base::actions::Confirm { secondary: false },
                            )
                            .primary()
                            .on_click(move |event, window, cx| {
                                if submit(event, window, cx) {
                                    window.close_dialog(cx);
                                }
                            }),
                        ),
                )
        });
    }
}

fn parse_patch(patch: Patch, path: &Path) -> DiffContent {
    match patch {
        Patch::Text(raw) => {
            let parsed = git::parse_diff(&raw, path);
            if parsed.binary {
                DiffContent::Binary
            } else {
                DiffContent::Parsed(Arc::new(parsed))
            }
        }
        Patch::TooLarge => DiffContent::TooLarge,
    }
}

fn render_patch_content(
    locale: Locale,
    content: &Load<DiffContent>,
    path: &Path,
    revision: u64,
    selection: Option<Rc<super::SourceSelection>>,
    scroll: &UniformListScrollHandle,
    cx: &App,
) -> AnyElement {
    match content {
        Load::Loading => empty_state(
            IconName::Diff,
            locale.text("Loading diff…", "正在读取差异…"),
            "",
            cx,
        ),
        Load::Failed(error) => empty_state(
            IconName::Diff,
            locale.text("Could not load diff", "无法读取差异"),
            error.to_string(),
            cx,
        ),
        Load::Ready(DiffContent::Binary) => empty_state(
            IconName::Image,
            locale.text("Binary file changed", "二进制文件变更"),
            locale.text(
                "Git diff preview is only available for UTF-8 text files.",
                "非文本文件的 Git 差异暂不支持直接预览。",
            ),
            cx,
        ),
        Load::Ready(DiffContent::TooLarge) => empty_state(
            IconName::Diff,
            locale.text(
                "Diff exceeds the 256 KiB preview limit",
                "差异超过 256 KiB 预览上限",
            ),
            locale.text(
                "Large diffs are not loaded automatically to keep the desktop responsive.",
                "为保持桌面端响应速度，超大差异不会自动载入完整内容。",
            ),
            cx,
        ),
        Load::Ready(DiffContent::Parsed(parsed)) if parsed.rows.is_empty() => empty_state(
            IconName::GitBranch,
            locale.text("No text diff", "没有文本差异"),
            locale.text(
                "This file has no textual line changes in the selected Git state.",
                "此文件在当前状态下没有文本行变更。",
            ),
            cx,
        ),
        Load::Ready(DiffContent::Parsed(parsed)) => render_parsed_diff(
            parsed.clone(),
            files::is_markdown(path),
            ("project-git-patch-lines", revision),
            selection,
            scroll,
            cx,
        ),
    }
}

fn render_parsed_diff(
    parsed: Arc<ParsedDiff>,
    markdown: bool,
    id: (&'static str, u64),
    selection: Option<std::rc::Rc<super::SourceSelection>>,
    scroll: &UniformListScrollHandle,
    cx: &App,
) -> AnyElement {
    let outer_palette = palette(cx);
    let digits = parsed.max_line_number.max(1).ilog10() as usize + 1;
    let ln_width =
        px((digits.max(3) as f32 * f32::from(cx.theme().mono_font_size) * 0.67 + 14.).max(38.));
    let count = parsed.rows.len();
    let widest_row = parsed.widest_row;
    let source = selection.clone();
    let list = uniform_list(id, count, move |range, _, cx| {
        let palette = palette(cx);
        range
            .map(|index| match &parsed.rows[index] {
                DiffRow::Hunk(header) => div()
                    .id(("project-git-hunk", index))
                    .flex()
                    .items_center()
                    .h(cx.theme().mono_font_size + px(10.))
                    .min_w_full()
                    .px_4()
                    .border_b_1()
                    .border_color(color(palette.border))
                    .bg(color(palette.code_header))
                    .font_family(monospace_font())
                    .text_size(cx.theme().mono_font_size)
                    .whitespace_nowrap()
                    .text_color(color(palette.muted))
                    .child(header.clone())
                    .into_any_element(),
                DiffRow::Note(note) => div()
                    .id(("project-git-note", index))
                    .flex()
                    .items_center()
                    .h(cx.theme().mono_font_size + px(10.))
                    .min_w_full()
                    .px_4()
                    .font_family(monospace_font())
                    .text_size(cx.theme().mono_font_size)
                    .whitespace_nowrap()
                    .text_color(color(palette.faint))
                    .child(note.clone())
                    .into_any_element(),
                DiffRow::Line {
                    kind,
                    old_line,
                    new_line,
                    text_range,
                } => {
                    let line = &parsed.text[text_range.clone()];
                    let (row_bg, sign, sign_color, sign_bold) = match kind {
                        DiffLineKind::Added => (
                            Some(color(palette.diff_added_bg)),
                            "+",
                            color(palette.code_added),
                            true,
                        ),
                        DiffLineKind::Removed => (
                            Some(color(palette.diff_removed_bg)),
                            "−",
                            color(palette.code_removed),
                            true,
                        ),
                        DiffLineKind::Context => (None, " ", color(palette.faint), false),
                    };
                    div()
                        .id(("project-file-line", index))
                        .test_support()
                        .flex()
                        .items_center()
                        .h(cx.theme().mono_font_size + px(10.))
                        .min_w_full()
                        .pr(px(20.))
                        .font_family(monospace_font())
                        .text_size(cx.theme().mono_font_size)
                        .whitespace_nowrap()
                        .text_color(color(palette.text))
                        .when_some(row_bg, |row, bg| row.bg(bg))
                        .when(row_bg.is_none(), |row| {
                            row.hover(|row| row.bg(color(palette.row_hover).opacity(0.55)))
                        })
                        .child(
                            div()
                                .w(ln_width)
                                .flex_none()
                                .pr_2()
                                .text_right()
                                .text_size(cx.theme().mono_font_size)
                                .text_color(color(palette.faint))
                                .child(old_line.map_or_else(String::new, |n| n.to_string())),
                        )
                        .child(
                            div()
                                .w(ln_width)
                                .flex_none()
                                .pr_2()
                                .mr_2()
                                .border_r_1()
                                .border_color(color(palette.border))
                                .text_right()
                                .text_size(cx.theme().mono_font_size)
                                .text_color(color(palette.faint))
                                .child(new_line.map_or_else(String::new, |n| n.to_string())),
                        )
                        .child(
                            div()
                                .w(px(18.))
                                .flex_none()
                                .text_center()
                                .text_color(sign_color)
                                .when(sign_bold, |s| s.font_weight(FontWeight::SEMIBOLD))
                                .child(sign),
                        )
                        .when_some(source.as_ref(), |row, selection| {
                            row.child(selection.line(
                                text_range.start,
                                line,
                                &parsed.tokens,
                                markdown,
                                cx,
                            ))
                        })
                        .into_any_element()
                }
            })
            .collect()
    })
    .track_scroll(scroll)
    .with_width_from_item(widest_row)
    .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
    .pb_4()
    .flex_1()
    .min_h_0();
    div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .bg(color(outer_palette.code_bg))
        .when_some(selection, |surface, selection| selection.surface(surface))
        .child(list)
        .child(Scrollbar::vertical(scroll))
        .child(Scrollbar::horizontal(scroll))
        .into_any_element()
}

fn default_diff(change: Change) -> Diff {
    if change.untracked() {
        Diff::Untracked
    } else if change.unstaged() {
        Diff::Unstaged
    } else {
        Diff::Staged
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Browser, Diff, DiffContent, Load, Locale, Path, git};
    use gpui_kit::{AppContext, TestAppContext};

    #[gpui_kit::test]
    fn external_stage_and_commit_refresh_changes(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("main");
        let linked = root.path().join("linked");
        std::fs::create_dir(&main).unwrap();
        let git = |dir: &Path, args: &[&str]| {
            let result = std::process::Command::new("git")
                .current_dir(dir)
                .args(["-c", "user.name=Test", "-c", "user.email=test@example.org"])
                .args([
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=.git/no-hooks",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
        };
        git(&main, &["init", "-q", "-b", "main"]);
        git(&main, &["commit", "--allow-empty", "-qm", "initial"]);
        git(
            &main,
            &["worktree", "add", "-qb", "topic", linked.to_str().unwrap()],
        );
        let linked = linked.canonicalize().unwrap();
        let dirs = git::metadata_dirs(&linked).unwrap();
        let index = main
            .join(".git/worktrees/linked")
            .canonicalize()
            .unwrap()
            .join("index");
        let head = main
            .join(".git")
            .canonicalize()
            .unwrap()
            .join("refs/heads/topic");
        let source = linked.join("source.txt");
        std::fs::write(&source, "hello").unwrap();
        let (events, receiver) = tokio::sync::broadcast::channel(8);
        let browser = cx.update(|cx| {
            cx.new(|cx| {
                let mut browser = Browser::new(
                    linked.clone(),
                    "Project".into(),
                    Locale::English,
                    |_, _| {},
                    cx,
                );
                browser._watch = Some(super::super::watch::receive(
                    linked.clone(),
                    dirs,
                    None,
                    receiver,
                    cx,
                ));
                browser
            })
        });
        cx.run_until_parked();
        let change = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                browser
                    .read(cx)
                    .git
                    .snapshot
                    .as_ref()
                    .unwrap()
                    .change(std::path::Path::new("source.txt"))
            })
        };
        let notify = |cx: &mut TestAppContext, path: &Path| {
            events
                .send(Some(
                    notify::Event::new(notify::EventKind::Any).add_path(path.to_owned()),
                ))
                .unwrap();
            cx.run_until_parked();
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(350));
            cx.run_until_parked();
        };
        assert!(change(cx).unwrap().untracked());
        git(&linked, &["add", "source.txt"]);
        notify(cx, &index);
        assert!(change(cx).unwrap().staged());
        git(&linked, &["commit", "-qm", "external"]);
        notify(cx, &head);
        assert!(change(cx).is_none());
        std::fs::write(&source, "first edit").unwrap();
        notify(cx, &source);
        assert!(change(cx).unwrap().unstaged());
        cx.update(|cx| {
            browser.update(cx, |view, cx| {
                view.git_action(
                    Action::SelectChange("source.txt".into(), Diff::Unstaged),
                    cx,
                );
            })
        });
        cx.run_until_parked();
        let patch_text = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let patch = browser.read(cx).git.patch.as_ref().unwrap();
                let Load::Ready(DiffContent::Parsed(parsed)) = &patch.content else {
                    panic!("expected loaded text diff");
                };
                parsed.text.clone()
            })
        };
        assert!(patch_text(cx).contains("first edit"));
        std::fs::write(&source, "second edit").unwrap();
        notify(cx, &source);
        assert!(patch_text(cx).contains("second edit"));
    }
}
