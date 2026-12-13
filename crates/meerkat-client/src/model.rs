//! Read model: cached replies for watched resources, kept current from bounded
//! invalidation deltas. Deltas carry no content: a contiguous delta re-reads just the
//! listed resources; a revision gap re-reads the whole subscription; an invalidation or
//! reconnect re-subscribes before re-reading (subscribe first, then read, so no change
//! between the two is missed).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use meerkat_protocol::view::{
    ClientOperation, ClientReply, ClientReplyPayload, HistoryQuery, HostIdentity,
    MAX_SUBSCRIPTION_RESOURCES, MAX_SUBSCRIPTIONS_PER_CONNECTION, ObservationOperation,
    OperationFailure, ResourceChanges, ResourceKey, SessionSourceFilter,
};

use crate::ClientError;

/// A subscription made by [`crate::Client::watch`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct WatchId(pub(crate) String);

impl WatchId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Last successful read of a watched resource.
#[derive(Clone, Debug)]
pub struct CachedResource {
    pub payload: Arc<ClientReplyPayload>,
    /// Host run the payload was read from: bind writes derived from it to this epoch.
    pub identity: HostIdentity,
    /// Possibly out of date with no re-read on the way: disconnected, the subscription
    /// dropped, or the last re-read failed. A change being read again is not stale.
    pub stale: bool,
    /// The Host refused the last re-read; `payload` is the earlier value.
    pub error: Option<OperationFailure>,
}

struct Entry {
    read: ClientOperation,
    refs: usize,
    payload: Option<Arc<ClientReplyPayload>>,
    identity: Option<HostIdentity>,
    stale: bool,
    error: Option<OperationFailure>,
}

pub(crate) enum RegistrationStatus {
    Current,
    Superseded,
    Removed,
}

#[derive(Clone, Copy)]
pub(crate) struct ReadGeneration {
    source_filter: u64,
    history: Option<u64>,
}

pub(crate) struct Registration {
    pub id: String,
    pub keys: Vec<ResourceKey>,
    pub source_filter: SessionSourceFilter,
}

fn read_source_filter(read: &ClientOperation) -> Option<&SessionSourceFilter> {
    match read {
        ClientOperation::ReadSnapshot { source_filter, .. }
        | ClientOperation::ReadHistorySnapshot { source_filter, .. }
        | ClientOperation::Observe(ObservationOperation::ReadAttention { source_filter, .. }) => {
            Some(source_filter)
        }
        _ => None,
    }
}

fn read_source_filter_mut(read: &mut ClientOperation) -> Option<&mut SessionSourceFilter> {
    match read {
        ClientOperation::ReadSnapshot { source_filter, .. }
        | ClientOperation::ReadHistorySnapshot { source_filter, .. }
        | ClientOperation::Observe(ObservationOperation::ReadAttention { source_filter, .. }) => {
            Some(source_filter)
        }
        _ => None,
    }
}

/// The Host matches retained addresses against both the session address and its native ID.
fn covers_retained_sessions(
    previous: &HistoryQuery,
    desired: &HistoryQuery,
    payload: &ClientReplyPayload,
) -> bool {
    let ClientReplyPayload::Snapshot(snapshot) = payload else {
        return false;
    };
    if previous.include_sessions == desired.include_sessions {
        return true;
    }
    let mut missing: HashSet<_> = desired
        .include_sessions
        .iter()
        .map(|address| (address.provider, address.session_id.as_str()))
        .collect();
    for address in &previous.include_sessions {
        missing.remove(&(address.provider, address.session_id.as_str()));
    }
    for summary in &snapshot.sessions {
        if missing.is_empty() {
            break;
        }
        missing.remove(&(
            summary.address.provider,
            summary.address.session_id.as_str(),
        ));
        if let Some(native) = &summary.native_id {
            missing.remove(&(summary.address.provider, native.as_str()));
        }
    }
    missing.is_empty()
}

struct Subscription {
    keys: Vec<ResourceKey>,
    /// Last publication revision applied; `None` while (re)subscribing.
    revision: Option<u64>,
    /// Highest `to_revision` seen while subscribing.
    early: Option<u64>,
    needs_subscribe: bool,
    subscribing: bool,
}

#[derive(Default)]
pub(crate) struct Model {
    entries: HashMap<ResourceKey, Entry>,
    subscriptions: HashMap<String, Subscription>,
    dirty: HashSet<ResourceKey>,
    source_filter: Option<SessionSourceFilter>,
    filter_generation: u64,
    history_query: Option<HistoryQuery>,
    history_generation: u64,
}

impl Model {
    pub(crate) fn add_watch(
        &mut self,
        id: &str,
        resources: &[(ResourceKey, ClientOperation)],
    ) -> Result<Registration, String> {
        if resources.is_empty() || resources.len() > MAX_SUBSCRIPTION_RESOURCES {
            return Err(format!(
                "a watch needs 1..={MAX_SUBSCRIPTION_RESOURCES} resources"
            ));
        }
        if self.subscriptions.len() >= MAX_SUBSCRIPTIONS_PER_CONNECTION {
            return Err(format!(
                "at most {MAX_SUBSCRIPTIONS_PER_CONNECTION} watches per connection"
            ));
        }
        let unique: HashSet<_> = resources.iter().map(|(key, _)| key).collect();
        if unique.len() != resources.len() {
            return Err("duplicate resource in watch".into());
        }
        if let Some((_, read)) = resources.iter().find(|(_, read)| read.requires_epoch()) {
            return Err(format!("watch read must not modify the Host: {read:?}"));
        }
        for (key, read) in resources {
            let entry = self.entries.entry(key.clone()).or_insert_with(|| Entry {
                read: read.clone(),
                refs: 0,
                payload: None,
                identity: None,
                stale: true,
                error: None,
            });
            entry.refs += 1;
        }
        self.subscriptions.insert(
            id.to_owned(),
            Subscription {
                keys: resources.iter().map(|(key, _)| key.clone()).collect(),
                revision: None,
                early: None,
                needs_subscribe: false,
                subscribing: false,
            },
        );
        Ok(self.begin_subscribe(id))
    }

    pub(crate) fn remove_watch(&mut self, id: &str) -> bool {
        let Some(subscription) = self.subscriptions.remove(id) else {
            return false;
        };
        for key in subscription.keys {
            if let Some(entry) = self.entries.get_mut(&key) {
                entry.refs -= 1;
                if entry.refs == 0 {
                    self.entries.remove(&key);
                    self.dirty.remove(&key);
                }
            }
        }
        true
    }

    /// Due for a re-read. Not stale: while a session runs, changes arrive faster than
    /// re-reads return, and the cache would read as unreadable most of the time.
    fn mark_dirty(&mut self, key: &ResourceKey) {
        if self.entries.contains_key(key) {
            self.dirty.insert(key.clone());
        }
    }

    /// Finishes the registration before a replacement of the same ID may be sent.
    pub(crate) fn subscription_finished(
        &mut self,
        id: &str,
        revision: Option<u64>,
    ) -> RegistrationStatus {
        let Some(subscription) = self.subscriptions.get_mut(id) else {
            return RegistrationStatus::Removed;
        };
        subscription.subscribing = false;
        if subscription.needs_subscribe {
            return RegistrationStatus::Superseded;
        }
        let Some(revision) = revision else {
            return RegistrationStatus::Current;
        };
        subscription.revision = Some(subscription.early.take().unwrap_or(0).max(revision));
        let keys = subscription.keys.clone();
        for key in &keys {
            self.mark_dirty(key);
        }
        RegistrationStatus::Current
    }

    /// Returns whether reads became due.
    pub(crate) fn apply_changes(&mut self, changes: ResourceChanges) -> bool {
        let Some(subscription) = self.subscriptions.get_mut(&changes.subscription_id) else {
            return false;
        };
        let keys: Vec<ResourceKey> = match subscription.revision {
            None => {
                // Still subscribing: all keys are read once Ready arrives anyway.
                subscription.early = Some(subscription.early.unwrap_or(0).max(changes.to_revision));
                return false;
            }
            Some(current) if changes.to_revision <= current => return false,
            Some(current) if changes.from_revision == current => {
                subscription.revision = Some(changes.to_revision);
                changes
                    .changes
                    .into_iter()
                    .map(|change| change.key)
                    .filter(|key| subscription.keys.contains(key))
                    .collect()
            }
            Some(_) => {
                // Missed publications: nothing tells which resources changed.
                subscription.revision = Some(changes.to_revision);
                subscription.keys.clone()
            }
        };
        for key in &keys {
            self.mark_dirty(key);
        }
        !keys.is_empty()
    }

    /// The Host dropped the subscription (backpressure, role change, ...).
    pub(crate) fn invalidate(&mut self, id: &str) -> bool {
        let Some(subscription) = self.subscriptions.get_mut(id) else {
            return false;
        };
        subscription.revision = None;
        subscription.early = None;
        subscription.needs_subscribe = true;
        let keys = subscription.keys.clone();
        for key in keys {
            if let Some(entry) = self.entries.get_mut(&key) {
                entry.stale = true;
            }
        }
        true
    }

    /// Connection lost: everything is stale; every subscription is restored on reconnect.
    pub(crate) fn disconnected(&mut self) {
        for subscription in self.subscriptions.values_mut() {
            subscription.revision = None;
            subscription.early = None;
            subscription.needs_subscribe = true;
        }
        for entry in self.entries.values_mut() {
            entry.stale = true;
        }
        self.dirty.clear();
    }

    pub(crate) fn set_session_source_filter(&mut self, filter: SessionSourceFilter) -> bool {
        if self.source_filter == Some(filter) {
            return false;
        }
        self.source_filter = Some(filter);
        self.filter_generation += 1;
        for entry in self.entries.values_mut() {
            if read_source_filter(&entry.read).is_some() {
                entry.payload = None;
                entry.identity = None;
                entry.stale = true;
                entry.error = None;
            }
        }
        for subscription in self.subscriptions.values_mut() {
            if subscription.keys.iter().any(|key| {
                self.entries
                    .get(key)
                    .is_some_and(|entry| read_source_filter(&entry.read).is_some())
            }) {
                subscription.revision = None;
                subscription.early = None;
                subscription.needs_subscribe = true;
            }
        }
        true
    }

    pub(crate) fn set_history_query(&mut self, query: HistoryQuery) -> bool {
        if self.history_query.as_ref() == Some(&query) {
            return false;
        }
        let needs_read = self.entries.values().any(|entry| {
            let ClientOperation::ReadHistorySnapshot { query: initial, .. } = &entry.read else {
                return false;
            };
            let previous = self.history_query.as_ref().unwrap_or(initial);
            entry.stale
                || !previous.same_listing(&query)
                || !entry
                    .payload
                    .as_deref()
                    .is_some_and(|payload| covers_retained_sessions(previous, &query, payload))
        });
        self.history_query = Some(query);
        if needs_read {
            self.history_generation += 1;
            for (key, entry) in &self.entries {
                if matches!(entry.read, ClientOperation::ReadHistorySnapshot { .. }) {
                    self.dirty.insert(key.clone());
                }
            }
        }
        needs_read
    }

    /// A Host publication may already have been in flight when a cached tab was opened.
    /// Only retry if its completed snapshot would actually lose a newly retained summary.
    pub(crate) fn retry_history_read(
        &mut self,
        key: &ResourceKey,
        read: &ClientOperation,
        generation: Option<ReadGeneration>,
        result: &Result<ClientReply, ClientError>,
    ) -> bool {
        if let ClientOperation::ReadHistorySnapshot { query, .. } = read
            && let Some(current) = &self.history_query
            && query.include_sessions != current.include_sessions
            && self.read_is_current(generation)
            && let Ok(reply) = result
            && !covers_retained_sessions(query, current, &reply.payload)
        {
            self.mark_dirty(key);
            return true;
        }
        false
    }

    fn begin_subscribe(&mut self, id: &str) -> Registration {
        let subscription = self.subscriptions.get_mut(id).expect("registered watch");
        subscription.needs_subscribe = false;
        subscription.subscribing = true;
        let source_filter = subscription
            .keys
            .iter()
            .find_map(|key| read_source_filter(&self.entries.get(key)?.read))
            .map(|filter| self.source_filter.unwrap_or(*filter))
            .unwrap_or_default();
        Registration {
            id: id.to_owned(),
            keys: subscription.keys.clone(),
            source_filter,
        }
    }

    pub(crate) fn take_resubscribes(&mut self) -> Vec<Registration> {
        let due: Vec<_> = self
            .subscriptions
            .iter()
            .filter(|(_, subscription)| subscription.needs_subscribe && !subscription.subscribing)
            .map(|(id, _)| id.clone())
            .collect();
        due.into_iter()
            .map(|id| self.begin_subscribe(&id))
            .collect()
    }

    /// Dirty resources of live subscriptions, with the reads that refresh them.
    pub(crate) fn take_reads(
        &mut self,
    ) -> Vec<(ResourceKey, ClientOperation, Option<ReadGeneration>)> {
        let live: HashSet<&ResourceKey> = self
            .subscriptions
            .values()
            .filter(|subscription| subscription.revision.is_some())
            .flat_map(|subscription| subscription.keys.iter())
            .collect();
        let due: Vec<ResourceKey> = self
            .dirty
            .iter()
            .filter(|key| live.contains(key))
            .cloned()
            .collect();
        due.into_iter()
            .filter_map(|key| {
                self.dirty.remove(&key);
                let mut read = self.entries.get(&key)?.read.clone();
                let history_generation = match &mut read {
                    ClientOperation::ReadHistorySnapshot { query, .. } => {
                        if let Some(current) = &self.history_query {
                            query.clone_from(current);
                        }
                        Some(self.history_generation)
                    }
                    _ => None,
                };
                let generation = read_source_filter_mut(&mut read).map(|filter| {
                    if let Some(current) = self.source_filter {
                        *filter = current;
                    }
                    ReadGeneration {
                        source_filter: self.filter_generation,
                        history: history_generation,
                    }
                });
                Some((key, read, generation))
            })
            .collect()
    }

    /// A continued read must still match the current query and source filter.
    pub(crate) fn read_is_current(&self, generation: Option<ReadGeneration>) -> bool {
        generation.is_none_or(|generation| {
            generation.source_filter == self.filter_generation
                && generation
                    .history
                    .is_none_or(|history| history == self.history_generation)
        })
    }

    /// Returns whether the cached value or its error changed.
    pub(crate) fn store(
        &mut self,
        key: &ResourceKey,
        generation: Option<ReadGeneration>,
        result: Result<ClientReply, ClientError>,
    ) -> bool {
        if !self.read_is_current(generation) {
            return false;
        }
        let Some(entry) = self.entries.get_mut(key) else {
            return false;
        };
        match result {
            Ok(reply) => {
                entry.payload = Some(Arc::new(reply.payload));
                entry.identity = Some(reply.identity);
                entry.error = None;
                // A change since is already due for a re-read.
                entry.stale = false;
                true
            }
            Err(ClientError::Failed { failure, .. }) => {
                entry.error = Some(failure);
                entry.stale = true;
                true
            }
            // Transport trouble: stays stale until the next change or reconnect.
            Err(_) => {
                entry.stale = true;
                false
            }
        }
    }

    pub(crate) fn cached(&self, key: &ResourceKey, connected: bool) -> Option<CachedResource> {
        let entry = self.entries.get(key)?;
        Some(CachedResource {
            payload: entry.payload.clone()?,
            identity: entry.identity.clone()?,
            stale: entry.stale || !connected,
            error: entry.error.clone(),
        })
    }
}
