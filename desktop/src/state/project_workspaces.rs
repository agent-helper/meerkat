use super::State;
use meerkat::config::project_workspaces::{Edit, Workspace};

impl State {
    pub(crate) fn active_project_workspace(&self) -> Option<&Workspace> {
        let catalog = &self.config.project_workspaces;
        self.sidebar_workspace
            .and_then(|id| catalog.get(id))
            .or_else(|| catalog.items().first())
    }

    pub(super) fn set_sidebar_workspaces(&mut self, show: bool) {
        self.sidebar_workspaces = show;
        if self.config.sidebar_workspaces != show {
            self.config.sidebar_workspaces = show;
            self.changed();
        }
    }

    pub(super) fn select_project_workspace(&mut self, id: u64) {
        if self.config.project_workspaces.get(id).is_some() {
            self.sidebar_workspace = Some(id);
            if self.config.sidebar_workspace != Some(id) {
                self.config.sidebar_workspace = Some(id);
                self.changed();
            }
        }
    }

    pub(super) fn edit_project_workspace(&mut self, edit: Edit) {
        if self.configuration_load_failed || self.configuration_recovery_pending {
            self.project_workspace_error = Some(
                self.locale()
                    .text(
                        "Settings are unavailable. Try again after settings load.",
                        "设置暂不可用，请在设置加载后重试。",
                    )
                    .into(),
            );
            return;
        }
        let creating = matches!(edit, Edit::Create(_));
        let removing = match edit {
            Edit::Remove(id) => Some(id),
            _ => None,
        };
        let result = self
            .config
            .project_workspaces
            .edited(edit)
            .map_err(|problem| problem.text(self.locale()).to_owned());
        let result = result.and_then(|(catalog, active)| {
            let mut config = self.config.clone();
            config.project_workspaces = catalog;
            if let Some(id) = active
                && (creating || !self.settings_open)
            {
                config.sidebar_workspace = Some(id);
            } else if removing.is_some()
                && config
                    .sidebar_workspace
                    .is_some_and(|id| config.project_workspaces.get(id).is_none())
            {
                config.sidebar_workspace =
                    config.project_workspaces.items().first().map(Workspace::id);
            }
            config.save(&self.config_path)?;
            self.config = config;
            self.sidebar_workspace = self
                .config
                .sidebar_workspace
                .filter(|id| self.config.project_workspaces.get(*id).is_some());
            self.position_autosave = true;
            if let Some(id) = active {
                if creating {
                    self.sidebar_workspace = Some(id);
                    self.apply(crate::tray::Action::OpenSettingsPage(
                        super::SettingsPage::Workspace(id),
                    ));
                } else if !self.settings_open {
                    self.sidebar_workspace = Some(id);
                }
            }
            self.project_workspaces_revision = self.project_workspaces_revision.wrapping_add(1);
            self.configuration_saved();
            Ok(())
        });
        self.project_workspace_error = result.err();
    }
}
