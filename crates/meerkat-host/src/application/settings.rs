//! Host business settings as clients change them: each change names the revision it was
//! made against, is saved whole before it counts, and applies at once unless a field can
//! only take effect on restart, which then waits as pending.

use super::{ConnectionId, failure};
use crate::host_core::{HostCore, HostSettings};
use meerkat_protocol::view::{
    self as wire, ClientReplyPayload, HostSettingsPatch, HostSettingsSnapshot, OperationFailure,
    SettingsUpdateOutcome,
};

/// The version of the settings clients read and write against; it moves with every change
/// a client could see, whoever made it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SettingsRevision(pub u64);

/// A settings model: which of its fields only a restart applies.
pub trait SettingsModel: Clone + PartialEq {
    /// The fields that differ from `self` (what runs) in `next` and apply only on restart.
    fn restart_only(&self, next: &Self) -> Vec<String>;
    /// `self` with every field of `next` that applies while running.
    fn with_hot(&self, next: &Self) -> Self;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsUpdateError {
    /// Another change came first; the caller reads again.
    Conflict {
        current: SettingsRevision,
    },
    Invalid(String),
    /// Nothing was applied; what runs is what ran before.
    SaveFailed(String),
}

/// Settings with their revision: what runs (`effective`) and, when a saved change waits for
/// a restart, what the next run will load (`pending`).
#[derive(Clone, Debug)]
pub struct Versioned<T> {
    revision: SettingsRevision,
    effective: T,
    pending: Option<T>,
}

impl<T: SettingsModel> Versioned<T> {
    pub fn new(revision: SettingsRevision, effective: T) -> Self {
        Self {
            revision,
            effective,
            pending: None,
        }
    }

    pub fn revision(&self) -> SettingsRevision {
        self.revision
    }

    pub fn effective(&self) -> &T {
        &self.effective
    }

    pub fn pending(&self) -> Option<&T> {
        self.pending.as_ref()
    }

    /// What is saved: the pending settings if any, else those running.
    pub fn saved(&self) -> &T {
        self.pending.as_ref().unwrap_or(&self.effective)
    }

    /// Changes what is saved by `change`, made against `expected`. `save` persists the
    /// whole result first; only then does it count, hot fields applying at once.
    pub fn update(
        &mut self,
        expected: SettingsRevision,
        change: impl FnOnce(&mut T) -> Result<(), String>,
        save: impl FnOnce(&T) -> Result<(), String>,
    ) -> Result<SettingsUpdateOutcome, SettingsUpdateError> {
        update(
            &mut self.revision,
            &mut self.effective,
            &mut self.pending,
            expected,
            change,
            save,
        )
    }

    /// What a new run starts with: what was saved.
    pub fn restart(&mut self) {
        if let Some(pending) = self.pending.take() {
            self.effective = pending;
        }
    }
}

/// [`Versioned::update`] over settings kept in separate places, as the Host keeps its own.
pub(crate) fn update<T: SettingsModel>(
    revision: &mut SettingsRevision,
    effective: &mut T,
    pending: &mut Option<T>,
    expected: SettingsRevision,
    change: impl FnOnce(&mut T) -> Result<(), String>,
    save: impl FnOnce(&T) -> Result<(), String>,
) -> Result<SettingsUpdateOutcome, SettingsUpdateError> {
    if expected != *revision {
        return Err(SettingsUpdateError::Conflict { current: *revision });
    }
    let saved = pending.as_ref().unwrap_or(effective);
    let mut next = saved.clone();
    change(&mut next).map_err(SettingsUpdateError::Invalid)?;
    let restart = effective.restart_only(&next);
    if next == *saved {
        // Nothing to save; the answer says what holds now.
        return Ok(outcome(*revision, restart));
    }
    save(&next).map_err(SettingsUpdateError::SaveFailed)?;
    revision.0 += 1;
    if restart.is_empty() {
        *effective = next;
        *pending = None;
    } else {
        *effective = effective.with_hot(&next);
        *pending = Some(next);
    }
    Ok(outcome(*revision, restart))
}

fn outcome(revision: SettingsRevision, restart: Vec<String>) -> SettingsUpdateOutcome {
    if restart.is_empty() {
        SettingsUpdateOutcome::Applied {
            revision: revision.0,
        }
    } else {
        SettingsUpdateOutcome::RestartRequired {
            revision: revision.0,
            fields: restart,
        }
    }
}

/// Every Host setting applies while running today; this is where one that cannot would say so.
impl SettingsModel for HostSettings {
    fn restart_only(&self, _next: &Self) -> Vec<String> {
        Vec::new()
    }

    fn with_hot(&self, next: &Self) -> Self {
        next.clone()
    }
}

fn wire_provider(provider: crate::runtime::Provider) -> wire::Provider {
    match provider {
        crate::runtime::Provider::Claude => wire::Provider::Claude,
        crate::runtime::Provider::Antigravity => wire::Provider::Antigravity,
        crate::runtime::Provider::Codex => wire::Provider::Codex,
    }
}

fn host_provider(provider: wire::Provider) -> crate::runtime::Provider {
    match provider {
        wire::Provider::Claude => crate::runtime::Provider::Claude,
        wire::Provider::Antigravity => crate::runtime::Provider::Antigravity,
        wire::Provider::Codex => crate::runtime::Provider::Codex,
    }
}

/// What clients see of the Host's settings: the runtimes it finds by itself and the port it
/// last listened on are its own bookkeeping, not settings.
pub(crate) fn project(settings: &HostSettings) -> wire::HostSettings {
    let path = |provider| {
        settings
            .runtime_paths
            .get(provider)
            .map(|path| path.to_string_lossy().into_owned())
    };
    wire::HostSettings {
        default_provider: wire_provider(settings.chat_agent),
        runtime_paths: [
            crate::runtime::Provider::Claude,
            crate::runtime::Provider::Codex,
            crate::runtime::Provider::Antigravity,
        ]
        .into_iter()
        .map(|provider| (wire_provider(provider), path(provider)))
        .collect(),
        remote_enabled: settings.remote.enabled,
        hide_claude_imports: settings.codex.hide_claude_imports,
        peer_connectivity: settings.remote.peer.as_ref().map(|p| p.project()),
    }
}

fn apply_patch(settings: &mut HostSettings, patch: HostSettingsPatch) -> Result<(), String> {
    if let Some(peer) = patch.peer_connectivity {
        settings.remote.peer = Some(crate::host_core::settings::PeerConfig::from_wire(
            peer,
            settings.remote.peer.as_ref(),
        )?);
    }
    if let Some(provider) = patch.default_provider {
        settings.chat_agent = host_provider(provider);
    }
    for (provider, path) in patch.runtime_paths {
        settings
            .runtime_paths
            .set(host_provider(provider), path.map(Into::into));
    }
    if let Some(enabled) = patch.remote_enabled {
        settings.remote.enabled = enabled;
        if enabled && settings.remote.peer.is_none() {
            // First provisioning is an explicit settings operation, never startup.
            settings.remote.peer = Some(crate::host_core::settings::PeerConfig::default());
        }
    }
    if let Some(hide) = patch.hide_claude_imports {
        settings.codex.hide_claude_imports = hide;
    }
    settings.validate()
}

impl HostCore {
    pub(crate) fn settings_snapshot(&self) -> HostSettingsSnapshot {
        HostSettingsSnapshot {
            revision: self.settings_revision.0,
            effective: project(&self.settings),
            pending: self.settings_pending.as_ref().map(project),
            error: self
                .settings_error
                .as_ref()
                .map(|message| OperationFailure {
                    code: "settings_error".into(),
                    message: message.clone(),
                }),
        }
    }

    /// The settings revision follows what clients see of them, whoever changed them: the
    /// desktop's own commands and what the Host finds by itself included.
    pub(crate) fn note_settings_revision(&mut self) {
        let projected = project(&self.settings);
        if projected != self.settings_projected {
            self.settings_projected = projected;
            self.settings_revision.0 += 1;
        }
    }

    /// One client's change to the settings, against the revision it read.
    pub(crate) fn update_settings(
        &mut self,
        _connection: ConnectionId,
        expected_revision: u64,
        patch: HostSettingsPatch,
    ) -> ClientReplyPayload {
        let explicit_peer_retry = patch.peer_connectivity.is_some();
        let before = self.settings.clone();
        let mut pending = self.settings_pending.take();
        let config_dir = self.config_dir.clone();
        let result = update(
            &mut self.settings_revision,
            &mut self.settings,
            &mut pending,
            SettingsRevision(expected_revision),
            |next| apply_patch(next, patch),
            |next| next.save(&config_dir),
        );
        self.settings_pending = pending;
        // Explicit retry also verifies persistence when the values did not change.
        // It cannot close a running endpoint if the current settings cannot be saved.
        let result = result.and_then(|outcome| {
            if explicit_peer_retry && before == self.settings {
                self.settings
                    .save(&config_dir)
                    .map_err(SettingsUpdateError::SaveFailed)?;
            }
            Ok(outcome)
        });
        match result {
            Ok(outcome) => {
                // Saved whole just now: nothing waits to be, and the file is the user's again.
                self.settings_saved();
                self.settings_projected = project(&self.settings);
                self.settings_applied(&before);
                // Replacing the complete peer settings is also an explicit retry intent.
                // A same-value retry keeps the revision and still runs only after save succeeded.
                if explicit_peer_retry
                    && before.remote == self.settings.remote
                    && self.settings.remote.enabled
                {
                    self.remote_command(crate::remote::RemoteCommand::ConfigurePeer(
                        self.settings.remote.peer.clone(),
                        false,
                    ));
                }
                ClientReplyPayload::SettingsUpdate(Box::new(outcome))
            }
            Err(SettingsUpdateError::Conflict { .. }) => failure(
                "revision_conflict",
                "The settings changed since they were read",
            ),
            Err(SettingsUpdateError::Invalid(message)) => failure("invalid_settings", &message),
            Err(SettingsUpdateError::SaveFailed(message)) => {
                log::error!(
                    "Cannot save host settings at {}: {message}",
                    self.config_dir.display()
                );
                self.settings_error = Some(message.clone());
                failure("settings_save_failed", &message)
            }
        }
    }
}
