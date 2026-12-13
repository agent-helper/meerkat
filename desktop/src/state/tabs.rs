//! The tabs of the main window's title bar, as in a browser: a click in the sidebar (or a
//! notification) opens what it names in the preview tab, which the next click replaces; a
//! double click, the pin, or a message keeps it as a tab. New Threads are tabs too,
//! any number of them, each with its own draft. Groups are only ever runs of tabs: by Host
//! once the tabs span Hosts, by project inside a Host once its tabs span projects. The workspace module saves open tabs and
//! layouts when startup restoration is enabled.
//!
//! A tab may be split into panes. It keeps the key it was made with, the pane it started
//! as, until that pane leaves it; then its first pane left is its key. A session (or draft)
//! is in one tab at most, as a tab's key or a pane of its split; `layouts` holds only tabs
//! of two panes or more, and `focus` the pane last selected in each of those.
use super::State;
use super::panes::{Dir, Half, PaneNode, Side};
use super::sessions::{DraftId, Origin, Selection};
use meerkat_protocol::view::HostId;
use std::collections::{HashMap, HashSet};

/// Closed tabs kept for reopening, the latest last.
const CLOSED: usize = 20;

/// Where a tab belongs, by every session in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// Drafts only.
    Nowhere,
    /// One Host, and the project its sessions share, if they share one.
    Host(HostId, Option<String>),
    /// Sessions of several Hosts.
    Multi,
}

/// The room a split is measured in before the content area is first drawn: a window of
/// the default size's.
const AREA: (f32, f32) = (1280.0, 760.0);
/// The smallest pane a split may leave.
const LEAST_PANE: (f32, f32) = (240.0, 180.0);

/// Whether `panes` of `layout` are each at least [`LEAST_PANE`] in `area`.
fn fits(layout: &PaneNode, panes: &[&Selection], area: (f32, f32)) -> bool {
    layout
        .rects()
        .iter()
        .filter(|rect| panes.contains(&&rect.pane))
        .all(|rect| rect.w * area.0 >= LEAST_PANE.0 && rect.h * area.1 >= LEAST_PANE.1)
}

/// A group of tabs folded with a click on its chip.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TabGroup {
    Host(HostId),
    /// A project of a Host, by its ID.
    Project(HostId, String),
    /// The tabs whose panes span Hosts.
    Multi,
}

#[derive(Debug, Default)]
pub struct Tabs {
    /// Kept tabs in order: sessions, and drafts of new threads.
    pub pinned: Vec<Selection>,
    /// What a click opened, until the next click replaces it; never also pinned.
    pub preview: Option<Selection>,
    /// Closed tabs, the latest last, for reopening.
    pub closed: Vec<ClosedTab>,
    pub folded: HashSet<TabGroup>,
    /// The panes of split tabs, by tab; a tab of one pane has none.
    pub layouts: HashMap<Selection, PaneNode>,
    /// The pane last selected in each split tab.
    pub focus: HashMap<Selection, Selection>,
    /// The room the panes of the tab shown were laid out in last frame, width and height;
    /// none before the first.
    pub content_size: Option<(f32, f32)>,
}

/// A tab closed, with its panes, for reopening.
#[derive(Clone, Debug)]
pub struct ClosedTab {
    pub tab: Selection,
    pub layout: Option<PaneNode>,
    pub focus: Option<Selection>,
}

/// Tabs of one project in a row (or of none).
#[derive(Clone, Debug, PartialEq)]
pub struct TabRun {
    /// Drawn as a group: its Host's tabs span several projects.
    pub grouped: bool,
    pub project: Option<String>,
    pub tabs: Vec<Selection>,
}

/// Tabs of one Host in a row (or drafts, of none).
#[derive(Clone, Debug, PartialEq)]
pub struct TabHostRun {
    /// Drawn as a group: the tabs span several Hosts, or (`multi`) each of them does.
    pub grouped: bool,
    pub host: Option<HostId>,
    /// The tabs whose panes span Hosts, of no one Host.
    pub multi: bool,
    pub runs: Vec<TabRun>,
}

impl State {
    /// Where `tab` belongs, by every session in it whichever is selected: their Host, and
    /// their project while they share one; several Hosts, or none for drafts alone.
    pub fn tab_place(&self, tab: &Selection) -> Place {
        let panes = self.panes_of(tab);
        let sessions: Vec<(&HostId, Option<String>)> = panes
            .iter()
            .filter_map(|pane| match pane {
                Selection::Session { host_id, address } => Some((
                    host_id,
                    self.tab_label(host_id, address)
                        .and_then(|summary| summary.project_id.clone()),
                )),
                Selection::Draft(_) => None,
            })
            .collect();
        let Some((host, project)) = sessions.first().cloned() else {
            return Place::Nowhere;
        };
        if sessions.iter().any(|(h, _)| *h != host) {
            return Place::Multi;
        }
        let shared = sessions.iter().all(|(_, p)| *p == project);
        Place::Host(host.clone(), project.filter(|_| shared))
    }

    /// `tabs` with `tab` put into its group: after the last tab of its project, else after
    /// the last of its Host (or of several Hosts), else at the end but ahead of the tabs of
    /// several Hosts and the drafts, which stay last in that order.
    fn place_tab(&self, tabs: &[Selection], tab: Selection) -> Vec<Selection> {
        let mut tabs = tabs.to_vec();
        if tabs.contains(&tab) {
            return tabs;
        }
        let place = self.tab_place(&tab);
        let places: Vec<_> = tabs.iter().map(|tab| self.tab_place(tab)).collect();
        let last = |wanted: &dyn Fn(&Place) -> bool| places.iter().rposition(wanted);
        let after = match &place {
            Place::Host(host, project) => project
                .as_ref()
                .and_then(|_| last(&|other| *other == place))
                .or_else(|| last(&|other| matches!(other, Place::Host(h, _) if h == host))),
            Place::Multi => last(&|other| *other == Place::Multi),
            Place::Nowhere => None,
        };
        let behind = |other: &Place| {
            *other == Place::Nowhere || (place != Place::Multi && *other == Place::Multi)
        };
        let at = match after {
            Some(at) => at + 1,
            None => {
                let mut at = tabs.len();
                if place != Place::Nowhere {
                    while at > 0 && behind(&places[at - 1]) {
                        at -= 1;
                    }
                }
                at
            }
        };
        tabs.insert(at, tab);
        tabs
    }

    /// Whether `tab` still names something to show: a draft let go does not.
    fn tab_kept(&self, tab: &Selection) -> bool {
        match tab {
            Selection::Draft(id) => self.chat.drafts.contains_key(id),
            Selection::Session { .. } => true,
        }
    }

    /// Every tab in order, the preview among them in its group.
    pub fn tab_order(&self) -> Vec<Selection> {
        let pinned: Vec<Selection> = self
            .tabs
            .pinned
            .iter()
            .filter(|tab| self.tab_kept(tab))
            .cloned()
            .collect();
        match self.tabs.preview.clone().filter(|tab| self.tab_kept(tab)) {
            Some(preview) => self.place_tab(&pinned, preview),
            None => pinned,
        }
    }

    /// The tabs grouped, two levels deep and only where a group tells something; tabs
    /// whose panes span Hosts always form their own group, with no project groups in it.
    pub fn tab_runs(&self) -> Vec<TabHostRun> {
        let order = self.tab_order();
        let places: Vec<_> = order.iter().map(|tab| self.tab_place(tab)).collect();
        let homes: HashSet<(Option<HostId>, bool)> = places
            .iter()
            .filter_map(|place| match place {
                Place::Host(host, _) => Some((Some(host.clone()), false)),
                Place::Multi => Some((None, true)),
                Place::Nowhere => None,
            })
            .collect();
        let mut runs: Vec<TabHostRun> = Vec::new();
        for (tab, place) in order.into_iter().zip(places) {
            let (host, project, multi) = match place {
                Place::Host(host, project) => (Some(host), project, false),
                Place::Multi => (None, None, true),
                Place::Nowhere => (None, None, false),
            };
            if runs
                .last()
                .is_none_or(|run| run.host != host || run.multi != multi)
            {
                runs.push(TabHostRun {
                    grouped: multi || (host.is_some() && homes.len() > 1),
                    host,
                    multi,
                    runs: Vec::new(),
                });
            }
            let host_run = runs.last_mut().expect("just pushed");
            if host_run
                .runs
                .last()
                .is_none_or(|run| run.project != project)
            {
                host_run.runs.push(TabRun {
                    grouped: false,
                    project,
                    tabs: Vec::new(),
                });
            }
            host_run
                .runs
                .last_mut()
                .expect("just pushed")
                .tabs
                .push(tab);
        }
        for host_run in &mut runs {
            let projects: HashSet<&String> = host_run
                .runs
                .iter()
                .filter_map(|run| run.project.as_ref())
                .collect();
            let grouped = projects.len() > 1;
            for run in &mut host_run.runs {
                run.grouped = grouped && run.project.is_some();
            }
        }
        runs
    }

    /// The tabs not hidden in a folded group, in order: what stepping and numbers go through.
    pub fn visible_tabs(&self) -> Vec<Selection> {
        let folded = &self.tabs.folded;
        self.tab_runs()
            .into_iter()
            .filter(|host_run| {
                let group = match &host_run.host {
                    Some(host) => Some(TabGroup::Host(host.clone())),
                    None => host_run.multi.then_some(TabGroup::Multi),
                };
                !(host_run.grouped && group.is_some_and(|group| folded.contains(&group)))
            })
            .flat_map(|host_run| {
                let host = host_run.host.clone();
                host_run.runs.into_iter().filter_map(move |run| {
                    let hidden = run.grouped
                        && match (&host, &run.project) {
                            (Some(host), Some(project)) => {
                                folded.contains(&TabGroup::Project(host.clone(), project.clone()))
                            }
                            _ => false,
                        };
                    (!hidden).then_some(run.tabs)
                })
            })
            .flatten()
            .collect()
    }

    /// Sessions always use tabs; a sole unsplit draft uses the new-conversation title.
    #[cfg(test)]
    pub fn shows_tab_strip(&self) -> bool {
        let tabs = self.tab_order();
        !self.settings_open
            && (tabs.len() > 1
                || tabs.first().is_some_and(|tab| {
                    !matches!(tab, Selection::Draft(_)) || self.tabs.layouts.contains_key(tab)
                }))
    }

    pub fn is_preview(&self, tab: &Selection) -> bool {
        self.tabs.preview.as_ref() == Some(tab) && !self.tabs.pinned.contains(tab)
    }

    /// `selection` is shown: a pane of a tab is selected there, the rest takes the
    /// preview's place.
    pub(super) fn preview_selected(&mut self, selection: &Selection) {
        match self.tab_of(selection) {
            Some(tab) => {
                if self.tabs.layouts.contains_key(&tab) {
                    self.tabs.focus.insert(tab, selection.clone());
                }
            }
            None => self.tabs.preview = Some(selection.clone()),
        }
    }

    /// Shows `tab` at the pane last selected in it, without moving the sidebar's Host,
    /// unfolding the groups it is in.
    pub(super) fn show_tab(&mut self, tab: Selection) {
        self.reveal_tab(&tab);
        let pane = self.pane_shown(&tab);
        self.open_in_place(pane);
    }

    /// Unfolds the groups of the tab holding `pane`.
    pub(super) fn reveal_tab(&mut self, pane: &Selection) {
        let tab = self.tab_of(pane).unwrap_or_else(|| pane.clone());
        match self.tab_place(&tab) {
            Place::Host(host, project) => {
                self.tabs.folded.remove(&TabGroup::Host(host.clone()));
                if let Some(project) = project {
                    self.tabs.folded.remove(&TabGroup::Project(host, project));
                }
            }
            Place::Multi => {
                self.tabs.folded.remove(&TabGroup::Multi);
            }
            Place::Nowhere => {}
        }
    }

    /// Keeps `tab` as a tab, in its group; a pane of another tab stays there.
    pub(super) fn pin(&mut self, tab: Selection) {
        if self.tab_of(&tab).is_some_and(|holder| holder != tab) {
            return;
        }
        if self.tabs.preview.as_ref() == Some(&tab) {
            self.tabs.preview = None;
        }
        self.tabs.pinned = self.place_tab(&self.tabs.pinned, tab);
    }

    /// Keeps the tab shown.
    pub(super) fn pin_shown(&mut self) {
        if let Some(shown) = self.active_tab() {
            self.pin(shown);
        }
    }

    /// A new thread in a new tab, beside the others; the preview stays.
    pub(super) fn new_tab(&mut self) {
        let Some(host) = self.current_host().cloned() else {
            return;
        };
        let (location, source) = self.new_location(&host);
        let provider = self.default_provider(&host);
        let id = self.add_draft(host, provider, Origin::New { location, source });
        self.pin(Selection::Draft(id));
        self.show_tab(Selection::Draft(id));
    }

    /// Opens a new draft beside the selected pane, if both panes fit.
    pub(super) fn new_pane(&mut self, side: Side) {
        let (Some(tab), Some(selected), Some(host)) = (
            self.active_tab(),
            self.chat.selection.clone(),
            self.current_host().cloned(),
        ) else {
            return;
        };
        // A duplicate leaf suffices to check the proposed geometry before making a draft.
        let layout = self
            .layout_of(&tab)
            .split_at(&selected, selected.clone(), side);
        if !fits(&layout, &[&selected], self.content_area()) {
            self.toasts.message = Some((
                self.locale().text(
                    "Not enough space to create a pane. Enlarge the window or close another pane and try again.",
                    "空间不足，无法创建新面板。请放大窗口或关闭其他面板后重试。",
                ).to_owned(),
                std::time::Instant::now(),
            ));
            return;
        }
        let (location, source) = self.new_location(&host);
        let provider = self.default_provider(&host);
        let id = self.add_draft(host, provider, Origin::New { location, source });
        self.split_pane(Selection::Draft(id), side);
    }

    /// Closes `gone` with their panes; the one shown gives its place to its right
    /// neighbour, else its left, else (closed by the user) a new thread. Drafts not
    /// sent are let go; `by_user` keeps the tabs for reopening, split as they were.
    pub(super) fn close_tabs(&mut self, gone: &[Selection], by_user: bool) {
        // A pane that is not a tab's key closes the tab holding it.
        let mut tabs: Vec<Selection> = Vec::new();
        for pane in gone {
            if let Some(tab) = self.tab_of(pane)
                && !tabs.contains(&tab)
            {
                tabs.push(tab);
            }
        }
        // Keep the sole new thread in place, including its unsent input.
        if by_user {
            let order = self.tab_order();
            if let [tab @ Selection::Draft(_)] = order.as_slice()
                && !self.tabs.layouts.contains_key(tab)
            {
                tabs.retain(|closing| closing != tab);
            }
        }
        let gone = &tabs[..];
        if gone.is_empty() {
            return;
        }
        let order = self.visible_tabs();
        let active = self.active_tab();
        let mut panes = Vec::new();
        let mut closed = Vec::new();
        for tab in gone {
            let layout = self.tabs.layouts.remove(tab);
            let focus = self.tabs.focus.remove(tab);
            panes.extend(
                layout
                    .as_ref()
                    .map_or_else(|| vec![tab.clone()], PaneNode::panes),
            );
            closed.push(ClosedTab {
                tab: tab.clone(),
                layout,
                focus,
            });
        }
        self.tabs.pinned.retain(|tab| !gone.contains(tab));
        if self
            .tabs
            .preview
            .as_ref()
            .is_some_and(|tab| gone.contains(tab))
        {
            self.tabs.preview = None;
        }
        if by_user {
            self.tabs.closed.extend(closed);
            let extra = self.tabs.closed.len().saturating_sub(CLOSED);
            self.tabs.closed.drain(..extra);
        }
        for pane in &panes {
            if let Selection::Draft(id) = pane {
                self.let_draft_go(*id);
            }
        }
        let Some(shown) = active.filter(|shown| gone.contains(shown)) else {
            return;
        };
        let at = order.iter().position(|tab| *tab == shown).unwrap_or(0);
        let next = order[at.min(order.len())..]
            .iter()
            .chain(order[..at.min(order.len())].iter().rev())
            .find(|tab| !gone.contains(tab))
            .cloned();
        match next {
            Some(next) => self.show_tab(next),
            None => {
                self.chat.selection = None;
                if by_user && self.current_host().is_some() {
                    self.new_session(None);
                } else {
                    self.follow_selection();
                }
            }
        }
    }

    /// Lets go of draft `id` not sent yet; one on its way stays until the Host answers.
    fn let_draft_go(&mut self, id: DraftId) {
        if self
            .chat
            .drafts
            .get(&id)
            .is_some_and(|draft| draft.sent.is_none())
        {
            self.chat.drafts.remove(&id);
            self.chat.composers.remove(&Selection::Draft(id));
        }
    }

    /// Closes every tab but `keep`, which shows.
    pub(super) fn close_other_tabs(&mut self, keep: Selection) {
        let gone: Vec<Selection> = self
            .tab_order()
            .into_iter()
            .filter(|tab| *tab != keep)
            .collect();
        self.close_all_project_files();
        self.close_tabs(&gone, true);
        if self.active_tab().as_ref() != Some(&keep) {
            self.show_tab(keep);
        }
    }

    /// Closes the tabs right of `of`, which shows.
    pub(super) fn close_tabs_right(&mut self, of: Selection) {
        let order = self.tab_order();
        let Some(at) = order.iter().position(|tab| *tab == of) else {
            return;
        };
        self.close_all_project_files();
        self.close_tabs(&order[at + 1..], true);
        if self.active_tab().as_ref() != Some(&of) {
            self.show_tab(of);
        }
    }

    /// Opens again the last tab closed that is still there, kept, with its panes still
    /// there and in no other tab kept.
    pub(super) fn reopen_tab(&mut self) {
        while let Some(closed) = self.tabs.closed.pop() {
            let Some(layout) = closed.layout else {
                if self.still_there(&closed.tab) {
                    self.pin(closed.tab.clone());
                    self.show_tab(closed.tab);
                    return;
                }
                continue;
            };
            let mut rest = Some(layout.clone());
            for pane in layout.panes() {
                let elsewhere = self
                    .tab_of(&pane)
                    .is_some_and(|tab| !self.is_preview(&tab) || tab != pane);
                if !self.still_there(&pane) || elsewhere {
                    rest = rest.and_then(|rest| rest.remove(&pane));
                }
            }
            let Some(layout) = rest else {
                continue;
            };
            let panes = layout.panes();
            // A pane previewed meanwhile comes back into its tab.
            if self
                .tabs
                .preview
                .as_ref()
                .is_some_and(|p| panes.contains(p))
            {
                self.tabs.preview = None;
            }
            let tab = if panes.contains(&closed.tab) {
                closed.tab
            } else {
                panes[0].clone()
            };
            if panes.len() > 1 {
                if let Some(focus) = closed.focus.filter(|focus| layout.contains(focus)) {
                    self.tabs.focus.insert(tab.clone(), focus);
                }
                self.tabs.layouts.insert(tab.clone(), layout);
            }
            self.pin(tab.clone());
            self.show_tab(tab);
            return;
        }
    }

    /// Shows the visible tab `delta` places from the one shown, round the ends.
    pub(super) fn step_tab(&mut self, delta: i32) {
        let visible = self.visible_window_tabs();
        if visible.len() < 2 {
            return;
        }
        let at = self
            .active_window_tab()
            .and_then(|shown| visible.iter().position(|tab| *tab == shown))
            .unwrap_or(0) as i32;
        let next = (at + delta).rem_euclid(visible.len() as i32) as usize;
        self.show_window_tab(visible[next].clone());
    }

    /// Shows the `n`th visible tab (from 1); 9 and past, the last.
    pub(super) fn nth_tab(&mut self, n: usize) {
        let visible = self.visible_window_tabs();
        let tab = if n >= 9 {
            visible.last()
        } else {
            n.checked_sub(1).and_then(|at| visible.get(at))
        };
        if let Some(tab) = tab.cloned() {
            self.show_window_tab(tab);
        }
    }

    /// Folds or unfolds `group`. Folding away the tab shown shows the nearest tab outside
    /// it; folding away every tab is refused.
    pub(super) fn fold_tab_group(&mut self, group: TabGroup) {
        if self.tabs.folded.remove(&group) {
            return;
        }
        self.tabs.folded.insert(group.clone());
        let visible = self.visible_tabs();
        if visible.is_empty() {
            self.tabs.folded.remove(&group);
            return;
        }
        let Some(shown) = self.active_tab() else {
            return;
        };
        if visible.contains(&shown) {
            return;
        }
        let order = self.tab_order();
        let at = order.iter().position(|tab| *tab == shown).unwrap_or(0);
        let next = order[at..]
            .iter()
            .chain(order[..at].iter().rev())
            .find(|tab| visible.contains(tab))
            .cloned();
        if let Some(next) = next {
            let pane = self.pane_shown(&next);
            self.open_in_place(pane);
        }
    }

    pub(super) fn recover_expired_tabs(&mut self, host: &HostId) {
        let Some(slot) = self.hosts.slot(host) else {
            return;
        };
        let epoch = slot.client.epoch().as_str().to_owned();
        for tab in self.tab_order() {
            let mut key = tab.clone();
            for old in self.panes_of(&tab) {
                let Selection::Session { host_id, address } = &old else {
                    continue;
                };
                if host_id != host || live_epoch(&address.session_id).is_none_or(|e| e == epoch) {
                    continue;
                }
                let native = self
                    .chat
                    .native_tabs
                    .remove(&old)
                    .and_then(|id| {
                        meerkat_protocol::view::SessionAddress::new(address.provider, id).ok()
                    })
                    .map(|a| Selection::session(host, &a))
                    .filter(|s| self.tab_of(s).is_none());
                let new = native.unwrap_or_else(|| {
                    Selection::Draft(self.add_draft(
                        host.clone(),
                        address.provider,
                        super::sessions::Origin::New {
                            location: meerkat_protocol::view::SessionLocation::Default,
                            source: None,
                        },
                    ))
                });
                if let Some(composer) = self.chat.composers.remove(&old) {
                    self.chat.composers.insert(new.clone(), composer);
                }
                if let Some(layout) = self.tabs.layouts.get_mut(&key) {
                    *layout = layout.replace(&old, new.clone());
                }
                if self.tabs.focus.get(&key) == Some(&old) {
                    self.tabs.focus.insert(key.clone(), new.clone());
                }
                if self.chat.selection.as_ref() == Some(&old) {
                    self.chat.selection = Some(new.clone());
                }
                if key == old {
                    self.rekey_tab(&key, new.clone());
                    key = new;
                }
            }
        }
    }

    /// Draft `id` opened as `session`: its pane becomes the session's where it is, its tab
    /// the session's, in its group, and a preview draft is kept.
    pub(super) fn draft_opened(&mut self, id: DraftId, session: Selection) {
        let draft = Selection::Draft(id);
        self.forget_closed(|pane| *pane == draft);
        self.rekey_alert(&draft, &session);
        let holder = self.tab_of(&draft);
        let before = holder.as_ref().map(|tab| self.tab_place(tab));
        if let Some(tab) = holder
            .clone()
            .filter(|tab| self.tabs.layouts.contains_key(tab))
        {
            let layout = self.tabs.layouts[&tab].replace(&draft, session.clone());
            self.tabs.layouts.insert(tab.clone(), layout);
            if self.tabs.focus.get(&tab) == Some(&draft) {
                self.tabs.focus.insert(tab.clone(), session.clone());
            }
            let key = if tab == draft {
                self.rekey_tab(&draft, session.clone());
                session
            } else {
                tab
            };
            self.regroup(&key, before);
        } else if self.tabs.pinned.contains(&draft) {
            self.rekey_tab(&draft, session.clone());
            self.regroup(&session, before);
        } else if holder.is_some() {
            self.tabs.preview = None;
            self.pin(session);
        }
    }

    /// Draft `id` is gone: so is its pane, or its tab.
    pub(super) fn draft_dropped(&mut self, id: DraftId) {
        let draft = Selection::Draft(id);
        if let Some(tab) = self
            .tab_of(&draft)
            .filter(|tab| self.tabs.layouts.contains_key(tab))
        {
            let shown = self.chat.selection.as_ref() == Some(&draft);
            if let Some((_, sibling)) = self.take_pane(&tab, &draft)
                && shown
            {
                self.select_in_place(sibling);
            }
        }
        self.tabs.pinned.retain(|tab| *tab != draft);
        self.forget_closed(|pane| *pane == draft);
        if self.tabs.preview.as_ref() == Some(&draft) {
            self.tabs.preview = None;
        }
    }

    /// The window stops using Host `host`: its sessions' panes leave their tabs, tabs of
    /// nothing else close, and none are reopened.
    pub(super) fn close_host_tabs(&mut self, host: &HostId) {
        let of_host =
            |tab: &Selection| matches!(tab, Selection::Session { host_id, .. } if host_id == host);
        self.forget_closed(of_host);
        self.tabs.folded.retain(|group| match group {
            TabGroup::Host(h) | TabGroup::Project(h, _) => h != host,
            TabGroup::Multi => true,
        });
        let split: Vec<Selection> = self.tabs.layouts.keys().cloned().collect();
        for mut tab in split {
            let panes = self.panes_of(&tab);
            if panes.iter().all(of_host) {
                continue;
            }
            let shown = self
                .chat
                .selection
                .as_ref()
                .is_some_and(|shown| of_host(shown) && panes.contains(shown));
            for pane in panes.iter().filter(|pane| of_host(pane)) {
                if let Some((key, _)) = self.take_pane(&tab, pane) {
                    tab = key;
                }
            }
            if shown {
                let pane = self.pane_shown(&tab);
                self.select_in_place(pane);
            }
        }
        let gone: Vec<Selection> = self
            .tab_order()
            .into_iter()
            .filter(|tab| of_host(tab))
            .collect();
        self.close_tabs(&gone, false);
    }

    /// Panes `gone` names are not reopened: they leave the closed tabs, which go once
    /// nothing is left of them.
    fn forget_closed(&mut self, gone: impl Fn(&Selection) -> bool) {
        self.tabs.closed.retain_mut(|closed| {
            let Some(layout) = &closed.layout else {
                return !gone(&closed.tab);
            };
            let mut rest = Some(layout.clone());
            for pane in layout.panes().iter().filter(|pane| gone(pane)) {
                rest = rest.and_then(|rest| rest.remove(pane));
            }
            let Some(rest) = rest else {
                return false;
            };
            if !rest.contains(&closed.tab) {
                closed.tab = rest.panes().remove(0);
            }
            if closed
                .focus
                .as_ref()
                .is_some_and(|focus| !rest.contains(focus))
            {
                closed.focus = None;
            }
            closed.layout = matches!(rest, PaneNode::Split { .. }).then_some(rest);
            true
        });
    }

    // ---- Panes ----

    /// The tab holding `pane`: its own, or the split tab it is a pane of.
    pub fn tab_of(&self, pane: &Selection) -> Option<Selection> {
        self.tabs
            .pinned
            .iter()
            .chain(self.tabs.preview.as_ref())
            .find(|tab| {
                *tab == pane
                    || self
                        .tabs
                        .layouts
                        .get(*tab)
                        .is_some_and(|layout| layout.contains(pane))
            })
            .cloned()
    }

    /// The panes of `tab` left to right, top to bottom; a tab of one is its own pane.
    pub fn panes_of(&self, tab: &Selection) -> Vec<Selection> {
        self.tabs
            .layouts
            .get(tab)
            .map_or_else(|| vec![tab.clone()], PaneNode::panes)
    }

    pub fn layout_of(&self, tab: &Selection) -> PaneNode {
        self.tabs
            .layouts
            .get(tab)
            .cloned()
            .unwrap_or_else(|| PaneNode::leaf(tab.clone()))
    }

    /// The tab shown: the one holding the pane selected.
    pub fn active_tab(&self) -> Option<Selection> {
        let shown = self.chat.selection.as_ref()?;
        Some(self.tab_of(shown).unwrap_or_else(|| shown.clone()))
    }

    /// The pane `tab` shows: the one selected last in it (the one selected, for the tab
    /// shown).
    pub fn pane_shown(&self, tab: &Selection) -> Selection {
        self.tabs
            .focus
            .get(tab)
            .filter(|pane| {
                self.tabs
                    .layouts
                    .get(tab)
                    .is_some_and(|layout| layout.contains(pane))
            })
            .cloned()
            .unwrap_or_else(|| tab.clone())
    }

    /// Renames tab `from` to `to` (its key pane left it, or became a session) where it is:
    /// in the tabs, the preview, the splits and the focus.
    fn rekey_tab(&mut self, from: &Selection, to: Selection) {
        if *from == to {
            return;
        }
        if let Some(at) = self.tabs.pinned.iter().position(|tab| tab == from) {
            self.tabs.pinned[at] = to.clone();
        }
        if self.tabs.preview.as_ref() == Some(from) {
            self.tabs.preview = Some(to.clone());
        }
        if let Some(layout) = self.tabs.layouts.remove(from) {
            self.tabs.layouts.insert(to.clone(), layout);
        }
        if let Some(focus) = self.tabs.focus.remove(from) {
            self.tabs.focus.insert(to, focus);
        }
    }

    /// After `tab`'s panes changed: moves it into the group it belongs to now, if it was
    /// `before` in another.
    fn regroup(&mut self, tab: &Selection, before: Option<Place>) {
        if before.is_some_and(|before| before == self.tab_place(tab)) {
            return;
        }
        if let Some(at) = self.tabs.pinned.iter().position(|kept| kept == tab) {
            self.tabs.pinned.remove(at);
            self.tabs.pinned = self.place_tab(&self.tabs.pinned, tab.clone());
        }
    }

    /// Takes `pane` out of split tab `tab`: the tab keeps its place in its group, renamed
    /// when `pane` was its key, and stops being split once one pane is left. Gives the tab's
    /// key now and the pane to select in place of `pane`.
    fn take_pane(&mut self, tab: &Selection, pane: &Selection) -> Option<(Selection, Selection)> {
        let before = self.tab_place(tab);
        let layout = self.tabs.layouts.get(tab)?;
        let rest = layout.remove(pane)?;
        let sibling = layout.sibling_of(pane)?;
        let key = if tab == pane {
            rest.panes().remove(0)
        } else {
            tab.clone()
        };
        if matches!(rest, PaneNode::Pane(_)) {
            self.tabs.layouts.remove(tab);
            self.tabs.focus.remove(tab);
        } else {
            self.tabs.layouts.insert(tab.clone(), rest);
            if self.tabs.focus.get(tab) == Some(pane) {
                self.tabs.focus.insert(tab.clone(), sibling.clone());
            }
        }
        self.rekey_tab(tab, key.clone());
        self.regroup(&key, Some(before));
        Some((key, sibling))
    }

    /// Puts `pane` beside the pane selected, halving it, and selects it; the tab is kept.
    /// One already in a tab is selected there, unless it is only the preview of another
    /// tab: that moves into the split. A split leaving a pane under [`LEAST_PANE`] is
    /// refused.
    pub(super) fn split_pane(&mut self, pane: Selection, side: Side) {
        let moves = self.is_preview(&pane) && self.chat.selection.as_ref() != Some(&pane);
        if self.tab_of(&pane).is_some() && !moves {
            return self.select_pane(pane);
        }
        self.place_beside_selection(pane, side);
    }

    /// Opens or moves one session beside the focused pane, preserving its former siblings.
    pub(super) fn place_beside_selection(&mut self, pane: Selection, side: Side) -> bool {
        let (Some(tab), Some(selected)) = (self.active_tab(), self.chat.selection.clone()) else {
            return false;
        };
        if pane == selected {
            return true;
        }
        let source = self.tab_of(&pane);
        if source.as_ref() == Some(&tab) {
            self.move_pane(pane.clone(), &selected, side);
            return self.chat.selection.as_ref() == Some(&pane);
        }

        let layout = self.layout_of(&tab).split_at(&selected, pane.clone(), side);
        if !fits(&layout, &[&selected, &pane], self.content_area()) {
            return false;
        }
        let before = self.tab_place(&tab);
        if let Some(source) = source {
            if self.tabs.layouts.contains_key(&source) {
                if self.take_pane(&source, &pane).is_none() {
                    return false;
                }
            } else if self.is_preview(&pane) {
                self.tabs.preview = None;
            } else {
                self.tabs.pinned.retain(|kept| kept != &source);
            }
        }
        self.pin(tab.clone());
        self.tabs.layouts.insert(tab.clone(), layout);
        self.regroup(&tab, Some(before));
        self.open_in_place(pane);
        true
    }

    /// The room the panes were last drawn in, else a window of the default size's.
    fn content_area(&self) -> (f32, f32) {
        self.tabs.content_size.unwrap_or(AREA)
    }

    /// Whether moving `pane` beside `target` on `side` would be taken.
    pub fn can_move_pane(&self, pane: &Selection, target: &Selection, side: Side) -> bool {
        self.moved_pane(pane, target, side).is_some()
    }

    /// Where moving `pane` beside `target` on `side` leaves it: its tab and that tab's
    /// panes. None when `target` is `pane` or in another tab, or a pane would end up under
    /// [`LEAST_PANE`].
    fn moved_pane(
        &self,
        pane: &Selection,
        target: &Selection,
        side: Side,
    ) -> Option<(Selection, PaneNode)> {
        if pane == target {
            return None;
        }
        let tab = self.tab_of(pane)?;
        if self.tab_of(target).as_ref() != Some(&tab) {
            return None;
        }
        let rest = self.tabs.layouts.get(&tab)?.remove(pane)?;
        let layout = rest.split_at(target, pane.clone(), side);
        fits(&layout, &[target, pane], self.content_area()).then_some((tab, layout))
    }

    /// Moves `pane` beside `target`, another pane of its tab, and selects it.
    pub(super) fn move_pane(&mut self, pane: Selection, target: &Selection, side: Side) {
        if let Some((tab, layout)) = self.moved_pane(&pane, target, side) {
            self.tabs.layouts.insert(tab, layout);
            self.open_in_place(pane);
        }
    }

    /// A deliberate drag pins the moved tab and preserves the requested order across groups.
    pub(super) fn reorder_tab(&mut self, tab: Selection, target: &Selection, after: bool) {
        let mut order = self.tab_order();
        if &tab == target || !order.contains(&tab) || !order.contains(target) {
            return;
        }
        self.pin(tab.clone());
        order.retain(|kept| kept != &tab);
        let at = order.iter().position(|kept| kept == target).unwrap();
        order.insert(at + usize::from(after), tab);
        // An explicitly arranged strip keeps its preview too: automatic project placement
        // of a preview must not undo the insertion the user just chose.
        self.tabs.preview = None;
        self.tabs.pinned = order;
    }

    fn merged_tab(
        &self,
        tab: &Selection,
        target: &Selection,
        side: Side,
    ) -> Option<(Selection, PaneNode)> {
        let destination = self.tab_of(target)?;
        if self.tab_of(tab).as_ref() != Some(tab) || &destination == tab {
            return None;
        }
        let layout = self
            .layout_of(&destination)
            .insert_at(target, self.layout_of(tab), side);
        let panes = layout.panes();
        fits(
            &layout,
            &panes.iter().collect::<Vec<_>>(),
            self.content_area(),
        )
        .then_some((destination, layout))
    }

    pub fn can_merge_tab(&self, tab: &Selection, target: &Selection, side: Side) -> bool {
        self.merged_tab(tab, target, side).is_some()
    }

    /// Transfers a whole split tree, retaining drafts, running sessions, and its ratios.
    pub(super) fn merge_tab(&mut self, tab: Selection, target: &Selection, side: Side) {
        let Some((destination, layout)) = self.merged_tab(&tab, target, side) else {
            return;
        };
        let focus = self.pane_shown(&tab);
        let before = self.tab_place(&destination);
        self.tabs.pinned.retain(|kept| kept != &tab);
        if self.tabs.preview.as_ref() == Some(&tab) {
            self.tabs.preview = None;
        }
        self.tabs.layouts.remove(&tab);
        self.tabs.focus.remove(&tab);
        self.pin(destination.clone());
        self.tabs.layouts.insert(destination.clone(), layout);
        self.tabs.focus.insert(destination.clone(), focus.clone());
        self.regroup(&destination, Some(before));
        self.reveal_tab(&destination);
        self.open_in_place(focus);
    }

    /// Takes `pane` out of its split tab into a tab of its own, kept and shown.
    pub(super) fn pane_to_tab(&mut self, pane: Selection, insertion: Option<(Selection, bool)>) {
        let Some(tab) = self
            .tab_of(&pane)
            .filter(|tab| self.tabs.layouts.contains_key(tab))
        else {
            return;
        };
        let Some((remaining, _)) = self.take_pane(&tab, &pane) else {
            return;
        };
        self.pin(pane.clone());
        if let Some((target, after)) = insertion {
            let target = if target == tab { remaining } else { target };
            self.reorder_tab(pane.clone(), &target, after);
        }
        self.show_tab(pane);
    }

    /// Selects `pane` in its tab, showing the tab.
    pub(super) fn select_pane(&mut self, pane: Selection) {
        let Some(tab) = self.tab_of(&pane) else {
            return;
        };
        self.reveal_tab(&tab);
        self.open_in_place(pane);
    }

    /// Closes the pane selected, selecting the one beside it; a tab of one pane closes.
    pub(super) fn close_pane(&mut self) {
        let Some(pane) = self.chat.selection.clone() else {
            return;
        };
        let Some(tab) = self.tab_of(&pane) else {
            return;
        };
        if !self.tabs.layouts.contains_key(&tab) {
            return self.close_tabs(&[tab], true);
        }
        if let Some((_, sibling)) = self.take_pane(&tab, &pane) {
            self.open_in_place(sibling);
            if let Selection::Draft(id) = pane {
                self.let_draft_go(id);
            }
        }
    }

    pub(super) fn set_pane_ratio(&mut self, tab: &Selection, path: &[Half], ratio: f32) {
        if let Some(layout) = self.tabs.layouts.get_mut(tab) {
            *layout = layout.set_ratio(path, ratio);
        }
    }

    /// Selects the pane beside the one selected toward `dir`; none at the edge.
    pub(super) fn step_pane(&mut self, dir: Dir) {
        let Some((layout, selected)) = self.shown_split() else {
            return;
        };
        if let Some(next) = layout.neighbor(&selected, dir) {
            self.open_in_place(next);
        }
    }

    /// Moves the divider by the pane selected one step toward `dir`.
    pub(super) fn nudge_pane(&mut self, dir: Dir) {
        let (Some(tab), Some((layout, selected))) = (self.active_tab(), self.shown_split()) else {
            return;
        };
        self.tabs.layouts.insert(tab, layout.nudge(&selected, dir));
    }

    /// The split of the tab shown, and the pane selected in it.
    fn shown_split(&self) -> Option<(PaneNode, Selection)> {
        let selected = self.chat.selection.clone()?;
        let layout = self.tabs.layouts.get(&self.active_tab()?)?.clone();
        Some((layout, selected))
    }
}

pub(super) fn live_epoch(id: &str) -> Option<&str> {
    let (epoch, ordinal) = id.strip_prefix("remote:")?.split_once(":live-")?;
    (!epoch.is_empty() && !ordinal.is_empty() && ordinal.bytes().all(|b| b.is_ascii_digit()))
        .then_some(epoch)
}
