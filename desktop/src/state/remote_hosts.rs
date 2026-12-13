//! Remote Hosts in State: what pairing came to, saved in the config before the client is
//! asked for, what each is called here, and leaving a Host the window no longer shows.

use super::{Selection, State};
use crate::hosts::RemoteHostEvent;
use crate::tray::Action;
use meerkat::config::RemoteHostConfig;
use meerkat_protocol::view::HostId;

/// Longest alias kept, in characters (the field takes no more).
pub(crate) const MAX_HOST_ALIAS_CHARS: usize = 64;

impl State {
    pub(super) fn begin_configuration_recovery(&mut self) -> u64 {
        self.configuration_recovery_generation =
            self.configuration_recovery_generation.wrapping_add(1);
        self.configuration_recovery_pending = true;
        self.configuration_recovery_generation
    }

    pub(super) fn configuration_recovered(
        &mut self,
        result: Result<Box<meerkat::config::Config>, String>,
        generation: u64,
    ) {
        if generation != self.configuration_recovery_generation
            || !self.configuration_recovery_pending
        {
            return;
        }
        self.configuration_recovery_pending = false;
        match result {
            Ok(config) => {
                self.configuration_load_failed = false;
                self.configuration_saved();
                self.activate_recovered_configuration(*config);
            }
            Err(error) => {
                self.configuration_save_failed = self.dirty_since.is_some();
                self.error = Some(error);
            }
        }
        for action in std::mem::take(&mut self.deferred_configuration_actions) {
            self.apply(action);
        }
    }

    pub(super) fn remote_host(&mut self, event: RemoteHostEvent) {
        match event {
            RemoteHostEvent::EndpointIdentity(id) => self.hosts.endpoint_identity = Some(id),
            RemoteHostEvent::Paired(mut remote) => {
                let Ok(host_id) = HostId::new(remote.host_id.clone()) else {
                    self.hosts
                        .pair_failed("The Host sent an invalid ID.".into());
                    return;
                };
                // This machine's own Host, paired over the network: it is one Host, shown
                // through local IPC already.
                if self.hosts.local_id() == Some(&host_id) {
                    self.hosts.paired_local();
                    return;
                }
                let mut proposed = self.config.clone();
                match proposed
                    .remote_hosts
                    .iter_mut()
                    .find(|known| known.host_id == remote.host_id)
                {
                    // Paired again: how it is reached is new, what it is called here is not.
                    Some(known) => {
                        remote.alias = known.alias.clone();
                        *known = remote.clone();
                    }
                    None => proposed.remote_hosts.push(remote.clone()),
                }
                if let Err(error) = proposed.save(&self.config_path) {
                    self.error = Some(error.clone());
                    self.hosts.pair_failed(error);
                    return;
                }
                self.config = proposed;
                self.configuration_saved();
                self.hosts.connect_remote(remote);
                self.hosts.paired(host_id);
            }
            RemoteHostEvent::PairFailed(reason) => self.hosts.pair_failed(reason),
            RemoteHostEvent::DiscoveredRoute { host_id, route } => {
                if self.configuration_recovery_pending || self.configuration_load_failed {
                    return;
                }
                self.edit_remote(&host_id, |remote| {
                    if remote.managed.as_ref() == Some(&route.control)
                        && remote.peer.binding().endpoint_id == route.candidates.endpoint_id
                        && route.record.revision > remote.managed_route_revision
                        && remote
                            .peer
                            .set_routes(
                                route.candidates.addresses.clone(),
                                route.candidates.relay_urls.clone(),
                            )
                            .is_ok()
                    {
                        remote.managed_route_revision = route.record.revision;
                    }
                });
            }
            RemoteHostEvent::ConnectFailed {
                host_id,
                error,
                retrying,
            } => {
                self.hosts.remote_failed(host_id, error, retrying);
            }
        }
    }

    /// Apply the ordinary local client transition without a speculative settings save.
    pub(super) fn activate_local_host_policy(&mut self, used: bool) {
        let local = self.hosts.local_id().cloned();
        self.hosts.use_local(used);
        if !used && let Some(local) = local {
            self.leave_host(&local);
            self.forget_host_views(&local);
        }
    }

    fn activate_recovered_configuration(&mut self, config: meerkat::config::Config) {
        // Reconcile Hosts first without publishing the previous runtime layout.
        self.position_autosave = false;
        let removed: Vec<_> = self
            .hosts
            .remotes()
            .iter()
            .filter(|old| !config.remote_hosts.iter().any(|r| r.host_id == old.host_id))
            .filter_map(|r| HostId::new(r.host_id.clone()).ok())
            .collect();
        for id in removed {
            self.hosts.forget_remote(&id);
            if self.hosts.local_id() != Some(&id) {
                self.leave_host(&id);
                self.forget_host_views(&id);
            }
        }
        let previous = self.config.external_sessions.source_filter();
        self.config = config;
        let filter = self.config.external_sessions.source_filter();
        if previous != filter {
            self.change_session_source_filter(filter);
        }
        self.activate_local_host_policy(self.config.use_local_host);
        for remote in self.config.remote_hosts.clone() {
            if let Ok(id) = HostId::new(remote.host_id.clone()) {
                // Unchanged remote connections and the IPC slot remain intact.
                if self.hosts.remotes().iter().any(|saved| saved == &remote) {
                    continue;
                }
                if self.hosts.local_id() != Some(&id) {
                    self.hosts.disconnect_remote(&id);
                }
                self.hosts.connect_remote(remote);
            }
        }
        self.hosts.choose_settings_host(
            self.config
                .settings_host
                .clone()
                .and_then(|id| HostId::new(id).ok()),
        );
        if matches!(self.settings_page, super::SettingsPage::Host(_)) {
            let key = self
                .hosts
                .chosen()
                .cloned()
                .map_or(super::HostKey::Local, super::HostKey::Remote);
            self.expanded_settings_host = Some(key.clone());
            self.settings_page = super::SettingsPage::Host(key);
        }
        // Activate the recovered workspace through the startup path. Ordinary future
        // tab edits can then save normally; invalid layouts retain its explicit guard.
        self.tabs = Default::default();
        self.chat.selection = None;
        self.startup_session_pending = true;
        self.position_autosave = true;
        self.restore_workspace();
    }

    /// A remote Host's handshake named its computer `name`: what is saved follows (a Host
    /// that names nothing keeps the name it had).
    pub(super) fn machine_named(&mut self, host_id: &HostId, name: &str) {
        if !name.is_empty()
            && !self.configuration_recovery_pending
            && !self.configuration_load_failed
        {
            self.edit_remote(host_id, |remote| remote.name = name.to_owned());
        }
    }

    pub(super) fn save_managed_welcome(
        &mut self,
        host_id: &HostId,
        managed: &meerkat_protocol::v1::ManagedConnection,
    ) {
        if self.hosts.local_id() == Some(host_id)
            || self.configuration_recovery_pending
            || self.configuration_load_failed
        {
            return;
        }
        self.edit_remote(host_id, |remote| {
            let config =
                meerkat_connectivity::managed::ControlConfig::from_welcome(managed.clone());
            if config
                .as_ref()
                .is_some_and(|config| remote.managed.as_ref() != Some(config))
                && let Some(config) = crate::remote_hosts::apply_managed_welcome(
                    &mut remote.peer,
                    Some(managed.clone()),
                )
            {
                remote.managed = Some(config);
                remote.managed_route_revision = 0;
            }
        });
    }

    /// The alias of a saved remote Host: edited in Settings, saved only here.
    pub(super) fn rename_host(&mut self, action: Action) {
        match action {
            Action::BeginHostRename(host_id) => {
                let Some(remote) = self.saved_remote(&host_id) else {
                    return;
                };
                let alias = remote.alias.clone().unwrap_or_default();
                self.host_rename = Some((host_id, alias));
            }
            Action::EditHostAlias(alias) => {
                if let Some((_, draft)) = &mut self.host_rename {
                    *draft = alias;
                }
            }
            Action::SaveHostAlias => {
                let Some((host_id, alias)) = self.host_rename.take() else {
                    return;
                };
                let alias = alias
                    .trim()
                    .chars()
                    .take(MAX_HOST_ALIAS_CHARS)
                    .collect::<String>();
                let alias = Some(alias.trim().to_owned()).filter(|alias| !alias.is_empty());
                self.edit_remote(&host_id, |remote| remote.alias = alias.clone());
            }
            Action::CancelHostRename => self.host_rename = None,
            _ => {}
        }
    }

    /// Reaches saved remote Host `host_id` at `address` first and through the relay at
    /// `relay` when that does not answer (empty: direct only): checked, saved, then
    /// connected anew, though it was disconnected here. A refusal changes nothing and says
    /// why.
    pub(super) fn set_connection(&mut self, host_id: HostId, address: &str, relay: &str) {
        let Some(saved) = self.saved_remote(&host_id).cloned() else {
            return;
        };
        let checked = connection(&saved, address.trim(), relay.trim());
        let changed = match checked {
            // Saving how it is reached connects it, though it was disconnected here.
            Ok(changed) => RemoteHostConfig {
                disconnected: false,
                ..changed
            },
            Err(error) => {
                self.connection_error = Some((host_id, error.to_string()));
                return;
            }
        };
        self.connection_error = None;
        if changed == saved {
            return;
        }
        let mut proposed = self.config.clone();
        if let Some(record) = proposed
            .remote_hosts
            .iter_mut()
            .find(|remote| remote.host_id == host_id.as_str())
        {
            *record = changed.clone();
        }
        if let Err(error) = proposed.save(&self.config_path) {
            self.error = Some(error.clone());
            self.connection_error = Some((host_id, error));
            return;
        }
        self.config = proposed;
        self.configuration_saved();
        self.hosts.reconnect_remote(changed);
    }

    /// The user disconnects saved remote Host `host_id` here (or connects it again): saved
    /// at once, so a restart keeps it so; the pairing stays either way.
    pub(super) fn set_remote_disconnected(&mut self, host_id: &HostId, disconnected: bool) {
        if self
            .saved_remote(host_id)
            .is_none_or(|remote| remote.disconnected == disconnected)
        {
            return;
        }
        if let Some(record) = self
            .config
            .remote_hosts
            .iter_mut()
            .find(|remote| remote.host_id == host_id.as_str())
        {
            record.disconnected = disconnected;
        }
        self.save_now();
        if disconnected {
            self.hosts.disconnect_remote(host_id);
        } else {
            self.hosts.connect_again(host_id);
        }
    }

    /// The saved record of remote Host `host_id`; never this machine's own.
    fn saved_remote(&self, host_id: &HostId) -> Option<&RemoteHostConfig> {
        if !self.hosts.is_remote(host_id) {
            return None;
        }
        self.config
            .remote_hosts
            .iter()
            .find(|remote| remote.host_id == host_id.as_str())
    }

    /// Edits how saved remote Host `host_id` is shown, in the config and in Hosts alike,
    /// and saves it when that changed it. Nothing reconnects.
    fn edit_remote(&mut self, host_id: &HostId, edit: impl Fn(&mut RemoteHostConfig)) {
        let Some(saved) = self
            .config
            .remote_hosts
            .iter_mut()
            .find(|remote| remote.host_id == host_id.as_str())
        else {
            return;
        };
        let before = saved.clone();
        edit(saved);
        if *saved != before {
            self.hosts.edit_remote(host_id, &edit);
            self.save_now();
        }
    }

    /// The window stops showing `host_id`: a session of it is no longer selected.
    pub(super) fn leave_host(&mut self, host_id: &HostId) {
        self.close_host_tabs(host_id);
        if matches!(&self.chat.selection, Some(Selection::Session { host_id: shown, .. }) if shown == host_id)
        {
            self.chat.selection = None;
        }
    }
}

/// Check route hints while keeping the authenticated identity intact.
fn connection(
    saved: &RemoteHostConfig,
    address: &str,
    relay: &str,
) -> Result<RemoteHostConfig, meerkat_client::ClientError> {
    let mut updated = saved.clone();
    crate::remote_hosts::edit_peer_routes(&mut updated.peer, Some(address), Some(relay))?;
    Ok(updated)
}
