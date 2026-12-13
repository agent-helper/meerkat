//! The sidebar's sessions: native history, sessions running elsewhere, threads on Codex's
//! shared daemon and meerkat's own conversations, merged by `(provider, native id)` and
//! given a status.
use crate::{
    agent_history::{
        Session, SessionSource, SessionSourceInfo, claude_source, codex_source, session_source_info,
    },
    daemon::DaemonSnapshot,
    live::LiveSnapshot,
};
use crate::{
    session_marks::{Key, Marks},
    view::ChatFacts,
};
use codex_app_server::ThreadStatus;
use std::{collections::HashMap, time::SystemTime};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub key: Key,
    pub source: SessionSource,
    pub source_info: SessionSourceInfo,
    /// As saved or typed; empty when untitled (the sidebar localizes it).
    pub title: String,
    pub cwd: String,
    pub updated: SystemTime,
    pub kind: RowKind,
    pub status: RowStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    /// This conversation of meerkat's.
    Owned(crate::agent_chat::ConversationId),
    /// A Codex thread on the shared daemon, which meerkat reaches: run by another of its
    /// clients (a terminal's TUI) or let go by meerkat. meerkat can join it.
    Shared,
    /// Running in another process, open where it says: a Claude Code terminal, Claude's
    /// desktop app, or a Codex thread held elsewhere.
    External(crate::live::Place),
    /// Saved history that nothing runs.
    Ended,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowStatus {
    Running,
    NeedsInput,
    ToReview,
    Done,
    Archived,
}

/// One row per session key, `(provider, native id)`: meerkat's own conversation first,
/// then a thread on the connected daemon, then a session running elsewhere, then saved
/// history. A conversation not sent yet is no session of an Agent's and has no row, nor
/// has a terminal's; one sent without a native id yet is keyed by its placeholder id,
/// which no native id can equal. meerkat's own processes appear in the live registry
/// and lock files too, as the daemon's threads do; their sessions stay owned, and
/// running there (meerkat's turn or a terminal's) shows them running, or waiting as the
/// daemon says.
/// A live session or daemon thread missing from the listing is dated by `since`, when it
/// was first reported, else `now`.
pub fn rows<C: ChatFacts>(
    history: &[Session],
    chats: &[C],
    live: &LiveSnapshot,
    daemon: &DaemonSnapshot,
    marks: &Marks,
    since: &HashMap<Key, SystemTime>,
    now: SystemTime,
) -> Vec<Row> {
    matching_rows(history, chats, live, daemon, marks, since, now, |_, _| true)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn matching_rows<C: ChatFacts>(
    history: &[Session],
    chats: &[C],
    live: &LiveSnapshot,
    daemon: &DaemonSnapshot,
    marks: &Marks,
    since: &HashMap<Key, SystemTime>,
    now: SystemTime,
    matches: impl Fn(crate::runtime::Provider, &str) -> bool,
) -> Vec<Row> {
    use crate::runtime::Provider;
    use std::collections::HashSet;
    let listed: HashMap<(Provider, &str), &Session> = history
        .iter()
        .filter(|session| matches(session.provider, &session.id))
        .map(|session| ((session.provider, session.id.as_str()), session))
        .collect();
    let resolve_source =
        |key: &Key, native: Option<SessionSource>, raw: Option<&str>, place: crate::live::Place| {
            let resolved = if marks.managed.contains(key) {
                SessionSource::Meerkat
            } else {
                native.unwrap_or_else(|| fallback_source(key.0, place))
            };
            let raw = raw.or(match (key.0, place) {
                (Provider::Claude, crate::live::Place::ClaudeDesktop) => Some("claude-desktop"),
                (Provider::Claude, crate::live::Place::Terminal) => Some("cli"),
                _ => None,
            });
            (resolved, session_source_info(key.0, resolved, raw))
        };
    let status = |key: &Key, active: Option<RowStatus>| {
        if marks.archived.contains(key) {
            RowStatus::Archived
        } else if let Some(status) = active {
            status
        } else if marks.unread.contains(key) {
            RowStatus::ToReview
        } else {
            RowStatus::Done
        }
    };
    let unsent: HashSet<Key> = live
        .claude
        .iter()
        .filter(|c| c.unsent && matches(Provider::Claude, &c.session_id))
        .map(|c| (Provider::Claude, c.session_id.clone()))
        .chain(
            live.codex
                .iter()
                .filter(|c| c.unsent && matches(Provider::Codex, &c.thread_id))
                .map(|c| (Provider::Codex, c.thread_id.clone())),
        )
        .collect();
    // (provider, id, cwd, running a turn); Codex locks name no cwd.
    let running: Vec<(Provider, &str, &str, bool)> = live
        .claude
        .iter()
        .filter(|c| !c.unsent && matches(Provider::Claude, &c.session_id))
        .map(|c| {
            (
                Provider::Claude,
                c.session_id.as_str(),
                c.cwd.as_str(),
                c.busy,
            )
        })
        .chain(
            live.codex
                .iter()
                .filter(|c| !c.unsent && matches(Provider::Codex, &c.thread_id))
                .map(|c| {
                    (
                        Provider::Codex,
                        c.thread_id.as_str(),
                        c.session.as_ref().map_or("", |s| s.cwd.as_str()),
                        c.running,
                    )
                }),
        )
        .collect();
    let busy: HashSet<(Provider, &str)> = running
        .iter()
        .filter(|(.., busy)| *busy)
        .map(|&(provider, id, ..)| (provider, id))
        .chain(
            live.agy_running
                .iter()
                .map(|id| (Provider::Antigravity, id.as_str())),
        )
        .collect();
    // The daemon's Codex threads, and by id what its status shows; none while it is not
    // reached.
    let threads = daemon
        .threads
        .iter()
        .filter(|t| daemon.connected && matches(Provider::Codex, &t.id));
    let on_daemon: HashMap<&str, Option<RowStatus>> = threads
        .clone()
        .map(|thread| (thread.id.as_str(), daemon_status(thread.status)))
        .collect();
    let mut seen: HashSet<Key> = HashSet::new();
    let mut rows = Vec::new();
    for (index, conversation) in chats.iter().enumerate() {
        if conversation.dropped() || !conversation.started() {
            continue;
        }
        let session = conversation.session();
        let provider = conversation.provider();
        let id = conversation.native_id().unwrap_or(&session.id);
        if !matches(provider, id) {
            continue;
        }
        let key = (provider, id.to_owned());
        if !seen.insert(key.clone()) {
            continue;
        }
        let daemon_says = match provider {
            Provider::Codex => on_daemon.get(id).copied().flatten(),
            Provider::Claude | Provider::Antigravity => None,
        };
        let active = if conversation.asks() || conversation.fork_offer() {
            Some(RowStatus::NeedsInput)
        } else {
            // The daemon's word first: a turn there may wait on an answer meerkat does
            // not show (the terminal's).
            daemon_says.or_else(|| {
                (conversation.busy() || busy.contains(&(provider, id)))
                    .then_some(RowStatus::Running)
            })
        };
        let saved = listed.get(&(provider, id)).copied();
        let updated = saved.map_or(session.updated, |saved| saved.updated.max(session.updated));
        let (resolved_source, source_info) = resolve_source(
            &key,
            session
                .source
                .or_else(|| saved.and_then(|saved| saved.source))
                .or_else(|| {
                    live.entrypoint(provider, id)
                        .map(|ep| claude_source(Some(ep), false))
                }),
            session
                .source_raw
                .as_deref()
                .or_else(|| saved.and_then(|saved| saved.source_raw.as_deref()))
                .or_else(|| live.entrypoint(provider, id)),
            live.place(provider, id),
        );
        rows.push(Row {
            status: status(&key, active),
            // The listing names a session it found no title for by its ID: what was typed
            // here reads better.
            title: saved
                .map(|session| session.title.as_str())
                .filter(|title| !title.trim().is_empty() && *title != id)
                .unwrap_or(&session.title)
                .to_owned(),
            cwd: session.cwd.clone(),
            updated,
            source: resolved_source,
            source_info,
            kind: RowKind::Owned(crate::agent_chat::ConversationId(index)),
            key,
        });
    }
    // Before the live info, which lists them too: the daemon holds their writer locks.
    for thread in threads {
        let key = (Provider::Codex, thread.id.clone());
        if unsent.contains(&key) {
            continue;
        }
        if !seen.insert(key.clone()) {
            continue;
        }
        let saved = listed.get(&(Provider::Codex, thread.id.as_str()));
        let (resolved_source, source_info) = resolve_source(
            &key,
            saved
                .and_then(|session| session.source)
                .or_else(|| thread.originator.as_deref().map(codex_source)),
            saved
                .and_then(|session| session.source_raw.as_deref())
                .or(thread.originator.as_deref()),
            crate::live::Place::Unknown,
        );
        rows.push(Row {
            status: status(&key, daemon_status(thread.status)),
            title: saved
                .map(|saved| saved.title.clone())
                .filter(|title| !title.is_empty())
                .unwrap_or_else(|| thread.preview.clone()),
            cwd: thread.cwd.clone(),
            updated: saved.map_or_else(
                || since.get(&key).copied().unwrap_or(now),
                |saved| saved.updated,
            ),
            source: resolved_source,
            source_info,
            kind: RowKind::Shared,
            key,
        });
    }
    for (provider, id, cwd, _) in running {
        let key = (provider, id.to_owned());
        if !seen.insert(key.clone()) {
            continue;
        }
        let saved = listed.get(&(provider, id)).copied().or_else(|| {
            (provider == Provider::Codex)
                .then(|| {
                    live.codex
                        .iter()
                        .find(|c| c.thread_id == id)
                        .and_then(|c| c.session.as_ref())
                })
                .flatten()
        });
        // Two processes of one session: waiting on the user if either is, else running if
        // either is.
        let active = if live.waiting(provider, id) {
            Some(RowStatus::NeedsInput)
        } else {
            busy.contains(&(provider, id)).then_some(RowStatus::Running)
        };
        let place = live.place(provider, id);
        let live_ep = live.entrypoint(provider, id);
        let (resolved_source, source_info) = resolve_source(
            &key,
            saved
                .and_then(|session| session.source)
                .or_else(|| live_ep.map(|ep| claude_source(Some(ep), false))),
            saved
                .and_then(|session| session.source_raw.as_deref())
                .or(live_ep),
            place,
        );
        rows.push(Row {
            status: status(&key, active),
            title: saved
                .map(|s| s.title.clone())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| {
                    if provider == Provider::Codex {
                        format!("Codex · {}", id.chars().take(8).collect::<String>())
                    } else {
                        String::new()
                    }
                }),
            cwd: match (cwd, saved) {
                ("", Some(saved)) => saved.cwd.clone(),
                (cwd, _) => cwd.to_owned(),
            },
            updated: saved.map_or_else(|| since.get(&key).copied().unwrap_or(now), |s| s.updated),
            source: resolved_source,
            source_info,
            kind: RowKind::External(place),
            key,
        });
    }
    for session in history.iter().filter(|s| matches(s.provider, &s.id)) {
        let key = (session.provider, session.id.clone());
        if unsent.contains(&key) {
            continue;
        }
        if !seen.insert(key.clone()) {
            continue;
        }
        let active = busy.contains(&(session.provider, session.id.as_str()));
        let (resolved_source, source_info) = resolve_source(
            &key,
            session.source,
            session.source_raw.as_deref(),
            crate::live::Place::Unknown,
        );
        rows.push(Row {
            status: status(&key, active.then_some(RowStatus::Running)),
            title: session.title.clone(),
            cwd: session.cwd.clone(),
            updated: session.updated,
            source: resolved_source,
            source_info,
            kind: if active
                || (session.provider == Provider::Antigravity
                    && live.agy_present.contains(&session.id))
            {
                RowKind::External(live.place(session.provider, &session.id))
            } else {
                RowKind::Ended
            },
            key,
        });
    }
    rows
}

pub(crate) fn fallback_source(
    provider: crate::runtime::Provider,
    _place: crate::live::Place,
) -> SessionSource {
    use crate::runtime::Provider;
    match provider {
        Provider::Claude => SessionSource::ClaudeOfficial,
        Provider::Codex => SessionSource::CodexOfficial,
        Provider::Antigravity => SessionSource::Meerkat,
    }
}

/// What the daemon's status of a thread shows: waiting on an approval or an answer needs
/// input, any other activity is running, and nothing else runs.
fn daemon_status(status: ThreadStatus) -> Option<RowStatus> {
    match status {
        ThreadStatus::Active { approval, input } if approval || input => {
            Some(RowStatus::NeedsInput)
        }
        ThreadStatus::Active { .. } => Some(RowStatus::Running),
        ThreadStatus::Idle | ThreadStatus::SystemError | ThreadStatus::NotLoaded => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        agent_chat::Chat,
        agent_history::{Origin, Transcript},
        live::{ClaudeLive, CodexLive, Place},
        runtime::Provider,
    };
    use codex_app_server::DaemonThread;
    use std::time::{Duration, UNIX_EPOCH};

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    fn saved(provider: Provider, id: &str, cwd: &str, secs: u64) -> Session {
        Session {
            provider,
            id: id.into(),
            title: format!("{id} title"),
            cwd: cwd.into(),
            source: None,
            source_raw: None,
            origin: Origin::AppServer,
            updated: at(secs),
        }
    }

    fn claude(id: &str, cwd: &str, busy: bool) -> ClaudeLive {
        ClaudeLive {
            pid: 1,
            session_id: id.into(),
            cwd: cwd.into(),
            busy,
            ..Default::default()
        }
    }

    fn codex(id: &str, running: bool) -> CodexLive {
        CodexLive {
            session: None,
            thread_id: id.into(),
            running,
            rollout: None,
            ..Default::default()
        }
    }

    fn key(provider: Provider, id: &str) -> Key {
        (provider, id.to_owned())
    }

    fn find<'a>(rows: &'a [Row], provider: Provider, id: &str) -> &'a Row {
        let found: Vec<_> = rows.iter().filter(|r| r.key == key(provider, id)).collect();
        assert_eq!(found.len(), 1, "{provider:?} {id}: {rows:#?}");
        found[0]
    }

    #[test]
    fn rows_merge_history_live_and_owned_by_provider_and_id() {
        let history = [
            saved(Provider::Codex, "t-1", "/w/a", 10),
            // Same id under the other Agent: another session.
            saved(Provider::Claude, "t-1", "/w/a", 20),
            saved(Provider::Claude, "c-2", "/w/b", 30),
            saved(Provider::Codex, "t-3", "/w/b", 5),
            saved(Provider::Codex, "t-4", "/w/b", 6),
        ];
        let mut chat = Chat::default();
        let opened = chat.open_history(Provider::Codex, &history[0], Transcript::default());
        chat.sessions[opened.0].busy = true;
        let fresh = chat.new_session(Provider::Claude, "/w/new".into());
        // Sent, before its native id is known.
        chat.sessions[fresh.0].started = true;
        chat.sessions[fresh.0].fork_offer = true;
        // Not sent yet: no row.
        let blank = chat.new_session(Provider::Codex, "/w/new".into());
        let live = LiveSnapshot {
            agy_present: Default::default(),
            agy_running: Default::default(),
            claude: vec![
                ClaudeLive {
                    place: Place::Terminal,
                    ..claude("c-2", "/w/b", true)
                },
                claude("c-9", "/w/c", false),
            ],
            codex: vec![codex("t-3", true), codex("t-8", false)],
        };
        let marks = Marks {
            managed: Default::default(),
            unread: [key(Provider::Codex, "t-8"), key(Provider::Codex, "t-4")].into(),
            archived: [key(Provider::Claude, "t-1")].into(),
        };
        let rows = rows(
            &history,
            &chat.sessions,
            &live,
            &DaemonSnapshot::default(),
            &marks,
            &HashMap::new(),
            at(100),
        );

        assert_eq!(rows.len(), 8, "{rows:#?}");
        let owned = find(&rows, Provider::Codex, "t-1");
        assert_eq!(owned.kind, RowKind::Owned(opened));
        assert_eq!(owned.status, RowStatus::Running);
        assert_eq!(owned.title, "t-1 title");
        assert_eq!(owned.cwd, "/w/a");
        // Without a native id yet, a conversation is keyed by its placeholder id.
        let untitled = find(&rows, Provider::Claude, &format!("live-{}", fresh.0));
        assert_eq!(untitled.kind, RowKind::Owned(fresh));
        assert_eq!(untitled.status, RowStatus::NeedsInput);
        assert_eq!(
            (untitled.title.as_str(), untitled.cwd.as_str()),
            ("", "/w/new")
        );
        assert!(!rows.iter().any(|row| row.kind == RowKind::Owned(blank)));

        let terminal = find(&rows, Provider::Claude, "c-2");
        assert_eq!(terminal.kind, RowKind::External(Place::Terminal));
        assert_eq!(terminal.status, RowStatus::Running);
        assert_eq!(terminal.title, "c-2 title");
        assert_eq!(terminal.updated, at(30));
        // Live sessions missing from the listing are still listed.
        let idle = find(&rows, Provider::Claude, "c-9");
        assert_eq!(
            (idle.kind, idle.status),
            (RowKind::External(Place::Unknown), RowStatus::Done)
        );
        assert_eq!((idle.title.as_str(), idle.cwd.as_str()), ("", "/w/c"));
        assert_eq!(idle.updated, at(100));
        let held = find(&rows, Provider::Codex, "t-3");
        assert_eq!(
            (held.kind, held.status),
            (RowKind::External(Place::Unknown), RowStatus::Running)
        );
        assert_eq!(
            held.cwd, "/w/b",
            "Codex locks name no cwd; the listing does"
        );
        let unlisted = find(&rows, Provider::Codex, "t-8");
        assert_eq!(
            (unlisted.kind, unlisted.status),
            (RowKind::External(Place::Unknown), RowStatus::ToReview)
        );
        assert_eq!(unlisted.cwd, "");

        let archived = find(&rows, Provider::Claude, "t-1");
        assert_eq!(
            (archived.kind, archived.status),
            (RowKind::Ended, RowStatus::Archived)
        );
        let review = find(&rows, Provider::Codex, "t-4");
        assert_eq!(
            (review.kind, review.status),
            (RowKind::Ended, RowStatus::ToReview)
        );
        assert_eq!(review.updated, at(6));
    }

    #[test]
    fn terminal_waiting_on_the_user_needs_input() {
        let history = [
            saved(Provider::Claude, "c-1", "/w/a", 10),
            saved(Provider::Claude, "c-2", "/w/a", 20),
        ];
        let waiting = |id: &str| ClaudeLive {
            waiting: true,
            ..claude(id, "/w/a", false)
        };
        // A permission prompt is open in one of c-1's two processes, while the other works.
        let live = LiveSnapshot {
            agy_present: Default::default(),
            agy_running: Default::default(),
            claude: vec![
                claude("c-1", "/w/a", true),
                waiting("c-1"),
                claude("c-2", "/w/a", true),
            ],
            codex: Vec::new(),
        };
        let rows = rows(
            &history,
            &[] as &[crate::agent_chat::Conversation],
            &live,
            &DaemonSnapshot::default(),
            &Marks::default(),
            &HashMap::new(),
            at(100),
        );
        let status = |id| find(&rows, Provider::Claude, id).status;
        assert_eq!(status("c-1"), RowStatus::NeedsInput);
        assert_eq!(status("c-2"), RowStatus::Running);
    }

    #[test]
    fn own_sessions_running_elsewhere_show_as_running() {
        let history = [
            saved(Provider::Claude, "c-1", "/w/a", 10),
            saved(Provider::Codex, "t-1", "/w/a", 20),
            saved(Provider::Codex, "t-2", "/w/a", 30),
            saved(Provider::Claude, "c-3", "/w/a", 40),
        ];
        // Opened from history; meerkat runs none of them now.
        let mut chat = Chat::default();
        let [claude_turn, codex_turn, archived, asking] = [0, 1, 2, 3]
            .map(|i| chat.open_history(history[i].provider, &history[i], Transcript::default()));
        chat.sessions[asking.0].fork_offer = true;
        // A terminal runs a turn in each, as can meerkat's own process.
        let live = LiveSnapshot {
            agy_present: Default::default(),
            agy_running: Default::default(),
            claude: vec![claude("c-1", "/w/a", true), claude("c-3", "/w/a", true)],
            codex: vec![codex("t-1", true), codex("t-2", true)],
        };
        let marks = Marks {
            managed: Default::default(),
            unread: [key(Provider::Claude, "c-1")].into(),
            archived: [key(Provider::Codex, "t-2")].into(),
        };
        let rows = rows(
            &history,
            &chat.sessions,
            &live,
            &DaemonSnapshot::default(),
            &marks,
            &HashMap::new(),
            at(100),
        );
        assert_eq!(rows.len(), 4, "{rows:#?}");
        let status = |provider, id| {
            let row = find(&rows, provider, id);
            (row.kind, row.status)
        };
        assert_eq!(
            status(Provider::Claude, "c-1"),
            (RowKind::Owned(claude_turn), RowStatus::Running)
        );
        assert_eq!(
            status(Provider::Codex, "t-1"),
            (RowKind::Owned(codex_turn), RowStatus::Running)
        );
        assert_eq!(
            status(Provider::Codex, "t-2"),
            (RowKind::Owned(archived), RowStatus::Archived)
        );
        assert_eq!(
            status(Provider::Claude, "c-3"),
            (RowKind::Owned(asking), RowStatus::NeedsInput)
        );
        assert!(
            !rows
                .iter()
                .any(|row| matches!(row.kind, RowKind::External(_)))
        );
    }

    #[test]
    fn terminal_that_has_sent_nothing_has_no_row() {
        let live = LiveSnapshot {
            agy_present: Default::default(),
            agy_running: Default::default(),
            claude: vec![
                ClaudeLive {
                    unsent: true,
                    ..claude("c-1", "/w/a", false)
                },
                claude("c-2", "/w/a", false),
            ],
            codex: vec![
                CodexLive {
                    unsent: true,
                    ..codex("t-1", false)
                },
                codex("t-2", false),
            ],
        };
        // A listing may name them before their first prompt: a long transcript the listing
        // does not read through.
        let rows = rows(
            &[
                saved(Provider::Codex, "t-1", "/w/a", 10),
                saved(Provider::Claude, "c-1", "/w/a", 10),
            ],
            &[] as &[crate::agent_chat::Conversation],
            &live,
            &connected(vec![thread("t-1", "/w/a", ThreadStatus::Idle)]),
            &Marks::default(),
            &HashMap::new(),
            at(100),
        );
        let keys: Vec<_> = rows.iter().map(|row| &row.key).collect();
        assert_eq!(keys.len(), 2);
        assert!(keys.contains(&&key(Provider::Claude, "c-2")));
        assert!(keys.contains(&&key(Provider::Codex, "t-2")));
    }

    #[test]
    fn own_processes_are_not_shown_as_running_elsewhere() {
        let history = [
            saved(Provider::Claude, "c-1", "/w/a", 10),
            saved(Provider::Codex, "t-1", "/w/a", 20),
        ];
        let mut chat = Chat::default();
        // meerkat's own Claude process registers its session; its Codex worker holds the lock.
        let mine = chat.new_session(Provider::Claude, "/w/a".into());
        chat.sessions[mine.0].started = true;
        chat.sessions[mine.0].native_id = Some("c-1".into());
        chat.sessions[mine.0].busy = true;
        let resumed = chat.open_history(Provider::Codex, &history[1], Transcript::default());
        let live = LiveSnapshot {
            agy_present: Default::default(),
            agy_running: Default::default(),
            claude: vec![claude("c-1", "/w/a", true)],
            codex: vec![codex("t-1", false)],
        };
        let rows = rows(
            &history,
            &chat.sessions,
            &live,
            &DaemonSnapshot::default(),
            &Marks::default(),
            &HashMap::new(),
            at(100),
        );
        assert_eq!(rows.len(), 2, "{rows:#?}");
        let claude = find(&rows, Provider::Claude, "c-1");
        assert_eq!(
            (claude.kind, claude.status),
            (RowKind::Owned(mine), RowStatus::Running)
        );
        let codex = find(&rows, Provider::Codex, "t-1");
        assert_eq!(
            (codex.kind, codex.status),
            (RowKind::Owned(resumed), RowStatus::Done)
        );
        assert!(
            !rows
                .iter()
                .any(|row| matches!(row.kind, RowKind::External(_)))
        );
    }

    fn thread(id: &str, cwd: &str, status: ThreadStatus) -> DaemonThread {
        DaemonThread {
            originator: None,
            id: id.into(),
            cwd: cwd.into(),
            path: None,
            preview: format!("{id} preview"),
            status,
        }
    }

    fn connected(threads: Vec<DaemonThread>) -> DaemonSnapshot {
        DaemonSnapshot {
            connected: true,
            threads,
        }
    }

    const ASKS: ThreadStatus = ThreadStatus::Active {
        approval: true,
        input: false,
    };
    const QUESTION: ThreadStatus = ThreadStatus::Active {
        approval: false,
        input: true,
    };
    const ACTIVE: ThreadStatus = ThreadStatus::Active {
        approval: false,
        input: false,
    };

    #[test]
    fn daemon_threads_list_as_shared_and_take_their_status() {
        let history = [
            saved(Provider::Codex, "t-1", "/w/listed", 10),
            saved(Provider::Codex, "t-4", "/w/a", 40),
        ];
        let daemon = connected(vec![
            thread("t-1", "/w/a", ASKS),
            thread("t-2", "/w/b", QUESTION),
            thread("t-3", "/w/b", ACTIVE),
            thread("t-4", "/w/a", ThreadStatus::Idle),
            thread("t-5", "/w/c", ThreadStatus::Idle),
            thread("t-6", "/w/c", ThreadStatus::SystemError),
            thread("t-7", "/w/c", ASKS),
        ]);
        // The daemon holds their writer locks, as the scan sees; its word on them wins.
        let live = LiveSnapshot {
            agy_present: Default::default(),
            agy_running: Default::default(),
            claude: Vec::new(),
            codex: vec![codex("t-1", false), codex("t-4", true)],
        };
        let marks = Marks {
            managed: Default::default(),
            unread: [key(Provider::Codex, "t-5")].into(),
            archived: [key(Provider::Codex, "t-7")].into(),
        };
        let rows = rows(
            &history,
            &[] as &[crate::agent_chat::Conversation],
            &live,
            &daemon,
            &marks,
            &HashMap::new(),
            at(100),
        );
        assert_eq!(rows.len(), 7, "{rows:#?}");
        assert!(
            rows.iter().all(|row| row.kind == RowKind::Shared),
            "{rows:#?}"
        );
        let status = |id| find(&rows, Provider::Codex, id).status;
        assert_eq!(status("t-1"), RowStatus::NeedsInput, "waiting on approval");
        assert_eq!(status("t-2"), RowStatus::NeedsInput, "waiting on an answer");
        assert_eq!(status("t-3"), RowStatus::Running);
        assert_eq!(status("t-4"), RowStatus::Done, "idle on the daemon");
        assert_eq!(status("t-5"), RowStatus::ToReview);
        assert_eq!(status("t-6"), RowStatus::Done);
        assert_eq!(status("t-7"), RowStatus::Archived);

        // Titled as listed, else by its preview; in the daemon's cwd.
        let listed = find(&rows, Provider::Codex, "t-1");
        assert_eq!(
            (listed.title.as_str(), listed.cwd.as_str(), listed.updated),
            ("t-1 title", "/w/a", at(10))
        );
        let unlisted = find(&rows, Provider::Codex, "t-2");
        assert_eq!(
            (
                unlisted.title.as_str(),
                unlisted.cwd.as_str(),
                unlisted.updated
            ),
            ("t-2 preview", "/w/b", at(100))
        );
    }

    #[test]
    fn own_daemon_thread_stays_owned_and_shows_daemon_status() {
        let ids = ["t-1", "t-2", "t-3", "t-4", "t-5"];
        let history = ids.map(|id| saved(Provider::Codex, id, "/w/a", 10));
        // Opened from history: meerkat let each go, or runs a turn in it.
        let mut chat = Chat::default();
        let [question, active, asks, idle, busy] = [0, 1, 2, 3, 4]
            .map(|i| chat.open_history(Provider::Codex, &history[i], Transcript::default()));
        chat.sessions[asks.0].busy = true;
        chat.sessions[busy.0].busy = true;
        let daemon = connected(vec![
            thread("t-1", "/w/a", QUESTION),
            thread("t-2", "/w/a", ACTIVE),
            // An approval meerkat does not show: the terminal's.
            thread("t-3", "/w/a", ASKS),
            thread("t-4", "/w/a", ThreadStatus::Idle),
            thread("t-5", "/w/a", ThreadStatus::Idle),
        ]);
        let live = LiveSnapshot {
            agy_present: Default::default(),
            agy_running: Default::default(),
            claude: Vec::new(),
            codex: ids.iter().map(|id| codex(id, false)).collect(),
        };
        let rows = rows(
            &history,
            &chat.sessions,
            &live,
            &daemon,
            &Marks::default(),
            &HashMap::new(),
            at(100),
        );
        assert_eq!(rows.len(), 5, "{rows:#?}");
        let status = |id| {
            let row = find(&rows, Provider::Codex, id);
            (row.kind, row.status)
        };
        assert_eq!(
            status("t-1"),
            (RowKind::Owned(question), RowStatus::NeedsInput)
        );
        assert_eq!(status("t-2"), (RowKind::Owned(active), RowStatus::Running));
        assert_eq!(status("t-3"), (RowKind::Owned(asks), RowStatus::NeedsInput));
        assert_eq!(status("t-4"), (RowKind::Owned(idle), RowStatus::Done));
        assert_eq!(status("t-5"), (RowKind::Owned(busy), RowStatus::Running));
    }
}

/// Discovery against the real CLIs; run with `cargo test -p meerkat-host --lib -- --ignored live_`.
#[cfg(test)]
mod live {
    use super::*;
    use crate::{
        agent_history::root,
        live::{Place, scan},
        runtime::{Provider, RuntimeResolver, login_env},
    };
    use std::{
        io::{BufRead, BufReader, Write},
        path::PathBuf,
        process::{Child, Command, Stdio},
        sync::mpsc::{Receiver, channel},
        time::{Duration, Instant},
    };

    /// Kills and reaps the child however the test ends, so a failed assertion or timeout
    /// never leaves a real CLI running.
    struct Guard(Child);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn install_login_env() {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
        let env = login_env::capture(std::path::Path::new(&shell), Duration::from_secs(10))
            .expect("capture the login environment");
        login_env::install(env);
    }

    /// The runtime the app would use for `provider`.
    fn executable(provider: Provider) -> PathBuf {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(RuntimeResolver::default().resolve_cached(provider, None, None))
            .unwrap_or_else(|e| panic!("find a {provider:?} runtime (installed?): {e:?}"))
            .executable
    }

    fn current_rows(key: &Key) -> Vec<Row> {
        let live = scan(
            &root(Provider::Claude).expect("claude root"),
            &root(Provider::Codex).expect("codex root"),
        );
        rows(
            &[],
            &[] as &[crate::agent_chat::Conversation],
            &live,
            &DaemonSnapshot::default(),
            &Marks::default(),
            &HashMap::new(),
            SystemTime::now(),
        )
        .into_iter()
        .filter(|row| &row.key == key)
        .collect()
    }

    /// Polls until the rows for `key` satisfy `ok`, every 200 ms for up to `limit`.
    fn wait_rows(key: &Key, limit: Duration, ok: impl Fn(&[Row]) -> bool) -> Vec<Row> {
        let deadline = Instant::now() + limit;
        loop {
            let found = current_rows(key);
            if ok(&found) || Instant::now() >= deadline {
                return found;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// Reads the child's stdout lines on a thread so waiting on them can time out.
    fn lines(child: &mut Child) -> Receiver<String> {
        let out = child.stdout.take().expect("piped stdout");
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        rx
    }

    #[test]
    #[ignore = "real Claude Code; uses the user's login"]
    fn live_discovers_a_running_claude_session_as_external() {
        install_login_env();
        let project = crate::live_test::Project::new();
        let cwd = project.cwd.clone();
        let claude = executable(Provider::Claude);
        let mut command = Command::new(&claude);
        command
            .args([
                "-p",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
            ])
            .current_dir(&cwd)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (key, value) in login_env::current().iter() {
            if !key.to_string_lossy().starts_with("CLAUDE") {
                command.env(key, value);
            }
        }
        let mut child = Guard(
            command
                .spawn()
                .unwrap_or_else(|e| panic!("start {}: {e}", claude.display())),
        );
        let mut stdin = child.0.stdin.take();
        let _stdout = lines(&mut child.0);
        let pid = child.0.id();

        // Its registry entry names the session; match the entry of this very pid.
        let claude_root = root(Provider::Claude).unwrap();
        let codex_root = root(Provider::Codex).unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        let id = loop {
            let live = scan(&claude_root, &codex_root);
            if let Some(found) = live.claude.iter().find(|c| c.pid == pid) {
                break found.session_id.clone();
            }
            assert!(
                Instant::now() < deadline,
                "claude pid {pid} never registered in {}/sessions (logged in? CLI changed?)",
                claude_root.display()
            );
            std::thread::sleep(Duration::from_millis(200));
        };
        println!("claude pid {pid} registered session {id}");
        let key = (Provider::Claude, id);
        // Nothing sent yet: no transcript is saved and the session has no row.
        let early = wait_rows(&key, Duration::from_secs(2), |r| !r.is_empty());
        assert!(
            early.is_empty(),
            "listed before anything was sent: {early:#?}"
        );
        // The first prompt saves it under the registered id; once its turn ends it idles.
        let prompt = serde_json::json!({"type": "user", "message": {"role": "user", "content": "Reply with just OK."}});
        let input = stdin.as_mut().expect("piped stdin");
        writeln!(input, "{prompt}").expect("write to claude");
        input.flush().unwrap();
        let found = wait_rows(&key, Duration::from_secs(120), |r| {
            r.first().is_some_and(|row| row.status == RowStatus::Done)
        });
        assert_eq!(found.len(), 1, "{found:#?}");
        assert_eq!(found[0].kind, RowKind::External(Place::Unknown));
        assert_eq!(found[0].status, RowStatus::Done, "idle, not running");
        assert_eq!(found[0].cwd, cwd.to_string_lossy());

        // Closing stdin ends the process and removes its registry entry.
        stdin.take();
        let deadline = Instant::now() + Duration::from_secs(30);
        while child.0.try_wait().expect("poll claude").is_none() {
            assert!(
                Instant::now() < deadline,
                "claude did not exit after stdin closed"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        let gone = wait_rows(&key, Duration::from_secs(15), |r| r.is_empty());
        println!("exited on stdin close; rows after exit: {}", gone.len());
        assert!(gone.is_empty(), "still listed after exit: {gone:#?}");
    }

    fn send(stdin: &mut std::process::ChildStdin, value: serde_json::Value) {
        writeln!(stdin, "{value}").expect("write to codex app-server");
        stdin.flush().unwrap();
    }

    /// Waits for the response to request `id`, returning its `result`.
    fn response(rx: &Receiver<String>, id: u64, limit: Duration) -> serde_json::Value {
        let deadline = Instant::now() + limit;
        loop {
            let left = deadline
                .checked_duration_since(Instant::now())
                .unwrap_or_else(|| panic!("timed out waiting for response {id}"));
            let line = rx
                .recv_timeout(left)
                .unwrap_or_else(|e| panic!("codex app-server ended or timed out ({id}): {e}"));
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&line) else {
                continue;
            };
            if value["id"] == id && value.get("method").is_none() {
                assert!(value.get("error").is_none(), "request {id}: {value}");
                return value["result"].clone();
            }
        }
    }

    #[test]
    #[ignore = "real Codex; uses the user's login"]
    fn live_codex_unsent_held_thread_stays_hidden() {
        use serde_json::json;
        install_login_env();
        let project = crate::live_test::Project::new();
        let cwd = project.cwd.clone();
        let codex = executable(Provider::Codex);
        let mut command = Command::new(&codex);
        command
            .arg("app-server")
            .current_dir(&cwd)
            .env_clear()
            .envs(login_env::current().iter())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = Guard(
            command
                .spawn()
                .unwrap_or_else(|e| panic!("start {}: {e}", codex.display())),
        );
        let mut stdin = child.0.stdin.take().expect("piped stdin");
        let rx = lines(&mut child.0);
        let wait = Duration::from_secs(30);

        send(
            &mut stdin,
            json!({"id": 1, "method": "initialize", "params": {"clientInfo": {"name": "meerkat-live-test", "title": "Meerkat live test", "version": "0"}}}),
        );
        response(&rx, 1, wait);
        send(&mut stdin, json!({"method": "initialized", "params": {}}));
        send(
            &mut stdin,
            json!({"id": 2, "method": "thread/start", "params": {"cwd": cwd.to_string_lossy()}}),
        );
        let started = response(&rx, 2, wait);
        let thread = started["thread"]["id"]
            .as_str()
            .unwrap_or_else(|| panic!("no thread id in {started}"))
            .to_owned();
        println!("codex thread {thread} started");
        // Codex takes the writer lock at thread/start, before there is a conversation.
        let key = (Provider::Codex, thread.clone());
        let held = wait_rows(&key, Duration::from_secs(2), |r| !r.is_empty());
        assert!(
            held.is_empty(),
            "an unsent thread must stay hidden: {held:#?}"
        );

        // Killing the process releases the flock.
        let _ = child.0.kill();
        let _ = child.0.wait();
        let gone = wait_rows(&key, Duration::from_secs(15), |r| r.is_empty());
        println!("rows after the process was killed: {}", gone.len());
        assert!(gone.is_empty(), "still held after exit: {gone:#?}");
    }

    /// The row of `key` with the daemon as `snapshot` says and the live info as now.
    fn shown(key: &Key, snapshot: &DaemonSnapshot) -> Option<Row> {
        let live = scan(
            &root(Provider::Claude).expect("claude root"),
            &root(Provider::Codex).expect("codex root"),
        );
        let now = SystemTime::now();
        let rows = rows(
            &[],
            &[] as &[crate::agent_chat::Conversation],
            &live,
            snapshot,
            &Marks::default(),
            &HashMap::new(),
            now,
        );
        let mut found = rows.into_iter().filter(|row| &row.key == key);
        let row = found.next();
        assert!(found.next().is_none(), "one row per key");
        row
    }

    /// Runs a turn of `prompt` as `client`, then follows the daemon's snapshots until the
    /// row of `key` is listed and done. Returns the turn's end status, how each snapshot
    /// meanwhile showed the row, in order (`None`: not listed), and the last snapshot.
    fn turn_seen(
        runtime: &tokio::runtime::Runtime,
        (client, events): (&codex_app_server::Client, &mut codex_app_server::Events),
        snapshots: &Receiver<DaemonSnapshot>,
        key: &Key,
        prompt: &str,
    ) -> (String, Vec<Option<(RowKind, RowStatus)>>, DaemonSnapshot) {
        use codex_app_server::Event;
        let mut seen = Vec::new();
        let mut last = DaemonSnapshot::default();
        let take = |seen: &mut Vec<_>, last: &mut DaemonSnapshot, snapshot: DaemonSnapshot| {
            assert!(snapshot.connected, "the daemon connection ended");
            seen.push(shown(key, &snapshot).map(|row| (row.kind, row.status)));
            *last = snapshot;
        };
        let status = runtime.block_on(async {
            client.send_text(prompt.into()).await.expect("turn/start");
            loop {
                let event = tokio::time::timeout(Duration::from_secs(120), events.recv())
                    .await
                    .expect("the turn did not end within 120 s")
                    .expect("the daemon connection ended");
                while let Ok(snapshot) = snapshots.try_recv() {
                    take(&mut seen, &mut last, snapshot);
                }
                match event {
                    Event::Message(m) if m["method"] == "turn/completed" => {
                        break m["params"]["turn"]["status"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned();
                    }
                    Event::Fault(error) => panic!("the client failed: {error:?}"),
                    Event::Closed(exit) => panic!("the client was closed: {exit:?}"),
                    _ => {}
                }
            }
        });
        let deadline = Instant::now() + Duration::from_secs(15);
        while seen.last() != Some(&Some((RowKind::Shared, RowStatus::Done))) {
            let left = deadline
                .checked_duration_since(Instant::now())
                .unwrap_or_else(|| panic!("never listed as done after the turn: {seen:?}"));
            let snapshot = snapshots.recv_timeout(left).expect("a daemon snapshot");
            take(&mut seen, &mut last, snapshot);
        }
        (status, seen, last)
    }

    #[test]
    #[ignore = "real Codex daemon, already running; uses the user's login"]
    fn live_daemon_thread_is_listed_as_shared_with_status() {
        use codex_app_server::{CliOptions, Client, Transport};
        install_login_env();
        let project = crate::live_test::Project::new();
        let cwd = project.cwd.clone();
        let socket = crate::live_test::require_daemon();
        let codex_root = root(Provider::Codex).unwrap();
        let (tx, snapshots) = channel();
        let _watcher = crate::daemon::watch_daemon(codex_root.clone(), move |snapshot| {
            let _ = tx.send(snapshot);
        })
        .expect("watch the daemon");
        let first = snapshots
            .recv_timeout(Duration::from_secs(10))
            .expect("the watcher reports the daemon");
        assert!(first.connected, "{first:?}");

        // Another client of the daemon, as a terminal's TUI is, starts a thread there.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut options = CliOptions::new(PathBuf::new(), cwd.clone(), codex_root);
        options.transport = Transport::Daemon(socket);
        let (client, mut events) = runtime
            .block_on(Client::connect(options))
            .expect("start a thread on the daemon");
        let thread = client.thread_id().to_owned();
        println!("THREAD {thread}");
        let key = (Provider::Codex, thread.clone());
        let prompt = "Reply with the single word: ok";

        // Its rollout is first written in its first turn: only then can another client
        // join it, and only then is it listed, from the next status the daemon reports
        // (so far the turn's start: even the first turn showed running; not relied on).
        let (status, seen, last) =
            turn_seen(&runtime, (&client, &mut events), &snapshots, &key, prompt);
        println!("first turn {status}; the row in each snapshot: {seen:?}");
        assert_eq!(status, "completed");
        let row = shown(&key, &last).expect("listed");
        assert_eq!(row.cwd, cwd.to_string_lossy(), "{row:?}");

        // Listed now: the row shows the daemon's status, running during the turn.
        let (status, seen, mut last) =
            turn_seen(&runtime, (&client, &mut events), &snapshots, &key, prompt);
        println!("second turn {status}; the row in each snapshot: {seen:?}");
        assert_eq!(status, "completed");
        let running = seen
            .iter()
            .position(|row| *row == Some((RowKind::Shared, RowStatus::Running)))
            .unwrap_or_else(|| panic!("never shown running during the turn: {seen:?}"));
        assert!(
            seen[running..].contains(&Some((RowKind::Shared, RowStatus::Done))),
            "{seen:?}"
        );

        // The client leaves; the daemon keeps the thread loaded, still listed to join.
        runtime.block_on(client.close()).expect("leave the thread");
        drop(events);
        std::thread::sleep(Duration::from_secs(2));
        if let Some(snapshot) = snapshots.try_iter().last() {
            last = snapshot;
        }
        let row = shown(&key, &last).map(|row| (row.kind, row.status));
        println!("after the client left: {row:?}");
        assert_eq!(row, Some((RowKind::Shared, RowStatus::Done)));
    }
}

#[cfg(test)]
mod missing_codex_title_regressions {
    use super::*;
    use crate::{
        agent_history::{Origin, Session},
        live::CodexLive,
        runtime::Provider,
    };
    #[test]
    fn unlisted_live_codex_uses_rollout_metadata_and_unknown_ids_stay_distinguishable() {
        let updated = std::time::UNIX_EPOCH + std::time::Duration::from_secs(5);
        let live = LiveSnapshot {
            agy_present: Default::default(),
            agy_running: Default::default(),
            claude: vec![],
            codex: vec![
                CodexLive {
                    thread_id: "with-title".into(),
                    running: false,
                    rollout: None,
                    session: Some(Session {
                        provider: Provider::Codex,
                        id: "with-title".into(),
                        title: "Real prompt".into(),
                        cwd: "/project".into(),
                        source: None,
                        source_raw: None,
                        origin: Origin::File("/known".into()),
                        updated,
                    }),
                    ..Default::default()
                },
                CodexLive {
                    thread_id: "unknown-123".into(),
                    running: false,
                    rollout: None,
                    session: None,
                    ..Default::default()
                },
            ],
        };
        let rows = rows(
            &[],
            &[] as &[crate::agent_chat::Conversation],
            &live,
            &DaemonSnapshot::default(),
            &Marks::default(),
            &HashMap::new(),
            std::time::SystemTime::now(),
        );
        let known = rows.iter().find(|r| r.key.1 == "with-title").unwrap();
        assert_eq!(known.title, "Real prompt");
        assert_eq!(known.cwd, "/project");
        assert_eq!(known.updated, updated);
        let unknown = rows.iter().find(|r| r.key.1 == "unknown-123").unwrap();
        assert!(unknown.title.contains("unknown"));
    }
}

#[cfg(test)]
mod owned_native_title_regressions {
    use super::*;
    use crate::{
        agent_history::{Origin, Session, Transcript},
        runtime::Provider,
    };

    #[test]
    fn owned_codex_row_uses_newer_native_title_from_history() {
        let now = SystemTime::now();
        let owned = Session {
            provider: Provider::Codex,
            id: "thread-1".into(),
            title: "新会话".into(),
            cwd: "/project".into(),
            source: None,
            source_raw: None,
            origin: Origin::AppServer,
            updated: now,
        };
        let listed = Session {
            title: "解释移动端会话标题延迟".into(),
            source: None,
            source_raw: None,
            origin: Origin::File("/history".into()),
            ..owned.clone()
        };
        let mut chat = crate::agent_chat::Chat::default();
        chat.open_history(Provider::Codex, &owned, Transcript::default());

        let rows = rows(
            &[listed],
            &chat.sessions,
            &LiveSnapshot::default(),
            &DaemonSnapshot::default(),
            &Marks::default(),
            &HashMap::new(),
            now,
        );

        let row = rows
            .iter()
            .find(|row| row.key == (Provider::Codex, "thread-1".into()))
            .unwrap();
        assert_eq!(row.title, "解释移动端会话标题延迟");
    }

    #[test]
    fn owned_row_keeps_its_title_when_the_listing_found_none() {
        let now = SystemTime::now();
        let id = "e4514251-5f11-4aa0-a1b9-3b653bfcda73";
        let owned = Session {
            provider: Provider::Claude,
            id: id.into(),
            title: "插入的图片点击查看时需要支持显示图片序列".into(),
            cwd: "/project".into(),
            source: None,
            source_raw: None,
            origin: Origin::File("/history".into()),
            updated: now,
        };
        // The listing names a session whose title it could not read by its ID.
        let listed = Session {
            title: id.into(),
            ..owned.clone()
        };
        let mut chat = crate::agent_chat::Chat::default();
        chat.open_history(Provider::Claude, &owned, Transcript::default());

        let rows = rows(
            &[listed],
            &chat.sessions,
            &LiveSnapshot::default(),
            &DaemonSnapshot::default(),
            &Marks::default(),
            &HashMap::new(),
            now,
        );

        let row = rows
            .iter()
            .find(|row| row.key == (Provider::Claude, id.into()))
            .unwrap();
        assert_eq!(row.title, "插入的图片点击查看时需要支持显示图片序列");
    }
}
