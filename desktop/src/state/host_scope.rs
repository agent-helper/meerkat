//! The Host the main window shows: one at a time (this computer's first), or every Host at
//! once on request. Each scope comes back to the session it showed last; opening another
//! Host's session from a notification or the search follows it there. Every Host stays
//! connected whatever is shown: notifications and the search span them all.
use super::{Selection, State};
use crate::operation_text::LinkTone;
use crate::session_list::{self, Status};
use meerkat_protocol::view::HostId;

/// A Host by its role: this computer's (which has no ID until it answers) or a saved
/// remote one.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum HostKey {
    Local,
    Remote(HostId),
}

/// What the sidebar lists.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum HostScope {
    One(HostKey),
    /// Every Host used, each under its own header.
    All,
}

impl Default for HostScope {
    fn default() -> Self {
        Self::One(HostKey::Local)
    }
}

/// A Host the window uses, as its lists and menus show it.
#[derive(Clone, Debug, PartialEq)]
pub struct UsedHost {
    pub key: HostKey,
    /// Once connected.
    pub id: Option<HostId>,
    /// Its name here: "This computer", or a remote Host's alias or computer name.
    pub name: String,
    /// What its computer is called (the remote Host's own name, this computer's).
    pub machine: String,
    pub tone: LinkTone,
    /// How its connection stands, while it is not connected.
    pub status: Option<String>,
}

impl UsedHost {
    pub(crate) fn known_id(&self) -> Option<&HostId> {
        match &self.key {
            HostKey::Local => self.id.as_ref(),
            HostKey::Remote(id) => Some(id),
        }
    }
}

impl State {
    /// Every Host the window uses, in the order listed: this machine's while its service
    /// is used, then the saved remote ones.
    pub fn used_hosts(&self) -> Vec<UsedHost> {
        use crate::operation_text::{
            connecting, local_setup, local_setup_tone, remote_link_status,
        };
        use meerkat_client::ConnectionState;
        let locale = self.locale();
        let hosts = &self.hosts;
        let link = |id: &HostId| {
            let (tone, text) = remote_link_status(hosts, id, locale);
            let connected = hosts
                .slot(id)
                .is_some_and(|slot| slot.connection_state == ConnectionState::Connected);
            (tone, (!connected).then_some(text))
        };
        let mut used = Vec::new();
        if hosts.policy() == crate::host_setup::LocalHostPolicy::Managed {
            let id = hosts
                .local_id()
                .filter(|id| hosts.slot(id).is_some())
                .cloned();
            let (tone, status) = match &id {
                Some(id) => link(id),
                None => (
                    local_setup_tone(&hosts.local_setup),
                    Some(
                        local_setup(&hosts.local_setup, locale)
                            .unwrap_or_else(|| connecting(locale).into()),
                    ),
                ),
            };
            let machine = id
                .as_ref()
                .and_then(|id| hosts.slot(id)?.machine.as_ref())
                .map(|machine| machine.name.clone())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| crate::remote_hosts::this_computer().to_owned());
            used.push(UsedHost {
                key: HostKey::Local,
                id,
                name: locale.text("This computer", "本机").into(),
                machine,
                tone,
                status,
            });
        }
        for remote in hosts.remotes() {
            let Ok(id) = HostId::new(remote.host_id.clone()) else {
                continue;
            };
            if hosts.local_id() == Some(&id) {
                continue;
            }
            let (tone, status) = link(&id);
            used.push(UsedHost {
                key: HostKey::Remote(id.clone()),
                id: hosts.slot(&id).is_some().then_some(id),
                name: remote.alias.clone().unwrap_or_else(|| remote.name.clone()),
                machine: remote.name.clone(),
                tone,
                status,
            });
        }
        used
    }

    /// The key of the Host of `id`.
    pub fn host_key(&self, id: &HostId) -> HostKey {
        if self.hosts.local_id() == Some(id) {
            HostKey::Local
        } else {
            HostKey::Remote(id.clone())
        }
    }

    /// What the sidebar lists now: the scope chosen while it still holds, else the first
    /// Host used; with no Host at all, every one (none).
    pub fn host_scope(&self) -> HostScope {
        let used = self.used_hosts();
        match &self.host_scope {
            HostScope::All if used.len() > 1 => HostScope::All,
            HostScope::One(key) if used.iter().any(|host| &host.key == key) => {
                self.host_scope.clone()
            }
            _ => used
                .first()
                .map_or(HostScope::All, |host| HostScope::One(host.key.clone())),
        }
    }

    /// The Hosts the sidebar lists now.
    pub fn scoped_hosts(&self) -> Vec<UsedHost> {
        let used = self.used_hosts();
        match self.host_scope() {
            HostScope::All => used,
            HostScope::One(key) => used.into_iter().filter(|host| host.key == key).collect(),
        }
    }

    /// The connected Host of the one scope shown, if one is.
    pub(super) fn scoped_id(&self) -> Option<&HostId> {
        match self.host_scope() {
            HostScope::One(HostKey::Local) => self.hosts.local_id(),
            HostScope::One(HostKey::Remote(id)) => self.hosts.slot(&id).map(|slot| &slot.host_id),
            HostScope::All => None,
        }
    }

    /// How many sessions of Host `host` wait on the user, archived ones aside.
    #[cfg(test)]
    pub fn waiting_on(&self, host: &HostId) -> usize {
        self.snapshot(host).map_or(0, |snapshot| {
            snapshot
                .sessions
                .iter()
                .filter(|row| session_list::status(row) == Status::NeedsInput)
                .count()
        })
    }

    /// Shows `target`, coming back to what it showed last (else, for one Host, its first
    /// session listed). A scope not offered now is ignored.
    pub(super) fn switch_host(&mut self, target: HostScope) {
        let used = self.used_hosts();
        let offered = match &target {
            HostScope::All => used.len() > 1,
            HostScope::One(key) => used.iter().any(|host| &host.key == key),
        };
        if !offered {
            return;
        }
        if self.settings_open {
            self.close_settings();
        }
        // Tabs kept: the sidebar shows another Host, the tab shown stays.
        if !self.tabs.pinned.is_empty() {
            self.host_scope = target;
            return;
        }
        let current = self.host_scope();
        self.last_selection
            .insert(current, self.chat.selection.clone());
        let remembered = self
            .last_selection
            .get(&target)
            .cloned()
            .filter(|selection| selection.as_ref().is_none_or(|s| self.still_there(s)));
        let next = match (remembered, &target) {
            (Some(remembered), _) => remembered,
            (None, HostScope::All) => self.chat.selection.clone(),
            (None, HostScope::One(key)) => self.first_session(key),
        };
        self.host_scope = target;
        match next {
            Some(selection) => self.open_selection(selection),
            None => {
                self.chat.selection = None;
                self.tabs.preview = None;
                self.follow_selection();
            }
        }
    }

    /// A selection made: one Host shown follows the Host of what is selected, and the scope
    /// remembers it.
    pub(super) fn follow_host(&mut self, selection: &Selection) {
        let host = match selection {
            Selection::Session { host_id, .. } => Some(host_id.clone()),
            Selection::Draft(id) => self.chat.drafts.get(id).map(|draft| draft.host_id.clone()),
        };
        if let (HostScope::One(shown), Some(host)) = (self.host_scope(), host) {
            let key = self.host_key(&host);
            if key != shown {
                self.host_scope = HostScope::One(key);
            }
        }
        self.last_selection
            .insert(self.host_scope(), Some(selection.clone()));
    }

    /// Whether what `selection` shows is still listed (a session) or kept (a draft).
    pub(super) fn still_there(&self, selection: &Selection) -> bool {
        match selection {
            Selection::Session { host_id, address } => self.summary(host_id, address).is_some(),
            Selection::Draft(id) => self.chat.drafts.contains_key(id),
        }
    }

    /// The first session the sidebar lists for Host `key`, archived ones aside.
    fn first_session(&self, key: &HostKey) -> Option<Selection> {
        let id = match key {
            HostKey::Local => self.hosts.local_id()?.clone(),
            HostKey::Remote(id) => id.clone(),
        };
        let snapshot = self.snapshot(&id)?;
        let rows = snapshot
            .sessions
            .iter()
            .filter(|row| session_list::status(row) != Status::Archived)
            .collect();
        let groups = session_list::groups(rows, &snapshot.projects, false);
        let row = groups.first()?.rows.first()?;
        Some(Selection::session(&id, &row.address))
    }
}
