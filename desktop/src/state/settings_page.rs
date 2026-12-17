//! Which Settings page the main window shows: one of the app's, or one Host's with the part
//! of it chosen. Every Host is its own page, so no page asks which Host it is about; the
//! Host chosen is the one the Host pages read (`Hosts::settings_host`). Not persisted.
use super::{HostKey, State};

/// A Settings page.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum SettingsPage {
    #[default]
    General,
    Interface,
    Notifications,
    Pet,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    Buddy,
    Shortcuts,
    Account,
    Workspaces,
    Workspace(u64),
    Host(HostKey),
    About,
}

/// A part of a Host's page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum HostTab {
    #[default]
    Overview,
    Agents,
    /// What the Agents' accounts have left of their plans.
    Usage,
    Github,
    Worktrees,
    Remote,
}

impl State {
    /// The page shown: the one chosen while it is still there (a remote Host forgotten
    /// leaves General).
    pub fn settings_page(&self) -> SettingsPage {
        match &self.settings_page {
            SettingsPage::Workspace(id) if self.config.project_workspaces.get(*id).is_none() => {
                SettingsPage::Workspaces
            }
            SettingsPage::Host(HostKey::Remote(id)) if !self.hosts.is_remote(id) => {
                SettingsPage::General
            }
            SettingsPage::Account if crate::cloud_account::configured_origin().is_none() => {
                SettingsPage::General
            }
            page => page.clone(),
        }
    }

    /// The part of a Host's page shown.
    pub fn host_tab(&self) -> HostTab {
        self.host_tab
    }

    /// Opens Settings on `page`; a Host's opens on its overview, and its pages read it.
    pub(super) fn open_settings_page(&mut self, page: SettingsPage) {
        if let SettingsPage::Host(key) = &page {
            self.expanded_settings_host = Some(key.clone());
            self.host_tab = HostTab::Overview;
            self.manage_host(key);
        }
        self.settings_page = page;
    }

    pub(super) fn refresh_trusted_directories(&mut self) {
        use meerkat_protocol::view::{
            ClientOperation, DeviceRole, ProjectOperation, WorkspaceOperation,
        };
        match self.settings_page() {
            SettingsPage::Host(HostKey::Local) => {
                let Some(dir) = self.config_path.parent() else {
                    return;
                };
                match meerkat_service_manager::trusted_directories::list(dir) {
                    Ok(roots) => {
                        self.settings_client.local_roots = roots;
                        self.settings_client.local_roots_error = None;
                    }
                    Err(error) => {
                        self.settings_client.local_roots.clear();
                        self.settings_client.local_roots_error = Some(error.to_string());
                    }
                }
            }
            SettingsPage::Host(HostKey::Remote(id)) => {
                self.settings_client.remote_roots = None;
                if self.settings_online()
                    && self.settings_slot().is_some_and(|slot| {
                        slot.host_id == id && slot.client.welcome.role == DeviceRole::Owner
                    })
                {
                    let read = ClientOperation::Projects(ProjectOperation::Workspace(
                        WorkspaceOperation::Roots,
                    ));
                    self.settings_client.remote_roots =
                        self.ask_local(read, None).map(|ticket| (id, ticket));
                }
            }
            _ => {}
        }
    }

    /// The Host pages read Host `key`.
    pub(crate) fn manage_host(&mut self, key: &HostKey) {
        let chosen = match key {
            HostKey::Local => None,
            HostKey::Remote(id) => Some(id.clone()),
        };
        if self.hosts.chosen() != chosen.as_ref() {
            self.apply(crate::tray::Action::SetSettingsHost(chosen));
        }
    }
}
