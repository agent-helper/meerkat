//! Shared authenticated phone business handlers and event-driven update coalescing.
use super::{
    catalog::{Catalog, ReadRequest},
    control::Handler,
    protocol::{self, ErrorCode, HostMessage, pb},
    updates,
};
use crate::application::reply_budget::ReplyAllowance;
use meerkat_connectivity::budget::MemoryPermit;
use meerkat_protocol::view::SessionSourceFilter;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;

#[derive(Clone)]
pub struct MobileServices {
    pub catalog: Catalog,
    pub control: Option<Handler>,
    pub host_name: Arc<str>,
    /// Endpoint hints shared with both authenticated remote service profiles.
    pub relay_qad: Option<pb::RelayQadConfig>,
    pub managed_connection: Option<pb::ManagedConnection>,
}
#[derive(Default)]
struct PendingSubscriptions {
    generation: u64,
    ids: HashMap<String, u64>,
}
struct SubscribeTicket {
    id: String,
    generation: u64,
    pending: Arc<Mutex<PendingSubscriptions>>,
}
impl SubscribeTicket {
    fn current(&self) -> bool {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ids
            .get(&self.id)
            == Some(&self.generation)
    }
    fn install(
        &self,
        updates: &Mutex<updates::Subscriptions>,
        scope: updates::Scope,
        filter: SessionSourceFilter,
    ) -> Result<(), &'static str> {
        // The reader cancels under this same lock. A late lookup cannot restore an
        // unsubscribed ID or remove a newer setup that reused the UUID.
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if pending.ids.get(&self.id) != Some(&self.generation) {
            return Ok(());
        }
        pending.ids.remove(&self.id);
        updates
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert_filtered(self.id.clone(), scope, filter)
    }
}
impl Drop for SubscribeTicket {
    fn drop(&mut self) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if pending.ids.get(&self.id) == Some(&self.generation) {
            pending.ids.remove(&self.id);
        }
    }
}
pub(crate) struct PreparedRequest {
    request: Result<pb::Request, HostMessage>,
    subscription: Option<SubscribeTicket>,
}
pub struct MobileSession {
    services: MobileServices,
    pub(crate) updates: Arc<Mutex<updates::Subscriptions>>,
    changed: Arc<tokio::sync::Notify>,
    pending: Arc<Mutex<PendingSubscriptions>>,
    online: Mutex<Option<super::catalog::Online>>,
}
impl MobileSession {
    pub fn new(services: MobileServices) -> Self {
        Self {
            services,
            updates: Default::default(),
            changed: Default::default(),
            pending: Default::default(),
            online: Mutex::new(None),
        }
    }
    pub fn authenticated(&self) {
        self.online
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert_with(|| self.services.catalog.online());
    }
    pub fn notifications(
        &self,
        budget: Option<meerkat_connectivity::budget::ConnectionBudget>,
    ) -> Notifications {
        Notifications {
            budget,
            catalog: self.services.catalog.clone(),
            updates: self.updates.clone(),
            receiver: self.services.catalog.subscribe_updates(),
            flush_at: None,
            changed: self.changed.clone(),
        }
    }
    pub fn unsubscribe(&self, id: &str) {
        if !updates::valid_uuid(id) {
            return;
        }
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        pending.ids.remove(id);
        self.updates
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
        self.changed.notify_one();
    }
    /// Called by the sole reader before queuing the future, preserving wire order
    /// even when request work has not been polled or is waiting on another owner.
    pub(crate) fn prepare(&self, mut request: pb::Request, bounded_reply: bool) -> PreparedRequest {
        // A bounded final ID must not retain a larger decoder backing allocation
        // when the request lease moves to another owner.
        if request.id.len() <= 256 && request.id.capacity() > 256 {
            request.id = request.id.clone();
        }
        let mut subscription = None;
        if matches!(request.kind, Some(pb::request::Kind::UpdatesSubscribe(_))) {
            if !updates::valid_uuid(&request.id) {
                return PreparedRequest {
                    request: Err(invalid_subscription_id(request.id, bounded_reply)),
                    subscription: None,
                };
            }
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            if pending.ids.contains_key(&request.id) {
                return PreparedRequest {
                    request: Err(protocol::refused(request.id, "invalid_input")),
                    subscription: None,
                };
            }
            let Some(generation) = pending.generation.checked_add(1) else {
                return PreparedRequest {
                    request: Err(protocol::refused(request.id, "subscription_capacity")),
                    subscription: None,
                };
            };
            pending.generation = generation;
            pending.ids.insert(request.id.clone(), generation);
            subscription = Some(SubscribeTicket {
                id: request.id.clone(),
                generation,
                pending: self.pending.clone(),
            });
        }
        PreparedRequest {
            request: Ok(request),
            subscription,
        }
    }
    pub async fn handle(
        &self,
        device: String,
        request: pb::Request,
        permit: Option<MemoryPermit>,
    ) -> (HostMessage, Option<MemoryPermit>) {
        self.handle_prepared(device, self.prepare(request, permit.is_some()), permit)
            .await
    }
    pub(crate) async fn handle_prepared(
        &self,
        device: String,
        prepared: PreparedRequest,
        mut permit: Option<MemoryPermit>,
    ) -> (HostMessage, Option<MemoryPermit>) {
        // The network envelope keeps part of the original atomic exchange while a
        // detached owner still holds the larger request/reply construction share.
        let envelope = permit.as_mut().and_then(|p| p.split_control(2048));
        let message = match prepared.request {
            Ok(request) => {
                self.request(device, request, &mut permit, prepared.subscription)
                    .await
            }
            Err(refusal) => refusal,
        };
        (message, permit.or(envelope))
    }
    /// Waits for the catalog publish owed since the first phone came online, at most
    /// [`FRESH_WAIT`](crate::remote::catalog::FRESH_WAIT); then reads what there is.
    async fn wait_fresh(&self) {
        use crate::remote::catalog::FRESH_WAIT;
        if !self.services.catalog.fresh(FRESH_WAIT).await {
            log::warn!("The desktop did not publish the catalog within {FRESH_WAIT:?}");
        }
    }
    /// The ID the catalog lists the Host's own session `id` under, as the Host's control
    /// knows it now; `None` for a session not the Host's. `create` gives a new session an
    /// ID of the Host's until its Agent names it, and the catalog lists it from the next
    /// publish, under one ID at a time.
    async fn owned_id(
        &self,
        device: String,
        provider: &str,
        id: &str,
        lease: &mut Option<MemoryPermit>,
    ) -> Option<String> {
        let reply = self
            .services
            .control
            .as_ref()?
            .request_accounted(
                device,
                crate::remote::control::Request::Conversation {
                    provider: provider.into(),
                    session_id: id.into(),
                    since: None,
                },
                lease.take(),
            )
            .await;
        let (reply, returned) = reply;
        *lease = returned;
        let crate::remote::control::Reply::Control(pb::ControlReply {
            kind: Some(pb::control_reply::Kind::Conversation(snapshot)),
        }) = reply
        else {
            return None;
        };
        let session = snapshot.session?;
        (session.kind() == pb::SessionKind::Owned).then_some(session.session_id)
    }
    /// An authenticated phone's request, answered under its id. One this Host can't read
    /// (a newer kind, field or operation) is refused under that id, so the phone fails
    /// only that request.
    async fn request(
        &self,
        device: String,
        request: pb::Request,
        lease: &mut Option<MemoryPermit>,
        subscription: Option<SubscribeTicket>,
    ) -> HostMessage {
        use pb::request::Kind;
        let pb::Request { id, kind } = request;
        match kind {
            Some(Kind::UpdatesSubscribe(subscribe)) => {
                let Some(ticket) = subscription else {
                    return invalid_subscription_id(id, true);
                };
                self.subscribe(device, id, subscribe, lease, ticket).await
            }
            _ if !valid_id(&id) => protocol::connection_error(ErrorCode::Unsupported),
            Some(Kind::Control(request)) => {
                match crate::remote::control::Request::try_from(request) {
                    Ok(request) => self.control(device, id, request, lease).await,
                    Err(error) => protocol::refused(id, error),
                }
            }
            Some(Kind::Attention(request)) => {
                self.wait_fresh().await;
                let page = match self.services.catalog.attention_accounted(
                    SessionSourceFilter::from_wire(request.source_filter),
                    ReplyAllowance::from_permit(lease.as_ref()),
                ) {
                    Ok(page) => page,
                    Err(code) => return protocol::refused(id, code),
                };
                protocol::reply(id, pb::reply::Result::Attention(page))
            }
            Some(Kind::Catalog(mut request)) => {
                let filter = SessionSourceFilter::from_wire(request.source_filter.take());
                match ReadRequest::try_from(request) {
                    Ok(request) => self.catalog(id, request, filter, lease).await,
                    Err(error) => protocol::refused(id, error),
                }
            }
            None => protocol::refused(id, "unsupported"),
        }
    }

    async fn subscribe(
        &self,
        device: String,
        id: String,
        request: pb::UpdatesSubscribe,
        lease: &mut Option<MemoryPermit>,
        ticket: SubscribeTicket,
    ) -> HostMessage {
        use crate::remote::updates::Scope;
        // A conversation is looked up in the snapshot this phone is owed.
        self.wait_fresh().await;
        if !ticket.current() {
            return protocol::reply(id, updates::reply(Ok(())));
        }
        let filter = SessionSourceFilter::from_wire(match request.scope.as_ref() {
            Some(pb::updates_subscribe::Scope::Catalog(scope)) => scope.source_filter,
            Some(pb::updates_subscribe::Scope::Conversation(scope)) => scope.source_filter,
            None => None,
        });
        let result = match Scope::from_request(request) {
            Some(scope) => {
                if !scope.valid() {
                    Err("invalid_input")
                } else if !self.services.catalog.updates_available() {
                    Err("unsupported")
                } else {
                    let scope = match scope {
                        Scope::Conversation {
                            provider,
                            session_id,
                        } if !self.services.catalog.contains(&provider, &session_id) => self
                            .owned_id(device, &provider, &session_id, lease)
                            .await
                            .map(|session_id| Scope::Conversation {
                                provider,
                                session_id,
                            })
                            .ok_or("not_found"),
                        Scope::Conversation {
                            ref provider,
                            ref session_id,
                        } if filter != SessionSourceFilter::default()
                            && !self.services.catalog.includes_session(
                                if provider == "claude" {
                                    crate::runtime::Provider::Claude
                                } else if provider == "antigravity" {
                                    crate::runtime::Provider::Antigravity
                                } else {
                                    crate::runtime::Provider::Codex
                                },
                                session_id,
                                filter,
                            ) =>
                        {
                            Err("not_found")
                        }
                        scope => Ok(scope),
                    };
                    scope.and_then(|scope| ticket.install(&self.updates, scope, filter))
                }
            }
            None => Err("invalid_input"),
        };
        // The receiver and scope are installed before this single writer sends ACK.
        self.changed.notify_one();
        let result = crate::remote::updates::reply(result);
        protocol::reply(id, result)
    }

    async fn control(
        &self,
        device: String,
        id: String,
        request: crate::remote::control::Request,
        lease: &mut Option<MemoryPermit>,
    ) -> HostMessage {
        use crate::remote::control::Reply;
        let Some(handler) = &self.services.control else {
            return protocol::refused(id, "unsupported");
        };
        let (reply, returned) = handler
            .request_accounted(device, request, lease.take())
            .await;
        *lease = returned;
        match reply {
            Reply::Control(reply) => protocol::reply(id, pb::reply::Result::Control(reply)),
            Reply::Refused(code) => protocol::refused(id, &code),
        }
    }

    async fn catalog(
        &self,
        id: String,
        request: ReadRequest,
        filter: SessionSourceFilter,
        lease: &mut Option<MemoryPermit>,
    ) -> HostMessage {
        // Wait before taking a read slot: a stalled desktop must not hold them.
        self.wait_fresh().await;
        static READS: std::sync::OnceLock<std::sync::Arc<tokio::sync::Semaphore>> =
            std::sync::OnceLock::new();
        let slots = READS
            .get_or_init(|| std::sync::Arc::new(tokio::sync::Semaphore::new(2)))
            .clone();
        let Ok(slot) = slots.try_acquire_owned() else {
            return protocol::refused(id, "busy");
        };
        let catalog = self.services.catalog.clone();
        let held = lease.take();
        let result = match tokio::time::timeout(
            Duration::from_secs(6),
            tokio::task::spawn_blocking(move || {
                let _slot = slot;
                let result = catalog.read_filtered_accounted(
                    request,
                    filter,
                    ReplyAllowance::from_permit(held.as_ref()),
                );
                (result, held)
            }),
        )
        .await
        {
            Ok(Ok((result, returned))) => {
                *lease = returned;
                result
            }
            _ => Err("read_timeout"),
        };
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                log::debug!("Remote catalog reply: error={error}");
                return protocol::refused(id, error);
            }
        };
        {
            use pb::catalog_reply::Kind;
            let rows: &[pb::Session] = match &result.kind {
                Some(Kind::Sessions(page)) => &page.sessions,
                Some(Kind::ProjectSessions(page)) => &page.sessions,
                _ => &[],
            };
            let messages = match &result.kind {
                Some(Kind::Detail(page)) => page.messages.len(),
                _ => 0,
            };
            log::debug!(
                "Remote catalog reply: sessions={}, messages={messages}, empty_title={}, empty_cwd={}",
                rows.len(),
                rows.iter()
                    .filter(|row| row.title.trim().is_empty())
                    .count(),
                rows.iter().filter(|row| row.cwd.trim().is_empty()).count(),
            );
        }
        protocol::reply(id, pb::reply::Result::Catalog(result))
    }
}
fn invalid_subscription_id(id: String, bounded: bool) -> HostMessage {
    if !bounded || id.len() <= 256 {
        protocol::refused(id, "invalid_input")
    } else {
        // Never echo an oversized ID into a deferred/fallback reply envelope.
        protocol::host(pb::host_message::Kind::Error(pb::ConnectionError {
            code: "invalid_input".into(),
            identity: None,
        }))
    }
}
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 256
}
/// Coalesces MOBILE subscription updates. No timer runs without a dirty subscription.
pub struct NotificationBatch {
    pub messages: Vec<HostMessage>,
    _permit: Option<MemoryPermit>,
}
pub struct Notifications {
    budget: Option<meerkat_connectivity::budget::ConnectionBudget>,
    catalog: Catalog,
    updates: Arc<Mutex<updates::Subscriptions>>,
    receiver: tokio::sync::broadcast::Receiver<updates::Change>,
    flush_at: Option<Instant>,
    changed: Arc<tokio::sync::Notify>,
}
impl Notifications {
    pub async fn next(&mut self) -> Option<NotificationBatch> {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let subscribed = !self
                .updates
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty();
            tokio::select! {
                biased;
                () = &mut changed => {},
                () = async { tokio::time::sleep_until(self.flush_at.unwrap()).await }, if self.flush_at.is_some() => {
                    self.flush_at = None;
                    // At most 16 subscriptions with validated 36-byte UUID IDs. Reserve their entire
                    // outgoing payload batch before moving IDs or building protobuf DTOs.
                    let permit = match &self.budget { Some(b) => Some(b.acquire_control_batch(64 * 1024).await.ok()?), None => None };
                    let messages = self.updates.lock().unwrap_or_else(|e| e.into_inner()).take().into_iter().map(|id| protocol::host(pb::host_message::Kind::Updates(pb::Updates { id }))).collect();
                    return Some(NotificationBatch { messages, _permit: permit });
                }
                change = self.receiver.recv(), if subscribed => {
                    if !self.catalog.updates_available() { return None; }
                    let mut updates = self.updates.lock().unwrap_or_else(|e| e.into_inner());
                    match change {
                        Ok(updates::Change::Failed) | Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                        Ok(change) => updates.dirty(&change),
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => updates.dirty(&updates::Change::All),
                    }
                    if updates.pending() && self.flush_at.is_none() { self.flush_at = Some(Instant::now() + Duration::from_millis(75)); }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn outgoing_updates_reserve_before_projection_and_retain_batch_until_drop() {
        let catalog = Catalog::default();
        let session = MobileSession::new(MobileServices {
            catalog,
            control: None,
            host_name: Arc::from("test"),
            relay_qad: None,
            managed_connection: None,
        });
        let id = "00000000-0000-4000-8000-000000000001";
        session
            .updates
            .lock()
            .unwrap()
            .insert(id.into(), updates::Scope::Catalog)
            .unwrap();
        session.updates.lock().unwrap().dirty(&updates::Change::All);
        let budget = meerkat_connectivity::budget::ConnectionBudget::new(
            meerkat_connectivity::budget::GlobalControlBudget::isolated_for_test(),
            meerkat_protocol::connectivity::PeerCapabilities {
                max_frame_bytes: 128 * 1024 * 1024,
                max_bulk_streams: 0,
            },
        )
        .unwrap();
        let all = budget.acquire_decode_peak(128 * 1024 * 1024).await.unwrap();
        let mut notifications = session.notifications(Some(budget.clone()));
        notifications.flush_at = Some(Instant::now());
        let mut next = Box::pin(notifications.next());
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert!(futures_util::poll!(next.as_mut()).is_pending());
        assert!(
            session.updates.lock().unwrap().pending(),
            "dirty IDs must not be cloned before admission"
        );
        drop(all);
        let batch = next.await.unwrap();
        assert_eq!(batch.messages.len(), 1);
        assert!(
            matches!(batch.messages[0].kind.as_ref(), Some(pb::host_message::Kind::Updates(u)) if u.id == id)
        );
        assert_eq!(budget.snapshot().global_control_bytes, 64 * 1024);
        drop(batch);
        assert_eq!(budget.snapshot().global_control_bytes, 0);
    }
    #[tokio::test]
    async fn cancelled_subscription_completion_and_drop_do_not_remove_reused_id_ticket() {
        let session = MobileSession::new(MobileServices {
            catalog: Default::default(),
            control: None,
            host_name: Arc::from("test"),
            relay_qad: None,
            managed_connection: None,
        });
        let id = "00000000-0000-4000-8000-000000000007";
        let request = || pb::Request {
            id: id.into(),
            kind: Some(pb::request::Kind::UpdatesSubscribe(pb::UpdatesSubscribe {
                scope: Some(pb::updates_subscribe::Scope::Catalog(pb::CatalogScope {
                    source_filter: None,
                })),
            })),
        };
        let old = session.prepare(request(), true);
        session.unsubscribe(id);
        let new = session.prepare(request(), true);
        old.subscription
            .as_ref()
            .unwrap()
            .install(
                &session.updates,
                updates::Scope::Catalog,
                Default::default(),
            )
            .unwrap();
        assert!(session.updates.lock().unwrap().is_empty());
        drop(old);
        assert!(
            new.subscription.as_ref().unwrap().current(),
            "old ticket drop removed the later generation"
        );
        let (reply, _) = session.handle_prepared("device".into(), new, None).await;
        assert!(matches!(
            reply.kind,
            Some(pb::host_message::Kind::Reply(pb::Reply {
                result: Some(pb::reply::Result::UpdatesSubscribe(_)),
                ..
            }))
        ));
        assert!(!session.updates.lock().unwrap().is_empty());
    }
}
