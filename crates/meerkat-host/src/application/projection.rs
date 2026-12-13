//! What protocol clients read of the Host, built on demand from what it holds and never
//! from, or into, what a client looks at: the desktop snapshot in bounded pages, and each
//! conversation's queue at the revision its changes must name.
//!
//! Sessions use the same rows, states and capabilities as the phone's catalog, so a
//! desktop and a phone never disagree on what a session allows; the phone's own
//! projection keeps its trimming rules.

use super::{ConnectionId, failure};
use crate::host_core::HostCore;
use crate::session_list::{RowKind, RowStatus};
use meerkat_protocol::v1 as pb;
use meerkat_protocol::view::{
    self as wire, AttentionItem, AttentionKind, ClientReplyPayload, DesktopProject,
    DesktopSnapshot, DirectoryClass, HistoryGroup, HistoryPreview, HistoryQuery, HistoryScope,
    HistorySessionFilter, MAX_DESKTOP_PAGE_ITEMS, NoticeLocation, OperationFailure,
    ProjectAvailability, QueuePage, QueuedInput, SessionAddress, SessionCapabilities,
    SessionOriginKind, SessionPresentation, SessionState, SessionSummary, WorktreeAvailability,
};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::Path;

/// A page cursor bound to the resource's revision: `<kind>:<revision>:<offset>`.
pub(crate) fn page_cursor(kind: &str, revision: u64, offset: usize) -> String {
    format!("{kind}:{revision}:{offset}")
}

/// Where a page starts; a cursor from another revision would mix two versions and is
/// refused, the client reading from the start again.
pub(crate) fn page_offset(
    cursor: Option<&str>,
    kind: &str,
    revision: u64,
) -> Result<usize, ClientReplyPayload> {
    let Some(cursor) = cursor else {
        return Ok(0);
    };
    let mut parts = cursor.splitn(3, ':');
    let (Some(k), Some(r), Some(o)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(failure(
            "invalid_cursor",
            "This cursor is not one of this Host's",
        ));
    };
    let (Ok(r), Ok(offset)) = (r.parse::<u64>(), o.parse::<usize>()) else {
        return Err(failure(
            "invalid_cursor",
            "This cursor is not one of this Host's",
        ));
    };
    if k != kind {
        return Err(failure("invalid_cursor", "This cursor is for another list"));
    }
    if r != revision {
        return Err(failure(
            "cursor_stale",
            "The list changed; read it from the start",
        ));
    }
    Ok(offset)
}

/// The ID clients know a listed project by: its path as the project list keeps it. Stable
/// while it stays listed and across Host runs, the same in every resource; `Remove` and
/// `Create` name a project by it.
pub(crate) fn project_id(path: &str) -> String {
    path.to_owned()
}

fn wire_provider(provider: crate::runtime::Provider) -> wire::Provider {
    match provider {
        crate::runtime::Provider::Claude => wire::Provider::Claude,
        crate::runtime::Provider::Antigravity => wire::Provider::Antigravity,
        crate::runtime::Provider::Codex => wire::Provider::Codex,
    }
}

fn unix_ms(t: std::time::SystemTime) -> i64 {
    t.duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn pb_failure(failure: pb::Failure) -> OperationFailure {
    OperationFailure {
        code: failure.code,
        message: failure.message,
    }
}

use meerkat_protocol::view::SessionSourceFilter;

impl HostCore {
    /// One page of the desktop snapshot. The first page also carries the projects, the
    /// pending attention and, for an owner, the settings.
    pub(crate) fn desktop_snapshot(
        &self,
        connection: ConnectionId,
        cursor: Option<String>,
        limit: u32,
        filter: SessionSourceFilter,
    ) -> ClientReplyPayload {
        self.desktop_snapshot_query(connection, cursor, limit, filter, None)
    }

    pub(crate) fn desktop_snapshot_query(
        &self,
        connection: ConnectionId,
        cursor: Option<String>,
        limit: u32,
        filter: SessionSourceFilter,
        history: Option<HistoryQuery>,
    ) -> ClientReplyPayload {
        let now = std::time::SystemTime::now();
        let mut rows = self.session_rows(now);
        rows.retain(|row| filter.includes(row.source));
        rows.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.key.cmp(&b.key)));
        let mut revision = self.snapshot_revision(filter);
        let mut history_groups = Vec::new();
        let mut history_has_more = false;
        if let Some(query) = history {
            let projects = self.desktop_projects();
            (history_groups, history_has_more) =
                self.apply_history_query(&mut rows, &projects, &query, unix_ms(now), filter);
            revision = super::sessions::fingerprint((
                revision,
                query,
                &history_groups,
                history_has_more,
                rows.iter().map(|row| &row.key).collect::<Vec<_>>(),
            ));
        }
        let offset = match page_offset(cursor.as_deref(), "s", revision) {
            Ok(offset) => offset,
            Err(reply) => return reply,
        };
        let owner = self
            .clients
            .get(connection)
            .is_some_and(|c| c.context.principal.is_owner());
        let limit = limit.min(MAX_DESKTOP_PAGE_ITEMS) as usize;
        let end = rows.len().min(offset.saturating_add(limit));
        let sessions: Vec<SessionSummary> = rows
            .get(offset..end)
            .unwrap_or_default()
            .iter()
            .map(|row| self.session_summary(row))
            .collect();
        let first = offset == 0;
        ClientReplyPayload::Snapshot(Box::new(DesktopSnapshot {
            identity: self.identity(),
            revision,
            projects: if first {
                self.desktop_projects()
            } else {
                Vec::new()
            },
            attention: if first {
                self.desktop_attention(filter)
            } else {
                Vec::new()
            },
            settings: (first && owner).then(|| self.settings_snapshot()),
            next_cursor: (end < rows.len() && !sessions.is_empty())
                .then(|| page_cursor("s", revision, end)),
            sessions,
            history_groups: if first { history_groups } else { Vec::new() },
            history_has_more: first && history_has_more,
        }))
    }

    fn apply_history_query(
        &self,
        rows: &mut Vec<crate::session_list::Row>,
        projects: &[DesktopProject],
        query: &HistoryQuery,
        now_ms: i64,
        filter: SessionSourceFilter,
    ) -> (Vec<HistoryGroup>, bool) {
        let names: HashMap<_, _> = projects
            .iter()
            .map(|p| (p.id.as_str(), p.name.to_lowercase()))
            .collect();
        let attention = self.desktop_attention(filter);
        let include: HashSet<_> = query
            .include_sessions
            .iter()
            .chain(attention.iter().map(|notice| &notice.session))
            .map(|address| (address.provider, address.session_id.as_str()))
            .collect();
        let mut any_project = Vec::new();
        let mut unassigned = Vec::new();
        let mut by_project = HashMap::<_, Vec<_>>::new();
        for slice in &query.slices {
            let terms = slice
                .query
                .split_whitespace()
                .map(str::to_lowercase)
                .collect::<Vec<_>>();
            let request = (slice.status, terms, slice.max_sessions);
            match &slice.scope {
                HistoryScope::Any => any_project.push(request),
                HistoryScope::Unassigned => unassigned.push(request),
                HistoryScope::Project(project) => by_project
                    .entry(project.as_str())
                    .or_default()
                    .push(request),
            }
        }
        let mut positions = HashMap::new();
        let mut groups = Vec::<HistoryGroup>::new();
        let mut needs_latest = true;
        let mut needs_project = true;
        let mut needs_openable_project = true;
        let mut has_more = false;
        rows.retain(|row| {
            let summary = self.summary(row, false);
            let status = HistorySessionFilter::of(&summary);
            let mut preview = false;
            if query.status.matches(status) {
                let index = *positions
                    .entry(summary.project_id.clone())
                    .or_insert_with(|| {
                        groups.push(HistoryGroup {
                            project: summary.project_id.clone(),
                            total: 0,
                            preview: 0,
                        });
                        groups.len() - 1
                    });
                let group = &mut groups[index];
                group.total += 1;
                preview = match query.preview {
                    HistoryPreview::Recent(limit) => group.preview < u64::from(limit),
                    HistoryPreview::ActiveDays(days) => {
                        summary.updated_ms >= now_ms - i64::from(days) * 86_400_000
                    }
                };
                group.preview += u64::from(preview);
            }
            // Host switching and the default location of new sessions use these summaries.
            let latest =
                status != HistorySessionFilter::Archived && std::mem::take(&mut needs_latest);
            let latest_project = summary.project_id.is_some() && std::mem::take(&mut needs_project);
            let latest_openable_project = summary.project_id.is_some()
                && status != HistorySessionFilter::Archived
                && std::mem::take(&mut needs_openable_project);
            let retain = preview
                || latest
                || latest_openable_project
                || matches!(
                    status,
                    HistorySessionFilter::Running | HistorySessionFilter::NeedsInput
                )
                || latest_project
                || include.contains(&(
                    summary.address.provider,
                    summary.address.session_id.as_str(),
                ))
                || summary
                    .native_id
                    .as_ref()
                    .is_some_and(|id| include.contains(&(summary.address.provider, id.as_str())));
            let scoped = match summary.project_id.as_deref() {
                Some(project) => by_project
                    .get_mut(project)
                    .map_or(&mut [][..], Vec::as_mut_slice),
                None => unassigned.as_mut_slice(),
            };
            if scoped.is_empty() && any_project.is_empty() {
                return retain;
            }
            let mut title = if summary.title.is_empty() {
                "new thread 新会话".to_owned()
            } else {
                summary.title.to_lowercase()
            };
            if summary.presentation.as_ref().is_some_and(|p| p.forked) {
                title.push_str(" (fork)（fork）");
            }
            let name = summary
                .project_id
                .as_deref()
                .map_or("no project 未关联项目", |id| {
                    names.get(id).map_or(id, String::as_str)
                });
            let mut requested = false;
            for (filter, terms, remaining) in any_project.iter_mut().chain(scoped) {
                if filter.matches(status)
                    && terms
                        .iter()
                        .all(|term| title.contains(term) || name.contains(term))
                {
                    match remaining {
                        Some(0) => has_more = true,
                        Some(left) => {
                            *left -= 1;
                            requested = true;
                        }
                        None => requested = true,
                    }
                }
            }
            retain || requested
        });
        (groups, has_more)
    }

    /// The snapshot's revision: a fingerprint of all its pages show (every session's row,
    /// the projects, pending attention and settings), so it moves exactly when a client
    /// reading it would see a change, and a page cursor never mixes two versions. What a
    /// session the Host has not joined allows is left out (see `summary`): only the disk
    /// changes it, which no Host batch reports. Rows the Host has no date for count as
    /// undated, whatever time it is.
    pub(crate) fn snapshot_revision(&self, filter: SessionSourceFilter) -> u64 {
        let rows = self.session_rows(std::time::SystemTime::UNIX_EPOCH);
        let sessions: Vec<SessionSummary> = rows
            .iter()
            .filter(|row| filter.includes(row.source))
            .map(|row| self.summary(row, false))
            .collect();
        super::sessions::shown_fingerprint(&(
            filter,
            sessions,
            self.desktop_projects(),
            self.desktop_attention(filter),
            self.settings_snapshot(),
            // What decides a joinable session's capabilities in memory.
            &self.login_env,
            self.remote_inputs.len() >= 256,
        ))
    }

    /// The address protocol clients know conversation `index` by. A conversation opened from
    /// a native session is addressed by its native ID; one the Host started keeps its Host
    /// address after the Agent names its native session, so the key clients route drafts,
    /// caches and notices by never changes within a run. Both forms resolve to it.
    pub(crate) fn service_session_id(&self, index: usize) -> String {
        let chat = &self.agent_chat.sessions[index];
        match &chat.native_id {
            Some(native) if *native == chat.session.id => native.clone(),
            _ => format!("remote:{}:{}", self.remote_control_epoch, chat.session.id),
        }
    }

    /// [`service_session_id`](Self::service_session_id) of the conversation running
    /// `provider`'s native session `id`, else that native ID itself.
    pub(crate) fn service_address(
        &self,
        provider: crate::runtime::Provider,
        id: &str,
    ) -> SessionAddress {
        let session_id = match self.agent_chat.native(provider, id) {
            Some(index) => self.service_session_id(index),
            None => id.to_owned(),
        };
        SessionAddress {
            provider: wire_provider(provider),
            session_id,
        }
    }

    pub(super) fn session_summary(&self, row: &crate::session_list::Row) -> SessionSummary {
        self.summary(row, true)
    }

    /// `row` as clients read it. Without `probe`, what a session the Host has not joined
    /// allows is left out: finding it out looks at the disk (its folder, the native lock),
    /// which no Host event reports a change of, so a revision does without it.
    fn summary(&self, row: &crate::session_list::Row, probe: bool) -> SessionSummary {
        let provider = row.key.0;
        let (session_id, native_id, states, capabilities, closing, error) = match row.kind {
            RowKind::Owned(id) => {
                let index = id.0;
                let chat = &self.agent_chat.sessions[index];
                (
                    self.service_session_id(index),
                    chat.native_id.clone(),
                    self.owned_control_states(index),
                    self.owned_capabilities(index),
                    chat.closing(),
                    chat.shown_error().map(|error| OperationFailure {
                        code: error.code().into(),
                        message: error.text(crate::language::Locale::English),
                    }),
                )
            }
            _ => (
                row.key.1.clone(),
                Some(row.key.1.clone()),
                self.external_control_states(provider, &row.key.1, row.status),
                if probe {
                    self.external_capabilities(provider, &row.key.1, &row.cwd)
                } else {
                    pb::Capabilities::default()
                },
                false,
                None,
            ),
        };
        let read_only = states.read_only;
        // A read-only session offers nothing that would act on it.
        let acts = !read_only;
        SessionSummary {
            address: SessionAddress {
                provider: wire_provider(provider),
                session_id,
            },
            native_id,
            presentation: Some(self.presentation(row, read_only)),
            source: Some(row.source_info.clone()),
            title: row.title.clone(),
            cwd: row.cwd.clone(),
            project_id: self.project_of(&row.cwd),
            updated_ms: unix_ms(row.updated),
            state: SessionState {
                running: states.running,
                waiting_approval: states.needs_approval,
                waiting_input: states.needs_input,
                read_only,
                closing,
                archived: row.status == RowStatus::Archived,
                unread: row.status == RowStatus::ToReview,
                running_since_ms: states.running_since_ms,
                waiting_since_ms: states.waiting_since_ms,
                // Apart from `running`: a Fork and the turn's own state go by the turn alone.
                background: states.background,
            },
            capabilities: SessionCapabilities {
                send: acts && capabilities.send,
                steer: acts && capabilities.steer,
                enqueue: acts && capabilities.enqueue,
                interrupt: acts && capabilities.interrupt,
                approve: acts && capabilities.approve,
                answer: acts && capabilities.answer,
                fork: capabilities.fork,
                join: row.kind == RowKind::Shared,
                resume: capabilities.resume,
            },
            error,
        }
    }

    /// Whether `cwd` is a folder of sessions without a project.
    pub(crate) fn projectless_folder(&self, cwd: &str) -> bool {
        self.projectless_class(cwd).is_some()
    }

    /// Whether `cwd` is a folder of sessions without a project, and which kind.
    fn projectless_class(&self, cwd: &str) -> Option<DirectoryClass> {
        use crate::agent_chat::projectless;
        if projectless(None, &self.temp_dirs, cwd) {
            Some(DirectoryClass::Temporary)
        } else if projectless(self.documents.as_deref(), &[], cwd) {
            Some(DirectoryClass::Documents)
        } else {
            None
        }
    }

    /// The listed project a session in `cwd` belongs to, by its ID: as the desktop groups
    /// it, a worktree's in its main checkout's project, a folder of sessions without a
    /// project in none.
    pub(crate) fn project_of(&self, cwd: &str) -> Option<String> {
        if cwd.is_empty() || self.projectless_class(cwd).is_some() {
            return None;
        }
        crate::projects::owner(cwd, self.projects.paths(), &self.worktrees).map(project_id)
    }

    /// What the desktop shows of `row` beside its state: what holds it and where, how its
    /// folder stands and what kind it is, and how meerkat's own conversation of it goes.
    fn presentation(&self, row: &crate::session_list::Row, read_only: bool) -> SessionPresentation {
        use crate::live::Place;
        let (provider, id) = (row.key.0, row.key.1.as_str());
        let place = |place: Place| match place {
            Place::ClaudeDesktop => NoticeLocation::ClaudeDesktop,
            Place::Terminal => NoticeLocation::Terminal,
            Place::Unknown => NoticeLocation::Unknown(0),
        };
        let chat = match row.kind {
            RowKind::Owned(index) => Some(&self.agent_chat.sessions[index.0]),
            _ => None,
        };
        let location = match (row.kind, chat) {
            // meerkat's own, unless another process holds its session now.
            (RowKind::Owned(_), Some(chat)) if read_only || chat.elsewhere || chat.fork_offer => {
                place(self.live.place(provider, id))
            }
            (RowKind::Owned(_), _) => NoticeLocation::Meerkat,
            (RowKind::External(at), _) => place(at),
            _ => NoticeLocation::Unknown(0),
        };
        let cwd = row.cwd.as_str();
        let gone = !cwd.is_empty()
            && (crate::agent_history::dir_gone(self.agent_history.gone_dirs(), cwd)
                || self.project_gone.iter().any(|gone| {
                    crate::host_core::same_dir(gone, cwd) || Path::new(cwd).starts_with(gone)
                }));
        let directory_class = self.projectless_class(cwd).unwrap_or_else(|| {
            if self.project_of(cwd).is_some() {
                DirectoryClass::Project
            } else {
                DirectoryClass::Other
            }
        });
        SessionPresentation {
            kind: match row.kind {
                RowKind::Owned(_) => SessionOriginKind::Owned,
                RowKind::Shared => SessionOriginKind::Shared,
                RowKind::External(_) => SessionOriginKind::External,
                RowKind::Ended => SessionOriginKind::History,
            },
            location,
            live_since_ms: self.live_since.get(&row.key).copied().map(unix_ms),
            cwd_availability: if cwd.is_empty() {
                WorktreeAvailability::Unknown(0)
            } else if gone {
                WorktreeAvailability::Missing
            } else {
                WorktreeAvailability::Available
            },
            directory_class,
            host_terminal_available: false,
            // A session the Host has not joined has history, and no worker of meerkat's.
            started: chat.is_none_or(|chat| chat.started),
            closed: chat.is_some_and(|chat| chat.closed),
            ended: chat.is_none_or(|chat| chat.ended()),
            elsewhere: chat.is_some_and(|chat| chat.elsewhere),
            forked: chat.is_some_and(|chat| chat.fork_from().is_some()),
            fork_offer: chat.is_some_and(|chat| chat.fork_offer),
            replying: chat.is_some_and(|chat| chat.replying()),
        }
    }

    pub(crate) fn desktop_projects(&self) -> Vec<DesktopProject> {
        let names = self.projects.names();
        self.projects
            .paths()
            .iter()
            .take(MAX_DESKTOP_PAGE_ITEMS as usize)
            .map(|path| {
                let availability = if self.project_gone.contains(path) {
                    ProjectAvailability::Missing
                } else if self.project_check_requested {
                    ProjectAvailability::Checking
                } else {
                    ProjectAvailability::Available
                };
                DesktopProject {
                    id: project_id(path),
                    // Widened while two read alike, as the sidebar names them.
                    name: names.get(path).cloned().unwrap_or_else(|| path.clone()),
                    path: path.clone(),
                    // As a worktree of it is made: from the repository it is in.
                    git: crate::worktrees::project_repo(path).is_some(),
                    availability,
                    error: None,
                }
            })
            .collect()
    }

    fn desktop_attention(&self, filter: SessionSourceFilter) -> Vec<AttentionItem> {
        use crate::attention::Kind;
        let sources = self.filtered_attention_sources(filter);
        self.attention
            .notifications()
            .iter()
            .filter(|n| {
                !n.done
                    && sources
                        .as_ref()
                        .is_none_or(|sources| filter.includes(sources[&n.id]))
            })
            .take(MAX_DESKTOP_PAGE_ITEMS as usize)
            .map(|n| AttentionItem {
                id: n.id.to_string(),
                session: self.service_address(n.key.0, &n.key.1),
                kind: match n.kind {
                    Kind::Approval => AttentionKind::Approval,
                    Kind::Question => AttentionKind::Input,
                    Kind::TurnDone => AttentionKind::Completed,
                    Kind::Failed => AttentionKind::Failed,
                },
                message: n.summary.clone(),
            })
            .collect()
    }

    /// The conversation a protocol address names, if it is one of the Host's.
    pub(crate) fn conversation_index(&self, session: &SessionAddress) -> Option<usize> {
        let provider = match session.provider {
            wire::Provider::Claude => crate::runtime::Provider::Claude,
            wire::Provider::Antigravity => crate::runtime::Provider::Antigravity,
            wire::Provider::Codex => crate::runtime::Provider::Codex,
        };
        (0..self.agent_chat.sessions.len()).find(|&index| {
            let chat = &self.agent_chat.sessions[index];
            // As the phone's changes find it: by the address it had before its native ID
            // was bound, or by that ID.
            chat.provider == provider
                && !chat.dropped
                && (format!("remote:{}:{}", self.remote_control_epoch, chat.session.id)
                    == session.session_id
                    || chat.native_id.as_deref() == Some(session.session_id.as_str()))
        })
    }

    /// The queue's revision: a fingerprint of everything a client sees of it, so any change
    /// to what waits, its order or its pause makes a change against the old one stale.
    pub(crate) fn queue_revision(&self, index: usize) -> u64 {
        let chat = &self.agent_chat.sessions[index];
        let mut hasher = std::hash::DefaultHasher::new();
        for item in &chat.queue {
            item.id.hash(&mut hasher);
            item.prompt.text.hash(&mut hasher);
            item.prompt.images.len().hash(&mut hasher);
            for image in &item.prompt.images {
                image.id.hash(&mut hasher);
            }
            item.held_send.hash(&mut hasher);
            item.error.hash(&mut hasher);
        }
        match &chat.paused {
            None => 0u8.hash(&mut hasher),
            Some(crate::agent_chat::Pause::Stopped) => 1u8.hash(&mut hasher),
            Some(crate::agent_chat::Pause::Failed(_)) => 2u8.hash(&mut hasher),
        }
        // Zero is what a client that never read sends.
        hasher.finish().max(1)
    }

    pub(crate) fn queue_page(
        &self,
        session: SessionAddress,
        cursor: Option<String>,
        limit: u32,
    ) -> ClientReplyPayload {
        let Some(index) = self.conversation_index(&session) else {
            return failure("not_found", "No such conversation on this Host");
        };
        let revision = self.queue_revision(index);
        let offset = match page_offset(cursor.as_deref(), "q", revision) {
            Ok(offset) => offset,
            Err(reply) => return reply,
        };
        let chat = &self.agent_chat.sessions[index];
        let end = chat.queue.len().min(offset.saturating_add(limit as usize));
        let items: Vec<QueuedInput> = chat
            .queue
            .get(offset..end)
            .unwrap_or_default()
            .iter()
            .map(|item| QueuedInput {
                id: item.id.clone(),
                text: item.prompt.text.clone(),
                attachments: crate::remote::catalog::images_pb(&item.prompt.images)
                    .into_iter()
                    .filter_map(|image| image.try_into().ok())
                    .collect(),
                held_send: item.held_send,
                error: item.error.as_ref().map(|message| OperationFailure {
                    code: "steer_refused".into(),
                    message: message.clone(),
                }),
            })
            .collect();
        ClientReplyPayload::Queue(Box::new(QueuePage {
            identity: self.identity(),
            session,
            revision,
            paused: chat.paused.is_some(),
            pause_error: match &chat.paused {
                Some(crate::agent_chat::Pause::Failed(error)) => {
                    Some(pb_failure(crate::host_core::control::chat_failure(error)))
                }
                _ => None,
            },
            next_cursor: (end < chat.queue.len() && !items.is_empty())
                .then(|| page_cursor("q", revision, end)),
            items,
            limit: crate::agent_chat::QUEUE_LIMIT as u32,
        }))
    }

    /// Refuses a queue change made against a queue that has changed since it was read.
    pub(crate) fn check_queue_revision(
        &self,
        session: &SessionAddress,
        expected: u64,
    ) -> Result<(), ClientReplyPayload> {
        match self.conversation_index(session) {
            Some(index) if self.queue_revision(index) != expected => Err(failure(
                "revision_conflict",
                "The queue changed since it was read",
            )),
            // A session that is not the Host's is refused by the change itself.
            _ => Ok(()),
        }
    }
}
