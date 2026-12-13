use super::{Origin, Selection, State};
use crate::tray::Action;
use meerkat_protocol::view::{DesktopProject, HostId, ProjectAvailability, SessionLocation};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WindowTab {
    Conversation(Selection),
    ProjectFiles(PathBuf),
}

impl WindowTab {
    pub(crate) fn show(self) -> Action {
        match self {
            Self::Conversation(tab) => Action::ShowTab(tab),
            Self::ProjectFiles(root) => Action::ShowProjectFiles(root),
        }
    }
}

pub(crate) struct ProjectFileTab {
    root: PathBuf,
    name: String,
    path: PathBuf,
    pub(crate) preview: bool,
    pub(crate) diff: Option<crate::project_files::git::Diff>,
}

impl ProjectFileTab {
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }
}

#[derive(Default)]
pub(super) struct ProjectFiles {
    tabs: Vec<ProjectFileTab>,
    active: Option<PathBuf>,
    sidebar_draft: Option<(super::sessions::DraftId, HostId, SessionLocation)>,
}

impl State {
    pub(crate) fn project_file_tabs(&self) -> &[ProjectFileTab] {
        &self.project_files.tabs
    }

    pub(crate) fn active_project_files(&self) -> Option<&Path> {
        self.active_project_file_tab().map(ProjectFileTab::root)
    }

    pub(crate) fn active_project_file_tab(&self) -> Option<&ProjectFileTab> {
        let active = self.project_files.active.as_ref()?;
        self.project_files
            .tabs
            .iter()
            .find(|tab| &tab.path == active)
    }

    pub(crate) fn active_window_tab(&self) -> Option<WindowTab> {
        self.project_files
            .active
            .clone()
            .map(WindowTab::ProjectFiles)
            .or_else(|| self.active_tab().map(WindowTab::Conversation))
    }

    pub(crate) fn visible_window_tabs(&self) -> Vec<WindowTab> {
        self.visible_tabs()
            .into_iter()
            .map(WindowTab::Conversation)
            .chain(
                self.project_file_tabs()
                    .iter()
                    .map(|tab| WindowTab::ProjectFiles(tab.path.clone())),
            )
            .collect()
    }

    pub(crate) fn local_file_projects(&self) -> impl Iterator<Item = (&HostId, &DesktopProject)> {
        self.hosts.local_id().into_iter().flat_map(|host| {
            self.listed_projects(host)
                .iter()
                .filter(|project| {
                    project.availability == ProjectAvailability::Available
                        && Path::new(&project.path).is_absolute()
                })
                .map(move |project| (host, project))
        })
    }

    pub(crate) fn session_file_project(&self) -> Option<(&HostId, &DesktopProject)> {
        if self.settings_open || self.mission.is_some() || self.active_project_files().is_some() {
            return None;
        }
        let selection = self.chat.selection.as_ref()?;
        let shown = self.shown_of(selection)?;
        if self.hosts.local_id() != Some(shown.host_id) {
            return None;
        }
        let id = match shown.draft.map(|draft| &draft.origin) {
            Some(Origin::New {
                location: SessionLocation::Project(id),
                ..
            }) => id,
            Some(Origin::New { .. }) => return None,
            _ => shown.summary?.project_id.as_ref()?,
        };
        self.local_file_projects()
            .find(|(_, project)| &project.id == id)
    }

    pub(crate) fn session_history_worktree(
        &self,
        host: &HostId,
        project_id: &str,
    ) -> Option<&Path> {
        use meerkat_protocol::view::{ClientReplyPayload, SessionResource, SessionWorktreeState};
        let shown = self.shown()?;
        let summary = shown.summary?;
        if self.hosts.local_id() != Some(host)
            || shown.host_id != host
            || summary.project_id.as_deref()? != project_id
        {
            return None;
        }
        let ClientReplyPayload::SessionWorktree(tree) =
            self.session_resource(host, shown.address?, SessionResource::Worktree)?
        else {
            return None;
        };
        // The worktree record names its checkout, while a registered project can
        // occupy a subdirectory. Use the session's actual directory inside it.
        let checkout = Path::new(tree.path.as_deref()?);
        let cwd = Path::new(&summary.cwd);
        let relative = cwd.strip_prefix(checkout).ok()?;
        (tree.state == SessionWorktreeState::Ready
            && checkout.is_absolute()
            && relative
                .components()
                .all(|part| matches!(part, std::path::Component::Normal(_))))
        .then_some(cwd)
    }

    fn sidebar_draft(&self) -> Option<(super::sessions::DraftId, &HostId, &SessionLocation)> {
        let Selection::Draft(id) = self.chat.selection.as_ref()? else {
            return None;
        };
        let draft = self.chat.drafts.get(id)?;
        let Origin::New { location, .. } = &draft.origin else {
            return None;
        };
        Some((*id, &draft.host_id, location))
    }

    pub(super) fn sync_session_sidebar(&mut self) {
        if !self.session_sidebar_open {
            self.project_files.sidebar_draft = None;
            return;
        }
        let draft = self.sidebar_draft();
        let previous = self
            .project_files
            .sidebar_draft
            .as_ref()
            .map(|(id, host, location)| (*id, host, location));
        if draft != previous {
            let entering_draft = draft.is_some();
            self.project_files.sidebar_draft =
                draft.map(|(id, host, location)| (id, host.clone(), location.clone()));
            self.session_sidebar_choosing = false;
            if entering_draft {
                self.session_sidebar_project = None;
            }
        }
        if self.session_sidebar_project.is_none() && !self.session_sidebar_choosing {
            self.use_session_project();
        }
    }

    pub(super) fn use_session_project(&mut self) {
        self.session_sidebar_project = self
            .session_file_project()
            .map(|(host, project)| (host.clone(), project.id.clone()));
    }

    pub(super) fn open_project_files(&mut self, host: &HostId, project_id: &str) {
        let Some((_, project)) = self
            .local_file_projects()
            .find(|(local, project)| *local == host && project.id == project_id)
        else {
            return;
        };
        let root = PathBuf::from(&project.path);
        if let Some(tab) = self
            .active_project_file_tab()
            .filter(|tab| tab.root == root)
            .or_else(|| self.project_files.tabs.iter().find(|tab| tab.root == root))
        {
            self.show_project_files(tab.path.clone());
            return;
        }
        self.open_file_preview(ProjectFileTab {
            name: project.name.clone(),
            path: root.clone(),
            root: root.clone(),
            preview: true,
            diff: None,
        });
        self.show_project_files(root);
    }

    pub(super) fn open_project_file(
        &mut self,
        root: PathBuf,
        relative: PathBuf,
        diff: Option<crate::project_files::git::Diff>,
    ) {
        if !self
            .local_file_projects()
            .any(|(_, project)| Path::new(&project.path) == root)
            || relative.as_os_str().is_empty()
            || !relative
                .components()
                .all(|part| matches!(part, std::path::Component::Normal(_)))
        {
            return;
        }
        let path = root.join(&relative);
        if let Some(tab) = self
            .project_files
            .tabs
            .iter_mut()
            .find(|tab| tab.path == path)
        {
            tab.diff = diff;
        } else {
            let tab = ProjectFileTab {
                name: path.file_name().unwrap().to_string_lossy().into_owned(),
                preview: true,
                root,
                path: path.clone(),
                diff,
            };
            self.open_file_preview(tab);
        }
        self.show_project_files(path);
    }

    fn open_file_preview(&mut self, tab: ProjectFileTab) {
        if let Some(preview) = self.project_files.tabs.iter_mut().find(|tab| tab.preview) {
            *preview = tab;
        } else {
            self.project_files.tabs.push(tab);
        }
    }

    pub(super) fn pin_file_tab(&mut self) {
        if let Some(tab) = self
            .project_files
            .tabs
            .iter_mut()
            .find(|tab| Some(&tab.path) == self.project_files.active.as_ref())
        {
            tab.preview = false;
        }
    }

    pub(super) fn show_project_files(&mut self, path: PathBuf) {
        if self.project_files.tabs.iter().any(|tab| tab.path == path) {
            self.project_files.active = Some(path);
            self.mission = None;
            self.quick_open = None;
            if self.settings_open {
                self.close_settings();
            }
        }
    }

    pub(super) fn close_project_files(&mut self, path: &Path) {
        let Some(index) = self
            .project_files
            .tabs
            .iter()
            .position(|tab| tab.path == path)
        else {
            return;
        };
        self.project_files.tabs.remove(index);
        if self.project_files.active.as_deref() == Some(path) {
            self.project_files.active = self
                .project_files
                .tabs
                .get(index)
                .or_else(|| self.project_files.tabs.last())
                .map(|tab| tab.path.clone());
        }
    }

    pub(super) fn close_all_project_files(&mut self) {
        self.project_files = ProjectFiles::default();
    }

    pub(super) fn show_conversations(&mut self) {
        self.project_files.active = None;
    }

    pub(super) fn show_window_tab(&mut self, tab: WindowTab) {
        match tab {
            WindowTab::Conversation(tab) => {
                self.show_conversations();
                self.show_tab(tab);
            }
            WindowTab::ProjectFiles(root) => self.show_project_files(root),
        }
    }
}

#[cfg(test)]
mod history_tests {
    use super::super::fixtures::*;
    use super::*;
    use meerkat_protocol::view::{ClientReplyPayload, SessionResource};

    #[test]
    fn commit_history_uses_only_the_selected_local_projects_ready_worktree() {
        let a = address("worktree-history");
        let path = std::env::temp_dir().join("linked");
        let cwd = path.join("app");
        let mut session = summary(&a, "Fix");
        session.cwd = cwd.to_string_lossy().into_owned();
        let (mut state, _dir) = listing(vec![session], vec![project("/p/app", "app")]);
        state.apply(Action::Select(Selection::session(&host(), &a)));
        assert!(state.session_history_worktree(&host(), "/p/app").is_none());
        let mut tree = worktree(&a, Some("fix"));
        tree.path = Some(path.to_string_lossy().into_owned());
        give(
            &mut state,
            key(&a, SessionResource::Worktree),
            ClientReplyPayload::SessionWorktree(Box::new(tree)),
        );
        assert_eq!(
            state.session_history_worktree(&host(), "/p/app"),
            Some(cwd.as_path())
        );
        assert!(state.session_history_worktree(&host(), "/other").is_none());
    }
}
