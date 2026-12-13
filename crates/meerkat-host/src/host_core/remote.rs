//! Remote control in the [`HostCore`]: what the remote thread last reported, and the
//! commands for the app to forward to it.

use super::HostCore;
use crate::remote::{PairingView, RemoteCommand, RemoteError, RemoteEvent, devices::Device};

/// What the remote thread last reported, and the pairing in flight.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteState {
    pub peer: Option<meerkat_protocol::view::PeerStatus>,
    pub devices: Result<Vec<Device>, String>,
    pub pairing: PairingView,
    /// The last failure to tell the user, such as a pairing that could not be saved; told
    /// with the remote status, until the next remote change is asked.
    pub error: Option<RemoteError>,
    /// The current generation's invitation has not yet arrived from the worker.
    pub pairing_requested: bool,
    /// Monotonic internal owner generation; invalidated by start/cancel/off/reconfigure.
    pub(crate) pairing_generation: u64,
    pub(crate) pending_device_change: Option<String>,
}

impl Default for RemoteState {
    fn default() -> Self {
        Self {
            peer: None,
            devices: Ok(Vec::new()),
            pairing: PairingView::Idle,
            error: None,
            pairing_requested: false,
            pairing_generation: 0,
            pending_device_change: None,
        }
    }
}

impl RemoteState {
    /// Whether a pairing code shows, or one was asked for: leaving the page cancels it.
    pub fn pairing_in_progress(&self) -> bool {
        self.pairing != PairingView::Idle || self.pairing_requested
    }
}

impl HostCore {
    /// Sets or clears the failure told with the remote status, which moves when it does.
    fn set_remote_error(&mut self, error: Option<RemoteError>) {
        if self.remote.error != error {
            self.remote.error = error;
            self.remote_revisions.status += 1;
        }
    }

    fn invalidate_pairing(&mut self) {
        self.remote.pairing_generation += 1;
        self.remote_revisions.pairing += 1;
        self.remote.pairing = PairingView::Idle;
        self.remote.pairing_requested = false;
    }

    /// Drops the pairing code when one is showing or was asked for.
    fn cancel_pairing_if_showing(&mut self) {
        let was_active = self.remote.pairing_in_progress();
        let generation = self.remote.pairing_generation;
        self.invalidate_pairing();
        if was_active {
            self.remote_commands
                .push(RemoteCommand::CancelPairingTracked(generation));
        }
    }

    /// Turns remote control on or off, as the settings say from now on.
    pub(super) fn set_remote_enabled(&mut self, on: bool) {
        self.remote_revisions.status += 1;
        self.set_remote_error(None);
        if self.settings.remote.enabled != on {
            self.settings.remote.enabled = on;
            self.settings_changed();
        }
        if on {
            if let Some(peer) = &self.settings.remote.peer {
                self.remote_command(RemoteCommand::ConfigurePeer(Some(peer.clone()), false));
            } else {
                self.remote_commands.push(RemoteCommand::PeerSetupRequired);
            }
        } else {
            self.remote_commands.push(RemoteCommand::Disable);
            self.invalidate_pairing();
        }
    }

    /// Forwards `command` to the remote thread, keeping what the page shows in step.
    pub(crate) fn remote_command(&mut self, command: RemoteCommand) {
        match command {
            RemoteCommand::CancelPairing => self.cancel_pairing_if_showing(),
            command @ (RemoteCommand::StartPairing | RemoteCommand::StartPairingWith(_)) => {
                self.set_remote_error(None);
                self.remote.pairing_requested = true;
                self.remote.pairing_generation += 1;
                let role = match command {
                    RemoteCommand::StartPairing => {
                        Some(meerkat_protocol::view::DeviceRole::Controller)
                    }
                    RemoteCommand::StartPairingWith(role) => role,
                    _ => unreachable!(),
                };
                self.remote_commands
                    .push(RemoteCommand::StartPairingTracked {
                        generation: self.remote.pairing_generation,
                        role,
                    });
            }
            RemoteCommand::CancelPairingTracked(_) => {
                unreachable!("cancel generation is owned by HostCore")
            }
            RemoteCommand::StartPairingTracked { .. } => {
                unreachable!("generation is owned by HostCore")
            }
            RemoteCommand::PeerSetupRequired => self.remote_commands.push(command),
            RemoteCommand::Disable => self.set_remote_enabled(false),
            command @ RemoteCommand::ConfigurePeer(..) => {
                self.invalidate_pairing();
                self.set_remote_error(None);
                self.remote_commands.push(command);
            }
            command @ (RemoteCommand::Revoke(_)
            | RemoteCommand::RevokeChecked { .. }
            | RemoteCommand::SetRole { .. }
            | RemoteCommand::Rename { .. }) => {
                self.set_remote_error(None);
                self.remote_commands.push(command);
            }
        }
    }

    /// What the remote thread reports.
    pub(super) fn remote_event(&mut self, event: RemoteEvent) {
        // Drop stale results before any revision, role, pending flag, view or error changes.
        if matches!(&event, RemoteEvent::Pairing(generation, _) | RemoteEvent::PairingError(generation, _) if *generation != self.remote.pairing_generation)
        {
            return;
        }
        let revisions = &mut self.remote_revisions;
        match &event {
            RemoteEvent::PeerStatus(_) => revisions.status += 1,
            // Moved by `set_remote_error` when what it shows changes.
            RemoteEvent::Error(_)
            | RemoteEvent::PairingError(..)
            | RemoteEvent::DeviceChangeFinished(_) => {}
            RemoteEvent::Devices(_) => revisions.devices += 1,
            RemoteEvent::Pairing(..) => revisions.pairing += 1,
        }
        match event {
            RemoteEvent::DeviceChangeFinished(id) => {
                if self.remote.pending_device_change.as_ref() == Some(&id) {
                    self.remote.pending_device_change = None;
                }
            }
            RemoteEvent::PeerStatus(status) => {
                self.remote.peer = Some(status);
            }
            RemoteEvent::Devices(devices) => {
                let records = devices.as_deref().unwrap_or_default();
                let revoked: Vec<_> = self
                    .clients
                    .iter()
                    .filter_map(|client| match &client.context.principal {
                        crate::application::Principal::Device { id, .. }
                            if !records.iter().any(|d| &d.id == id) =>
                        {
                            Some(client.context.connection_id)
                        }
                        _ => None,
                    })
                    .collect();
                for connection in revoked {
                    self.disconnect(connection);
                }
                // A role change invalidates every outstanding capability immediately.
                for state in self.peer_resources.connections.values_mut() {
                    if let crate::application::Principal::Device { id, role } = &state.principal
                        && records
                            .iter()
                            .find(|d| &d.id == id)
                            .is_none_or(|d| d.role != *role)
                    {
                        state.grants.clear();
                        for pending in state.pending.values_mut() {
                            pending.cancelled = true;
                        }
                    }
                }
                self.clients
                    .refresh_devices(devices.as_deref().unwrap_or_default());
                self.remote.devices = devices;
            }
            RemoteEvent::Pairing(_, pairing) => {
                if let PairingView::Showing { role, .. } = &pairing
                    && let Some(flow) = self.pairing_flow.as_mut()
                {
                    flow.role = Some(*role);
                }
                match pairing {
                    // Only the matching generation reaches this branch. An idle
                    // result ends a failed request; cancellation already invalidated it.
                    PairingView::Idle => {
                        if self.remote.error.as_ref().is_some_and(|e| {
                            e.kind == crate::remote::RemoteErrorKind::PairingNotSaved
                        }) {
                            self.remote.pairing_requested = false;
                        }
                    }
                    _ => self.remote.pairing_requested = false,
                }
                self.remote.pairing = pairing;
            }
            RemoteEvent::Error(error) | RemoteEvent::PairingError(_, error) => {
                self.set_remote_error(Some(error))
            }
        }
    }
}
