//! The remote control page in [`State`], over the local Host's protocol client: what it is
//! in the middle of. What remote control does is the Host's: its status, paired devices,
//! relay and the pairing this connection started come from the resources Settings watch.
//!
//! A pairing is this connection's: its ID is the ID of the request that started it, it is
//! watched while it lasts, and leaving the page cancels it (the Host cancels it too when
//! the connection drops).

use super::State;
use super::settings::{Asked, payload};
use crate::hosts::Ticket;
use crate::tray::Action;
use meerkat_protocol::view::{
    ClientOperation, ClientReplyPayload, DevicePage, DeviceRole, GlobalResource, HostId,
    HostSettingsPatch, PairingSnapshot, PairingState, RemoteOperation, RemoteStatusSnapshot,
    ResourceKey,
};
use std::{collections::BTreeMap, num::NonZeroU16, sync::Arc};

/// Complete peer settings are edited together, then validated and sent over the owner protocol.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerDraft {
    pub bind_address: String,
    pub addresses: String,
    pub relays: String,
    pub automatic_port_mapping: bool,
}
impl Default for PeerDraft {
    fn default() -> Self {
        Self {
            bind_address: format!("0.0.0.0:{}", meerkat_connectivity::default_host_udp_port()),
            addresses: String::new(),
            relays: String::new(),
            automatic_port_mapping: false,
        }
    }
}
impl PeerDraft {
    fn settings(&self) -> Result<meerkat_protocol::view::PeerConnectivitySettings, String> {
        let bind: std::net::SocketAddr = self
            .bind_address
            .trim()
            .parse()
            .map_err(|_| "UDP bind must be an IP literal and port".to_owned())?;
        let addresses = self
            .addresses
            .lines()
            .filter(|s| !s.trim().is_empty())
            .map(|s| crate::remote_hosts::parse_peer_address(s.trim()).map_err(|e| e.to_string()))
            .collect::<Result<Vec<_>, _>>()?;
        let mut relay_urls = Vec::new();
        let mut relay_qad = BTreeMap::new();
        for line in self
            .relays
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
        {
            let (relay, port) = match line.split_once(char::is_whitespace) {
                Some((relay, port)) => {
                    let port = port
                        .trim()
                        .parse::<NonZeroU16>()
                        .map_err(|_| "QAD UDP port must be between 1 and 65535".to_owned())?;
                    (relay, Some(port))
                }
                None => (line, None),
            };
            let url = url::Url::parse(relay).map_err(|_| "Invalid HTTPS relay URL".to_owned())?;
            if let Some(port) = port {
                relay_qad.insert(url.to_string(), port);
            }
            relay_urls.push(url);
        }
        let candidates = meerkat_connectivity::candidates::PeerCandidates {
            endpoint_id: meerkat_connectivity::SecretKey::from_bytes(&[0; 32]).public(),
            addresses,
            relay_urls,
        };
        candidates.validate().map_err(|e| e.to_string())?;
        Ok(meerkat_protocol::view::PeerConnectivitySettings {
            bind_address: bind.to_string(),
            advertised_addresses: candidates
                .addresses
                .iter()
                .map(|a| meerkat_protocol::view::PeerDirectAddress {
                    host: a.host().into(),
                    port: a.port(),
                })
                .collect(),
            relay_urls: candidates
                .relay_urls
                .iter()
                .map(ToString::to_string)
                .collect(),
            automatic_port_mapping: self.automatic_port_mapping,
            relay_qad: Some(relay_qad),
        })
    }
}

/// A pairing this connection started, until it ended or was cancelled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PairingFlow {
    start: Ticket,
    /// Its ID, the start request's, once the Host took it (or its answer was lost).
    id: Option<String>,
    /// The pairing revision last told: the start's answer, or a code read since.
    revision: Option<u64>,
    /// Closed by the user, or its page left: it is cancelled, then forgotten.
    closing: bool,
    cancel: Option<(Ticket, u64)>,
}

/// What the remote control page is in the middle of.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct RemotePage {
    pub connection_settings_expanded: Option<bool>,
    pub peer_draft: Option<PeerDraft>,
    pub peer_error: Option<String>,
    pub peer_saving: Option<Ticket>,
    /// The phone whose 「踢出」 waits for 「确定踢出」; set by the page, kept only while
    /// the page is shown and the phone listed.
    pub removing: Option<String>,
    /// Desktop alias editor: device id and unsaved draft, kept until the Host took it.
    pub renaming: Option<(String, String)>,
    pub(crate) pairing: Option<PairingFlow>,
    /// The last pairing start asked, to tell why it did not start one.
    pairing_start: Option<Ticket>,
    /// Why the last pairing ended without a phone, as the Host told it.
    pairing_ended: Option<meerkat_protocol::view::OperationFailure>,
    /// The value asked of remote control, until the Host's settings show it or it failed.
    pub enabling: Option<(bool, Ticket)>,
    /// The last relay, revoke or rename request, whose failure shows.
    pub asked: Option<Ticket>,
    rename: Option<Ticket>,
    /// The device list as last seen, to drop a removal or rename of a phone gone from it.
    seen_devices: Option<Arc<ClientReplyPayload>>,
}

/// What the pairing modal shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PairingShown {
    /// The code to scan, until the Host's time in milliseconds `expires_at_ms`.
    Showing {
        url: String,
        expires_at_ms: i64,
    },
    Paired {
        name: String,
        model: String,
    },
}

impl RemotePage {
    /// The pairing resource to watch while a pairing lasts.
    pub(super) fn pairing_watch(&self) -> Option<ResourceKey> {
        let id = self.pairing.as_ref()?.id.clone()?;
        Some(ResourceKey::Pairing(id))
    }

    /// Why the last pairing ended without a phone, as the Host told it.
    pub(crate) fn pairing_ended(&self) -> Option<&meerkat_protocol::view::OperationFailure> {
        self.pairing_ended.as_ref()
    }
}

impl State {
    pub(crate) fn device_rename_pending(&self) -> bool {
        self.remote_page
            .rename
            .is_some_and(|ticket| matches!(self.asked(ticket), Some(Asked::Waiting)))
    }

    pub(crate) fn remote_status(&self) -> Option<&RemoteStatusSnapshot> {
        payload!(self.settings_read(GlobalResource::Remote)?, Remote)
    }

    /// The local Host's remote control status, whichever Host Settings manage: watched
    /// while Settings are open for the Hosts page's line on this computer.
    pub(crate) fn local_remote_status(&self) -> Option<&RemoteStatusSnapshot> {
        let cached = self
            .hosts
            .local()?
            .read_model
            .get(&ResourceKey::Global(GlobalResource::Remote))?;
        payload!(cached, Remote)
    }

    pub(crate) fn devices(&self) -> Option<&DevicePage> {
        payload!(self.settings_read(GlobalResource::Devices)?, Devices)
    }

    /// The pairing this connection started, as last read.
    fn pairing_snapshot(&self) -> Option<&PairingSnapshot> {
        let key = self.remote_page.pairing_watch()?;
        payload!(self.settings_slot()?.read_model.get(&key)?, Pairing)
    }

    /// What the pairing modal shows: the code or the phone paired, while the pairing lasts.
    pub(crate) fn pairing_shown(&self) -> Option<PairingShown> {
        if self.remote_page.pairing.as_ref()?.closing {
            return None;
        }
        let snapshot = self.pairing_snapshot()?;
        match snapshot.state {
            PairingState::Showing => Some(PairingShown::Showing {
                url: snapshot.payload.as_ref()?.as_str().to_owned(),
                expires_at_ms: snapshot.expires_at_ms?,
            }),
            PairingState::Paired => Some(PairingShown::Paired {
                name: snapshot.device_name.clone().unwrap_or_default(),
                model: snapshot.device_model.clone().unwrap_or_default(),
            }),
            _ => None,
        }
    }

    /// Whether a pairing is under way and not closed: leaving its page closes it.
    pub(crate) fn pairing_open(&self) -> bool {
        self.remote_page
            .pairing
            .as_ref()
            .is_some_and(|flow| !flow.closing)
    }

    /// Whether a pairing is under way: asked, showing a code, or being cancelled.
    pub(crate) fn pairing(&self) -> bool {
        self.remote_page.pairing.is_some()
    }

    /// Whether remote control shows on: as asked, until the Host's settings say or the
    /// ask failed.
    pub(crate) fn remote_enabled(&self) -> bool {
        match self.remote_page.enabling {
            Some((on, ticket))
                if self
                    .asked(ticket)
                    .is_some_and(|asked| matches!(asked, Asked::Waiting | Asked::Answered(_))) =>
            {
                on
            }
            _ => self
                .host_settings_saved()
                .is_some_and(|settings| settings.remote_enabled),
        }
    }

    pub(crate) fn peer_shown(&self) -> PeerDraft {
        self.remote_page
            .peer_draft
            .clone()
            .unwrap_or_else(|| self.peer_saved())
    }

    pub(crate) fn peer_settings_changed(&self) -> bool {
        self.remote_page
            .peer_draft
            .as_ref()
            .is_some_and(|draft| *draft != self.peer_saved())
    }

    fn peer_saved(&self) -> PeerDraft {
        self.host_settings_saved()
            .and_then(|s| s.peer_connectivity.as_ref())
            .map(|s| PeerDraft {
                bind_address: s.bind_address.clone(),
                addresses: s
                    .advertised_addresses
                    .iter()
                    .map(|a| crate::remote_hosts::format_peer_address(&a.host, a.port))
                    .collect::<Vec<_>>()
                    .join("\n"),
                relays: s
                    .relay_urls
                    .iter()
                    .map(|relay| {
                        let port = s.relay_qad.as_ref().and_then(|ports| {
                            let url = url::Url::parse(relay).ok()?;
                            ports.get(url.as_str())
                        });
                        port.map_or_else(|| relay.clone(), |port| format!("{relay} {port}"))
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
                automatic_port_mapping: s.automatic_port_mapping,
            })
            .unwrap_or_default()
    }

    /// Cancels the pairing under way (a window closed or the tab was left).
    pub(crate) fn cancel_pairing_if_showing(&mut self) {
        if let Some(flow) = &mut self.remote_page.pairing {
            flow.closing = true;
        }
    }

    /// Settings stop managing `host`: a pairing shown is cancelled there, once, and the page
    /// starts afresh for the next Host.
    pub(super) fn left_remote_host(&mut self, host: Option<&HostId>) {
        if let (Some(host), Some(flow)) = (host, &self.remote_page.pairing)
            && let (Some(id), Some(revision)) = (flow.id.clone(), flow.revision)
        {
            let cancel = ClientOperation::Remote(RemoteOperation::CancelPairing {
                pairing_id: id,
                expected_revision: revision,
            });
            let _ = self.hosts.submit(host, cancel);
        }
        self.remote_page = RemotePage::default();
    }

    /// The remote control page is no longer shown.
    pub(super) fn left_remote_page(&mut self) {
        self.remote_page.connection_settings_expanded = None;
        self.cancel_pairing_if_showing();
        self.remote_page.removing = None;
        self.remote_page.renaming = None;
    }

    pub(super) fn apply_remote(&mut self, action: Action) {
        match action {
            Action::SetRemoteEnabled(on) => {
                let patch = HostSettingsPatch {
                    remote_enabled: Some(on),
                    ..Default::default()
                };
                if let Some(ticket) = self.update_local_settings(patch) {
                    self.remote_page.enabling = Some((on, ticket));
                    // Off, the Host stops pairing too; this connection's flow goes with it.
                    if !on {
                        self.cancel_pairing_if_showing();
                    }
                }
            }
            Action::StartPairing => {
                if self.remote_page.pairing.is_some() {
                    return;
                }
                let start = ClientOperation::Remote(RemoteOperation::StartPairing {
                    role: Some(DeviceRole::Controller),
                });
                if let Some(ticket) = self.ask_local(start, None) {
                    self.remote_page.pairing = Some(PairingFlow {
                        start: ticket,
                        id: None,
                        revision: None,
                        closing: false,
                        cancel: None,
                    });
                    self.remote_page.pairing_start = Some(ticket);
                    self.remote_page.pairing_ended = None;
                }
            }
            Action::ClosePairing => self.cancel_pairing_if_showing(),
            Action::ExpandConnectionSettings(expanded) => {
                self.remote_page.connection_settings_expanded = Some(expanded)
            }
            Action::EditPeer(draft) => {
                self.remote_page.peer_draft = Some(draft);
                self.remote_page.peer_error = None;
            }
            Action::SavePeer | Action::RetryPeer => {
                let settings = if matches!(action, Action::RetryPeer) {
                    self.host_settings_saved()
                        .and_then(|s| s.peer_connectivity.clone())
                        .ok_or_else(|| "Save peer settings first".into())
                } else {
                    self.peer_shown().settings()
                };
                match settings {
                    Ok(settings) => {
                        self.remote_page.peer_error = None;
                        self.remote_page.peer_saving =
                            self.update_local_settings(HostSettingsPatch {
                                peer_connectivity: Some(settings),
                                ..Default::default()
                            });
                    }
                    Err(error) => self.remote_page.peer_error = Some(error),
                }
            }
            Action::BeginDeviceRename(id) => {
                if let Some(device) = self
                    .devices()
                    .and_then(|page| page.devices.iter().find(|device| device.id == id))
                {
                    self.remote_page.renaming =
                        Some((id, device.display_name.clone().unwrap_or_default()));
                    self.remote_page.removing = None;
                }
            }
            Action::EditDeviceName(name) => {
                if let Some((_, draft)) = &mut self.remote_page.renaming {
                    *draft = name;
                }
            }
            Action::SaveDeviceName => {
                let Some((id, name)) = self.remote_page.renaming.clone() else {
                    return;
                };
                let name = name.trim();
                let rename = |revision| {
                    ClientOperation::Remote(RemoteOperation::RenameDevice {
                        device_id: id.clone(),
                        expected_revision: revision,
                        display_name: (!name.is_empty()).then(|| name.to_owned()),
                    })
                };
                if let Some(ticket) = self.ask_devices(rename) {
                    self.remote_page.rename = Some(ticket);
                }
            }
            Action::RevokeDevice(id) => {
                self.remote_page.removing = None;
                let revoke = |revision| {
                    ClientOperation::Remote(RemoteOperation::RevokeDevice {
                        device_id: id.clone(),
                        expected_revision: revision,
                    })
                };
                self.ask_devices(revoke);
            }
            _ => {}
        }
    }

    /// Asks a change of the paired devices from their revision as last read.
    fn ask_devices(&mut self, operation: impl FnOnce(u64) -> ClientOperation) -> Option<Ticket> {
        let devices = self.settings_read(GlobalResource::Devices).cloned()?;
        let revision = payload!(devices, Devices)?.revision;
        let ticket = self.ask_local(operation(revision), Some(devices.identity.epoch))?;
        self.remote_page.asked = Some(ticket);
        Some(ticket)
    }

    /// What follows from what arrived: a phone gone from the list has no removal or rename
    /// left; an edit the Host holds shows as the Host holds it; the pairing learns its ID,
    /// is cancelled once closed, and forgotten once it ended.
    pub(super) fn sync_remote(&mut self) {
        if let Some(devices) = self.settings_read(GlobalResource::Devices).cloned()
            && !self
                .remote_page
                .seen_devices
                .as_ref()
                .is_some_and(|seen| Arc::ptr_eq(seen, &devices.payload))
        {
            let listed = |id: &String| {
                payload!(devices, Devices).is_some_and(|page| {
                    page.error.is_none() && page.devices.iter().any(|device| device.id == *id)
                })
            };
            let page = &mut self.remote_page;
            if !page.removing.as_ref().is_some_and(listed) {
                page.removing = None;
            }
            if page.renaming.as_ref().is_some_and(|(id, _)| !listed(id)) {
                page.renaming = None;
            }
            page.seen_devices = Some(devices.payload.clone());
        }
        if let Some(ticket) = self.remote_page.rename
            && matches!(self.asked(ticket), Some(Asked::Answered(_)))
        {
            self.remote_page.rename = None;
            self.remote_page.renaming = None;
        }
        if let Some((on, ticket)) = self.remote_page.enabling
            && matches!(self.asked(ticket), Some(Asked::Answered(_)))
            && self
                .host_settings_saved()
                .is_some_and(|settings| settings.remote_enabled == on)
        {
            self.remote_page.enabling = None;
        }

        if let Some(ticket) = self.remote_page.peer_saving
            && matches!(self.asked(ticket), Some(Asked::Answered(_)))
            && let Some(draft) = &self.remote_page.peer_draft
            && draft.settings().ok().as_ref()
                == self
                    .host_settings_saved()
                    .and_then(|s| s.peer_connectivity.as_ref())
        {
            self.remote_page.peer_draft = None;
        }
        self.sync_pairing();
    }

    fn sync_pairing(&mut self) {
        let Some(mut flow) = self.remote_page.pairing.clone() else {
            return;
        };
        if flow.id.is_none() {
            /// How the start request stands.
            enum Start {
                Waiting,
                /// Taken (or its answer lost: it may have started), under this ID.
                Taken(Option<String>, Option<u64>),
                Refused,
            }
            let request_id = self
                .hosts
                .operation(flow.start)
                .and_then(|record| record.request_id.clone());
            let start = match self.asked(flow.start) {
                Some(Asked::Waiting) => Start::Waiting,
                Some(Asked::Answered(ClientReplyPayload::Acknowledged(ack))) => {
                    Start::Taken(request_id, ack.revision)
                }
                Some(Asked::Unknown) => Start::Taken(request_id, None),
                _ => Start::Refused,
            };
            match start {
                Start::Waiting => return,
                Start::Taken(Some(id), revision) => {
                    flow.id = Some(id);
                    flow.revision = revision;
                }
                // Refused or never sent: no pairing; the start's outcome says why.
                Start::Taken(None, _) | Start::Refused => {
                    self.remote_page.pairing = None;
                    return;
                }
            }
        }
        let read = self
            .pairing_snapshot()
            .map(|snapshot| (snapshot.revision, snapshot.state, snapshot.error.clone()));
        if let Some((revision, state, error)) = read {
            flow.revision = flow.revision.max(Some(revision));
            if !flow.closing
                && matches!(
                    state,
                    PairingState::Cancelled | PairingState::Expired | PairingState::Failed
                )
            {
                // Ended on the Host's side: nothing to cancel.
                self.remote_page.pairing_ended = error;
                self.remote_page.pairing = None;
                return;
            }
        }
        if !flow.closing {
            self.remote_page.pairing = Some(flow);
            return;
        }
        if let Some((ticket, sent)) = flow.cancel {
            /// How the cancel stands.
            enum Cancel {
                Waiting,
                /// A code came meanwhile: sent again once its revision is read.
                Conflict,
                Ended,
            }
            let cancel = match self.asked(ticket) {
                Some(Asked::Waiting) => Cancel::Waiting,
                Some(Asked::Failed(failure)) if failure.code == "revision_conflict" => {
                    Cancel::Conflict
                }
                // Cancelled, gone already, or unknown: the connection dropping ends it on
                // the Host in any case.
                _ => Cancel::Ended,
            };
            match cancel {
                Cancel::Waiting => {}
                Cancel::Conflict if flow.revision.is_some_and(|revision| revision > sent) => {
                    flow.cancel = None;
                }
                Cancel::Conflict => {}
                Cancel::Ended => {
                    self.remote_page.pairing = None;
                    return;
                }
            }
        }
        if flow.cancel.is_none() {
            let (Some(id), Some(revision)) = (flow.id.clone(), flow.revision) else {
                self.remote_page.pairing = None;
                return;
            };
            let cancel = ClientOperation::Remote(RemoteOperation::CancelPairing {
                pairing_id: id,
                expected_revision: revision,
            });
            match self.ask_local(cancel, None) {
                Some(ticket) => flow.cancel = Some((ticket, revision)),
                None => {
                    self.remote_page.pairing = None;
                    return;
                }
            }
        }
        self.remote_page.pairing = Some(flow);
    }

    /// How the pairing start last asked ended, when it did not start one.
    pub(crate) fn pairing_problem(&self) -> Option<Asked<'_>> {
        if self.remote_page.pairing.is_some() {
            return None;
        }
        let asked = self.asked(self.remote_page.pairing_start?)?;
        (!matches!(asked, Asked::Waiting | Asked::Answered(_))).then_some(asked)
    }
}

#[cfg(test)]
mod tests {
    use super::super::settings_fixtures::*;
    use super::*;
    use crate::hosts::Refusal;
    use meerkat_client::ConnectionState;
    use meerkat_presentation::language::Language;
    use meerkat_protocol::view::{
        HostSettingsPatch, ListenerState, ManagedDevice, ManagedDeviceKind, SettingsUpdateOutcome,
    };

    fn pairing_key(id: &str) -> ResourceKey {
        ResourceKey::Pairing(id.into())
    }

    /// Settings open on a connected local Host listening, with phones `ids`.
    fn listening(ids: &[&str]) -> (State, tempfile::TempDir) {
        let (mut state, dir) = connected(Language::Chinese, true);
        deliver(&mut state, global(GlobalResource::Remote), status(true));
        deliver(&mut state, global(GlobalResource::Devices), devices(ids, 3));
        state.take_worker_commands();
        (state, dir)
    }

    /// Starts pairing; the Host takes it as request `request-<ticket>` at pairing revision 2.
    fn started(state: &mut State) -> String {
        state.apply(Action::StartPairing);
        let start = one(state);
        assert_eq!(
            start.operation,
            ClientOperation::Remote(RemoteOperation::StartPairing {
                role: Some(DeviceRole::Controller)
            })
        );
        answer(state, start.ticket, acknowledged(2));
        format!("request-{}", start.ticket.0)
    }

    #[test]
    fn a_pairing_is_watched_by_its_id_and_shows_the_code_it_reads() {
        let (mut state, _dir) = listening(&[]);
        let id = started(&mut state);
        assert!(state.pairing());
        assert_eq!(
            watches(&state.take_worker_commands()),
            [(true, vec![pairing_key(&id)])]
        );
        assert_eq!(state.pairing_shown(), None, "the code is on its way");
        deliver(
            &mut state,
            pairing_key(&id),
            showing(&id, 3, crate::state::fixtures::pairing_link()),
        );
        assert_eq!(
            state.pairing_shown(),
            Some(PairingShown::Showing {
                url: crate::state::fixtures::pairing_link().into(),
                expires_at_ms: 1_000
            })
        );
        // Asked again while one is under way: nothing.
        state.apply(Action::StartPairing);
        assert_eq!(sent(&mut state), []);
    }

    #[test]
    fn closing_or_leaving_cancels_the_pairing_at_its_revision_then_lets_it_go() {
        for close in [
            Action::ClosePairing,
            Action::CloseSettings,
            Action::CloseChat,
            Action::CloseWindows,
            Action::OpenChat,
            Action::SetRemoteEnabled(false),
        ] {
            let (mut state, _dir) = listening(&[]);
            let id = started(&mut state);
            deliver(&mut state, pairing_key(&id), showing(&id, 3, "u"));
            state.take_worker_commands();
            let off = matches!(close, Action::SetRemoteEnabled(false));
            state.apply(close.clone());
            let mut asked = sent(&mut state);
            if off {
                assert!(matches!(
                    asked.remove(0).operation,
                    ClientOperation::UpdateSettings { .. }
                ));
            }
            let [cancel] = asked.as_slice() else {
                panic!("{close:?}: {asked:?}");
            };
            assert_eq!(
                cancel.operation,
                ClientOperation::Remote(RemoteOperation::CancelPairing {
                    pairing_id: id.clone(),
                    expected_revision: 3,
                }),
                "{close:?}"
            );
            assert_eq!(state.pairing_shown(), None, "closed at once");
            answer(&mut state, cancel.ticket, acknowledged(4));
            assert!(!state.pairing());
            assert!(
                watches(&state.take_worker_commands()).contains(&(false, vec![pairing_key(&id)])),
                "{close:?}"
            );
        }
    }

    #[test]
    fn leaving_before_the_code_shows_still_cancels() {
        let (mut state, _dir) = listening(&[]);
        state.apply(Action::StartPairing);
        let start = one(&mut state);
        // Left before the Host answered: cancelled once it has.
        state.apply(Action::CloseSettings);
        assert_eq!(sent(&mut state), []);
        answer(&mut state, start.ticket, acknowledged(2));
        let cancel = one(&mut state);
        assert!(matches!(
            cancel.operation,
            ClientOperation::Remote(RemoteOperation::CancelPairing {
                expected_revision: 2,
                ..
            })
        ));
        answer(&mut state, cancel.ticket, acknowledged(3));
        assert!(!state.pairing());
    }

    #[test]
    fn a_cancel_that_met_a_new_code_is_sent_again_at_the_newer_revision() {
        let (mut state, _dir) = listening(&[]);
        let id = started(&mut state);
        deliver(&mut state, pairing_key(&id), showing(&id, 3, "old"));
        state.take_worker_commands();
        state.apply(Action::ClosePairing);
        let cancel = one(&mut state);
        fail(&mut state, cancel.ticket, "revision_conflict");
        assert_eq!(sent(&mut state), [], "waits for the newer code");
        assert!(state.pairing());
        deliver(&mut state, pairing_key(&id), showing(&id, 4, "new"));
        assert_eq!(
            state.pairing_shown(),
            None,
            "closed, the new code is not shown"
        );
        let again = one(&mut state);
        assert!(matches!(
            again.operation,
            ClientOperation::Remote(RemoteOperation::CancelPairing {
                expected_revision: 4,
                ..
            })
        ));
        // Its answer lost: not sent again; the connection dropping ends it on the Host.
        lose(&mut state, again.ticket);
        assert!(!state.pairing());
        assert_eq!(sent(&mut state), []);
    }

    #[test]
    fn a_pairing_the_host_refused_or_ended_says_why() {
        let (mut state, _dir) = listening(&[]);
        state.apply(Action::StartPairing);
        let start = one(&mut state);
        fail(&mut state, start.ticket, "remote_off");
        assert!(!state.pairing());
        assert!(matches!(
            state.pairing_problem(),
            Some(Asked::Failed(failure)) if failure.code == "remote_off"
        ));
        // Ended on the Host's side (the pairing could not be saved): told, nothing cancelled.
        let id = started(&mut state);
        assert_eq!(state.pairing_problem().map(|_| ()), None);
        let mut ended = showing(&id, 5, "u");
        if let ClientReplyPayload::Pairing(snapshot) = &mut ended {
            snapshot.state = PairingState::Failed;
            snapshot.payload = None;
            snapshot.expires_at_ms = None;
            snapshot.error = Some(failure("pairing_failed", "disk full"));
        }
        deliver(&mut state, pairing_key(&id), ended);
        assert!(!state.pairing());
        assert_eq!(
            state
                .remote_page
                .pairing_ended()
                .map(|f| f.message.as_str()),
            Some("disk full")
        );
        assert_eq!(sent(&mut state), []);
    }

    #[test]
    fn collapsing_connection_settings_preserves_edits_without_saving_them() {
        let (mut state, _dir) = listening(&[]);
        let draft = PeerDraft {
            addresses: "host.example:443".into(),
            ..Default::default()
        };
        let saved = state.peer_shown();
        assert!(!state.peer_settings_changed());
        state.apply(Action::ExpandConnectionSettings(true));
        state.apply(Action::EditPeer(draft.clone()));
        assert!(state.peer_settings_changed());
        state.apply(Action::ExpandConnectionSettings(false));
        assert_eq!(state.remote_page.connection_settings_expanded, Some(false));
        assert_eq!(state.peer_shown(), draft);
        state.apply(Action::EditPeer(saved));
        assert!(!state.peer_settings_changed());
        assert!(sent(&mut state).is_empty());
        state.left_remote_host(None);
        assert_eq!(state.remote_page.connection_settings_expanded, None);
    }

    #[test]
    fn peer_settings_use_complete_protocol_patch_and_failed_save_keeps_the_draft() {
        let (mut state, _dir) = listening(&[]);
        let draft = PeerDraft {
            addresses: "HOST.Example.:443".into(),
            relays: "https://relay.example/ 50555\nhttps://plain.example/".into(),
            ..Default::default()
        };
        state.apply(Action::EditPeer(draft.clone()));
        state.apply(Action::SavePeer);
        let change = one(&mut state);
        let ClientOperation::UpdateSettings { patch, .. } = change.operation else {
            panic!("expected settings patch")
        };
        let peer = patch.peer_connectivity.unwrap();
        let expected_port = if cfg!(debug_assertions) { 47616 } else { 47615 };
        assert_eq!(peer.bind_address, format!("0.0.0.0:{expected_port}"));
        assert_eq!(peer.advertised_addresses[0].port, 443);
        assert_eq!(
            peer.relay_urls,
            ["https://relay.example/", "https://plain.example/"]
        );
        assert_eq!(
            peer.relay_qad.unwrap(),
            std::collections::BTreeMap::from([(
                "https://relay.example/".into(),
                std::num::NonZeroU16::new(50555).unwrap(),
            )])
        );
        assert!(!peer.automatic_port_mapping);
        fail(&mut state, change.ticket, "settings_save_failed");
        assert_eq!(state.remote_page.peer_draft, Some(draft));
        assert!(state.remote_page.peer_saving.is_some());
    }
    #[test]
    fn retry_sends_saved_complete_peer_patch_even_with_unsaved_edits() {
        let (mut state, _dir) = listening(&[]);
        let peer = PeerDraft {
            addresses: "host.example:443".into(),
            ..Default::default()
        }
        .settings()
        .unwrap();
        let mut settings = host_settings();
        settings.peer_connectivity = Some(peer.clone());
        settings.remote_enabled = true;
        deliver(
            &mut state,
            global(GlobalResource::Root),
            root(settings, 8, None),
        );
        state.take_worker_commands();
        state.apply(Action::EditPeer(PeerDraft {
            bind_address: "invalid unsaved edit".into(),
            ..Default::default()
        }));
        state.apply(Action::RetryPeer);
        assert_eq!(
            one(&mut state).operation,
            ClientOperation::UpdateSettings {
                expected_revision: 8,
                patch: HostSettingsPatch {
                    peer_connectivity: Some(peer),
                    ..Default::default()
                }
            }
        );
        assert!(state.remote_page.peer_draft.is_some());
    }
    #[test]
    fn invalid_peer_bind_or_relay_is_visible_and_sends_no_patch() {
        let (mut state, _dir) = listening(&[]);
        state.apply(Action::EditPeer(PeerDraft {
            bind_address: "hostname:123".into(),
            ..Default::default()
        }));
        state.apply(Action::SavePeer);
        assert!(state.remote_page.peer_error.is_some());
        assert!(sent(&mut state).is_empty());
        state.apply(Action::EditPeer(PeerDraft {
            relays: "https://user:secret@relay.example/".into(),
            ..Default::default()
        }));
        state.apply(Action::SavePeer);
        assert!(state.remote_page.peer_error.is_some());
        assert!(sent(&mut state).is_empty());
    }

    #[test]
    fn remote_control_is_turned_on_through_the_host_settings() {
        let (mut state, _dir) = listening(&[]);
        state.apply(Action::SetRemoteEnabled(true));
        let change = one(&mut state);
        assert_eq!(
            change.operation,
            ClientOperation::UpdateSettings {
                expected_revision: 7,
                patch: HostSettingsPatch {
                    remote_enabled: Some(true),
                    ..Default::default()
                },
            }
        );
        assert_eq!(change.basis, Some(epoch()));
        assert!(state.remote_enabled(), "as asked");
        let applied =
            ClientReplyPayload::SettingsUpdate(Box::new(SettingsUpdateOutcome::Applied {
                revision: 8,
            }));
        answer(&mut state, change.ticket, applied);
        let mut settings = host_settings();
        settings.remote_enabled = true;
        deliver(&mut state, root_key(), root(settings, 8, None));
        assert!(state.remote_enabled());
        assert_eq!(state.remote_page.enabling, None);
        // Refused: what the Host holds shows, and why.
        state.apply(Action::SetRemoteEnabled(false));
        let change = one(&mut state);
        fail(&mut state, change.ticket, "revision_conflict");
        assert!(state.remote_enabled());
    }

    #[test]
    fn devices_are_renamed_and_revoked_at_their_revision() {
        let (mut state, _dir) = listening(&["a", "b"]);
        state.apply(Action::BeginDeviceRename("a".into()));
        assert_eq!(
            state.remote_page.renaming,
            Some(("a".into(), "Work".into()))
        );
        state.apply(Action::EditDeviceName("  ".into()));
        state.apply(Action::SaveDeviceName);
        let rename = one(&mut state);
        assert_eq!(
            rename.operation,
            ClientOperation::Remote(RemoteOperation::RenameDevice {
                device_id: "a".into(),
                expected_revision: 3,
                display_name: None,
            })
        );
        // Refused: the name typed stays, to save again.
        fail(&mut state, rename.ticket, "revision_conflict");
        assert_eq!(state.remote_page.renaming, Some(("a".into(), "  ".into())));
        state.apply(Action::SaveDeviceName);
        let rename = one(&mut state);
        answer(&mut state, rename.ticket, acknowledged(4));
        assert_eq!(state.remote_page.renaming, None);
        state.apply(Action::RevokeDevice("b".into()));
        assert_eq!(
            one(&mut state).operation,
            ClientOperation::Remote(RemoteOperation::RevokeDevice {
                device_id: "b".into(),
                expected_revision: 3,
            })
        );
    }

    #[test]
    fn a_removal_or_rename_goes_with_its_phone() {
        let (mut state, _dir) = listening(&["a", "b"]);
        state.apply(Action::BeginDeviceRename("b".into()));
        state.remote_page.removing = Some("a".into());
        deliver(
            &mut state,
            global(GlobalResource::Devices),
            devices(&["a"], 4),
        );
        assert_eq!(state.remote_page.removing.as_deref(), Some("a"));
        assert_eq!(state.remote_page.renaming, None, "b left");
        let mut failed = devices(&[], 5);
        if let ClientReplyPayload::Devices(page) = &mut failed {
            page.error = Some(failure("devices_unreadable", "bad"));
        }
        deliver(&mut state, global(GlobalResource::Devices), failed);
        assert_eq!(state.remote_page.removing, None);
    }

    #[test]
    fn offline_the_page_asks_nothing() {
        let (mut state, _dir) = listening(&["a"]);
        disconnect(&mut state);
        for action in [
            Action::SetRemoteEnabled(true),
            Action::StartPairing,
            Action::RevokeDevice("a".into()),
        ] {
            state.apply(action);
        }
        assert_eq!(sent(&mut state), []);
        assert!(!state.pairing());
        assert_eq!(
            state.hosts.refused,
            Some(Refusal::Offline(ConnectionState::Reconnecting))
        );
    }

    pub(crate) fn status(listening: bool) -> ClientReplyPayload {
        let listener = if listening {
            ListenerState::Listening
        } else {
            ListenerState::Off
        };
        ClientReplyPayload::Remote(Box::new(RemoteStatusSnapshot {
            peer: Some(peer_status(listener, None)),
            identity: identity(),
            revision: 1,
            enabled: listening,
            last_error: None,
        }))
    }

    pub(crate) fn devices(ids: &[&str], revision: u64) -> ClientReplyPayload {
        ClientReplyPayload::Devices(Box::new(DevicePage {
            identity: identity(),
            revision,
            devices: ids
                .iter()
                .map(|id| ManagedDevice {
                    id: (*id).into(),
                    name: "iPhone".into(),
                    display_name: (*id == "a").then(|| "Work".into()),
                    model: "iPhone17,1".into(),
                    public_key: "aGVsbG8".into(),
                    role: DeviceRole::Controller,
                    kind: ManagedDeviceKind::Mobile,
                    paired_at: 1_700_000_000,
                    last_connected_at: None,
                })
                .collect(),
            next_cursor: None,
            error: None,
        }))
    }

    pub(crate) fn showing(id: &str, revision: u64, url: &str) -> ClientReplyPayload {
        ClientReplyPayload::Pairing(Box::new(PairingSnapshot {
            identity: identity(),
            id: id.into(),
            revision,
            role: DeviceRole::Controller,
            state: PairingState::Showing,
            payload: Some(meerkat_protocol::view::SecretString::new(url).unwrap()),
            expires_at_ms: Some(1_000),
            device_id: None,
            device_name: None,
            device_model: None,
            error: None,
        }))
    }
}
