//! Owner management through one dispatcher: remote status, devices, pairing and maintenance.
//! Pairing secrets travel only to the connection that requested the invitation.

use super::{ConnectionId, Principal, failure};
use crate::host_core::HostCore;
use crate::remote::{PairingView, RemoteCommand, RemoteError, RemoteErrorKind};
use meerkat_protocol::view::{
    ClientReplyPayload, DevicePage, DeviceRole, ListenerState, ManagedDevice,
    OperationAcknowledged, OperationFailure, PairingSnapshot, PairingState, RemoteOperation,
    RemoteStatusSnapshot, SecretString,
};
use std::time::{Duration, Instant};

/// How long a maintenance lease holds admission closed without a commit.
pub const MAINTENANCE_LEASE: Duration = Duration::from_secs(30);

/// Leave for one manager to shut this Host run down: bound to the run (`epoch`) and to this
/// grant (`generation`), so an old or another run's lease cannot stop the Host.
#[derive(Clone, PartialEq, Eq)]
pub struct MaintenanceLease {
    pub token: String,
    pub epoch: String,
    pub generation: u64,
    pub expires_in: Duration,
}

impl std::fmt::Debug for MaintenanceLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MaintenanceLease")
            .field("token", &"<redacted>")
            .field("epoch", &self.epoch)
            .field("generation", &self.generation)
            .field("expires_in", &self.expires_in)
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MaintenanceError {
    /// Only the Host's owner manages its service.
    Forbidden,
    /// Work runs, waits in a queue or waits for an answer; admission is open again.
    Busy(Vec<String>),
    /// Another client holds a lease.
    Held,
    /// No lease matches: never granted, cancelled, expired or its holder gone.
    NoLease,
    /// The lease is from an earlier grant.
    StaleGeneration,
    /// The lease is from another run of the Host.
    WrongEpoch,
    /// The Host is already shutting down.
    Committed,
    /// A restart needs a service manager to start the Host again; this one runs in the
    /// foreground. The lease is kept.
    NotSupervised,
    ConnectionClosed,
    /// The Host stopped before it answered.
    HostStopped,
}

struct Held {
    token: String,
    generation: u64,
    holder: ConnectionId,
    expires_at: Instant,
}

/// Admission to new execution: open, held closed by a lease, or closed for good once a
/// shutdown is committed.
#[derive(Default)]
pub struct Maintenance {
    generation: u64,
    held: Option<Held>,
    committed: bool,
    /// The commit was a restart: the service manager starts the Host again.
    restart: bool,
}

impl Maintenance {
    fn active(&self, now: Instant) -> Option<&Held> {
        self.held.as_ref().filter(|held| now < held.expires_at)
    }
}

/// Revisions for the remote status, devices and pairing resources.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RemoteRevisions {
    pub status: u64,
    pub devices: u64,
    pub pairing: u64,
}

impl Default for RemoteRevisions {
    fn default() -> Self {
        Self {
            status: 1,
            devices: 1,
            pairing: 1,
        }
    }
}

/// A pairing a protocol client started: its ID is that request's ID, and only the same
/// connection reads its code or cancels it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairingFlow {
    pub id: String,
    pub holder: ConnectionId,
    pub role: Option<DeviceRole>,
}

impl HostCore {
    pub(crate) fn now(&self) -> Instant {
        self.clock.unwrap_or_else(Instant::now)
    }

    /// Whether new execution is admitted: no lease holds it closed and no shutdown is
    /// committed.
    pub fn admitting(&self) -> bool {
        !self.maintenance.committed && self.maintenance.active(self.now()).is_none()
    }

    pub fn shutdown_committed(&self) -> bool {
        self.maintenance.committed
    }

    /// Whether the committed shutdown is a restart.
    pub fn restart_committed(&self) -> bool {
        self.maintenance.committed && self.maintenance.restart
    }

    /// Until the lease held runs out, for the Host's loop to wake then.
    pub fn maintenance_delay(&self) -> Option<Duration> {
        if self.maintenance.committed {
            return None;
        }
        let now = self.now();
        self.maintenance
            .active(now)
            .map(|held| held.expires_at.saturating_duration_since(now))
    }

    /// Drops a lease that ran out; true when one did, admission being open again.
    pub fn expire_maintenance(&mut self) -> bool {
        if self.maintenance.committed {
            return false;
        }
        let now = self.now();
        let expired = self
            .maintenance
            .held
            .as_ref()
            .is_some_and(|held| now >= held.expires_at);
        if expired {
            self.maintenance.held = None;
            log::info!("Maintenance lease expired; admission reopened");
        }
        expired
    }

    /// What keeps the Host from being idle, by kind.
    pub(crate) fn busy_reasons(&self) -> Vec<String> {
        let mut reasons = Vec::new();
        let mut note = |reason: &str| {
            if !reasons.iter().any(|r| r == reason) {
                reasons.push(reason.to_owned());
            }
        };
        for chat in self.agent_chat.sessions.iter().filter(|chat| !chat.dropped) {
            if chat.busy {
                note("turn_running");
            }
            if !chat.queue.is_empty() {
                note("queued_input");
            }
            if !chat.approvals.is_empty() {
                note("approval_pending");
            }
        }
        if self.project_import_running() {
            note("project_import");
        }
        if self.integration_busy.iter().any(|busy| *busy) {
            note("integration_job");
        }
        if self.worktree_job_running() {
            note("worktree_job");
        }
        // A Fork waiting for its session lives in the Host's memory alone.
        if (0..self.deferred_forks.len()).any(|index| {
            self.intent_state(index).0 == meerkat_protocol::view::DeferredForkState::Waiting
        }) {
            note("deferred_fork");
        }
        reasons
    }

    /// Closes admission to new execution, then checks the Host is idle: busy, it reopens and
    /// refuses; idle (or `require_idle` false, the caller having chosen to stop running
    /// work), it grants a lease for [`MAINTENANCE_LEASE`].
    pub fn prepare_shutdown(
        &mut self,
        connection: ConnectionId,
        require_idle: bool,
    ) -> Result<MaintenanceLease, MaintenanceError> {
        self.lease_holder_check(connection)?;
        if self.maintenance.committed {
            return Err(MaintenanceError::Committed);
        }
        self.expire_maintenance();
        if self.maintenance.held.is_some() {
            return Err(MaintenanceError::Held);
        }
        let now = self.now();
        self.maintenance.generation += 1;
        let generation = self.maintenance.generation;
        let token = crate::remote::protocol::random_token(16);
        self.maintenance.held = Some(Held {
            token: token.clone(),
            generation,
            holder: connection,
            expires_at: now + MAINTENANCE_LEASE,
        });
        if require_idle {
            let reasons = self.busy_reasons();
            if !reasons.is_empty() {
                self.maintenance.held = None;
                return Err(MaintenanceError::Busy(reasons));
            }
        }
        log::info!("Maintenance lease {generation} granted; admission closed");
        Ok(MaintenanceLease {
            token,
            epoch: self.remote_control_epoch.clone(),
            generation,
            expires_in: MAINTENANCE_LEASE,
        })
    }

    /// Withdraws a lease not committed; admission opens again.
    pub fn cancel_maintenance(
        &mut self,
        connection: ConnectionId,
        token: &str,
    ) -> Result<(), MaintenanceError> {
        self.lease_holder_check(connection)?;
        if self.maintenance.committed {
            return Err(MaintenanceError::Committed);
        }
        self.expire_maintenance();
        match &self.maintenance.held {
            Some(held) if held.token == token => {
                log::info!("Maintenance lease {} cancelled", held.generation);
                self.maintenance.held = None;
                self.advance_queues();
                Ok(())
            }
            _ => Err(MaintenanceError::NoLease),
        }
    }

    /// Commits the lease: the Host shuts itself down and never admits again. A lease from
    /// another run, an earlier grant, or one that ran out stops nothing.
    pub fn commit_shutdown(
        &mut self,
        connection: ConnectionId,
        lease: &MaintenanceLease,
    ) -> Result<(), MaintenanceError> {
        self.commit(connection, lease, false)
    }

    /// Like [`Self::commit_shutdown`], but the Host exits so its service manager starts it
    /// again. A Host not run under one refuses and keeps the lease.
    pub fn commit_restart(
        &mut self,
        connection: ConnectionId,
        lease: &MaintenanceLease,
    ) -> Result<(), MaintenanceError> {
        self.commit(connection, lease, true)
    }

    fn commit(
        &mut self,
        connection: ConnectionId,
        lease: &MaintenanceLease,
        restart: bool,
    ) -> Result<(), MaintenanceError> {
        self.lease_holder_check(connection)?;
        if self.maintenance.committed {
            return Err(MaintenanceError::Committed);
        }
        if restart && !self.supervised {
            return Err(MaintenanceError::NotSupervised);
        }
        if lease.epoch != self.remote_control_epoch {
            return Err(MaintenanceError::WrongEpoch);
        }
        self.expire_maintenance();
        let Some(held) = &self.maintenance.held else {
            return Err(MaintenanceError::NoLease);
        };
        if held.generation != lease.generation {
            return Err(MaintenanceError::StaleGeneration);
        }
        if held.token != lease.token {
            return Err(MaintenanceError::NoLease);
        }
        log::info!(
            "Maintenance lease {} committed; {}",
            held.generation,
            if restart {
                "restarting"
            } else {
                "shutting down"
            }
        );
        self.maintenance.committed = true;
        self.maintenance.restart = restart;
        self.maintenance.held = None;
        Ok(())
    }

    fn lease_holder_check(&self, connection: ConnectionId) -> Result<(), MaintenanceError> {
        match self.clients.get(connection) {
            None => Err(MaintenanceError::ConnectionClosed),
            Some(client) if !client.context.principal.is_owner() => {
                Err(MaintenanceError::Forbidden)
            }
            Some(_) => Ok(()),
        }
    }

    /// What a closing connection held: its lease and its pairing flow end with it.
    pub(crate) fn release_connection(&mut self, connection: ConnectionId) {
        if !self.maintenance.committed
            && self
                .maintenance
                .held
                .as_ref()
                .is_some_and(|held| held.holder == connection)
        {
            log::info!("Maintenance lease holder left; admission reopened");
            self.maintenance.held = None;
            self.advance_queues();
        }
        if self
            .pairing_flow
            .as_ref()
            .is_some_and(|flow| flow.holder == connection)
        {
            self.pairing_flow = None;
            self.remote_command(RemoteCommand::CancelPairing);
        }
    }

    /// One remote management request from an owner.
    fn reserve_device_change(&mut self) -> Result<String, ClientReplyPayload> {
        if self.remote.pending_device_change.is_some() {
            return Err(failure(
                "device_change_busy",
                "Wait for the device change to finish",
            ));
        }
        let id = crate::remote::protocol::random_token(16);
        self.remote.pending_device_change = Some(id.clone());
        self.remote_revisions.devices += 1;
        Ok(id)
    }

    fn last_device_owner(&self, id: &str) -> bool {
        self.remote.devices.as_ref().is_ok_and(|devices| {
            devices
                .iter()
                .any(|d| d.id == id && d.role == DeviceRole::Owner)
                && devices
                    .iter()
                    .filter(|d| d.role == DeviceRole::Owner)
                    .count()
                    == 1
        })
    }

    pub(crate) fn remote_operation(
        &mut self,
        connection: ConnectionId,
        request_id: &str,
        operation: RemoteOperation,
    ) -> ClientReplyPayload {
        let revisions = self.remote_revisions;
        let stale = || failure("revision_conflict", "Read again: this changed since");
        match operation {
            RemoteOperation::ReadStatus => {
                ClientReplyPayload::Remote(Box::new(self.remote_status_snapshot()))
            }
            RemoteOperation::ReadDevices { cursor, limit } => self.device_page(cursor, limit),
            RemoteOperation::RevokeDevice {
                device_id,
                expected_revision,
            } => {
                if expected_revision != revisions.devices {
                    return stale();
                }
                if !self.device_listed(&device_id) {
                    return failure("not_found", "No such paired device");
                }
                let protect_owner = self
                    .clients
                    .get(connection)
                    .is_none_or(|c| !matches!(c.context.principal, Principal::LocalUser));
                if protect_owner && self.last_device_owner(&device_id) {
                    return failure("last_owner", "The last owner can only be changed locally");
                }
                let change_id = match self.reserve_device_change() {
                    Ok(id) => Some(id),
                    Err(error) => return error,
                };
                self.remote_command(RemoteCommand::RevokeChecked {
                    change_id,
                    id: device_id,
                    protect_owner,
                });
                acknowledged(self.remote_revisions.devices)
            }
            RemoteOperation::RenameDevice {
                device_id,
                expected_revision,
                display_name,
            } => {
                if expected_revision != revisions.devices {
                    return stale();
                }
                if !self.device_listed(&device_id) {
                    return failure("not_found", "No such paired device");
                }
                self.remote_command(RemoteCommand::Rename {
                    id: device_id,
                    name: display_name.unwrap_or_default(),
                });
                acknowledged(revisions.devices)
            }
            RemoteOperation::SetDeviceRole {
                device_id,
                expected_revision,
                role,
            } => {
                if expected_revision != revisions.devices {
                    return stale();
                }
                if !self.device_listed(&device_id) {
                    return failure("not_found", "No such paired device");
                }
                let protect_owner = self
                    .clients
                    .get(connection)
                    .is_none_or(|c| !matches!(c.context.principal, Principal::LocalUser));
                if protect_owner && role != DeviceRole::Owner && self.last_device_owner(&device_id)
                {
                    return failure("last_owner", "The last owner can only be changed locally");
                }
                let change_id = match self.reserve_device_change() {
                    Ok(id) => Some(id),
                    Err(error) => return error,
                };
                self.remote_command(RemoteCommand::SetRole {
                    change_id,
                    id: device_id,
                    role,
                    protect_owner,
                });
                acknowledged(self.remote_revisions.devices)
            }
            RemoteOperation::StartPairing { role } => {
                if let Some(peer) = &self.settings.remote.peer
                    && peer.bind_address.ip().is_loopback()
                    && peer.advertised_addresses.is_empty()
                    && peer.relay_urls.is_empty()
                {
                    return failure(
                        "peer_no_route",
                        "Configure an advertised address or relay before pairing",
                    );
                }
                if self.settings.remote.peer.is_none() {
                    return failure(
                        "peer_setup_required",
                        "Explicitly configure unified connectivity before pairing",
                    );
                }
                let listening = self
                    .remote
                    .peer
                    .as_ref()
                    .is_some_and(|p| p.state == ListenerState::Listening);
                if !listening || !self.settings.remote.enabled {
                    return failure("remote_off", "Unified connectivity is not listening");
                }
                if let Some(flow) = &self.pairing_flow
                    && flow.holder != connection
                {
                    return failure("pairing_busy", "Another client is pairing a device");
                }
                self.pairing_flow = Some(PairingFlow {
                    id: request_id.to_owned(),
                    holder: connection,
                    role,
                });
                self.remote_command(RemoteCommand::StartPairingWith(role));
                self.remote_revisions.pairing += 1;
                acknowledged(self.remote_revisions.pairing)
            }
            RemoteOperation::ReadPairing { pairing_id } => {
                match self.own_flow(connection, &pairing_id) {
                    Some(flow) => self.pairing_snapshot(flow),
                    None => failure("not_found", "No such pairing"),
                }
            }
            RemoteOperation::CancelPairing {
                pairing_id,
                expected_revision,
            } => {
                if self.own_flow(connection, &pairing_id).is_none() {
                    return failure("not_found", "No such pairing");
                }
                if expected_revision != revisions.pairing {
                    return stale();
                }
                self.pairing_flow = None;
                self.remote_command(RemoteCommand::CancelPairing);
                acknowledged(self.remote_revisions.pairing)
            }
        }
    }

    fn own_flow(&self, connection: ConnectionId, id: &str) -> Option<PairingFlow> {
        self.pairing_flow
            .clone()
            .filter(|flow| flow.holder == connection && flow.id == id)
    }

    fn device_listed(&self, id: &str) -> bool {
        self.remote
            .devices
            .as_ref()
            .is_ok_and(|devices| devices.iter().any(|d| d.id == id))
    }

    pub(crate) fn remote_status_snapshot(&self) -> RemoteStatusSnapshot {
        RemoteStatusSnapshot {
            identity: self.identity(),
            revision: self.remote_revisions.status,
            enabled: self.settings.remote.enabled,
            last_error: self.remote.error.as_ref().map(remote_failure),
            peer: self.remote.peer.clone(),
        }
    }

    fn device_page(&self, cursor: Option<String>, limit: u32) -> ClientReplyPayload {
        let revision = self.remote_revisions.devices;
        let offset = match super::projection::page_offset(cursor.as_deref(), "d", revision) {
            Ok(offset) => offset,
            Err(reply) => return reply,
        };
        let (devices, error) = match &self.remote.devices {
            Ok(devices) => (devices.as_slice(), None),
            Err(message) => (
                &[][..],
                Some(operation_failure("devices_unreadable", message)),
            ),
        };
        let end = devices.len().min(offset.saturating_add(limit as usize));
        let page = devices.get(offset..end).unwrap_or_default();
        ClientReplyPayload::Devices(Box::new(DevicePage {
            identity: self.identity(),
            revision,
            devices: page
                .iter()
                .map(|device| ManagedDevice {
                    id: device.id.clone(),
                    name: device.name.clone(),
                    display_name: device.display_name.clone(),
                    model: device.model.clone(),
                    public_key: device.public_key.clone(),
                    role: device.role,
                    kind: device.kind,
                    paired_at: device.paired_at,
                    last_connected_at: device.last_connected_at,
                })
                .collect(),
            next_cursor: (end < devices.len() && !page.is_empty())
                .then(|| super::projection::page_cursor("d", revision, end)),
            error,
        }))
    }

    fn pairing_snapshot(&self, flow: PairingFlow) -> ClientReplyPayload {
        // StartPairing acknowledges before the worker publishes the new invitation.
        // The cached view may still belong to the previous flow (including Paired).
        if self.remote.pairing_requested {
            return failure("pairing_pending", "The pairing code is on its way");
        }
        let mut snapshot = PairingSnapshot {
            identity: self.identity(),
            id: flow.id,
            revision: self.remote_revisions.pairing,
            role: flow.role.unwrap_or(DeviceRole::Controller),
            state: PairingState::Cancelled,
            payload: None,
            expires_at_ms: None,
            device_id: None,
            device_name: None,
            device_model: None,
            error: None,
        };
        match &self.remote.pairing {
            PairingView::Showing {
                url, expires_at, ..
            } => {
                if Instant::now() >= *expires_at {
                    snapshot.state = PairingState::Expired;
                    return ClientReplyPayload::Pairing(Box::new(snapshot));
                }
                let Ok(payload) = SecretString::new(url.clone()) else {
                    return failure("pairing_unavailable", "The pairing code cannot be sent");
                };
                let left = expires_at.saturating_duration_since(Instant::now());
                let now_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as i64;
                snapshot.state = PairingState::Showing;
                snapshot.payload = Some(payload);
                snapshot.expires_at_ms = Some(now_ms + left.as_millis() as i64);
            }
            PairingView::Paired { name, model } => {
                snapshot.state = PairingState::Paired;
                snapshot.device_name = Some(name.clone());
                snapshot.device_model = Some(model.clone());
            }
            // Ended on the remote thread's side: failed when the phone it paired could not
            // be saved, else cancelled.
            PairingView::Idle => {
                if let Some(error) = &self.remote.error
                    && error.kind == RemoteErrorKind::PairingNotSaved
                {
                    snapshot.state = PairingState::Failed;
                    snapshot.error = Some(operation_failure("pairing_failed", &error.message));
                }
            }
        }
        ClientReplyPayload::Pairing(Box::new(snapshot))
    }
}

/// Whether `principal` may make `operation`: owner-only management needs the owner.
pub(crate) fn permitted(principal: &Principal, required: DeviceRole) -> bool {
    required != DeviceRole::Owner || principal.is_owner()
}

fn acknowledged(revision: u64) -> ClientReplyPayload {
    ClientReplyPayload::Acknowledged(Box::new(OperationAcknowledged {
        revision: Some(revision),
    }))
}

/// What the remote thread could not do, by its stable code (see `DesktopRemoteStatus`).
fn remote_failure(error: &RemoteError) -> OperationFailure {
    let code = match error.kind {
        RemoteErrorKind::RevokeNotSaved => "revoke_not_saved",
        RemoteErrorKind::RoleNotSaved => "role_not_saved",
        RemoteErrorKind::RenameNotSaved => "rename_not_saved",
        RemoteErrorKind::DeviceNotPaired => "device_not_paired",
        RemoteErrorKind::PairingNotSaved => "pairing_not_saved",
        RemoteErrorKind::ReconnectNotSaved => "reconnect_not_saved",
    };
    operation_failure(code, &error.message)
}

fn operation_failure(code: &str, message: &str) -> OperationFailure {
    OperationFailure {
        code: code.into(),
        message: message.into(),
    }
}
