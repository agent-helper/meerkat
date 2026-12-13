//! The Host's own OS service registration (start at login), read and changed over the
//! protocol. The registration lives in the service manager, which this crate does not know:
//! the executable that embeds the Host injects a [`ServiceControl`]
//! ([`HostOptions::service`](crate::host::HostOptions::service)), and only a Host run under
//! the service manager has one.
//!
//! The calls run `launchctl`, `systemctl` or `schtasks` and block, so each runs on a thread
//! of its own and answers the request from there; the Host's thread is never held. One call
//! is out at a time (a second is refused `service_busy`, which a client retries).

use super::{ConnectionId, Responder, failure};
use crate::host_core::HostCore;
use meerkat_protocol::view::{
    ClientOperation, ClientReply, ClientReplyPayload, Epoch, ServiceOperation,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Releases the single slot once the call is over, however it ends.
struct Slot(Arc<AtomicBool>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl HostCore {
    /// Answers `operation` (request `id` of `connection`) through `reply`: at once when it
    /// is refused, otherwise from the thread that made the call.
    pub(super) fn service_operation(
        &mut self,
        connection: ConnectionId,
        epoch: Option<Epoch>,
        id: String,
        operation: ServiceOperation,
        reply: Responder,
        mut allowance: super::reply_budget::ReplyAllowance,
    ) {
        let refused = self
            .admitted(
                connection,
                epoch.as_ref(),
                &ClientOperation::Service(operation),
            )
            .err()
            .or_else(|| {
                self.service.is_none().then(|| {
                    failure(
                        "not_supervised",
                        "The Host runs in the foreground: it has no service registration",
                    )
                })
            })
            .or_else(|| {
                self.service_busy
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_err()
                    .then(|| failure("service_busy", "Another service change is running"))
            });
        if let Some(payload) = refused {
            let _ = reply.send(self.reply(id, payload));
            return;
        }
        let Some(service) = self.service.clone() else {
            return;
        };
        let slot = Slot(self.service_busy.clone());
        let identity = self.identity();
        let spawned = std::thread::Builder::new()
            .name("host-service".into())
            .spawn(move || {
                let _slot = slot;
                let result = match operation {
                    ServiceOperation::ReadAutoStart => service.auto_start(),
                    ServiceOperation::SetAutoStart(enabled) => service.set_auto_start(enabled),
                };
                let payload = match result {
                    Ok(enabled) => ClientReplyPayload::AutoStart(enabled),
                    Err(error) => match allowance.text(&error) {
                        Ok(()) => failure("service_failed", &error),
                        Err(refused) => refused,
                    },
                };
                // A caller gone meanwhile wants no answer.
                let _ = reply.send(ClientReply {
                    id,
                    identity,
                    host_now_ms: None,
                    payload,
                });
            });
        if let Err(error) = spawned {
            // The closure, and the reply and slot in it, are dropped: the slot is free
            // again and the caller sees its channel close, as when the Host stops.
            log::error!("Could not start the service call: {error}");
        }
    }
}
