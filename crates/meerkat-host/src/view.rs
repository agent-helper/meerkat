//! The questions the Host asks of what it holds (is a conversation continued elsewhere, does
//! it run a turn, what are the session list's rows): [`Facts`], over the Host's own data.

use crate::{
    agent_history::Session,
    daemon::DaemonSnapshot,
    integrations::Agent,
    live::LiveSnapshot,
    runtime::{Provider, ResolvedRuntime},
    session_list::Row,
    session_marks::{Key, Marks},
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::SystemTime,
};

/// The executable of `agent`'s CLI in `results` (Codex first), once detection found it.
pub(crate) fn integration_runtime(
    results: &[Option<Result<ResolvedRuntime, String>>; 3],
    agent: Agent,
) -> Option<PathBuf> {
    let index = match agent {
        Agent::Codex => 0,
        Agent::Claude => 1,
        Agent::Antigravity => 2,
    };
    match &results[index] {
        Some(Ok(found)) => Some(found.executable.clone()),
        _ => None,
    }
}

/// What the derived questions read of a conversation of meerkat's own
/// ([`Conversation`](crate::agent_chat::Conversation)).
pub trait ChatFacts {
    fn session(&self) -> &Session;
    fn provider(&self) -> Provider;
    /// The Agent's own session id, once known.
    fn native_id(&self) -> Option<&str>;
    fn busy(&self) -> bool;
    fn started(&self) -> bool;
    /// A Fork the user left before its first message.
    fn dropped(&self) -> bool;
    fn fork_offer(&self) -> bool;
    /// An approval or a question waits for the user's answer.
    fn asks(&self) -> bool;
    /// No worker of meerkat's runs the session or is closing, and none is waited for.
    fn ended(&self) -> bool;
    /// The ended worker is still stopping its process.
    fn closing(&self) -> bool;
}

/// The conversation of `chats` merged with `provider`'s native session `id`, if any.
pub(crate) fn native<C: ChatFacts>(chats: &[C], provider: Provider, id: &str) -> Option<usize> {
    chats
        .iter()
        .position(|chat| chat.provider() == provider && chat.native_id() == Some(id))
}

/// What the derived questions read, borrowed from the Host; `C` is how it holds its
/// conversations.
pub struct Facts<'a, C> {
    pub(crate) chats: &'a [C],
    pub(crate) sessions: &'a [Session],
    /// The folders the user keeps as projects.
    pub(crate) project_list: &'a crate::projects::ProjectList,
    /// The worktrees Meerkat created; their sessions belong to the main checkout's project.
    pub(crate) worktrees: &'a crate::worktrees::Worktrees,
    /// Those of them that no longer exist.
    pub(crate) project_gone: &'a std::collections::BTreeSet<String>,
    pub(crate) live: &'a LiveSnapshot,
    pub(crate) daemon: &'a DaemonSnapshot,
    pub(crate) marks: &'a Marks,
    pub(crate) live_since: &'a HashMap<Key, SystemTime>,
    pub(crate) codex_titles: &'a HashMap<String, String>,
    pub(crate) documents: Option<&'a Path>,
    pub(crate) temp_dirs: &'a [PathBuf],
}

impl<C> Clone for Facts<'_, C> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<C> Copy for Facts<'_, C> {}

impl<'a, C: ChatFacts> Facts<'a, C> {
    /// See [`native`].
    pub fn native(self, provider: Provider, id: &str) -> Option<usize> {
        native(self.chats, provider, id)
    }
    /// Whether `provider`'s session `id` is a thread on Codex's shared daemon, which meerkat
    /// reaches. Any of the daemon's clients may continue such a thread: it is shareable,
    /// though the daemon holds its writer lock.
    pub fn on_daemon(self, provider: Provider, id: &str) -> bool {
        provider == Provider::Codex
            && self.daemon.connected
            && self.daemon.threads.iter().any(|thread| thread.id == id)
    }
    /// Whether conversation `index` is continued in another process (a terminal, the Codex
    /// app), and so viewed read-only: meerkat runs no process for it (one of its own processes
    /// is never live elsewhere), and another process lists it as running. A thread on the
    /// shared daemon is not one.
    pub fn continued_elsewhere(self, index: usize) -> bool {
        let Some(chat) = self.chats.get(index) else {
            return false;
        };
        chat.native_id().filter(|_| chat.ended()).is_some_and(|id| {
            !self.on_daemon(chat.provider(), id) && self.live.status(chat.provider(), id).is_some()
        })
    }
    /// Whether conversation `index`'s session runs a turn: meerkat's, or another process's.
    pub fn turn_running(self, index: usize) -> bool {
        let chat = &self.chats[index];
        chat.busy()
            || chat
                .native_id()
                .is_some_and(|id| self.live.status(chat.provider(), id) == Some(true))
    }
    /// Whether conversation `index`'s session has a live process: meerkat's own that has not
    /// ended or is closing, or another's that continues it (a terminal too).
    pub fn conversation_alive(self, index: usize) -> bool {
        self.chats
            .get(index)
            .is_some_and(|chat| !chat.ended() && !chat.closing())
            || self.continued_elsewhere(index)
    }
    /// The sidebar's sessions: both Agents' history, sessions running elsewhere, threads on
    /// Codex's shared daemon and meerkat's conversations, one row per session.
    /// A live session or daemon thread missing from the listing is dated when it was first
    /// reported (`now` if never).
    pub fn session_rows(self, now: SystemTime) -> Vec<Row> {
        let mut rows = crate::session_list::rows(
            self.sessions,
            self.chats,
            self.live,
            self.daemon,
            self.marks,
            self.live_since,
            now,
        );
        for row in &mut rows {
            if row.key.0 == Provider::Codex
                && let Some(title) = self.codex_titles.get(&row.key.1)
            {
                row.title.clone_from(title);
            }
        }
        rows
    }
    /// The listed projects whose folder is still there, as `(name, cwd)`: the most recently
    /// used first, then the unused ones by name. A listed folder of conversations without a
    /// project is skipped.
    pub fn listed_project_choices(self) -> Vec<(String, String)> {
        crate::projects::group_by_list(
            self.sessions.iter().map(|s| (s.cwd.as_str(), s.updated)),
            self.project_list,
            self.worktrees,
            |cwd| crate::agent_chat::projectless(self.documents, self.temp_dirs, cwd),
            true,
        )
        .into_iter()
        .filter(|project| {
            !project.cwd.is_empty()
                && !self.project_gone.contains(&project.cwd)
                && !crate::agent_chat::projectless(self.documents, self.temp_dirs, &project.cwd)
        })
        .map(|project| (project.name, project.cwd))
        .collect()
    }
    /// `provider`'s session `id` as listed.
    pub fn listed(self, provider: Provider, id: &str) -> Option<&'a Session> {
        self.sessions
            .iter()
            .find(|session| session.provider == provider && session.id == id)
    }
    /// `provider`'s saved session `id` to read: as listed, or as held by the conversation
    /// opened from its history row, else found by id under the config folder `root` gives.
    pub fn saved_session(
        self,
        provider: Provider,
        id: &str,
        cwd: &str,
        root: impl FnOnce() -> Option<PathBuf>,
    ) -> Option<Session> {
        let listed = self
            .sessions
            .iter()
            .filter(|session| session.provider == provider);
        let opened = self
            .chats
            .iter()
            .filter(|chat| chat.provider() == provider)
            .map(|chat| chat.session());
        listed
            .chain(opened)
            .find(|session| session.id == id)
            .cloned()
            // A conversation meerkat created is rarely listed: find its saved session.
            .or_else(|| crate::agent_chat::saved_session(provider, root, id, cwd))
    }
    /// Thread `id` on the shared daemon as read before joining it: the rollout the daemon
    /// names, titled as listed, else by its preview; without one, as listed or found by id
    /// (`root`: see [`saved_session`](Self::saved_session)).
    pub fn daemon_session(
        self,
        id: &str,
        root: impl FnOnce() -> Option<PathBuf>,
    ) -> Option<Session> {
        use crate::agent_history::Origin;
        let thread = self.daemon.threads.iter().find(|thread| thread.id == id)?;
        let Some(path) = thread.path.clone() else {
            return self.saved_session(Provider::Codex, id, &thread.cwd, root);
        };
        let listed = self.listed(Provider::Codex, id);
        let title = listed
            .map(|session| session.title.clone())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| thread.preview.clone());
        Some(Session {
            provider: Provider::Codex,
            id: id.to_owned(),
            title,
            cwd: thread.cwd.clone(),
            source: thread
                .originator
                .as_deref()
                .map(crate::agent_history::codex_source),
            source_raw: thread.originator.clone(),
            origin: Origin::File(path),
            updated: listed.map_or(std::time::UNIX_EPOCH, |session| session.updated),
        })
    }
}
