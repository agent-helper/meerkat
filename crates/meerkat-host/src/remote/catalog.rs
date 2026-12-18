//! Read-only projection of State's unified sidebar. Phone input never supplies a path.
use super::protocol::pb;
use crate::application::reply_budget::{ReplyAllowance, message_sources};
use crate::{
    agent_history::{
        self, Body, Message, Notice, Origin, Role, Session, Transcript, activity::Activity,
    },
    runtime::Provider,
};
use meerkat_presentation::images::Image;
use meerkat_protocol::view::{SessionSource, SessionSourceFilter, SessionSourceInfo};
use prost::Message as _;
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, RwLock},
};

const TEMPORARY_PROJECT_ID: &str = "meerkat:temporary";
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    pub source: SessionSource,
    pub source_info: Option<SessionSourceInfo>,
    pub provider: Provider,
    pub session_id: String,
    pub title: String,
    pub cwd: String,
    pub updated: std::time::SystemTime,
    pub kind: String,
    pub status: String,
    pub capabilities: pb::Capabilities,
    pub states: pb::States,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Owned(Transcript),
    Native {
        session: Session,
        root: PathBuf,
        executable: Option<PathBuf>,
    },
    /// A newly discovered session not yet in the history listing. Lookup runs on the reader worker.
    Lookup {
        provider: Provider,
        id: String,
        cwd: String,
        root: PathBuf,
        executable: Option<PathBuf>,
    },
    Unavailable,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub summary: Summary,
    pub source: Source,
    /// A process runs the session, so its agents recorded as running may still be.
    pub alive: bool,
}
/// A catalog read, from a [`pb::CatalogRequest`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadRequest {
    Projects {
        offset: usize,
        limit: usize,
    },
    ProjectSessions {
        project: String,
        offset: usize,
        limit: usize,
    },
    Sessions {
        offset: usize,
        limit: usize,
    },
    Detail {
        provider: Provider,
        session_id: String,
        before: Option<usize>,
        limit: usize,
        activity: bool,
        /// The newest page as the phone holds it; the reply then sends only what follows.
        since: Option<super::delta::Since>,
    },
    /// One chunk of a history image. `index` is where the message was seen; the image is
    /// found by `image_id` when the messages have moved.
    Image {
        provider: Provider,
        session_id: String,
        index: usize,
        image_id: String,
        variant: super::images::Variant,
        offset: usize,
    },
}
impl TryFrom<pb::CatalogRequest> for ReadRequest {
    type Error = &'static str;
    /// A request of a kind, or naming a value, this Host doesn't know is `unsupported`;
    /// an unset provider or variant is `invalid`. A missing limit is the kind's default,
    /// and a limit out of 1–100 is refused when read.
    fn try_from(request: pb::CatalogRequest) -> Result<Self, Self::Error> {
        use pb::catalog_request::Kind;
        let offset = |offset: u64| usize::try_from(offset).unwrap_or(usize::MAX);
        let provider = |provider: i32| match pb::Provider::try_from(provider) {
            Ok(pb::Provider::Claude) => Ok(Provider::Claude),
            Ok(pb::Provider::Antigravity) => Ok(Provider::Antigravity),
            Ok(pb::Provider::Codex) => Ok(Provider::Codex),
            Ok(pb::Provider::Unspecified) => Err("invalid"),
            Err(_) => Err("unsupported"),
        };
        let limit = |limit: Option<u32>, default: fn() -> usize| {
            limit.map_or_else(default, |limit| limit as usize)
        };
        Ok(match request.kind.ok_or("unsupported")? {
            Kind::Projects(r) => Self::Projects {
                offset: offset(r.offset),
                limit: limit(r.limit, project_limit),
            },
            Kind::ProjectSessions(r) => Self::ProjectSessions {
                project: r.project,
                offset: offset(r.offset),
                limit: limit(r.limit, project_session_limit),
            },
            Kind::Sessions(r) => Self::Sessions {
                offset: offset(r.offset),
                limit: limit(r.limit, page_limit),
            },
            Kind::Detail(r) => Self::Detail {
                provider: provider(r.provider)?,
                session_id: r.session_id,
                before: r.before.map(offset),
                limit: limit(r.limit, page_limit),
                activity: r.activity,
                since: r.since.map(Into::into),
            },
            Kind::Image(r) => Self::Image {
                provider: provider(r.provider)?,
                session_id: r.session_id,
                index: offset(r.index),
                image_id: r.image_id,
                variant: match pb::ImageVariant::try_from(r.variant) {
                    Ok(pb::ImageVariant::Thumbnail) => super::images::Variant::Thumbnail,
                    Ok(pb::ImageVariant::Original) => super::images::Variant::Original,
                    Ok(pb::ImageVariant::Unspecified) => return Err("invalid"),
                    Err(_) => return Err("unsupported"),
                },
                offset: offset(r.offset),
            },
        })
    }
}
/// The most a list page carries, encoded.
const PAGE_BYTES: usize = 48 * 1024;
fn project_limit() -> usize {
    20
}
fn project_session_limit() -> usize {
    5
}
fn page_limit() -> usize {
    50
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Published {
    entries: Vec<Entry>,
    groups: Vec<agent_history::Project>,
    names: HashMap<String, String>,
    title_roots: BTreeSet<PathBuf>,
    loading: bool,
    warning: Option<String>,
    projects: ProjectsContext,
}
/// What the catalog groups sessions by: the Host's own project list and the folders that
/// belong to no project.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectsContext {
    pub projects: Arc<crate::projects::ProjectList>,
    /// Meerkat's worktrees: their sessions belong to the main checkout's project.
    pub worktrees: Arc<crate::worktrees::Worktrees>,
    /// Listed projects whose folder no longer exists.
    pub gone: Arc<BTreeSet<String>>,
    pub documents: Option<PathBuf>,
    pub temp_dirs: Arc<[PathBuf]>,
}
/// How long a phone's read waits for the snapshot owed to it; see [`Catalog::defer`].
pub const FRESH_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// Told whether a phone is online; see [`Catalog::on_online`].
type OnlineNotify = Arc<dyn Fn(bool) + Send + Sync>;
/// The authenticated phones, and the publish owed to them.
struct Presence {
    count: std::sync::Mutex<usize>,
    notify: std::sync::Mutex<Option<OnlineNotify>>,
    /// A publish was skipped while no phone was online and has not happened since.
    owed: tokio::sync::watch::Sender<bool>,
}
impl Default for Presence {
    fn default() -> Self {
        Self {
            count: Default::default(),
            notify: Default::default(),
            owed: tokio::sync::watch::channel(false).0,
        }
    }
}
impl std::fmt::Debug for Presence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Presence")
            .field("count", &self.count)
            .field("owed", &*self.owed.borrow())
            .finish_non_exhaustive()
    }
}
/// An authenticated phone, counted online until dropped.
pub struct Online(Catalog);
impl Drop for Online {
    fn drop(&mut self) {
        let presence = &self.0.4;
        let mut count = presence.count.lock().unwrap_or_else(|e| e.into_inner());
        *count -= 1;
        if *count == 0 {
            // Under the count: a phone arriving meanwhile is announced after this.
            self.0.announce(false);
        }
    }
}

/// A conversation the Host controls as it changes for phones: its snapshot without the
/// revision, and its pending requests unabridged (the snapshot clips them).
#[derive(Clone, Debug, PartialEq)]
pub struct Control {
    pub snapshot: pb::Snapshot,
    pub approvals: Value,
}

#[derive(Clone, Debug, Default)]
pub struct Catalog(
    Arc<RwLock<Arc<Published>>>,
    super::updates::Hub,
    Arc<RwLock<HashMap<(Provider, String), Control>>>,
    Arc<std::sync::atomic::AtomicBool>,
    Arc<Presence>,
    /// Image variants phones are reading; every clone shares it.
    Arc<std::sync::Mutex<super::images::Cache>>,
    Arc<RwLock<PublishedAttention>>,
);
#[derive(Clone, Debug, Default, PartialEq)]
struct PublishedAttention {
    page: pb::DesktopAttentionPage,
    sources: HashMap<u64, SessionSource>,
}
impl PublishedAttention {
    fn source(&self, notice: &pb::DesktopAttentionNotice) -> SessionSource {
        notice
            .id
            .parse()
            .ok()
            .and_then(|id| self.sources.get(&id).copied())
            .unwrap_or(SessionSource::Meerkat)
    }
}

impl Catalog {
    /// Shared real attention snapshot. Changed IDs/handled state invalidate catalog subscribers.
    #[cfg(test)]
    pub fn publish_attention(&self, page: pb::DesktopAttentionPage) {
        self.publish_attention_with_sources(page, HashMap::new());
    }
    pub fn publish_attention_with_sources(
        &self,
        mut page: pb::DesktopAttentionPage,
        sources: HashMap<u64, SessionSource>,
    ) {
        // Attention is already bounded by the 200-item protocol page and per-field
        // limits (<16 MiB). A list-page byte budget would hide IDs from the baseline
        // and let older notices re-enter it later as apparently new events.
        page.next_cursor = None;
        let mut previous = self.6.write().unwrap_or_else(|e| e.into_inner());
        let next = PublishedAttention { page, sources };
        if *previous == next {
            return;
        }
        let before: HashMap<_, _> = previous
            .page
            .notices
            .iter()
            .map(|n| (n.id.as_str(), (n, previous.source(n))))
            .collect();
        let after: HashMap<_, _> = next
            .page
            .notices
            .iter()
            .map(|n| (n.id.as_str(), (n, next.source(n))))
            .collect();
        let changes = before
            .keys()
            .chain(after.keys())
            .filter(|key| before.get(*key) != after.get(*key))
            .flat_map(|key| before.get(key).into_iter().chain(after.get(key)))
            .map(|(_, source)| *source)
            .collect();
        *previous = next;
        drop(previous);
        self.1.send(super::updates::Change::CatalogSources(changes));
    }
    pub fn attention(&self) -> pb::DesktopAttentionPage {
        self.6
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .page
            .clone()
    }
    pub(crate) fn attention_accounted(
        &self,
        filter: SessionSourceFilter,
        mut a: ReplyAllowance,
    ) -> Result<pb::DesktopAttentionPage, &'static str> {
        let published = self.6.read().unwrap_or_else(|e| e.into_inner());
        a.source(published.page.encoded_len())
            .map_err(|_| "resource_limit")?;
        let mut page = published.page.clone();
        page.notices
            .retain(|notice| filter.includes(published.source(notice)));
        Ok(page)
    }
    /// Called as State changes; no timers or wakeups are scheduled for this projection.
    /// Without a project list every session is under no project.
    pub fn publish(&self, entries: Vec<Entry>, loading: bool, warning: Option<String>) {
        self.publish_with_projects(entries, loading, warning, ProjectsContext::default());
    }
    /// Publishes with the Host's project list, which decides every session's project.
    pub fn publish_with_projects(
        &self,
        entries: Vec<Entry>,
        loading: bool,
        warning: Option<String>,
        projects: ProjectsContext,
    ) {
        self.commit(Published {
            groups: project_groups(&entries, &projects),
            names: projects.projects.names(),
            title_roots: entries.iter().filter_map(title_root).cloned().collect(),
            entries,
            loading,
            warning,
            projects,
        });
    }
    /// Counts an authenticated phone online until the guard drops.
    pub fn online(&self) -> Online {
        let mut count = self.4.count.lock().unwrap_or_else(|e| e.into_inner());
        *count += 1;
        if *count == 1 {
            self.announce(true);
        }
        drop(count);
        Online(self.clone())
    }
    pub fn is_online(&self) -> bool {
        *self.4.count.lock().unwrap_or_else(|e| e.into_inner()) > 0
    }
    /// `notify(true)` when the first phone comes online, `notify(false)` when the last
    /// leaves. It runs under the phone count, so it must not touch the catalog.
    pub fn on_online(&self, notify: impl Fn(bool) + Send + Sync + 'static) {
        *self.4.notify.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(notify));
    }
    fn announce(&self, online: bool) {
        let notify = self
            .4
            .notify
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(notify) = notify {
            notify(online);
        }
    }
    /// The owner skipped a publish while no phone was online: reads wait for the next one.
    pub fn defer(&self) {
        self.4.owed.send_replace(true);
    }
    /// Waits until no publish is owed, at most `limit`; `false` on timeout.
    pub async fn fresh(&self, limit: std::time::Duration) -> bool {
        let mut owed = self.4.owed.subscribe();
        matches!(
            tokio::time::timeout(limit, owed.wait_for(|owed| !owed)).await,
            Ok(Ok(_))
        )
    }
    pub fn subscribe_updates(&self) -> tokio::sync::broadcast::Receiver<super::updates::Change> {
        self.1.subscribe()
    }
    pub fn updates_available(&self) -> bool {
        !self.3.load(std::sync::atomic::Ordering::Acquire)
    }
    pub(crate) fn updates_ready(&self) {
        self.3.store(false, std::sync::atomic::Ordering::Release);
    }
    pub fn updates_failed(&self) {
        self.3.store(true, std::sync::atomic::Ordering::Release);
        self.1.send(super::updates::Change::Failed);
    }
    pub fn invalidate_history(&self) {
        self.1.send(super::updates::Change::All);
    }
    pub fn contains(&self, provider: &str, id: &str) -> bool {
        self.0
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .entries
            .iter()
            .any(|entry| {
                provider_name(entry.summary.provider) == provider && entry.summary.session_id == id
            })
    }
    pub(crate) fn includes_session(
        &self,
        provider: Provider,
        id: &str,
        filter: SessionSourceFilter,
    ) -> bool {
        self.session_source(provider, id)
            .is_some_and(|source| filter.includes(source))
    }
    fn session_source(&self, provider: Provider, id: &str) -> Option<SessionSource> {
        self.0
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .entries
            .iter()
            .find(|entry| entry.summary.provider == provider && entry.summary.session_id == id)
            .map(|entry| entry.summary.source)
    }

    /// Tells the subscribers of `provider`'s conversation `id` that it may have changed.
    pub fn conversation_changed(&self, provider: Provider, id: &str) {
        self.publish_conversation_change(provider, id, self.session_source(provider, id));
    }

    fn publish_conversation_change(
        &self,
        provider: Provider,
        id: &str,
        source: Option<SessionSource>,
    ) {
        let scope = super::updates::Scope::Conversation {
            provider: provider_name(provider).into(),
            session_id: id.into(),
        };
        let change = match source {
            Some(source) => super::updates::Change::ConversationSource { scope, source },
            None => super::updates::Change::Scope(scope),
        };
        self.1.send(change);
    }
    fn commit(&self, next: Published) {
        let mut previous = self.0.write().unwrap_or_else(|e| e.into_inner());
        if **previous == next {
            drop(previous);
            self.4.owed.send_replace(false);
            return;
        }
        fn by_key(entries: &[Entry]) -> HashMap<(Provider, &str), &Entry> {
            entries
                .iter()
                .map(|entry| {
                    (
                        (entry.summary.provider, entry.summary.session_id.as_str()),
                        entry,
                    )
                })
                .collect()
        }
        let before = by_key(&previous.entries);
        let after = by_key(&next.entries);
        let changed: HashSet<_> = before
            .keys()
            .chain(after.keys())
            .filter(|key| before.get(*key) != after.get(*key))
            .cloned()
            .collect();
        let listed = if previous.loading != next.loading
            || previous.warning != next.warning
            || previous.projects != next.projects
        {
            Some(super::updates::Change::Scope(
                super::updates::Scope::Catalog,
            ))
        } else if !same_listing(&previous, &next) {
            let sources = changed
                .iter()
                .filter(|key| match (before.get(*key), after.get(*key)) {
                    (Some(a), Some(b)) => a.summary != b.summary || title_root(a) != title_root(b),
                    _ => true,
                })
                .flat_map(|key| before.get(key).into_iter().chain(after.get(key)))
                .map(|entry| entry.summary.source)
                .collect::<HashSet<_>>();
            // An order-only change can affect pagination even with unchanged summaries.
            Some(if sources.is_empty() {
                super::updates::Change::Scope(super::updates::Scope::Catalog)
            } else {
                super::updates::Change::CatalogSources(sources)
            })
        } else {
            None
        };
        let conversation_changes: Vec<_> = changed
            .into_iter()
            .map(|key| {
                let before = before.get(&key).map(|entry| entry.summary.source);
                let after = after.get(&key).map(|entry| entry.summary.source);
                // A reclassification can remove an already subscribed visible session.
                let source = match (before, after) {
                    (Some(a), Some(b)) if a != b => None,
                    _ => after.or(before),
                };
                (key.0, key.1.to_owned(), source)
            })
            .collect();
        *previous = Arc::new(next);
        drop(previous);
        // After the write: a read waiting on it sees this snapshot.
        self.4.owed.send_replace(false);
        if let Some(change) = listed {
            self.1.send(change);
        }
        for (provider, id, source) in conversation_changes {
            self.publish_conversation_change(provider, &id, source);
        }
    }
    /// Full control projection, independent of reads and excluding the transport revision.
    pub fn publish_controls(&self, next: HashMap<(Provider, String), Control>) {
        let mut previous = self.2.write().unwrap_or_else(|e| e.into_inner());
        let changed: HashSet<_> = previous
            .keys()
            .chain(next.keys())
            .filter(|key| previous.get(*key) != next.get(*key))
            .cloned()
            .collect();
        *previous = next;
        drop(previous);
        for (provider, id) in changed {
            self.conversation_changed(provider, &id);
        }
    }
    /// A list page (projects, a project's sessions, or all sessions), a detail page, or
    /// an image chunk.
    pub fn read(&self, request: ReadRequest) -> Result<pb::CatalogReply, &'static str> {
        self.read_accounted(request, ReplyAllowance::from_permit(None))
    }
    pub(crate) fn read_accounted(
        &self,
        request: ReadRequest,
        a: ReplyAllowance,
    ) -> Result<pb::CatalogReply, &'static str> {
        self.read_filtered_accounted(request, SessionSourceFilter::default(), a)
    }

    pub(crate) fn read_filtered_accounted(
        &self,
        request: ReadRequest,
        filter: SessionSourceFilter,
        mut a: ReplyAllowance,
    ) -> Result<pb::CatalogReply, &'static str> {
        if filter != SessionSourceFilter::default() {
            let address = match &request {
                ReadRequest::Image {
                    provider,
                    session_id,
                    ..
                } => Some((*provider, session_id.as_str())),
                _ => None,
            };
            if let Some((provider, id)) = address
                && !self.includes_session(provider, id, filter)
            {
                return Err("not_found");
            }
        }
        let state = self.0.read().unwrap_or_else(|e| e.into_inner()).clone();
        let kind = match request {
            ReadRequest::Image { .. } => self.read_image(request, a)?,
            ReadRequest::Detail { .. } => self.read_detail_accounted(&state, request, filter, a)?,
            _ => self.read_list(&state, request, filter, &mut a)?,
        };
        Ok(pb::CatalogReply { kind: Some(kind) })
    }
    fn read_list(
        &self,
        state: &Published,
        request: ReadRequest,
        filter: SessionSourceFilter,
        a: &mut ReplyAllowance,
    ) -> Result<pb::catalog_reply::Kind, &'static str> {
        use pb::catalog_reply::Kind;
        let context = &state.projects;
        let visible = |entry: &&Entry| filter.includes(entry.summary.source);

        let kind = match request {
            ReadRequest::Projects { offset, limit } => {
                if limit == 0 || limit > 100 {
                    return Err("invalid");
                }
                let groups = state.groups.iter().filter(|g| {
                    !g.cwd.is_empty() || group_members(state, g, filter).next().is_some()
                });
                let mut result = pb::ProjectsResult {
                    projects: Vec::new(),
                    next: None,
                    loading: state.loading,
                    warning: state.warning.as_deref().map(|s| clip(s, 2048).0),
                    no_projects: context.projects.paths().is_empty(),
                };
                let total = groups.clone().count();
                let page: Vec<_> = groups.skip(offset).take(limit).collect();
                let titles = page_titles(
                    state,
                    page.iter()
                        .flat_map(|g| group_members(state, g, filter).take(5)),
                );
                let next = |shown: usize| {
                    let next = offset.saturating_add(shown);
                    (next < total).then_some(next as u64)
                };
                for group in page {
                    let members = group_members(state, group, filter);
                    let sessions = members
                        .clone()
                        .take(5)
                        .map(|entry| page_session(entry, state, &titles, a))
                        .collect::<Result<Vec<_>, _>>()?;
                    let total = members.clone().count();
                    let updated = members
                        .clone()
                        .map(|e| e.summary.updated)
                        .max()
                        .unwrap_or(std::time::UNIX_EPOCH);
                    let providers: HashSet<_> = members.map(|e| e.summary.provider).collect();
                    let agents = [Provider::Claude, Provider::Codex, Provider::Antigravity]
                        .into_iter()
                        .filter(|provider| providers.contains(provider))
                        .map(|provider| provider_pb(provider) as i32)
                        .collect();
                    let temporary = group.cwd.is_empty();
                    let id = if temporary {
                        TEMPORARY_PROJECT_ID
                    } else {
                        &group.cwd
                    };
                    let name = if temporary {
                        "Temporary conversations"
                    } else {
                        &group.name
                    };
                    a.text(id).map_err(|_| "resource_limit")?;
                    result.projects.push(pb::Project {
                        id: id.to_owned(),
                        name: clip(name, 2048).0,
                        workspace: group.cwd.clone(),
                        agents,
                        temporary,
                        updated_ms: unix_ms(updated),
                        gone: context.gone.contains(&group.cwd),
                        total: total as u64,
                        sessions,
                        next: (total > 5).then_some(5),
                    });
                    result.next = next(result.projects.len());
                    if result.encoded_len() > PAGE_BYTES {
                        result.projects.pop();
                        if result.projects.is_empty() {
                            return Err("invalid");
                        }
                        break;
                    }
                }
                result.next = next(result.projects.len());
                Kind::Projects(result)
            }
            ReadRequest::ProjectSessions {
                project,
                offset,
                limit,
            } => {
                if limit == 0 || limit > 100 {
                    return Err("invalid");
                }
                let group = state
                    .groups
                    .iter()
                    .find(|g| {
                        if project == TEMPORARY_PROJECT_ID {
                            g.cwd.is_empty()
                        } else {
                            g.cwd == project
                        }
                    })
                    .ok_or("not_found")?;
                let members = group_members(state, group, filter);
                let total = members.clone().count();
                if group.cwd.is_empty() && total == 0 {
                    return Err("not_found");
                }
                let page = members.skip(offset).take(limit);
                let titles = page_titles(state, page.clone());
                // Measured with the largest cursor, which the page may yet carry.
                let mut result = pb::ProjectSessionsResult {
                    sessions: Vec::new(),
                    next: Some(u64::MAX),
                    total: total as u64,
                };
                for entry in page {
                    result
                        .sessions
                        .push(page_session(entry, state, &titles, a)?);
                    if result.encoded_len() > PAGE_BYTES {
                        result.sessions.pop();
                        if result.sessions.is_empty() {
                            return Err("capacity");
                        }
                        break;
                    }
                }
                let next = offset.saturating_add(result.sessions.len());
                result.next = (next < total).then_some(next as u64);
                Kind::ProjectSessions(result)
            }
            ReadRequest::Sessions { offset, limit } => {
                if limit == 0 || limit > 100 {
                    return Err("invalid");
                }
                let mut sessions = Vec::new();
                let mut bytes = 0;
                let entries = state.entries.iter().filter(visible);
                let total = entries.clone().count();
                let page = entries.skip(offset).take(limit);
                let titles = page_titles(state, page.clone());
                for entry in page {
                    let session = page_session(entry, state, &titles, a)?;
                    // As the page frames it: tag, length, body.
                    let size = session.encoded_len();
                    bytes += 1 + prost::length_delimiter_len(size) + size;
                    if bytes > PAGE_BYTES {
                        if sessions.is_empty() {
                            return Err("capacity");
                        }
                        break;
                    }
                    sessions.push(session);
                }
                let next = offset.saturating_add(sessions.len());
                Kind::Sessions(pb::SessionsResult {
                    sessions,
                    next: (next < total).then_some(next as u64),
                    total: total as u64,
                    loading: state.loading,
                    warning: state.warning.as_deref().map(|s| clip(s, 2048).0),
                })
            }
            ReadRequest::Detail { .. } | ReadRequest::Image { .. } => return Err("unsupported"),
        };
        Ok(kind)
    }
    fn read_detail_accounted(
        &self,
        state: &Published,
        request: ReadRequest,
        filter: SessionSourceFilter,
        mut a: ReplyAllowance,
    ) -> Result<pb::catalog_reply::Kind, &'static str> {
        match request {
            ReadRequest::Detail {
                provider,
                session_id,
                before,
                limit,
                activity,
                since,
            } => {
                if limit == 0 || limit > 100 || session_id.is_empty() || session_id.len() > 256 {
                    return Err("invalid");
                }
                // Only the newest page is read again as it changes.
                if since
                    .as_ref()
                    .is_some_and(|since| before.is_some() || !since.valid())
                {
                    return Err("invalid");
                }
                let entry = state
                    .entries
                    .iter()
                    .find(|e| {
                        e.summary.provider == provider
                            && e.summary.session_id == session_id
                            && filter.includes(e.summary.source)
                    })
                    .ok_or("not_found")?;
                let titles = page_titles(state, std::iter::once(entry));
                let session = page_session(entry, state, &titles, &mut a)?;
                let loaded;
                let transcript = match &entry.source {
                    Source::Owned(transcript) => transcript,
                    source => {
                        preflight_source_clone(source, &mut a)?;
                        loaded = read_source(source.clone())?;
                        &loaded
                    }
                };
                preflight_transcript(transcript, &mut a)?;
                // A turn still running or waiting is no place to fork yet.
                let ended = !matches!(entry.summary.status.as_str(), "running" | "needs_input");
                let fork_ids: HashMap<_, _> = transcript.fork_points(ended).collect();
                // Each activity sits before `messages[after]`, or last when `after == len`.
                let mut combined = Vec::with_capacity(transcript.messages.len());
                let mut pending = if activity {
                    transcript.activity.iter().peekable()
                } else {
                    [].iter().peekable()
                };
                for (position, message) in transcript.messages.iter().enumerate() {
                    while let Some(a) = pending.next_if(|a| a.after <= position) {
                        combined.push(Item::Activity(a));
                    }
                    combined.push(Item::Message(
                        message,
                        fork_ids.get(&position).copied(),
                        position,
                    ));
                }
                combined.extend(pending.map(|a| Item::Activity(a)));
                let total = combined.len();
                let end = before.unwrap_or(total).min(total);
                let mut messages = Vec::new();
                let mut bytes = 0;
                for index in (end.saturating_sub(limit)..end).rev() {
                    let kind = match combined[index] {
                        Item::Message(m, fork_id, position) => pb::item::Kind::Message(message_pb(
                            m, transcript, position, fork_id, ended,
                        )),
                        Item::Activity(a) => pb::item::Kind::Activity(pb::Activity {
                            steps: agent_history::subagents::steps(&a.steps, entry.alive),
                        }),
                    };
                    let item = pb::Item {
                        index: index as u64,
                        truncated: false,
                        v: String::new(),
                        kind: Some(kind),
                    };
                    let size = framed_item_len(&item);
                    if bytes + size > super::protocol::MAX_CONTENT_BYTES {
                        if messages.is_empty() {
                            return Err("capacity");
                        }
                        break;
                    }
                    bytes += size;
                    messages.push(item);
                }
                messages.reverse();
                let start = end - messages.len();
                let (from, messages) = super::delta::window(start, messages, since.as_ref());
                let plan = agent_history::plan::wire(transcript, !ended, entry.alive);
                Ok(pb::catalog_reply::Kind::Detail(pb::DetailResult {
                    session: Some(session),
                    messages,
                    messages_start: start as u64,
                    messages_from: from as u64,
                    before: (start > 0).then_some(start as u64),
                    total: total as u64,
                    warning: transcript.warning.as_deref().map(|s| clip(s, 2048).0),
                    subagents: Some(agent_history::subagents::snapshot(
                        &transcript.activity,
                        entry.alive,
                    )),
                    plan,
                }))
            }
            _ => Err("unsupported"),
        }
    }
    fn read_image(
        &self,
        request: ReadRequest,
        mut allowance: ReplyAllowance,
    ) -> Result<pb::catalog_reply::Kind, &'static str> {
        match request {
            ReadRequest::Image {
                provider,
                session_id,
                index,
                image_id,
                variant,
                offset,
            } => {
                if session_id.is_empty() || session_id.len() > 256 || image_id.len() > 16 {
                    return Err("invalid");
                }
                let listed = |e: &&Entry| {
                    e.summary.provider == provider && e.summary.session_id == session_id
                };
                let state = || self.0.read().unwrap_or_else(|e| e.into_inner());
                if !state().entries.iter().any(|e| listed(&e)) {
                    return Err("not_found");
                }
                let key = (provider, session_id.clone(), image_id.clone(), variant);
                let cache = || self.5.lock().unwrap_or_else(|e| e.into_inner());
                let cached = cache().get(&key);
                let data = match cached {
                    Some(data) => data,
                    None => {
                        use super::images::Variant;
                        let original_key =
                            (provider, key.1.clone(), image_id.clone(), Variant::Original);
                        let cached_original = (variant == Variant::Thumbnail)
                            .then(|| cache().get(&original_key))
                            .flatten();
                        let original = match cached_original {
                            Some(original) => original,
                            None => {
                                // Neither is cached: read the session.
                                let source = {
                                    let published = state();
                                    let source = &published
                                        .entries
                                        .iter()
                                        .find(listed)
                                        .ok_or("not_found")?
                                        .source;
                                    preflight_source_clone(source, &mut allowance)?;
                                    source.clone()
                                };
                                let transcript = read_source(source)?;
                                let image = find_image(&transcript, index, &image_id)
                                    .ok_or("image_not_found")?;
                                let original = image.data.clone().ok_or("image_unavailable")?;
                                cache_originals(&mut cache(), provider, &key.1, &transcript);
                                original
                            }
                        };
                        let data = match variant {
                            Variant::Original => original,
                            Variant::Thumbnail => {
                                meerkat_presentation::images::thumbnail(&original)
                                    .map_err(|_| "image_unavailable")?
                            }
                        };
                        cache().insert(key, data.clone());
                        data
                    }
                };
                if offset > data.bytes.len() {
                    return Err("invalid");
                }
                let end = data.bytes.len().min(offset + super::attachments::CHUNK);
                allowance
                    .source(end - offset)
                    .map_err(|_| "resource_limit")?;
                allowance
                    .text(data.media_type)
                    .map_err(|_| "resource_limit")?;
                Ok(pb::catalog_reply::Kind::Image(pb::ImageResult {
                    image_id,
                    variant: match variant {
                        super::images::Variant::Thumbnail => pb::ImageVariant::Thumbnail,
                        super::images::Variant::Original => pb::ImageVariant::Original,
                    } as i32,
                    media_type: data.media_type.to_owned(),
                    bytes: data.bytes.len() as u64,
                    width: data.width,
                    height: data.height,
                    offset: offset as u64,
                    next_offset: end as u64,
                    complete: end == data.bytes.len(),
                    data: data.bytes[offset..end].to_vec(),
                }))
            }
            _ => Err("unsupported"),
        }
    }
}
/// Only byte payloads Source::clone actually copies. Message/activity/image
/// bodies are shared Arc owners and an image read never projects their text.
fn preflight_source_clone(source: &Source, a: &mut ReplyAllowance) -> Result<(), &'static str> {
    if !a.bounded() {
        return Ok(());
    }
    let check =
        |r: Result<(), meerkat_protocol::view::ClientReplyPayload>| r.map_err(|_| "resource_limit");
    match source {
        Source::Owned(t) => {
            check(a.optional(t.warning.as_deref()))?;
            for step in &t.plan.steps {
                check(a.source(step.cloned_source_bytes()))?;
            }
            for (id, doing) in t.inflight.calls() {
                check(a.text(id))?;
                use crate::agent_history::activity::Doing;
                match doing {
                    Doing::Running(s)
                    | Doing::Editing(s)
                    | Doing::Searching(s)
                    | Doing::Reading(s)
                    | Doing::Creating(s)
                    | Doing::SearchingWeb(s)
                    | Doing::OpeningWeb(s)
                    | Doing::Calling(s) => check(a.text(s))?,
                    Doing::LaunchingAgent => {}
                }
            }
        }
        Source::Native {
            session,
            root,
            executable,
        } => {
            for s in [&session.id, &session.title, &session.cwd] {
                check(a.text(s))?;
            }
            if let agent_history::Origin::File(path) = &session.origin {
                check(a.source(path.as_os_str().len().saturating_mul(3)))?;
            }
            check(a.source(root.as_os_str().len().saturating_mul(3)))?;
            if let Some(path) = executable {
                check(a.source(path.as_os_str().len().saturating_mul(3)))?;
            }
        }
        Source::Lookup {
            id,
            cwd,
            root,
            executable,
            ..
        } => {
            check(a.text(id))?;
            check(a.text(cwd))?;
            check(a.source(root.as_os_str().len().saturating_mul(3)))?;
            if let Some(path) = executable {
                check(a.source(path.as_os_str().len().saturating_mul(3)))?;
            }
        }
        Source::Unavailable => {}
    }
    Ok(())
}
fn preflight_transcript(t: &Transcript, a: &mut ReplyAllowance) -> Result<(), &'static str> {
    if !a.bounded() {
        return Ok(());
    }
    let check =
        |r: Result<(), meerkat_protocol::view::ClientReplyPayload>| r.map_err(|_| "resource_limit");
    for m in &t.messages {
        check(a.source(message_sources(m)))?;
        check(a.optional(m.anchor.as_deref()))?;
    }
    for activity in &t.activity {
        check(a.json(&activity.steps))?;
    }
    check(a.optional(t.warning.as_deref()))?;
    for step in &t.plan.steps {
        check(a.source(step.cloned_source_bytes()))?;
    }
    for (id, doing) in t.inflight.calls() {
        check(a.text(id))?;
        use crate::agent_history::activity::Doing;
        match doing {
            Doing::Running(s)
            | Doing::Editing(s)
            | Doing::Searching(s)
            | Doing::Reading(s)
            | Doing::Creating(s)
            | Doing::SearchingWeb(s)
            | Doing::OpeningWeb(s)
            | Doing::Calling(s) => check(a.text(s))?,
            _ => {}
        }
    }
    Ok(())
}
/// Caches the originals of `transcript`'s images, newest first, up to
/// [`PREFILL_BYTES`](super::images::PREFILL_BYTES): a phone reads a session's images one
/// after another, and each that missed the cache would read the whole session again. The
/// newest are inserted last, so they are evicted last.
fn cache_originals(
    cache: &mut super::images::Cache,
    provider: Provider,
    session_id: &str,
    transcript: &Transcript,
) {
    let mut room = super::images::PREFILL_BYTES;
    let newest: Vec<_> = transcript
        .messages
        .iter()
        .rev()
        .flat_map(|message| message.images.iter().rev())
        .filter_map(|image| Some((&image.id, image.data.as_ref()?)))
        .filter(|(_, data)| {
            let fits = data.bytes.len() <= room;
            if fits {
                room -= data.bytes.len();
            }
            fits
        })
        .collect();
    for (id, data) in newest.into_iter().rev() {
        let key = (
            provider,
            session_id.to_owned(),
            id.clone(),
            super::images::Variant::Original,
        );
        cache.insert(key, data.clone());
    }
}
/// The image `id` of a transcript: in the message at `index` if it is there, else anywhere.
fn find_image<'a>(transcript: &'a Transcript, index: usize, id: &str) -> Option<&'a Image> {
    let has = |m: &&'a std::sync::Arc<Message>| m.images.iter().any(|i| i.id == id);
    transcript
        .messages
        .get(index)
        .filter(has)
        .or_else(|| transcript.messages.iter().find(has))
        .and_then(|m| m.images.iter().find(|i| i.id == id))
}
/// Message `position` of `transcript` as a phone is sent it, `fork_id` naming where a Fork
/// through it keeps the session; `ended` when no turn runs or waits.
pub(crate) fn message_pb(
    message: &Message,
    transcript: &Transcript,
    position: usize,
    fork_id: Option<&str>,
    ended: bool,
) -> pb::Message {
    let (turn_start, turn_end, duration_ms) =
        turn_fields(transcript, position, fork_id.is_some(), ended);
    pb::Message {
        role: match message.role {
            Role::User => pb::Role::User,
            Role::Assistant => pb::Role::Assistant,
        } as i32,
        text: message.text.clone(),
        images: images_pb(&message.images),
        annotations: message
            .annotations
            .iter()
            .map(|a| pb::Annotation {
                text: a.text.clone(),
                comment: a.comment.clone(),
            })
            .collect(),
        fork_id: fork_id.map(str::to_owned),
        turn_start,
        turn_end,
        duration_ms,
        body: body_pb(&message.body),
    }
}
/// The size `item` adds to a page: its encoding framed as a repeated field, with the tag
/// `v` it is yet to be given.
pub(crate) fn framed_item_len(item: &pb::Item) -> usize {
    // `v`: its field key, length and 11 base64url characters.
    let size = item.encoded_len() + 13;
    1 + prost::length_delimiter_len(size) + size
}
/// Whether message `position` starts a turn and ends one, and how long that turn took.
/// Completed-turn metadata belongs to the final reply, independent of activity-row
/// indices.
pub(crate) fn turn_fields(
    transcript: &Transcript,
    position: usize,
    forkable: bool,
    ended: bool,
) -> (bool, bool, Option<u64>) {
    let message = &transcript.messages[position];
    let next_reply = transcript.messages[position + 1..]
        .iter()
        .find(|m| m.role == Role::Assistant && !matches!(m.body, Body::Notice(_)));
    let same_turn =
        message.anchor.is_some() && next_reply.is_some_and(|m| m.anchor == message.anchor);
    let turn = transcript.turns.iter().find(|t| t.after == position + 1);
    // History tallies can include a provisional last turn while a tool is still running.
    let later_prompt = transcript.messages[position + 1..]
        .iter()
        .any(|m| m.role == Role::User);
    let complete = (turn.is_some() || forkable)
        && !same_turn
        && (ended || next_reply.is_some() || (turn.is_some() && later_prompt));
    let previous_reply = transcript.messages[..position]
        .iter()
        .rposition(|m| m.role == Role::Assistant);
    let starts = message.role == Role::Assistant
        && (message.turn_start
            || previous_reply.is_none_or(|previous| {
                let previous = &transcript.messages[previous];
                let same_anchor = message.anchor.is_some() && message.anchor == previous.anchor;
                !same_anchor
                    && transcript.messages[..position]
                        .iter()
                        .rev()
                        .take_while(|m| m.role != Role::Assistant)
                        .any(|m| m.role == Role::User)
            }));
    let duration = turn.and_then(|t| t.duration_ms).filter(|_| complete);
    (starts, complete, duration)
}

enum Item<'a> {
    /// A message, with the `fork_id` a Fork through it names.
    Message(&'a Message, Option<&'a str>, usize),
    Activity(&'a Activity),
}
/// What a message's `body` adds for phones beside its text: the questions it asks, the
/// answers it gives, the review or notice it is. The text says it all too, so a client
/// that knows none of them shows the text.
pub fn body_pb(body: &Body) -> Option<pb::message::Body> {
    use pb::message::Body as B;
    use pb::notice::Kind as N;
    let notice = |kind| B::Notice(pb::Notice { kind: Some(kind) });
    Some(match body {
        Body::Plain | Body::Markdown(_) => return None,
        Body::Questions { id, questions } => B::Questions(pb::Questions {
            id: id.clone(),
            items: questions
                .iter()
                .map(|q| pb::questions::Item {
                    title: q.title.clone(),
                    options: q.options.clone(),
                })
                .collect(),
        }),
        Body::Answers(answers) => B::Answers(pb::Answers {
            items: answers
                .iter()
                .map(|a| pb::answers::Answer {
                    question_id: a.to.as_ref().map(|(id, _)| id.clone()),
                    index: a.to.as_ref().map(|(_, index)| *index as u64),
                    question: a.question.clone(),
                    answer: a.answer.clone(),
                })
                .collect(),
        }),
        Body::Notice(Notice::Review(review)) => B::Review(review_pb(review)),
        Body::Notice(Notice::Command { name, args }) => notice(N::Command(pb::notice::Command {
            name: name.clone(),
            args: args.clone(),
        })),
        Body::Notice(Notice::Interrupted) => notice(N::Interrupted(pb::notice::Interrupted {})),
        Body::Notice(Notice::Task(summary)) => notice(N::Task(pb::notice::Task {
            summary: summary.clone(),
        })),
        Body::Notice(Notice::Output(output)) => notice(N::Output(pb::notice::Output {
            output: output.clone(),
        })),
        Body::Notice(Notice::Warning(_)) => notice(N::Warning(pb::notice::Warning {})),
        // Phones show them as background tasks until they know reports of their own.
        Body::Notice(Notice::Sessions(reports)) => {
            let titles: Vec<_> = reports.iter().map(|report| report.title.as_str()).collect();
            notice(N::Task(pb::notice::Task {
                summary: titles.join("、"),
            }))
        }
    })
}
/// Names Codex uses that this build does not know stay unspecified; the message text
/// still carries them.
fn review_pb(review: &agent_history::Review) -> pb::Review {
    use agent_history::ReviewStatus as S;
    let status = match review.status {
        S::Reviewing => pb::ReviewStatus::Reviewing,
        S::Approved => pb::ReviewStatus::Approved,
        S::Denied => pb::ReviewStatus::Denied,
        S::TimedOut => pb::ReviewStatus::TimedOut,
        S::Aborted => pb::ReviewStatus::Aborted,
        S::Other(_) => pb::ReviewStatus::Unspecified,
    };
    let risk = match review.risk.as_deref() {
        Some("low") => pb::ReviewRisk::Low,
        Some("medium") => pb::ReviewRisk::Medium,
        Some("high") => pb::ReviewRisk::High,
        Some("critical") => pb::ReviewRisk::Critical,
        _ => pb::ReviewRisk::Unspecified,
    };
    let kind = match review.kind.as_str() {
        "command" | "execve" => pb::ReviewKind::Command,
        "writeStdin" => pb::ReviewKind::WriteStdin,
        "applyPatch" => pb::ReviewKind::ApplyPatch,
        "networkAccess" => pb::ReviewKind::NetworkAccess,
        "mcpToolCall" => pb::ReviewKind::McpToolCall,
        "requestPermissions" => pb::ReviewKind::RequestPermissions,
        _ => pb::ReviewKind::Unspecified,
    };
    pb::Review {
        status: status.into(),
        risk: risk.into(),
        rationale: review.rationale.clone(),
        kind: kind.into(),
        action: review.action.clone(),
    }
}
/// The images a message carries: size and type for one that can be shown, only
/// `unavailable` for one that cannot. The bytes come with the `image` request.
pub fn images_pb(images: &[Image]) -> Vec<pb::ImageRef> {
    images
        .iter()
        .map(|image| match &image.data {
            Some(d) => pb::ImageRef {
                id: image.id.clone(),
                unavailable: false,
                media_type: d.media_type.to_owned(),
                bytes: d.bytes.len() as u64,
                width: d.width,
                height: d.height,
            },
            None => pb::ImageRef {
                id: image.id.clone(),
                unavailable: true,
                ..Default::default()
            },
        })
        .collect()
}
fn provider_name(provider: Provider) -> &'static str {
    match provider {
        Provider::Claude => "claude",
        Provider::Antigravity => "antigravity",
        Provider::Codex => "codex",
    }
}
/// The Codex directory whose session index renames `entry` when the catalog is read.
fn title_root(entry: &Entry) -> Option<&PathBuf> {
    match &entry.source {
        Source::Native { root, .. } | Source::Lookup { root, .. }
            if entry.summary.provider == Provider::Codex =>
        {
            Some(root)
        }
        _ => None,
    }
}
/// Whether the project and session lists read the same from `a` and `b`. A transcript is
/// not part of them: it changes only its conversation.
fn same_listing(a: &Published, b: &Published) -> bool {
    a.loading == b.loading
        && a.warning == b.warning
        && a.projects == b.projects
        && a.entries.len() == b.entries.len()
        && a.entries
            .iter()
            .zip(&b.entries)
            .all(|(a, b)| a.summary == b.summary && title_root(a) == title_root(b))
}

fn provider_pb(provider: Provider) -> pb::Provider {
    match provider {
        Provider::Claude => pb::Provider::Claude,
        Provider::Antigravity => pb::Provider::Antigravity,
        Provider::Codex => pb::Provider::Codex,
    }
}
fn kind_pb(kind: &str) -> pb::SessionKind {
    match kind {
        "owned" => pb::SessionKind::Owned,
        "shared" => pb::SessionKind::Shared,
        "external" => pb::SessionKind::External,
        "history" => pb::SessionKind::History,
        _ => pb::SessionKind::Unspecified,
    }
}
fn status_pb(status: &str) -> pb::SessionStatus {
    match status {
        "running" => pb::SessionStatus::Running,
        "needs_input" => pb::SessionStatus::NeedsInput,
        "to_review" => pb::SessionStatus::ToReview,
        "done" => pb::SessionStatus::Done,
        "archived" => pb::SessionStatus::Archived,
        _ => pb::SessionStatus::Unspecified,
    }
}
fn unix_ms(time: std::time::SystemTime) -> i64 {
    time.duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}
fn is_projectless(context: &ProjectsContext, cwd: &str) -> bool {
    crate::agent_chat::projectless(context.documents.as_deref(), &context.temp_dirs, cwd)
}

fn session_project<'a>(summary: &Summary, context: &'a ProjectsContext) -> Option<&'a str> {
    if is_projectless(context, &summary.cwd) {
        return None;
    }
    crate::projects::owner(&summary.cwd, context.projects.paths(), &context.worktrees)
}

fn group_members<'a>(
    state: &'a Published,
    group: &'a agent_history::Project,
    filter: SessionSourceFilter,
) -> impl Iterator<Item = &'a Entry> + Clone {
    group
        .sessions
        .iter()
        .map(|&i| &state.entries[i])
        .filter(move |entry| filter.includes(entry.summary.source))
}

fn page_titles<'a>(
    state: &Published,
    entries: impl Iterator<Item = &'a Entry>,
) -> HashMap<String, String> {
    let ids: HashSet<_> = entries
        .filter(|e| e.summary.provider == Provider::Codex)
        .map(|e| e.summary.session_id.as_str())
        .collect();
    let mut titles = HashMap::new();
    if !ids.is_empty() {
        for root in &state.title_roots {
            titles.extend(agent_history::codex_titles_matching(root, |id| {
                ids.contains(id)
            }));
        }
    }
    titles
}

fn page_session(
    entry: &Entry,
    state: &Published,
    titles: &HashMap<String, String>,
    a: &mut ReplyAllowance,
) -> Result<pb::Session, &'static str> {
    let summary = &entry.summary;
    let project = session_project(summary, &state.projects);
    let name = project.and_then(|p| state.names.get(p));
    a.source(summary.capabilities.encoded_len() + summary.states.encoded_len())
        .map_err(|_| "resource_limit")?;
    a.optional(project).map_err(|_| "resource_limit")?;
    a.optional(name.map(String::as_str))
        .map_err(|_| "resource_limit")?;
    let title = if summary.provider == Provider::Codex {
        titles.get(&summary.session_id).unwrap_or(&summary.title)
    } else {
        &summary.title
    };
    Ok(pb::Session {
        provider: provider_pb(summary.provider) as i32,
        session_id: clip(&summary.session_id, 256).0,
        title: clip(title, 2048).0,
        cwd: clip(&summary.cwd, 2048).0,
        updated_ms: unix_ms(summary.updated),
        kind: kind_pb(&summary.kind) as i32,
        status: status_pb(&summary.status) as i32,
        capabilities: Some(summary.capabilities.clone()),
        states: Some(summary.states),
        project_id: project.map(str::to_owned),
        project_name: project.map(|_| name.cloned().unwrap_or_default()),
        temporary: project.is_none(),
        source: summary.source_info.clone().map(Into::into),
    })
}

/// Build stable project pages once per publication. Group indices address the original entries.
fn project_groups(entries: &[Entry], context: &ProjectsContext) -> Vec<agent_history::Project> {
    let indices: Vec<_> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            !e.summary.session_id.trim().is_empty() && !e.summary.cwd.trim().is_empty()
        })
        .map(|(index, _)| index)
        .collect();
    let mut groups = crate::projects::group_by_list(
        indices
            .iter()
            .map(|&i| (entries[i].summary.cwd.as_str(), entries[i].summary.updated)),
        &context.projects,
        &context.worktrees,
        |cwd| is_projectless(context, cwd),
        true,
    );
    for group in &mut groups {
        for index in &mut group.sessions {
            *index = indices[*index];
        }
    }
    // Keep project pages stable while activity changes; the client sorts the complete list
    // by the per-project `updated` value after loading all pages.
    groups.sort_by(|a, b| {
        a.cwd
            .is_empty()
            .cmp(&b.cwd.is_empty())
            .then_with(|| a.cwd.cmp(&b.cwd))
    });
    groups
}
fn clip(s: &str, max: usize) -> (String, bool) {
    let mut end = s.len().min(max);
    loop {
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        let text = &s[..end];
        if serde_json::to_string(text).map_or(usize::MAX, |s| s.len()) <= max + 2 {
            return (text.to_owned(), end < s.len());
        }
        end /= 2;
    }
}
fn read_source(source: Source) -> Result<Transcript, &'static str> {
    match source {
        Source::Owned(transcript) => Ok(transcript),
        Source::Unavailable => Err("unavailable"),
        Source::Native {
            session,
            root,
            executable,
        } => match session.provider {
            Provider::Codex => agent_history::read_codex_bounded(
                &root,
                executable.as_deref(),
                &session,
                std::time::Duration::from_secs(5),
            ),
            Provider::Claude | Provider::Antigravity => {
                agent_history::read(session.provider, &session)
            }
        }
        .map_err(|_| "read_failed"),
        Source::Lookup {
            provider,
            id,
            cwd,
            root,
            executable,
        } => {
            // An ID from the Host registry, still validated before constructing a filename.
            if provider != Provider::Antigravity
                && (id.contains(['/', '\\']) || id == "." || id == "..")
            {
                return Err("invalid");
            }
            let session = match provider {
                Provider::Codex => agent_history::list(provider, &root)
                    .ok()
                    .and_then(|l| l.sessions.into_iter().find(|s| s.id == id))
                    .unwrap_or(Session {
                        provider,
                        id,
                        title: String::new(),
                        cwd,
                        source: None,
                        source_raw: None,
                        origin: Origin::AppServer,
                        updated: std::time::SystemTime::now(),
                    }),
                Provider::Antigravity => {
                    agent_history::antigravity::saved(&root, &id).ok_or("unavailable")?
                }
                Provider::Claude => {
                    let name = format!("{id}.jsonl");
                    let path = std::fs::read_dir(root.join("projects"))
                        .map_err(|_| "read_failed")?
                        .flatten()
                        .map(|d| d.path().join(&name))
                        .find(|p| p.is_file())
                        .ok_or("unavailable")?;
                    Session {
                        provider,
                        id,
                        title: String::new(),
                        cwd,
                        source: None,
                        source_raw: None,
                        origin: Origin::File(path),
                        updated: std::time::SystemTime::now(),
                    }
                }
            };
            read_source(Source::Native {
                session,
                root,
                executable,
            })
        }
    }
}

#[cfg(test)]
mod size_tests {
    use super::*;
    #[test]
    fn framed_item_len_is_what_an_item_adds_to_a_page() {
        let mut page = pb::DetailResult {
            session: Some(pb::Session::default()),
            ..Default::default()
        };
        for text in ["", "hello", &"x".repeat(300)] {
            let mut item = pb::Item {
                index: 7,
                truncated: false,
                v: String::new(),
                kind: Some(pb::item::Kind::Message(pb::Message {
                    text: text.into(),
                    ..Default::default()
                })),
            };
            let size = framed_item_len(&item);
            item.v = super::super::delta::tag(&item);
            assert_eq!(item.v.len(), 11);
            let before = page.encoded_len();
            page.messages.push(item);
            assert_eq!(page.encoded_len() - before, size, "{text:?}");
        }
    }
}

#[cfg(test)]
mod title_tests {
    use super::*;
    #[test]
    fn query_reads_a_title_written_after_publish() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::default();
        let session = Session {
            provider: Provider::Codex,
            id: "cli".into(),
            title: "old preview".into(),
            cwd: "/project".into(),
            source: None,
            source_raw: None,
            origin: Origin::AppServer,
            updated: std::time::UNIX_EPOCH,
        };
        catalog.publish(
            vec![Entry {
                summary: Summary {
                    source: meerkat_protocol::view::SessionSource::Meerkat,
                    source_info: None,
                    provider: Provider::Codex,
                    session_id: "cli".into(),
                    title: session.title.clone(),
                    cwd: session.cwd.clone(),
                    updated: std::time::UNIX_EPOCH,
                    kind: "external".into(),
                    status: "running".into(),
                    capabilities: Default::default(),
                    states: Default::default(),
                },
                source: Source::Native {
                    session,
                    root: dir.path().into(),
                    executable: None,
                },
                alive: true,
            }],
            false,
            None,
        );
        std::fs::write(dir.path().join("session_index.jsonl"), "{\"id\":\"cli\",\"thread_name\":\"New name\"}\n{\"id\":\"cli\",\"thread_name\":\"Renamed\"}\n{\"id\":").unwrap();
        let result = catalog
            .read(ReadRequest::Sessions {
                offset: 0,
                limit: 50,
            })
            .unwrap();
        let Some(pb::catalog_reply::Kind::Sessions(page)) = result.kind else {
            panic!("{result:?}")
        };
        assert_eq!(page.sessions[0].title, "Renamed");
    }
}

#[cfg(test)]
mod project_tests {
    use super::*;

    fn session(id: &str, cwd: &str) -> Entry {
        Entry {
            summary: Summary {
                source: meerkat_protocol::view::SessionSource::Meerkat,
                source_info: None,
                provider: Provider::Claude,
                session_id: id.into(),
                title: id.into(),
                cwd: cwd.into(),
                updated: std::time::UNIX_EPOCH + std::time::Duration::from_secs(5),
                kind: "external".into(),
                status: "idle".into(),
                capabilities: Default::default(),
                states: Default::default(),
            },
            source: Source::Unavailable,
            alive: false,
        }
    }
    #[test]
    fn visibility_is_applied_before_project_preview_and_session_pagination() {
        let catalog = Catalog::default();
        let mut hidden = session("external-official", "/project");
        hidden.summary.source = SessionSource::ClaudeOfficial;
        let mut third_party = session("external-third-party", "/project");
        third_party.summary.source = SessionSource::ClaudeThirdParty;
        catalog.publish_with_projects(
            vec![hidden, third_party, session("meerkat", "/project")],
            false,
            None,
            listed(&["/project"], &[]),
        );
        let filter = SessionSourceFilter {
            hide_claude_official: true,
            ..Default::default()
        };
        let read = |request| {
            catalog
                .read_filtered_accounted(request, filter, ReplyAllowance::from_permit(None))
                .unwrap()
                .kind
                .unwrap()
        };
        let pb::catalog_reply::Kind::Sessions(first) = read(ReadRequest::Sessions {
            offset: 0,
            limit: 1,
        }) else {
            panic!("expected sessions");
        };
        assert_eq!(first.sessions[0].session_id, "external-third-party");
        assert_eq!((first.total, first.next), (2, Some(1)));
        let pb::catalog_reply::Kind::ProjectSessions(second) = read(ReadRequest::ProjectSessions {
            project: "/project".into(),
            offset: 1,
            limit: 1,
        }) else {
            panic!("expected project sessions");
        };
        assert_eq!(second.sessions[0].session_id, "meerkat");
        assert_eq!((second.total, second.next), (2, None));
        let pb::catalog_reply::Kind::Projects(projects) = read(ReadRequest::Projects {
            offset: 0,
            limit: 1,
        }) else {
            panic!("expected projects");
        };
        assert_eq!(projects.projects[0].total, 2);
        assert_eq!(
            projects.projects[0]
                .sessions
                .iter()
                .map(|s| s.session_id.as_str())
                .collect::<Vec<_>>(),
            ["external-third-party", "meerkat"]
        );
    }

    #[test]
    fn hidden_only_changes_wake_only_subscribers_who_show_the_source() {
        use crate::remote::updates::{Scope, Subscriptions};
        let catalog = Catalog::default();
        let mut updates = catalog.subscribe_updates();
        let mut subscribers = Subscriptions::default();
        let all = "00000000-0000-4000-8000-000000000001";
        let filtered = "00000000-0000-4000-8000-000000000002";
        subscribers.insert(all.into(), Scope::Catalog).unwrap();
        subscribers
            .insert_filtered(
                filtered.into(),
                Scope::Catalog,
                SessionSourceFilter {
                    hide_claude_third_party: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let mut external = session("external", "/project");
        external.summary.source = SessionSource::ClaudeThirdParty;
        catalog.publish(vec![external.clone()], false, None);
        while let Ok(change) = updates.try_recv() {
            subscribers.dirty(&change);
        }
        assert_eq!(subscribers.take(), [all]);
        catalog.publish(vec![external, session("meerkat", "/project")], false, None);
        while let Ok(change) = updates.try_recv() {
            subscribers.dirty(&change);
        }
        let mut notified = subscribers.take();
        notified.sort();
        assert_eq!(notified, [all, filtered]);
    }

    #[test]
    fn subsecond_reorder_notifies_clients_even_with_a_hidden_change_in_the_batch() {
        use crate::remote::updates::{Scope, Subscriptions};
        let catalog = Catalog::default();
        let mut hidden = session("hidden", "/project");
        hidden.summary.source = SessionSource::ClaudeOfficial;
        let mut first = session("first", "/project");
        let mut second = session("second", "/project");
        let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(5);
        // Windows SystemTime rounds sub-100 ns differences away.
        first.summary.updated = at + std::time::Duration::from_micros(2);
        second.summary.updated = at + std::time::Duration::from_micros(1);
        catalog.publish(
            vec![first.clone(), second.clone(), hidden.clone()],
            false,
            None,
        );
        let mut updates = catalog.subscribe_updates();
        let mut subscribers = Subscriptions::default();
        let id = "00000000-0000-4000-8000-000000000001";
        subscribers
            .insert_filtered(
                id.into(),
                Scope::Catalog,
                SessionSourceFilter {
                    hide_claude_official: true,
                    ..Default::default()
                },
            )
            .unwrap();

        second.summary.updated = at + std::time::Duration::from_micros(3);
        hidden.summary.title = "Hidden change".into();
        catalog.publish(vec![second, first, hidden], false, None);
        while let Ok(change) = updates.try_recv() {
            subscribers.dirty(&change);
        }
        assert_eq!(subscribers.take(), [id]);
    }

    pub(super) fn listed(paths: &[&str], gone: &[&str]) -> ProjectsContext {
        let mut projects = crate::projects::ProjectList::default();
        for path in paths {
            projects.add(path);
        }
        ProjectsContext {
            projects: Arc::new(projects),
            gone: Arc::new(gone.iter().map(|p| (*p).to_owned()).collect()),
            ..Default::default()
        }
    }
    fn projects(catalog: &Catalog) -> pb::ProjectsResult {
        let result = catalog
            .read(ReadRequest::Projects {
                offset: 0,
                limit: 50,
            })
            .unwrap();
        match result.kind {
            Some(pb::catalog_reply::Kind::Projects(page)) => page,
            other => panic!("{other:?}"),
        }
    }
    fn catalog(projects: ProjectsContext) -> Catalog {
        let catalog = Catalog::default();
        catalog.publish_with_projects(
            vec![session("a", "/a/app/src"), session("x", "/x")],
            false,
            None,
            projects,
        );
        catalog
    }

    #[test]
    fn projects_come_from_the_list_including_empty_ones() {
        let catalog = catalog(listed(&["/a/app", "/a/idle"], &["/a/idle"]));
        let result = projects(&catalog);
        let rows = &result.projects;
        let ids: Vec<_> = rows.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["/a/app", "/a/idle", "meerkat:temporary"]);
        assert_eq!(rows[0].total, 1);
        assert_eq!(rows[0].updated_ms, 5000);
        assert!(!rows[0].gone);
        assert_eq!(rows[1].total, 0);
        assert!(rows[1].sessions.is_empty());
        assert_eq!(rows[1].updated_ms, 0);
        assert!(rows[1].gone);
        assert!(!result.no_projects);
        let page = catalog
            .read(ReadRequest::ProjectSessions {
                project: "/a/idle".into(),
                offset: 0,
                limit: 10,
            })
            .unwrap();
        let Some(pb::catalog_reply::Kind::ProjectSessions(page)) = page.kind else {
            panic!("{page:?}")
        };
        assert_eq!(page.total, 0);
        assert!(page.sessions.is_empty());
        assert_eq!(page.next, None);
    }

    #[test]
    fn a_meerkat_worktree_session_is_grouped_under_its_project() {
        let mut worktrees = crate::worktrees::Worktrees::default();
        worktrees.insert(crate::worktrees::Record {
            id: "ab12".into(),
            path: "/w/ab12/app".into(),
            main: "/p/app".into(),
            sub: String::new(),
            branch: "meerkat/ab12".into(),
            created_ms: 0,
            state: crate::worktrees::RecordState::Ready,
            owner: None,
        });
        let catalog = Catalog::default();
        catalog.publish_with_projects(
            vec![session("w", "/w/ab12/app/src")],
            false,
            None,
            ProjectsContext {
                worktrees: Arc::new(worktrees),
                ..listed(&["/p/app"], &[])
            },
        );
        let result = projects(&catalog);
        let totals: Vec<_> = result
            .projects
            .iter()
            .map(|p| (p.id.as_str(), p.total))
            .collect();
        assert_eq!(totals, [("/p/app", 1)]);
    }

    #[test]
    fn an_empty_list_puts_every_session_under_no_project() {
        let result = projects(&catalog(ProjectsContext::default()));
        let rows = &result.projects;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "meerkat:temporary");
        assert_eq!(rows[0].total, 2);
        assert!(result.no_projects);
    }

    #[test]
    fn a_session_names_its_listed_project() {
        let result = catalog(listed(&["/a/app"], &[]))
            .read(ReadRequest::Sessions {
                offset: 0,
                limit: 10,
            })
            .unwrap();
        let Some(pb::catalog_reply::Kind::Sessions(page)) = result.kind else {
            panic!("{result:?}")
        };
        let first = &page.sessions[0];
        assert_eq!(first.project_id.as_deref(), Some("/a/app"));
        assert_eq!(first.project_name.as_deref(), Some("app"));
        assert!(!first.temporary);
        assert_eq!(first.kind(), pb::SessionKind::External);
        // A status this build doesn't name is left unspecified.
        assert_eq!(first.status(), pb::SessionStatus::Unspecified);
        assert_eq!(page.sessions[1].project_id, None);
        assert!(page.sessions[1].temporary);
    }
}

#[cfg(test)]
mod update_tests {
    use super::*;
    use crate::{
        agent_history::Message,
        remote::updates::{Change, Scope},
    };

    fn owned(title: &str, text: &str) -> Entry {
        Entry {
            summary: Summary {
                source: meerkat_protocol::view::SessionSource::Meerkat,
                source_info: None,
                provider: Provider::Claude,
                session_id: "owned".into(),
                title: title.into(),
                cwd: "/project".into(),
                updated: std::time::UNIX_EPOCH + std::time::Duration::from_secs(1),
                kind: "owned".into(),
                status: "running".into(),
                capabilities: Default::default(),
                states: Default::default(),
            },
            source: Source::Owned(Transcript {
                context_window: None,
                activity: Vec::new(),
                messages: vec![
                    Message {
                        role: Role::Assistant,
                        text: text.into(),
                        body: Body::Plain,
                        turn_start: false,
                        anchor: None,
                        images: Vec::new(),
                        annotations: Vec::new(),
                    }
                    .into(),
                ],
                warning: None,
                turns: Vec::new(),
                inflight: Default::default(),
                plan: Default::default(),
            }),
            alive: true,
        }
    }
    fn scopes(updates: &mut tokio::sync::broadcast::Receiver<Change>) -> Vec<Scope> {
        let mut scopes = Vec::new();
        while let Ok(change) = updates.try_recv() {
            scopes.push(match change {
                Change::Scope(scope) | Change::ConversationSource { scope, .. } => scope,
                Change::CatalogSources(_) => Scope::Catalog,
                _ => panic!("unexpected {change:?}"),
            });
        }
        scopes
    }

    #[test]
    fn a_transcript_change_notifies_only_its_conversation() {
        let catalog = Catalog::default();
        catalog.publish(vec![owned("Title", "a")], false, None);
        let mut updates = catalog.subscribe_updates();
        let conversation = Scope::Conversation {
            provider: "claude".into(),
            session_id: "owned".into(),
        };
        catalog.publish(vec![owned("Title", "ab")], false, None);
        assert_eq!(scopes(&mut updates), std::slice::from_ref(&conversation));
        catalog.publish(vec![owned("Renamed", "ab")], false, None);
        assert_eq!(scopes(&mut updates), [Scope::Catalog, conversation]);
        catalog.publish(vec![owned("Renamed", "ab")], true, None);
        assert_eq!(scopes(&mut updates), [Scope::Catalog]);
        catalog.publish_with_projects(
            vec![owned("Renamed", "ab")],
            true,
            None,
            super::project_tests::listed(&["/project"], &[]),
        );
        assert_eq!(scopes(&mut updates), [Scope::Catalog]);
    }
}

#[cfg(test)]
mod presence_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn presence_counts_each_phone() {
        let catalog = Catalog::default();
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = calls.clone();
        catalog.on_online(move |online| seen.lock().unwrap().push(online));
        assert!(!catalog.is_online());
        let a = catalog.online();
        assert_eq!(*calls.lock().unwrap(), [true]);
        let b = catalog.online();
        drop(a);
        assert!(catalog.is_online(), "the other phone is still there");
        assert_eq!(*calls.lock().unwrap(), [true]);
        drop(b);
        assert!(!catalog.is_online());
        assert_eq!(*calls.lock().unwrap(), [true, false]);
    }

    #[tokio::test]
    async fn a_deferred_snapshot_is_fresh_after_the_next_publish() {
        let catalog = Catalog::default();
        catalog.defer();
        let publisher = catalog.clone();
        let started = Instant::now();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            publisher.publish(Vec::new(), false, None);
        });
        assert!(catalog.fresh(FRESH_WAIT).await);
        assert!(started.elapsed() >= Duration::from_millis(100));
        assert!(
            catalog.fresh(Duration::ZERO).await,
            "nothing is owed after it"
        );
    }

    #[tokio::test]
    async fn fresh_is_immediate_without_a_deferral() {
        assert!(Catalog::default().fresh(Duration::ZERO).await);
    }

    #[tokio::test]
    async fn fresh_gives_up_after_the_limit() {
        let catalog = Catalog::default();
        catalog.defer();
        let started = Instant::now();
        assert!(!catalog.fresh(Duration::from_millis(50)).await);
        assert!(started.elapsed() < Duration::from_secs(1));
    }
}

#[cfg(test)]
mod attention_tests {
    use super::*;
    #[test]
    fn mobile_baseline_keeps_large_and_handled_notice_ids() {
        let catalog = Catalog::default();
        let page = pb::DesktopAttentionPage {
            notices: (0..200)
                .map(|i| pb::DesktopAttentionNotice {
                    id: i.to_string(),
                    summary: "x".repeat(480),
                    handled: i % 2 == 0,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        assert!(page.encoded_len() > PAGE_BYTES);
        catalog.publish_attention(page.clone());
        assert_eq!(catalog.attention().notices, page.notices);
    }

    #[test]
    fn attention_publication_wakes_catalog_and_read_returns_real_snapshot() {
        let catalog = Catalog::default();
        let mut updates = catalog.1.subscribe();
        let mut page = pb::DesktopAttentionPage {
            revision: 2,
            ..Default::default()
        };
        page.notices.push(pb::DesktopAttentionNotice {
            id: "notice-1".into(),
            summary: "Ready".into(),
            ..Default::default()
        });
        catalog.publish_attention(page.clone());
        assert!(matches!(
            updates.try_recv(),
            Ok(super::super::updates::Change::CatalogSources(_))
        ));
        assert_eq!(catalog.attention(), page.clone());
        catalog.publish_attention(page);
        assert!(
            updates.try_recv().is_err(),
            "unchanged attention never wakes clients"
        );
    }
}
