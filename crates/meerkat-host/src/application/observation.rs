//! Deferred Forks, the attention list and input lookup: what a client asks after, read and
//! changed against the revision it read, and never anything another principal owns.

use super::failure;
use super::projection::{page_cursor, page_offset};
use super::sessions::{Receipt, fingerprint};
use crate::host_core::HostCore;
use crate::remote::control::{Change, Request};
use meerkat_protocol::view::{
    AttentionNotice, AttentionPage, ClientReplyPayload, DeferredForkIntent, DeferredForkState,
    InputRecord, InputState, MAX_DESKTOP_PAGE_ITEMS, NoticeKind, NoticeLocation,
    ObservationOperation, OperationFailure, ResourceContext, SessionAddress, SessionSummary,
    SubmittedPrompt,
};

/// The most deferred Forks the Host keeps; settled ones go first.
const MAX_DEFERRED_FORKS: usize = 64;

/// A Fork a client waits to make once its session's turn ends. Its ID is the request that
/// asked for it, read, cancelled and committed only by the same principal. It holds no
/// draft and runs nothing by itself: readiness is all the Host tells, and the client
/// commits the input it holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeferredFork {
    pub(crate) scope: String,
    pub(crate) id: String,
    pub(crate) session: SessionAddress,
    pub(crate) through: Option<String>,
    pub(crate) settled: Option<Settled>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Settled {
    Cancelled,
    Consumed(SessionAddress),
}

fn wire_location(location: &crate::attention::Location) -> NoticeLocation {
    use crate::attention::Location as L;
    match location {
        L::CodexApp => NoticeLocation::CodexApp,
        L::Meerkat => NoticeLocation::Meerkat,
        L::Terminal => NoticeLocation::Terminal,
        L::Unknown => NoticeLocation::Unknown(0),
    }
}

/// `text` cut to at most `max` bytes, on a character boundary.
pub(super) fn clip(text: &str, max: usize) -> String {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

use meerkat_protocol::view::{SessionSource, SessionSourceFilter};

impl HostCore {
    /// The session list's row for `session`, as the snapshot shows it.
    pub(super) fn summary_of(&self, session: &SessionAddress) -> Option<SessionSummary> {
        self.session_rows(std::time::SystemTime::now())
            .iter()
            .map(|row| self.session_summary(row))
            .find(|summary| summary.address == *session)
    }

    pub(crate) fn observation_operation(
        &mut self,
        scope: &str,
        id: String,
        operation: ObservationOperation,
    ) -> ClientReplyPayload {
        use ObservationOperation as O;
        match operation {
            O::DeferFork { session, through } => self.defer_fork(scope, id, session, through),
            O::ReadDeferredFork { intent_id } => match self.deferred_fork(scope, &intent_id) {
                Some(index) => self.intent_reply(index),
                None => failure("not_found", "No such deferred Fork"),
            },
            O::CancelDeferredFork {
                intent_id,
                expected_revision,
            } => self.cancel_deferred_fork(scope, &intent_id, expected_revision),
            O::CommitDeferredFork {
                intent_id,
                expected_revision,
                input,
            } => self.commit_deferred_fork(scope, &intent_id, expected_revision, input),
            O::ReadAttention {
                cursor,
                limit,
                include_handled,
                source_filter,
            } => self.attention_page(cursor, limit, include_handled, source_filter),
            O::AcknowledgeAttention {
                expected_revision,
                ids,
                source_filter,
            } => self.acknowledge_attention(expected_revision, ids, source_filter),
            // Served by the history and runtime operations before this.
            O::ReadHistoryStatus | O::RefreshHistory | O::ReadHistoryJob { .. } => {
                super::unsupported()
            }
        }
    }

    pub(super) fn deferred_fork(&self, scope: &str, id: &str) -> Option<usize> {
        self.deferred_forks
            .iter()
            .position(|f| f.scope == scope && f.id == id)
    }

    /// Where intent `index` stands now: settled, or ready while its session runs no turn
    /// and can be forked.
    pub(super) fn intent_state(
        &self,
        index: usize,
    ) -> (DeferredForkState, Option<OperationFailure>) {
        let intent = &self.deferred_forks[index];
        match &intent.settled {
            Some(Settled::Cancelled) => return (DeferredForkState::Cancelled, None),
            Some(Settled::Consumed(_)) => return (DeferredForkState::Consumed, None),
            None => {}
        }
        match self.summary_of(&intent.session) {
            None => (
                DeferredForkState::Failed,
                Some(OperationFailure {
                    code: "not_found".into(),
                    message: "The session is no longer listed".into(),
                }),
            ),
            Some(summary) if summary.state.running => (DeferredForkState::Waiting, None),
            Some(summary) if summary.capabilities.fork => (DeferredForkState::Ready, None),
            Some(_) => (
                DeferredForkState::Failed,
                Some(OperationFailure {
                    code: "fork_unavailable".into(),
                    message: "This session cannot be forked".into(),
                }),
            ),
        }
    }

    pub(super) fn intent(&self, index: usize) -> DeferredForkIntent {
        let (state, error) = self.intent_state(index);
        let intent = &self.deferred_forks[index];
        let result_session = match &intent.settled {
            Some(Settled::Consumed(session)) => Some(session.clone()),
            _ => None,
        };
        DeferredForkIntent {
            context: ResourceContext {
                identity: self.identity(),
                session: intent.session.clone(),
            },
            id: intent.id.clone(),
            revision: fingerprint((
                format!("{state:?}"),
                result_session.as_ref().map(|s| s.session_id.clone()),
            )),
            through: intent.through.clone(),
            state,
            result_session,
            error,
        }
    }

    fn intent_reply(&self, index: usize) -> ClientReplyPayload {
        ClientReplyPayload::DeferredFork(Box::new(self.intent(index)))
    }

    fn defer_fork(
        &mut self,
        scope: &str,
        id: String,
        session: SessionAddress,
        through: Option<String>,
    ) -> ClientReplyPayload {
        // A retry of the same request reads what it made.
        if let Some(index) = self.deferred_fork(scope, &id) {
            return self.intent_reply(index);
        }
        if session.provider == meerkat_protocol::view::Provider::Antigravity {
            return failure("fork_unavailable", "Antigravity does not support Fork");
        }
        if self.summary_of(&session).is_none() {
            return failure("not_found", "No such session on this Host");
        }
        if self.deferred_forks.len() >= MAX_DEFERRED_FORKS {
            match self.deferred_forks.iter().position(|f| f.settled.is_some()) {
                Some(oldest) => {
                    self.deferred_forks.remove(oldest);
                }
                None => return failure("deferred_fork_capacity", "Too many deferred Forks"),
            }
        }
        self.deferred_forks.push(DeferredFork {
            scope: scope.to_owned(),
            id,
            session,
            through,
            settled: None,
        });
        self.intent_reply(self.deferred_forks.len() - 1)
    }

    /// The intent `id` of `scope` if its revision is still `expected`.
    fn current_intent(
        &self,
        scope: &str,
        id: &str,
        expected: u64,
    ) -> Result<usize, ClientReplyPayload> {
        let index = self
            .deferred_fork(scope, id)
            .ok_or_else(|| failure("not_found", "No such deferred Fork"))?;
        if self.intent(index).revision != expected {
            return Err(failure(
                "revision_conflict",
                "The deferred Fork changed since it was read",
            ));
        }
        Ok(index)
    }

    fn cancel_deferred_fork(&mut self, scope: &str, id: &str, expected: u64) -> ClientReplyPayload {
        let index = match self.current_intent(scope, id, expected) {
            Ok(index) => index,
            Err(reply) => return reply,
        };
        if self.deferred_forks[index].settled.is_some() {
            return failure("not_ready", "The deferred Fork is settled already");
        }
        self.deferred_forks[index].settled = Some(Settled::Cancelled);
        self.intent_reply(index)
    }

    /// Makes the Fork with the input the client commits, once ready, and consumes the
    /// intent in the same step: a commit can never fork twice.
    fn commit_deferred_fork(
        &mut self,
        scope: &str,
        id: &str,
        expected: u64,
        input: SubmittedPrompt,
    ) -> ClientReplyPayload {
        let index = match self.current_intent(scope, id, expected) {
            Ok(index) => index,
            Err(reply) => return reply,
        };
        if self.intent_state(index).0 != DeferredForkState::Ready {
            return failure("not_ready", "The deferred Fork is not ready");
        }
        if !input.attachments.is_empty() {
            return failure("invalid_input", "A Fork starts without photos");
        }
        let intent = self.deferred_forks[index].clone();
        let (provider, session_id) = super::operations::wire_session(intent.session);
        let change = Change::Fork {
            id: intent.id,
            epoch: self.remote_control_epoch.clone(),
            provider,
            session_id,
            fork_id: intent.through,
            text: input.text,
        };
        let reply = self.control(scope, Request::Change(change));
        match self.receipt_payload(Receipt::Opened, reply) {
            ClientReplyPayload::SessionOpened(opened) => {
                self.deferred_forks[index].settled = Some(Settled::Consumed(opened.session));
                self.intent_reply(index)
            }
            other => other,
        }
    }

    pub(crate) fn attention_revision(&self) -> u64 {
        self.attention_revision_for(SessionSourceFilter::default(), None)
    }

    fn attention_revision_for(
        &self,
        filter: SessionSourceFilter,
        sources: Option<&std::collections::HashMap<u64, SessionSource>>,
    ) -> u64 {
        let visible = self
            .attention
            .notifications()
            .iter()
            .filter(|n| sources.is_none_or(|sources| filter.includes(sources[&n.id])))
            .map(|n| (n.id, n.done))
            .collect::<Vec<_>>();
        if sources.is_some() {
            fingerprint((filter, visible))
        } else {
            fingerprint(visible)
        }
    }

    pub(super) fn filtered_attention_sources(
        &self,
        filter: SessionSourceFilter,
    ) -> Option<std::collections::HashMap<u64, SessionSource>> {
        (filter != SessionSourceFilter::default()).then(|| self.attention_sources())
    }

    pub(crate) fn attention_sources(&self) -> std::collections::HashMap<u64, SessionSource> {
        use crate::{attention::Location, runtime::Provider};
        if self.attention.notifications().is_empty() {
            return Default::default();
        }
        let rows: std::collections::HashMap<_, _> = self
            .session_rows(std::time::SystemTime::UNIX_EPOCH)
            .into_iter()
            .map(|row| (row.key, row.source))
            .collect();
        self.attention
            .notifications()
            .iter()
            .map(|notice| {
                let source = rows.get(&notice.key).copied().unwrap_or_else(|| {
                    match (&notice.location, notice.key.0) {
                        (Location::Meerkat, _) => SessionSource::Meerkat,
                        (Location::CodexApp, Provider::Codex) => SessionSource::CodexOfficial,
                        (_, provider) => crate::session_list::fallback_source(
                            provider,
                            self.live.place(provider, &notice.key.1),
                        ),
                    }
                });
                (notice.id, source)
            })
            .collect()
    }

    pub(crate) fn mobile_attention(&self) -> meerkat_protocol::v1::DesktopAttentionPage {
        match self.attention_page(
            None,
            MAX_DESKTOP_PAGE_ITEMS,
            true,
            SessionSourceFilter::default(),
        ) {
            ClientReplyPayload::Attention(mut page) => {
                // The legacy mobile catalog follows native IDs once bound; the service
                // protocol deliberately keeps Host-started session addresses stable.
                for notice in &mut page.notices {
                    if let Some(index) = self.conversation_index(&notice.session) {
                        notice.session.session_id = self.control_id(index);
                    }
                }
                (*page).into()
            }
            _ => unreachable!("first attention page is always valid"),
        }
    }

    fn attention_page(
        &self,
        cursor: Option<String>,
        limit: u32,
        include_handled: bool,
        filter: SessionSourceFilter,
    ) -> ClientReplyPayload {
        use crate::attention::Kind;
        let sources = self.filtered_attention_sources(filter);
        let revision = self.attention_revision_for(filter, sources.as_ref());
        let listed: Vec<_> = self
            .attention
            .notifications()
            .iter()
            .filter(|n| {
                (include_handled || !n.done)
                    && sources
                        .as_ref()
                        .is_none_or(|sources| filter.includes(sources[&n.id]))
            })
            .collect();
        let cursor_revision = fingerprint((
            filter,
            listed
                .iter()
                .map(|notice| (notice.id, notice.done))
                .collect::<Vec<_>>(),
        ));
        let kind = if include_handled { "ah" } else { "a" };
        let offset = match page_offset(cursor.as_deref(), kind, cursor_revision) {
            Ok(offset) => offset,
            Err(reply) => return reply,
        };
        let end = listed
            .len()
            .min(offset.saturating_add(limit.min(MAX_DESKTOP_PAGE_ITEMS) as usize));
        let notices: Vec<AttentionNotice> = listed
            .get(offset..end)
            .unwrap_or_default()
            .iter()
            .map(|n| AttentionNotice {
                id: n.id.to_string(),
                session: self.service_address(n.key.0, &n.key.1),
                kind: match n.kind {
                    Kind::Approval => NoticeKind::Approval,
                    Kind::Question => NoticeKind::Input,
                    Kind::TurnDone => NoticeKind::Completed,
                    Kind::Failed => NoticeKind::Failed,
                },
                agent: n.agent.clone(),
                summary: clip(&n.summary, 16384),
                cwd: clip(&n.cwd, 32768),
                location: wire_location(&n.location),
                at_ms: n
                    .at
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as i64,
                handled: n.done,
            })
            .collect();
        ClientReplyPayload::Attention(Box::new(AttentionPage {
            identity: self.identity(),
            revision,
            next_cursor: (end < listed.len() && !notices.is_empty())
                .then(|| page_cursor(kind, cursor_revision, end)),
            notices,
        }))
    }

    /// Marks the notifications named handled, all or none, against the list the client
    /// read; what the sessions wait for is untouched.
    fn acknowledge_attention(
        &mut self,
        expected: u64,
        ids: Vec<String>,
        filter: SessionSourceFilter,
    ) -> ClientReplyPayload {
        let sources = self.filtered_attention_sources(filter);
        if expected != self.attention_revision_for(filter, sources.as_ref()) {
            return failure(
                "revision_conflict",
                "The attention list changed since it was read",
            );
        }
        let mut numbers = Vec::with_capacity(ids.len());
        for id in &ids {
            match id.parse::<u64>() {
                Ok(n)
                    if self.attention.get(n).is_some()
                        && sources
                            .as_ref()
                            .is_none_or(|sources| filter.includes(sources[&n])) =>
                {
                    numbers.push(n)
                }
                _ => return failure("not_found", "No such notification"),
            }
        }
        self.attention.dismiss(&numbers);
        self.attention_page(None, MAX_DESKTOP_PAGE_ITEMS, false, filter)
    }

    /// What became of an input this principal submitted, by the ID it was submitted under
    /// (its request ID, or the input ID a receipt gave). One the Host does not know of, or
    /// another principal's, is unknown: never proof it was not sent.
    pub(crate) fn read_input(
        &self,
        scope: &str,
        session: Option<SessionAddress>,
        input_id: &str,
    ) -> ClientReplyPayload {
        let unknown = || {
            failure(
                "outcome_unknown",
                "This Host has no record of that input; it may or may not have been sent",
            )
        };
        let prefix = format!("{scope}:");
        let full = if input_id.starts_with(&prefix) {
            input_id.to_owned()
        } else {
            format!("{prefix}{input_id}")
        };
        let wanted = match &session {
            Some(session) => match self.conversation_index(session) {
                Some(index) => Some(index),
                None => return unknown(),
            },
            None => None,
        };
        let Some(input) = self
            .remote_inputs
            .iter()
            .find(|q| q.id == full && wanted.is_none_or(|index| q.index == index))
        else {
            return unknown();
        };
        let index = input.index;
        let provider = self.agent_chat.sessions[index].provider;
        let address = SessionAddress {
            provider: super::operations::protocol_provider(provider),
            session_id: self.service_session_id(index),
        };
        let provider_name = match provider {
            crate::runtime::Provider::Claude => "claude",
            crate::runtime::Provider::Antigravity => "antigravity",
            crate::runtime::Provider::Codex => "codex",
        };
        let Ok(result) = self.control_message(provider_name, &address.session_id, &full) else {
            return unknown();
        };
        let Some(message) = result.message else {
            return unknown();
        };
        let status = InputState::from(message.status);
        ClientReplyPayload::Input(Box::new(InputRecord {
            context: ResourceContext {
                identity: self.identity(),
                session: address,
            },
            queue_id: (status == InputState::Queued).then(|| full.clone()),
            id: full,
            revision: result.revision,
            status,
            native_turn_id: None,
            error: message.error.map(|e| OperationFailure {
                code: e.code,
                message: e.message,
            }),
        }))
    }
}
