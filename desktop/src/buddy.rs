//! Hey Buddy protocol and routing on the desktop action loop.

use crate::hosts::{HostSlot, OperationStatus, Ticket};
use crate::state::State;
use crate::tray::Action;
use meerkat::buddy_protocol::{
    Decision, Decoder, Incoming, Outgoing, Question, SnapshotState, UsageResets,
};
use meerkat::config::SavedBuddy;
use meerkat_client::ConnectionState;
use meerkat_protocol::view::{
    AccountUsage, AccountUsageState, ApprovalChoiceKind, ClientOperation, ClientReplyPayload,
    ConversationDetail, Epoch, GlobalResource, HostId, NoticeKind, PendingKind, PendingRequest,
    Provider, QuestionAnswer, ResourceKey, SessionAddress, SessionResource, SessionSummary,
    UsageWindowKind,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;

#[cfg(target_os = "macos")]
#[path = "buddy/macos.rs"]
mod transport;
#[cfg(target_os = "windows")]
#[path = "buddy/windows.rs"]
mod transport;
use transport::Native;

pub(crate) mod hardware;

type Actions = mpsc::UnboundedSender<Action>;

#[derive(Clone)]
struct Sender {
    actions: Actions,
    route: u64,
}

impl Sender {
    fn send(&self, generation: u64, event: Event) {
        let _ = self
            .actions
            .send(Action::BuddyEvent(self.route, generation, event));
    }
}

#[derive(Clone, Debug)]
pub enum Event {
    Status(String),
    Found(String, String),
    Name(String),
    Subscribed,
    Bytes(Vec<u8>),
    Disconnected(String),
    CompletionElapsed(Instant),
    ForgetTimedOut(String),
    #[cfg(target_os = "windows")]
    SystemPairingRemoved(String, bool),
    Retry,
    #[cfg(any(target_os = "windows", test))]
    RadioChanged(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionStatus {
    Idle,
    Searching,
    WaitingForDevice,
    Connecting,
    Verifying,
    Finishing,
    Connected,
    Reconnecting,
    Disconnected,
    PairingLost,
    SetupFailed,
    PoweredOff,
    Unauthorized,
    Unsupported,
    Unavailable,
}

impl ConnectionStatus {
    fn from_native(status: &str) -> Self {
        match status {
            "searching" => Self::Searching,
            "waiting_for_device" => Self::WaitingForDevice,
            "connecting" => Self::Connecting,
            "pairing" => Self::Verifying,
            "disconnected" => Self::Disconnected,
            "pairing_lost" => Self::PairingLost,
            "handshake_failed" => Self::SetupFailed,
            "powered_off" => Self::PoweredOff,
            "unauthorized" => Self::Unauthorized,
            "unsupported" => Self::Unsupported,
            _ => Self::Unavailable,
        }
    }

    fn retry_delay(self, attempt: usize) -> Option<Duration> {
        const RETRY_SECONDS: [u64; 6] = [1, 2, 4, 8, 16, 32];
        if matches!(self, Self::Disconnected | Self::SetupFailed) {
            RETRY_SECONDS.get(attempt).copied().map(Duration::from_secs)
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct RequestKey {
    host: HostId,
    epoch: Epoch,
    session: SessionAddress,
    pending: String,
}

#[derive(Debug, PartialEq, Eq)]
struct Approval {
    key: RequestKey,
    approve: Option<String>,
    deny: Option<String>,
    questions: Option<Vec<Question>>,
    text: String,
}

#[derive(Debug, PartialEq, Eq)]
enum Screen {
    Idle,
    Running(usize),
    NeedsInput,
    NeedsReview,
    Waiting(Approval),
    Completed,
}

struct InFlight {
    id: String,
    key: RequestKey,
    ticket: Ticket,
    generation: u64,
    route: u64,
}

#[derive(PartialEq)]
struct UsagePage {
    text: String,
    resets: UsageResets,
    agy_resets: Vec<Option<i64>>,
    available: Option<bool>,
}

fn agy_usage_page(title: &str, usage: &AccountUsage, failed: bool) -> UsagePage {
    use std::collections::BTreeMap;

    let mut groups = BTreeMap::new();
    for window in &usage.windows {
        let scope = window.scope.as_deref().unwrap_or("Account");
        let left = 100.0 - window.used.percent().min(100.0);
        // Match the AGY CLI display independently of Host bucket order.
        let group_order = match scope {
            "Gemini" => 0,
            "Claude / GPT" => 1,
            _ => 2,
        };
        let value = match window.kind {
            UsageWindowKind::Weekly => (0, format!("7d {left:.0}%")),
            UsageWindowKind::FiveHour => (1, format!("5h {left:.0}%")),
            _ => (2, format!("{left:.0}%")),
        };
        groups
            .entry((group_order, scope))
            .or_insert_with(Vec::new)
            .push((value.0, value.1, window.resets_at));
    }
    let available = !groups.is_empty();
    let mut agy_resets = Vec::new();
    let mut text = title.to_owned();
    let status = if failed { "\nRefresh failed" } else { "" };
    for ((_, scope), mut windows) in groups {
        windows.sort_by_key(|(order, _, _)| *order);
        let values: Vec<_> = windows.iter().map(|(_, value, _)| value.as_str()).collect();
        let name: String = scope.chars().take(14).collect();
        let row = format!("\n{name}\n{}", values.join("  "));
        if text.len() + row.len() + status.len() + 4 > 120 {
            text.push_str("\n...");
            break;
        }
        agy_resets.extend(windows.iter().map(|(_, _, reset)| *reset));
        text.push_str(&row);
    }
    text.push_str(status);
    UsagePage {
        text,
        resets: UsageResets::default(),
        agy_resets,
        available: Some(available),
    }
}

fn plan_usage_page(title: &str, usage: &AccountUsage, failed: bool) -> UsagePage {
    use std::fmt::Write as _;

    let mut text = title.to_owned();
    let mut resets = UsageResets::default();
    for (kind, label, reset) in [
        (UsageWindowKind::FiveHour, "5h", &mut resets.five_hour),
        (UsageWindowKind::Weekly, "Week", &mut resets.weekly),
    ] {
        if let Some(window) = usage
            .windows
            .iter()
            .find(|window| window.kind == kind && window.scope.is_none())
        {
            let _ = write!(text, "\n{label} used: {:.0}%", window.used.percent());
            *reset = window.resets_at;
        }
    }
    let available = text != title;
    if !available {
        text.push_str("\nNo 5h or weekly limits");
    }
    if failed {
        text.push_str("\nRefresh failed");
    }
    UsagePage {
        text,
        resets,
        agy_resets: Vec::new(),
        available: Some(available && !failed),
    }
}

#[derive(Default)]
struct Link {
    decoder: Decoder,
    questions: bool,
    device_reset: Option<String>,
    subscribed: bool,
    volume: Option<u8>,
    volume_error: bool,
    model: Option<String>,
    usage_open: bool,
    usage_sent: Option<[UsagePage; 3]>,
    ready: bool,
    revision: u32,
    screen: Option<Screen>,
    requests: HashSet<String>,
    pending_completions: usize,
    completion: Option<CompletionHold>,
}

struct CompletionHold {
    until: Instant,
    scheduled: Instant,
}

pub struct Bridge {
    native: Native,
    generation: u64,
    target: Option<String>,
    saved: Option<String>,
    pairing: bool,
    devices: BTreeMap<String, String>,
    status: ConnectionStatus,
    events: Sender,
    retry_attempt: usize,
    forget_sequence: u64,
    forget_request: Option<String>,
    #[cfg(target_os = "windows")]
    waiting_for_system_unpair: bool,
    link: Link,
    skipped: HashSet<RequestKey>,
    completion_seen: BTreeMap<HostId, (Epoch, HashSet<String>)>,
    approvals: Rc<RefCell<Approvals>>,
    device_name: Option<String>,
    sounds: [bool; 2],
}

#[derive(Default)]
struct Approvals {
    in_flight: Option<InFlight>,
    consumed: HashSet<RequestKey>,
    reconcile: Option<(Option<Ticket>, RequestKey)>,
}

impl Bridge {
    #[cfg(test)]
    fn new(actions: Actions) -> Self {
        Self::with_route(Sender { actions, route: 0 }, Default::default())
    }

    fn with_route(sender: Sender, approvals: Rc<RefCell<Approvals>>) -> Self {
        Self {
            native: Native::new(sender.clone()),
            generation: 0,
            target: None,
            saved: None,
            pairing: false,
            devices: BTreeMap::new(),
            status: ConnectionStatus::Idle,
            events: sender,
            retry_attempt: 0,
            forget_sequence: 0,
            forget_request: None,
            #[cfg(target_os = "windows")]
            waiting_for_system_unpair: false,
            link: Link::default(),
            skipped: HashSet::new(),
            completion_seen: BTreeMap::new(),
            approvals,
            device_name: None,
            sounds: [true, true],
        }
    }

    pub fn devices(&self) -> &BTreeMap<String, String> {
        &self.devices
    }

    pub fn name(&self) -> Option<&str> {
        self.device_name.as_deref()
    }

    pub fn status(&self) -> ConnectionStatus {
        self.status
    }

    pub fn is_connected(&self) -> bool {
        self.link.ready
    }

    pub fn device_reset_pending(&self) -> bool {
        self.link.device_reset.is_some()
    }

    pub fn forgetting(&self) -> bool {
        self.forget_request.is_some()
    }

    fn schedule_forget_timeout(&self, request_id: &str, delay: Duration) -> bool {
        let request_id = request_id.to_owned();
        let events = self.events.clone();
        let generation = self.generation;
        std::thread::Builder::new()
            .name("buddy-forget".into())
            .spawn(move || {
                std::thread::sleep(delay);
                events.send(generation, Event::ForgetTimedOut(request_id));
            })
            .is_ok()
    }

    fn begin_forget(&mut self, state: &mut State) {
        if self.forgetting() || self.link.device_reset.is_some() {
            return;
        }
        if !self.is_connected() {
            forget_unconfirmed(state);
            return;
        }
        self.forget_sequence += 1;
        let request_id = self.forget_sequence.to_string();
        if !self.schedule_forget_timeout(&request_id, Duration::from_secs(5)) {
            forget_unconfirmed(state);
            return;
        }
        self.write(Outgoing::Unpair {
            request_id: &request_id,
        });
        self.forget_request = Some(request_id);
    }

    fn finish_forget(
        &mut self,
        state: &mut State,
        request_id: &str,
        cleared: bool,
        new_identity: bool,
    ) {
        if self.forget_request.as_deref() != Some(request_id) {
            return;
        }
        #[cfg(target_os = "windows")]
        if self.waiting_for_system_unpair {
            return;
        }
        if !cleared {
            self.cancel_forget(state);
            return;
        }
        #[cfg(target_os = "windows")]
        if !new_identity && self.native.unpair_system(self.generation, request_id) {
            self.waiting_for_system_unpair = true;
            return;
        }
        self.complete_forget(state, new_identity);
    }

    fn complete_forget(&mut self, state: &mut State, system_ready_to_pair: bool) {
        self.forget_request = None;
        #[cfg(target_os = "windows")]
        {
            self.waiting_for_system_unpair = false;
        }
        if state.configuration_load_failed || state.configuration_recovery_pending {
            forget_unconfirmed(state);
            return;
        }
        if let Some(id) = self.saved.as_deref() {
            remove_saved_buddy(state, id);
            if cfg!(target_os = "macos") {
                buddy_feedback(
                    state,
                    "Removed from Meerkat. To remove the system pairing, forget the device in macOS Bluetooth settings.",
                    "已从 Meerkat 移除。若要清除系统配对，请在 macOS 蓝牙设置中忽略该设备。",
                );
            } else if !system_ready_to_pair {
                buddy_feedback(
                    state,
                    "Buddy cleared this pairing. If the device is still listed in system Bluetooth settings, forget it there before pairing again.",
                    "Buddy 已清除这台电脑的配对。若系统蓝牙设置中仍有这台 Buddy，请先在那里忘记设备，再重新配对。",
                );
            }
        }
    }

    fn cancel_forget(&mut self, state: &mut State) {
        #[cfg(target_os = "windows")]
        if self.waiting_for_system_unpair {
            // Buddy already confirmed. The remaining work is in Windows settings.
            self.complete_forget(state, false);
            return;
        }
        if self.forget_request.take().is_some() {
            forget_unconfirmed(state);
        }
    }

    pub fn repairing_saved_device(&self) -> bool {
        self.pairing && self.saved.is_some()
    }

    pub fn volume(&self) -> Option<u8> {
        self.link.volume
    }

    pub fn volume_error(&self) -> bool {
        self.link.volume_error
    }

    pub fn set_volume(&self, volume: u8) {
        if self.link.volume.is_some() && volume <= 100 {
            self.write(Outgoing::VolumeSet { volume });
        }
    }

    pub fn model(&self) -> Option<&str> {
        self.link.model.as_deref()
    }

    fn select(&mut self, target: Option<String>, searching: bool) {
        self.generation = self
            .native
            .select(target.as_deref(), searching, self.pairing);
        self.target = target;
        self.link = Link::default();
        self.devices.clear();
        self.status = if searching {
            ConnectionStatus::Searching
        } else if self.target.is_some() {
            ConnectionStatus::Connecting
        } else {
            ConnectionStatus::Idle
        };
    }

    pub fn scan(&mut self) {
        self.retry_attempt = 0;
        self.pairing = true;
        self.select(None, true);
    }

    pub fn pair(&mut self, id: String) {
        if self.pairing
            && let Some(name) = self.devices.get(&id)
        {
            self.device_name = Some(name.clone());
            self.select(Some(id), false);
        }
    }

    pub fn cancel(&mut self) {
        self.pairing = false;
        self.retry_attempt = 0;
        self.select(self.saved.clone(), false);
    }

    pub fn can_retry(&self) -> bool {
        self.saved.is_some()
            && !self.pairing
            && matches!(
                self.status,
                ConnectionStatus::Disconnected | ConnectionStatus::SetupFailed
            )
            && self.status.retry_delay(self.retry_attempt).is_none()
    }

    pub fn reconnect(&mut self) {
        if self.saved.is_none()
            || (!self.can_retry() && self.status != ConnectionStatus::PairingLost)
        {
            return;
        }
        self.pairing = self.status == ConnectionStatus::PairingLost;
        self.retry_attempt = 0;
        self.select(self.saved.clone(), false);
    }

    #[cfg(any(target_os = "windows", test))]
    fn radio_changed(&mut self, powered: bool) {
        if self.status == ConnectionStatus::PairingLost || (self.target.is_none() && !self.pairing)
        {
            return;
        }
        if powered {
            if self.status == ConnectionStatus::PoweredOff {
                self.select(self.target.clone(), self.target.is_none());
            }
        } else {
            // Invalidate all callbacks from the retired transport, but retain the target.
            self.generation = self.native.select(None, false, false);
            self.link = Link::default();
            self.devices.clear();
            self.retry_attempt = 0;
            self.status = ConnectionStatus::PoweredOff;
        }
    }

    fn schedule_reconnect(&mut self) {
        if self.pairing || self.saved.is_none() || self.target != self.saved {
            return;
        }
        let Some(delay) = self.status.retry_delay(self.retry_attempt) else {
            return;
        };
        let events = self.events.clone();
        let generation = self.generation;
        match std::thread::Builder::new()
            .name("buddy-reconnect".into())
            .spawn(move || {
                std::thread::sleep(delay);
                events.send(generation, Event::Retry);
            }) {
            Ok(_) => {
                self.retry_attempt += 1;
                self.status = ConnectionStatus::Reconnecting;
            }
            Err(error) => log::warn!("Could not schedule Buddy reconnect: {error}"),
        }
    }

    fn write(&self, message: Outgoing<'_>) {
        if let Some(data) = message.encode() {
            self.native.write(self.generation, &data);
        }
    }

    fn reset(&mut self) {
        self.link = Link::default();
        self.native.reset(self.generation);
    }

    pub fn event(&mut self, state: &mut State, generation: u64, event: Event) {
        if let Event::ForgetTimedOut(request_id) = &event {
            if generation == self.generation {
                if self.link.device_reset.as_ref() == Some(request_id) {
                    self.reset();
                } else if self.forget_request.as_ref() == Some(request_id) {
                    self.cancel_forget(state);
                }
            }
            return;
        }
        #[cfg(any(target_os = "windows", test))]
        if let Event::RadioChanged(powered) = event {
            if !powered {
                self.cancel_forget(state);
            }
            self.radio_changed(powered);
            return;
        }
        if matches!(event, Event::Retry) {
            if generation == self.generation && self.status == ConnectionStatus::Reconnecting {
                self.select(self.saved.clone(), false);
            }
            return;
        }
        if let Event::CompletionElapsed(deadline) = event {
            if generation == self.generation
                && let Some(hold) = &self.link.completion
                && hold.scheduled == deadline
            {
                if hold.until > deadline {
                    self.schedule_completion_end(hold.until);
                } else {
                    self.link.completion = None;
                }
            }
            return;
        }
        if generation < self.generation
            || (matches!(&event, Event::Subscribed | Event::Bytes(_))
                && !self.native.is_current(generation))
        {
            return;
        }
        if generation > self.generation {
            self.cancel_forget(state);
            self.generation = generation;
            self.link = Link::default();
            self.devices.clear();
        }
        match event {
            Event::Status(status) => self.status = ConnectionStatus::from_native(&status),
            Event::Found(id, name) if self.pairing && self.target.is_none() => {
                self.devices.insert(id, name);
            }
            Event::Found(..) => {}
            Event::Name(name) => {
                if !name.is_empty() && self.name().is_none_or(|name| name == "Hey Buddy") {
                    self.device_name = Some(name);
                }
            }
            Event::Disconnected(status) => {
                self.cancel_forget(state);
                self.link = Link::default();
                if status == "link_lost" && !self.pairing && self.saved.is_some() {
                    self.select(self.saved.clone(), false);
                    self.status = ConnectionStatus::WaitingForDevice;
                    return;
                }
                self.status = ConnectionStatus::from_native(&status);
                if self.status == ConnectionStatus::PairingLost
                    || (self.repairing_saved_device() && self.status.retry_delay(0).is_some())
                {
                    self.status = ConnectionStatus::PairingLost;
                    self.pairing = false;
                    self.generation = self.native.select(None, false, false);
                } else if self.status == ConnectionStatus::PoweredOff {
                    self.retry_attempt = 0;
                } else {
                    self.schedule_reconnect();
                }
            }
            Event::Subscribed => {
                self.status = ConnectionStatus::Finishing;
                self.link.subscribed = true;
                self.write(Outgoing::Hello {
                    version: 1,
                    questions: true,
                });
            }
            Event::Bytes(bytes) if self.link.subscribed => self.receive(state, &bytes),
            Event::Bytes(_)
            | Event::Retry
            | Event::CompletionElapsed(_)
            | Event::ForgetTimedOut(_) => {}
            #[cfg(target_os = "windows")]
            Event::SystemPairingRemoved(request_id, removed) => {
                if self.waiting_for_system_unpair
                    && self.forget_request.as_deref() == Some(request_id.as_str())
                {
                    self.complete_forget(state, removed);
                }
            }
            #[cfg(any(target_os = "windows", test))]
            Event::RadioChanged(_) => {
                unreachable!("radio events are handled before the transport generation")
            }
        }
    }

    fn receive(&mut self, state: &mut State, bytes: &[u8]) {
        for message in self.link.decoder.push(bytes) {
            match message {
                Incoming::Hello {
                    version: 1,
                    model,
                    questions,
                } if !self.link.ready => {
                    self.link.model = Some(model);
                    self.link.questions = questions;
                    self.link.ready = true;
                    self.status = ConnectionStatus::Connected;
                    self.retry_attempt = 0;
                    self.native.handshake_done(self.generation);
                    if self.pairing {
                        self.pairing = false;
                        self.saved = self.target.clone();
                    }
                    self.write(Outgoing::VolumeGet);
                }
                Incoming::Hello { version, .. } if version != 1 => {
                    self.reset();
                    break;
                }
                Incoming::Error { code } if code == "unsupported_version" => {
                    self.reset();
                    break;
                }
                Incoming::UnpairResult {
                    request_id,
                    cleared,
                    new_identity,
                } => {
                    self.finish_forget(state, &request_id, cleared, new_identity);
                }
                Incoming::UnpairPrepare { request_id }
                    if self.link.ready
                        && self.forget_request.is_none()
                        && !state.configuration_load_failed
                        && !state.configuration_recovery_pending
                        && self.saved.as_ref().is_some_and(|id| {
                            state
                                .config
                                .buddy_devices
                                .iter()
                                .any(|device| &device.id == id)
                        }) =>
                {
                    if self.schedule_forget_timeout(&request_id, Duration::from_secs(8)) {
                        self.write(Outgoing::UnpairReady {
                            request_id: &request_id,
                        });
                        self.complete_forget(state, false);
                        self.saved = None;
                        self.link.ready = false;
                        // Let the queued reply reach Buddy before dropping the transport.
                        self.link.device_reset = Some(request_id);
                    }
                }
                Incoming::UnpairCleared { request_id }
                    if self.link.device_reset.as_ref() == Some(&request_id) =>
                {
                    self.reset();
                    break;
                }
                Incoming::UsageOpen if self.link.ready => {
                    self.link.usage_open = true;
                    self.link.usage_sent = None;
                }
                Incoming::UsageVisible { agent } if self.link.ready && self.link.usage_open => {
                    let provider = match agent.as_str() {
                        "codex" => Provider::Codex,
                        "claude" => Provider::Claude,
                        "agy" => Provider::Antigravity,
                        _ => continue,
                    };
                    if let Some((host, _)) = state.usage_hosts().into_iter().next() {
                        let _ = state.hosts.submit(
                            &host,
                            ClientOperation::ReadAccountUsage {
                                provider,
                                refresh: false,
                                visible: true,
                            },
                        );
                    }
                }
                Incoming::UsageClose => {
                    self.link.usage_open = false;
                    self.link.usage_sent = None;
                }
                Incoming::VolumeState { volume, error } if self.link.ready => {
                    if let Some(volume) = volume.filter(|volume| *volume <= 100) {
                        self.link.volume = Some(volume);
                    }
                    self.link.volume_error = error.is_some();
                }
                Incoming::ActionRequest {
                    request_id,
                    approval_id,
                    decision,
                } if self.link.ready => {
                    self.action(state, request_id, &approval_id, decision);
                }
                _ => {}
            }
        }
    }

    fn action(&mut self, state: &mut State, id: String, alias: &str, decision: Decision) {
        if self.link.requests.contains(&id) {
            return;
        }
        if self.link.requests.len() == 4096 {
            self.reset();
            return;
        }
        self.link.requests.insert(id.clone());
        let expected = format!("approval_{}", self.link.revision);
        let submitted = if alias == expected
            && let Some(Screen::Waiting(approval)) = &self.link.screen
            && let Screen::Waiting(current) = self.screen(state)
            && current == *approval
            && self.approvals.borrow().in_flight.is_none()
        {
            if decision == Decision::Skip && self.link.questions {
                self.skipped.insert(current.key);
                self.result(&id, true, "Skipped on this Buddy");
                return;
            }
            current.operation(decision).and_then(|operation| {
                let key = current.key;
                let ticket = state
                    .hosts
                    .submit_buddy(&key.host, operation, &key.epoch, id.clone())
                    .ok()?;
                Some(InFlight {
                    id: id.clone(),
                    key,
                    ticket,
                    generation: self.generation,
                    route: self.events.route,
                })
            })
        } else {
            None
        };
        if let Some(submitted) = submitted {
            self.approvals.borrow_mut().in_flight = Some(submitted);
        } else {
            self.result(&id, false, "Review in Meerkat or try again");
            self.link.screen = None;
        }
    }

    fn result(&self, id: &str, accepted: bool, text: &str) {
        self.write(Outgoing::ActionResult {
            request_id: id,
            accepted,
            text: Some(text),
        });
    }

    pub fn usage_open(&self) -> bool {
        self.link.usage_open
    }

    fn sync_usage(&mut self, state: &State) {
        if !self.link.usage_open {
            return;
        }
        let host = state.usage_hosts().into_iter().next().map(|(id, _)| id);
        let pages = crate::state::USAGE_AGENTS.map(|provider| {
            let title = match provider {
                Provider::Codex => "Codex usage",
                Provider::Claude => "Claude usage",
                Provider::Antigravity => "AGY quota left",
            };
            let status = |message, available| UsagePage {
                text: format!("{title}\n{message}"),
                resets: UsageResets::default(),
                agy_resets: Vec::new(),
                available,
            };
            let Some(host) = &host else {
                return status("No online Host", Some(false));
            };
            let Some(view) = state.account_usage(host, provider) else {
                return status("Reading...", None);
            };
            let Some(usage) = &view.usage else {
                return if view.state == AccountUsageState::Failed {
                    status("Unavailable", Some(false))
                } else {
                    status("Reading...", None)
                };
            };
            if !usage.plan_limits {
                return status("No plan limits", Some(false));
            }
            let failed = view.state == AccountUsageState::Failed;
            if provider == Provider::Antigravity {
                agy_usage_page(title, usage, failed)
            } else {
                plan_usage_page(title, usage, failed)
            }
        });
        let previous = self.link.usage_sent.as_ref();
        let sampled_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        if previous.is_none_or(|old| old[..2] != pages[..2]) {
            self.write(Outgoing::UsageState {
                codex: &pages[0].text,
                claude: &pages[1].text,
                codex_available: pages[0].available,
                claude_available: pages[1].available,
                sampled_at,
                codex_resets: pages[0].resets,
                claude_resets: pages[1].resets,
            });
        }
        if previous.is_none_or(|old| old[2] != pages[2]) {
            self.write(Outgoing::AgyUsage {
                agy: &pages[2].text,
                agy_available: pages[2].available,
                sampled_at,
                agy_resets: &pages[2].agy_resets,
            });
        }
        self.link.usage_sent = Some(pages);
    }

    fn observe_completions(&mut self, state: &State) {
        let key = ResourceKey::Global(GlobalResource::Attention);
        let live = self.link.ready && self.link.revision > 0;
        for slot in state.hosts.listed() {
            let epoch = slot.client.epoch();
            let Some(cached) = slot.read_model.get(&key).filter(|cached| {
                slot.connection_state == ConnectionState::Connected
                    && !cached.stale
                    && &cached.identity.epoch == epoch
            }) else {
                continue;
            };
            let ClientReplyPayload::Attention(page) = cached.payload.as_ref() else {
                continue;
            };
            let initialized = self
                .completion_seen
                .get(&slot.host_id)
                .is_some_and(|(seen_epoch, _)| seen_epoch == epoch);
            let (seen_epoch, seen) = self
                .completion_seen
                .entry(slot.host_id.clone())
                .or_insert_with(|| (epoch.clone(), HashSet::new()));
            if seen_epoch != epoch {
                *seen_epoch = epoch.clone();
                seen.clear();
            }
            for notice in &page.notices {
                if seen.insert(notice.id.clone())
                    && initialized
                    && live
                    && notice.kind == NoticeKind::Completed
                {
                    self.link.pending_completions += 1;
                }
            }
        }
    }

    #[cfg(test)]
    fn sync(&mut self, state: &mut State) {
        let finished = self.approvals.borrow_mut().advance(state);
        if let Some((pending, accepted, uncertain)) = finished {
            self.report_resolution(pending, accepted, uncertain);
        }
        self.sync_screen(state);
    }

    fn sync_screen(&mut self, state: &State) {
        if self.forgetting() {
            return;
        }
        self.sync_usage(state);
        self.observe_completions(state);
        if self
            .approvals
            .borrow()
            .in_flight
            .as_ref()
            .is_some_and(|pending| {
                pending.route == self.events.route && pending.generation == self.generation
            })
        {
            return;
        }
        if !self.link.ready {
            return;
        }
        self.approvals.borrow_mut().prune_consumed(state);
        self.skipped.retain(|key| request_still_pending(state, key));
        let screen = self.screen(state);
        // An active approval owns the screen and its action alias.
        if !matches!(screen, Screen::Waiting(_)) {
            if self.link.pending_completions > 0 {
                for _ in 0..std::mem::take(&mut self.link.pending_completions) {
                    if !self.publish_screen(Screen::Completed) {
                        return;
                    }
                }
                let until = Instant::now() + Duration::from_secs(3);
                if let Some(hold) = &mut self.link.completion {
                    hold.until = until;
                } else {
                    self.schedule_completion_end(until);
                }
                return;
            }
            if self.link.screen == Some(Screen::Completed) && self.link.completion.is_some() {
                return;
            }
        }
        if self.link.screen.as_ref() == Some(&screen) {
            return;
        }
        self.publish_screen(screen);
    }

    fn schedule_completion_end(&mut self, deadline: Instant) {
        let events = self.events.clone();
        let generation = self.generation;
        match std::thread::Builder::new()
            .name("buddy-completion".into())
            .spawn(move || {
                std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
                events.send(generation, Event::CompletionElapsed(deadline));
            }) {
            Ok(_) => {
                self.link.completion = Some(CompletionHold {
                    until: deadline,
                    scheduled: deadline,
                });
            }
            Err(error) => {
                self.link.completion = None;
                log::warn!("Could not schedule Buddy completion end: {error}");
            }
        }
    }

    fn publish_screen(&mut self, screen: Screen) -> bool {
        let Some(revision) = self.link.revision.checked_add(1) else {
            self.reset();
            return false;
        };
        let alias = format!("approval_{revision}");
        let (kind, text) = match &screen {
            Screen::Idle => (SnapshotState::Idle, "Idle"),
            Screen::Running(_) => (SnapshotState::Running, "Running"),
            Screen::NeedsInput => (SnapshotState::Running, "Waiting for input"),
            Screen::NeedsReview => (SnapshotState::Running, "Review in Meerkat"),
            Screen::Waiting(approval) if let Some(questions) = &approval.questions => (
                SnapshotState::WaitingQuestion {
                    approval_id: &alias,
                    questions,
                },
                approval.text.as_str(),
            ),
            Screen::Waiting(approval) => (
                SnapshotState::WaitingApproval {
                    approval_id: &alias,
                    can_approve: !self.link.questions || approval.approve.is_some(),
                    can_deny: !self.link.questions || approval.deny.is_some(),
                },
                approval.text.as_str(),
            ),
            Screen::Completed => (SnapshotState::Completed, "Completed"),
        };
        let sound = match &screen {
            Screen::Waiting(_) => self.sounds[0],
            Screen::Completed => self.sounds[1] && self.link.revision > 0,
            _ => false,
        };
        self.write(Outgoing::Snapshot {
            running_count: match screen {
                Screen::Running(count) => Some(count),
                _ => None,
            },
            revision,
            sound,
            wake: matches!(screen, Screen::NeedsInput | Screen::NeedsReview).then_some(true),
            state: kind,
            text,
        });
        self.link.revision = revision;
        self.link.screen = Some(screen);
        true
    }

    fn report_resolution(&mut self, pending: InFlight, accepted: bool, uncertain: bool) {
        if pending.generation == self.generation && self.link.ready {
            self.result(
                &pending.id,
                accepted,
                if accepted {
                    "Decision applied"
                } else if uncertain {
                    "Check Meerkat for the outcome"
                } else {
                    "Decision rejected"
                },
            );
            self.link.screen = None;
        }
    }

    fn screen(&self, state: &State) -> Screen {
        let approvals = self.approvals.borrow();
        let displayed = match &self.link.screen {
            Some(Screen::Waiting(approval)) => Some(&approval.key),
            _ => None,
        };
        let mut waiting = None;
        let mut running_count = 0;
        let mut needs_input = false;
        let mut needs_review = false;
        for (slot, summary) in live_sessions(state) {
            running_count += usize::from(summary.state.running);
            let mut input = summary.state.waiting_input;
            let mut review = summary.state.waiting_approval
                && approvals.in_flight.as_ref().is_none_or(|pending| {
                    pending.key.host != slot.host_id || pending.key.session != summary.address
                });
            if approvals.in_flight.is_none()
                && watch_candidate(summary, self.link.questions)
                && let Some(detail) = live_detail(slot, &summary.address)
            {
                for pending in &detail.pending {
                    let Some(approval) =
                        actionable_approval(slot, summary, pending, self.link.questions)
                    else {
                        continue;
                    };
                    if self.skipped.contains(&approval.key) {
                        match pending.kind {
                            PendingKind::Question => input = false,
                            PendingKind::Approval | PendingKind::Plan => review = false,
                            _ => {}
                        }
                        continue;
                    }
                    if approvals.consumed.contains(&approval.key) {
                        continue;
                    }
                    if displayed.is_none() || displayed == Some(&approval.key) {
                        return Screen::Waiting(approval);
                    }
                    if waiting.is_none() {
                        waiting = Some(approval);
                    }
                }
            }
            needs_input |= input;
            needs_review |= review;
        }

        match waiting {
            Some(approval) => Screen::Waiting(approval),
            None if needs_review => Screen::NeedsReview,
            None if needs_input => Screen::NeedsInput,
            None if running_count > 0 => Screen::Running(running_count),
            None => Screen::Idle,
        }
    }
}

fn request_still_pending(state: &State, key: &RequestKey) -> bool {
    let Some(slot) = state.hosts.slot(&key.host) else {
        return false;
    };
    let Some(snapshot) = slot.live_snapshot() else {
        return true;
    };
    key.epoch == *slot.client.epoch()
        && snapshot
            .sessions
            .iter()
            .any(|summary| summary.address == key.session && watch_candidate(summary, true))
        && live_detail(slot, &key.session).is_none_or(|detail| {
            detail
                .pending
                .iter()
                .any(|pending| pending.id == key.pending)
        })
}

impl Approvals {
    fn prune_consumed(&mut self, state: &State) {
        self.consumed
            .retain(|key| request_still_pending(state, key));
    }

    fn advance(&mut self, state: &mut State) -> Option<(InFlight, bool, bool)> {
        self.reconcile_host(state);
        let pending = self.in_flight.as_ref()?;
        let status = state
            .hosts
            .operation(pending.ticket)
            .map(|record| &record.status);
        if matches!(status, Some(OperationStatus::Queued)) {
            return None;
        }
        let accepted = matches!(status, Some(OperationStatus::Replied(reply))
            if matches!(reply.as_ref(), ClientReplyPayload::Acknowledged(_)));
        let uncertain = matches!(
            status,
            Some(OperationStatus::Unknown { .. } | OperationStatus::Error(_)) | None
        );
        let pending = self.in_flight.take()?;
        if accepted || uncertain {
            self.consumed.insert(pending.key.clone());
        }
        if uncertain {
            self.reconcile = Some((None, pending.key.clone()));
            self.reconcile_host(state);
        }
        Some((pending, accepted, uncertain))
    }

    fn reconcile_host(&mut self, state: &mut State) {
        let Some((ticket, key)) = &mut self.reconcile else {
            return;
        };
        if let Some(ticket) = *ticket {
            match state.hosts.operation(ticket).map(|record| &record.status) {
                Some(OperationStatus::Queued) => return,
                Some(OperationStatus::Replied(reply)) => {
                    if let ClientReplyPayload::Conversation(detail) = reply.as_ref()
                        && detail.identity.epoch == key.epoch
                        && detail.session == key.session
                        && !detail.stale
                        && !detail.reading
                        && detail
                            .pending
                            .iter()
                            .any(|pending| pending.id == key.pending)
                    {
                        self.consumed.remove(key);
                    }
                }
                _ => {}
            }
            self.reconcile = None;
            return;
        }
        let Some(slot) = state.hosts.slot(&key.host) else {
            return;
        };
        if slot.connection_state != ConnectionState::Connected {
            return;
        }
        if slot.client.epoch() != &key.epoch {
            self.consumed.remove(key);
            self.reconcile = None;
            return;
        }
        *ticket = state
            .hosts
            .submit(
                &key.host,
                ClientOperation::ReadConversation {
                    session: key.session.clone(),
                    before: None,
                    limit: 1,
                },
            )
            .ok();
    }
}

pub struct Devices {
    actions: Actions,
    next_route: u64,
    paired: BTreeMap<String, Bridge>,
    adding: Option<Bridge>,
    selected: Option<String>,
    approvals: Rc<RefCell<Approvals>>,
    approval_watches: BTreeMap<HostId, HashSet<SessionAddress>>,
}

fn buddy_feedback(state: &mut State, english: &'static str, chinese: &'static str) {
    state.toasts.message = Some((
        state.locale().text(english, chinese).to_owned(),
        Instant::now(),
    ));
}

fn forget_unconfirmed(state: &mut State) {
    buddy_feedback(
        state,
        "Buddy did not confirm unpairing. The saved pairing was kept.",
        "Buddy 未确认解除配对，已保留本机配对记录。",
    );
}

fn remove_saved_buddy(state: &mut State, id: &str) {
    state.config.buddy_devices.retain(|device| device.id != id);
    state.changed();
}

impl Devices {
    pub fn new(actions: Actions) -> Self {
        Self {
            actions,
            next_route: 0,
            paired: BTreeMap::new(),
            adding: None,
            selected: None,
            approvals: Default::default(),
            approval_watches: BTreeMap::new(),
        }
    }

    fn bridge(&mut self) -> Bridge {
        self.next_route += 1;
        Bridge::with_route(
            Sender {
                actions: self.actions.clone(),
                route: self.next_route,
            },
            self.approvals.clone(),
        )
    }

    pub fn scan(&mut self) {
        let mut bridge = self.bridge();
        bridge.scan();
        self.adding = Some(bridge);
    }

    pub fn pair(&mut self, id: String) {
        if !self.paired.contains_key(&id)
            && let Some(adding) = &mut self.adding
        {
            adding.pair(id);
        }
    }

    pub fn cancel(&mut self) {
        self.adding = None;
    }

    pub fn adding(&self) -> Option<&Bridge> {
        self.adding.as_ref()
    }

    pub fn devices(&self) -> &BTreeMap<String, Bridge> {
        &self.paired
    }

    pub fn select(&mut self, id: String) {
        if self.paired.contains_key(&id) {
            self.selected = Some(id);
        }
    }

    pub fn selected(&self) -> Option<(&str, &Bridge)> {
        let id = self.selected.as_deref()?;
        self.paired
            .get(id)
            .filter(|bridge| !bridge.device_reset_pending())
            .map(|bridge| (id, bridge))
    }

    pub fn reconnect(&mut self, id: &str) {
        if let Some(bridge) = self.paired.get_mut(id) {
            bridge.reconnect();
        }
    }

    pub fn forget(&mut self, state: &mut State, id: &str) {
        if let Some(bridge) = self.paired.get_mut(id) {
            bridge.begin_forget(state);
        }
    }

    pub fn remove_local(&mut self, state: &mut State, id: &str) {
        if self
            .paired
            .get(id)
            .is_some_and(|bridge| !bridge.is_connected() && !bridge.forgetting())
        {
            remove_saved_buddy(state, id);
            buddy_feedback(
                state,
                "Pairing removed from Meerkat only. Buddy still has its Bluetooth pairing.",
                "只移除了 Meerkat 中的配对记录，Buddy 仍保留蓝牙配对。",
            );
        }
    }

    pub fn set_volume(&self, id: &str, volume: u8) {
        if let Some(bridge) = self.paired.get(id) {
            bridge.set_volume(volume);
        }
    }

    pub fn connected(&self, id: &str) -> bool {
        self.paired.get(id).is_some_and(Bridge::is_connected)
    }

    pub fn usage_open(&self) -> bool {
        self.paired.values().any(Bridge::usage_open)
    }

    pub fn event(&mut self, state: &mut State, route: u64, generation: u64, event: Event) {
        if let Some(adding) = self
            .adding
            .as_mut()
            .filter(|bridge| bridge.events.route == route)
        {
            adding.event(state, generation, event);
            if let Some(id) = adding.saved.clone() {
                let bridge = self.adding.take().unwrap();
                if !state.configuration_load_failed && !state.configuration_recovery_pending {
                    state.config.buddy_devices.push(SavedBuddy {
                        id: id.clone(),
                        name: bridge.name().unwrap_or("Hey Buddy").to_owned(),
                        approval_sound: bridge.sounds[0],
                        completion_sound: bridge.sounds[1],
                    });
                    state.changed();
                    self.selected = Some(id.clone());
                    self.paired.insert(id, bridge);
                }
            }
        } else if let Some(bridge) = self
            .paired
            .values_mut()
            .find(|bridge| bridge.events.route == route)
        {
            bridge.event(state, generation, event);
            if let Some(name) = bridge.name()
                && name != "Hey Buddy"
                && let Some(device) = state.config.buddy_devices.iter_mut().find(|device| {
                    Some(device.id.as_str()) == bridge.saved.as_deref()
                        && device.name == "Hey Buddy"
                })
            {
                device.name = name.to_owned();
                state.changed();
            }
        }
    }

    pub fn sync(&mut self, state: &mut State) {
        self.paired.retain(|id, bridge| {
            bridge.link.device_reset.is_some()
                || state
                    .config
                    .buddy_devices
                    .iter()
                    .any(|device| &device.id == id)
        });
        for device in &state.config.buddy_devices {
            if !self.paired.contains_key(&device.id) {
                let mut bridge = self.bridge();
                bridge.saved = Some(device.id.clone());
                bridge.device_name = Some(device.name.clone());
                bridge.cancel();
                self.paired.insert(device.id.clone(), bridge);
            }
            if let Some(bridge) = self.paired.get_mut(&device.id) {
                bridge.sounds = [device.approval_sound, device.completion_sound];
            }
        }
        if self.selected().is_none() {
            self.selected = self
                .paired
                .iter()
                .find_map(|(id, bridge)| (!bridge.device_reset_pending()).then(|| id.clone()));
        }
        if let Some((pending, accepted, uncertain)) = self.approvals.borrow_mut().advance(state)
            && let Some(bridge) = self
                .paired
                .values_mut()
                .find(|bridge| bridge.events.route == pending.route)
        {
            bridge.report_resolution(pending, accepted, uncertain);
        }
        self.sync_approval_watches(state);
        for bridge in self.paired.values_mut() {
            bridge.sync_screen(state);
        }
    }

    fn sync_approval_watches(&mut self, state: &mut State) {
        let mut wanted: BTreeMap<HostId, HashSet<SessionAddress>> = BTreeMap::new();
        if self.paired.values().any(|bridge| bridge.link.ready) {
            let questions = self
                .paired
                .values()
                .any(|bridge| bridge.link.ready && bridge.link.questions);
            for (slot, summary) in
                live_sessions(state).filter(|(_, s)| watch_candidate(s, questions))
            {
                wanted
                    .entry(slot.host_id.clone())
                    .or_default()
                    .insert(summary.address.clone());
            }
        }
        for (host, watched) in &self.approval_watches {
            let gone: Vec<_> = watched
                .iter()
                .filter(|session| {
                    !wanted
                        .get(host)
                        .is_some_and(|sessions| sessions.contains(*session))
                })
                .map(conversation_key)
                .collect();
            if !gone.is_empty() {
                state.hosts.unwatch(host, gone);
            }
        }
        for (host, sessions) in &wanted {
            let previously_wanted = self.approval_watches.get(host);
            let membership_changed = previously_wanted != Some(sessions);
            let watched = state.hosts.slot(host).map_or(&[][..], HostSlot::watched);
            let added: Vec<_> = sessions
                .iter()
                .filter_map(|session| {
                    let key = conversation_key(session);
                    let new = !previously_wanted.is_some_and(|sessions| sessions.contains(session));
                    // A failed worker watch clears its hold. Retry after membership changes
                    // so releasing another approval can free a subscription slot.
                    (new || (membership_changed && !watched.contains(&key))).then_some(key)
                })
                .collect();
            for batch in added.chunks(meerkat_protocol::view::MAX_SUBSCRIPTION_RESOURCES) {
                if let Err(error) = state.hosts.watch(host, batch.to_vec()) {
                    log::warn!(
                        "Cannot watch Buddy approvals on {}: {error:?}",
                        host.as_str()
                    );
                }
            }
        }
        self.approval_watches = wanted;
    }
}

fn live_sessions(state: &State) -> impl Iterator<Item = (&HostSlot, &SessionSummary)> {
    state.hosts.listed().flat_map(|slot| {
        slot.live_snapshot()
            .into_iter()
            .flat_map(move |snapshot| snapshot.sessions.iter().map(move |summary| (slot, summary)))
    })
}

fn watch_candidate(summary: &SessionSummary, questions: bool) -> bool {
    (summary.state.waiting_approval && (summary.capabilities.approve || questions))
        || (questions && summary.state.waiting_input)
}

fn actionable_approval(
    slot: &HostSlot,
    summary: &SessionSummary,
    pending: &PendingRequest,
    questions_enabled: bool,
) -> Option<Approval> {
    let key = RequestKey {
        host: slot.host_id.clone(),
        epoch: slot.client.epoch().clone(),
        session: summary.address.clone(),
        pending: pending.id.clone(),
    };
    if questions_enabled && pending.kind == PendingKind::Question && summary.state.waiting_input {
        if summary.capabilities.answer
            && let Some(questions) = buddy_questions(pending)
        {
            return Some(Approval {
                key,
                approve: None,
                deny: None,
                questions: Some(questions),
                text: display_text(&pending.summary),
            });
        }
        return Some(Approval::handoff(key, "Answer in Meerkat"));
    }
    if questions_enabled && pending.kind == PendingKind::Plan && summary.state.waiting_approval {
        return Some(Approval::handoff(key, "Review in Meerkat"));
    }
    if pending.kind != PendingKind::Approval || !summary.state.waiting_approval {
        return None;
    }
    let choice = |kind| {
        pending
            .choices
            .iter()
            .find(|choice| choice.kind == kind && !choice.requires_review)
            .map(|choice| choice.id.clone())
    };
    let approve = choice(ApprovalChoiceKind::AllowOnce);
    let deny = choice(ApprovalChoiceKind::Deny);
    if questions_enabled
        && ((approve.is_none() && deny.is_none())
            || !summary.capabilities.approve
            || pending.unavailable_reason.is_some())
    {
        return Some(Approval::handoff(key, "Review in Meerkat"));
    }
    if !summary.capabilities.approve || (approve.is_none() && deny.is_none()) {
        return None;
    }
    let text = if approve.is_none() {
        display_text(&format!("Review in Meerkat: {}", pending.summary))
    } else {
        display_text(&pending.summary)
    };
    Some(Approval {
        key,
        questions: None,
        approve,
        deny,
        text,
    })
}

// A choice must survive the trip exactly: the Host accepts the original option label.
fn buddy_questions(pending: &PendingRequest) -> Option<Vec<Question>> {
    if pending.unavailable_reason.is_some() || !(1..=8).contains(&pending.questions.len()) {
        return None;
    }
    let mut questions = Vec::new();
    for question in &pending.questions {
        if question.secret || !(1..=16).contains(&question.options.len()) {
            return None;
        }
        let mut seen = HashSet::new();
        if question
            .options
            .iter()
            .any(|o| !seen.insert(o.label.as_str()))
        {
            return None;
        }
        questions.push(Question {
            text: question.question.clone(),
            multi: question.multi_select,
            other: question.other,
            options: question.options.iter().map(|o| o.label.clone()).collect(),
        });
    }
    // Check the escaped JSON with the longest possible alias and revision.
    Outgoing::Snapshot {
        revision: u32::MAX,
        running_count: None,
        sound: false,
        wake: None,
        text: &display_text(&pending.summary),
        state: SnapshotState::WaitingQuestion {
            approval_id: "approval_4294967295",
            questions: &questions,
        },
    }
    .encode()?;
    Some(questions)
}

impl Approval {
    fn handoff(key: RequestKey, text: &str) -> Self {
        Self {
            key,
            approve: None,
            deny: None,
            questions: Some(Vec::new()),
            text: text.into(),
        }
    }

    fn operation(&self, decision: Decision) -> Option<ClientOperation> {
        let session = self.key.session.clone();
        let pending_id = self.key.pending.clone();
        match decision {
            Decision::Answer { answers } => {
                let questions = self.questions.as_ref()?;
                if questions.is_empty() || answers.len() != questions.len() {
                    return None;
                }
                let answers = questions
                    .iter()
                    .zip(answers)
                    .enumerate()
                    .map(|(index, (question, selected))| {
                        if selected.is_empty() || (!question.multi && selected.len() != 1) {
                            return None;
                        }
                        let mut seen = HashSet::new();
                        let answers = selected
                            .into_iter()
                            .map(|n| {
                                if !seen.insert(n) {
                                    return None;
                                }
                                question.options.get(usize::from(n)).cloned()
                            })
                            .collect::<Option<_>>()?;
                        Some(QuestionAnswer {
                            index: index as u32,
                            answers,
                        })
                    })
                    .collect::<Option<_>>()?;
                Some(ClientOperation::RespondAnswers {
                    session,
                    pending_id,
                    answers,
                })
            }
            Decision::Approve | Decision::Deny => {
                let choice_id = if decision == Decision::Approve {
                    &self.approve
                } else {
                    &self.deny
                }
                .clone()?;
                Some(ClientOperation::RespondChoice {
                    session,
                    pending_id,
                    choice_id,
                    review_token: None,
                    feedback: None,
                })
            }
            Decision::Skip => None,
        }
    }
}

fn conversation_key(session: &SessionAddress) -> ResourceKey {
    ResourceKey::Session {
        session: session.clone(),
        resource: SessionResource::Conversation,
    }
}

fn live_detail<'a>(slot: &'a HostSlot, session: &SessionAddress) -> Option<&'a ConversationDetail> {
    let cached = slot.read_model.get(&conversation_key(session))?;
    let epoch = slot.client.epoch();
    if cached.stale || &cached.identity.epoch != epoch {
        return None;
    }
    let ClientReplyPayload::Conversation(detail) = cached.payload.as_ref() else {
        return None;
    };
    (!detail.stale && !detail.reading && &detail.identity.epoch == epoch).then_some(detail)
}

fn display_text(text: &str) -> String {
    let mut clean = String::new();
    for character in text.chars() {
        let character = if character.is_control() {
            ' '
        } else {
            character
        };
        if clean.len() + character.len_utf8() > 120 {
            break;
        }
        clean.push(character);
    }
    clean
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hosts::{HostReply, WorkerCommand};
    use crate::state::fixtures;
    use meerkat_protocol::view::{
        ApprovalChoice, ClientReply, OperationAcknowledged, PendingRequest, SessionResource,
    };

    const REQUEST_ID: &str = "6df1ec2f571d4868ad7a12b89161c4d3";

    fn pending_request(requires_review: bool) -> PendingRequest {
        PendingRequest {
            id: "host approval/1".into(),
            kind: PendingKind::Approval,
            summary: "Allow this command?".into(),
            detail_json: None,
            detail_truncated: requires_review,
            detail_cursor: None,
            review_token: None,
            choices: [
                ("approve", ApprovalChoiceKind::AllowOnce, requires_review),
                ("reject", ApprovalChoiceKind::Deny, false),
            ]
            .into_iter()
            .map(|(id, kind, requires_review)| ApprovalChoice {
                id: id.into(),
                label: id.into(),
                detail: String::new(),
                kind,
                requires_review,
                primary: false,
            })
            .collect(),
            questions: Vec::new(),
            unavailable_reason: None,
        }
    }

    fn pending(state: &mut State, requires_review: bool) {
        let session = fixtures::address("s1");
        let mut detail = fixtures::conversation(&session, Vec::new());
        detail.pending.push(pending_request(requires_review));
        fixtures::give(
            state,
            fixtures::key(&session, SessionResource::Conversation),
            ClientReplyPayload::Conversation(Box::new(detail)),
        );
        state.take_worker_commands();
    }

    fn fixture(requires_review: bool) -> (State, tempfile::TempDir, Bridge) {
        let session = fixtures::address("s1");
        let mut summary = fixtures::summary(&session, "Agent");
        summary.state.waiting_approval = true;
        let (mut state, directory) = fixtures::showing(summary, Vec::new());
        pending(&mut state, requires_review);
        let (sender, _) = mpsc::unbounded_channel();
        let mut bridge = Bridge::new(sender);
        bridge.link.ready = true;
        bridge.sync(&mut state);
        assert!(matches!(bridge.link.screen, Some(Screen::Waiting(_))));
        (state, directory, bridge)
    }

    #[test]
    fn forgetting_keeps_the_saved_device_until_a_matching_success_ack() {
        let (mut state, _directory, mut bridge) = fixture(false);
        let id = "current";
        bridge.saved = Some(id.into());
        for id in [id, "other"] {
            state.config.buddy_devices.push(SavedBuddy {
                id: id.into(),
                name: id.into(),
                approval_sound: true,
                completion_sound: true,
            });
        }

        bridge.begin_forget(&mut state);
        let request = bridge.forget_request.clone().unwrap();
        bridge.finish_forget(&mut state, "stale", true, true);
        assert_eq!(state.config.buddy_devices.len(), 2);
        assert!(bridge.forgetting());

        bridge.finish_forget(&mut state, &request, false, false);
        assert_eq!(state.config.buddy_devices.len(), 2);
        assert!(!bridge.forgetting());

        bridge.begin_forget(&mut state);
        let interrupted = bridge.forget_request.clone().unwrap();
        bridge.event(
            &mut state,
            bridge.generation,
            Event::ForgetTimedOut(interrupted),
        );
        assert_eq!(state.config.buddy_devices.len(), 2);
        assert!(!bridge.forgetting());

        bridge.begin_forget(&mut state);
        let retry = bridge.forget_request.clone().unwrap();
        assert_ne!(request, retry);
        bridge.finish_forget(&mut state, &request, true, true);
        assert_eq!(state.config.buddy_devices.len(), 2);
        state.toasts.message = None;
        bridge.finish_forget(&mut state, &retry, true, true);
        #[cfg(target_os = "macos")]
        assert!(state.toasts.message.is_some());
        assert_eq!(state.config.buddy_devices.len(), 1);
        assert_eq!(state.config.buddy_devices[0].id, "other");
    }

    #[test]
    fn device_reset_only_removes_its_confirmed_saved_record() {
        let (mut state, _directory, mut bridge) = fixture(false);
        bridge.saved = Some("current".into());
        for id in ["current", "other"] {
            state.config.buddy_devices.push(SavedBuddy {
                id: id.into(),
                name: "Hey Buddy".into(),
                approval_sound: true,
                completion_sound: true,
            });
        }
        let prepare = b"{\"type\":\"unpair.prepare\",\"request_id\":\"reset1\"}\n";
        let cleared =
            |id: &str| format!("{{\"type\":\"unpair.cleared\",\"request_id\":\"{id}\"}}\n",);
        bridge.link.subscribed = true;
        bridge.link.ready = false;
        bridge.receive(&mut state, prepare);
        assert!(bridge.link.device_reset.is_none());

        bridge.link.ready = true;
        bridge.receive(&mut state, cleared("reset1").as_bytes());
        assert_eq!(state.config.buddy_devices.len(), 2);
        bridge.receive(&mut state, prepare);
        assert_eq!(bridge.link.device_reset.as_deref(), Some("reset1"));
        assert_eq!(state.config.buddy_devices.len(), 1);
        bridge.receive(&mut state, cleared("wrong").as_bytes());
        assert!(bridge.device_reset_pending());
        bridge.receive(&mut state, cleared("reset1").as_bytes());
        assert_eq!(state.config.buddy_devices.len(), 1);
        assert_eq!(state.config.buddy_devices[0].id, "other");
        assert!(!bridge.link.ready);
    }

    #[test]
    fn offline_removal_only_acts_on_an_offline_device() {
        let (mut state, _directory, mut bridge) = fixture(false);
        let id = "current";
        bridge.saved = Some(id.into());
        state.config.buddy_devices.push(SavedBuddy {
            id: id.into(),
            name: id.into(),
            approval_sound: true,
            completion_sound: true,
        });
        let (actions, _) = mpsc::unbounded_channel();
        let mut devices = Devices::new(actions);
        devices.paired.insert(id.into(), bridge);
        devices.remove_local(&mut state, id);
        assert_eq!(state.config.buddy_devices.len(), 1);

        devices.paired.get_mut(id).unwrap().link.ready = false;
        devices.remove_local(&mut state, id);
        assert!(state.config.buddy_devices.is_empty());
        assert!(state.toasts.message.is_some());
    }

    #[test]
    fn an_invalid_bond_waits_for_an_explicit_repair_of_the_saved_buddy() {
        let (mut state, _directory, mut bridge) = fixture(false);
        let id = "74269290-1c32-4a4c-8759-96a166411f24";
        bridge.saved = Some(id.into());
        bridge.target = bridge.saved.clone();
        bridge.event(
            &mut state,
            bridge.generation,
            Event::Disconnected("pairing_lost".into()),
        );
        assert_eq!(bridge.status(), ConnectionStatus::PairingLost);
        assert!(!bridge.is_connected());
        assert_eq!(bridge.retry_attempt, 0);
        bridge.reconnect();
        assert!(bridge.repairing_saved_device());
        assert_eq!(bridge.saved.as_deref(), Some(id));
        assert_eq!(bridge.target.as_deref(), Some(id));
    }

    #[test]
    fn waiting_for_buddy_and_retry_backoff_have_no_manual_retry_action() {
        let (mut state, _directory, mut bridge) = fixture(false);
        bridge.saved = Some("saved".into());
        bridge.target = bridge.saved.clone();
        bridge.link.ready = false;
        bridge.retry_attempt = 5;
        bridge.event(
            &mut state,
            bridge.generation,
            Event::Status("waiting_for_device".into()),
        );
        assert_eq!(bridge.status(), ConnectionStatus::WaitingForDevice);
        assert_eq!(bridge.retry_attempt, 5);
        assert!(!bridge.can_retry());
        let generation = bridge.generation;
        bridge.reconnect();
        assert_eq!(bridge.generation, generation);

        bridge.event(
            &mut state,
            bridge.generation,
            Event::Disconnected("handshake_failed".into()),
        );
        assert_eq!(bridge.status(), ConnectionStatus::Reconnecting);
        assert!(!bridge.can_retry());
        let generation = bridge.generation;
        bridge.reconnect();
        assert_eq!(bridge.generation, generation);

        bridge.event(&mut state, generation, Event::Retry);
        bridge.event(
            &mut state,
            bridge.generation,
            Event::Disconnected("handshake_failed".into()),
        );
        assert_eq!(bridge.status(), ConnectionStatus::SetupFailed);
        assert!(bridge.can_retry());
        bridge.reconnect();
        assert_eq!(bridge.retry_attempt, 0);
        assert!(!bridge.can_retry());
    }

    #[test]
    fn a_live_link_drop_restarts_waiting_without_using_a_retry() {
        let (mut state, _directory, mut bridge) = fixture(false);
        bridge.saved = Some("saved".into());
        bridge.target = bridge.saved.clone();
        let generation = bridge.generation;
        bridge.event(
            &mut state,
            generation,
            Event::Disconnected("link_lost".into()),
        );
        assert!(!bridge.is_connected());
        assert_ne!(bridge.generation, generation);
        assert_eq!(bridge.retry_attempt, 0);
        assert!(!bridge.can_retry());
    }

    #[test]
    fn radio_recovery_resumes_a_saved_device_but_respects_lost_pairing() {
        let (mut state, _directory, mut bridge) = fixture(false);
        bridge.saved = Some("saved".into());
        bridge.target = bridge.saved.clone();
        bridge.retry_attempt = 4;
        let generation = bridge.generation;
        bridge.event(&mut state, generation, Event::RadioChanged(false));
        assert_eq!(bridge.status(), ConnectionStatus::PoweredOff);
        assert!(!bridge.is_connected());
        assert!(!bridge.can_retry());
        assert_eq!(bridge.retry_attempt, 0);
        bridge.event(
            &mut state,
            generation,
            Event::Status("waiting_for_device".into()),
        );
        assert_eq!(bridge.status(), ConnectionStatus::PoweredOff);
        bridge.event(&mut state, generation, Event::RadioChanged(true));
        assert_eq!(bridge.status(), ConnectionStatus::Connecting);
        assert_eq!(bridge.target, bridge.saved);

        bridge.event(
            &mut state,
            bridge.generation,
            Event::Disconnected("pairing_lost".into()),
        );
        bridge.event(&mut state, bridge.generation, Event::RadioChanged(false));
        bridge.event(&mut state, bridge.generation, Event::RadioChanged(true));
        assert_eq!(bridge.status(), ConnectionStatus::PairingLost);
    }

    #[test]
    fn background_questions_and_nonactionable_approvals_have_an_attention_screen() {
        let session = fixtures::address("background");
        let mut summary = fixtures::summary(&session, "Background session");
        summary.state.running = true;
        summary.state.waiting_input = true;
        let (mut state, _directory) = fixtures::listing(vec![summary.clone()], Vec::new());
        let (sender, _) = mpsc::unbounded_channel();
        let mut bridge = Bridge::new(sender);
        bridge.link.ready = true;
        bridge.sync(&mut state);
        assert_eq!(bridge.link.screen, Some(Screen::NeedsInput));

        summary.state.waiting_input = false;
        summary.state.waiting_approval = true;
        summary.capabilities.approve = false;
        fixtures::deliver(
            &mut state,
            vec![fixtures::root(fixtures::snapshot(
                vec![summary],
                Vec::new(),
            ))],
        );
        bridge.sync(&mut state);
        assert_eq!(bridge.link.screen, Some(Screen::NeedsReview));
    }

    #[test]
    fn running_background_sessions_keep_the_same_screen_across_selection_changes() {
        let idle = fixtures::address("idle");
        let active = fixtures::address("active");
        let mut running = fixtures::summary(&active, "Running in the background");
        running.state.running = true;
        let (mut state, _directory) =
            fixtures::listing(vec![fixtures::summary(&idle, "Idle"), running], Vec::new());
        let (sender, _) = mpsc::unbounded_channel();
        let mut bridge = Bridge::new(sender);
        bridge.link.ready = true;
        bridge.sync(&mut state);
        assert_eq!(bridge.link.screen, Some(Screen::Running(1)));
        let revision = bridge.link.revision;

        for session in [&active, &idle] {
            state.apply(Action::Select(crate::state::Selection::session(
                &fixtures::host(),
                session,
            )));
            bridge.sync(&mut state);
            assert_eq!(bridge.link.revision, revision);
        }
        let mut first = fixtures::summary(&active, "Active");
        first.state.running = true;
        let mut second = fixtures::summary(&idle, "Now active");
        second.state.running = true;
        fixtures::deliver(
            &mut state,
            vec![fixtures::root(fixtures::snapshot(
                vec![first, second],
                Vec::new(),
            ))],
        );
        bridge.sync(&mut state);
        assert_eq!(bridge.link.screen, Some(Screen::Running(2)));
        assert_eq!(bridge.link.revision, revision + 1);
        fixtures::deliver(
            &mut state,
            vec![fixtures::root(fixtures::snapshot(
                vec![fixtures::summary(&idle, "Idle")],
                Vec::new(),
            ))],
        );
        bridge.sync(&mut state);
        assert_eq!(bridge.link.screen, Some(Screen::Idle));
    }

    #[test]
    fn subscribes_to_and_routes_an_unselected_remote_approval() {
        use crate::state::multi_host_tests as hosts;

        let (mut state, _directory) = hosts::started();
        hosts::connect_local(&mut state);
        hosts::connect_remote(&mut state);
        let local = hosts::local();
        let remote = hosts::remote();
        let session = fixtures::address("shared-id");
        let idle = fixtures::summary(&session, "Local session");
        hosts::list_on(&mut state, &local, vec![idle.clone()], Vec::new());
        state.apply(Action::Select(crate::state::Selection::session(
            &local, &session,
        )));
        let mut waiting = idle.clone();
        waiting.state.waiting_approval = true;
        hosts::list_on(&mut state, &remote, vec![waiting], Vec::new());
        state.take_worker_commands();

        let (actions, _) = mpsc::unbounded_channel();
        let mut devices = Devices::new(actions);
        let mut bridge = devices.bridge();
        bridge.link.ready = true;
        devices.paired.insert("buddy".into(), bridge);
        state.config.buddy_devices.push(SavedBuddy {
            id: "buddy".into(),
            name: "Hey Buddy".into(),
            approval_sound: true,
            completion_sound: true,
        });
        devices.sync(&mut state);
        assert_eq!(
            devices.paired["buddy"].link.screen,
            Some(Screen::NeedsReview)
        );
        let key = conversation_key(&session);
        assert!(state.take_worker_commands().iter().any(|command| {
            matches!(command, WorkerCommand::Watch { host_id, keys }
                if host_id == &remote && keys.contains(&key))
        }));

        let mut detail = fixtures::conversation(&session, Vec::new());
        detail.identity = hosts::identity(&remote);
        detail.pending.push(pending_request(false));
        hosts::give_to(
            &mut state,
            &remote,
            key.clone(),
            ClientReplyPayload::Conversation(Box::new(detail)),
        );
        devices.sync(&mut state);
        let bridge = devices.paired.get_mut("buddy").unwrap();
        assert!(
            matches!(&bridge.link.screen, Some(Screen::Waiting(approval))
            if approval.key.host == remote)
        );
        let alias = format!("approval_{}", bridge.link.revision);
        state.take_worker_commands();
        bridge.action(&mut state, REQUEST_ID.into(), &alias, Decision::Deny);
        assert!(state.take_worker_commands().iter().any(|command| {
            matches!(command, WorkerCommand::Operation {
                host_id,
                operation: ClientOperation::RespondChoice { session: target, .. },
                ..
            } if host_id == &remote && target == &session)
        }));

        hosts::list_on(&mut state, &remote, vec![idle], Vec::new());
        devices.sync(&mut state);
        assert!(state.take_worker_commands().iter().any(|command| {
            matches!(command, WorkerCommand::Unwatch { host_id, keys }
                if host_id == &remote && keys.contains(&key))
        }));
    }

    #[test]
    fn completion_from_another_session_is_sent_once_and_offline_history_stays_quiet() {
        use meerkat_protocol::view::{GlobalResource, NoticeKind, NoticeLocation};

        let selected = fixtures::address("s1");
        let background = fixtures::address("s2");
        let mut running = fixtures::summary(&selected, "Agent");
        running.state.running = true;
        let (mut state, _directory) = fixtures::showing(running, Vec::new());
        let (sender, _) = mpsc::unbounded_channel();
        let mut bridge = Bridge::new(sender);
        let mut notices = Vec::new();
        let mut deliver = |state: &mut State, revision, id| {
            notices.insert(
                0,
                fixtures::notice(
                    id,
                    &background,
                    NoticeKind::Completed,
                    NoticeLocation::Meerkat,
                ),
            );
            fixtures::give(
                state,
                ResourceKey::Global(GlobalResource::Attention),
                ClientReplyPayload::Attention(Box::new(fixtures::attention(
                    revision,
                    notices.clone(),
                ))),
            );
        };

        deliver(&mut state, 1, "history");
        bridge.link.ready = true;
        bridge.sync(&mut state);
        assert_eq!(bridge.link.screen, Some(Screen::Running(1)));

        // Resolving an approval clears the displayed snapshot to force a refresh.
        bridge.link.screen = None;
        deliver(&mut state, 2, "background-completion");
        bridge.sync(&mut state);
        assert!(matches!(bridge.link.screen, Some(Screen::Completed)));
        let revision = bridge.link.revision;
        bridge.sync(&mut state);
        assert!(matches!(bridge.link.screen, Some(Screen::Completed)));
        assert_eq!(bridge.link.revision, revision);
        state.chat.selection = None;
        bridge.sync(&mut state);
        assert_eq!(bridge.link.screen, Some(Screen::Completed));
        assert_eq!(bridge.link.revision, revision);
        let deadline = bridge.link.completion.as_ref().unwrap().scheduled;
        bridge.event(
            &mut state,
            bridge.generation,
            Event::CompletionElapsed(deadline),
        );
        bridge.sync(&mut state);
        assert_eq!(bridge.link.screen, Some(Screen::Running(1)));
        assert_eq!(bridge.link.revision, revision + 1);

        bridge.link = Link::default();
        deliver(&mut state, 3, "offline-completion");
        bridge.sync(&mut state);
        bridge.link.ready = true;
        bridge.sync(&mut state);
        assert_eq!(bridge.link.screen, Some(Screen::Running(1)));

        deliver(&mut state, 4, "after-reconnect");
        bridge.sync(&mut state);
        assert!(matches!(bridge.link.screen, Some(Screen::Completed)));
        let first_deadline = bridge.link.completion.as_ref().unwrap().scheduled;
        deliver(&mut state, 5, "another-completion-during-the-hold");
        bridge.sync(&mut state);
        bridge.event(
            &mut state,
            bridge.generation,
            Event::CompletionElapsed(first_deadline),
        );
        bridge.sync(&mut state);
        assert_eq!(bridge.link.screen, Some(Screen::Completed));
        assert!(bridge.link.completion.as_ref().unwrap().scheduled > first_deadline);
    }

    #[test]
    fn sends_one_decision_and_waits_for_host_ack_before_replacing_snapshot() {
        for (decision, expected_choice) in
            [(Decision::Approve, "approve"), (Decision::Deny, "reject")]
        {
            let (mut state, _directory, mut bridge) = fixture(false);
            bridge.action(&mut state, REQUEST_ID.into(), "approval_1", decision);
            bridge.action(
                &mut state,
                REQUEST_ID.into(),
                "approval_1",
                Decision::Approve,
            );
            bridge.sync(&mut state);
            assert_eq!(bridge.link.revision, 1);
            let commands = state.take_worker_commands();
            let [
                WorkerCommand::Operation {
                    host_id,
                    ticket,
                    operation:
                        ClientOperation::RespondChoice {
                            session,
                            pending_id,
                            choice_id,
                            ..
                        },
                    basis: Some(epoch),
                    request_id: Some(id),
                },
            ] = commands.as_slice()
            else {
                panic!("expected one authorized decision: {commands:?}");
            };
            let identity = fixtures::identity();
            assert_eq!(host_id, &identity.host_id);
            assert_eq!(epoch, &identity.epoch);
            assert_eq!(session, &fixtures::address("s1"));
            assert_eq!(pending_id, "host approval/1");
            assert_eq!(choice_id, expected_choice);
            assert_eq!(id, REQUEST_ID);
            state.hosts.on_reply(
                host_id,
                *ticket,
                HostReply::Done(Ok(ClientReply {
                    id: id.clone(),
                    identity,
                    host_now_ms: None,
                    payload: ClientReplyPayload::Acknowledged(Box::new(OperationAcknowledged {
                        revision: None,
                    })),
                })),
            );
            bridge.sync(&mut state);
            assert_eq!(bridge.link.revision, 2);
            assert!(!matches!(bridge.link.screen, Some(Screen::Waiting(_))));
        }
    }

    #[test]
    fn retries_transient_failures_with_a_bounded_delay() {
        assert_eq!(
            ConnectionStatus::Disconnected.retry_delay(0),
            Some(Duration::from_secs(1))
        );
        assert_eq!(
            ConnectionStatus::SetupFailed.retry_delay(5),
            Some(Duration::from_secs(32))
        );
        assert_eq!(ConnectionStatus::Disconnected.retry_delay(6), None);
        assert_eq!(ConnectionStatus::PoweredOff.retry_delay(0), None);
        assert_eq!(ConnectionStatus::Unauthorized.retry_delay(0), None);
    }

    #[test]
    fn routes_each_saved_buddy_independently() {
        let (mut state, _directory, _) = fixture(false);
        let (actions, _) = mpsc::unbounded_channel();
        let mut devices = Devices::new(actions);
        state.config.buddy_devices.push(SavedBuddy {
            id: "first".into(),
            name: "First Buddy".into(),
            approval_sound: false,
            completion_sound: true,
        });
        state.config.buddy_devices.push(SavedBuddy {
            id: "second".into(),
            name: "Desk Buddy".into(),
            approval_sound: true,
            completion_sound: false,
        });
        devices.sync(&mut state);
        assert_eq!(devices.devices().len(), 2);
        assert_eq!(devices.devices()["first"].sounds, [false, true]);
        assert_eq!(devices.devices()["second"].sounds, [true, false]);
        devices.select("second".into());
        assert_eq!(devices.selected().unwrap().0, "second");

        let bridge = &devices.devices()["second"];
        devices.event(
            &mut state,
            bridge.events.route,
            bridge.generation,
            Event::Status("pairing".into()),
        );
        assert_eq!(
            devices.devices()["second"].status(),
            ConnectionStatus::Verifying
        );
        assert_eq!(
            devices.devices()["first"].status(),
            ConnectionStatus::Connecting
        );
    }

    #[test]
    fn two_buddies_cannot_submit_the_same_approval() {
        let (mut state, _directory, mut first) = fixture(false);
        let (actions, _) = mpsc::unbounded_channel();
        let mut second = Bridge::with_route(Sender { actions, route: 1 }, first.approvals.clone());
        second.link.ready = true;
        second.sync(&mut state);
        assert!(matches!(second.link.screen, Some(Screen::Waiting(_))));
        first.action(&mut state, REQUEST_ID.into(), "approval_1", Decision::Deny);
        second.action(
            &mut state,
            "0123456789abcdef0123456789abcdef".into(),
            "approval_1",
            Decision::Approve,
        );
        assert_eq!(state.take_worker_commands().len(), 1);
        second.sync(&mut state);
        assert!(!matches!(second.link.screen, Some(Screen::Waiting(_))));
    }

    #[test]
    fn disconnect_drops_partial_input_and_does_not_resubmit_an_in_flight_decision() {
        let (mut state, _directory, mut bridge) = fixture(false);
        bridge.action(&mut state, REQUEST_ID.into(), "approval_1", Decision::Deny);
        state.take_worker_commands();
        let generation = bridge.generation;
        bridge.link.decoder.push(b"{\"type\":\"hello\",");
        bridge.event(
            &mut state,
            generation + 1,
            Event::Disconnected("disconnected".into()),
        );
        assert!(!bridge.link.ready);
        assert_eq!(bridge.link.revision, 0);
        assert!(bridge.link.requests.is_empty());
        assert!(
            bridge
                .link
                .decoder
                .push(b"\"version\":1,\"model\":\"M5Stack StickS3 (K150)\"}\n")
                .is_empty()
        );
        bridge.link.ready = true;
        bridge.sync(&mut state);
        assert_eq!(bridge.link.revision, 1);
        assert!(!matches!(bridge.link.screen, Some(Screen::Waiting(_))));
        assert!(state.take_worker_commands().is_empty());
    }

    #[test]
    fn cached_approval_is_read_only_until_the_host_refreshes_it() {
        let (mut state, _directory, mut bridge) = fixture(false);
        let key = fixtures::key(&fixtures::address("s1"), SessionResource::Conversation);
        let mut cached = state
            .hosts
            .slot(&fixtures::host())
            .unwrap()
            .read_model
            .get(&key)
            .unwrap()
            .clone();
        cached.stale = true;
        fixtures::deliver(&mut state, vec![(key, Some(cached))]);
        state.take_worker_commands();
        bridge.action(
            &mut state,
            REQUEST_ID.into(),
            "approval_1",
            Decision::Approve,
        );
        assert!(state.take_worker_commands().is_empty());
    }

    #[test]
    fn stale_alias_and_unreviewed_approval_do_not_reach_the_host() {
        let (mut state, _directory, mut bridge) = fixture(true);
        bridge.action(&mut state, REQUEST_ID.into(), "approval_0", Decision::Deny);
        assert!(state.take_worker_commands().is_empty());
        bridge.sync(&mut state);
        let next_id = "6df1ec2f571d4868ad7a12b89161c4d4";
        bridge.action(&mut state, next_id.into(), "approval_2", Decision::Approve);
        assert!(state.take_worker_commands().is_empty());
        bridge.sync(&mut state);
        assert_eq!(bridge.link.revision, 3);
        assert!(matches!(bridge.link.screen, Some(Screen::Waiting(_))));
    }

    fn question_request() -> PendingRequest {
        use meerkat_protocol::view::{PendingQuestion, QuestionOption};
        PendingRequest {
            kind: PendingKind::Question,
            questions: [false, true]
                .map(|multi_select| PendingQuestion {
                    header: String::new(),
                    question: "Choose a color".into(),
                    options: ["Red", "Blue"]
                        .into_iter()
                        .map(|label| QuestionOption {
                            label: label.into(),
                            description: String::new(),
                        })
                        .collect(),
                    multi_select,
                    other: true,
                    secret: false,
                })
                .into(),
            choices: Vec::new(),
            ..pending_request(false)
        }
    }

    fn give_question(state: &mut State, request: PendingRequest) {
        let session = fixtures::address("s1");
        let mut detail = fixtures::conversation(&session, Vec::new());
        detail.pending.push(request);
        fixtures::give(
            state,
            conversation_key(&session),
            ClientReplyPayload::Conversation(Box::new(detail)),
        );
        state.take_worker_commands();
    }

    #[test]
    fn question_answers_are_atomic_and_checked_against_the_live_labels() {
        let session = fixtures::address("s1");
        let mut summary = fixtures::summary(&session, "Question");
        summary.state.waiting_input = true;
        summary.capabilities.answer = true;
        let (mut state, _dir) = fixtures::showing(summary, Vec::new());
        let mut request = question_request();
        give_question(&mut state, request.clone());
        let (sender, _) = mpsc::unbounded_channel();
        let mut bridge = Bridge::new(sender);
        bridge.link.ready = true;
        bridge.link.questions = true;
        bridge.sync(&mut state);
        let Some(Screen::Waiting(approval)) = &bridge.link.screen else {
            panic!("missing questions")
        };
        for answers in [
            vec![],
            vec![vec![1]],
            vec![vec![0, 1], vec![0]],
            vec![vec![0], vec![]],
            vec![vec![0], vec![1, 1]],
            vec![vec![0], vec![2]],
        ] {
            assert!(approval.operation(Decision::Answer { answers }).is_none());
        }
        request.questions[0].options.swap(0, 1);
        give_question(&mut state, request);
        let packet = |id: &str, alias: &str| {
            format!(
                "{}\n",
                serde_json::json!({
                    "type": "action.request", "request_id": id, "approval_id": alias,
                    "decision": "answer", "answers": [[0],[0,1]]
                })
            )
        };
        bridge.receive(&mut state, packet(REQUEST_ID, "approval_1").as_bytes());
        assert!(state.take_worker_commands().is_empty());
        bridge.sync(&mut state);
        let bytes = packet("3df1ec2f571d4868ad7a12b89161c4d4", "approval_2");
        bridge.receive(&mut state, bytes.as_bytes());
        bridge.receive(&mut state, bytes.as_bytes());
        let commands = state.take_worker_commands();
        let [
            WorkerCommand::Operation {
                operation:
                    ClientOperation::RespondAnswers {
                        session: target,
                        answers,
                        ..
                    },
                ..
            },
        ] = commands.as_slice()
        else {
            panic!("{commands:?}")
        };
        assert_eq!(target, &session);
        assert_eq!(
            answers,
            &[
                QuestionAnswer {
                    index: 0,
                    answers: vec!["Blue".into()]
                },
                QuestionAnswer {
                    index: 1,
                    answers: vec!["Red".into(), "Blue".into()]
                }
            ]
        );
    }

    #[test]
    fn skip_preserves_partial_approval_for_other_buddies_and_the_host() {
        let (mut state, _dir, mut bridge) = fixture(true);
        bridge.link.questions = true;
        bridge.sync(&mut state);
        assert!(
            matches!(&bridge.link.screen, Some(Screen::Waiting(a)) if a.questions.is_none() && a.approve.is_none() && a.deny.is_some())
        );
        bridge.action(&mut state, REQUEST_ID.into(), "approval_1", Decision::Skip);
        bridge.sync(&mut state);
        assert_eq!(bridge.link.screen, Some(Screen::Idle));
        bridge.link = Link::default();
        bridge.link.ready = true;
        bridge.link.questions = true;
        bridge.sync(&mut state);
        assert_eq!(bridge.link.screen, Some(Screen::Idle));
        let mut peer = Bridge::with_route(bridge.events.clone(), bridge.approvals.clone());
        peer.link.ready = true;
        peer.link.questions = true;
        peer.sync(&mut state);
        assert!(matches!(peer.link.screen, Some(Screen::Waiting(_))));
        assert!(state.take_worker_commands().is_empty());
    }

    #[test]
    fn questions_requiring_client_input_or_exceeding_device_limits_are_not_exposed() {
        let request = question_request();
        assert!(buddy_questions(&request).is_some());
        let mut bad = request.clone();
        bad.questions[1].secret = true;
        assert!(buddy_questions(&bad).is_none());
        bad = request.clone();
        bad.questions[1].options.clear();
        assert!(buddy_questions(&bad).is_none());
        bad = request.clone();
        bad.questions[0].question = "line\nbreak".into();
        assert!(buddy_questions(&bad).is_none());
        bad = request;
        let mut q = bad.questions[0].clone();
        q.options = (0..16)
            .map(|i| meerkat_protocol::view::QuestionOption {
                label: format!("{i}{}", "x".repeat(70)),
                description: String::new(),
            })
            .collect();
        bad.questions = vec![q; 8];
        assert!(buddy_questions(&bad).is_none());
    }

    #[test]
    fn agy_reports_remaining_quota_by_group_in_one_frame() {
        use meerkat_protocol::view::{UsageWindow, UsedPercent};

        let windows = [
            ("Claude / GPT", UsageWindowKind::FiveHour, 10.0),
            ("Gemini", UsageWindowKind::FiveHour, 20.0),
            ("Gemini", UsageWindowKind::Weekly, 100.0),
            ("Claude / GPT", UsageWindowKind::Weekly, 0.0),
        ]
        .map(|(name, kind, used)| UsageWindow {
            kind,
            scope: Some(name.to_owned()),
            used: UsedPercent::new(used).unwrap(),
            resets_at: (used != 0.0).then_some(1000 + used as i64),
            duration_minutes: None,
        });
        let usage = AccountUsage {
            plan: None,
            plan_limits: true,
            read_at_ms: 0,
            windows: windows.into(),
        };
        let page = agy_usage_page("AGY quota left", &usage, false);
        let frame = Outgoing::AgyUsage {
            agy: &page.text,
            agy_available: page.available,
            sampled_at: 1000,
            agy_resets: &page.agy_resets,
        }
        .encode()
        .unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&frame).unwrap(),
            serde_json::json!({
                "type": "usage.agy", "agy_available": true,
                "sampled_at": 1000, "agy_resets": [1100, 1020, null, 1010],
                "agy": "AGY quota left\nGemini\n7d 0%  5h 80%\nClaude / GPT\n7d 100%  5h 90%"
            })
        );
    }

    #[test]
    fn weekly_only_omits_five_hour_and_passes_through_its_reset() {
        use meerkat_protocol::view::{UsageWindow, UsedPercent};

        let mut usage = AccountUsage {
            plan: None,
            plan_limits: true,
            read_at_ms: 0,
            windows: vec![
                UsageWindow {
                    kind: UsageWindowKind::FiveHour,
                    scope: Some("Model".to_owned()),
                    used: UsedPercent::new(5.).unwrap(),
                    resets_at: Some(1_800_000_060),
                    duration_minutes: Some(300),
                },
                UsageWindow {
                    kind: UsageWindowKind::Weekly,
                    scope: None,
                    used: UsedPercent::new(15.).unwrap(),
                    resets_at: Some(1_800_100_000),
                    duration_minutes: Some(10_080),
                },
            ],
        };
        let UsagePage {
            text,
            resets,
            available,
            ..
        } = plan_usage_page("Codex usage", &usage, false);
        assert_eq!(available, Some(true));
        assert_eq!(text, "Codex usage\nWeek used: 15%");
        assert_eq!(resets.five_hour, None);
        assert_eq!(resets.weekly, Some(1_800_100_000));

        usage.windows[0].scope = None;
        usage.windows[1].resets_at = None;
        let UsagePage {
            text,
            resets,
            available,
            ..
        } = plan_usage_page("Codex usage", &usage, true);
        assert_eq!(available, Some(false));
        assert_eq!(
            text,
            "Codex usage\n5h used: 5%\nWeek used: 15%\nRefresh failed"
        );
        assert_eq!(resets.five_hour, Some(1_800_000_060));
        assert_eq!(resets.weekly, None);
    }
}
