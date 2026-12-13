use super::State;
use meerkat::config::project_workspaces::{Edit, Workspace};

impl State {
    pub(crate) fn active_project_workspace(&self) -> Option<&Workspace> {
        let catalog = &self.config.project_workspaces;
        self.sidebar_workspace
            .and_then(|id| catalog.get(id))
            .or_else(|| catalog.items().first())
    }

    pub(super) fn select_project_workspace(&mut self, id: u64) {
        if self.config.project_workspaces.get(id).is_some() {
            self.sidebar_workspace = Some(id);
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
        let result = self
            .config
            .project_workspaces
            .edited(edit)
            .map_err(|problem| problem.text(self.locale()).to_owned());
        let result = result.and_then(|(catalog, active)| {
            let mut config = self.config.clone();
            config.project_workspaces = catalog;
            config.save(&self.config_path)?;
            self.config = config;
            self.position_autosave = true;
            if let Some(id) = active {
                if creating {
                    self.select_project_workspace(id);
                    self.apply(crate::tray::Action::OpenSettingsPage(
                        super::SettingsPage::Workspace(id),
                    ));
                } else if !self.settings_open {
                    self.select_project_workspace(id);
                }
            }
            self.project_workspaces_revision = self.project_workspaces_revision.wrapping_add(1);
            self.configuration_saved();
            Ok(())
        });
        self.project_workspace_error = result.err();
    }
}
