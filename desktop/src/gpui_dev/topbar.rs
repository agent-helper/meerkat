//! Title-bar interaction state. Business changes still go through desktop Actions.
use super::{Conversation, DesktopAction, WorkspaceCommand};
use crate::{
    session_list::Status,
    state::{Selection, State, WindowTab},
};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::{
    component::{
        ActiveTheme, IconName, Sizable,
        button::{Button, ButtonCustomVariant, ButtonVariants},
        input::{Input, InputEvent, InputState},
        menu::{PopupMenu, PopupMenuItem},
    },
    prelude::FluentBuilder,
    *,
};
use meerkat_presentation::paths::display_path;

pub(super) fn tab_surface(id: SharedString, selected: bool, cx: &App) -> Stateful<Div> {
    let foreground = cx.theme().foreground;
    let hover = super::color(super::palette(cx).row_hover).opacity(0.45);
    div()
        .id(id)
        .occlude()
        .relative()
        .flex_none()
        .flex()
        .items_center()
        .rounded_md()
        .h(px(28.))
        .text_color(if selected {
            foreground
        } else {
            cx.theme().muted_foreground
        })
        .when(!selected, |row| {
            row.hover(|row| row.bg(hover).text_color(foreground))
        })
}

pub(super) fn tab_label() -> Stateful<Div> {
    div()
        .id("tab-label")
        .h_full()
        .flex()
        .items_center()
        .gap_2()
        .pl_2()
        .pr_1()
        .cursor_pointer()
        .role(Role::Button)
}

pub(super) fn tab_title(title: String, preview: bool) -> Div {
    div()
        .max_w(px(220.))
        .truncate()
        .text_sm()
        .when(preview, |label| label.italic())
        .child(title)
}

pub(super) fn capture_tab_middle_press(event: &MouseDownEvent, window: &mut Window, cx: &mut App) {
    if event.button == MouseButton::Middle {
        // A middle press belongs to the tab, including over its focusable child buttons.
        window.prevent_default();
        cx.stop_propagation();
    }
}

pub(super) fn control_surface(id: &'static str) -> Stateful<Div> {
    // Keep the button out of the native caption drag hitbox.
    div().id(id).occlude().flex_none()
}

pub(super) fn picker_button(
    id: &'static str,
    icon: gpui_kit::component::Icon,
    label: impl Into<SharedString>,
    cx: &App,
) -> Button {
    let foreground = cx.theme().sidebar_foreground;
    let style = ButtonCustomVariant::new(cx)
        .foreground(foreground)
        .hover(foreground.opacity(0.05))
        .active(foreground.opacity(0.10));
    Button::new(id)
        .small()
        .rounded(px(5.))
        .custom(style)
        .icon(icon)
        .accessibility_label(label.into())
}

pub(super) fn control_button(
    id: &'static str,
    label: impl Into<SharedString>,
    command: Option<WorkspaceCommand>,
    cx: &App,
) -> Button {
    let label: SharedString = label.into();
    Button::new(id)
        .small()
        .custom(
            ButtonCustomVariant::new(cx)
                .foreground(cx.theme().foreground)
                .hover(super::surface_overlay(cx, 0.16))
                .active(super::surface_overlay(cx, 0.24)),
        )
        .accessibility_label(label.clone())
        .tooltip(label.clone())
        .when_some(command, |button, command| {
            button.tooltip_with_action(label, &command, Some("MeerkatWorkspace"))
        })
}

pub(super) fn control(
    id: &'static str,
    icon: IconName,
    label: impl Into<SharedString>,
    command: Option<WorkspaceCommand>,
    cx: &App,
) -> Button {
    control_button(id, label, command, cx).icon(icon)
}

#[derive(Default)]
pub(super) struct Peek {
    pub open: bool,
    pub armed: bool,
    toggle: bool,
    panel: bool,
    pub menus: std::collections::HashSet<EntityId>,
    timer: Option<Task<()>>,
}
impl Peek {
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    fn hover(&mut self, toggle: bool, inside: bool, eligible: bool) -> bool {
        if toggle {
            self.toggle = inside;
            if !inside {
                self.armed = true;
            }
        } else {
            self.panel = inside;
        }
        if !eligible {
            self.open = false;
            return false;
        }
        if toggle && inside && self.armed {
            self.open = true;
        }
        self.open && !self.toggle && !self.panel && self.menus.is_empty()
    }
}
impl Conversation {
    pub(super) fn hover_sidebar(&mut self, toggle: bool, inside: bool, cx: &mut Context<Self>) {
        self.sidebar_peek.timer = None;
        let eligible = self.state.config.show_history
            && self.state.sidebar_collapsed
            && !self.state.settings_open;
        if self.sidebar_peek.hover(toggle, inside, eligible) {
            self.sidebar_peek.timer = Some(cx.spawn(async move |view, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(250))
                    .await;
                let _ = view.update(cx, |view, cx| {
                    view.sidebar_peek.open = false;
                    view.sidebar_peek.timer = None;
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }
    pub(super) fn toggle_tab_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab_search.open {
            self.close_tab_search(window, cx);
            return;
        }
        self.tab_search.open = true;
        self.tab_search.return_focus = window.focused(cx);
        self.tab_search.input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        let tabs = search_tabs(&self.state, "");
        let active = self.state.active_window_tab();
        self.tab_search.index = tabs
            .iter()
            .position(|tab| Some(tab) == active.as_ref())
            .unwrap_or(0);
        self.tab_search
            .scroll
            .scroll_to_item(self.tab_search.index, ScrollStrategy::Nearest);
        cx.notify();
    }
    pub(super) fn close_tab_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_search.open = false;
        if let Some(focus) = self.tab_search.return_focus.take() {
            focus.focus(window, cx);
        }
        cx.notify();
    }
    pub(super) fn step_tab_search(&mut self, delta: i32, cx: &mut Context<Self>) {
        let count = search_tabs(&self.state, self.tab_search.input.read(cx).value().as_ref()).len();
        if count > 0 {
            self.tab_search.index =
                (self.tab_search.index as i32 + delta).rem_euclid(count as i32) as usize;
            self.tab_search
                .scroll
                .scroll_to_item(self.tab_search.index, ScrollStrategy::Nearest);
        }
        cx.notify();
    }
    pub(super) fn select_tab_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tabs = search_tabs(&self.state, self.tab_search.input.read(cx).value().as_ref());
        if let Some(tab) = tabs.get(self.tab_search.index.min(tabs.len().saturating_sub(1))) {
            self.close_tab_search(window, cx);
            self.dispatch(tab.clone().show(), window, cx);
        }
    }
}

pub(super) struct TabSearch {
    pub input: Entity<InputState>,
    pub open: bool,
    pub anchor: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    index: usize,
    scroll: UniformListScrollHandle,
    return_focus: Option<FocusHandle>,
    _events: Subscription,
}
impl TabSearch {
    pub fn new(window: &mut Window, cx: &mut Context<Conversation>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        let events = cx.subscribe_in(&input, window, |view, _, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                view.tab_search.index = 0;
                view.tab_search
                    .scroll
                    .scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            }
        });
        Self {
            input,
            open: false,
            anchor: Default::default(),
            index: 0,
            scroll: UniformListScrollHandle::new(),
            return_focus: None,
            _events: events,
        }
    }
}

pub(super) fn tab_detail(state: &State, tab: &Selection) -> String {
    let mut parts = Vec::new();
    for pane in state.panes_of(tab) {
        let host = match &pane {
            Selection::Session { host_id, .. } => Some(host_id),
            Selection::Draft(id) => state.chat.drafts.get(id).map(|d| &d.host_id),
        };
        if let Some(host) = host {
            parts.push(state.host_name(host));
            if let Selection::Session { address, .. } = &pane
                && let Some(summary) = state.summary(host, address)
            {
                if let Some(project) = summary.project_id.as_ref() {
                    parts.push(
                        state
                            .listed_projects(host)
                            .iter()
                            .find(|p| p.id == *project)
                            .map_or(project.clone(), |p| p.name.clone()),
                    );
                }
                if let Some(source) = summary.source.as_ref() {
                    parts.push(super::history::source_label(source, state.locale()));
                }
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    parts.retain(|part| seen.insert(part.clone()));
    parts.join(" · ")
}

fn search_tabs(state: &State, query: &str) -> Vec<WindowTab> {
    let query = query.trim().to_lowercase();
    state
        .tab_order()
        .into_iter()
        .filter(|tab| {
            query.is_empty()
                || tab_detail(state, tab).to_lowercase().contains(&query)
                || state
                    .panes_of(tab)
                    .iter()
                    .any(|pane| state.pane_title(pane).to_lowercase().contains(&query))
        })
        .map(WindowTab::Conversation)
        .chain(
            state
                .project_file_tabs()
                .iter()
                .filter(|tab| {
                    query.is_empty()
                        || tab.name().to_lowercase().contains(&query)
                        || display_path(tab.path()).to_lowercase().contains(&query)
                })
                .map(|tab| WindowTab::ProjectFiles(tab.path().to_owned())),
        )
        .collect()
}

pub(super) fn status(state: &State, tab: &Selection) -> Option<Status> {
    state
        .panes_of(tab)
        .iter()
        .filter_map(|pane| match pane {
            Selection::Session { host_id, address } => state
                .summary(host_id, address)
                .map(crate::session_list::status),
            _ => None,
        })
        .max_by_key(|status| match status {
            Status::NeedsInput => 3,
            Status::ToReview => 2,
            Status::Running => 1,
            _ => 0,
        })
}

const TAB_SEARCH_TOP: f32 = 40.;
const TAB_ROW_REMS: f32 = 3.;

fn tab_results_layout(count: usize, viewport: Pixels, rem: Pixels) -> (Pixels, bool) {
    // Reserve the input (2 rem), hint (1 rem), padding and gaps (2 rem),
    // bottom clearance (0.5 rem), and the panel's two 1 px borders.
    let available = (viewport - px(TAB_SEARCH_TOP + 2.) - rem * 5.5).max(px(0.));
    let row_height = rem * TAB_ROW_REMS;
    let height = (row_height * count.min(8) as f32).min(available);
    (height, row_height * count as f32 > height)
}

pub(super) fn search_panel(
    view: &Conversation,
    window: &Window,
    cx: &mut Context<Conversation>,
) -> AnyElement {
    let locale = view.state.locale();
    let tabs = search_tabs(&view.state, view.tab_search.input.read(cx).value().as_ref());
    let rows: Vec<_> = tabs
        .iter()
        .filter_map(|tab| match tab {
            WindowTab::Conversation(session) => Some((
                tab.clone(),
                super::selection_id(session),
                view.state.pane_title(&view.state.pane_shown(session)),
                tab_detail(&view.state, session),
            )),
            WindowTab::ProjectFiles(root) => {
                let project = view
                    .state
                    .project_file_tabs()
                    .iter()
                    .find(|project| project.path() == root)?;
                Some((
                    tab.clone(),
                    SharedString::from(format!("project-tab-result/{root:?}")),
                    project.name().to_owned(),
                    display_path(root),
                ))
            }
        })
        .collect();
    let selected = view.tab_search.index.min(rows.len().saturating_sub(1));
    let mut panel = div()
        .id("open-tab-search")
        .occlude()
        .key_context("MeerkatTabSearch")
        .absolute()
        .top(px(TAB_SEARCH_TOP))
        .left(view.tab_search.anchor.get().origin.x)
        .w_80()
        .max_w_full()
        .p_2()
        .flex()
        .flex_col()
        .gap_2()
        .rounded_lg()
        .shadow_lg()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().popover)
        .on_mouse_down_out(cx.listener(|view, event: &MouseDownEvent, window, cx| {
            if !view.tab_search.anchor.get().contains(&event.position) {
                view.close_tab_search(window, cx);
            }
        }))
        .child(Input::new(&view.tab_search.input).prefix(IconName::Search))
        .child(
            div()
                .text_xs()
                .line_height(rems(1.))
                .text_color(cx.theme().muted_foreground)
                .child(locale.text(
                    "Search open tabs · title, project or Host",
                    "搜索已打开标签 · 会话、项目或主机",
                )),
        );
    if rows.is_empty() {
        panel = panel.child(locale.text("No tabs match", "没有匹配的标签"));
    } else {
        let entity = cx.weak_entity();
        let (height, overflowing) =
            tab_results_layout(rows.len(), window.viewport_size().height, window.rem_size());
        panel = panel.child(
            div()
                .relative()
                .child(
                    uniform_list("open-tab-results", rows.len(), move |range, _, cx| {
                        range
                            .map(|i| {
                                let (tab, id, title, detail) = &rows[i];
                                let entity = entity.clone();
                                let tab = tab.clone();
                                Button::new(id.clone())
                                    .ghost()
                                    .w_full()
                                    .h(rems(TAB_ROW_REMS))
                                    .when(i == selected, |row| row.bg(cx.theme().sidebar_accent))
                                    .child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .child(div().truncate().child(title.clone()))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .truncate()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(detail.clone()),
                                            ),
                                    )
                                    .on_click(move |_, window, cx| {
                                        let _ = entity.update(cx, |view, cx| {
                                            view.close_tab_search(window, cx);
                                            view.dispatch(tab.clone().show(), window, cx);
                                        });
                                    })
                                    .into_any_element()
                            })
                            .collect()
                    })
                    .h(height)
                    .track_scroll(&view.tab_search.scroll),
                )
                .when(overflowing, |list| {
                    list.child(Scrollbar::vertical(&view.tab_search.scroll))
                }),
        );
    }
    deferred(panel).with_priority(5).into_any_element()
}

struct MenuEntry {
    label: &'static str,
    actions: Vec<DesktopAction>,
    enabled: bool,
}
fn menu_entries(state: &State, tab: &Selection) -> Vec<MenuEntry> {
    let locale = state.locale();
    let mut entries = Vec::new();
    let mut add = |label, actions, enabled| {
        entries.push(MenuEntry {
            label,
            actions,
            enabled,
        })
    };
    if state.is_preview(tab) {
        add(
            locale.text("Keep tab", "固定标签"),
            vec![DesktopAction::ShowTab(tab.clone()), DesktopAction::PinTab],
            true,
        );
    }
    add(
        locale.text("Close tab", "关闭标签"),
        vec![DesktopAction::CloseTab(tab.clone())],
        true,
    );
    add(
        locale.text("Close other tabs", "关闭其他标签"),
        vec![DesktopAction::CloseOtherTabs(tab.clone())],
        true,
    );
    add(
        locale.text("Close tabs to the right", "关闭右侧标签"),
        vec![DesktopAction::CloseTabsRight(tab.clone())],
        true,
    );
    add(
        locale.text("Reopen closed tab", "重新打开关闭的标签"),
        vec![DesktopAction::ReopenTab],
        !state.tabs.closed.is_empty(),
    );
    if let Selection::Session { host_id, address } = state.pane_shown(tab) {
        add(
            locale.text("Find in conversation", "在会话中查找"),
            vec![DesktopAction::ShowTab(tab.clone()), DesktopAction::OpenFind],
            true,
        );
        if let Some(row) = state.summary(&host_id, &address) {
            let idle = !matches!(
                crate::session_list::status(row),
                Status::Running | Status::NeedsInput
            );
            let shared = row
                .presentation
                .as_ref()
                .is_some_and(|p| p.kind == meerkat_protocol::view::SessionOriginKind::Shared);
            if idle && !shared && row.capabilities.fork {
                add(
                    locale.text("Fork session", "Fork 会话"),
                    vec![DesktopAction::ForkSession(host_id.clone(), address.clone())],
                    true,
                );
            }
            if !row.cwd.is_empty() {
                add(
                    if cfg!(target_os = "windows") {
                        locale.text("Show in Explorer", "在资源管理器中显示")
                    } else {
                        locale.text("Show in Finder", "在 Finder 中显示")
                    },
                    vec![DesktopAction::OpenHostFile {
                        host_id: host_id.clone(),
                        open: crate::system::FileOpen::Reveal(row.cwd.clone()),
                    }],
                    !state.is_remote_host(&host_id),
                );
            }
            if row.native_id.is_some() {
                add(
                    if row.state.archived {
                        locale.text("Unarchive", "取消归档")
                    } else {
                        locale.text("Archive", "归档")
                    },
                    vec![DesktopAction::SetMarks {
                        host_id,
                        address,
                        archived: !row.state.archived,
                    }],
                    true,
                );
            }
        }
    }
    entries
}

pub(super) fn tab_menu(
    menu: PopupMenu,
    entity: &WeakEntity<Conversation>,
    tab: &Selection,
    cx: &App,
) -> PopupMenu {
    let Some(owner) = entity.upgrade() else {
        return menu;
    };
    menu_entries(&owner.read(cx).state, tab)
        .into_iter()
        .fold(menu, |menu, entry| {
            let entity = entity.clone();
            menu.item(
                PopupMenuItem::new(entry.label)
                    .disabled(!entry.enabled)
                    .on_click(move |_, window, cx| {
                        let _ = entity.update(cx, |view, cx| {
                            for action in &entry.actions {
                                view.dispatch(action.clone(), window, cx);
                            }
                        });
                    }),
            )
        })
}

impl Conversation {
    pub(super) fn sync_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        close_stale_find(&mut self.state);
        if let Some(find) = &mut self.state.find {
            if find.focus {
                find.focus = false;
                let query = find.query.clone();
                self.find_input.update(cx, |input, cx| {
                    input.set_value(query, window, cx);
                    input.focus(window, cx);
                });
            }
            if let Some(pane) = self
                .state
                .chat
                .selection
                .as_ref()
                .and_then(|key| self.panes.get(key))
            {
                let count = pane.transcript.update(cx, |transcript, _| {
                    transcript.find(&find.query, find.current, find.reveal)
                });
                find.count = count;
                find.current = (count > 0).then(|| find.current.unwrap_or(0).min(count - 1));
                find.reveal = false;
            }
        }
        for (key, pane) in &self.panes {
            if self.state.find.is_none() || self.state.chat.selection.as_ref() != Some(key) {
                pane.transcript.update(cx, |transcript, _| {
                    transcript.find("", None, false);
                });
            }
        }
    }
}

pub(super) fn find_bar(view: &Conversation, cx: &mut Context<Conversation>) -> AnyElement {
    let find = view.state.find.as_ref().unwrap();
    let locale = view.state.locale();
    div()
        .id("conversation-find")
        .key_context("MeerkatFind")
        .flex()
        .items_center()
        .gap_1()
        .px_3()
        .py_1()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            Input::new(&view.find_input)
                .small()
                .prefix(IconName::Search),
        )
        .child(div().flex_none().text_xs().child(format!(
            "{} / {} {}",
            find.current.map_or(0, |i| i + 1),
            find.count,
            locale.text("matches", "处匹配")
        )))
        .child(
            Button::new("previous-match")
                .small()
                .ghost()
                .icon(IconName::ChevronUp)
                .tooltip_with_action(
                    locale.text("Previous match", "上一个匹配"),
                    &WorkspaceCommand::FindStep(true),
                    Some("MeerkatFind"),
                )
                .on_click(cx.listener(|view, _, window, cx| {
                    view.dispatch(DesktopAction::FindStep(true), window, cx)
                })),
        )
        .child(
            Button::new("next-match")
                .small()
                .ghost()
                .icon(IconName::ChevronDown)
                .tooltip_with_action(
                    locale.text("Next match", "下一个匹配"),
                    &WorkspaceCommand::FindStep(false),
                    Some("MeerkatFind"),
                )
                .on_click(cx.listener(|view, _, window, cx| {
                    view.dispatch(DesktopAction::FindStep(false), window, cx)
                })),
        )
        .child(
            Button::new("close-find")
                .small()
                .ghost()
                .icon(gpui_kit::assets::IconName::X)
                .accessibility_label(locale.text("Close search", "关闭查找"))
                .tooltip_with_action(
                    locale.text("Close search", "关闭查找"),
                    &WorkspaceCommand::CloseFind,
                    Some("MeerkatFind"),
                )
                .on_click(cx.listener(|view, _, window, cx| {
                    view.dispatch(DesktopAction::CloseFind, window, cx)
                })),
        )
        .into_any_element()
}

// Keep a floating sidebar mounted while one of its menus owns the pointer.
pub(super) fn hold_sidebar_menu(
    owner: &WeakEntity<Conversation>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) {
    let id = cx.entity_id();
    let inserted = owner
        .update(cx, |view, _| {
            view.sidebar_peek.timer = None;
            view.sidebar_peek.menus.insert(id)
        })
        .unwrap_or(false);
    if inserted {
        let owner = owner.clone();
        window
            .subscribe(&cx.entity(), cx, move |_, _: &DismissEvent, _, cx| {
                let _ = owner.update(cx, |view, cx| {
                    view.sidebar_peek.menus.remove(&id);
                    view.hover_sidebar(false, false, cx);
                });
            })
            .detach();
    }
}

pub(super) fn close_stale_find(state: &mut State) {
    if state
        .find
        .as_ref()
        .is_some_and(|find| find.shown != state.chat.selection)
    {
        state.apply(DesktopAction::CloseFind);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::fixtures::{self as f, address};

    #[::core::prelude::v1::test]
    fn tab_results_show_scrollbar_only_when_rows_overflow() {
        let layout = |count, viewport| tab_results_layout(count, px(viewport), px(16.));
        assert_eq!(layout(3, 800.), (px(144.), false));
        assert_eq!(layout(8, 800.), (px(384.), false));
        assert_eq!(layout(9, 800.), (px(384.), true));
        assert_eq!(layout(3, 274.), (px(144.), false));
        assert_eq!(layout(3, 273.), (px(143.), true));
    }

    #[::core::prelude::v1::test]
    fn collapsed_sidebar_waits_for_pointer_to_leave_before_peeking() {
        let mut peek = Peek::default();
        assert!(!peek.hover(true, true, true));
        assert!(!peek.open);
        peek.hover(true, false, true);
        peek.hover(true, true, true);
        assert!(peek.open);
        peek.hover(false, true, true);
        assert!(!peek.hover(true, false, true));
        assert!(peek.hover(false, false, true));
        peek.hover(true, true, false);
        assert!(!peek.open);
    }

    #[::core::prelude::v1::test]
    fn tab_search_finds_titles_projects_and_hosts_but_not_unopened_sessions() {
        let mut first = f::summary(&address("a"), "Alpha conversation");
        first.project_id = Some("/workspace".into());
        let (mut state, _dir) = f::listing(
            vec![first, f::summary(&address("b"), "Unopened")],
            vec![f::project("/workspace", "Meerkat")],
        );
        let tab = Selection::session(&f::host(), &address("a"));
        state.apply(DesktopAction::Select(tab.clone()));
        state.apply(DesktopAction::PinTab);
        for query in [
            " ALPHA ".to_string(),
            "meerkat".to_string(),
            state.host_name(&f::host()),
        ] {
            assert_eq!(
                search_tabs(&state, &query),
                vec![WindowTab::Conversation(tab.clone())]
            );
        }
        assert!(search_tabs(&state, "unopened").is_empty());
    }

    #[::core::prelude::v1::test]
    fn context_menu_closes_its_target_without_closing_the_active_tab() {
        let (mut state, _dir) = f::listing(
            vec![
                f::summary(&address("a"), "A"),
                f::summary(&address("b"), "B"),
            ],
            vec![],
        );
        let a = Selection::session(&f::host(), &address("a"));
        let b = Selection::session(&f::host(), &address("b"));
        for tab in [&a, &b] {
            state.apply(DesktopAction::Select(tab.clone()));
            state.apply(DesktopAction::PinTab);
        }
        state.apply(DesktopAction::OpenFind);
        for action in [DesktopAction::ShowTab(a.clone()), DesktopAction::OpenFind] {
            state.apply(action);
            close_stale_find(&mut state);
        }
        assert_eq!(state.find.as_ref().unwrap().shown, Some(a.clone()));
        state.apply(DesktopAction::ShowTab(b.clone()));
        close_stale_find(&mut state);
        assert!(state.find.is_none());
        let entries = menu_entries(&state, &a);
        let close = entries
            .iter()
            .flat_map(|entry| &entry.actions)
            .find(|action| matches!(action, DesktopAction::CloseTab(_)))
            .unwrap()
            .clone();
        state.apply(close);
        assert_eq!(state.active_tab(), Some(b.clone()));
        assert_eq!(state.tab_order(), vec![b]);
        assert!(menu_entries(&state, &a).iter().any(|entry| {
            entry.enabled
                && entry
                    .actions
                    .iter()
                    .any(|action| matches!(action, DesktopAction::ReopenTab))
        }));
    }
}
