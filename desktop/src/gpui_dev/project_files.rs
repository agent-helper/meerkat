mod git;
mod selection;
mod watch;
use crate::gpui_dev::monospace_font;
use selection::Selection as SourceSelection;

use super::{Conversation, DesktopAction, color, palette, panel, topbar};
use crate::project_files::{self as files, Entry, FilePreview};
use gpui_kit::{
    assets::IconName,
    base::{Selectable, TestSupportExt, h_flex, v_flex},
    component::{
        ActiveTheme, Icon, Sizable,
        button::{Button, ButtonCustomVariant, ButtonVariants},
        input::{Input, InputState},
        popover::Popover,
        scroll::{ScrollableElement, Scrollbar},
    },
    prelude::FluentBuilder,
    *,
};
use meerkat_presentation::paths::display_path;
use meerkat_presentation::{highlight::Token, language::Locale};
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

pub(super) const SIDEBAR_WIDTH: f32 = 288.;

pub(super) fn sync(view: &mut Conversation, cx: &mut Context<Conversation>) {
    let tabs = view.state.project_file_tabs();
    view.project_browsers
        .retain(|root, _| tabs.iter().any(|tab| tab.root() == root));
    for tab in tabs {
        view.project_browsers
            .entry(tab.root().to_owned())
            .or_insert_with(|| {
                let owner = cx.weak_entity();
                let root = tab.root().to_owned();
                let project = view
                    .state
                    .local_file_projects()
                    .find(|(_, p)| Path::new(&p.path) == root)
                    .map(|(_, p)| p.name.clone())
                    .unwrap_or_else(|| tab.name().to_owned());
                let file_owner = owner.clone();
                let github = view
                    .state
                    .local_file_projects()
                    .find(|(_, p)| p.git && Path::new(&p.path) == root)
                    .map(|(host, p)| (owner.clone(), (host.clone(), p.id.clone())));
                cx.new(|cx| {
                    let mut browser = Browser::new(
                        root.clone(),
                        project,
                        view.state.locale(),
                        move |window, cx| {
                            let owner = owner.clone();
                            window.defer(cx, move |window, cx| {
                                let _ = owner.update(cx, |view, cx| {
                                    view.dispatch(DesktopAction::ClosePane, window, cx);
                                });
                            });
                        },
                        cx,
                    );
                    browser.owner = Some(file_owner);
                    browser.github = github;
                    browser
                })
            });
    }
}

pub(super) fn session_sidebar(
    view: &mut Conversation,
    cx: &mut Context<Conversation>,
) -> AnyElement {
    let browser = session_browser(view, cx);
    v_flex()
        .w(px(SIDEBAR_WIDTH))
        .flex_none()
        .min_h_0()
        .bg(color(palette(cx).sidebar))
        .child(browser)
        .into_any_element()
}

fn session_browser(view: &mut Conversation, cx: &mut Context<Conversation>) -> AnyElement {
    let Some((host, project)) = view.state.local_file_projects().find(|(host, project)| {
        view.state
            .session_sidebar_project
            .as_ref()
            .is_some_and(|key| &key.0 == *host && key.1 == project.id)
    }) else {
        view.session_browser = None;
        return sidebar_project_list(view, cx);
    };
    let root = Path::new(&project.path);
    let history_worktree = view
        .state
        .session_history_worktree(host, &project.id)
        .map(Path::to_owned);
    let return_label = view
        .state
        .session_file_project()
        .filter(|(session_host, session_project)| {
            *session_host != host || session_project.id != project.id
        })
        .map(|(_, project)| match view.state.locale() {
            Locale::Chinese => format!("返回 {}", project.name),
            _ => format!("Return to {}", project.name),
        });
    if let Some(browser) = &view.session_browser {
        let current = browser.read(cx);
        if current.root == root
            && current
                .session_project
                .as_ref()
                .is_some_and(|(_, key)| &key.0 == host && key.1 == project.id)
        {
            if current.return_label != return_label || current.history_worktree != history_worktree
            {
                browser.update(cx, |browser, cx| {
                    browser.history_worktree = history_worktree;
                    browser.return_label = return_label;
                    cx.notify();
                });
            }
            return browser.clone().into_any_element();
        }
    }
    let owner = cx.weak_entity();
    let key = (host.clone(), project.id.clone());
    let locale = view.state.locale();
    let browser = cx.new(|cx| {
        let close_owner = owner.clone();
        let mut browser = Browser::new(
            root.to_owned(),
            project.name.clone(),
            locale,
            move |window, cx| {
                let _ = close_owner.update(cx, |view, cx| {
                    view.dispatch(DesktopAction::ChooseSidebarProject, window, cx)
                });
            },
            cx,
        );
        if project.git {
            browser.github = Some((owner.clone(), key.clone()));
        }
        browser.history_worktree = history_worktree;
        browser.return_label = return_label;
        browser.owner = Some(owner.clone());
        browser.session_project = Some((owner, key));
        browser
    });
    view.session_browser = Some(browser.clone());
    browser.into_any_element()
}

fn sidebar_project_list(view: &Conversation, cx: &mut Context<Conversation>) -> AnyElement {
    let locale = view.state.locale();
    let session_project = view
        .state
        .session_file_project()
        .map(|(host, project)| (host.clone(), project.id.clone()));
    let session_label = locale.text("Current session", "当前会话");
    let mut projects: Vec<_> = view
        .state
        .local_file_projects()
        .map(|(host, p)| ((host.clone(), p.id.clone()), p.name.clone(), p.git))
        .collect();
    if projects.is_empty() {
        return sidebar_surface(cx)
            .flex_1()
            .p_2()
            .child(locale.text("No available projects", "没有可用项目"))
            .into_any_element();
    }
    let pinned = projects
        .iter()
        .position(|(key, _, _)| Some(key) == session_project.as_ref())
        .map(|index| projects.remove(index));
    let owner = cx.weak_entity();
    let project_button = move |(key, name, git): &PickerProject,
                               matches_session: bool,
                               window: &mut Window,
                               cx: &mut App| {
        let (host, id) = key;
        let icon = if *git {
            super::projects::github::project_icon(
                &owner,
                key.clone(),
                gpui_kit::component::IconName::Folder,
                window,
                cx,
            )
        } else {
            Icon::new(IconName::Folder).size(px(14.)).into_any_element()
        };
        let action = DesktopAction::BrowseSidebarProject(host.clone(), id.clone());
        let owner = owner.clone();
        sidebar_row_button(
            SharedString::from(format!("sidebar-project/{id}")),
            false,
            cx,
        )
        .accessibility_label(if matches_session {
            format!("{name}, {session_label}")
        } else {
            name.clone()
        })
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .gap(px(7.))
                .child(div().flex_none().child(icon))
                .child(div().min_w_0().truncate().text_sm().child(name.clone()))
                .when(matches_session, |row| {
                    let palette = palette(cx);
                    row.child(
                        div()
                            .flex_none()
                            .rounded_md()
                            .px_1()
                            .bg(color(palette.group))
                            .text_color(color(palette.muted))
                            .text_xs()
                            .child(session_label),
                    )
                }),
        )
        .on_click(move |_, window, cx| {
            let _ = owner.update(cx, |view, cx| view.dispatch(action.clone(), window, cx));
        })
    };
    ProjectPickerRows {
        pinned,
        projects,
        project_button,
    }
    .into_any_element()
}

type PickerProject = (crate::state::github_projects::ProjectKey, String, bool);

#[derive(IntoElement)]
struct ProjectPickerRows<F: Fn(&PickerProject, bool, &mut Window, &mut App) -> Button + 'static> {
    pinned: Option<PickerProject>,
    projects: Vec<PickerProject>,
    project_button: F,
}

// Git project icons read Conversation, so build the rows after its render returns.
impl<F: Fn(&PickerProject, bool, &mut Window, &mut App) -> Button + 'static> RenderOnce
    for ProjectPickerRows<F>
{
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            pinned,
            projects,
            project_button,
        } = self;
        let surface = sidebar_surface(cx)
            .flex_1()
            .p_2()
            .when_some(pinned, |surface, project| {
                surface
                    .child(project_button(&project, true, window, cx))
                    .when(!projects.is_empty(), |surface| {
                        surface.child(
                            div()
                                .flex_none()
                                .h(px(1.))
                                .my_2()
                                .bg(color(palette(cx).border)),
                        )
                    })
            });
        surface
            .when(!projects.is_empty(), |surface| {
                surface.child(
                    uniform_list(
                        "sidebar-project-list",
                        projects.len(),
                        move |range, window, cx| {
                            range
                                .map(|index| {
                                    div().w_full().pb(px(4.)).child(project_button(
                                        &projects[index],
                                        false,
                                        window,
                                        cx,
                                    ))
                                })
                                .collect()
                        },
                    )
                    .flex_1(),
                )
            })
            .into_any_element()
    }
}

fn sidebar_surface(cx: &App) -> Div {
    let palette = palette(cx);
    v_flex()
        .w(px(SIDEBAR_WIDTH))
        .flex_none()
        .min_h_0()
        .border_l_1()
        .border_color(color(palette.border))
        .bg(color(palette.sidebar))
}

pub(super) fn tab(
    tab: &crate::state::ProjectFileTab,
    bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    shortcut: Option<super::WorkspaceCommand>,
    active: bool,
    locale: Locale,
    cx: &mut Context<Conversation>,
) -> Stateful<Div> {
    let root = tab.path();
    let show = root.to_owned();
    let close = show.clone();
    let middle_close = close.clone();
    let mut summary = display_path(root);
    if tab.preview {
        summary.push_str(locale.text("\nPreview · Double-click to keep", "\n预览 · 双击固定"));
    }
    topbar::tab_surface(format!("project-tab/{root:?}").into(), active, cx)
        .child(
            canvas(move |rect, _, _| bounds.set(rect), |_, (), _, _| {})
                .absolute()
                .inset_0(),
        )
        .tooltip(move |window, cx| {
            gpui_kit::component::tooltip::Tooltip::new(summary.clone())
                .when_some(shortcut.as_ref(), |tip, command| {
                    tip.action(command, Some("MeerkatWorkspace"))
                })
                .build(window, cx)
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .capture_any_mouse_down(topbar::capture_tab_middle_press)
        .on_mouse_up(
            MouseButton::Middle,
            cx.listener(move |view, _, window, cx| {
                cx.stop_propagation();
                view.dispatch(
                    DesktopAction::CloseProjectFiles(middle_close.clone()),
                    window,
                    cx,
                );
            }),
        )
        .child(
            topbar::tab_label()
                .child(
                    Icon::new(if root == tab.root() {
                        IconName::Folder
                    } else {
                        IconName::File
                    })
                    .size(px(14.)),
                )
                .child(topbar::tab_title(tab.name().to_owned(), tab.preview))
                .on_click(cx.listener(move |view, event: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    view.dispatch(DesktopAction::ShowProjectFiles(show.clone()), window, cx);
                    if event.click_count() == 2 {
                        view.dispatch(DesktopAction::PinTab, window, cx);
                    }
                })),
        )
        .child(
            topbar::control_button(
                "close",
                locale.text("Close tab", "关闭标签"),
                active.then_some(super::WorkspaceCommand::ClosePane),
                cx,
            )
            .icon(IconName::X)
            .on_click(cx.listener(move |view, _, window, cx| {
                view.dispatch(DesktopAction::CloseProjectFiles(close.clone()), window, cx);
            })),
        )
}

enum Action {
    ToggleFolder(PathBuf),
    Select(PathBuf),
    LocateInFiles(PathBuf),
    Git(git::Action),
}

enum Load<T> {
    Loading,
    Ready(T),
    Failed(io::Error),
}

impl<T> From<io::Result<T>> for Load<T> {
    fn from(result: io::Result<T>) -> Self {
        match result {
            Ok(value) => Self::Ready(value),
            Err(error) => Self::Failed(error),
        }
    }
}

struct Folder {
    expanded: bool,
    entries: Load<Vec<Entry>>,
    _pending: Task<()>,
}

enum TreeRow {
    Entry {
        path: PathBuf,
        depth: usize,
        kind: EntryKind,
    },
    Status {
        depth: usize,
        label: SharedString,
    },
}

enum EntryKind {
    Folder { expanded: bool },
    File,
}

impl TreeRow {
    fn depth(&self) -> usize {
        match self {
            Self::Entry { depth, .. } | Self::Status { depth, .. } => *depth,
        }
    }
}

type Close = Box<dyn Fn(&mut Window, &mut App)>;

pub(super) struct Browser {
    root: PathBuf,
    name: String,
    close: Close,
    owner: Option<WeakEntity<Conversation>>,
    return_label: Option<String>,
    history_worktree: Option<PathBuf>,
    session_project: Option<(
        WeakEntity<Conversation>,
        crate::state::github_projects::ProjectKey,
    )>,
    github: Option<(
        WeakEntity<Conversation>,
        crate::state::github_projects::ProjectKey,
    )>,
    locale: Locale,
    folders: HashMap<PathBuf, Folder>,
    tree_rows: Arc<[TreeRow]>,
    pending_scroll_to: Option<PathBuf>,
    selected: Option<(PathBuf, Load<Arc<FilePreview>>)>,
    text_selection: Option<std::rc::Rc<SourceSelection>>,
    request: u64,
    file_load: Option<Task<()>>,
    _watch: Option<Task<()>>,
    pub(super) sidebar_collapsed: bool,
    directory_scroll: UniformListScrollHandle,
    file_scroll: UniformListScrollHandle,
    git: git::State,
}

impl Browser {
    fn new(
        root: PathBuf,
        name: String,
        locale: Locale,
        close: impl Fn(&mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut browser = Self {
            root: root.clone(),
            name,
            close: Box::new(close),
            owner: None,
            return_label: None,
            history_worktree: None,
            session_project: None,
            github: None,
            locale,
            folders: HashMap::new(),
            tree_rows: Arc::from([]),
            pending_scroll_to: None,
            selected: None,
            text_selection: None,
            request: 0,
            file_load: None,
            _watch: watch::start(&root, cx),
            sidebar_collapsed: false,
            directory_scroll: UniformListScrollHandle::new(),
            file_scroll: UniformListScrollHandle::new(),
            git: git::State::default(),
        };
        browser.load_folder(PathBuf::new(), cx);
        browser.refresh_tree_rows();
        browser.refresh_git(cx);
        browser
    }

    pub(super) fn set_locale(&mut self, locale: Locale, cx: &mut Context<Self>) {
        self.locale = locale;
        self.refresh_tree_rows();
        cx.notify();
    }

    fn dispatch(&mut self, action: Action, cx: &mut Context<Self>) {
        match action {
            Action::ToggleFolder(path) => {
                let load = match self.folders.get_mut(&path) {
                    Some(folder) => {
                        folder.expanded = !folder.expanded;
                        folder.expanded && matches!(folder.entries, Load::Failed(_))
                    }
                    None => true,
                };
                if load {
                    self.load_folder(path, cx);
                }
                self.refresh_tree_rows();
            }
            Action::Select(path) => {
                self.git.previewing_diff = false;
                self.load_patch(None, cx);
                self.load_file(path, cx);
            }
            Action::LocateInFiles(path) => {
                self.locate_in_files(path, cx);
            }
            Action::Git(action) => self.git_action(action, cx),
        }
        cx.notify();
    }

    fn select_preview(
        &mut self,
        action: Action,
        pin: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(owner) = self.owner.clone() else {
            self.dispatch(action, cx);
            return;
        };
        let (path, diff) = match action {
            Action::Select(path) => (path, None),
            Action::Git(git::Action::SelectChange(path, diff)) => (path, Some(diff)),
            other => {
                self.dispatch(other, cx);
                return;
            }
        };
        let root = self.root.clone();
        // The conversation may update this browser while activating the tab.
        window.defer(cx, move |window, cx| {
            let _ = owner.update(cx, |view, cx| {
                view.dispatch(DesktopAction::OpenProjectFile(root, path, diff), window, cx);
                if pin {
                    view.dispatch(DesktopAction::PinTab, window, cx);
                }
            });
        });
    }

    pub(super) fn show_file(
        &mut self,
        path: &Path,
        diff: Option<files::git::Diff>,
        explicit: bool,
        cx: &mut Context<Self>,
    ) {
        if !explicit
            && self
                .selected
                .as_ref()
                .is_some_and(|(selected, _)| selected == path)
        {
            return;
        }
        self.git.showing_changes = diff.is_some();
        let action = match diff {
            Some(kind) => Action::Git(git::Action::SelectChange(path.to_owned(), kind)),
            None => Action::Select(path.to_owned()),
        };
        self.dispatch(action, cx);
    }

    fn locate_in_files(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.git.previewing_diff = false;
        self.git.showing_changes = false;
        self.load_patch(None, cx);
        let mut ancestors = Vec::new();
        let mut current = path.parent();
        while let Some(dir) = current {
            ancestors.push(dir.to_path_buf());
            if dir.as_os_str().is_empty() {
                break;
            }
            current = dir.parent();
        }
        if ancestors.last().is_none_or(|p| !p.as_os_str().is_empty()) {
            ancestors.push(PathBuf::new());
        }
        ancestors.reverse();
        for dir in ancestors {
            let need_load = match self.folders.get_mut(&dir) {
                Some(folder) => {
                    folder.expanded = true;
                    matches!(folder.entries, Load::Failed(_))
                }
                None => true,
            };
            if need_load {
                self.load_folder(dir, cx);
            }
        }
        self.pending_scroll_to = Some(path);
        self.refresh_tree_rows();
        self.try_scroll_to_pending();
    }

    fn try_scroll_to_pending(&mut self) {
        let Some(target) = &self.pending_scroll_to else {
            return;
        };
        if let Some(index) = self
            .tree_rows
            .iter()
            .position(|row| matches!(row, TreeRow::Entry { path, .. } if path == target))
        {
            self.directory_scroll
                .scroll_to_item(index, ScrollStrategy::Center);
            self.pending_scroll_to = None;
        }
    }

    fn load_folder(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let read_path = path.clone();
        let work = cx
            .background_executor()
            .spawn(async move { files::list(&root, &read_path) });
        let loaded_path = path.clone();
        let pending = cx.spawn(async move |view, cx| {
            let result = work.await;
            let _ = view.update(cx, |view, cx| {
                if let Some(folder) = view.folders.get_mut(&loaded_path) {
                    folder.entries = result.into();
                    view.refresh_tree_rows();
                    view.try_scroll_to_pending();
                    cx.notify();
                }
            });
        });
        if let Some(folder) = self.folders.get_mut(&path) {
            folder._pending = pending;
            return;
        }
        self.folders.insert(
            path,
            Folder {
                expanded: true,
                entries: Load::Loading,
                _pending: pending,
            },
        );
    }

    fn load_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self
            .selected
            .as_ref()
            .is_none_or(|(current, _)| current != &path)
        {
            self.text_selection = None;
            self.selected = Some((path.clone(), Load::Loading));
            self.file_scroll = UniformListScrollHandle::new();
        }
        self.request += 1;
        let request = self.request;
        let root = self.root.clone();
        let work = cx
            .background_executor()
            .spawn(async move { files::read(&root, &path).map(Arc::new) });
        self.file_load = Some(cx.spawn(async move |view, cx| {
            let result = work.await;
            let _ = view.update(cx, |view, cx| {
                if view.request == request
                    && let Some((_, preview)) = &mut view.selected
                {
                    view.text_selection = None;
                    if let Ok(file) = &result
                        && let FilePreview::Text { text, .. } = file.as_ref()
                        && !text.is_empty()
                    {
                        view.text_selection = Some(SourceSelection::new(text.clone(), cx));
                    }
                    *preview = result.into();
                    cx.notify();
                }
            });
        }));
    }

    fn refresh_tree_rows(&mut self) {
        let mut rows = Vec::new();
        self.append_folder_rows(Path::new(""), 0, &mut rows);
        self.tree_rows = rows.into();
    }

    fn append_folder_rows(&self, path: &Path, depth: usize, rows: &mut Vec<TreeRow>) {
        let Some(folder) = self.folders.get(path).filter(|folder| folder.expanded) else {
            return;
        };
        let locale = self.locale;
        let label = match &folder.entries {
            Load::Loading => locale.text("Loading folder…", "正在读取目录…").into(),
            Load::Failed(error) => SharedString::from(format!(
                "{} · {error}",
                locale.text("Could not read this folder", "无法读取此目录"),
            )),
            Load::Ready(entries) if entries.is_empty() => {
                locale.text("This folder is empty", "此目录为空").into()
            }
            Load::Ready(entries) => {
                for entry in entries {
                    let path = path.join(&entry.name);
                    let kind = if entry.directory {
                        EntryKind::Folder {
                            expanded: self
                                .folders
                                .get(&path)
                                .is_some_and(|folder| folder.expanded),
                        }
                    } else {
                        EntryKind::File
                    };
                    if matches!(kind, EntryKind::Folder { expanded: true }) {
                        rows.push(TreeRow::Entry {
                            path: path.clone(),
                            depth,
                            kind,
                        });
                        self.append_folder_rows(&path, depth + 1, rows);
                    } else {
                        rows.push(TreeRow::Entry { path, depth, kind });
                    }
                }
                return;
            }
        };
        rows.push(TreeRow::Status { depth, label });
    }

    fn render_directory(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.tree_rows.clone();
        let snapshot = self.git.snapshot.clone();
        let locale = self.locale;
        let selected = self.selected.as_ref().map(|(path, _)| path.clone());
        let owner = cx.weak_entity();
        let scroll = self.directory_scroll.clone();
        let list = uniform_list("project-file-entries", rows.len(), move |range, _, cx| {
            let palette = palette(cx);
            range
                .map(|index| {
                    let row = &rows[index];
                    let indent = px(row.depth().min(12) as f32 * 12.);
                    let base = h_flex().w_full().h(px(30.)).min_w_0().px_3();
                    let (path, kind) = match row {
                        TreeRow::Entry { path, kind, .. } => (path, kind),
                        TreeRow::Status { label, .. } => {
                            return base
                                .child(
                                    div()
                                        .pl(px(8.) + indent)
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .text_color(color(palette.glass_faint))
                                        .child(label.clone()),
                                )
                                .into_any_element();
                        }
                    };
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let (icon, chevron, accessibility_label) = match kind {
                        EntryKind::Folder { expanded: true } => (
                            IconName::FolderOpen,
                            Some(IconName::ChevronDown),
                            match locale {
                                Locale::Chinese => format!("折叠 {name}"),
                                _ => format!("Collapse {name}"),
                            },
                        ),
                        EntryKind::Folder { expanded: false } => (
                            IconName::Folder,
                            Some(IconName::ChevronRight),
                            match locale {
                                Locale::Chinese => format!("展开 {name}"),
                                _ => format!("Expand {name}"),
                            },
                        ),
                        EntryKind::File => (IconName::File, None, name.to_string()),
                    };
                    let is_folder = chevron.is_some();
                    let owner = owner.clone();
                    let path = path.clone();
                    let active = !is_folder && selected.as_ref() == Some(&path);
                    let change = (!is_folder)
                        .then(|| snapshot.as_ref().and_then(|repo| repo.change(&path)))
                        .flatten();
                    let icon_color = if active {
                        color(palette.strong)
                    } else {
                        color(palette.glass_muted)
                    };
                    base.child(
                        sidebar_row_button(
                            SharedString::from(format!("project-file/{path:?}")),
                            active,
                            cx,
                        )
                        .pl(px(8.) + indent)
                        .accessibility_label(accessibility_label)
                        .tooltip(display_path(&path))
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .items_center()
                                .gap(px(7.))
                                .child(
                                    Icon::new(icon)
                                        .size(px(14.))
                                        .flex_none()
                                        .text_color(icon_color),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_sm()
                                        .child(name.into_owned()),
                                )
                                .children(chevron.map(|glyph| {
                                    Icon::new(glyph)
                                        .size(px(12.))
                                        .flex_none()
                                        .text_color(color(palette.glass_faint))
                                }))
                                .children(
                                    change.map(|change| git::badge(change.summary_code(), cx)),
                                ),
                        )
                        .on_click(move |event, window, cx| {
                            let _ = owner.update(cx, |view, cx| {
                                if is_folder {
                                    view.dispatch(Action::ToggleFolder(path.clone()), cx);
                                } else {
                                    view.select_preview(
                                        Action::Select(path.clone()),
                                        event.click_count() == 2,
                                        window,
                                        cx,
                                    );
                                }
                            });
                        }),
                    )
                    .into_any_element()
                })
                .collect()
        })
        .track_scroll(&scroll)
        .pb_2()
        .flex_1()
        .min_h_0();
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(list)
            .child(Scrollbar::vertical(&scroll))
            .into_any_element()
    }

    fn render_file(&self, cx: &mut Context<Self>) -> AnyElement {
        let locale = self.locale;
        let palette = palette(cx);
        let git_view = self.git.previewing_diff;
        let Some((path, preview)) = &self.selected else {
            return v_flex()
                .bg(color(palette.bg))
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(self.preview_header(None, None, cx))
                .child(empty_state(
                    IconName::Folder,
                    locale.text("Select a file to preview", "选择右侧文件以预览内容"),
                    locale.text(
                        "Browse local project source files, folders, and readonly Git diffs.",
                        "支持查看本机项目源码、目录结构与只读 Git 差异。",
                    ),
                    cx,
                ))
                .into_any_element();
        };
        let metadata = (!git_view)
            .then(|| match preview {
                Load::Ready(preview) => match preview.as_ref() {
                    FilePreview::Text { text, lines, .. } => {
                        let count = if text.is_empty() { 0 } else { lines.len() };
                        let label = match locale {
                            Locale::Chinese => format!("{count} 行"),
                            _ if count == 1 => "1 line".to_owned(),
                            _ => format!("{count} lines"),
                        };
                        Some(
                            style_language(path)
                                .map_or_else(|| label.clone(), |lang| format!("{lang} · {label}")),
                        )
                    }
                    FilePreview::Binary { .. } | FilePreview::TooLarge { .. } => None,
                },
                Load::Loading | Load::Failed(_) => None,
            })
            .flatten();
        let body = if git_view {
            self.render_patch(cx).unwrap_or_else(|| {
                empty_state(
                    IconName::GitBranch,
                    locale.text("No Git changes for this file", "此文件没有变更"),
                    locale.text(
                        "Pick a changed file from the sidebar, or click Locate in files to view its source.",
                        "可在右侧切换已修改的文件，或点右上角「在文件中定位」查看源码。",
                    ),
                    cx,
                )
            })
        } else {
            match preview {
                Load::Loading => empty_state(
                    IconName::File,
                    locale.text("Loading file…", "正在读取文件…"),
                    "",
                    cx,
                ),
                Load::Failed(error) => empty_state(
                    IconName::File,
                    locale.text("Could not read this file", "无法读取此文件"),
                    error.to_string(),
                    cx,
                ),
                Load::Ready(preview) => match preview.as_ref() {
                    FilePreview::Text { text, .. } if text.is_empty() => empty_state(
                        IconName::File,
                        locale.text("This file is empty", "此文件为空"),
                        locale.text("This file has 0 lines.", "文件内容为空，共 0 行。"),
                        cx,
                    ),
                    FilePreview::Text { .. } => code(
                        preview.clone(),
                        files::is_markdown(path),
                        ("project-file-lines", self.request),
                        self.text_selection.clone(),
                        &self.file_scroll,
                        cx,
                    ),
                    FilePreview::Binary { bytes } => {
                        let size = files::format_size(*bytes);
                        empty_state(
                            IconName::Image,
                            match locale {
                                Locale::Chinese => format!("二进制文件 · {size}"),
                                _ => format!("Binary file · {size}"),
                            },
                            locale.text(
                                "Non-UTF-8 files cannot be previewed directly. Open them in a local app.",
                                "非 UTF-8 文本文件暂不支持直接预览，可在本地默认应用中查看。",
                            ),
                            cx,
                        )
                    }
                    FilePreview::TooLarge { bytes } => {
                        let size = files::format_size(*bytes);
                        empty_state(
                            IconName::File,
                            match locale {
                                Locale::Chinese => format!("文件超过 256 KiB 预览上限 · {size}"),
                                _ => format!("File exceeds 256 KiB preview limit · {size}"),
                            },
                            locale.text(
                                "Large text files are not loaded automatically to keep the desktop responsive.",
                                "为保持桌面端响应速度，超大文本文件不会自动载入完整内容。",
                            ),
                            cx,
                        )
                    }
                },
            }
        };
        let notes_bar = self.render_file_annotations_bar(path, cx);
        v_flex()
            .bg(color(palette.bg))
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(self.preview_header(Some(path), metadata, cx))
            .child(body)
            .children(notes_bar)
            .into_any_element()
    }

    fn preview_header(
        &self,
        path: Option<&Path>,
        metadata: Option<String>,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = palette(cx);
        let locale = self.locale;
        let directory = path
            .and_then(Path::parent)
            .map_or_else(|| self.root.clone(), |parent| self.root.join(parent));
        h_flex()
            .px(px(18.))
            .py_2()
            .flex_none()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(color(palette.border))
            .bg(color(palette.bg))
            .when(self.git.previewing_diff, |row| {
                row.child(
                    Icon::new(IconName::Diff)
                        .size(px(15.))
                        .text_color(color(palette.muted)),
                )
            })
            .when(path.is_none(), |row| {
                row.child(
                    div()
                        .text_sm()
                        .child(locale.text("Project files", "项目文件")),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(monospace_font())
                    .text_xs()
                    .text_color(color(palette.muted))
                    .child(display_path(&directory)),
            )
            .when(path.is_some(), |row| {
                row.child(
                    div()
                        .flex_none()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(color(palette.border))
                        .bg(color(palette.group))
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .line_height(px(15.))
                        .text_color(color(palette.muted))
                        .child(locale.text("Readonly", "只读")),
                )
            })
            .child(self.preview_tools(path, metadata, cx))
    }

    fn preview_tools(
        &self,
        path: Option<&Path>,
        metadata: Option<String>,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = palette(cx);
        let locale = self.locale;
        let git_view = self.git.previewing_diff;
        let mut tools = h_flex().flex_none().items_center().gap_2();
        if !git_view {
            if let Some(label) = metadata {
                tools = tools.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(color(palette.muted))
                        .child(label),
                );
            }
            if let Some(path) = path
                && self.selected_change().is_some()
            {
                let path = path.to_owned();
                tools = tools.child(
                    small_action_button("project-git-view-diff", cx)
                        .icon(Icon::new(IconName::Diff).size(px(13.)))
                        .label(locale.text("View diff", "查看 diff"))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.dispatch(Action::Git(git::Action::OpenDiff(path.clone())), cx)
                        })),
                );
            }
        } else {
            tools = self.append_git_preview_tools(tools, path, cx);
            if let Some(path) = path {
                let path = path.to_owned();
                tools = tools.child(
                    small_action_button("project-git-locate-file", cx)
                        .icon(Icon::new(IconName::File).size(px(13.)))
                        .label(locale.text("Locate in files", "在文件中定位"))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.dispatch(Action::LocateInFiles(path.clone()), cx)
                        })),
                );
            }
        }
        if let Some(path) = path
            && let Some(owner) = self.owner.clone()
        {
            tools = tools.child(self.annotate_button(path, owner, cx));
        }
        tools
    }

    fn current_selection_excerpt(&self) -> Option<(String, (usize, usize), bool)> {
        if self.git.previewing_diff {
            self.git
                .patch_selection()
                .and_then(|sel| sel.selected_excerpt())
                .map(|(excerpt, lines)| (excerpt, lines, true))
        } else {
            self.text_selection
                .as_ref()
                .and_then(|sel| sel.selected_excerpt())
                .map(|(excerpt, lines)| (excerpt, lines, false))
        }
    }

    fn annotate_button(
        &self,
        path: &Path,
        owner: WeakEntity<Conversation>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let locale = self.locale;
        let browser = cx.weak_entity();
        let project_root = self.root.to_string_lossy().into_owned();
        let rel_path = path.to_string_lossy().into_owned();
        let trigger = small_action_button("project-file-annotate", cx)
            .icon(Icon::new(IconName::Pencil).size(px(13.)))
            .label(locale.text("Annotate", "批注"));

        Popover::new("project-file-annotate-popover")
            .anchor(Anchor::BottomRight)
            .w(px(360.))
            .p_3()
            .trigger(trigger)
            .content(move |_, window, cx| {
                let popover = cx.entity();
                let selection = browser
                    .upgrade()
                    .and_then(|b| b.read(cx).current_selection_excerpt());
                let Some((excerpt, lines, is_diff)) = selection else {
                    return div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(locale.text(
                            "Select lines in the file or diff view first, then click Annotate.",
                            "请先在源码或差异视图中拖选代码，再点击「批注」。",
                        ))
                        .into_any_element();
                };
                let input = window.use_keyed_state(
                    SharedString::from(format!(
                        "annotate-input/{rel_path}/{}-{}",
                        lines.0, lines.1
                    )),
                    cx,
                    |window, cx| {
                        InputState::new(window, cx)
                            .placeholder(locale.text("Write your review comment…", "输入批注意见…"))
                    },
                );
                let preview = excerpt.lines().take(8).collect::<Vec<_>>().join("\n");
                let line_label = if lines.0 == lines.1 {
                    format!("{rel_path}:{}", lines.0)
                } else {
                    format!("{rel_path}:{}-{}", lines.0, lines.1)
                };

                let save_owner = owner.clone();
                let save_root = project_root.clone();
                let save_path = rel_path.clone();
                let save_excerpt = excerpt.clone();
                let save_input = input.clone();
                let save_popover = popover.clone();

                let attach_owner = owner.clone();
                let attach_root = project_root.clone();
                let attach_path = rel_path.clone();
                let attach_excerpt = excerpt.clone();
                let attach_input = input.clone();
                let attach_popover = popover.clone();

                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(cx.theme().foreground)
                            .child(line_label),
                    )
                    .child(
                        div()
                            .p_2()
                            .rounded_sm()
                            .bg(cx.theme().muted)
                            .font_family(monospace_font())
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .max_h(px(120.))
                            .overflow_y_scrollbar()
                            .child(preview),
                    )
                    .child(Input::new(&input).small())
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_1p5()
                            .child(
                                Button::new("annotate-save-only")
                                    .xsmall()
                                    .outline()
                                    .label(locale.text("Save note", "保存批注"))
                                    .on_click(move |_, window, cx| {
                                        let comment = save_input.read(cx).value().trim().to_owned();
                                        if comment.is_empty() {
                                            return;
                                        }
                                        let _ = save_owner.update(cx, |view, cx| {
                                            view.dispatch(
                                                DesktopAction::AddReviewAnnotation {
                                                    project_root: save_root.clone(),
                                                    path: save_path.clone(),
                                                    lines: Some(lines),
                                                    is_diff,
                                                    excerpt: save_excerpt.clone(),
                                                    comment,
                                                },
                                                window,
                                                cx,
                                            );
                                        });
                                        save_popover.update(cx, |s, cx| s.dismiss(window, cx));
                                    }),
                            )
                            .child(
                                Button::new("annotate-save-attach")
                                    .xsmall()
                                    .primary()
                                    .label(locale.text("Save & attach", "保存并加入发送区"))
                                    .on_click(move |_, window, cx| {
                                        let comment =
                                            attach_input.read(cx).value().trim().to_owned();
                                        if comment.is_empty() {
                                            return;
                                        }
                                        let _ = attach_owner.update(cx, |view, cx| {
                                            view.dispatch(
                                                DesktopAction::AddReviewAnnotation {
                                                    project_root: attach_root.clone(),
                                                    path: attach_path.clone(),
                                                    lines: Some(lines),
                                                    is_diff,
                                                    excerpt: attach_excerpt.clone(),
                                                    comment,
                                                },
                                                window,
                                                cx,
                                            );
                                            if let Some(last) =
                                                view.state.annotations.items().last()
                                            {
                                                let id = last.id;
                                                view.dispatch(
                                                    DesktopAction::AttachAnnotationToDraft(id),
                                                    window,
                                                    cx,
                                                );
                                            }
                                        });
                                        attach_popover.update(cx, |s, cx| s.dismiss(window, cx));
                                    }),
                            ),
                    )
                    .into_any_element()
            })
    }

    fn render_file_annotations_bar(
        &self,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let owner = self.owner.as_ref()?.upgrade()?;
        let root_str = self.root.to_string_lossy().into_owned();
        let rel_str = path.to_string_lossy().into_owned();
        let notes: Vec<_> = owner
            .read(cx)
            .state
            .annotations
            .for_file(&root_str, &rel_str)
            .cloned()
            .collect();
        if notes.is_empty() {
            return None;
        }
        let locale = self.locale;
        let palette = palette(cx);
        let owner_weak = owner.downgrade();
        let all_owner = owner_weak.clone();

        Some(
            v_flex()
                .flex_none()
                .border_t_1()
                .border_color(color(palette.border))
                .bg(color(palette.group))
                .px_4()
                .py_2()
                .gap_1p5()
                .max_h(px(160.))
                .overflow_y_scrollbar()
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(color(palette.muted))
                                .child(match locale {
                                    Locale::English => format!("Review notes ({})", notes.len()),
                                    Locale::Chinese => format!("本文件批注 ({})", notes.len()),
                                }),
                        )
                        .child(
                            Button::new("file-notes-attach-all")
                                .xsmall()
                                .outline()
                                .label(locale.text("Attach all to composer", "全部加入发送区"))
                                .on_click(move |_, window, cx| {
                                    let _ = all_owner.update(cx, |view, cx| {
                                        view.dispatch(
                                            DesktopAction::AttachAllAnnotationsToDraft,
                                            window,
                                            cx,
                                        );
                                    });
                                }),
                        ),
                )
                .children(notes.into_iter().map(|note| {
                    let note_id = note.id;
                    let line_tag = match note.lines {
                        Some((s, e)) if s == e => format!("L{s}"),
                        Some((s, e)) => format!("L{s}-{e}"),
                        None => String::new(),
                    };
                    let attach_owner = owner_weak.clone();
                    let delete_owner = owner_weak.clone();
                    let edit_owner = owner_weak.clone();
                    let current_comment = note.comment.clone();

                    h_flex()
                        .id(SharedString::from(format!("file-note-row/{note_id}")))
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .bg(cx.theme().background)
                        .border_1()
                        .border_color(cx.theme().border)
                        .when(!line_tag.is_empty(), |row| {
                            row.child(
                                div()
                                    .flex_none()
                                    .font_family(monospace_font())
                                    .text_xs()
                                    .text_color(cx.theme().primary)
                                    .child(line_tag),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .truncate()
                                .text_color(cx.theme().foreground)
                                .child(note.comment.clone()),
                        )
                        .child(
                            Popover::new(SharedString::from(format!("edit-note-pop/{note_id}")))
                                .anchor(Anchor::TopRight)
                                .w(px(300.))
                                .p_2()
                                .trigger(
                                    Button::new(SharedString::from(format!("edit-note/{note_id}")))
                                        .xsmall()
                                        .ghost()
                                        .icon(IconName::Pencil)
                                        .tooltip(locale.text("Edit note", "编辑批注")),
                                )
                                .content(move |_, window, cx| {
                                    let popover = cx.entity();
                                    let initial = current_comment.clone();
                                    let input = window.use_keyed_state(
                                        SharedString::from(format!("edit-note-input/{note_id}")),
                                        cx,
                                        |window, cx| {
                                            InputState::new(window, cx).default_value(initial)
                                        },
                                    );
                                    let save_owner = edit_owner.clone();
                                    let save_input = input.clone();
                                    v_flex()
                                        .gap_2()
                                        .child(Input::new(&input).small())
                                        .child(
                                            h_flex().justify_end().child(
                                                Button::new(SharedString::from(format!(
                                                    "save-edit-note/{note_id}"
                                                )))
                                                .xsmall()
                                                .primary()
                                                .label(locale.text("Save", "保存"))
                                                .on_click(move |_, window, cx| {
                                                    let updated = save_input
                                                        .read(cx)
                                                        .value()
                                                        .trim()
                                                        .to_owned();
                                                    if updated.is_empty() {
                                                        return;
                                                    }
                                                    let _ = save_owner.update(cx, |view, cx| {
                                                        view.dispatch(
                                                            DesktopAction::UpdateReviewAnnotation {
                                                                id: note_id,
                                                                comment: updated,
                                                            },
                                                            window,
                                                            cx,
                                                        );
                                                    });
                                                    popover
                                                        .update(cx, |s, cx| s.dismiss(window, cx));
                                                }),
                                            ),
                                        )
                                        .into_any_element()
                                }),
                        )
                        .child(
                            Button::new(SharedString::from(format!("attach-note/{note_id}")))
                                .xsmall()
                                .ghost()
                                .label(locale.text("Attach", "加入发送区"))
                                .on_click(move |_, window, cx| {
                                    let _ = attach_owner.update(cx, |view, cx| {
                                        view.dispatch(
                                            DesktopAction::AttachAnnotationToDraft(note_id),
                                            window,
                                            cx,
                                        );
                                    });
                                }),
                        )
                        .child(
                            Button::new(SharedString::from(format!("remove-note/{note_id}")))
                                .xsmall()
                                .ghost()
                                .icon(IconName::X)
                                .accessibility_label(locale.text("Delete note", "删除批注"))
                                .on_click(move |_, window, cx| {
                                    let _ = delete_owner.update(cx, |view, cx| {
                                        view.dispatch(
                                            DesktopAction::RemoveReviewAnnotation(note_id),
                                            window,
                                            cx,
                                        );
                                    });
                                }),
                        )
                }))
                .into_any_element(),
        )
    }
}

impl Render for Browser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.observe_git_visibility(window, cx);
        let locale = self.locale;
        let palette = palette(cx);
        let layout = div()
            .id("local-project-file-browser")
            .test_support()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .when(self.session_project.is_none(), |layout| {
                layout.child(self.render_file(cx))
            })
            .when(self.session_project.is_some(), |layout| {
                layout.w(px(SIDEBAR_WIDTH))
            });
        if self.sidebar_collapsed {
            return layout;
        }
        let (control_icon, control_label) = if self.session_project.is_some() {
            (
                IconName::ArrowLeftRight,
                locale.text("Choose another project", "切换项目"),
            )
        } else {
            (
                IconName::X,
                locale.text("Close project browser", "关闭项目浏览"),
            )
        };
        let github = self.github.as_ref().filter(|(owner, key)| {
            owner
                .upgrade()
                .is_some_and(|v| v.read(cx).state.project_github_available(&key.0))
        });
        let icon = if let Some((owner, key)) = &self.github {
            super::projects::github::project_icon(
                owner,
                key.clone(),
                gpui_kit::component::IconName::Folder,
                window,
                cx,
            )
        } else {
            Icon::new(IconName::Folder)
                .size(px(14.))
                .flex_none()
                .text_color(color(palette.glass_muted))
                .into_any_element()
        };
        let project_name = SharedString::from(self.name.clone());
        layout.child(
            sidebar_surface(cx)
                .child(
                    v_flex().flex_none().px_3().pt(px(6.)).pb_1().child(
                        h_flex()
                            .h(px(28.))
                            .pl_2()
                            .pr(px(2.))
                            .gap(px(2.))
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .flex_1()
                                    .items_center()
                                    .gap(px(7.))
                                    .child(icon)
                                    .child(
                                        div()
                                            .id("project-files-title")
                                            .min_w_0()
                                            .truncate()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(color(palette.strong))
                                            .child(project_name.clone())
                                            .tooltip(move |window, cx| {
                                                gpui_kit::component::tooltip::Tooltip::new(
                                                    project_name.clone(),
                                                )
                                                .build(window, cx)
                                            }),
                                    ),
                            )
                            .when_some(github, |row, (owner, key)| {
                                let owner = owner.clone();
                                let key = key.clone();
                                row.child(
                                    mini_icon_button(
                                        "project-files-github",
                                        IconName::CircleDot,
                                        "GitHub Issues",
                                        cx,
                                    )
                                    .on_click(
                                        move |_, w, cx| {
                                            let _ = owner.update(cx, |view, cx| {
                                                view.dispatch(
                                                    super::projects::github::entry(key.clone()),
                                                    w,
                                                    cx,
                                                )
                                            });
                                        },
                                    ),
                                )
                            })
                            .when_some(
                                self.return_label
                                    .as_ref()
                                    .zip(self.session_project.as_ref()),
                                |row, (label, (owner, _))| {
                                    let owner = owner.clone();
                                    row.child(
                                        mini_icon_button(
                                            "switch-session-project",
                                            IconName::Undo2,
                                            label.clone(),
                                            cx,
                                        )
                                        .on_click(
                                            move |_, window, cx| {
                                                let _ = owner.update(cx, |view, cx| {
                                                    view.dispatch(
                                                        DesktopAction::UseSessionProject,
                                                        window,
                                                        cx,
                                                    )
                                                });
                                            },
                                        ),
                                    )
                                },
                            )
                            .child(
                                mini_icon_button(
                                    "close-project-files",
                                    control_icon,
                                    control_label,
                                    cx,
                                )
                                .when(self.session_project.is_none(), |button| {
                                    button.tooltip_with_action(
                                        control_label,
                                        &super::WorkspaceCommand::ClosePane,
                                        Some("MeerkatWorkspace"),
                                    )
                                })
                                .on_click(
                                    cx.listener(|view, _, window, cx| (view.close)(window, cx)),
                                ),
                            ),
                    ),
                )
                .when(self.git.changes_visible(), |sidebar| {
                    sidebar.child(self.render_branch_bar(window, cx))
                })
                .children(self.git_error_banner(cx))
                .child(if self.git.changes_visible() {
                    self.render_changes(cx)
                } else {
                    self.render_directory(cx)
                }),
        )
    }
}

fn sidebar_row_button(id: impl Into<ElementId>, active: bool, cx: &App) -> Button {
    let palette = palette(cx);
    let variant = if active {
        ButtonCustomVariant::new(cx)
            .color(color(palette.row_active))
            .foreground(color(palette.strong))
            .hover(color(palette.row_active))
            .active(color(palette.row_active))
    } else {
        ButtonCustomVariant::new(cx)
            .color(transparent_black())
            .foreground(color(palette.text))
            .hover(color(palette.row_hover))
            .active(color(palette.row_active))
    };
    Button::new(id)
        .small()
        .custom(variant)
        .selected(active)
        .w_full()
        .min_w_0()
        .h(px(30.))
        .px_2()
        .rounded(px(7.))
        .justify_start()
        .when(active, |button| button.font_weight(FontWeight::SEMIBOLD))
}

fn small_action_button(id: impl Into<ElementId>, cx: &App) -> Button {
    let palette = palette(cx);
    Button::new(id)
        .xsmall()
        .custom(
            ButtonCustomVariant::new(cx)
                .color(color(palette.user_bubble))
                .foreground(color(palette.text))
                .hover(color(palette.row_active))
                .active(color(palette.row_active)),
        )
        .h(px(22.))
        .px_2()
        .rounded(px(7.))
        .border_1()
        .border_color(color(palette.control_border))
        .text_xs()
}

fn mini_icon_button(
    id: impl Into<ElementId>,
    icon: IconName,
    label: impl Into<SharedString>,
    cx: &App,
) -> Button {
    let label = label.into();
    let palette = palette(cx);
    Button::new(id)
        .xsmall()
        .custom(
            ButtonCustomVariant::new(cx)
                .color(transparent_black())
                .foreground(color(palette.glass_muted))
                .hover(color(palette.row_active))
                .active(color(palette.row_active)),
        )
        .size(px(22.))
        .rounded(px(6.))
        .icon(Icon::new(icon).size(px(13.)))
        .tooltip(label.clone())
        .accessibility_label(label)
}

fn empty_state(
    icon: IconName,
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    cx: &App,
) -> AnyElement {
    let palette = palette(cx);
    let detail: SharedString = detail.into();
    v_flex()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .p_6()
        .bg(color(palette.code_bg))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(48.))
                .mb(px(6.))
                .rounded(px(12.))
                .border_1()
                .border_color(color(palette.border))
                .bg(color(palette.group))
                .text_color(color(palette.muted))
                .child(Icon::new(icon).size(px(22.))),
        )
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color(palette.strong))
                .text_center()
                .child(title.into()),
        )
        .when(!detail.is_empty(), |col| {
            col.child(
                div()
                    .max_w(px(360.))
                    .text_xs()
                    .line_height(px(18.))
                    .text_color(color(palette.muted))
                    .text_center()
                    .child(detail),
            )
        })
        .into_any_element()
}

fn style_language(path: &Path) -> Option<&'static str> {
    Some(
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "rs" => "Rust",
            "toml" => "TOML",
            "md" | "markdown" => "Markdown",
            "json" | "jsonc" => "JSON",
            "ts" | "tsx" => "TypeScript",
            "js" | "jsx" | "mjs" | "cjs" => "JavaScript",
            "py" => "Python",
            "sh" | "bash" | "zsh" => "Shell",
            "yaml" | "yml" => "YAML",
            "css" | "scss" | "less" => "CSS",
            "html" | "htm" => "HTML",
            "xml" | "svg" => "XML",
            "go" => "Go",
            "swift" => "Swift",
            "c" | "h" => "C",
            "cpp" | "cc" | "cxx" | "hpp" => "C++",
            "java" => "Java",
            "kt" | "kts" => "Kotlin",
            "rb" => "Ruby",
            "sql" => "SQL",
            "proto" => "Protobuf",
            _ => return None,
        },
    )
}

fn code_token_style(token: Option<Token>, markdown: bool, cx: &App) -> HighlightStyle {
    let palette = palette(cx);
    if markdown && token == Some(Token::Keyword) {
        return HighlightStyle {
            color: Some(color(palette.strong)),
            font_weight: Some(FontWeight::SEMIBOLD),
            ..Default::default()
        };
    }
    let foreground = match token {
        Some(token) => panel::token_color(Some(token), cx),
        None => color(palette.text),
    };
    HighlightStyle {
        color: Some(foreground),
        ..Default::default()
    }
}

fn code(
    preview: Arc<FilePreview>,
    markdown: bool,
    id: (&'static str, u64),
    selection: Option<std::rc::Rc<SourceSelection>>,
    scroll: &UniformListScrollHandle,
    cx: &App,
) -> AnyElement {
    let FilePreview::Text {
        lines, widest_line, ..
    } = preview.as_ref()
    else {
        return div().into_any_element();
    };
    let count = lines.len();
    let widest_line = *widest_line;
    let outer_palette = palette(cx);
    let digits = count.max(1).ilog10() as usize + 1;
    let gutter_width =
        px((digits.max(3) as f32 * f32::from(cx.theme().mono_font_size) * 0.67 + 20.).max(44.));
    let source = selection.clone();
    let list = uniform_list(id, count, move |range, _, cx| {
        let palette = palette(cx);
        let FilePreview::Text {
            text,
            lines,
            tokens,
            ..
        } = preview.as_ref()
        else {
            return Vec::new();
        };
        range
            .map(|index| {
                let line = crate::ui_support::preview::line_text(text, lines, index);
                div()
                    .id(("project-file-line", index))
                    .test_support()
                    .flex()
                    .items_center()
                    .h(cx.theme().mono_font_size + px(9.))
                    .min_w_full()
                    .pr(px(20.))
                    .font_family(monospace_font())
                    .text_size(cx.theme().mono_font_size)
                    .whitespace_nowrap()
                    .text_color(color(palette.text))
                    .hover(|row| row.bg(color(palette.row_hover).opacity(0.55)))
                    .child(
                        div()
                            .w(gutter_width)
                            .flex_none()
                            .pr_3()
                            .mr(px(14.))
                            .border_r_1()
                            .border_color(color(palette.border))
                            .text_right()
                            .text_size(cx.theme().mono_font_size)
                            .text_color(color(palette.faint))
                            .child((index + 1).to_string()),
                    )
                    .when_some(source.as_ref(), |row, selection| {
                        row.child(selection.line(lines[index], line, tokens, markdown, cx))
                    })
                    .into_any_element()
            })
            .collect()
    })
    .track_scroll(scroll)
    .with_width_from_item(widest_line)
    .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
    .pt_2()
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

#[cfg(test)]
mod tests {
    use super::Browser;
    use gpui_kit::{
        AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled,
        TestAppContext, Window, base::ScrollbarHandle, div, px, test::TestWindowExt,
    };
    use meerkat_presentation::language::Locale;
    use std::path::PathBuf;

    struct Workspace(Entity<Browser>);

    impl Render for Workspace {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let picker = self.0.update(cx, |browser, cx| browser.titlebar_picker(cx));
            div()
                .size_full()
                .flex()
                .flex_col()
                .children(picker)
                .child(self.0.clone())
        }
    }

    #[gpui_kit::test]
    fn switching_to_picker_renders_pinned_project_after_owner_update(cx: &mut TestAppContext) {
        use gpui_kit::{App, component::button::Button};

        #[derive(Default)]
        struct PickerHost {
            choosing: bool,
            selected: Option<String>,
        }
        impl Render for PickerHost {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                if !self.choosing {
                    return Button::new("switch-project")
                        .label("Switch")
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.choosing = true;
                            cx.notify();
                        }))
                        .into_any_element();
                }
                let project = |id: &str| {
                    (
                        (crate::state::fixtures::host(), id.to_owned()),
                        id.to_owned(),
                        true,
                    )
                };
                let owner = cx.entity();
                let rows = super::ProjectPickerRows {
                    pinned: Some(project("pinned")),
                    projects: vec![project("other")],
                    project_button: move |(_, name, _), _, _, cx: &mut App| {
                        // GitHub icons read their owning view while constructing the row.
                        assert!(owner.read(cx).choosing);
                        let owner = owner.clone();
                        let id = name.clone();
                        Button::new(SharedString::from(id.clone()))
                            .label(name.clone())
                            .on_click(move |_, _, cx| {
                                owner.update(cx, |view, _| view.selected = Some(id.clone()))
                            })
                    },
                };
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(rows)
                    .into_any_element()
            }
        }
        cx.update(|cx| {
            crate::gpui_dev::init_test_theme(cx);
        });
        let (window, view) =
            crate::gpui_test::open_window(cx, None, |_, cx| cx.new(|_| PickerHost::default()));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click("switch-project", cx);
            window.render_frame(cx);
            for id in ["pinned", "other"] {
                window.click(id, cx);
                assert_eq!(view.read(cx).selected.as_deref(), Some(id));
            }
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn external_save_updates_the_open_file_and_directory(cx: &mut TestAppContext) {
        use std::time::Duration;
        let (events, receiver) = tokio::sync::broadcast::channel(8);
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("source.txt");
        std::fs::write(&path, "before").unwrap();
        let browser = cx.update(|cx| {
            cx.new(|cx| {
                let mut browser = Browser::new(
                    root.path().into(),
                    "Project".into(),
                    Locale::English,
                    |_, _| {},
                    cx,
                );
                browser._watch = Some(super::watch::receive(
                    root.path().to_owned(),
                    Vec::new(),
                    None,
                    receiver,
                    cx,
                ));
                browser.dispatch(super::Action::Select("source.txt".into()), cx);
                browser
            })
        });
        cx.run_until_parked();
        let replacement = root.path().join("new.tmp");
        std::fs::write(&replacement, "after").unwrap();
        std::fs::rename(replacement, path).unwrap();
        std::fs::create_dir(root.path().join("new-dir")).unwrap();

        let event = notify::Event::new(notify::EventKind::Any)
            .add_path(root.path().join("source.txt"))
            .add_path(root.path().join("new-dir"));
        events.send(Some(event)).unwrap();
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(150));
        cx.run_until_parked();
        cx.update(|cx| {
            let view = browser.read(cx);
            assert!(matches!(&view.selected, Some((_, super::Load::Ready(file)))
                if matches!(file.as_ref(), super::FilePreview::Text { text, .. } if text == "after")));
            assert!(view.tree_rows.iter().any(|row| matches!(row, super::TreeRow::Entry { path, .. } if path == std::path::Path::new("new-dir"))));
        });
    }

    #[gpui_kit::test]
    fn switching_git_list_keeps_source_and_drag_copies_only_selected_text(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let source = "fn example() {\n\n    中文();\n}";
        let name = "example.rs";
        std::fs::write(root.path().join(name), source).unwrap();
        assert!(
            std::process::Command::new("git")
                .current_dir(root.path())
                .args(["init", "-q"])
                .status()
                .unwrap()
                .success()
        );
        let browser = cx.update(|cx| {
            crate::gpui_dev::init_test_theme(cx);
            cx.new(|cx| {
                let mut browser = Browser::new(
                    root.path().into(),
                    "Project".into(),
                    Locale::English,
                    |_, _| {},
                    cx,
                );
                browser.dispatch(super::Action::Select(name.into()), cx);
                browser
            })
        });
        let handle =
            crate::gpui_test::open_window(cx, None, |_, cx| cx.new(|_| Workspace(browser))).0;
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("project-git-changes", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("project-git-view-diff").is_some());
            assert!(window.try_find("project-git-locate-file").is_none());
            let first = window.find(("preview-source", 0usize)).bounds();
            let last = window
                .find(("preview-source", source.find("    中文").unwrap()))
                .bounds();
            window.drag(
                gpui_kit::point(first.left() + px(1.), first.center().y),
                gpui_kit::point(last.left() + px(150.), last.center().y),
                cx,
            );
            window.press(
                if cfg!(target_os = "macos") {
                    "cmd-c"
                } else {
                    "ctrl-c"
                },
                cx,
            );
            let copied = cx.read_from_clipboard().and_then(|item| item.text());
            assert_eq!(copied.as_deref(), Some("fn example() {\n\n    中文();"));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn commit_history_picker_opens_files_and_historical_diff(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .current_dir(tmp.path())
                .args([
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.org",
                    "-c",
                    "core.hooksPath=.git/no-hooks",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            String::from_utf8_lossy(&output.stdout).trim().to_owned()
        };
        git(&["init", "-q"]);
        std::fs::write(tmp.path().join("file.txt"), "historic\n").unwrap();
        for index in 0..256 {
            std::fs::write(tmp.path().join(format!("z-{index:03}")), "more files").unwrap();
        }
        git(&["add", "."]);
        git(&["commit", "-qm", "add historic file"]);
        let id = git(&["rev-parse", "HEAD"]);
        std::fs::write(tmp.path().join("file.txt"), "working tree\n").unwrap();
        let browser = cx.update(|cx| {
            crate::gpui_dev::init_test_theme(cx);
            cx.set_reduce_motion(true);
            cx.new(|cx| {
                Browser::new(
                    tmp.path().into(),
                    "Project".into(),
                    Locale::English,
                    |_, _| {},
                    cx,
                )
            })
        });
        let handle =
            crate::gpui_test::open_window(cx, None, |_, cx| cx.new(|_| Workspace(browser))).0;
        let file_button = gpui_kit::ElementId::from(std::sync::Arc::<std::path::Path>::from(
            std::path::Path::new("file.txt"),
        ));
        for button in [
            gpui_kit::ElementId::from("project-git-history"),
            gpui_kit::SharedString::from(id.clone()).into(),
            file_button.clone(),
        ] {
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                if button == file_button {
                    let row = |index| {
                        gpui_kit::ElementId::from(std::sync::Arc::<std::path::Path>::from(
                            std::path::Path::new(&format!("z-{index:03}")),
                        ))
                    };
                    let drawn = (0..256)
                        .filter(|i| window.try_find(row(*i)).is_some())
                        .count();
                    assert!((1..100).contains(&drawn), "{drawn} changed files laid out");
                    assert!(window.try_find(row(255)).is_none());
                    window.press("end", cx);
                    window.render_frame(cx);
                    assert!(window.try_find(row(255)).is_some());
                    window.press("home", cx);
                    window.render_frame(cx);
                }
                window.click(button, cx);
            })
            .unwrap();
        }
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(("project-file-line", 1usize)).is_some());
            window.click("history-back", cx);
            assert!(window.try_find(file_button).is_some());
            window.click("history-back", cx);
            assert!(window.try_find(gpui_kit::SharedString::from(id)).is_some());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn git_toolbar_pulls_and_pushes_tracked_branches(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let remote = temp.path().join("upstream");
        let local = temp.path().join("local");
        let path = PathBuf::from("file.txt");
        let git = |root: &std::path::Path, args: &[&str]| {
            let output = std::process::Command::new("git")
                .current_dir(root)
                .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
                .args([
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=.git/no-hooks",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        };
        git(
            temp.path(),
            &["init", "-qb", "main", remote.to_str().unwrap()],
        );
        git(
            &remote,
            &["config", "receive.denyCurrentBranch", "updateInstead"],
        );
        std::fs::write(remote.join(&path), "before\n").unwrap();
        git(&remote, &["add", "."]);
        git(&remote, &["commit", "-qm", "initial"]);
        git(
            temp.path(),
            &[
                "clone",
                "-q",
                remote.to_str().unwrap(),
                local.to_str().unwrap(),
            ],
        );
        std::fs::write(remote.join(&path), "after\n").unwrap();
        std::fs::write(remote.join("new.txt"), "new file\n").unwrap();
        git(&remote, &["add", "."]);
        git(&remote, &["commit", "-qm", "update"]);

        let browser = cx.update(|cx| {
            crate::gpui_dev::init_test_theme(cx);
            cx.set_reduce_motion(true);
            cx.new(|cx| {
                let mut browser = Browser::new(
                    local.clone(),
                    "Repository".into(),
                    Locale::English,
                    |_, _| {},
                    cx,
                );
                browser.dispatch(super::Action::Select(path.clone()), cx);
                browser
            })
        });
        let (handle, _) =
            crate::gpui_test::open_window(cx, None, |_, cx| cx.new(|_| Workspace(browser.clone())));
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("project-git-changes", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("project-git-pull", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            let browser = browser.read(cx);
            let Some((selected, super::Load::Ready(preview))) = &browser.selected else {
                panic!("expected a loaded file preview");
            };
            assert_eq!(selected, &path);
            assert!(matches!(preview.as_ref(), super::FilePreview::Text { text, .. } if text.lines().eq(["after"])));
            assert!(browser.tree_rows.iter().any(|row| matches!(row, super::TreeRow::Entry { path, .. } if path == std::path::Path::new("new.txt"))));
        });
        git(&local, &["commit", "--allow-empty", "-qm", "local update"]);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("project-git-push", cx);
        })
        .unwrap();
        cx.run_until_parked();
        let pushed = std::process::Command::new("git")
            .current_dir(&remote)
            .args(["log", "-1", "--format=%s"])
            .output()
            .unwrap();
        assert!(pushed.status.success());
        assert_eq!(pushed.stdout, b"local update\n");
    }

    #[gpui_kit::test]
    fn git_menu_creates_and_switches_local_branches(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .current_dir(root.path())
                .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
                .args([
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=.git/no-hooks",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        };
        git(&["init", "-qb", "main"]);
        git(&["commit", "--allow-empty", "-qm", "initial"]);
        let browser = cx.update(|cx| {
            crate::gpui_dev::init_test_theme(cx);
            cx.set_reduce_motion(true);
            cx.new(|cx| {
                Browser::new(
                    root.path().into(),
                    "Repository".into(),
                    Locale::English,
                    |_, _| {},
                    cx,
                )
            })
        });
        let (handle, _) =
            crate::gpui_test::open_window(cx, None, |_, cx| cx.new(|_| Workspace(browser.clone())));
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("project-git-changes", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("project-git-more", cx);
            let mut menu = window.within("popup-menu");
            let item = menu.find_by_label("Create branch…");
            menu.click(item.path().last().unwrap().clone(), cx);
            window.click("project-git-branch-name", cx);
            window.input("feature/test", cx);
            window.click("project-git-create-branch", cx);
        })
        .unwrap();
        cx.run_until_parked();
        let current = || {
            crate::project_files::git::status(root.path())
                .unwrap()
                .unwrap()
        };
        assert_eq!(current().branch(), "feature/test");

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("project-git-more", cx);
            let mut menu = window.within("popup-menu");
            let item = menu.find_by_label("Switch branch…");
            menu.click(item.path().last().unwrap().clone(), cx);
            window.click("project-git-choice-submit", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(current().branch(), "main");
    }

    #[gpui_kit::test]
    fn stages_unstages_and_commits_deleted_files_from_the_changes_list(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let path = PathBuf::from("removed.txt");
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .current_dir(root.path())
                .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
                .args([
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=.git/no-hooks",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            output.stdout
        };
        git(&["init", "-q"]);
        git(&["config", "user.name", "Test"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "commit.gpgsign", "false"]);
        git(&["config", "core.hooksPath", ".git/no-hooks"]);
        std::fs::write(root.path().join(&path), "removed line\n").unwrap();
        git(&["add", "removed.txt"]);
        git(&["commit", "-qm", "initial"]);
        std::fs::remove_file(root.path().join(&path)).unwrap();

        let browser = cx.update(|cx| {
            crate::gpui_dev::init_test_theme(cx);
            cx.set_reduce_motion(true);
            cx.new(|cx| {
                Browser::new(
                    root.path().into(),
                    "Repository".into(),
                    Locale::English,
                    |_, _| {},
                    cx,
                )
            })
        });
        let (handle, _) =
            crate::gpui_test::open_window(cx, None, |_, cx| cx.new(|_| Workspace(browser.clone())));
        for id in [
            SharedString::from("project-git-changes"),
            SharedString::from(format!("project-git-change/unstaged/{path:?}")),
            SharedString::from(format!("project-git-index/unstaged/{path:?}")),
        ] {
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window.click(id, cx);
            })
            .unwrap();
        }
        cx.run_until_parked();
        assert!(
            crate::project_files::git::status(root.path())
                .unwrap()
                .unwrap()
                .change(&path)
                .unwrap()
                .staged()
        );
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(("project-file-line", 1usize)).is_some());
            let row = window
                .find(SharedString::from(format!(
                    "project-git-change/staged/{path:?}"
                )))
                .bounds();
            assert!(row.size.width > px(super::SIDEBAR_WIDTH - 60.));
            window.click(
                SharedString::from(format!("project-git-index/staged/{path:?}")),
                cx,
            );
        })
        .unwrap();
        cx.run_until_parked();
        let snapshot = crate::project_files::git::status(root.path())
            .unwrap()
            .unwrap();
        assert!(snapshot.change(&path).unwrap().unstaged());

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click(
                SharedString::from(format!("project-git-index/unstaged/{path:?}")),
                cx,
            );
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("project-git-commit-message", cx);
            let editor = window.find("project-git-commit-message").bounds();
            let button = window.find("project-git-commit").bounds();
            assert!(button.top() - editor.bottom() >= px(8.));
            window.input("Remove the file", cx);
            window.press("enter", cx);
            window.render_frame(cx);
            assert_eq!(
                window
                    .find("project-git-commit-message")
                    .bounds()
                    .size
                    .height,
                editor.size.height
            );
            window.press("enter", cx);
            window.input("The fixture is obsolete.", cx);
            let shortcut = if cx.platform_info().is_mac() {
                "cmd-enter"
            } else {
                "ctrl-enter"
            };
            window.press(shortcut, cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(
            git(&["log", "-1", "--format=%b"]),
            b"The fixture is obsolete.\n\n"
        );
        assert_eq!(git(&["log", "-1", "--format=%s"]), b"Remove the file\n");
    }

    #[gpui_kit::test]
    fn switches_between_file_preview_and_git_diff_and_locates_nested_files(
        cx: &mut TestAppContext,
    ) {
        let root = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .current_dir(root.path())
                .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
                .args([
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=.git/no-hooks",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        };
        git(&["init", "-q"]);
        std::fs::create_dir_all(root.path().join("src")).unwrap();
        std::fs::write(root.path().join("src/main.rs"), "fn main() {}\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "initial"]);
        std::fs::write(
            root.path().join("src/main.rs"),
            "fn main() {\n    println!(\"hi\");\n}\n",
        )
        .unwrap();

        let nested = PathBuf::from("src").join("main.rs");
        let browser = cx.update(|cx| {
            crate::gpui_dev::init_test_theme(cx);
            cx.set_reduce_motion(true);
            cx.new(|cx| {
                Browser::new(
                    root.path().into(),
                    "Meerkat".into(),
                    Locale::English,
                    |_, _| {},
                    cx,
                )
            })
        });
        let (handle, _) =
            crate::gpui_test::open_window(cx, None, |_, cx| cx.new(|_| Workspace(browser.clone())));
        cx.run_until_parked();
        // Open Git tab, select unstaged src/main.rs, verify diff line renders, then locate in files.
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("project-git-changes", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click(
                // Git emits slash-separated paths even on Windows. The file tree
                // below uses the native path returned by directory enumeration.
                SharedString::from(format!("project-git-change/unstaged/{:?}", "src/main.rs")),
                cx,
            );
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(("project-file-line", 1usize)).is_some());
            window.click("project-git-locate-file", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            // Ancestor folder `src` was automatically expanded and file is visible.
            assert!(
                window
                    .try_find(SharedString::from(format!("project-file/{nested:?}")))
                    .is_some()
            );
            assert!(window.try_find("project-git-view-diff").is_some());
            window.click("project-git-view-diff", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("project-git-locate-file").is_some());
            assert!(window.try_find(("project-file-line", 1usize)).is_some());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn groups_staged_unstaged_and_untracked_changes_separately(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .current_dir(root.path())
                .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
                .args([
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=.git/no-hooks",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        };
        git(&["init", "-q"]);
        let dual = PathBuf::from("README.md");
        let untracked = PathBuf::from("notes.md");
        std::fs::write(root.path().join(&dual), "# v1\n").unwrap();
        git(&["add", "README.md"]);
        git(&["commit", "-qm", "initial"]);
        std::fs::write(root.path().join(&dual), "# v2\n").unwrap();
        git(&["add", "README.md"]);
        std::fs::write(root.path().join(&dual), "# v3\n").unwrap();
        std::fs::write(root.path().join(&untracked), "todo\n").unwrap();

        let browser = cx.update(|cx| {
            crate::gpui_dev::init_test_theme(cx);
            cx.set_reduce_motion(true);
            cx.new(|cx| {
                Browser::new(
                    root.path().into(),
                    "Meerkat".into(),
                    Locale::English,
                    |_, _| {},
                    cx,
                )
            })
        });
        let (handle, _) =
            crate::gpui_test::open_window(cx, None, |_, cx| cx.new(|_| Workspace(browser.clone())));
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("project-git-changes", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(
                window
                    .try_find(SharedString::from(format!(
                        "project-git-change/staged/{dual:?}"
                    )))
                    .is_some()
            );
            assert!(
                window
                    .try_find(SharedString::from(format!(
                        "project-git-change/unstaged/{dual:?}"
                    )))
                    .is_some()
            );
            assert!(
                window
                    .try_find(SharedString::from(format!(
                        "project-git-change/untracked/{untracked:?}"
                    )))
                    .is_some()
            );
            window.click(
                SharedString::from(format!("project-git-change/staged/{dual:?}")),
                cx,
            );
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("project-git-unstage").is_some());
            window.click(
                SharedString::from(format!("project-git-change/unstaged/{dual:?}")),
                cx,
            );
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("project-git-stage").is_some());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn expands_directories_in_place_and_preserves_the_preview(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("src/bin")).unwrap();
        std::fs::write(root.path().join("README.md"), "# Project").unwrap();
        std::fs::write(root.path().join("src/bin/tool.rs"), "fn main() {}").unwrap();
        let row = |name: &str| {
            SharedString::from(format!(
                "project-file/{:?}",
                name.split('/').collect::<PathBuf>()
            ))
        };
        std::fs::write(
            root.path().join("src/main.rs"),
            format!("// Short\n// {}", "x".repeat(400)),
        )
        .unwrap();
        let browser = cx.update(|cx| {
            crate::gpui_dev::init_test_theme(cx);
            cx.set_reduce_motion(true);
            cx.new(|cx| {
                Browser::new(
                    root.path().into(),
                    "Meerkat".into(),
                    Locale::English,
                    |_, _| {},
                    cx,
                )
            })
        });
        let (handle, _) =
            crate::gpui_test::open_window(cx, None, |_, cx| cx.new(|_| Workspace(browser.clone())));
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(row("src/bin")).is_none());
            window.click(row("src"), cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let root_file = window.find(row("README.md")).bounds();
            let nested_folder = window.find(row("src/bin")).bounds();
            let nested_file = window.find(row("src/main.rs")).bounds();
            assert!(root_file.size.width > px(super::SIDEBAR_WIDTH * 0.8));
            for nested in [nested_folder, nested_file] {
                assert_eq!(nested.origin.x, root_file.origin.x);
                assert_eq!(nested.size.width, root_file.size.width);
            }
            window.click(row("src/bin"), cx);
            window.click(row("src/main.rs"), cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(
                window
                    .find(("project-file-line", 0usize))
                    .bounds()
                    .size
                    .width
                    > px(100.)
            );
            assert!(window.try_find(row("src/bin/tool.rs")).is_some());
            let scroll = &browser.read(cx).file_scroll;
            assert!(scroll.content_size().width > window.viewport_size().width);
            window.click(row("src"), cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(row("src/main.rs")).is_none());
            assert!(window.try_find(("project-file-line", 0usize)).is_some());
            window.click(row("src"), cx);
            window.render_frame(cx);
            assert!(window.try_find(row("src/main.rs")).is_some());
            assert!(window.try_find(row("src/bin/tool.rs")).is_some());
        })
        .unwrap();
    }
}
