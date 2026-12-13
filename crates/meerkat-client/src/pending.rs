//! Requests awaiting replies, keyed by request ID. A slot records whether its frame was
//! handed to the transport: that single bit decides NotSent versus OutcomeUnknown.

use std::collections::HashMap;

use meerkat_protocol::view::{ClientReply, Epoch};
use tokio::sync::oneshot;

use crate::{ClientError, NotSentReason, UnknownReason};

/// How an in-flight request ended when its connection dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Never written: safe to retry.
    NotSent,
    /// Written without a reply: it may have run. Look it up; never resend blindly.
    OutcomeUnknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingRequest {
    pub id: String,
    /// The operation changes Host state (`requires_epoch`).
    pub write: bool,
    pub outcome: Outcome,
}

pub(crate) type ReplySender = oneshot::Sender<Result<ClientReply, ClientError>>;

struct Slot {
    reply: ReplySender,
    epoch: Epoch,
    write: bool,
    /// Issued by the client itself (subscriptions, model reads), not by the caller.
    internal: bool,
    written: bool,
}

#[derive(Default)]
pub(crate) struct Pending {
    slots: HashMap<String, Slot>,
    delivered: HashMap<String, meerkat_connectivity::budget::MemoryPermit>,
}

impl Pending {
    pub(crate) fn len(&self) -> usize {
        self.slots.len()
    }

    pub(crate) fn contains(&self, id: &str) -> bool {
        self.slots.contains_key(id) || self.delivered.contains_key(id)
    }

    pub(crate) fn insert(
        &mut self,
        id: String,
        epoch: Epoch,
        write: bool,
        internal: bool,
        reply: ReplySender,
    ) {
        self.slots.insert(
            id,
            Slot {
                reply,
                epoch,
                write,
                internal,
                written: false,
            },
        );
    }

    /// Called by the writer right before writing. `false`: the request already ended
    /// (timeout, cancel) and must not be written.
    pub(crate) fn mark_written(&mut self, id: &str) -> bool {
        match self.slots.get_mut(id) {
            Some(slot) => {
                slot.written = true;
                true
            }
            None => false,
        }
    }

    pub(crate) fn complete_accounted(
        &mut self,
        id: &str,
        result: Result<ClientReply, ClientError>,
        permit: Option<meerkat_connectivity::budget::MemoryPermit>,
    ) {
        if let Some(slot) = self.slots.remove(id) {
            if let Some(permit) = permit {
                self.delivered.insert(id.into(), permit);
            }
            if slot.reply.send(result).is_err() {
                self.delivered.remove(id);
            }
        }
    }
    pub(crate) fn consumed(&mut self, id: &str) {
        self.delivered.remove(id);
    }

    /// Removes a timed-out or cancelled request and classifies it.
    pub(crate) fn expire(&mut self, id: &str, reason: UnknownReason) -> Option<ClientError> {
        self.delivered.remove(id);
        let slot = self.slots.remove(id)?;
        Some(classify(id, &slot, reason, NotSentReason::Timeout))
    }

    /// Fails every request of a dropped connection; returns the caller-visible ones.
    pub(crate) fn fail_all(
        &mut self,
        reason: UnknownReason,
        not_sent: NotSentReason,
    ) -> Vec<PendingRequest> {
        let mut listed = Vec::new();
        for (id, slot) in self.slots.drain() {
            let error = classify(&id, &slot, reason, not_sent.clone());
            if !slot.internal {
                listed.push(PendingRequest {
                    id,
                    write: slot.write,
                    outcome: if slot.written {
                        Outcome::OutcomeUnknown
                    } else {
                        Outcome::NotSent
                    },
                });
            }
            let _ = slot.reply.send(Err(error));
        }
        listed.sort_by(|a, b| a.id.cmp(&b.id));
        listed
    }
}

fn classify(id: &str, slot: &Slot, reason: UnknownReason, not_sent: NotSentReason) -> ClientError {
    if slot.written {
        ClientError::OutcomeUnknown {
            request_id: id.to_owned(),
            epoch: slot.epoch.clone(),
            reason,
        }
    } else {
        ClientError::not_sent(not_sent)
    }
}
