//! The Settings window and the project dialogs in [`State`], over a Host's protocol client
//! (`hosts`): Settings' Host pages over the Host they manage ([`Hosts::settings_host`]),
//! the project dialogs over the Host they were opened for. The resources they watch are
//! read from that Host's read model, and the requests they made kept by [`Ticket`] so a
//! page shows how each ended (waiting, a failure by its code, or unknown, which is never
//! sent again).
//!
//! [`Hosts::settings_host`]: crate::hosts::Hosts::settings_host
//!
//! Nothing here waits or polls: [`State::sync_settings`] runs after every Action and acts
//! only on what has arrived, such as a job read again once the resource it changes was.

use super::State;
use crate::hosts::{Hosts, OperationStatus, Ticket};
use meerkat_client::{CachedResource, ConnectionState, NotSentReason};
use meerkat_protocol::view::{
    ClientOperation, ClientReplyPayload, Epoch, GlobalResource, HostId, HostSettings,
    HostSettingsPatch, HostSettingsSnapshot, HostTool, HostToolProbe, IntegrationAction,
    IntegrationJob, IntegrationOperation, IntegrationSnapshot, IntegrationStatus,
    ManagementJobState, OperationFailure, Provider, ResourceKey, RuntimeOperation, RuntimeProbe,
    RuntimeSnapshot,
};
use std::collections::BTreeMap;
use std::sync::Arc;

/// What the Settings window shows, watched as one subscription while it is open, whatever
/// its tab: switching tabs then re-reads nothing.
pub(crate) const SETTINGS_RESOURCES: [GlobalResource; 5] = [
    GlobalResource::Runtimes,
    GlobalResource::Integrations,
    GlobalResource::Remote,
    GlobalResource::Devices,
    GlobalResource::Worktrees,
];

/// This area's watches, each one subscription: the Settings window, a pairing in progress,
/// the project list for the project dialogs, and the local Host's remote control status
/// (its line on the Hosts page) while Settings manage another Host.
const GROUPS: usize = 4;
const SETTINGS: usize = 0;
const PAIRING: usize = 1;
const PROJECTS: usize = 2;
const LOCAL_REMOTE: usize = 3;

/// What the Settings window asked of the Host and keeps showing the outcome of.
#[derive(Debug, Default)]
pub(crate) struct SettingsClient {
    /// What each of this area's watches asked for, and of which Host, as last synced.
    watched: [(Option<HostId>, Vec<ResourceKey>); GROUPS],
    /// The runtime detection asked, while its outcome shows.
    pub detect: Option<Ticket>,
    /// Detection waits for this settings change: a runtime chosen in a file panel.
    detect_after: Option<Ticket>,
    /// The runtime path last sent per Agent, while its outcome shows.
    pub path_edits: BTreeMap<Provider, Ticket>,
    /// The value asked for "hide Claude imports", until the Host's settings show it or the
    /// ask failed.
    pub hide_imports: Option<(bool, Ticket)>,
    /// The last plugin change asked per Agent, and its job.
    pub integrations: BTreeMap<Provider, Job>,
    /// What the project dialogs asked.
    pub(super) projects: super::projects::ProjectWork,
    /// Local grants are read from the selected desktop instance's private catalog.
    pub local_roots: Vec<std::path::PathBuf>,
    pub local_roots_error: Option<String>,
    pub remote_roots: Option<(HostId, Ticket)>,
    /// Whether a Host settings snapshot was seen: one that cannot be read opens Settings,
    /// once.
    settings_seen: bool,
}

/// How a request this area made stands, for a page to show.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Asked<'a> {
    /// Not answered yet.
    Waiting,
    Answered(&'a ClientReplyPayload),
    Failed(&'a OperationFailure),
    /// Never reached the Host: it may be asked again.
    NotSent(&'a NotSentReason),
    /// Reached the Host, its answer lost: it may have run, and is not sent again.
    Unknown,
    Error(&'a str),
}

impl Asked<'_> {
    pub fn waiting(&self) -> bool {
        matches!(self, Asked::Waiting)
    }
}

pub(crate) fn asked(hosts: &Hosts, ticket: Ticket) -> Option<Asked<'_>> {
    Some(match &hosts.operation(ticket)?.status {
        OperationStatus::Queued => Asked::Waiting,
        OperationStatus::Replied(payload) => Asked::Answered(payload),
        OperationStatus::Failed(failure) => Asked::Failed(failure),
        OperationStatus::NotSent(reason) => Asked::NotSent(reason),
        OperationStatus::Unknown { .. }
        | OperationStatus::Resolved(_)
        | OperationStatus::Unresolved(_) => Asked::Unknown,
        OperationStatus::Error(error) => Asked::Error(error),
    })
}

/// A request that starts a job on the Host, and the reads of that job since: the latest job
/// answered is what shows. The job is read again only when the resource it changes was
/// re-read, never on a timer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Job {
    pub start: Ticket,
    read: Option<Ticket>,
    /// The resource as it was when the job was last read (or started).
    seen: Option<Arc<ClientReplyPayload>>,
}

/// A job's ID and how it stands, for the job payloads this area reads.
fn job_of(payload: &ClientReplyPayload) -> Option<(&str, ManagementJobState)> {
    match payload {
        ClientReplyPayload::IntegrationJob(job) => Some((&job.id, job.state)),
        ClientReplyPayload::WorktreeJob(job) => Some((&job.id, job.state)),
        ClientReplyPayload::ProjectImport(job) => Some((&job.id, job.state)),
        _ => None,
    }
}

fn ended(state: ManagementJobState) -> bool {
    !matches!(
        state,
        ManagementJobState::Queued | ManagementJobState::Running
    )
}

impl Job {
    /// The job `start` begins, changing `resource` as it now stands.
    pub fn new(start: Ticket, resource: Option<&CachedResource>) -> Self {
        Self {
            start,
            read: None,
            seen: resource.map(|cached| cached.payload.clone()),
        }
    }

    /// The latest answer that is the job: a read's, else the start's.
    pub fn latest<'a>(&self, hosts: &'a Hosts) -> Option<&'a ClientReplyPayload> {
        let answer = |ticket: Ticket| match &hosts.operation(ticket)?.status {
            OperationStatus::Replied(payload) if job_of(payload).is_some() => Some(&**payload),
            _ => None,
        };
        self.read.and_then(answer).or_else(|| answer(self.start))
    }

    /// The start request, as it stands: a failure here means no job began.
    pub fn started<'a>(&self, hosts: &'a Hosts) -> Option<Asked<'a>> {
        asked(hosts, self.start)
    }

    /// Whether the job is still to end, as far as the desktop knows: asked, or begun and not
    /// read as ended.
    pub fn running(&self, hosts: &Hosts) -> bool {
        match self.latest(hosts).and_then(job_of) {
            Some((_, state)) => !ended(state),
            None => self.started(hosts).is_some_and(|asked| asked.waiting()),
        }
    }

    /// Reads the job again (`read` of its ID) if `resource` was re-read since it was last
    /// read and it has not ended; one read at a time.
    pub(super) fn follow(
        &mut self,
        hosts: &mut Hosts,
        host_id: &HostId,
        resource: Option<&CachedResource>,
        read: impl FnOnce(String) -> ClientOperation,
    ) {
        let Some(resource) = resource else {
            return;
        };
        if self
            .read
            .is_some_and(|ticket| asked(hosts, ticket).is_some_and(|asked| asked.waiting()))
        {
            return;
        }
        if self
            .seen
            .as_ref()
            .is_some_and(|seen| Arc::ptr_eq(seen, &resource.payload))
        {
            return;
        }
        let Some((id, state)) = self.latest(hosts).and_then(job_of) else {
            return;
        };
        if ended(state) {
            return;
        }
        let operation = read(id.to_owned());
        self.seen = Some(resource.payload.clone());
        match hosts.submit(host_id, operation) {
            Ok(ticket) => self.read = Some(ticket),
            Err(refusal) => log::debug!("Job not read again: {refusal:?}"),
        }
    }
}

/// The value of `variant` in a cached payload.
macro_rules! payload {
    ($cached:expr, $variant:ident) => {
        match $cached.payload.as_ref() {
            meerkat_protocol::view::ClientReplyPayload::$variant(value) => Some(&**value),
            _ => None,
        }
    };
}
pub(crate) use payload;

impl State {
    /// An explicit Host page never falls back to another connected Host.
    pub(crate) fn settings_slot(&self) -> Option<&crate::hosts::HostSlot> {
        if self.settings_open
            && let super::SettingsPage::Host(key) = &self.settings_page
        {
            return match key {
                super::HostKey::Local => self.hosts.local(),
                super::HostKey::Remote(id) => self.hosts.slot(id),
            };
        }
        self.hosts.settings_host()
    }

    /// The shown Host's ID (this machine's unless another is shown), once connected.
    pub(crate) fn settings_host_id(&self) -> Option<HostId> {
        Some(self.settings_slot()?.host_id.clone())
    }

    /// Whether the shown Host is connected: only then is anything changed.
    pub(crate) fn settings_online(&self) -> bool {
        self.settings_slot()
            .is_some_and(|slot| slot.connection_state == ConnectionState::Connected)
    }

    /// What the shown Host last gave of `resource`, while it is watched.
    pub(crate) fn settings_read(&self, resource: GlobalResource) -> Option<&CachedResource> {
        self.settings_slot()?
            .read_model
            .get(&ResourceKey::Global(resource))
    }

    /// The local Host's business settings, from its root projection.
    pub(crate) fn host_settings(&self) -> Option<&HostSettingsSnapshot> {
        Some(self.settings_slot()?.read_model.settings()?.0)
    }

    /// What the local Host saved of its settings: what runs, or what waits for a restart.
    pub(crate) fn host_settings_saved(&self) -> Option<&HostSettings> {
        let snapshot = self.host_settings()?;
        Some(snapshot.pending.as_ref().unwrap_or(&snapshot.effective))
    }

    pub(crate) fn runtimes(&self) -> Option<&RuntimeSnapshot> {
        payload!(self.settings_read(GlobalResource::Runtimes)?, Runtimes)
    }

    /// What the Host found of `provider`'s runtime.
    pub(crate) fn runtime_probe(&self, provider: Provider) -> Option<&RuntimeProbe> {
        self.runtimes()?
            .probes
            .iter()
            .find(|probe| probe.provider == provider)
    }

    /// What the Host found of basic CLI dependency `tool`.
    pub(crate) fn host_tool_probe(&self, tool: HostTool) -> Option<&HostToolProbe> {
        self.runtimes()?
            .host_tools
            .iter()
            .find(|probe| probe.tool == tool)
    }

    /// Whether the Host is detecting runtimes, or a detection asked has not been answered.
    pub(crate) fn detecting_runtimes(&self) -> bool {
        let asked = [
            self.settings_client.detect,
            self.settings_client.detect_after,
        ]
        .into_iter()
        .flatten()
        .any(|ticket| asked(&self.hosts, ticket).is_some_and(|asked| asked.waiting()));
        asked
            || self.runtimes().is_some_and(|runtimes| {
                runtimes.probes.iter().any(|probe| probe.busy)
                    || runtimes.host_tools.iter().any(|probe| probe.busy)
            })
    }

    /// How a request of this area stands.
    pub(crate) fn asked(&self, ticket: Ticket) -> Option<Asked<'_>> {
        asked(&self.hosts, ticket)
    }

    /// Queues `operation` for the local Host. A write composed from data read in run
    /// `basis` is bound to it; refused while the Host is not connected.
    pub(super) fn ask_local(
        &mut self,
        operation: ClientOperation,
        basis: Option<Epoch>,
    ) -> Option<Ticket> {
        let host_id = self.settings_host_id()?;
        let result = match basis {
            Some(basis) => self.hosts.submit_from(&host_id, operation, &basis),
            None => self.hosts.submit(&host_id, operation),
        };
        result
            .inspect_err(|refusal| log::debug!("Not sent to the local Host: {refusal:?}"))
            .ok()
    }

    /// Changes the local Host's business settings from the revision last read.
    pub(super) fn update_local_settings(&mut self, patch: HostSettingsPatch) -> Option<Ticket> {
        let host_id = self.settings_host_id()?;
        self.hosts
            .update_settings(&host_id, patch)
            .inspect_err(|refusal| log::debug!("Settings not sent: {refusal:?}"))
            .ok()
    }

    /// The path the Host holds for `provider`'s runtime, as text; empty for automatic.
    fn host_runtime_path(&self, provider: Provider) -> String {
        self.host_settings_saved()
            .and_then(|settings| settings.runtime_paths.get(&provider).cloned().flatten())
            .unwrap_or_default()
    }

    /// The path of `provider`'s runtime as its field shows it: what the user typed, until
    /// the Host's settings have it; empty for automatic.
    pub fn runtime_path(&self, provider: Provider) -> String {
        match self.runtime_path_drafts.get(&provider) {
            Some(draft) => draft.clone(),
            None => meerkat_presentation::paths::plain_path(&self.host_runtime_path(provider)),
        }
    }

    /// Sends the path typed for `provider` once the field is left, if it differs from the
    /// Host's; it shows as typed until the Host's settings have it. A change that failed
    /// keeps it, to be sent again.
    pub(super) fn commit_runtime_path(&mut self, provider: Provider) -> Option<Ticket> {
        let draft = self.runtime_path_drafts.get(&provider)?.clone();
        if draft == self.host_runtime_path(provider) {
            self.runtime_path_drafts.remove(&provider);
            return None;
        }
        let path = draft.trim();
        let patch = HostSettingsPatch {
            runtime_paths: [(provider, (!path.is_empty()).then(|| path.to_owned()))].into(),
            ..Default::default()
        };
        let ticket = self.update_local_settings(patch)?;
        self.settings_client.path_edits.insert(provider, ticket);
        Some(ticket)
    }

    /// Asks the Host to detect the Agents' runtimes again.
    pub(super) fn detect_runtimes(&mut self) {
        if let Some(ticket) =
            self.ask_local(ClientOperation::Runtimes(RuntimeOperation::Detect), None)
        {
            self.settings_client.detect = Some(ticket);
        }
    }

    /// A runtime chosen in a file panel: saved, then detected once the Host has it.
    pub(super) fn choose_runtime_path(&mut self, provider: Provider, path: String) {
        self.runtime_path_drafts.insert(provider, path);
        match self.commit_runtime_path(provider) {
            Some(ticket) => self.settings_client.detect_after = Some(ticket),
            None => self.detect_runtimes(),
        }
    }

    pub(super) fn set_hide_claude_imports(&mut self, hide: bool) {
        let patch = HostSettingsPatch {
            hide_claude_imports: Some(hide),
            ..Default::default()
        };
        if let Some(ticket) = self.update_local_settings(patch) {
            self.settings_client.hide_imports = Some((hide, ticket));
        }
    }

    /// Whether "hide Claude imports" shows on: as asked, until the Host's settings say or
    /// the ask failed.
    pub(crate) fn hides_claude_imports(&self) -> bool {
        match self.settings_client.hide_imports {
            Some((hide, ticket))
                if self
                    .asked(ticket)
                    .is_some_and(|asked| matches!(asked, Asked::Waiting | Asked::Answered(_))) =>
            {
                hide
            }
            _ => self
                .host_settings_saved()
                .is_some_and(|settings| settings.hide_claude_imports),
        }
    }

    pub(crate) fn integrations(&self) -> Option<&IntegrationSnapshot> {
        payload!(
            self.settings_read(GlobalResource::Integrations)?,
            Integrations
        )
    }

    /// How `provider`'s plugin stands on the Host.
    pub(crate) fn integration_status(&self, provider: Provider) -> Option<&IntegrationStatus> {
        self.integrations()?
            .statuses
            .iter()
            .find(|status| status.provider == provider)
    }

    /// Whether `provider`'s plugin is being changed: on the Host, or asked and not answered.
    pub(crate) fn integration_busy(&self, provider: Provider) -> bool {
        self.integration_status(provider)
            .is_some_and(|status| status.busy)
            || self
                .settings_client
                .integrations
                .get(&provider)
                .is_some_and(|job| job.running(&self.hosts))
    }

    /// Installs, trusts or removes `provider`'s plugin, from its state as last read.
    pub(super) fn change_integration(&mut self, provider: Provider, action: IntegrationAction) {
        let Some(cached) = self.settings_read(GlobalResource::Integrations).cloned() else {
            return;
        };
        let Some(status) = self.integration_status(provider) else {
            return;
        };
        let operation = ClientOperation::Integrations(IntegrationOperation::Change {
            provider,
            expected_revision: status.revision,
            action,
        });
        if let Some(ticket) = self.ask_local(operation, Some(cached.identity.epoch.clone())) {
            let job = Job::new(ticket, Some(&cached));
            self.settings_client.integrations.insert(provider, job);
        }
    }

    /// The last plugin change of `provider`, once it ended or failed to start: the job as
    /// last read, or how its request ended.
    pub(crate) fn integration_outcome(
        &self,
        provider: Provider,
    ) -> Option<Result<&IntegrationJob, Asked<'_>>> {
        let job = self.settings_client.integrations.get(&provider)?;
        match job.latest(&self.hosts) {
            Some(ClientReplyPayload::IntegrationJob(read)) if ended(read.state) => Some(Ok(read)),
            Some(_) => None,
            None => job
                .started(&self.hosts)
                .filter(|asked| !asked.waiting())
                .map(Err),
        }
    }

    /// The watches this area wants now, by group, each of its Host: Settings and a
    /// pairing on the Host Settings manage, the project list on the project dialogs', the
    /// local Host's remote control status on it while Settings manage another (managing it,
    /// they watch that status already).
    fn wanted_watches(&self) -> [(Option<HostId>, Vec<ResourceKey>); GROUPS] {
        let mut wanted: [(Option<HostId>, Vec<ResourceKey>); GROUPS] = Default::default();
        let settings_host = self.settings_host_id();
        if self.settings_open {
            wanted[SETTINGS] = (
                settings_host.clone(),
                SETTINGS_RESOURCES.map(ResourceKey::Global).to_vec(),
            );
            let local = self.hosts.local_id().cloned();
            if local != settings_host {
                wanted[LOCAL_REMOTE] = (local, vec![ResourceKey::Global(GlobalResource::Remote)]);
            }
        }
        wanted[PAIRING] = (
            settings_host,
            self.remote_page.pairing_watch().into_iter().collect(),
        );
        if self.wants_projects() {
            wanted[PROJECTS] = (
                self.project_host(),
                vec![ResourceKey::Global(GlobalResource::Projects)],
            );
        }
        for (host, keys) in &mut wanted {
            if keys.is_empty() || host.is_none() {
                *host = None;
                keys.clear();
            }
        }
        wanted
    }

    /// Watches what this area shows now and lets go of what it no longer does, each group
    /// as one watch on its Host: one that moved to another Host is let go of on the first.
    /// Every group watches before any lets go, so a key one group takes over from another
    /// stays watched rather than read again. A watch the Host refused is not asked again
    /// until its group changes.
    fn sync_watches(&mut self) {
        let mut let_go = Vec::new();
        for (group, (host, keys)) in self.wanted_watches().into_iter().enumerate() {
            let (had_host, had) = &self.settings_client.watched[group];
            if (had_host, had) == (&host, &keys) {
                continue;
            }
            let moved = *had_host != host;
            let gone: Vec<_> = had
                .iter()
                .filter(|key| moved || !keys.contains(key))
                .cloned()
                .collect();
            let new: Vec<_> = keys
                .iter()
                .filter(|key| moved || !had.contains(key))
                .cloned()
                .collect();
            if let Some(had_host) = had_host.clone()
                && !gone.is_empty()
            {
                let_go.push((had_host, gone));
            }
            if let Some(host) = &host
                && !new.is_empty()
                && let Err(refusal) = self.hosts.watch(host, new)
            {
                log::warn!("Settings cannot watch Host {}: {refusal:?}", host.as_str());
            }
            self.settings_client.watched[group] = (host, keys);
        }
        for (host, keys) in let_go {
            self.hosts.unwatch(&host, keys);
        }
    }

    /// Settings now manage another Host than `before`: what their Host pages were in the
    /// middle of was that one's. A pairing shown is cancelled there; the rest is let go of
    /// here (the Host keeps its jobs), and the watches move with the next sync.
    pub(super) fn settings_host_changed(&mut self, before: Option<&HostId>) {
        self.left_remote_host(before);
        self.left_worktree_page();
        self.runtime_path_drafts.clear();
        let client = &mut self.settings_client;
        client.detect = None;
        client.detect_after = None;
        client.path_edits.clear();
        client.hide_imports = None;
        client.integrations.clear();
    }

    /// What follows from what arrived, after every Action: the watches this area needs, an
    /// edit the Host now holds, jobs read again, and Settings opened once for Host settings
    /// that could not be read.
    pub(super) fn sync_settings(&mut self) {
        if !self.settings_client.settings_seen
            && let Some(snapshot) = self.host_settings()
        {
            let unreadable = snapshot.error.is_some();
            self.settings_client.settings_seen = true;
            if unreadable && !self.settings_open {
                self.apply_action(crate::tray::Action::Settings);
            }
        }
        if let Some(host_id) = self.settings_host_id() {
            self.sync_jobs(&host_id);
            self.sync_worktrees(&host_id);
        }
        self.sync_projects();
        self.sync_workspace_git();
        self.sync_github_quota();
        self.sync_github_project();
        self.sync_remote();
        // Last: what the steps above started or ended is watched or let go now.
        self.sync_watches();
    }

    fn sync_jobs(&mut self, host_id: &HostId) {
        // An edit the Host holds shows as the Host holds it.
        let held: Vec<Provider> = self
            .runtime_path_drafts
            .iter()
            .filter(|(provider, draft)| **draft == self.host_runtime_path(**provider))
            .map(|(provider, _)| *provider)
            .collect();
        for provider in held {
            self.runtime_path_drafts.remove(&provider);
        }
        // Held: the switch follows the Host's settings again. A failure stays to be told.
        if let Some((hide, ticket)) = self.settings_client.hide_imports
            && matches!(self.asked(ticket), Some(Asked::Answered(_)))
            && self
                .host_settings_saved()
                .is_some_and(|settings| settings.hide_claude_imports == hide)
        {
            self.settings_client.hide_imports = None;
        }
        if let Some(ticket) = self.settings_client.detect_after {
            match self.asked(ticket) {
                Some(Asked::Waiting) => {}
                Some(Asked::Answered(ClientReplyPayload::SettingsUpdate(_))) => {
                    self.settings_client.detect_after = None;
                    self.detect_runtimes();
                }
                _ => self.settings_client.detect_after = None,
            }
        }
        let plugins = self.settings_read(GlobalResource::Integrations).cloned();
        for job in self.settings_client.integrations.values_mut() {
            job.follow(&mut self.hosts, host_id, plugins.as_ref(), |job_id| {
                ClientOperation::Integrations(IntegrationOperation::ReadJob { job_id })
            });
        }
    }
}
