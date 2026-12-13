//! Transcripts the Host follows for its clients. A session whose transcript another process
//! writes (a Claude Code terminal, Claude's desktop app, a Codex thread held elsewhere or
//! run on the shared daemon by another of its clients) changes on disk, not through the
//! Host. While a connection subscribes to such a session's Conversation, the Host watches
//! its file (the Host's effects keep one watch per file). A change of a session the Host
//! has not opened counts towards its Conversation revision, so the next batch tells its
//! subscribers and nothing else; their re-read reads the file anew (see `deferred`). A
//! conversation of the Host's that another process continues is read again instead, and
//! told once that read changed what it shows.
//!
//! Bounded: at most [`MAX_FOLLOWED_TRANSCRIPTS`] files. A file followed stays followed while
//! it is subscribed to; a session beyond the bound waits for a place, and is told meanwhile
//! only as its session row moves (its turns starting and ending).

use super::sessions::host_provider;
use crate::agent_history::{Origin, Session};
use crate::host_core::HostCore;
use meerkat_protocol::view::{ResourceKey, SessionAddress, SessionResource};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// The most transcript files followed for clients at once.
pub const MAX_FOLLOWED_TRANSCRIPTS: usize = 8;

#[derive(Debug, Default)]
pub(crate) struct FollowedTranscripts {
    /// Each file followed, and the session whose transcript it is, as first subscribed.
    files: BTreeMap<PathBuf, SessionAddress>,
    /// How often each followed session's file changed while followed.
    changes: HashMap<SessionAddress, u64>,
}

/// A session subscribed to whose transcript another process writes: its file, and the
/// Host's conversation of it with its saved session, if it has one.
struct Written {
    path: PathBuf,
    session: SessionAddress,
    opened: Option<(usize, Session)>,
}

impl HostCore {
    /// Follows the transcripts that the connections' subscriptions now call for (see the
    /// module's comment): after every command, input and request. A conversation of the
    /// Host's newly followed is read again: a watch reports later changes only.
    pub(crate) fn follow_transcripts(&mut self) {
        let mut clients: Vec<_> = self.clients.iter().collect();
        // A stable order: which session waits beyond the bound does not depend on chance.
        clients.sort_by_key(|client| client.context.connection_id);
        let mut wanted: Vec<Written> = Vec::new();
        let named: Vec<SessionAddress> = clients
            .iter()
            .flat_map(|client| client.subscriptions.values().flatten())
            .filter_map(|key| match key {
                ResourceKey::Session {
                    session,
                    resource: SessionResource::Conversation,
                } => Some(session.clone()),
                _ => None,
            })
            .collect();
        for session in &named {
            if let Some(written) = self.written_elsewhere(session)
                && !wanted.iter().any(|w| w.path == written.path)
            {
                wanted.push(written);
            }
        }
        // Those followed stay; the rest take the places left, in order.
        let followed = &self.followed_transcripts.files;
        let (mut kept, rest): (Vec<_>, Vec<_>) = wanted.into_iter().partition(|w| {
            followed.contains_key(&w.path) || followed.values().any(|s| *s == w.session)
        });
        kept.extend(rest);
        kept.truncate(MAX_FOLLOWED_TRANSCRIPTS);
        let mut rereads = Vec::new();
        let mut files = BTreeMap::new();
        for written in kept {
            let new = !self.followed_transcripts.files.contains_key(&written.path);
            if let (true, Some(opened)) = (new, written.opened) {
                rereads.push(opened);
            }
            files.insert(written.path, written.session);
        }
        let followed = &mut self.followed_transcripts;
        followed
            .changes
            .retain(|session, _| files.values().any(|s| s == session));
        let left: Vec<SessionAddress> = followed
            .files
            .iter()
            .filter(|(path, _)| !files.contains_key(*path))
            .map(|(_, session)| session.clone())
            .collect();
        followed.files = files;
        // A conversation of the Host's no other process continues any more, which a client
        // still follows, is read once more: what that process wrote last.
        for session in left.iter().filter(|session| named.contains(session)) {
            if let Some(index) = self.conversation_index(session)
                && !self.facts().continued_elsewhere(index)
                && let Some(saved) = self.conversation_saved(index)
            {
                rereads.push((index, saved));
            }
        }
        for (index, saved) in rereads {
            self.agent_chat.reread(index, saved);
        }
    }

    /// `session`'s transcript file, while another process writes it: one the Host has not
    /// opened, running or held elsewhere (as a client's read reads it, see
    /// [`viewable_session`](Self::viewable_session)); or a conversation of the Host's that
    /// it runs no process for, continued elsewhere (see
    /// [`conversation_saved`](Self::conversation_saved)). `None` when nothing else writes it,
    /// or it is read from Codex's app-server.
    fn written_elsewhere(&self, session: &SessionAddress) -> Option<Written> {
        let (read, opened) = match self.conversation_index(session) {
            Some(index) => {
                if !self.facts().continued_elsewhere(index) {
                    return None;
                }
                let saved = self.conversation_saved(index)?;
                (saved.clone(), Some((index, saved)))
            }
            None => {
                let key = (host_provider(session.provider), session.session_id.clone());
                self.live.status(key.0, &key.1)?;
                (self.viewable_session(&key)?, None)
            }
        };
        match read.origin {
            Origin::File(path) => Some(Written {
                path,
                session: session.clone(),
                opened,
            }),
            Origin::AppServer => None,
        }
    }

    /// The transcript files to watch: those followed for clients.
    pub(crate) fn watched_transcripts(&self) -> BTreeSet<PathBuf> {
        self.followed_transcripts.files.keys().cloned().collect()
    }

    /// The session followed through `path`, which a watch says changed: one the Host has
    /// not opened counts the change; a conversation of the Host's is read again.
    pub(crate) fn followed_transcript_changed(&mut self, path: &Path) {
        let Some(session) = self.followed_transcripts.files.get(path).cloned() else {
            return;
        };
        match self.conversation_index(&session) {
            Some(index) => {
                if let Some(saved) = self.conversation_saved(index) {
                    self.agent_chat.reread(index, saved);
                }
            }
            None => {
                *self
                    .followed_transcripts
                    .changes
                    .entry(session)
                    .or_default() += 1
            }
        }
    }

    /// How often `session`'s followed transcript changed: part of its Conversation's
    /// revision while the Host has not opened it, and of what a read of it reads.
    pub(crate) fn transcript_changes(&self, session: &SessionAddress) -> u64 {
        let changes = &self.followed_transcripts.changes;
        changes.get(session).copied().unwrap_or_default()
    }

    /// The provider whose session is followed through `path`, if one is.
    pub(crate) fn followed_provider(&self, path: &Path) -> Option<crate::runtime::Provider> {
        let session = self.followed_transcripts.files.get(path)?;
        Some(host_provider(session.provider))
    }
}
