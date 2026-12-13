//! Project-scoped GitHub reads. Superseded queries and closed pages discard their replies.
mod icon_cache;

use super::{Origin, Selection, State, settings::Asked};
use crate::hosts::Ticket;
use meerkat_protocol::{
    v1::GithubIssue,
    view::{
        ClientOperation, ClientReplyPayload, GithubRepoMode, HostId, ProjectOperation,
        SessionLocation, WorkspaceOperation as Op, WorkspaceReply,
    },
};
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};

pub(crate) type ProjectKey = (HostId, String);

#[derive(Clone, Debug)]
pub(crate) enum GithubProjectAction {
    LoadIcon(ProjectKey),
    Open(ProjectKey),
    More(ProjectKey),
    RefreshIcon,
    Search(String),
    SetUpstream(bool, String),
    Select(u32),
    Back,
    Draft(u32),
    Close,
}

pub(crate) struct Repository {
    pub slug: String,
    pub parent: String,
}

#[derive(Default)]
struct CachedProject {
    icon: Option<Arc<[u8]>>,
    repository: Option<Repository>,
}

pub(crate) struct IssuePage {
    pub key: ProjectKey,
    pub more: bool,
    pub show_issues: bool,
    pub icon_error: Option<String>,
    pub issues: Arc<[GithubIssue]>,
    pub detail: Option<GithubIssue>,
    pub selected: Option<u32>,
    pub upstream: bool,
    pub waiting: bool,
    pub error: Option<String>,
    ticket: Option<Ticket>,
}

#[derive(Default)]
pub(crate) struct GithubProjects {
    pub page: Option<IssuePage>,
    repos: HashMap<ProjectKey, CachedProject>,
    icons: Vec<(ProjectKey, Ticket, GithubRepoMode)>,
    repo_order: VecDeque<ProjectKey>,
    retired: Vec<Ticket>,
}

impl GithubProjects {
    pub fn repository(&self, key: &ProjectKey) -> Option<&Repository> {
        self.repos.get(key)?.repository.as_ref()
    }

    pub fn icon(&self, key: &ProjectKey) -> Option<Arc<[u8]>> {
        self.repos.get(key)?.icon.clone()
    }

    pub fn refreshing(&self, key: &ProjectKey) -> bool {
        self.icons
            .iter()
            .any(|(project, _, mode)| project == key && *mode == GithubRepoMode::Refresh)
    }

    pub fn needs_icon(&self, key: &ProjectKey) -> bool {
        self.icons.len() < 2
            && !self.repos.contains_key(key)
            && !self.icons.iter().any(|(project, _, _)| project == key)
    }

    pub(super) fn reconnected(&mut self, host: &HostId) {
        self.repos.retain(|(id, _), _| id != host);
        self.repo_order.retain(|(id, _)| id != host);
        self.icons.retain(|((id, _), t, _)| {
            if id == host {
                self.retired.push(*t);
            }
            id != host
        });
        if self.page.as_ref().is_some_and(|page| &page.key.0 == host) {
            self.close();
        }
    }

    fn remember(&mut self, key: ProjectKey, repo: CachedProject) {
        self.repo_order.retain(|known| known != &key);
        self.repo_order.push_back(key.clone());
        self.repos.insert(key, repo);
        if self.repo_order.len() > 256
            && let Some(expired) = self.repo_order.pop_front()
        {
            self.repos.remove(&expired);
        }
    }

    fn close(&mut self) {
        if let Some(ticket) = self.page.take().and_then(|page| page.ticket) {
            self.retired.push(ticket);
        }
    }
}

impl State {
    pub(crate) fn project_github_available(&self, host: &HostId) -> bool {
        self.workspace_online(host)
            && self
                .hosts
                .slot(host)
                .is_some_and(|slot| slot.client.welcome.capabilities.github)
    }

    fn project_supports_repo(&self, key: &ProjectKey) -> bool {
        self.project_github_available(&key.0)
            && self.listed_projects(&key.0).iter().any(|p| {
                p.id == key.1
                    && p.git
                    && p.availability == meerkat_protocol::view::ProjectAvailability::Available
            })
    }

    fn supports_icon_refresh(&self, host: &HostId) -> bool {
        self.hosts
            .slot(host)
            .is_some_and(|slot| slot.client.welcome.capabilities.github_icon_refresh)
    }

    pub(crate) fn can_refresh_project_icon(&self, key: &ProjectKey) -> bool {
        self.project_supports_repo(key) && self.supports_icon_refresh(&key.0)
    }

    fn github_ask(&mut self, host: &HostId, op: Op) -> Result<Ticket, String> {
        self.hosts
            .submit(
                host,
                ClientOperation::Projects(ProjectOperation::Workspace(op)),
            )
            .map_err(|e| format!("{e:?}"))
    }

    fn request_project_repo(
        &mut self,
        key: ProjectKey,
        mode: GithubRepoMode,
    ) -> Result<(), String> {
        let ticket = self.github_ask(
            &key.0,
            Op::GithubRepo {
                project_id: key.1.clone(),
                mode,
            },
        )?;
        self.github_projects.icons.push((key, ticket, mode));
        Ok(())
    }

    fn load_project_icon(&mut self, key: ProjectKey) {
        if !self.github_projects.needs_icon(&key) {
            return;
        }
        self.read_or_request_project_icon(key, true);
    }

    fn read_or_request_project_icon(&mut self, key: ProjectKey, allow_request: bool) {
        let icon = icon_cache::read(&self.config_path, &key);
        if icon.is_none()
            && allow_request
            && self.project_github_available(&key.0)
            && self
                .listed_projects(&key.0)
                .iter()
                .find(|p| p.id == key.1)
                .is_none_or(|p| {
                    p.git
                        && p.availability == meerkat_protocol::view::ProjectAvailability::Available
                })
            && self
                .request_project_repo(key.clone(), GithubRepoMode::Default)
                .is_ok()
        {
            return;
        }
        self.github_projects.remember(
            key,
            CachedProject {
                icon,
                repository: None,
            },
        );
    }

    fn open_github_project(&mut self, key: ProjectKey, more: bool) {
        let repo_available = if more {
            self.project_supports_repo(&key)
        } else {
            self.project_github_available(&key.0)
        };
        if !more && !repo_available {
            return;
        }
        self.github_projects.close();
        let pending = self
            .github_projects
            .icons
            .iter()
            .any(|(project, _, _)| project == &key);
        if !pending {
            if !self.github_projects.repos.contains_key(&key) {
                self.read_or_request_project_icon(key.clone(), repo_available);
            }
            if repo_available
                && self.github_projects.repos.contains_key(&key)
                && self.github_projects.repository(&key).is_none()
            {
                let mode = if self.github_projects.icon(&key).is_some() {
                    GithubRepoMode::MetadataOnly
                } else {
                    GithubRepoMode::Default
                };
                let _ = self.request_project_repo(key.clone(), mode);
            }
        }
        let show_issues = repo_available
            && (!more
                || self
                    .github_projects
                    .repository(&key)
                    .is_some_and(|r| !r.slug.is_empty()));
        self.github_projects.page = Some(IssuePage {
            key,
            more,
            show_issues,
            icon_error: None,
            issues: Default::default(),
            detail: None,
            selected: None,
            upstream: false,
            waiting: false,
            error: None,
            ticket: None,
        });
        if show_issues {
            self.apply_github_project(GithubProjectAction::Search(String::new()));
        }
    }

    fn refresh_project_icon(&mut self) {
        let Some(page) = &self.github_projects.page else {
            return;
        };
        let key = page.key.clone();
        if !page.more
            || !self.can_refresh_project_icon(&key)
            || self.github_projects.refreshing(&key)
        {
            return;
        }
        // A pending metadata-only read can still enable the upstream picker if refresh fails.
        self.github_projects
            .icons
            .retain(|(project, ticket, mode)| {
                let superseded = project == &key && *mode == GithubRepoMode::Default;
                if superseded {
                    self.github_projects.retired.push(*ticket);
                }
                !superseded
            });
        let error = self
            .request_project_repo(key, GithubRepoMode::Refresh)
            .err();
        self.github_projects.page.as_mut().unwrap().icon_error = error;
    }

    pub(super) fn apply_github_project(&mut self, action: GithubProjectAction) {
        use GithubProjectAction::*;
        match action {
            LoadIcon(key) => self.load_project_icon(key),
            Close => self.github_projects.close(),
            More(key) => self.open_github_project(key, true),
            Open(key) => self.open_github_project(key, false),
            RefreshIcon => self.refresh_project_icon(),
            SetUpstream(upstream, query) => {
                let Some(page) = &self.github_projects.page else {
                    return;
                };
                if page.upstream == upstream
                    || (upstream
                        && self
                            .github_projects
                            .repository(&page.key)
                            .is_none_or(|repo| repo.parent.is_empty()))
                {
                    return;
                }
                self.github_projects.page.as_mut().unwrap().upstream = upstream;
                self.apply_github_project(Search(query));
            }
            Back => {
                if let Some(page) = &mut self.github_projects.page {
                    self.github_projects.retired.extend(page.ticket.take());
                    page.waiting = false;
                    page.selected = None;
                    page.detail = None;
                    page.error = None;
                }
            }
            Search(_) | Select(_) => {
                let Some(page) = &mut self.github_projects.page else {
                    return;
                };
                let (host, project_id) = page.key.clone();
                let op = match action {
                    Search(query) => {
                        page.issues = Default::default();
                        page.selected = None;
                        Op::GithubIssues {
                            project_id,
                            query,
                            upstream: page.upstream,
                        }
                    }
                    Select(number) if page.issues.iter().any(|issue| issue.number == number) => {
                        page.selected = Some(number);
                        Op::GithubIssue {
                            project_id,
                            number,
                            upstream: page.upstream,
                        }
                    }
                    _ => return,
                };
                self.github_projects.retired.extend(page.ticket.take());
                page.detail = None;
                page.error = None;
                let request = self.github_ask(&host, op);
                let page = self.github_projects.page.as_mut().unwrap();
                page.waiting = request.is_ok();
                match request {
                    Ok(ticket) => page.ticket = Some(ticket),
                    Err(message) => page.error = Some(message),
                }
            }
            Draft(number) => {
                let Some(page) = &self.github_projects.page else {
                    return;
                };
                let Some(issue) = page.detail.as_ref().filter(|issue| issue.number == number)
                else {
                    return;
                };
                let slug = issue
                    .url
                    .strip_prefix("https://github.com/")
                    .and_then(|path| path.split_once("/issues/"))
                    .map(|(slug, _)| slug)
                    .unwrap_or_default();
                let text = format!(
                    "{slug}#{} {}\n\n{}\n\n{}",
                    issue.number, issue.title, issue.body, issue.url
                );
                let (host, id) = page.key.clone();
                if !self.workspace_online(&host)
                    || !self.listed_projects(&host).iter().any(|p| {
                        p.id == id
                            && p.availability
                                == meerkat_protocol::view::ProjectAvailability::Available
                    })
                {
                    self.github_projects.page.as_mut().unwrap().error = Some(
                        self.locale()
                            .text("Project unavailable on this Host", "此主机上的项目不可用")
                            .into(),
                    );
                    return;
                }
                self.github_projects.close();
                self.show_conversations();
                let draft = self.add_draft(
                    host.clone(),
                    self.default_provider(&host),
                    Origin::New {
                        location: SessionLocation::Project(id),
                        source: None,
                    },
                );
                self.pin(Selection::Draft(draft));
                self.open_selection(Selection::Draft(draft));
                let composer = self
                    .chat
                    .composers
                    .entry(Selection::Draft(draft))
                    .or_default();
                composer.draft = text;
                composer.changed();
            }
        }
    }

    fn github_project_reply(&self, ticket: Ticket) -> Option<Result<WorkspaceReply, String>> {
        match self.asked(ticket) {
            Some(Asked::Waiting) => None,
            Some(Asked::Answered(ClientReplyPayload::Workspace(value))) => {
                Some(Ok((**value).clone()))
            }
            asked => Some(Err(asked
                .as_ref()
                .and_then(|a| crate::operation_text::problem(a, self.locale()))
                .unwrap_or_else(|| {
                    self.locale()
                        .text("GitHub request failed", "GitHub 请求失败")
                        .into()
                }))),
        }
    }

    fn finish_project_repo(
        &mut self,
        key: ProjectKey,
        mode: GithubRepoMode,
        result: Result<WorkspaceReply, String>,
    ) {
        let mut cached = self
            .github_projects
            .repos
            .remove(&key)
            .unwrap_or_else(|| CachedProject {
                icon: (mode != GithubRepoMode::Default)
                    .then(|| icon_cache::read(&self.config_path, &key))
                    .flatten(),
                repository: None,
            });
        let error = match result {
            Ok(WorkspaceReply::GithubRepo(repo)) => {
                if mode != GithubRepoMode::MetadataOnly || cached.repository.is_none() {
                    cached.repository = Some(Repository {
                        slug: repo.slug,
                        parent: repo.parent_slug,
                    });
                }
                if mode == GithubRepoMode::MetadataOnly {
                    None
                } else if repo.icon_png.is_empty() {
                    Some(
                        self.locale()
                            .text("No project icon found", "未找到项目图标")
                            .to_owned(),
                    )
                } else {
                    match icon_cache::write(&self.config_path, &key, &repo.icon_png) {
                        Ok(()) => {
                            cached.icon = Some(repo.icon_png.into());
                            None
                        }
                        Err(error) => Some(error.to_string()),
                    }
                }
            }
            Err(error) => Some(error),
            _ => Some(
                self.locale()
                    .text("Unexpected GitHub reply", "GitHub 响应无效")
                    .to_owned(),
            ),
        };
        let slug_known = cached.repository.as_ref().map(|repo| !repo.slug.is_empty());
        self.github_projects.remember(key.clone(), cached);
        if !self
            .github_projects
            .page
            .as_ref()
            .is_some_and(|p| p.key == key && p.more)
        {
            return;
        }
        let available = self.project_supports_repo(&key);
        let page = self.github_projects.page.as_mut().unwrap();
        if mode == GithubRepoMode::Refresh || slug_known.is_none() {
            page.icon_error = error;
        }
        if let Some(github_origin) = slug_known {
            let show = available && github_origin;
            let open_issues = show && !page.show_issues;
            page.show_issues = show;
            if open_issues {
                self.apply_github_project(GithubProjectAction::Search(String::new()));
            }
        }
    }

    pub(super) fn sync_github_project(&mut self) {
        for t in std::mem::take(&mut self.github_projects.retired) {
            if matches!(self.asked(t), Some(Asked::Waiting)) {
                self.github_projects.retired.push(t);
            } else {
                self.hosts.forget_operation(t);
            }
        }
        for (key, ticket, mode) in std::mem::take(&mut self.github_projects.icons) {
            let Some(result) = self.github_project_reply(ticket) else {
                self.github_projects.icons.push((key, ticket, mode));
                continue;
            };
            self.hosts.forget_operation(ticket);
            self.finish_project_repo(key, mode, result);
        }
        let Some(t) = self
            .github_projects
            .page
            .as_ref()
            .and_then(|page| page.ticket)
        else {
            return;
        };
        let Some(result) = self.github_project_reply(t) else {
            return;
        };
        self.hosts.forget_operation(t);
        let unexpected = self
            .locale()
            .text("Unexpected GitHub reply", "GitHub 响应无效");
        let page = self.github_projects.page.as_mut().unwrap();
        page.ticket = None;
        page.waiting = false;
        match result {
            Ok(WorkspaceReply::GithubIssues(list)) if page.selected.is_none() => {
                page.issues = list.issues.into()
            }
            Ok(WorkspaceReply::GithubIssue(issue)) if page.selected == Some(issue.number) => {
                page.detail = Some(issue)
            }
            Err(e) => page.error = Some(e),
            _ => page.error = Some(unexpected.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{state::settings_fixtures as fx, tray::Action};
    use meerkat_presentation::language::Language;
    use meerkat_protocol::v1::{GithubComment, GithubIssues};

    fn act(state: &mut State, action: GithubProjectAction) {
        state.apply(Action::GithubProject(action));
    }

    fn reply(state: &mut State, ticket: Ticket, reply: WorkspaceReply) {
        fx::answer(
            state,
            ticket,
            ClientReplyPayload::Workspace(Box::new(reply)),
        );
    }

    fn png(width: u32) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(width, 1)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }

    #[test]
    fn cached_icon_survives_restart_and_offline_display_without_a_request() {
        let (mut online, _dir) = fx::connected(Language::English, false);
        let key = (fx::host_id(), "/repo".to_string());
        let bytes = png(2);
        act(&mut online, GithubProjectAction::LoadIcon(key.clone()));
        let request = fx::one(&mut online);
        reply(
            &mut online,
            request.ticket,
            WorkspaceReply::GithubRepo(meerkat_protocol::v1::GithubRepo {
                icon_png: bytes.clone(),
                ..Default::default()
            }),
        );
        let (mut offline, _other_dir) = fx::offline(Language::English, false);
        offline.config_path = online.config_path.clone();
        act(&mut offline, GithubProjectAction::LoadIcon(key.clone()));
        assert_eq!(
            offline.github_projects.icon(&key).as_deref(),
            Some(bytes.as_slice())
        );
        assert!(fx::sent(&mut offline).is_empty());
        online.github_projects = GithubProjects::default();
        act(&mut online, GithubProjectAction::LoadIcon(key.clone()));
        act(&mut online, GithubProjectAction::LoadIcon(key.clone()));
        assert!(fx::sent(&mut online).is_empty());
        act(&mut online, GithubProjectAction::Open(key));
        let requests = fx::sent(&mut online);
        assert_eq!(requests.len(), 2);
        assert!(requests.iter().any(|r| matches!(
            &r.operation,
            ClientOperation::Projects(ProjectOperation::Workspace(Op::GithubRepo {
                mode: GithubRepoMode::MetadataOnly,
                ..
            }))
        )));
    }

    #[test]
    fn manual_refresh_replaces_only_valid_icons_and_keeps_issues_open() {
        let (mut state, _dir) = fx::connected(Language::English, false);
        let key = (fx::host_id(), "/repo".to_string());
        let mut snapshot = fx::root(fx::host_settings(), 8, None);
        let ClientReplyPayload::Snapshot(root) = &mut snapshot else {
            unreachable!()
        };
        let mut project = fx::project(&key.1);
        project.git = true;
        root.projects.push(project);
        fx::deliver(&mut state, fx::root_key(), snapshot);
        let old = png(1);
        icon_cache::write(&state.config_path, &key, &old).unwrap();
        act(&mut state, GithubProjectAction::More(key.clone()));
        assert!(!state.github_projects.page.as_ref().unwrap().show_issues);
        let metadata = fx::one(&mut state);
        reply(
            &mut state,
            metadata.ticket,
            WorkspaceReply::GithubRepo(meerkat_protocol::v1::GithubRepo {
                slug: "owner/repo".into(),
                ..Default::default()
            }),
        );
        assert!(state.github_projects.page.as_ref().unwrap().show_issues);
        fx::sent(&mut state);
        let new = png(3);
        for (bytes, expected, has_error) in [(vec![0], &old, true), (new.clone(), &new, false)] {
            act(&mut state, GithubProjectAction::RefreshIcon);
            act(&mut state, GithubProjectAction::RefreshIcon);
            let req = fx::one(&mut state);
            assert!(matches!(
                req.operation,
                ClientOperation::Projects(ProjectOperation::Workspace(Op::GithubRepo {
                    mode: GithubRepoMode::Refresh,
                    ..
                }))
            ));
            reply(
                &mut state,
                req.ticket,
                WorkspaceReply::GithubRepo(meerkat_protocol::v1::GithubRepo {
                    icon_png: bytes,
                    slug: "owner/repo".into(),
                    ..Default::default()
                }),
            );
            let page = state.github_projects.page.as_ref().unwrap();
            assert_eq!(page.icon_error.is_some(), has_error);
            assert!(page.show_issues);
            assert_eq!(
                state.github_projects.icon(&key).as_deref(),
                Some(expected.as_slice())
            );
            assert_eq!(
                icon_cache::read(&state.config_path, &key).as_deref(),
                Some(expected.as_slice())
            );
        }
    }

    #[test]
    fn local_git_project_can_refresh_its_icon_without_issuing_an_issues_query() {
        let (mut state, _dir) = fx::connected(Language::English, false);
        let key = (fx::host_id(), "/local".to_string());
        let mut snapshot = fx::root(fx::host_settings(), 8, None);
        let ClientReplyPayload::Snapshot(root) = &mut snapshot else {
            unreachable!()
        };
        let mut project = fx::project(&key.1);
        project.git = true;
        root.projects.push(project);
        fx::deliver(&mut state, fx::root_key(), snapshot);
        act(&mut state, GithubProjectAction::More(key.clone()));
        let request = fx::one(&mut state);
        reply(
            &mut state,
            request.ticket,
            WorkspaceReply::GithubRepo(Default::default()),
        );
        assert!(!state.github_projects.page.as_ref().unwrap().show_issues);
        assert!(state.can_refresh_project_icon(&key));
        assert!(fx::sent(&mut state).is_empty());
    }

    #[test]
    fn a_missing_project_displays_its_disk_icon_without_host_operations() {
        let (mut state, _dir) = fx::connected(Language::English, false);
        let key = (fx::host_id(), "/missing".to_string());
        let mut snapshot = fx::root(fx::host_settings(), 8, None);
        let ClientReplyPayload::Snapshot(root) = &mut snapshot else {
            unreachable!()
        };
        let mut project = fx::project(&key.1);
        project.git = true;
        project.availability = meerkat_protocol::view::ProjectAvailability::Missing;
        root.projects.push(project);
        fx::deliver(&mut state, fx::root_key(), snapshot);
        let bytes = png(4);
        icon_cache::write(&state.config_path, &key, &bytes).unwrap();
        act(&mut state, GithubProjectAction::LoadIcon(key.clone()));
        act(&mut state, GithubProjectAction::More(key.clone()));
        act(&mut state, GithubProjectAction::RefreshIcon);
        assert_eq!(
            state.github_projects.icon(&key).as_deref(),
            Some(bytes.as_slice())
        );
        assert!(!state.github_projects.page.as_ref().unwrap().show_issues);
        assert!(fx::sent(&mut state).is_empty());
    }

    #[test]
    fn reconnect_retries_an_offline_cache_miss() {
        let (mut state, _dir) = fx::offline(Language::English, false);
        let key = (fx::host_id(), "/repo".to_string());
        act(&mut state, GithubProjectAction::LoadIcon(key.clone()));
        assert!(!state.github_projects.needs_icon(&key));
        assert!(fx::sent(&mut state).is_empty());
        state.start_hosts(crate::host_setup::LocalHostPolicy::Managed);
        state.apply(Action::LocalSetup(
            crate::host_setup::LocalSetupEvent::Connected {
                welcome: fx::welcome(),
                installed: false,
                started: false,
            },
        ));
        state.take_worker_commands();
        act(&mut state, GithubProjectAction::LoadIcon(key));
        assert!(matches!(
            fx::one(&mut state).operation,
            ClientOperation::Projects(ProjectOperation::Workspace(Op::GithubRepo {
                mode: GithubRepoMode::Default,
                ..
            }))
        ));
    }

    #[test]
    fn more_without_a_git_project_opens_without_requesting_issues() {
        let (mut state, _dir) = fx::connected(Language::English, false);
        let key = (fx::host_id(), "/plain".into());
        act(&mut state, GithubProjectAction::More(key));
        let page = state.github_projects.page.as_ref().unwrap();
        assert!(page.more);
        assert!(!page.show_issues);
        assert!(fx::sent(&mut state).is_empty());
    }

    #[test]
    fn out_of_order_search_cannot_replace_the_latest_results() {
        let (mut state, _dir) = fx::connected(Language::English, false);
        act(
            &mut state,
            GithubProjectAction::Open((fx::host_id(), "/repo".into())),
        );
        let first = state.github_projects.page.as_ref().unwrap().ticket.unwrap();
        act(&mut state, GithubProjectAction::Search("interop".into()));
        let second = state.github_projects.page.as_ref().unwrap().ticket.unwrap();
        assert_ne!(first, second);
        let issues = |number| {
            WorkspaceReply::GithubIssues(GithubIssues {
                issues: vec![GithubIssue {
                    number,
                    ..Default::default()
                }],
            })
        };
        reply(&mut state, second, issues(2));
        reply(&mut state, first, issues(1));
        assert_eq!(
            state.github_projects.page.as_ref().unwrap().issues[0].number,
            2
        );
        assert!(state.hosts.operation(first).is_none());
        assert!(state.hosts.operation(second).is_none());
    }

    #[test]
    fn switching_to_upstream_routes_search_and_detail_to_the_same_repository() {
        let (mut state, _dir) = fx::connected(Language::English, false);
        let project_id = "/fork".to_owned();
        let key = (fx::host_id(), project_id.clone());
        act(&mut state, GithubProjectAction::Open(key));
        let icon = state.github_projects.icons[0].1;
        reply(
            &mut state,
            icon,
            WorkspaceReply::GithubRepo(meerkat_protocol::v1::GithubRepo {
                slug: "me/fork".into(),
                parent_slug: "upstream/repo".into(),
                is_fork: true,
                ..Default::default()
            }),
        );
        fx::sent(&mut state);
        act(
            &mut state,
            GithubProjectAction::SetUpstream(true, "search".into()),
        );
        let search = fx::one(&mut state);
        assert_eq!(
            search.operation,
            ClientOperation::Projects(ProjectOperation::Workspace(Op::GithubIssues {
                project_id: project_id.clone(),
                query: "search".into(),
                upstream: true
            }))
        );
        reply(
            &mut state,
            search.ticket,
            WorkspaceReply::GithubIssues(GithubIssues {
                issues: vec![GithubIssue {
                    number: 9,
                    ..Default::default()
                }],
            }),
        );
        act(&mut state, GithubProjectAction::Select(9));
        assert_eq!(
            fx::one(&mut state).operation,
            ClientOperation::Projects(ProjectOperation::Workspace(Op::GithubIssue {
                project_id,
                number: 9,
                upstream: true
            }))
        );
    }

    #[test]
    fn issue_creates_a_separate_editable_project_draft_without_sending() {
        let (mut state, _dir) = fx::connected(Language::English, true);
        let host = fx::host_id();
        let id = "/repo".to_string();
        let mut root = fx::root(fx::host_settings(), 7, None);
        let ClientReplyPayload::Snapshot(snapshot) = &mut root else {
            unreachable!()
        };
        snapshot.projects.push(fx::project(&id));
        fx::deliver(&mut state, fx::root_key(), root);
        state.apply(Action::NewProjectSession(host.clone(), id.clone()));
        state.apply(Action::SetAgentDraft("existing draft".into()));
        let original = state.chat.selection.clone().unwrap();
        act(
            &mut state,
            GithubProjectAction::Open((host.clone(), id.clone())),
        );
        let ticket = state.github_projects.page.as_ref().unwrap().ticket.unwrap();
        let issue = GithubIssue {
            number: 17,
            title: "Windows tabs".into(),
            body: "Issue body".into(),
            url: "https://github.com/meerkat/test/issues/17".into(),
            comments: vec![GithubComment {
                author: "user".into(),
                body: "Comment".into(),
            }],
            ..Default::default()
        };
        reply(
            &mut state,
            ticket,
            WorkspaceReply::GithubIssues(GithubIssues {
                issues: vec![issue.clone()],
            }),
        );
        act(&mut state, GithubProjectAction::Select(17));
        let ticket = state.github_projects.page.as_ref().unwrap().ticket.unwrap();
        reply(
            &mut state,
            ticket,
            WorkspaceReply::GithubIssue(issue.clone()),
        );
        assert_eq!(
            state.github_projects.page.as_ref().unwrap().detail.as_ref(),
            Some(&issue)
        );
        fx::sent(&mut state);
        act(&mut state, GithubProjectAction::Draft(17));
        assert!(fx::sent(&mut state).is_empty());
        assert!(!state.settings_open);
        assert!(state.github_projects.page.is_none());
        let selection = state.chat.selection.clone().unwrap();
        assert_ne!(original, selection);
        assert_eq!(state.chat.composers[&original].draft, "existing draft");
        assert_eq!(
            state.chat.composers[&selection].draft,
            format!(
                "meerkat/test#17 Windows tabs\n\nIssue body\n\n{}",
                issue.url
            )
        );
        let Selection::Draft(draft) = selection else {
            panic!("expected draft")
        };
        let value = &state.chat.drafts[&draft];
        assert_eq!(value.host_id, host);
        assert_eq!(
            value.origin,
            Origin::New {
                location: SessionLocation::Project(id),
                source: None
            }
        );
        assert!(!value.worktree);
        state.apply(Action::SetAgentDraft("edited".into()));
        assert_eq!(state.shown_composer().draft, "edited");
    }
}
