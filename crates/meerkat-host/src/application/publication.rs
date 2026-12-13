//! Subscription deltas. Each subscription keeps the revision of every resource it names as
//! of the last publication; after a Host batch the resources whose revision moved are
//! published as one bounded change set per subscription. Change sets carry keys, never
//! content: the client re-reads what they name.
//!
//! Every resource has a revision of its own: a fingerprint of what its read shows (or a
//! counter the Host keeps), so only a batch that changed what a client would read tells it.
//! A read, or the answer of a read done off the Host's thread, changes nothing it shows and
//! tells nothing: a client that re-reads on every change comes to rest. What only the disk
//! changes (a session's folder, a native lock) is read anew with each read, and told with
//! the next change of its resource; a transcript another process writes is watched while
//! subscribed to (see `transcripts`), and told as it changes.
//!
//! Change sets follow a Host-wide publication sequence: every one gets the next as
//! `to_revision` and names the subscription's previous one as `from_revision`, so a client
//! sees a gap whenever one went missing.

use super::ConnectionId;
use super::sessions::{fingerprint, shown_fingerprint};
use crate::host_core::HostCore;
use crate::session_list::Row;
use meerkat_protocol::v1 as pb;
use meerkat_protocol::view::{
    ClientReplyPayload, GlobalResource, MAX_CHANGESET_BYTES, MAX_SUBSCRIPTION_RESOURCES,
    ResourceChange, ResourceChanges, ResourceKey, SessionAddress, SessionResource,
    SessionSourceFilter,
};
use prost::Message as _;
use std::collections::HashMap;

#[derive(Debug, Default)]
pub(crate) struct Publications {
    /// The last publication revision handed out; Host-wide, never reused within a run.
    revision: u64,
    subscriptions: HashMap<(ConnectionId, String), Published>,
}

#[derive(Debug)]
struct Published {
    /// The last revision this subscription was told (or subscribed at).
    cursor: u64,
    source_filter: SessionSourceFilter,
    /// Each resource's revision when last told.
    seen: Vec<(ResourceKey, u64)>,
}

impl Publications {
    fn next(&mut self) -> u64 {
        self.revision += 1;
        self.revision
    }
}

/// What the revisions of one batch share, built once for all its subscriptions.
#[derive(Default)]
struct Memo {
    rows: Option<Vec<Row>>,
    roots: HashMap<SessionSourceFilter, u64>,
}

impl HostCore {
    /// Registers (or replaces) a subscription's baseline: changes after this are told.
    /// Returns the revision its first change set starts from.
    pub(crate) fn publication_subscribed(
        &mut self,
        connection: ConnectionId,
        id: &str,
        keys: &[ResourceKey],
        source_filter: SessionSourceFilter,
    ) -> u64 {
        let mut memo = Memo::default();
        let seen = keys
            .iter()
            .map(|key| {
                let revision = self.resource_revision(connection, key, source_filter, &mut memo);
                (key.clone(), revision)
            })
            .collect();
        let cursor = self.publications.next();
        self.publications.subscriptions.insert(
            (connection, id.to_owned()),
            Published {
                cursor,
                seen,
                source_filter,
            },
        );
        cursor
    }

    /// A resource's revision: what its read shows, as `connection` reads it.
    fn resource_revision(
        &self,
        connection: ConnectionId,
        key: &ResourceKey,
        filter: SessionSourceFilter,
        memo: &mut Memo,
    ) -> u64 {
        use GlobalResource as G;
        use meerkat_protocol::view::Provider;
        match key {
            ResourceKey::Global(G::Root) => *memo
                .roots
                .entry(filter)
                .or_insert_with(|| self.snapshot_revision(filter)),
            ResourceKey::Global(G::History) => self.history_revision(),
            // The page shows each notice whole; its revision for acknowledging is narrower.
            ResourceKey::Global(G::Attention) => {
                let sources = self.filtered_attention_sources(filter);
                shown_fingerprint(
                    &self
                        .attention
                        .notifications()
                        .iter()
                        .filter(|notice| {
                            sources
                                .as_ref()
                                .is_none_or(|sources| filter.includes(sources[&notice.id]))
                        })
                        .collect::<Vec<_>>(),
                )
            }
            // An import's outcomes are read from its job: its start and end are told with
            // the list it changes, which an import that adds nothing leaves as it was.
            ResourceKey::Global(G::Projects) => fingerprint((
                self.projects_revision(),
                shown_fingerprint(&self.desktop_projects()),
                &self.projects_error,
                self.import_job
                    .as_ref()
                    .map(|job| (&job.id, job.outcomes.is_some())),
            )),
            ResourceKey::Global(G::Worktrees) => self.worktrees_revision(),
            ResourceKey::Global(G::Runtimes) => fingerprint((
                self.runtime_revision(),
                self.runtime_requested,
                shown_fingerprint(&self.login_env),
            )),
            ResourceKey::Global(G::Integrations) => fingerprint(
                [Provider::Claude, Provider::Codex]
                    .map(|provider| self.integration_status(provider).revision),
            ),
            ResourceKey::Global(G::Remote) => self.remote_revisions.status,
            ResourceKey::Global(G::Devices) => self.remote_revisions.devices,
            ResourceKey::Pairing(_) => self.remote_revisions.pairing,
            ResourceKey::Session { session, resource } => {
                self.session_resource_revision(session, *resource, memo)
            }
            ResourceKey::AccountUsage(provider) => self
                .account_usage
                .revision(super::sessions::host_provider(*provider)),
            ResourceKey::Models(provider) => {
                let host = super::sessions::host_provider(*provider);
                fingerprint((
                    shown_fingerprint(&self.agent_chat.models(host)),
                    self.agent_chat.reading_models(host),
                ))
            }
            ResourceKey::DeferredFork(id) => {
                let scope = self
                    .clients
                    .get(connection)
                    .map(|c| c.context.principal.scope());
                scope
                    .and_then(|scope| self.deferred_fork(&scope, id))
                    .map_or(0, |index| self.intent(index).revision)
            }
        }
    }

    fn session_resource_revision(
        &self,
        session: &SessionAddress,
        resource: SessionResource,
        memo: &mut Memo,
    ) -> u64 {
        let index = self.conversation_index(session);
        match resource {
            SessionResource::Conversation => match index {
                Some(index) => self.conversation_revision(index),
                // A session the Host has not opened reads as its row says it stands: its
                // listing (which moves when its file does) and what runs it; and as its
                // transcript another process writes changed, while followed.
                None => {
                    let rows = memo.rows.get_or_insert_with(|| {
                        self.session_rows(std::time::SystemTime::UNIX_EPOCH)
                    });
                    let provider = super::sessions::host_provider(session.provider);
                    let row = rows.iter().find(|row| {
                        !matches!(row.kind, crate::session_list::RowKind::Owned(_))
                            && row.key.0 == provider
                            && row.key.1 == session.session_id
                    });
                    fingerprint((
                        shown_fingerprint(&row),
                        row.map(|row| {
                            self.external_control_states(row.key.0, &row.key.1, row.status)
                                .encode_to_vec()
                        }),
                        self.transcript_changes(session),
                    ))
                }
            },
            SessionResource::Queue => index.map_or(0, |index| self.queue_revision(index)),
            SessionResource::Configuration => match self.configuration(session.clone()) {
                Ok(configuration) => configuration.revision,
                Err(refused) => refusal(&refused),
            },
            SessionResource::Marks => match self.marks_key(session) {
                Some(key) => {
                    let marks = self.session_marks(session.clone(), &key);
                    fingerprint((marks.revision, shown_fingerprint(&marks.error)))
                }
                None => 0,
            },
            SessionResource::Inputs => index.map_or(0, |index| {
                shown_fingerprint(
                    &self
                        .remote_inputs
                        .iter()
                        .filter(|input| input.index == index)
                        .map(|input| (&input.id, input.status, &input.error))
                        .collect::<Vec<_>>(),
                )
            }),
            SessionResource::Worktree => match self.session_worktree(session.clone()) {
                ClientReplyPayload::SessionWorktree(worktree) => worktree.revision,
                refused => refusal(&refused),
            },
        }
    }

    /// The change sets due after a batch, by connection: of the resources whose revision
    /// moved since each subscription was last told.
    pub fn take_resource_changes(&mut self) -> Vec<(ConnectionId, ResourceChanges)> {
        // Subscriptions that went with their connection or were dropped are forgotten.
        let clients = &self.clients;
        self.publications
            .subscriptions
            .retain(|(connection, id), _| {
                clients
                    .get(*connection)
                    .is_some_and(|client| client.subscriptions.contains_key(id))
            });
        let mut due = Vec::new();
        let mut entries: Vec<_> = std::mem::take(&mut self.publications.subscriptions)
            .into_iter()
            .collect();
        // Stable order: tests and logs read the same sequence each run.
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let identity = self.identity();
        let mut memo = Memo::default();
        for ((connection, id), mut published) in entries {
            let mut changed = Vec::new();
            for (key, seen) in &mut published.seen {
                let now =
                    self.resource_revision(connection, key, published.source_filter, &mut memo);
                if now != *seen {
                    *seen = now;
                    changed.push((key.clone(), now));
                }
            }
            for chunk in chunks(changed) {
                let to = self.publications.next();
                due.push((
                    connection,
                    ResourceChanges {
                        identity: identity.clone(),
                        subscription_id: id.clone(),
                        from_revision: published.cursor,
                        to_revision: to,
                        changes: chunk
                            .into_iter()
                            .map(|(key, revision)| ResourceChange { key, revision })
                            .collect(),
                    },
                ));
                published.cursor = to;
            }
            self.publications
                .subscriptions
                .insert((connection, id), published);
        }
        due
    }
}

/// A resource read refused (not found, not loaded, read-only): what the refusal says is
/// what changes when it does.
fn refusal(payload: &ClientReplyPayload) -> u64 {
    match payload {
        ClientReplyPayload::Failure(failure) => fingerprint((&failure.code, &failure.message)),
        other => shown_fingerprint(other),
    }
}

/// Splits changed keys into sets of at most 64 keys and 64 KiB encoded (with room left for
/// the identity and revisions around them).
fn chunks(changed: Vec<(ResourceKey, u64)>) -> Vec<Vec<(ResourceKey, u64)>> {
    const ROOM: usize = MAX_CHANGESET_BYTES - 2 * 1024;
    let mut sets = Vec::new();
    let mut set = Vec::new();
    let mut bytes = 0;
    for (key, revision) in changed {
        let size = pb::DesktopResourceChange {
            key: Some(key.clone().into()),
            revision,
        }
        .encoded_len()
            + 4;
        if !set.is_empty() && (set.len() == MAX_SUBSCRIPTION_RESOURCES || bytes + size > ROOM) {
            sets.push(std::mem::take(&mut set));
            bytes = 0;
        }
        bytes += size;
        set.push((key, revision));
    }
    if !set.is_empty() {
        sets.push(set);
    }
    sets
}
