use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use meerkat_protocol::view::{ResourceKey, ServiceWelcome};
use tokio::sync::Notify;

use crate::{HostMachine, PendingRequest};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientEvent {
    /// Handshake completed. `restarted`: the Host epoch differs from the previous
    /// connection, so earlier pending writes and epoch-bound edits are void. `machine`:
    /// what a remote Host's device handshake said of its computer this time, and the
    /// route this connection took to it.
    Connected {
        welcome: Box<ServiceWelcome>,
        machine: Option<HostMachine>,
        restarted: bool,
    },
    /// These cached resources were re-read. Consecutive notifications are merged.
    Changed(Vec<ResourceKey>),
    /// The connection dropped; the cache is stale and read-only until reconnected.
    /// `pending` lists caller requests that were in flight and how each ended.
    Disconnected {
        reason: String,
        pending: Vec<PendingRequest>,
    },
    /// The client stopped reconnecting: incompatible protocol or a different Host.
    Incompatible { reason: String },
    /// The client stopped reconnecting: the Host refused this device's credentials.
    Unauthorized { reason: String },
}

/// Single-consumer queue. Bounded: `Changed` coalesces and the oldest events are
/// dropped past capacity, so a consumer that never reads cannot grow memory.
pub(crate) struct EventQueue {
    state: Mutex<QueueState>,
    notify: Notify,
    capacity: usize,
}

struct QueueState {
    events: VecDeque<ClientEvent>,
    closed: bool,
}

impl EventQueue {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            state: Mutex::new(QueueState {
                events: VecDeque::new(),
                closed: false,
            }),
            notify: Notify::new(),
            capacity: capacity.max(1),
        }
    }

    pub(crate) fn push(&self, event: ClientEvent) {
        {
            let mut state = self.state.lock().unwrap();
            if state.closed {
                return;
            }
            match (state.events.back_mut(), event) {
                (Some(ClientEvent::Changed(queued)), ClientEvent::Changed(keys)) => {
                    for key in keys {
                        if !queued.contains(&key) {
                            queued.push(key);
                        }
                    }
                }
                (_, event) => state.events.push_back(event),
            }
            while state.events.len() > self.capacity {
                state.events.pop_front();
            }
        }
        self.notify.notify_one();
    }

    pub(crate) fn close(&self) {
        self.state.lock().unwrap().closed = true;
        self.notify.notify_one();
    }
}

/// Async stream of [`ClientEvent`]s; `recv` returns `None` once the client is closed.
pub struct EventStream {
    pub(crate) queue: Arc<EventQueue>,
}

impl EventStream {
    pub async fn recv(&mut self) -> Option<ClientEvent> {
        loop {
            if let Some(event) = self.try_recv() {
                return Some(event);
            }
            if self.queue.state.lock().unwrap().closed {
                return None;
            }
            // notify_one keeps a permit, so a push between the check and here is not lost.
            self.queue.notify.notified().await;
        }
    }

    pub fn try_recv(&mut self) -> Option<ClientEvent> {
        self.queue.state.lock().unwrap().events.pop_front()
    }
}
