//! Bounded invalidations. A lagged receiver must conservatively refresh every scope.
pub mod history;
use meerkat_protocol::view::{SessionSource, SessionSourceFilter};
use std::collections::{HashMap, HashSet};
use tokio::sync::broadcast;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    Catalog,
    Conversation {
        provider: String,
        session_id: String,
    },
}
impl Scope {
    pub fn valid(&self) -> bool {
        match self {
            Self::Catalog => true,
            Self::Conversation {
                provider,
                session_id,
            } => {
                matches!(provider.as_str(), "claude" | "codex" | "antigravity")
                    && !session_id.is_empty()
                    && session_id.len() <= 256
                    && !session_id.chars().any(char::is_control)
            }
        }
    }
}
impl Scope {
    /// The scope an `updates_subscribe` names; `None` when it names none (or one this
    /// Host does not know).
    pub fn from_request(request: super::protocol::pb::UpdatesSubscribe) -> Option<Self> {
        use super::protocol::pb::updates_subscribe::Scope as Wire;
        match request.scope? {
            Wire::Catalog(_) => Some(Self::Catalog),
            // One this Host doesn't know names none: the scope is then invalid.
            Wire::Conversation(conversation) => Some(Self::Conversation {
                provider: super::control::provider_name(conversation.provider).unwrap_or_default(),
                session_id: conversation.session_id,
            }),
        }
    }
}
/// The reply to `updates_subscribe`: the version its notifications follow, or why not.
pub fn reply(result: Result<(), &'static str>) -> super::protocol::pb::reply::Result {
    use super::protocol::pb;
    match result {
        Ok(()) => pb::reply::Result::UpdatesSubscribe(pb::SubscribeResult { updates_version: 1 }),
        Err(error) => pb::reply::Result::Error(error.into()),
    }
}
#[derive(Clone, Debug)]
pub enum Change {
    Scope(Scope),
    CatalogSources(HashSet<SessionSource>),
    ConversationSource { scope: Scope, source: SessionSource },
    All,
    Failed,
}
#[derive(Clone, Debug)]
pub struct Hub(broadcast::Sender<Change>);
impl Default for Hub {
    fn default() -> Self {
        Self(broadcast::channel(128).0)
    }
}
impl Hub {
    pub fn subscribe(&self) -> broadcast::Receiver<Change> {
        self.0.subscribe()
    }
    pub fn send(&self, change: Change) {
        let _ = self.0.send(change);
    }
}
#[derive(Default)]
pub struct Subscriptions(HashMap<String, (Scope, SessionSourceFilter, bool)>);
impl Subscriptions {
    pub fn insert(&mut self, id: String, scope: Scope) -> Result<(), &'static str> {
        self.insert_filtered(id, scope, SessionSourceFilter::default())
    }
    pub fn insert_filtered(
        &mut self,
        id: String,
        scope: Scope,
        filter: SessionSourceFilter,
    ) -> Result<(), &'static str> {
        if !valid_uuid(&id) || !scope.valid() || self.0.contains_key(&id) {
            return Err("invalid_input");
        }
        if self.0.len() >= 16 {
            return Err("subscription_capacity");
        }
        self.0.insert(id, (scope, filter, false));
        Ok(())
    }
    pub fn remove(&mut self, id: &str) {
        self.0.remove(id);
    }
    pub fn dirty(&mut self, change: &Change) {
        for (scope, filter, dirty) in self.0.values_mut() {
            *dirty |= match change {
                Change::All => true,
                Change::Scope(changed) => changed == scope,
                Change::CatalogSources(sources) => {
                    *scope == Scope::Catalog
                        && sources.iter().any(|source| filter.includes(*source))
                }
                Change::ConversationSource {
                    scope: changed,
                    source,
                } => changed == scope && filter.includes(*source),
                Change::Failed => false,
            };
        }
    }
    pub fn pending(&self) -> bool {
        self.0.values().any(|(_, _, dirty)| *dirty)
    }
    pub fn take(&mut self) -> Vec<String> {
        self.0
            .iter_mut()
            .filter_map(|(id, (_, _, dirty))| std::mem::take(dirty).then(|| id.clone()))
            .collect()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}
pub(crate) fn valid_uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn id(n: usize) -> String {
        format!("00000000-0000-4000-8000-{n:012x}")
    }
    #[test]
    fn scopes_come_from_the_request() {
        use crate::remote::protocol::pb;
        use pb::updates_subscribe::Scope as Wire;
        let scope = |scope| Scope::from_request(pb::UpdatesSubscribe { scope });
        assert_eq!(
            scope(Some(Wire::Catalog(pb::CatalogScope {
                source_filter: None,
            }))),
            Some(Scope::Catalog)
        );
        assert_eq!(
            scope(Some(Wire::Conversation(pb::ConversationScope {
                source_filter: None,
                provider: pb::Provider::Codex as i32,
                session_id: "s".into(),
            }))),
            Some(Scope::Conversation {
                provider: "codex".into(),
                session_id: "s".into(),
            })
        );
        let unknown = scope(Some(Wire::Conversation(pb::ConversationScope {
            source_filter: None,
            provider: 99,
            session_id: "s".into(),
        })));
        assert!(!unknown.unwrap().valid());
        assert_eq!(scope(None), None);
        assert_eq!(
            reply(Ok(())),
            pb::reply::Result::UpdatesSubscribe(pb::SubscribeResult { updates_version: 1 })
        );
        assert_eq!(
            reply(Err("not_found")),
            pb::reply::Result::Error("not_found".into())
        );
    }
    #[test]
    fn independent_scopes_capacity_and_cancel() {
        let mut subs = Subscriptions::default();
        assert_eq!(subs.insert("".into(), Scope::Catalog), Err("invalid_input"));
        assert_eq!(
            subs.insert(
                id(0),
                Scope::Conversation {
                    provider: "unknown".into(),
                    session_id: "x".into()
                }
            ),
            Err("invalid_input")
        );
        for n in 0..16 {
            subs.insert(id(n), Scope::Catalog).unwrap();
        }
        assert_eq!(
            subs.insert(id(16), Scope::Catalog),
            Err("subscription_capacity")
        );
        assert_eq!(subs.insert(id(0), Scope::Catalog), Err("invalid_input"));
        subs.remove(&id(0));
        subs.dirty(&Change::Scope(Scope::Catalog));
        for _ in 0..10000 {
            subs.dirty(&Change::Scope(Scope::Catalog));
        }
        assert_eq!(subs.take().len(), 15);
        assert!(!subs.pending());
        subs.dirty(&Change::All);
        assert_eq!(subs.take().len(), 15);
    }
    #[tokio::test]
    async fn overflow_is_explicit_and_latest_commit_remains_available() {
        let hub = Hub::default();
        let mut receiver = hub.subscribe();
        for _ in 0..10000 {
            hub.send(Change::All);
        }
        assert!(matches!(
            receiver.recv().await,
            Err(broadcast::error::RecvError::Lagged(_))
        ));
        assert!(matches!(receiver.recv().await, Ok(Change::All)));
    }
}
