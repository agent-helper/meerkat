use super::{Conversation, DesktopAction, project_workspaces::HostRow, selection_id};
use crate::state::{HostScope, SearchTab, State};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::{
    base::Selectable,
    component::{
        ActiveTheme, Disableable, Icon, IconName, Placement, Sizable,
        button::{Button, ButtonCustomVariant, ButtonVariants},
        input::Input,
        menu::{ContextMenuExt, DropdownMenu},
        spinner::Spinner,
    },
    prelude::FluentBuilder,
    *,
};
use meerkat::config::SessionFoldStrategy;
use meerkat_presentation::paths::plain_path;
use meerkat_protocol::view::{
    HistoryPreview, HistoryQuery, HistoryScope, HistorySessionFilter, HistorySlice, HostId,
    ProjectAvailability, SessionSourceCategory, SessionSourceInfo,
};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(super) type GroupLimits = HashMap<(HostId, Option<String>), u32>;
const HISTORY_ROW_HEIGHT: Rems = rems(2.);
const DEFAULT_SIDEBAR_PAGE_SIZE: usize = 5;

#[derive(Clone)]
pub(super) enum Row {
    Host(HostId, SharedString),
    Workspace(Option<u64>, SharedString),
    WorkspaceProject(u64, SharedString, bool, Option<(HostId, String)>),
    WorkspaceHostGroup(u64, String, SharedString),
    WorkspaceHost(HostRow),
    WorkspaceSession(usize, u64),
    ProjectFiles(HostId, String, SharedString, SharedString),
    Project(meerkat_protocol::view::HostId, Option<String>, SharedString),
    Session(usize),
    More(
        meerkat_protocol::view::HostId,
        Option<String>,
        usize,
        Option<u32>,
    ),
}

impl Row {
    pub(super) fn is_selectable(&self) -> bool {
        self.index().is_some() || matches!(self, Self::ProjectFiles(..))
    }

    pub(super) fn index(&self) -> Option<usize> {
        match self {
            Self::Session(index) | Self::WorkspaceSession(index, _) => Some(*index),
            _ => None,
        }
    }
}

pub(super) fn base_query(state: &State) -> HistoryQuery {
    HistoryQuery {
        preview: fold_preview(state.config.session_fold_strategy),
        status: remote_filter(state.filter),
        ..HistoryQuery::default()
    }
}

fn fold_preview(strategy: SessionFoldStrategy) -> HistoryPreview {
    use SessionFoldStrategy as Fold;
    match strategy {
        Fold::Recent5 => HistoryPreview::Recent(5),
        Fold::Recent10 => HistoryPreview::Recent(10),
        Fold::Recent20 => HistoryPreview::Recent(20),
        Fold::Active1Day => HistoryPreview::ActiveDays(1),
        Fold::Active3Days => HistoryPreview::ActiveDays(3),
        Fold::Active7Days => HistoryPreview::ActiveDays(7),
    }
}

fn remote_filter(filter: crate::session_list::Filter) -> HistorySessionFilter {
    use crate::session_list::Filter;
    match filter {
        Filter::All => HistorySessionFilter::All,
        Filter::NeedsInput => HistorySessionFilter::NeedsInput,
        Filter::ToReview => HistorySessionFilter::ToReview,
        Filter::Running => HistorySessionFilter::Running,
        Filter::Done => HistorySessionFilter::Done,
        Filter::Archived => HistorySessionFilter::Archived,
    }
}

pub(super) fn queries(view: &Conversation) -> HashMap<HostId, HistoryQuery> {
    let state = &view.state;
    let base = base_query(state);
    let mut queries: HashMap<_, _> = state
        .hosts
        .listed()
        .map(|slot| (slot.host_id.clone(), base.clone()))
        .collect();
    let scoped: HashSet<_> = state
        .scoped_hosts()
        .into_iter()
        .filter_map(|host| host.id)
        .collect();
    let mut add_slice = |host: &HostId, scope, query: &str, status, max_sessions| {
        if let Some(request) = queries.get_mut(host) {
            let mut query = query.split_whitespace().collect::<Vec<_>>().join(" ");
            if query.len() > 16384 {
                let end = query.floor_char_boundary(16384);
                query.truncate(end);
            }
            let slice = HistorySlice {
                scope,
                query,
                status,
                max_sessions,
            };
            if !request.slices.contains(&slice) {
                request.slices.push(slice);
            }
        }
    };
    if state.config.show_history {
        if state.sidebar_workspaces {
            if let Some(workspace) = state.active_project_workspace() {
                for (id, binding) in workspace.projects().iter().flat_map(|project| {
                    project
                        .bindings()
                        .iter()
                        .map(move |binding| (project.id(), binding))
                }) {
                    let (host, project) = binding.key();
                    if let Ok(host) = HostId::new(host) {
                        let key = (host.clone(), Some(project.to_owned()));
                        if state.session_query.trim().is_empty()
                            && (!view.history_limits.contains_key(&key)
                                || state.folded_workspace_projects.contains(&id)
                                || state
                                    .folded_workspace_hosts
                                    .contains(&(id, host.as_str().to_owned()))
                                || view.history_collapsed.contains(&key))
                        {
                            continue;
                        }
                        // Workspace and logical-project names are client-owned; matching happens locally.
                        add_slice(
                            &host,
                            HistoryScope::Project(project.to_owned()),
                            "",
                            base.status,
                            if state.session_query.trim().is_empty() {
                                view.history_limits.get(&key).copied()
                            } else {
                                None
                            },
                        );
                    }
                }
            }
        } else if let Some((host, project)) = &state.history_focus {
            add_slice(
                host,
                HistoryScope::Project(project.clone()),
                &state.session_query,
                base.status,
                None,
            );
        } else if !state.session_query.trim().is_empty() {
            for host in &scoped {
                add_slice(
                    host,
                    HistoryScope::Any,
                    &state.session_query,
                    base.status,
                    None,
                );
            }
        } else {
            let mut expanded: Vec<_> = view.history_limits.iter().collect();
            expanded.sort_unstable_by(|((ha, pa), _), ((hb, pb), _)| {
                ha.as_str().cmp(hb.as_str()).then_with(|| pa.cmp(pb))
            });
            for ((host, project), limit) in expanded {
                if scoped.contains(host)
                    && !view
                        .history_collapsed
                        .contains(&(host.clone(), project.clone()))
                {
                    let scope = project.as_ref().map_or(HistoryScope::Unassigned, |p| {
                        HistoryScope::Project(p.clone())
                    });
                    add_slice(host, scope, "", base.status, Some(*limit));
                }
            }
        }
    }
    if let Some(search) = &state.quick_open {
        let max_sessions = Some(
            search
                .additional_history_pages
                .saturating_add(1)
                .saturating_mul(meerkat_protocol::view::MAX_DESKTOP_PAGE_ITEMS),
        );
        match search.tab {
            SearchTab::History => {
                if let Some((host, project)) = &search.project {
                    add_slice(
                        host,
                        HistoryScope::Project(project.clone()),
                        &search.query,
                        base.status,
                        max_sessions,
                    );
                } else {
                    for host in &scoped {
                        add_slice(
                            host,
                            HistoryScope::Any,
                            &search.query,
                            base.status,
                            max_sessions,
                        );
                    }
                }
            }
            SearchTab::Recent | SearchTab::Workspaces => {
                for host in state.used_hosts() {
                    let Some(id) = host.id else { continue };
                    let workspace_terms;
                    let query = if search.tab == SearchTab::Workspaces {
                        workspace_terms = workspace_remote_query(state, &host.name, &search.query);
                        workspace_terms.as_str()
                    } else {
                        search.query.as_str()
                    };
                    add_slice(
                        &id,
                        HistoryScope::Any,
                        query,
                        HistorySessionFilter::All,
                        max_sessions,
                    );
                }
            }
            SearchTab::Commands => {}
        }
    }
    for (host, address) in state.history_tab_addresses() {
        if let Some(query) = queries.get_mut(&host)
            && !query.include_sessions.contains(&address)
        {
            query.include_sessions.push(address);
        }
    }
    for query in queries.values_mut() {
        query.include_sessions.sort_unstable_by(|a, b| {
            (a.provider as u8, &a.session_id).cmp(&(b.provider as u8, &b.session_id))
        });
    }
    queries
}

/// The Host knows titles and directory names. Workspace labels and aliases are
/// evaluated locally, so send only terms that cannot be satisfied by those labels.
fn workspace_remote_query(state: &State, host_name: &str, query: &str) -> String {
    let workspaces = state.config.project_workspaces.items();
    let labels: Vec<_> = [
        state.locale().text("No workspace", "未归入工作区"),
        host_name,
    ]
    .into_iter()
    .chain(workspaces.iter().map(|workspace| workspace.name()))
    .chain(
        workspaces
            .iter()
            .flat_map(|workspace| workspace.projects())
            .map(|project| project.name()),
    )
    .map(str::to_lowercase)
    .collect();
    query
        .split_whitespace()
        .filter(|term| {
            let term = term.to_lowercase();
            labels.iter().all(|label| !label.contains(&term))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Preview {
    Recent(usize),
    Active(usize),
}

impl Preview {
    pub(super) fn sidebar(
        state: &State,
        history: &[super::HistoryRow],
        now_ms: i64,
    ) -> Option<Self> {
        if (!state.sidebar_workspaces && state.history_focus.is_some())
            || !state.session_query.trim().is_empty()
        {
            return None;
        }
        let days = match fold_preview(state.config.session_fold_strategy) {
            HistoryPreview::Recent(count) => return Some(Self::Recent(count as usize)),
            HistoryPreview::ActiveDays(days) => i64::from(days),
        };
        let cutoff = now_ms - days * 86_400_000;
        // Catalog rows and each group's indices share descending activity order.
        Some(Self::Active(
            history.partition_point(|row| row.updated_ms >= cutoff),
        ))
    }

    fn visible_count(self, sessions: &[usize]) -> usize {
        match self {
            Self::Recent(limit) => sessions.len().min(limit),
            Self::Active(history_len) => sessions.partition_point(|index| *index < history_len),
        }
    }
}

pub(super) fn rows(view: &Conversation, search: bool, preview: Option<Preview>) -> Vec<Row> {
    build_rows(
        &view.state,
        &view.history,
        &view.history_limits,
        &view.history_collapsed,
        search,
        preview,
    )
}

pub(super) fn workspace_icon() -> Icon {
    Icon::default().data(
        br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16">
            <path d="M1.5 5 8 1.8 14.5 5 8 8.2Z M1.5 8 8 11.2 14.5 8 M1.5 11 8 14.2 14.5 11"
                fill="none" stroke="currentColor" stroke-width="1.1"
                stroke-linecap="round" stroke-linejoin="round"/>
        </svg>"#,
    )
}

fn project_file_rows(state: &State, query: &str) -> Vec<Row> {
    let terms: Vec<_> = query
        .strip_prefix('>')
        .unwrap_or(query)
        .split_whitespace()
        .map(str::to_lowercase)
        .collect();
    let label = state
        .locale()
        .text("Browse files", "浏览文件")
        .to_lowercase();
    let mut seen = HashSet::new();
    let mut projects: Vec<_> = state
        .local_file_projects()
        .filter(|(_, project)| {
            let name = project.name.to_lowercase();
            let path = plain_path(&project.path).to_lowercase();
            terms
                .iter()
                .all(|term| label.contains(term) || name.contains(term) || path.contains(term))
                && seen.insert(&project.path)
        })
        .collect();
    projects.sort_by(|(_, a), (_, b)| a.name.cmp(&b.name).then(a.path.cmp(&b.path)));
    projects
        .into_iter()
        .map(|(host, project)| {
            Row::ProjectFiles(
                host.clone(),
                project.id.clone(),
                project.name.clone().into(),
                plain_path(&project.path).into(),
            )
        })
        .collect()
}

fn workspace_rows(
    state: &State,
    history: &[super::HistoryRow],
    query: &str,
    search: bool,
    expanded: &GroupLimits,
    collapsed: &HashSet<(HostId, Option<String>)>,
    preview: Option<Preview>,
) -> Vec<Row> {
    let workspaces = if search {
        state.config.project_workspaces.items()
    } else {
        state
            .active_project_workspace()
            .map_or(&[][..], std::slice::from_ref)
    };
    let used_hosts = state.used_hosts();
    let hosts: HashMap<_, _> = used_hosts
        .iter()
        .filter_map(|host| {
            Some((
                host.known_id()?.as_str(),
                (host.name.to_lowercase(), &host.name),
            ))
        })
        .collect();
    let terms: Vec<_> = query.split_whitespace().map(str::to_lowercase).collect();
    let filter = if search {
        crate::session_list::Filter::All
    } else {
        state.filter
    };
    let workspace_terms: Vec<_> = workspaces
        .iter()
        .map(|workspace| workspace.name().to_lowercase())
        .collect();
    let mut members: HashMap<_, Vec<_>> = HashMap::new();
    for (index, workspace) in workspaces.iter().enumerate() {
        for project in workspace.projects() {
            let project_term = project.name().to_lowercase();
            for binding in project.bindings() {
                members
                    .entry(binding.key())
                    .or_default()
                    .push((index, project_term.clone()));
            }
        }
    }

    let unassigned = state.locale().text("No workspace", "未归入工作区");
    let unassigned_term = unassigned.to_lowercase();
    let mut results = vec![Vec::new(); workspaces.len()];
    let mut unassigned_rows = Vec::new();
    let mut by_binding: HashMap<_, Vec<_>> = HashMap::new();
    for (index, row) in history.iter().enumerate() {
        let Some((host_term, _)) = hosts.get(row.host.as_str()) else {
            continue;
        };
        if !filter.matches(row.status) {
            continue;
        }
        let matches = |workspace_term: &str, project_term: &str| {
            terms.iter().all(|term| {
                workspace_term.contains(term)
                    || project_term.contains(term)
                    || row.search_title.contains(term)
                    || row.search_project.contains(term)
                    || host_term.contains(term)
            })
        };
        let key = (
            row.host.as_str(),
            row.project_id.as_deref().unwrap_or_default(),
        );
        if let Some(groups) = members.get(&key) {
            for (workspace, project_term) in groups {
                if matches(&workspace_terms[*workspace], project_term) {
                    if search {
                        results[*workspace]
                            .push(Row::WorkspaceSession(index, workspaces[*workspace].id()));
                    } else {
                        by_binding.entry(key).or_default().push(index);
                    }
                }
            }
        } else if search && matches(&unassigned_term, "") {
            unassigned_rows.push(Row::Session(index));
        }
    }

    let mut rows = Vec::new();
    if search {
        for (workspace, sessions) in workspaces.iter().zip(results) {
            if !sessions.is_empty() {
                rows.push(Row::Workspace(
                    Some(workspace.id()),
                    workspace.name().to_owned().into(),
                ));
                rows.extend(sessions);
            }
        }
        if !unassigned_rows.is_empty() {
            rows.push(Row::Workspace(None, unassigned.into()));
            rows.extend(unassigned_rows);
        }
        return rows;
    }
    let available: HashMap<_, _> = used_hosts
        .iter()
        .filter(|host| host.status.is_none())
        .filter_map(|host| host.id.as_ref())
        .flat_map(|host| {
            state
                .listed_projects(host)
                .iter()
                .filter(|project| project.availability == ProjectAvailability::Available)
                .map(|project| ((host.as_str(), project.id.as_str()), project.git))
        })
        .collect();
    let metadata: HashMap<_, _> = used_hosts
        .iter()
        .filter_map(|h| h.id.as_ref())
        .filter_map(|id| Some((id, state.snapshot(id)?)))
        .flat_map(|(id, snapshot)| {
            snapshot
                .history_groups
                .iter()
                .filter_map(move |g| Some(((id.as_str(), g.project.as_deref()?), g)))
        })
        .collect();
    let show_empty = terms.is_empty() && filter == crate::session_list::Filter::All;
    for project in workspaces.iter().flat_map(|workspace| workspace.projects()) {
        let start = rows.len();
        let folded = terms.is_empty() && state.folded_workspace_projects.contains(&project.id());
        rows.push(Row::WorkspaceProject(
            project.id(),
            project.name().to_owned().into(),
            folded,
            project
                .bindings()
                .iter()
                .find_map(|b| {
                    let (host, id) = b.key();
                    available.get(&b.key()).copied().filter(|git| *git)?;
                    Some((HostId::new(host).ok()?, id.to_owned()))
                })
                .or_else(|| {
                    project.bindings().iter().find_map(|binding| {
                        let (host, project) = binding.key();
                        let host = HostId::new(host).ok()?;
                        (!state.workspace_online(&host)).then(|| (host, project.to_owned()))
                    })
                }),
        ));
        if folded {
            continue;
        }
        let mut by_host = HashMap::<_, Vec<_>>::new();
        let mut host_order = Vec::new();
        for binding in project.bindings() {
            let sessions = by_binding.remove(&binding.key()).unwrap_or_default();
            if show_empty
                || !sessions.is_empty()
                || (preview.is_some() && metadata.get(&binding.key()).is_some_and(|g| g.total > 0))
            {
                let (host, _) = binding.key();
                by_host
                    .entry(host)
                    .or_insert_with(|| {
                        host_order.push(host);
                        Vec::new()
                    })
                    .push((binding, sessions));
            }
        }
        for host in host_order {
            let directories = by_host.remove(host).unwrap_or_default();
            let name: SharedString = hosts
                .get(host)
                .map_or(host, |(_, name)| name.as_str())
                .to_owned()
                .into();
            let grouped = directories.len() > 1;
            let host_folded = terms.is_empty()
                && state
                    .folded_workspace_hosts
                    .contains(&(project.id(), host.to_owned()));
            if grouped {
                rows.push(Row::WorkspaceHostGroup(
                    project.id(),
                    host.to_owned(),
                    name.clone(),
                ));
                if host_folded {
                    continue;
                }
            }
            for (binding, sessions) in directories {
                rows.push(Row::WorkspaceHost(HostRow::new(
                    project.id(),
                    binding.clone(),
                    name.clone(),
                    grouped,
                    available.contains_key(&binding.key()),
                )));
                let Ok(host) = HostId::new(host) else {
                    continue;
                };
                let key = (host, Some(binding.key().1.to_owned()));
                if !host_folded && (!terms.is_empty() || !grouped || !collapsed.contains(&key)) {
                    append_session_rows(
                        &mut rows,
                        key,
                        sessions,
                        preview,
                        metadata
                            .get(&binding.key())
                            .copied()
                            .filter(|_| preview.is_some()),
                        expanded,
                    );
                }
            }
        }
        if !show_empty && rows.len() == start + 1 {
            rows.pop();
        }
    }
    rows
}

fn build_rows(
    state: &crate::state::State,
    history: &[super::HistoryRow],
    expanded: &GroupLimits,
    collapsed: &HashSet<(meerkat_protocol::view::HostId, Option<String>)>,
    search: bool,
    preview: Option<Preview>,
) -> Vec<Row> {
    let open = state.quick_open.as_ref().filter(|_| search);
    let recent = open.is_some_and(|open| open.tab == SearchTab::Recent);
    let query = open.map_or(state.session_query.as_str(), |open| &open.query);
    if open.is_some_and(|open| open.tab == SearchTab::Commands) {
        return project_file_rows(state, query);
    }
    if (search && open.is_some_and(|open| open.tab == SearchTab::Workspaces))
        || (!search && state.sidebar_workspaces)
    {
        return workspace_rows(state, history, query, search, expanded, collapsed, preview);
    }
    let project = if search {
        open.and_then(|open| open.project.as_ref())
    } else {
        state.history_focus.as_ref()
    };
    let unfocused = project.is_none();
    let terms: Vec<_> = query.split_whitespace().map(str::to_lowercase).collect();
    let hosts = if recent {
        state.used_hosts()
    } else {
        state.scoped_hosts()
    };
    let ids: HashSet<_> = hosts.iter().filter_map(|host| host.id.as_ref()).collect();
    let matches = |row: &super::HistoryRow| {
        ((recent && crate::session_list::Filter::All.matches(row.status))
            || (!recent && ids.contains(&row.host) && state.filter.matches(row.status)))
            && (recent
                || project.is_none_or(|(host, project)| {
                    *host == row.host && row.project_id.as_ref() == Some(project)
                }))
            && terms
                .iter()
                .all(|term| row.search_title.contains(term) || row.search_project.contains(term))
    };
    if recent {
        return history
            .iter()
            .enumerate()
            .filter(|(_, row)| matches(row))
            .map(|(i, _)| Row::Session(i))
            .collect();
    }
    let mut by_host = HashMap::<_, Vec<_>>::new();
    for (index, row) in history.iter().enumerate().filter(|(_, row)| matches(row)) {
        by_host.entry(&row.host).or_default().push(index);
    }
    let mut result = Vec::new();
    let show_hosts = matches!(state.host_scope(), HostScope::All) && hosts.len() > 1;
    for host in hosts {
        let Some(id) = host.id else { continue };
        let sessions = by_host.remove(&id).unwrap_or_default();
        let projects = state.listed_projects(&id);
        let project_index: HashMap<_, _> = projects.iter().map(|p| (p.id.as_str(), p)).collect();
        if show_hosts {
            result.push(Row::Host(id.clone(), host.name.into()));
        }
        let mut positions = HashMap::new();
        let mut groups: Vec<(_, _, Vec<usize>)> = Vec::new();
        for index in sessions {
            let row = &history[index];
            let project = row
                .project_id
                .as_deref()
                .and_then(|id| project_index.get(id));
            let project_id = project.map(|p| p.id.clone());
            let name = project.map_or_else(
                || state.locale().text("No project", "未关联项目").into(),
                |p| SharedString::from(p.name.clone()),
            );
            let position = *positions.entry(project_id.clone()).or_insert_with(|| {
                groups.push((project_id, name, Vec::new()));
                groups.len() - 1
            });
            groups[position].2.push(index);
        }
        let history_groups = state
            .snapshot(&id)
            .filter(|_| preview.is_some())
            .map_or(&[][..], |snapshot| snapshot.history_groups.as_slice());
        let metadata: HashMap<_, _> = history_groups
            .iter()
            .enumerate()
            .map(|(index, group)| (group.project.as_deref(), (index, group)))
            .collect();
        for group in history_groups {
            if positions.contains_key(&group.project) {
                continue;
            }
            let name = group
                .project
                .as_deref()
                .and_then(|id| project_index.get(id))
                .map_or_else(
                    || state.locale().text("No project", "未关联项目").into(),
                    |p| SharedString::from(p.name.clone()),
                );
            positions.insert(group.project.clone(), groups.len());
            groups.push((group.project.clone(), name, Vec::new()));
        }
        if !metadata.is_empty() {
            groups.sort_by_key(|(project, _, _)| {
                metadata
                    .get(&project.as_deref())
                    .map_or(usize::MAX, |(index, _)| *index)
            });
        }
        if terms.is_empty() && unfocused && state.filter == crate::session_list::Filter::All {
            let mut empty: Vec<_> = projects
                .iter()
                .filter(|p| !positions.contains_key(&Some(p.id.clone())))
                .collect();
            empty.sort_by(|a, b| a.name.cmp(&b.name));
            groups.extend(
                empty
                    .into_iter()
                    .map(|p| (Some(p.id.clone()), p.name.clone().into(), Vec::new())),
            );
        }
        let order = state.config.project_workspaces.host_order(&id);
        if !search && !order.is_empty() {
            let ranks: HashMap<_, _> = order
                .iter()
                .enumerate()
                .map(|(i, p)| (p.as_str(), i))
                .collect();
            groups.sort_by_key(|(project, _, _)| {
                project
                    .as_deref()
                    .and_then(|p| ranks.get(p))
                    .copied()
                    .unwrap_or(usize::MAX)
            });
        }
        // Unassociated threads follow every listed project, including empty projects.
        if let Some(index) = groups.iter().position(|(id, _, _)| id.is_none()) {
            let loose = groups.remove(index);
            groups.push(loose);
        }
        for (project, name, sessions) in groups {
            if unfocused {
                result.push(Row::Project(id.clone(), project.clone(), name));
            }
            if !search
                && terms.is_empty()
                && unfocused
                && collapsed.contains(&(id.clone(), project.clone()))
            {
                continue;
            }
            let group = metadata.get(&project.as_deref()).map(|(_, group)| *group);
            append_session_rows(
                &mut result,
                (id.clone(), project),
                sessions,
                preview,
                group,
                expanded,
            );
        }
    }
    result
}

fn append_session_rows(
    rows: &mut Vec<Row>,
    key: (HostId, Option<String>),
    sessions: Vec<usize>,
    preview: Option<Preview>,
    group: Option<&meerkat_protocol::view::HistoryGroup>,
    expanded: &GroupLimits,
) {
    let limit = preview.map_or(sessions.len(), |rule| rule.visible_count(&sessions));
    let count = group.map_or(limit, |group| limit.min(group.preview as usize));
    let total = group.map_or(sessions.len(), |group| {
        sessions.len().max(group.total as usize)
    });
    let hidden = total.saturating_sub(count);
    let requested = expanded.get(&key).copied().unwrap_or_default() as usize;
    let visible = count.max(requested).min(sessions.len());
    rows.extend(sessions.into_iter().take(visible).map(Row::Session));
    if hidden > 0 {
        let remaining = total - visible;
        let next_limit = (remaining > 0).then(|| {
            let page_size = match preview {
                Some(Preview::Recent(count)) => count,
                _ => DEFAULT_SIDEBAR_PAGE_SIZE,
            };
            u32::try_from(visible.saturating_add(page_size)).unwrap_or(u32::MAX)
        });
        rows.push(Row::More(key.0, key.1, remaining, next_limit));
    }
}

fn history_query_pending(view: &Conversation, slot: &crate::hosts::HostSlot) -> bool {
    slot.connection_state == meerkat_client::ConnectionState::Connected
        && view
            .history_query_bases
            .get(&slot.host_id)
            .is_some_and(|base| {
                slot.read_model.snapshot().is_some_and(|(_, cached)| {
                    cached.error.is_none()
                        && base.ptr_eq(&std::sync::Arc::downgrade(&cached.payload))
                })
            })
}

type RenderHistoryRow = Rc<dyn Fn(usize, &mut Window, &mut App) -> AnyElement>;

struct SidebarRow {
    _owner_updates: Subscription,
    index: usize,
    render_row: RenderHistoryRow,
}

impl Render for SidebarRow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        (self.render_row)(self.index, window, cx)
    }
}

impl SidebarRow {
    fn element<T: 'static>(
        index: usize,
        render_row: &RenderHistoryRow,
        owner: &Entity<T>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        window.with_global_id(("sidebar-row", index).into(), |id, window| {
            // Store the view without forwarding its animation notifications to Conversation.
            window.with_element_state(id, |previous: Option<Entity<Self>>, _| {
                let row = if let Some(row) = previous {
                    row.update(cx, |row, _| row.render_row = render_row.clone());
                    row
                } else {
                    cx.new(|cx| Self {
                        _owner_updates: cx.observe(owner, |_, _, cx| cx.notify()),
                        index,
                        render_row: render_row.clone(),
                    })
                };
                let element = row
                    .clone()
                    .cached(StyleRefinement::default().w_full().h(HISTORY_ROW_HEIGHT));
                (element.into_any_element(), row)
            })
        })
    }
}

fn list(view: &Conversation, search: bool, cx: &mut Context<Conversation>) -> AnyElement {
    let rows = if search {
        view.search_rows.clone()
    } else {
        view.sidebar_rows.clone()
    };
    let sessions = view.history.clone();
    let collapsed = view.history_collapsed.clone();
    let searching = !view.state.session_query.trim().is_empty();
    let local_hosts: HashSet<_> = view
        .state
        .scoped_hosts()
        .into_iter()
        .filter_map(|h| h.id)
        .filter(|h| !view.state.is_remote_host(h))
        .collect();
    let selected = view.state.chat.selection.clone();
    let search_index = view.state.quick_open.as_ref().map(|open| open.selected);
    let commands = search
        && view
            .state
            .quick_open
            .as_ref()
            .is_some_and(|open| open.tab == SearchTab::Commands);
    let recent = search
        && view
            .state
            .quick_open
            .as_ref()
            .is_some_and(|open| open.tab == SearchTab::Recent);
    let workspace = if search {
        view.state
            .quick_open
            .as_ref()
            .is_some_and(|open| open.tab == SearchTab::Workspaces)
    } else {
        view.state.sidebar_workspaces
    };
    let workspace_host_names: HashMap<_, _> = view
        .search_filter
        .as_ref()
        .and_then(|filter| filter.workspace.as_ref())
        .filter(|_| search && workspace)
        .into_iter()
        .flat_map(|filter| filter.hosts.iter())
        .map(|(id, name, _)| (id.clone(), SharedString::from(name.clone())))
        .collect();
    let entity = cx.weak_entity();
    let scroll = if search {
        &view.search_scroll
    } else {
        &view.history_scroll
    };
    if rows.is_empty() {
        let locale = view.state.locale();
        if view
            .state
            .hosts
            .listed()
            .any(|slot| history_query_pending(view, slot))
        {
            return div()
                .flex_1()
                .p_3()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(locale.text("Loading sessions…", "正在加载会话…"))
                .into_any_element();
        }
        if search && search_has_more(view) {
            return div()
                .flex_1()
                .p_3()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(locale.text("No matches in loaded sessions", "已加载的会话中没有匹配项"))
                .into_any_element();
        }
        if workspace {
            return div()
                .flex_1()
                .p_3()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(if search {
                    locale.text("No matching threads", "没有匹配的会话")
                } else {
                    match view.state.active_project_workspace() {
                        None => locale.text(
                            "Create a workspace to organize projects from your Hosts.",
                            "创建工作区，把不同 Host 上的项目放在一起。",
                        ),
                        Some(workspace) if workspace.projects().is_empty() => locale
                            .text("Add a project to this workspace.", "为这个工作区添加项目。"),
                        Some(_) => locale.text("No matching threads", "没有匹配的会话"),
                    }
                })
                .into_any_element();
        }
        let host = view
            .state
            .scoped_hosts()
            .into_iter()
            .next()
            .and_then(|host| host.id);
        let loading = !search
            && host.as_ref().is_some_and(|host| {
                view.state.snapshot(host).is_none()
                    || view.state.history(host).is_some_and(|h| h.first_loading)
            });
        let empty =
            !search && view.state.session_query.is_empty() && view.state.history_focus.is_none();
        return div()
            .flex_1()
            .p_3()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(if commands {
                locale.text("No matching local projects", "没有匹配的本机项目")
            } else if loading {
                locale.text("Loading history…", "正在加载历史…")
            } else if empty {
                locale.text("No Agent threads yet", "暂无 Agent 会话")
            } else if view.state.history_focus.is_some() && !search {
                view.state
                    .locale()
                    .text("No threads in this project yet", "这个项目还没有会话")
            } else {
                view.state
                    .locale()
                    .text("No matching threads", "没有匹配的会话")
            })
            .when(empty && !loading, |body| {
                body.when_some(host, |body, host| {
                    body.child(super::projects::empty_actions(entity.clone(), host, locale))
                })
            })
            .into_any_element();
    }
    let projects: HashMap<_, _> = if recent || workspace || commands {
        HashMap::new()
    } else {
        view.state
            .scoped_hosts()
            .into_iter()
            .filter_map(|h| h.id)
            .flat_map(|host| {
                view.state
                    .listed_projects(&host)
                    .iter()
                    .map(move |p| ((host.clone(), Some(p.id.clone())), p.clone()))
            })
            .collect()
    };
    let locale = view.state.locale();
    let local_host = view.state.hosts.local_id().cloned();
    let reorder = !search && !searching && view.state.filter == crate::session_list::Filter::All;
    let workspace_id = view.state.active_project_workspace().map(|w| w.id());
    let count = rows.len();
    let owner = cx.entity();
    let time = std::cell::OnceCell::new();
    let render_row: RenderHistoryRow = Rc::new(move |index, window, cx| {
        let row = &rows[index];
        let base = div().h(HISTORY_ROW_HEIGHT).flex().items_center().min_w_0();
        match row {
            Row::Workspace(id, label) => base
                .id(SharedString::from(format!("workspace/{id:?}")))
                .px_3()
                .gap_2()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(workspace_icon().size_3p5())
                .child(div().truncate().child(label.clone()))
                .into_any_element(),
            Row::WorkspaceProject(id, name, folded, git_project) => {
                let owner = entity.clone();
                let project_id = *id;
                let icon = ProjectRowIcon::new(git_project.clone(), !*folded);
                base.id(SharedString::from(format!("workspace-project/{id}")))
                    .when_some(workspace_id.filter(|_| reorder), |row, w| {
                        reorder_row(
                            row,
                            ProjectDrag::Workspace(w, project_id),
                            name.clone(),
                            icon.clone(),
                            entity.clone(),
                        )
                    })
                    .w_full()
                    .px_3()
                    .gap_2()
                    .text_xs()
                    .cursor_pointer()
                    .child(icon.render(&entity, window, cx))
                    .child(hover_title(
                        format!("workspace-project-title/{id}").into(),
                        name.clone(),
                        window,
                        cx,
                    ))
                    .on_click(move |_, window, cx| {
                        let _ = owner.update(cx, |view, cx| {
                            if !view.state.session_query.trim().is_empty() {
                                return;
                            }
                            view.dispatch(
                                DesktopAction::ToggleWorkspaceProject(project_id),
                                window,
                                cx,
                            );
                        });
                    })
                    .into_any_element()
            }
            Row::WorkspaceHostGroup(project, host, name) => {
                let owner = entity.clone();
                let action = DesktopAction::ToggleWorkspaceHost(*project, host.clone());
                base.id(SharedString::from(format!(
                    "workspace-host-group/{project}/{host}"
                )))
                .pl_6()
                .gap_2()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(Icon::new(gpui_kit::assets::IconName::Laptop).size_3p5())
                .child(div().truncate().child(name.clone()))
                .cursor_pointer()
                .on_click(move |_, window, cx| {
                    let _ = owner.update(cx, |view, cx| {
                        if view.state.session_query.trim().is_empty() {
                            view.dispatch(action.clone(), window, cx);
                        }
                    });
                })
                .into_any_element()
            }
            Row::WorkspaceHost(host) => {
                host.render(base, &entity, local_host.as_ref(), locale, window, cx)
            }
            Row::Host(host, name) => base
                .id(SharedString::from(format!("host/{}", host.as_str())))
                .px_3()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(div().flex_1().truncate().child(name.clone()))
                .child(super::projects::add_button(
                    entity.clone(),
                    host.clone(),
                    locale,
                ))
                .into_any_element(),
            Row::ProjectFiles(host, id, name, path) => {
                let action = DesktopAction::OpenProjectFiles(host.clone(), id.clone());
                let entity = entity.clone();
                let label = locale.text("Browse files", "浏览文件");
                base.child(
                    Button::new(SharedString::from(format!("browse-files/{id}")))
                        .small()
                        .ghost()
                        .selected(search_index == Some(index))
                        .w_full()
                        .justify_start()
                        .icon(IconName::Folder)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(format!("{label} · {name}")),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .max_w(px(160.))
                                .truncate()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(path.clone()),
                        )
                        .tooltip(path.clone())
                        .on_click(move |_, window, cx| {
                            let _ = entity
                                .update(cx, |view, cx| view.dispatch(action.clone(), window, cx));
                        }),
                )
                .into_any_element()
            }
            Row::Project(host, project, name) => {
                let key = (host.clone(), project.clone());
                let project = projects.get(&key);
                project_row(
                    &entity,
                    ProjectHeader {
                        key: &key,
                        name: name.clone(),
                        project,
                        reorder,
                        local: local_hosts.contains(host),
                        open: !collapsed.contains(&key) || search || searching,
                        search,
                    },
                    locale,
                    window,
                    cx,
                )
            }
            Row::More(host, project, hidden, next_limit) => {
                let key = (host.clone(), project.clone());
                let entity = entity.clone();
                let next_limit = *next_limit;
                let label = if next_limit.is_none() {
                    locale.text("Show less", "收起").to_owned()
                } else if locale == meerkat_presentation::language::Locale::Chinese {
                    format!("显示更多（{hidden}）")
                } else {
                    format!("Show more ({hidden})")
                };
                base.child(
                    Button::new(SharedString::from(format!("more/{host:?}/{project:?}")))
                        .small()
                        .ghost()
                        .ml(px(24.))
                        .text_color(cx.theme().muted_foreground)
                        .label(label)
                        .on_click(move |_, _, cx| {
                            let _ = entity.update(cx, |view, cx| {
                                if let Some(limit) = next_limit {
                                    view.history_limits.insert(key.clone(), limit);
                                } else {
                                    view.history_limits.remove(&key);
                                }
                                view.history_filter = None;
                                view.send_commands();
                                view.refresh_history_rows();
                                cx.notify();
                            });
                        }),
                )
                .into_any_element()
            }
            Row::Session(i) | Row::WorkspaceSession(i, _) => {
                let session = &sessions[*i];
                let selection = session.selection.clone();
                let id = match row {
                    Row::WorkspaceSession(_, workspace) => {
                        format!("workspace/{workspace}/{}", selection_id(&selection)).into()
                    }
                    _ => selection_id(&selection),
                };
                let active = if search {
                    search_index == Some(index)
                } else {
                    selected.as_ref() == Some(&selection)
                };
                let entity = entity.clone();
                let hover = window.use_keyed_state(
                    SharedString::from(format!("session-hover/{search}/{id}")),
                    cx,
                    |_, _| None::<Instant>,
                );
                let started = *hover.read(cx);
                let &(now, utc_offset) = time
                    .get_or_init(|| (SystemTime::now(), meerkat_presentation::time::utc_offset()));
                let age = meerkat_presentation::time::relative(
                    now,
                    UNIX_EPOCH + Duration::from_millis(session.updated_ms.max(0) as u64),
                    utc_offset,
                    locale,
                );
                let hover_fill = super::surface_overlay(cx, 0.10);
                let selected_fill = super::surface_overlay(cx, 0.16);
                let open_entity = entity.clone();
                let row_selection = selection.clone();
                let row = Button::new(id.clone())
                    .custom(
                        ButtonCustomVariant::new(cx)
                            .foreground(cx.theme().sidebar_foreground)
                            .hover(if active { selected_fill } else { hover_fill })
                            .active(selected_fill),
                    )
                    .h(HISTORY_ROW_HEIGHT)
                    .border_0()
                    .py_0()
                    .w_full()
                    .min_w_0()
                    .justify_start()
                    .tooltip(session_row_tooltip(session, &age, locale))
                    .tooltip_placement(Placement::Right)
                    .accessibility_label(session.title.clone())
                    .rounded(px(7.))
                    .pl(if workspace && !search {
                        px(36.)
                    } else if recent {
                        px(12.)
                    } else {
                        px(24.)
                    })
                    .pr_3()
                    .gap_2()
                    .cursor_pointer()
                    // Custom variant normal colors are mixed with transparent
                    // by the kit; explicit background preserves the selected alpha.
                    .when(active, |row| row.bg(selected_fill))
                    .child(super::agent_icon(session.provider, 14.))
                    .child(session_title(session.title.clone(), started, cx))
                    .when(session.view_only, |row| {
                        row.child(
                            Icon::new(IconName::Eye)
                                .size(px(14.))
                                .text_color(cx.theme().muted_foreground),
                        )
                    })
                    .when(
                        session.status == crate::session_list::Status::Running,
                        |row| {
                            row.child(if window.is_visible() {
                                Spinner::new()
                                    .icon(IconName::LoaderCircle)
                                    .ease(|progress| progress)
                                    .with_size(px(12.))
                                    .color(cx.theme().muted_foreground)
                                    .into_any_element()
                            } else {
                                Icon::new(IconName::LoaderCircle)
                                    .size(px(12.))
                                    .text_color(cx.theme().muted_foreground)
                                    .into_any_element()
                            })
                        },
                    )
                    .when(recent || (workspace && search), |row| {
                        row.child(
                            div()
                                .max_w(px(140.))
                                .truncate()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(
                                    workspace_host_names
                                        .get(&session.host)
                                        .unwrap_or(&session.host_name)
                                        .clone(),
                                ),
                        )
                    })
                    .on_click(move |event, window, cx| {
                        let _ = open_entity.update(cx, |view, cx| {
                            if search {
                                view.dispatch(
                                    DesktopAction::SelectQuickOpen(row_selection.clone(), None),
                                    window,
                                    cx,
                                );
                            } else {
                                view.history_focus.focus(window, cx);
                                view.dispatch(
                                    DesktopAction::Select(row_selection.clone()),
                                    window,
                                    cx,
                                );
                                if event.click_count() == 2 {
                                    view.dispatch(DesktopAction::PinTab, window, cx);
                                }
                            }
                        });
                    });
                base.id(SharedString::from(format!("session-hover/{id}")))
                    .w_full()
                    .on_hover(move |inside, window, cx| {
                        hover.update(cx, |started, _| {
                            *started = inside.then(Instant::now);
                        });
                        window.refresh();
                    })
                    .child(div().flex_1().min_w_0().child(row))
                    .when(search, |row| {
                        row.children(search_pane_buttons(&entity, &selection, &id, locale))
                    })
                    .into_any_element()
            }
        }
    });
    let list = uniform_list(
        if search {
            "search-results"
        } else {
            "history-results"
        },
        count,
        move |range, window, cx| {
            range
                .map(|index| {
                    // Cached prepaint replays drawing and hitboxes, but not accessibility nodes.
                    if search || window.is_a11y_active() {
                        render_row(index, window, cx)
                    } else {
                        SidebarRow::element(index, &render_row, &owner, window, cx)
                    }
                })
                .collect()
        },
    )
    .when(!search, |list| {
        list.px_2().with_fixed_item_height(HISTORY_ROW_HEIGHT)
    })
    .track_scroll(scroll)
    .flex_1()
    .min_h_0();
    div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .child(list)
        .child(Scrollbar::vertical(scroll).when(!search, |bar| {
            bar.styles(|style| style.thumb(|thumb| thumb.inset(px(0.))))
        }))
        .into_any_element()
}

pub(super) fn source_label(
    source: &SessionSourceInfo,
    locale: meerkat_presentation::language::Locale,
) -> String {
    match source.category {
        SessionSourceCategory::ThirdParty => format!(
            "{} ({})",
            source.display_name,
            locale.text("Third-party", "第三方")
        ),
        SessionSourceCategory::Meerkat | SessionSourceCategory::Official => {
            source.display_name.clone()
        }
    }
}

fn session_row_tooltip(
    session: &super::HistoryRow,
    age: &str,
    locale: meerkat_presentation::language::Locale,
) -> String {
    let mut text = session.title.to_string();
    if session.view_only {
        text.push_str(locale.text(" · View only", " · 只读"));
    }
    text.push('\n');
    if let Some(source) = &session.source {
        text.push_str(&source_label(source, locale));
        text.push_str(" · ");
    }
    text.push_str(age);
    text
}

fn search_pane_buttons(
    entity: &WeakEntity<Conversation>,
    selection: &crate::state::Selection,
    id: &str,
    locale: meerkat_presentation::language::Locale,
) -> [Button; 2] {
    use crate::state::Side;
    use gpui_kit::assets::IconName;
    [
        (
            "right",
            Side::Right,
            IconName::Columns2,
            locale.text("Open to the right", "在右侧打开"),
        ),
        (
            "below",
            Side::Bottom,
            IconName::Rows2,
            locale.text("Open below", "在下方打开"),
        ),
    ]
    .map(|(key, side, icon, label)| {
        let entity = entity.clone();
        let selection = selection.clone();
        Button::new(SharedString::from(format!("{id}/{key}")))
            .xsmall()
            .ghost()
            .icon(icon)
            .tooltip(label)
            .accessibility_label(label)
            .on_click(move |_, window, cx| {
                let _ = entity.update(cx, |view, cx| {
                    view.dispatch(
                        DesktopAction::SelectQuickOpen(selection.clone(), Some(side)),
                        window,
                        cx,
                    );
                });
            })
    })
}

pub(super) fn toggle_projects(
    view: &mut Conversation,
    keys: Vec<(HostId, Option<String>)>,
    cx: &mut Context<Conversation>,
) {
    if keys.iter().all(|key| view.history_collapsed.contains(key)) {
        for key in keys {
            view.history_collapsed.remove(&key);
        }
    } else {
        view.history_collapsed.extend(keys);
    }
    view.history_filter = None;
    view.send_commands();
    view.refresh_history_rows();
    cx.notify();
}

fn title_scroll_offset(overflow: f32, elapsed: f64) -> f32 {
    if overflow <= 0. {
        return 0.;
    }
    let travel = f64::from(overflow) / 30.;
    let phase = elapsed.rem_euclid(2. * (travel + 1.));
    let offset = if phase < travel + 1. {
        ((phase - 1.).max(0.) * 30.) as f32
    } else {
        overflow - ((phase - travel - 2.).max(0.) * 30.) as f32
    };
    offset.clamp(0., overflow)
}

pub(super) fn hover_title(
    id: SharedString,
    title: SharedString,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let hover = window.use_keyed_state(id.clone(), cx, |_, _| None::<Instant>);
    let started = *hover.read(cx);
    session_title(title, started, cx)
        .id(id)
        .on_hover(move |inside, window, cx| {
            hover.update(cx, |started, _| *started = inside.then(Instant::now));
            window.refresh();
        })
}

fn session_title(title: SharedString, started: Option<Instant>, cx: &App) -> Div {
    let started = started.filter(|_| !cx.reduce_motion());
    let title: SharedString = if title.contains(['\n', '\r']) {
        title.replace(['\n', '\r'], " ").into()
    } else {
        title
    };
    // Use the same line box and glyph origin for the idle, hover-delay and scrolling frames.
    div().flex_1().min_w_0().text_sm().child(
        canvas(
            move |bounds, window, cx| {
                let style = window.text_style();
                let font_size = style.font_size.to_pixels(window.rem_size());
                let runs = [TextRun {
                    len: title.len(),
                    font: style.font(),
                    color: style.color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }];
                let mut line =
                    window
                        .text_system()
                        .shape_line(title.clone(), font_size, &runs, None);
                let overflow = f32::from((line.width - bounds.size.width).max(px(0.)));
                let offset = started.map_or(0., |start| {
                    title_scroll_offset(overflow, start.elapsed().as_secs_f64())
                });
                if overflow > 0. && offset == 0. {
                    let (short, runs) = cx
                        .text_system()
                        .line_wrapper(style.font(), font_size)
                        .truncate_line(title, bounds.size.width, "…", &runs, TruncateFrom::End);
                    line = window
                        .text_system()
                        .shape_line(short, font_size, &runs, None);
                }
                (line, offset, overflow > 0. && started.is_some())
            },
            move |bounds, (line, offset, animate), window, cx| {
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    let _ = line.paint(
                        bounds.origin - point(px(offset), px(0.)),
                        bounds.size.height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                });
                if animate && window.is_visible() {
                    window.request_animation_frame();
                }
            },
        )
        .w_full()
        .h(px(20.)),
    )
}

#[derive(Clone, PartialEq)]
enum ProjectDrag {
    Host(HostId, String),
    Workspace(u64, u64),
}

impl ProjectDrag {
    fn accepts(&self, other: &Self) -> bool {
        self != other
            && match (self, other) {
                (Self::Host(a, _), Self::Host(b, _)) => a == b,
                (Self::Workspace(a, _), Self::Workspace(b, _)) => a == b,
                _ => false,
            }
    }
}

#[derive(Clone)]
struct ProjectRowIcon {
    git_project: Option<(HostId, String)>,
    fallback: IconName,
}

impl ProjectRowIcon {
    fn new(git_project: Option<(HostId, String)>, open: bool) -> Self {
        Self {
            git_project,
            fallback: if open {
                IconName::FolderOpen
            } else {
                IconName::Folder
            },
        }
    }

    fn render(
        &self,
        owner: &WeakEntity<Conversation>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        if let Some(key) = &self.git_project {
            super::projects::github::project_icon(
                owner,
                key.clone(),
                self.fallback.clone(),
                window,
                cx,
            )
        } else {
            Icon::new(self.fallback.clone())
                .size_3p5()
                .flex_none()
                .text_color(cx.theme().muted_foreground)
                .into_any_element()
        }
    }
}

struct ProjectDragLabel {
    name: SharedString,
    icon: ProjectRowIcon,
    owner: WeakEntity<Conversation>,
}
impl Render for ProjectDragLabel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .rounded_md()
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .border_1()
            .border_color(cx.theme().border)
            .flex()
            .items_center()
            .gap_1p5()
            .child(self.icon.render(&self.owner, window, cx))
            .child(self.name.clone())
    }
}

fn reorder_row(
    row: Stateful<Div>,
    target: ProjectDrag,
    name: SharedString,
    icon: ProjectRowIcon,
    owner: WeakEntity<Conversation>,
) -> Stateful<Div> {
    use meerkat::config::project_workspaces::Edit;
    let preview_owner = owner.clone();
    let hover = target.clone();
    let bounds = std::rc::Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
    let measured = bounds.clone();
    let hovered = bounds.clone();
    row.relative()
        .child(
            canvas(move |bounds, _, _| measured.set(bounds), |_, (), _, _| {})
                .absolute()
                .inset_0(),
        )
        .on_drag(target.clone(), move |_, _, _, cx| {
            cx.new(|_| ProjectDragLabel {
                name: name.clone(),
                icon: icon.clone(),
                owner: preview_owner.clone(),
            })
        })
        .drag_over::<ProjectDrag>(move |style, source, window, cx| {
            if hover.accepts(source) {
                let style = style.border_color(cx.theme().primary);
                if window.mouse_position().y >= hovered.get().center().y {
                    style.border_b_2()
                } else {
                    style.border_t_2()
                }
            } else {
                style
            }
        })
        .on_drop(move |source: &ProjectDrag, window, cx| {
            if !target.accepts(source) {
                return;
            }
            let after = window.mouse_position().y >= bounds.get().center().y;
            let _ = owner.update(cx, |view, cx| {
                let edit = match (source, &target) {
                    (ProjectDrag::Host(host, source), ProjectDrag::Host(_, target)) => {
                        let mut order: Vec<_> = view
                            .sidebar_rows
                            .iter()
                            .filter_map(|row| match row {
                                Row::Project(h, Some(p), _) if h == host => Some(p.clone()),
                                _ => None,
                            })
                            .collect();
                        let Some(from) = order.iter().position(|p| p == source) else {
                            return;
                        };
                        let Some(to) = order.iter().position(|p| p == target) else {
                            return;
                        };
                        let moved = order.remove(from);
                        order.insert(to + usize::from(after) - usize::from(from < to), moved);
                        Edit::HostOrder(host.clone(), order)
                    }
                    (
                        ProjectDrag::Workspace(workspace, source),
                        ProjectDrag::Workspace(_, target),
                    ) => Edit::MoveProject {
                        workspace: *workspace,
                        source: *source,
                        target: *target,
                        after,
                    },
                    _ => return,
                };
                view.history_filter = None;
                view.dispatch(DesktopAction::EditProjectWorkspace(edit), window, cx);
                if let Some(error) = view.state.project_workspace_error.clone() {
                    view.state.system_error = Some(error);
                    cx.notify();
                }
            });
        })
}

struct ProjectHeader<'a> {
    reorder: bool,
    key: &'a (meerkat_protocol::view::HostId, Option<String>),
    name: SharedString,
    project: Option<&'a meerkat_protocol::view::DesktopProject>,
    local: bool,
    open: bool,
    search: bool,
}

fn project_row(
    entity: &WeakEntity<Conversation>,
    header: ProjectHeader<'_>,
    locale: meerkat_presentation::language::Locale,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let ProjectHeader {
        reorder,
        key,
        name,
        project,
        local,
        open,
        search,
    } = header;
    let id = format!(
        "project/{}/{}",
        key.0.as_str(),
        key.1.as_deref().unwrap_or_default()
    );
    let gone = project
        .is_some_and(|p| p.availability == meerkat_protocol::view::ProjectAvailability::Missing);
    let icon = ProjectRowIcon::new(
        project
            .filter(|p| p.git)
            .map(|p| (key.0.clone(), p.id.clone())),
        open,
    );
    let toggle_entity = entity.clone();
    let toggle_key = key.clone();
    let mut row = div()
        .id(SharedString::from(id.clone()))
        .when_some(project.filter(|_| reorder), |row, p| {
            reorder_row(
                row,
                ProjectDrag::Host(key.0.clone(), p.id.clone()),
                name.clone(),
                icon.clone(),
                entity.clone(),
            )
        })
        .group("history-project")
        .h(HISTORY_ROW_HEIGHT)
        .w_full()
        .when(!search, |row| row.pl_2())
        .flex()
        .items_center()
        .min_w_0()
        .rounded_md()
        .hover(|style| style.bg(super::surface_overlay(cx, 0.10)))
        .active(|style| style.bg(super::surface_overlay(cx, 0.16)))
        .child(
            Button::new(SharedString::from(format!("{id}/toggle")))
                .small()
                // The project row owns feedback, avoiding a second opaque fill.
                .custom(ButtonCustomVariant::new(cx).foreground(cx.theme().sidebar_foreground))
                .flex_1()
                .min_w_0()
                .accessibility_label(name.clone())
                .child(
                    div()
                        .flex()
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .gap_1p5()
                        .child(icon.render(entity, window, cx))
                        .child(hover_title(format!("{id}/title").into(), name, window, cx)),
                )
                .when_some(project, |button, p| button.tooltip(plain_path(&p.path)))
                .on_click(move |_, window, cx| {
                    let _ = toggle_entity.update(cx, |view, cx| {
                        if search {
                            if let Some(project) = &toggle_key.1 {
                                view.focus_history_project(
                                    true,
                                    Some((toggle_key.0.clone(), project.clone())),
                                    window,
                                    cx,
                                );
                            }
                        } else {
                            toggle_projects(view, vec![toggle_key.clone()], cx);
                        }
                    });
                }),
        );
    if let Some(project) = project {
        let focus_entity = entity.clone();
        let focus_key = (key.0.clone(), project.id.clone());
        let focus_handle = window
            .use_keyed_state(
                SharedString::from(format!("{id}/focus-state")),
                cx,
                |_, cx| cx.focus_handle(),
            )
            .read(cx)
            .clone();
        row = row.child(
            div()
                .opacity(if focus_handle.is_focused(window) {
                    1.
                } else {
                    0.
                })
                .group_hover("history-project", |style| style.opacity(1.))
                .child(
                    Button::new(SharedString::from(format!("{id}/focus")))
                        .track_focus(&focus_handle)
                        .xsmall()
                        .ghost()
                        .icon(gpui_kit::assets::IconName::Focus)
                        .tooltip(locale.text("List only this project", "只列这个项目"))
                        .on_click(move |_, window, cx| {
                            let _ = focus_entity.update(cx, |view, cx| {
                                view.focus_history_project(
                                    search,
                                    Some(focus_key.clone()),
                                    window,
                                    cx,
                                )
                            });
                        }),
                ),
        );
        if gone {
            row = row.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(locale.text("Folder deleted", "目录已删除")),
            );
        }
        let menu_entity = entity.clone();
        let host = key.0.clone();
        let menu_project = project.clone();
        row = row.child(
            Button::new(SharedString::from(format!("{id}/more")))
                .xsmall()
                .ghost()
                .icon(IconName::Ellipsis)
                .tooltip(locale.text("More", "更多"))
                .dropdown_menu(move |menu, window, cx| {
                    super::topbar::hold_sidebar_menu(&menu_entity, window, cx);
                    super::projects::project_menu(
                        menu,
                        &menu_entity,
                        &host,
                        &menu_project,
                        local,
                        locale,
                    )
                }),
        );
        if !gone {
            let entity = entity.clone();
            let host = key.0.clone();
            let project_id = project.id.clone();
            row = row.child(
                Button::new(SharedString::from(format!("{id}/new")))
                    .xsmall()
                    .ghost()
                    .icon(IconName::Plus)
                    .tooltip(locale.text("New Thread in this project", "在本项目中新建会话"))
                    .on_click(move |_, window, cx| {
                        let _ = entity.update(cx, |view, cx| {
                            view.dispatch(
                                DesktopAction::NewProjectSession(host.clone(), project_id.clone()),
                                window,
                                cx,
                            )
                        });
                    }),
            );
        }
        let entity = entity.clone();
        let host = key.0.clone();
        let project = project.clone();
        return row
            .context_menu(move |menu, window, cx| {
                super::topbar::hold_sidebar_menu(&entity, window, cx);
                super::projects::project_menu(menu, &entity, &host, &project, local, locale)
            })
            .into_any_element();
    }
    row.into_any_element()
}

fn filter_chip(label: impl Into<SharedString>, project: bool, remove: Button, cx: &App) -> Div {
    let accent = cx.theme().primary;
    div()
        .flex()
        .items_center()
        .min_w_0()
        .gap_1()
        .pl_1p5()
        .pr_0p5()
        .py_0p5()
        .rounded_md()
        .bg(accent.opacity(0.15))
        .text_color(accent)
        .text_xs()
        .when(project, |chip| {
            chip.child(Icon::new(IconName::Folder).size_3().flex_none())
        })
        .child(div().min_w_0().truncate().child(label.into()))
        .child(remove)
}

fn filter_remove_button(id: &'static str, label: &'static str, cx: &App) -> Button {
    let accent = cx.theme().primary;
    Button::new(id)
        .with_size(px(16.))
        .rounded(px(8.))
        .custom(
            ButtonCustomVariant::new(cx)
                .color(accent.opacity(0.22))
                .foreground(accent)
                .hover(accent.opacity(0.35))
                .active(accent.opacity(0.45)),
        )
        .icon(IconName::Close)
        .accessibility_label(label)
        .tooltip(label)
}

fn project_filter(
    view: &Conversation,
    search: bool,
    cx: &mut Context<Conversation>,
) -> Option<Div> {
    let filter = if search {
        view.state.quick_open.as_ref()?.project.as_ref()
    } else {
        view.state.history_focus.as_ref()
    }?;
    let title = view
        .state
        .listed_projects(&filter.0)
        .iter()
        .find(|p| p.id == filter.1)
        .map_or(filter.1.as_str(), |p| p.name.as_str());
    let label = view
        .state
        .locale()
        .text("Clear project filter", "清除项目筛选");
    let remove =
        filter_remove_button("clear-project-filter", label, cx).on_click(cx.listener(
            move |view, _, window, cx| view.focus_history_project(search, None, window, cx),
        ));
    Some(filter_chip(title.to_owned(), true, remove, cx).when(search, |chip| chip.max_w(rems(7.))))
}

fn filter_chips(view: &Conversation, search: bool, cx: &mut Context<Conversation>) -> Option<Div> {
    use crate::session_list::Filter;
    let filter = view.state.filter;
    let locale = view.state.locale();
    let status = (filter != Filter::All).then(|| {
        let id = if search {
            "clear-search-status"
        } else {
            "clear-history-status"
        };
        let label = locale.text("Clear status filter", "清除状态筛选");
        let remove = filter_remove_button(id, label, cx).on_click(cx.listener(
            move |view, _, window, cx| {
                view.dispatch(DesktopAction::SetFilter(Filter::All), window, cx);
                let input = if search {
                    &view.search_input
                } else {
                    &view.history_input
                };
                input.update(cx, |input, cx| input.focus(window, cx));
            },
        ));
        filter_chip(
            crate::ui_support::sidebar::filter_label(filter, locale),
            false,
            remove,
            cx,
        )
        .max_w(rems(7.))
    });
    let project = (search || !view.state.sidebar_workspaces)
        .then(|| project_filter(view, search, cx))
        .flatten();
    (status.is_some() || project.is_some()).then(|| {
        div()
            .flex()
            .items_center()
            .gap_1()
            .children(status)
            .children(project)
    })
}

fn clear_filter_on_backspace(
    view: &mut Conversation,
    search: bool,
    window: &mut Window,
    cx: &mut Context<Conversation>,
) {
    let (input, project) = if search {
        let Some(open) = view
            .state
            .quick_open
            .as_ref()
            .filter(|open| open.tab == SearchTab::History)
        else {
            cx.propagate();
            return;
        };
        (&view.search_input, open.project.is_some())
    } else {
        (
            &view.history_input,
            !view.state.sidebar_workspaces && view.state.history_focus.is_some(),
        )
    };
    let input = input.read(cx);
    if !input.value().is_empty() || !input.focus_handle(cx).is_focused(window) {
        cx.propagate();
    } else if project {
        view.focus_history_project(search, None, window, cx);
    } else if view.state.filter != crate::session_list::Filter::All {
        view.dispatch(
            DesktopAction::SetFilter(crate::session_list::Filter::All),
            window,
            cx,
        );
    } else {
        cx.propagate();
    }
}

impl Conversation {
    pub(super) fn select_sidebar_view(
        &mut self,
        workspaces: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.sidebar_workspaces != workspaces {
            if self.history_input.read(cx).value().starts_with('/') {
                self.clear_history_query(window, cx);
            }
            self.history_scroll.scroll_to_item(0, ScrollStrategy::Top);
            self.dispatch(DesktopAction::SetSidebarWorkspaces(workspaces), window, cx);
        }
    }
}

pub(super) fn sidebar_view_picker(
    view: &Conversation,
    cx: &mut Context<Conversation>,
) -> Stateful<Div> {
    let locale = view.state.locale();
    let buttons = div().flex().items_center().p_0p5().children(
        [
            (
                false,
                "sidebar-projects",
                locale.text("Projects", "项目"),
                Icon::new(IconName::Folder),
            ),
            (
                true,
                "sidebar-workspaces",
                locale.text("Workspaces", "工作区"),
                workspace_icon(),
            ),
        ]
        .map(|(workspace, id, label, icon)| {
            super::topbar::picker_button(id, icon, label, cx)
                .tooltip_with_action(
                    label,
                    &super::WorkspaceCommand::SidebarView(workspace),
                    Some("MeerkatWorkspace"),
                )
                .selected(view.state.sidebar_workspaces == workspace)
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.select_sidebar_view(workspace, window, cx);
                }))
        }),
    );
    super::topbar::control_surface("sidebar-view-switch-surface").child(buttons)
}

pub(super) const SIDEBAR_WIDTH: f32 = 264.;

pub(super) fn sidebar(view: &Conversation, window: &Window, cx: &mut Context<Conversation>) -> Div {
    let locale = view.state.locale();
    let hosts = view.state.used_hosts();
    let scope = view.state.host_scope();
    let focused = view
        .history_input
        .read(cx)
        .focus_handle(cx)
        .is_focused(window);
    let query_empty = view.history_input.read(cx).value().is_empty();
    let prefix = Icon::new(IconName::Search)
        .size_3p5()
        .text_color(super::color(super::palette(cx).faint));
    let suffix = if query_empty {
        div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(if cfg!(target_os = "macos") {
                "⌘K"
            } else {
                "Ctrl+K"
            })
            .into_any_element()
    } else {
        Button::new("clear-history-query")
            .xsmall()
            .ghost()
            .icon(IconName::CircleX)
            .tooltip_with_action(
                locale.text("Clear search", "清空搜索"),
                &super::WorkspaceCommand::HistoryCancel,
                Some("MeerkatHistory"),
            )
            .on_click(cx.listener(|view, _, window, cx| {
                view.clear_history_query(window, cx);
                view.history_input
                    .update(cx, |input, cx| input.focus(window, cx));
            }))
            .into_any_element()
    };
    let scoped = view.state.scoped_hosts();
    let heading = if hosts.len() > 1 {
        scoped
            .first()
            .filter(|_| !matches!(scope, HostScope::All))
            .map(|host| host.name.clone())
            .unwrap_or_else(|| locale.text("All Hosts", "全部主机").into())
    } else {
        locale.text("Projects", "项目").into()
    };
    let refreshing = view.state.hosts.listed().any(|slot| {
        view.state
            .history(&slot.host_id)
            .is_some_and(|h| h.refreshing)
    });
    div()
        .relative()
        .track_focus(&view.history_focus)
        .key_context("MeerkatHistory")
        // The input engine propagates Backspace only when it has nothing to delete.
        .on_action(
            cx.listener(|view, _: &gpui_kit::base::input::Backspace, window, cx| {
                clear_filter_on_backspace(view, false, window, cx);
            }),
        )
        .w(px(SIDEBAR_WIDTH))
        .h_full()
        .min_h_0()
        .flex_none()
        .flex()
        .flex_col()
        .bg(super::sidebar_fill(cx))
        .text_color(cx.theme().sidebar_foreground)
        .border_r_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .relative()
                .px_3()
                .pb_1p5()
                .child(
                    Input::new(&view.history_input)
                        .appearance(false)
                        .prefix(prefix)
                        .suffix(suffix)
                        .px_2()
                        .py_0()
                        .rounded_md()
                        .text_size(rems(13. / 16.))
                        .border_1()
                        .border_color(if focused {
                            cx.theme().input
                        } else {
                            cx.theme().border
                        })
                        .bg(super::color(super::palette(cx).field)),
                )
                .children(command_popup(view, false, cx)),
        )
        .children(filter_chips(view, false, cx).map(|chips| chips.mx_3().pb_1p5()))
        .when(view.state.sidebar_workspaces, |sidebar| {
            sidebar.child(super::project_workspaces::sidebar_controls(view, cx))
        })
        .when(!view.state.sidebar_workspaces, |sidebar| {
            sidebar.child(
                div()
                    .pl_4()
                    .pr_3()
                    .h_7()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(heading),
                    )
                    .when(!matches!(scope, HostScope::All), |head| {
                        head.children(scoped.first().and_then(|host| host.id.clone()).map(|host| {
                            super::projects::add_button(cx.weak_entity(), host, locale)
                        }))
                    })
                    .child(
                        Button::new("refresh-history")
                            .xsmall()
                            .ghost()
                            .icon(IconName::RefreshCw)
                            .loading(refreshing)
                            .disabled(refreshing)
                            .tooltip(locale.text("Refresh", "刷新"))
                            .on_click(cx.listener(|view, _, window, cx| {
                                view.dispatch(DesktopAction::RefreshHistory, window, cx)
                            })),
                    ),
            )
        })
        .when_some(
            view.state
                .project_add_problem()
                .and_then(|asked| crate::operation_text::problem(&asked, locale)),
            |sidebar, problem| {
                sidebar.child(
                    div()
                        .px_3()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(problem),
                )
            },
        )
        .child(list(view, false, cx))
        .when(
            !view.state.sidebar_workspaces && hosts.len() > 1,
            |sidebar| {
                use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
                let entity = cx.weak_entity();
                let current = hosts
                    .iter()
                    .find(|host| scope == HostScope::One(host.key.clone()))
                    .map(|host| host.name.clone())
                    .unwrap_or_else(|| locale.text("All Hosts", "全部主机").into());
                let choices =
                    std::iter::once((HostScope::All, locale.text("All Hosts", "全部主机").into()))
                        .chain(
                            hosts
                                .into_iter()
                                .map(|host| (HostScope::One(host.key), host.name)),
                        )
                        .collect::<Vec<_>>();
                sidebar.child(
                    div()
                        .p_2()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .child(
                            Button::new("history-host-scope")
                                .ghost()
                                .w_full()
                                .label(current)
                                .dropdown_menu_with_anchor(
                                    Anchor::BottomLeft,
                                    move |menu, window, cx| {
                                        super::topbar::hold_sidebar_menu(&entity, window, cx);
                                        choices.iter().fold(menu, |menu, (target, label)| {
                                            let entity = entity.clone();
                                            let target = target.clone();
                                            menu.item(
                                                PopupMenuItem::new(label.clone())
                                                    .checked(scope == target)
                                                    .on_click(move |_, window, cx| {
                                                        let _ = entity.update(cx, |view, cx| {
                                                            view.dispatch(
                                                                DesktopAction::SwitchHost(
                                                                    target.clone(),
                                                                ),
                                                                window,
                                                                cx,
                                                            )
                                                        });
                                                    }),
                                            )
                                        })
                                    },
                                ),
                        ),
                )
            },
        )
}

fn command_popup(
    view: &Conversation,
    search: bool,
    cx: &mut Context<Conversation>,
) -> Option<impl IntoElement> {
    let choices = view.history_commands(search, cx)?;
    let locale = view.state.locale();
    let selected = if search {
        view.search_command_index
    } else {
        view.history_command_index
    }
    .min(choices.len().saturating_sub(1));
    let start = selected.saturating_sub(7);
    Some(
        deferred(
            div()
                .id("history-commands")
                .absolute()
                .top(relative(1.))
                .mt_1()
                .left(px(if search { 0. } else { 12. }))
                .right(px(if search { 0. } else { 12. }))
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().popover)
                .shadow_md()
                .p_1()
                .when(choices.is_empty(), |popup| {
                    popup.child(
                        div()
                            .p_1()
                            .text_sm()
                            .child(locale.text("No matches", "没有匹配项")),
                    )
                })
                .children(choices.into_iter().enumerate().skip(start).take(8).map(
                    |(index, choice)| {
                        div()
                            .id(("history-command", index))
                            .role(Role::Button)
                            .cursor_pointer()
                            .rounded_md()
                            .px_2()
                            .py_1()
                            .text_sm()
                            .truncate()
                            .when(index == selected, |row| row.bg(cx.theme().sidebar_accent))
                            .hover(|row| row.bg(cx.theme().list_hover))
                            .child(if choice.detail.is_empty() {
                                choice.label
                            } else {
                                format!("{} · {}", choice.label, choice.detail)
                            })
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.choose_history_command(search, index, window, cx)
                            }))
                    },
                )),
        )
        .with_priority(2),
    )
}

pub(super) fn search_has_more(view: &Conversation) -> bool {
    let Some(search) = &view.state.quick_open else {
        return false;
    };
    search.tab != SearchTab::Commands
        && view.state.hosts.listed().any(|slot| {
            slot.connection_state == meerkat_client::ConnectionState::Connected
                && !history_query_pending(view, slot)
                && view
                    .history_queries
                    .get(&slot.host_id)
                    .is_some_and(|query| {
                        query
                            .slices
                            .iter()
                            .any(|slice| slice.max_sessions.is_some())
                    })
                && slot
                    .read_model
                    .snapshot()
                    .is_some_and(|(snapshot, _)| snapshot.history_has_more)
        })
}

pub(super) fn center(view: &Conversation, cx: &mut Context<Conversation>) -> Div {
    let locale = view.state.locale();
    let open = view.state.quick_open.as_ref().expect("search is open");
    let field = Input::new(&view.search_input).when_some(
        (open.tab == SearchTab::History)
            .then(|| filter_chips(view, true, cx))
            .flatten(),
        |field, filters| field.prefix(filters),
    );
    let panel =
        div()
            .id("search-center")
            .occlude()
            .relative()
            .key_context("MeerkatSearch")
            .on_action(
                cx.listener(|view, _: &gpui_kit::base::input::Backspace, window, cx| {
                    clear_filter_on_backspace(view, true, window, cx);
                }),
            )
            .w(px(500.))
            .max_w_full()
            .h(px(420.))
            .max_h_full()
            .rounded_lg()
            .shadow_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .flex()
            .flex_col()
            .p_3()
            .gap_2()
            .child(
                div()
                    .relative()
                    .child(field)
                    .children(command_popup(view, true, cx)),
            )
            .child(
                div().flex().gap_1().children(
                    [
                        ("recent", SearchTab::Recent, locale.text("Recent", "最近")),
                        (
                            "history",
                            SearchTab::History,
                            locale.text("History", "历史"),
                        ),
                        (
                            "workspaces",
                            SearchTab::Workspaces,
                            locale.text("Workspaces", "工作区"),
                        ),
                        (
                            "commands",
                            SearchTab::Commands,
                            locale.text("Commands", "命令"),
                        ),
                    ]
                    .map(|(id, tab, label)| {
                        Button::new(id)
                            .ghost()
                            .label(label)
                            .selected(open.tab == tab)
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.open_search(tab, window, cx)
                            }))
                    }),
                ),
            )
            .child(list(view, true, cx))
            .when(search_has_more(view), |panel| {
                panel.child(
                    Button::new("search-more-sessions")
                        .small()
                        .ghost()
                        .label(locale.text("Load more sessions", "加载更多会话"))
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.dispatch(DesktopAction::LoadMoreHistorySearch, window, cx);
                        })),
                )
            })
            .child(
                div()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(locale.text(
                        "↑ ↓ Navigate   ↵ Open   Tab Switch view   Esc Close",
                        "↑ ↓ 导航   ↵ 打开   Tab 切换视图   Esc 关闭",
                    )),
            );
    div()
        .absolute()
        .inset_0()
        .occlude()
        .bg(super::color(super::palette(cx).search_scrim))
        .p_3()
        .flex()
        .justify_center()
        .items_start()
        .pt(px(36.))
        .child(
            div()
                .id("search-backdrop")
                .absolute()
                .inset_0()
                .on_click(cx.listener(|view, _, window, cx| {
                    view.dispatch(DesktopAction::CloseQuickOpen, window, cx);
                    if let Some(focus) = view.search_return_focus.take() {
                        focus.focus(window, cx);
                    }
                })),
        )
        .child(panel)
}

pub(super) fn step(
    rows: &[Row],
    current: Option<usize>,
    direction: i32,
    wrap: bool,
) -> Option<usize> {
    let forward = direction > 0;
    let matches = |index: &usize| rows[*index].is_selectable();
    match (current, forward) {
        (Some(index), true) => (index.saturating_add(1)..rows.len())
            .find(matches)
            .or_else(|| wrap.then(|| (0..rows.len()).find(matches)).flatten()),
        (Some(index), false) => (0..index.min(rows.len()))
            .rev()
            .find(matches)
            .or_else(|| wrap.then(|| (0..rows.len()).rev().find(matches)).flatten()),
        (None, true) => (0..rows.len()).find(matches),
        (None, false) => (0..rows.len()).rev().find(matches),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use meerkat_protocol::view::HostId;

    #[gpui_kit::test]
    fn spinner_frames_only_render_the_dirty_sidebar_row(cx: &mut TestAppContext) {
        use std::cell::RefCell;

        #[derive(Default)]
        struct Fixture {
            version: usize,
            rendered: Rc<RefCell<Vec<(usize, usize, EntityId)>>>,
        }

        impl Render for Fixture {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let owner = cx.entity();
                let version = self.version;
                let rendered = self.rendered.clone();
                let render: RenderHistoryRow = Rc::new(move |index, window, _| {
                    rendered
                        .borrow_mut()
                        .push((index, version, window.current_view()));
                    div().h(HISTORY_ROW_HEIGHT).into_any_element()
                });
                uniform_list("history", 3, move |range, window, cx| {
                    range
                        .map(|index| SidebarRow::element(index, &render, &owner, window, cx))
                        .collect()
                })
                .with_fixed_item_height(HISTORY_ROW_HEIGHT)
                .size_full()
            }
        }

        let size = cx.read(|cx| {
            cx.primary_display()
                .map_or(gpui_kit::DEFAULT_WINDOW_SIZE, |display| {
                    display.default_bounds().size
                })
        });
        let window = cx.open_window(size, |_, _| Fixture::default());
        let (owner, rendered) = cx
            .update_window(window.into(), |view, window, cx| {
                let owner = view.downcast::<Fixture>().unwrap();
                let rendered = owner.read(cx).rendered.clone();
                rendered.borrow_mut().clear();
                window.refresh();
                window.draw(cx).clear(cx);
                (owner, rendered)
            })
            .unwrap();
        let first = rendered.take();
        assert_eq!(first.len(), 3);
        let spinning_row = first[1].2;
        cx.update(|cx| cx.notify(spinning_row));
        cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
        assert_eq!(rendered.take(), vec![(1, 0, spinning_row)]);

        owner.update(cx, |owner, cx| {
            owner.version = 1;
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
        let updated = rendered.take();
        assert_eq!(updated.len(), 3);
        assert!(updated.iter().all(|(_, version, _)| *version == 1));
    }

    #[gpui_kit::test]
    fn fixed_height_history_only_requests_visible_rows_after_jump(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        use std::{cell::RefCell, ops::Range, rc::Rc};

        struct Fixture {
            scroll: UniformListScrollHandle,
            batches: Rc<RefCell<Vec<Range<usize>>>>,
        }

        impl Render for Fixture {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let batches = self.batches.clone();
                uniform_list("history", 10_000, move |range, _, _| {
                    batches.borrow_mut().push(range.clone());
                    range.map(|_| div().h(HISTORY_ROW_HEIGHT)).collect()
                })
                .with_fixed_item_height(HISTORY_ROW_HEIGHT)
                .track_scroll(&self.scroll)
                .size_full()
            }
        }

        let scroll = UniformListScrollHandle::new();
        let batches = Rc::new(RefCell::new(Vec::new()));
        let handle = cx.open_window(size(px(300.), px(120.)), |_, _| Fixture {
            scroll: scroll.clone(),
            batches: batches.clone(),
        });
        cx.update_window(handle.into(), |_, window, cx| {
            for target in [0, 9_000] {
                scroll.scroll_to_item(target, ScrollStrategy::Top);
                batches.borrow_mut().clear();
                window.render_frame(cx);
                let batches = batches.borrow();
                assert_eq!(
                    batches.len(),
                    1,
                    "unexpected sample row or extra visible batch"
                );
                assert_eq!(batches[0].start, target);
                assert!((2..10).contains(&batches[0].len()));
            }
        })
        .unwrap();
    }

    fn build_rows(
        state: &State,
        history: &[super::super::HistoryRow],
        expanded: &GroupLimits,
        collapsed: &HashSet<(HostId, Option<String>)>,
        search: bool,
    ) -> Vec<Row> {
        let preview = (!search)
            .then(|| Preview::sidebar(state, history, 10 * 86_400_000))
            .flatten();
        super::build_rows(state, history, expanded, collapsed, search, preview)
    }

    #[::core::prelude::v1::test]
    fn commands_search_finds_only_available_local_project_files() {
        use crate::state::fixtures as f;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("source");
        let project = f::project(path.to_str().unwrap(), "Atlas");
        let mut missing = f::project(
            root.path().join("missing").to_str().unwrap(),
            "Atlas missing",
        );
        missing.availability = ProjectAvailability::Missing;
        let (mut state, _directory) = f::listing(Vec::new(), vec![project, missing]);
        state.apply(DesktopAction::OpenSearch(SearchTab::Recent));
        state.apply(DesktopAction::SetQuickOpenQuery("> atlas source".into()));
        assert_eq!(state.quick_open.as_ref().unwrap().tab, SearchTab::Commands);

        let rows = build_rows(&state, &[], &GroupLimits::new(), &HashSet::new(), true);
        assert!(matches!(
            rows.as_slice(),
            [Row::ProjectFiles(host, id, name, _)]
                if *host == f::host() && std::path::Path::new(id) == path && name.as_ref() == "Atlas"
        ));
        assert_eq!(step(&rows, None, 1, true), Some(0));
        assert!(project_file_rows(&state, "> missing").is_empty());
    }

    #[::core::prelude::v1::test]
    fn hovered_title_pauses_at_both_ends_and_returns_without_jumping() {
        assert_eq!(title_scroll_offset(0., 10.), 0.);
        assert_eq!(title_scroll_offset(60., 0.5), 0.);
        assert_eq!(title_scroll_offset(60., 2.), 30.);
        assert_eq!(title_scroll_offset(60., 3.5), 60.);
        assert_eq!(title_scroll_offset(60., 5.), 30.);
        assert_eq!(title_scroll_offset(60., 6.5), 0.);
        for tick in 0..1000 {
            let before = title_scroll_offset(60., f64::from(tick) / 100.);
            let after = title_scroll_offset(60., f64::from(tick + 1) / 100.);
            assert!((after - before).abs() <= 0.301);
        }
    }

    #[::core::prelude::v1::test]
    fn empty_projects_remain_available_and_focus_hides_the_header() {
        use crate::state::settings_fixtures::*;
        use meerkat_presentation::language::Language;
        use meerkat_protocol::view::ClientReplyPayload;
        let (mut state, _dir) = connected(Language::English, false);
        let mut snapshot = crate::state::fixtures::snapshot(vec![], vec![project("/empty")]);
        snapshot.identity = identity();
        deliver(
            &mut state,
            root_key(),
            ClientReplyPayload::Snapshot(Box::new(snapshot)),
        );
        let rows = build_rows(&state, &[], &GroupLimits::new(), &HashSet::new(), false);
        assert!(matches!(rows.as_slice(), [Row::Project(_, Some(id), _)] if id == "/empty"));
        state.history_focus = Some((host_id(), "/empty".into()));
        assert!(build_rows(&state, &[], &GroupLimits::new(), &HashSet::new(), false).is_empty());
    }

    #[::core::prelude::v1::test]
    fn host_totals_show_the_disclosure_for_a_group_with_no_downloaded_rows() {
        use crate::state::settings_fixtures::*;
        use meerkat_presentation::language::Language;
        use meerkat_protocol::view::{ClientReplyPayload, HistoryGroup};
        let (mut state, _dir) = connected(Language::English, false);
        let mut snapshot = crate::state::fixtures::snapshot(vec![], vec![project("/quiet")]);
        snapshot.identity = identity();
        snapshot.history_groups.push(HistoryGroup {
            project: Some("/quiet".into()),
            total: 12,
            preview: 0,
        });
        deliver(
            &mut state,
            root_key(),
            ClientReplyPayload::Snapshot(Box::new(snapshot)),
        );
        let rows = build_rows(&state, &[], &GroupLimits::new(), &HashSet::new(), false);
        assert!(matches!(
            rows.as_slice(),
            [Row::Project(_, Some(project), _), Row::More(_, Some(group), 12, Some(_))]
                if project == "/quiet" && group == project
        ));
    }

    #[::core::prelude::v1::test]
    fn show_more_advances_one_page_until_the_final_partial_page() {
        use crate::state::settings_fixtures::host_id;
        let key = (host_id(), None);
        for (preview, initial, page_size) in [
            (Preview::Recent(5), 5, 5),
            (Preview::Recent(10), 10, 10),
            (Preview::Recent(20), 20, 20),
            (Preview::Active(0), 0, 5),
            (Preview::Active(12), 12, 5),
        ] {
            let mut limits = GroupLimits::new();
            let mut visible = initial;
            loop {
                let mut rows = Vec::new();
                append_session_rows(
                    &mut rows,
                    key.clone(),
                    (0..48).collect(),
                    Some(preview),
                    None,
                    &limits,
                );
                assert!(rows.iter().filter_map(Row::index).eq(0..visible));
                let Some(Row::More(_, _, remaining, next)) = rows.last() else {
                    panic!("missing pagination control");
                };
                assert_eq!(*remaining, 48 - visible);
                if visible == 48 {
                    assert_eq!(*next, None);
                    break;
                }
                let limit = next.expect("next page");
                assert_eq!(limit as usize, visible + page_size);
                limits.insert(key.clone(), limit);
                visible = (visible + page_size).min(48);
            }
        }
    }

    #[::core::prelude::v1::test]
    fn collapsed_large_projects_expand_for_search_and_focus_without_losing_fold_state() {
        use crate::state::settings_fixtures::*;
        use meerkat_presentation::language::Language;
        use meerkat_protocol::view::{ClientReplyPayload, Provider};
        let (mut state, _dir) = connected(Language::English, false);
        let mut snapshot =
            crate::state::fixtures::snapshot(vec![], vec![project("/app"), project("/empty")]);
        snapshot.identity = identity();
        deliver(
            &mut state,
            root_key(),
            ClientReplyPayload::Snapshot(Box::new(snapshot)),
        );
        let day = 86_400_000;
        let history: Vec<_> = (0..10_000)
            .map(|index| super::super::HistoryRow {
                provider: Provider::Codex,
                selection: crate::state::Selection::session(
                    &host_id(),
                    &crate::state::fixtures::address(&index.to_string()),
                ),
                title: "thread".into(),
                source: None,
                host: host_id(),
                host_name: "Mac".into(),
                project_id: Some("/app".into()),
                project: "app".into(),
                search_title: "thread".into(),
                search_project: "app".into(),
                status: crate::session_list::Status::Done,
                view_only: false,
                updated_ms: (10 * day - index * day).max(0),
            })
            .collect();
        let key = (host_id(), Some("/app".into()));
        let none = HashSet::new();
        let folded = HashSet::from([key.clone()]);
        let preview = build_rows(&state, &history, &GroupLimits::new(), &none, false);
        assert_eq!(preview.iter().filter_map(Row::index).count(), 5);
        assert!(
            preview
                .iter()
                .any(|r| matches!(r, Row::More(_, _, 9995, Some(_))))
        );
        for (strategy, count) in [
            (SessionFoldStrategy::Active1Day, 2),
            (SessionFoldStrategy::Active3Days, 4),
            (SessionFoldStrategy::Active7Days, 8),
            (SessionFoldStrategy::Recent10, 10),
            (SessionFoldStrategy::Recent20, 20),
        ] {
            state.apply(DesktopAction::SetSessionFoldStrategy(strategy));
            let rows = build_rows(&state, &history, &GroupLimits::new(), &none, false);
            assert_eq!(rows.iter().filter_map(Row::index).count(), count);
            assert!(rows.iter().any(|row| matches!(
                row, Row::More(_, _, hidden, Some(_)) if *hidden == 10_000 - count
            )));
        }
        state.apply(DesktopAction::SetSessionFoldStrategy(
            SessionFoldStrategy::Active1Day,
        ));
        let stale = &history[2..];
        let rows = build_rows(&state, stale, &GroupLimits::new(), &none, false);
        assert!(
            rows.iter()
                .any(|row| matches!(row, Row::More(_, _, 9998, Some(_))))
        );
        assert_eq!(rows.iter().filter_map(Row::index).count(), 0);
        let collapsed = build_rows(&state, &history, &GroupLimits::new(), &folded, false);
        assert_eq!(collapsed.len(), 2, "only the two project headers remain");
        state.session_query = "thread".into();
        let searched = build_rows(&state, &history, &GroupLimits::new(), &folded, false);
        assert_eq!(searched.iter().filter_map(Row::index).count(), 10_000);
        state.session_query.clear();
        state.history_focus = Some((host_id(), "/app".into()));
        let focused = build_rows(&state, &history, &GroupLimits::new(), &folded, false);
        assert!(focused.iter().all(|row| row.index().is_some()));
        assert_eq!(step(&focused, Some(9998), 1, false), Some(9999));
        state.history_focus = None;
        assert_eq!(
            build_rows(&state, &history, &GroupLimits::new(), &folded, false).len(),
            2
        );
        assert_eq!(
            build_rows(
                &state,
                &history,
                &GroupLimits::from([(key, 20)]),
                &none,
                false
            )
            .iter()
            .filter_map(Row::index)
            .count(),
            20
        );
    }

    #[::core::prelude::v1::test]
    fn workspace_membership_is_explicit_and_persists_across_restart() {
        use crate::session_list::Status;
        use crate::state::{Selection, fixtures, settings_fixtures::*};
        use meerkat::config::{
            Config,
            project_workspaces::{Binding, Edit},
        };
        use meerkat_presentation::language::Language;
        use meerkat_protocol::view::{ClientReplyPayload, Provider};

        let (mut state, _dir) = remote_shown(Language::English);
        state.apply(DesktopAction::SetUseLocalHost(true));
        state.apply(DesktopAction::LocalSetup(
            crate::host_setup::LocalSetupEvent::Connected {
                welcome: welcome(),
                installed: false,
                started: false,
            },
        ));
        let remote = remote_host_id();
        let mut local_snapshot = fixtures::snapshot(
            vec![],
            vec![project("/local/Atlas"), project("/local/release-tools")],
        );
        local_snapshot.identity = identity();
        deliver(
            &mut state,
            root_key(),
            ClientReplyPayload::Snapshot(Box::new(local_snapshot)),
        );
        let remote_identity = meerkat_protocol::view::HostIdentity {
            host_id: remote.clone(),
            ..identity()
        };
        let mut remote_snapshot = fixtures::snapshot(vec![], vec![project("/remote/Atlas")]);
        remote_snapshot.identity = remote_identity.clone();
        let mut root = cached(ClientReplyPayload::Snapshot(Box::new(remote_snapshot)));
        root.identity = remote_identity;
        state.apply(DesktopAction::ClientEvent {
            host_id: remote.clone(),
            event: crate::hosts::ClientUpdate::changed(vec![(root_key(), Some(root))]),
        });
        let thread = |host: HostId, project: &str, status| super::super::HistoryRow {
            provider: Provider::Codex,
            selection: Selection::session(&host, &fixtures::address(project)),
            title: "Build".into(),
            source: None,
            host_name: state.host_name(&host).into(),
            host,
            project_id: Some(project.into()),
            project: project.rsplit('/').next().unwrap().to_owned().into(),
            search_title: "build".into(),
            search_project: project.to_lowercase(),
            status,
            view_only: false,
            updated_ms: 0,
        };
        let history = [
            thread(remote.clone(), "/remote/Atlas", Status::Done),
            thread(host_id(), "/local/Atlas", Status::Done),
            thread(host_id(), "/local/release-tools", Status::Done),
        ];
        let edit = |state: &mut State, edit| {
            state.apply(DesktopAction::EditProjectWorkspace(edit));
            assert!(state.project_workspace_error.is_none());
        };
        edit(&mut state, Edit::Create("Release".into()));
        let workspace = state.active_project_workspace().unwrap().id();
        edit(
            &mut state,
            Edit::SaveProject {
                workspace,
                project: None,
                name: "Application".into(),
                bindings: vec![Binding::new(host_id(), "/local/Atlas", "/local/Atlas")],
            },
        );
        edit(
            &mut state,
            Edit::SaveProject {
                workspace,
                project: None,
                name: "Tools".into(),
                bindings: vec![Binding::new(
                    host_id(),
                    "/local/release-tools",
                    "/local/release-tools",
                )],
            },
        );
        edit(
            &mut state,
            Edit::Rename(workspace, "Release Engineering".into()),
        );
        assert_eq!(state.active_project_workspace().unwrap().id(), workspace);
        assert_eq!(
            Config::load(&state.config_path).unwrap().project_workspaces,
            state.config.project_workspaces
        );

        state.apply(DesktopAction::SetSidebarWorkspaces(true));
        let none = HashSet::new();
        let many = vec![history[1].clone(); 1000];
        let key = (host_id(), Some("/local/Atlas".to_owned()));
        let preview = build_rows(&state, &many, &GroupLimits::new(), &none, false);
        assert_eq!(preview.iter().filter_map(Row::index).count(), 5);
        assert!(
            preview
                .iter()
                .any(|row| matches!(row, Row::More(_, _, 995, Some(_))))
        );
        let selected = GroupLimits::from([(key, 25)]);
        let expanded = build_rows(&state, &many, &selected, &none, false);
        assert_eq!(expanded.iter().filter_map(Row::index).count(), 25);
        let project_id = state.active_project_workspace().unwrap().projects()[0].id();
        state.apply(DesktopAction::ToggleWorkspaceHost(
            project_id,
            host_id().as_str().to_owned(),
        ));
        let folded = build_rows(&state, &many, &selected, &none, false);
        assert!(folded.iter().all(|row| row.index().is_none()));
        assert!(matches!(folded[0], Row::WorkspaceProject(_, _, false, _)));
        assert!(matches!(folded[1], Row::WorkspaceHost(_)));
        state.apply(DesktopAction::ToggleWorkspaceProject(project_id));
        assert!(matches!(
            build_rows(&state, &many, &selected, &none, false)[1],
            Row::WorkspaceProject(..)
        ));
        state.apply(DesktopAction::ToggleWorkspaceProject(project_id));
        state.apply(DesktopAction::ToggleWorkspaceHost(
            project_id,
            host_id().as_str().to_owned(),
        ));
        let sidebar = build_rows(&state, &history, &GroupLimits::new(), &none, false);
        assert_eq!(
            sidebar.iter().filter_map(Row::index).collect::<Vec<_>>(),
            vec![1, 2]
        );
        let first = step(&sidebar, None, 1, false).unwrap();
        assert_eq!(
            sidebar[step(&sidebar, Some(first), 1, false).unwrap()].index(),
            Some(2)
        );

        state.apply(DesktopAction::OpenSearch(SearchTab::Workspaces));
        state.apply(DesktopAction::SetQuickOpenQuery(
            "release engineering application build".into(),
        ));
        let results = build_rows(&state, &history, &GroupLimits::new(), &none, true);
        assert_eq!(
            results.iter().filter_map(Row::index).collect::<Vec<_>>(),
            vec![1]
        );
        state.apply(DesktopAction::SetQuickOpenQuery("remote atlas".into()));
        let results = build_rows(&state, &history, &GroupLimits::new(), &none, true);
        assert!(matches!(results.first(), Some(Row::Workspace(None, _))));
        assert_eq!(
            results.iter().filter_map(Row::index).collect::<Vec<_>>(),
            vec![0]
        );

        let current = state.active_project_workspace().unwrap();
        let project = current.projects()[0].id();
        let local_binding = Binding::new(host_id(), "/local/Atlas", "/local/Atlas");
        state.apply(DesktopAction::EditProjectWorkspace(Edit::SaveProject {
            workspace,
            project: None,
            name: "Conflicting project".into(),
            bindings: vec![local_binding.clone()],
        }));
        assert!(state.project_workspace_error.is_some());
        assert_eq!(
            state.active_project_workspace().unwrap().projects().len(),
            2
        );
        edit(
            &mut state,
            Edit::SaveProject {
                workspace,
                project: Some(project),
                name: "Application".into(),
                bindings: vec![
                    local_binding,
                    Binding::new(remote, "/remote/Atlas", "/remote/Atlas"),
                ],
            },
        );
        let results = build_rows(&state, &history, &GroupLimits::new(), &none, true);
        assert!(matches!(results.first(), Some(Row::Workspace(Some(id), _)) if *id == workspace));
        assert_eq!(
            results.iter().filter_map(Row::index).collect::<Vec<_>>(),
            vec![0]
        );
    }

    #[::core::prelude::v1::test]
    fn navigation_skips_group_headers_and_only_search_wraps() {
        let host = HostId::new("mac-host").unwrap();
        let rows = [
            Row::Host(host.clone(), "Mac".into()),
            Row::Project(host.clone(), Some("atlas".into()), "Atlas".into()),
            Row::Session(0),
            Row::Project(host, Some("beacon".into()), "Beacon".into()),
            Row::Session(1),
        ];
        assert_eq!(step(&rows, None, 1, false), Some(2));
        assert_eq!(step(&rows, Some(2), 1, false), Some(4));
        assert_eq!(step(&rows, Some(4), 1, false), None);
        assert_eq!(step(&rows, Some(4), 1, true), Some(2));
        assert_eq!(step(&rows, Some(2), -1, true), Some(4));
    }

    #[::core::prelude::v1::test]
    fn session_row_tooltip_appends_source_label_for_meerkat_official_and_third_party() {
        use meerkat_presentation::language::Locale;
        use meerkat_protocol::view::{Provider, SessionSourceCategory, SessionSourceInfo};

        let host = HostId::new("mac-host").unwrap();
        let make = |source, view_only| super::super::HistoryRow {
            provider: Provider::Codex,
            selection: crate::state::Selection::session(
                &host,
                &crate::state::fixtures::address("s1"),
            ),
            title: "Fix hover".into(),
            source,
            host: host.clone(),
            host_name: "Mac".into(),
            project_id: Some("/app".into()),
            project: "app".into(),
            search_title: "fix hover".into(),
            search_project: "app".into(),
            status: crate::session_list::Status::Done,
            view_only,
            updated_ms: 0,
        };

        let official = make(
            Some(SessionSourceInfo {
                category: SessionSourceCategory::Official,
                raw_value: "Codex Desktop".into(),
                display_name: "Codex Desktop".into(),
            }),
            true,
        );
        assert_eq!(
            session_row_tooltip(&official, "3 分钟前", Locale::Chinese),
            "Fix hover · 只读\nCodex Desktop · 3 分钟前"
        );

        let third_party = make(
            Some(SessionSourceInfo {
                category: SessionSourceCategory::ThirdParty,
                raw_value: "tern".into(),
                display_name: "Tern".into(),
            }),
            false,
        );
        assert_eq!(
            session_row_tooltip(&third_party, "5 分钟前", Locale::Chinese),
            "Fix hover\nTern (第三方) · 5 分钟前"
        );
        assert_eq!(
            session_row_tooltip(&third_party, "5m ago", Locale::English),
            "Fix hover\nTern (Third-party) · 5m ago"
        );

        let mine = make(
            Some(SessionSourceInfo {
                category: SessionSourceCategory::Meerkat,
                raw_value: "meerkat".into(),
                display_name: "Meerkat".into(),
            }),
            false,
        );
        assert_eq!(
            session_row_tooltip(&mine, "刚刚", Locale::Chinese),
            "Fix hover\nMeerkat · 刚刚"
        );
    }
}
