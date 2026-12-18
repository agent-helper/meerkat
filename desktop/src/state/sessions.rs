//! The conversation window's sessions as the protocol gives them: what is selected, what is
//! watched for it, the drafts written before anything is sent, and the requests that carry
//! them. Everything shown comes from the Hosts' read models (`hosts`); what is kept here is
//! the desktop's own: the selection, composers and drafts, what it last told each Host it
//! looks at, and caches of what it derives from the DTOs (images and earlier pages).
//!
//! A write composed from cached data names the revision it was read at; one that crossed a
//! change comes back as `revision_conflict` and leaves the draft as it was. A draft stays
//! in the desktop until the Host answers the request that carries it, and comes back to its
//! composer when it does not go.

use super::State;
use crate::drafts::{Composer, Notice, Prompt};
use crate::hosts::{OperationStatus, Ticket};
use meerkat_protocol::view::{
    AttachmentOperation, AttentionNotice, AttentionPage, ClientLocale, ClientOperation,
    ClientReplyPayload, ConversationDetail, DeferredForkIntent, DeferredForkState, DesktopProject,
    DesktopSnapshot, GlobalResource, HistoryStatus, HostId, InputState, MessageRole,
    ModelOptionsView, NoticeKind, ObservationOperation, OperationFailure, PendingDetailPage,
    PermissionSelection, Provider, QueuePage, ResourceKey, SessionAddress, SessionConfiguration,
    SessionLocation, SessionMarks, SessionOperation, SessionOriginKind, SessionResource,
    SessionSummary, SubmitMode, SubmittedPrompt,
};
use std::collections::{BTreeMap, HashMap, HashSet};

/// A new session the user writes before its first message; client-only until then.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DraftId(pub u64);

/// What the main window shows: a session of a Host, or a draft not sent yet.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Selection {
    Session {
        host_id: HostId,
        address: SessionAddress,
    },
    Draft(DraftId),
}

impl Selection {
    pub fn session(host_id: &HostId, address: &SessionAddress) -> Self {
        Self::Session {
            host_id: host_id.clone(),
            address: address.clone(),
        }
    }
}

/// Where a draft's session comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// A new session, run at `location`; `source` is the session the draft was started
    /// from, which vouches for a folder of its own (`SessionLocation::Directory`).
    New {
        location: SessionLocation,
        source: Option<SessionAddress>,
    },
    /// A Fork of `source` kept through the reply `through` names, else all of it.
    Fork {
        source: SessionAddress,
        through: Option<String>,
    },
    /// A Fork the Host kept waiting for `source` to finish, made ready: the first message
    /// commits it.
    Deferred {
        source: SessionAddress,
        intent_id: String,
        revision: u64,
    },
}

impl Origin {
    /// The session the draft shows the messages of: a Fork's original.
    pub fn source(&self) -> Option<&SessionAddress> {
        match self {
            Self::New { .. } => None,
            Self::Fork { source, .. } | Self::Deferred { source, .. } => Some(source),
        }
    }
}

/// A draft of a new session: what it will run and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewSession {
    pub host_id: HostId,
    pub provider: Provider,
    pub origin: Origin,
    pub permission: Option<PermissionSelection>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub worktree: bool,
    /// Its first message is on its way, by this request: the session opens with the reply.
    pub sent: Option<Ticket>,
}

/// What the desktop last told a Host of what it looks at; one per connection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Presence {
    view: Option<SessionAddress>,
    list_open: bool,
    /// Mission Control covers the session shown: the wire's `notifications_open`, which
    /// tells the Host the user is not in it.
    notifications_open: bool,
}

/// A request carrying a draft: it comes back to `from`'s composer when it does not go.
#[derive(Clone, Debug)]
struct Sending {
    host_id: HostId,
    from: Selection,
    prompt: Prompt,
    what: Send,
    step: Step,
}

/// What a draft is sent as, once its images are uploaded.
#[derive(Clone, Debug)]
enum Send {
    Input {
        address: SessionAddress,
        mode: SubmitMode,
    },
    Resume(SessionAddress),
    Open(DraftId),
    Edit {
        address: SessionAddress,
        queue_id: String,
        revision: u64,
    },
}

#[derive(Clone, Debug)]
enum Step {
    /// Image `image` goes up in chunks; `uploaded` holds the attachment IDs of those before.
    Uploading {
        ticket: Ticket,
        image: usize,
        upload_id: String,
        sha256: String,
        uploaded: Vec<String>,
    },
    Sent(Ticket),
}

/// A row's mark asked for a session that is not watched: its marks are read first, for the
/// revision the change names.
#[derive(Clone, Debug)]
struct MarksChange {
    archived: Option<bool>,
    unread: Option<bool>,
}

/// A pending request's whole text, read in chunks when the conversation lists it cut short.
#[derive(Clone, Debug, Default)]
pub struct PendingText {
    pub text: String,
    /// Names the version read, for an approval that requires it to have been reviewed.
    pub review_token: Option<String>,
    pub complete: bool,
    reading: Option<Ticket>,
}

/// Earlier pages of a conversation than the one watched, read as the user asks.
#[derive(Clone, Debug, Default)]
pub struct Earlier {
    /// Contiguous pages, oldest first.
    pub pages: Vec<meerkat_protocol::view::TranscriptPage>,
    pub reading: Option<Ticket>,
    pub error: Option<OperationFailure>,
}

/// An image of a message, read once from the Host.
#[derive(Clone, Debug)]
enum Fetched {
    Reading(Ticket),
    Ready(meerkat_presentation::images::Image),
    Failed,
    Removed,
}

/// A Fork waiting for its original to finish: the Host keeps the intent, the desktop the
/// draft that goes with it.
#[derive(Clone, Debug)]
pub struct Deferred {
    pub host_id: HostId,
    pub source: SessionAddress,
    /// Known once the Host answered the ask.
    pub intent_id: Option<String>,
    asked: Option<Ticket>,
    composer: Composer,
}

/// The sessions the conversation window works with.
#[derive(Debug, Default)]
pub struct Chat {
    pub selection: Option<Selection>,
    pub(super) native_tabs: HashMap<Selection, String>,
    /// Last labels of open panes whose sessions are omitted from the filtered index.
    tab_labels: HashMap<(HostId, SessionAddress), SessionSummary>,
    pub composers: HashMap<Selection, Composer>,
    pub drafts: BTreeMap<DraftId, NewSession>,
    next_draft: u64,
    pub(super) next_reference: u64,
    /// The sessions whose resources are watched (every pane of the tab shown), with the keys
    /// asked.
    watched: Vec<(HostId, Vec<ResourceKey>)>,
    /// A pane other than the selected one that is being drawn: `shown` and `transcript` read
    /// it in place of the selection. Set and cleared by the UI around drawing that pane.
    pub drawing: Option<Selection>,
    /// Hosts whose list-wide resources are watched.
    listing: HashSet<HostId>,
    /// The model list watched, once its picker opened.
    models: Option<(HostId, Provider)>,
    presence: HashMap<HostId, Presence>,
    locales: HashMap<HostId, ClientLocale>,
    sending: Vec<Sending>,
    /// A session asked to be joined or resumed, shown once the Host has it.
    pub(super) opening: Option<(HostId, Ticket, Selection)>,
    pub deferred: Option<Deferred>,
    marks: HashMap<Ticket, (HostId, SessionAddress, MarksChange)>,
    /// What was last asked to be read of the viewed session's marks: once per revision.
    marked_read: Option<(HostId, SessionAddress, u64)>,
    /// Attention revisions already acknowledged for the session viewed.
    acknowledged: Option<(HostId, u64)>,
    /// Fork offers the user put aside, by session.
    pub dismissed: HashSet<(HostId, SessionAddress)>,
    /// Agents whose plugin install was asked from the offer above the window, which says
    /// what it came to until put away.
    pub integration_asked: HashSet<Provider>,
    /// What the Host's own last change of each Agent's plugin came to, as put away from
    /// above the window: a later outcome shows again.
    pub update_dismissed: HashMap<Provider, meerkat_protocol::view::IntegrationAutoUpdate>,
    images: HashMap<(HostId, SessionAddress, String), Fetched>,
    pub earlier: HashMap<(HostId, SessionAddress), Earlier>,
    pub pending_texts: HashMap<(HostId, SessionAddress, String), PendingText>,
    /// The answers put together for questions pending, by Host, session and request.
    pub answers: HashMap<(HostId, SessionAddress, String), super::answers::AnswerDraft>,
}

/// The session the window shows and what the Host says of it, as far as read.
pub struct Shown<'a> {
    pub host_id: &'a HostId,
    /// `None` for a new session's draft.
    pub address: Option<&'a SessionAddress>,
    pub summary: Option<&'a SessionSummary>,
    pub detail: Option<&'a ConversationDetail>,
    pub configuration: Option<&'a SessionConfiguration>,
    pub queue: Option<&'a QueuePage>,
    pub draft: Option<&'a NewSession>,
    /// Connected: writes can go.
    pub online: bool,
}

impl Shown<'_> {
    pub fn provider(&self) -> Option<Provider> {
        self.draft
            .map(|draft| draft.provider)
            .or(self.address.map(|address| address.provider))
    }
    pub fn cwd(&self) -> &str {
        self.summary.map_or("", |summary| summary.cwd.as_str())
    }
    /// A session open in another process and only viewed here, as long as it runs or is
    /// held there.
    pub fn external(&self) -> bool {
        self.draft.is_none() && self.summary.is_some_and(viewed_only)
    }
    /// A session of the history no process runs: a message resumes it.
    pub fn resumable(&self) -> bool {
        self.draft.is_none()
            && !self.external()
            && self
                .summary
                .is_some_and(|s| s.state.read_only && s.capabilities.resume)
    }
}

/// Whether `summary`'s session is open in another process and only viewed here: another
/// process's own, or the Host's own once another process continued it. The Host lists its
/// own session read-only too while it offers a Fork in its place (held when sent to) or
/// lets it go after the turn running (opened elsewhere meanwhile); those are not views.
pub fn viewed_only(summary: &SessionSummary) -> bool {
    let Some(presentation) = summary.presentation.as_ref() else {
        return false;
    };
    match presentation.kind {
        SessionOriginKind::External => !summary.capabilities.enqueue,
        SessionOriginKind::Owned => {
            summary.state.read_only && !presentation.fork_offer && !presentation.elsewhere
        }
        _ => false,
    }
}

/// The address of `selection`'s session, or of the session a Fork draft shows.
fn watched_address<'a>(
    chat: &'a Chat,
    selection: &'a Selection,
) -> Option<(&'a HostId, &'a SessionAddress)> {
    match selection {
        Selection::Session { host_id, address } => Some((host_id, address)),
        Selection::Draft(id) => {
            let draft = chat.drafts.get(id)?;
            Some((&draft.host_id, draft.origin.source()?))
        }
    }
}

/// The resources watched for the session shown: its messages, settings, queue, marks and
/// worktree come and go together, as one subscription.
pub fn session_keys(address: &SessionAddress) -> Vec<ResourceKey> {
    [
        SessionResource::Conversation,
        SessionResource::Configuration,
        SessionResource::Queue,
        SessionResource::Marks,
        SessionResource::Worktree,
    ]
    .into_iter()
    .map(|resource| ResourceKey::Session {
        session: address.clone(),
        resource,
    })
    .collect()
}

/// What every Host's list shows beyond its root projection, as one subscription: its
/// notices and history status, and for its owner the plugins and the Agents' CLIs the offer
/// to install a plugin reads (Settings watches them too while open; a key stays watched
/// while any area holds it). The project list's own resource is the project dialogs'
/// (`projects`): the sidebar lists the projects of the root projection.
pub fn listing_keys(owner: bool) -> Vec<ResourceKey> {
    let mut keys = vec![GlobalResource::Attention, GlobalResource::History];
    if owner {
        keys.extend([GlobalResource::Integrations, GlobalResource::Runtimes]);
    }
    keys.into_iter().map(ResourceKey::Global).collect()
}

fn client_locale(locale: meerkat_presentation::language::Locale) -> ClientLocale {
    match locale {
        meerkat_presentation::language::Locale::Chinese => ClientLocale::Chinese,
        meerkat_presentation::language::Locale::English => ClientLocale::English,
    }
}

/// Lowercase hexadecimal SHA-256 of `bytes`, as an upload names what it carries.
fn sha256_hex(bytes: &[u8]) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
    digest.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// The messages of a page and the earlier ones read before it, oldest first.
pub struct Transcript<'a> {
    pub earlier: Vec<&'a meerkat_protocol::view::TranscriptPage>,
    pub latest: &'a meerkat_protocol::view::TranscriptPage,
}

impl<'a> Transcript<'a> {
    fn pages(&self) -> impl Iterator<Item = &'a meerkat_protocol::view::TranscriptPage> + '_ {
        self.earlier.iter().copied().chain([self.latest])
    }
    /// Every message, by its place in the whole session.
    pub fn messages(
        &self,
    ) -> impl Iterator<Item = (u64, &'a meerkat_protocol::view::MessageView)> + '_ {
        self.pages().flat_map(|page| {
            page.messages
                .iter()
                .enumerate()
                .map(move |(at, message)| (page.start + at as u64, message))
        })
    }
    pub fn activities(
        &self,
    ) -> impl Iterator<Item = &'a meerkat_protocol::view::ActivityView> + '_ {
        self.pages().flat_map(|page| &page.activities)
    }
    pub fn usage(&self) -> impl Iterator<Item = &'a meerkat_protocol::view::TurnUsage> + '_ {
        self.pages().flat_map(|page| &page.usage)
    }
    /// Where earlier messages are read from, when there are any.
    pub fn before(&self) -> Option<u64> {
        self.pages().next().and_then(|page| page.previous_before)
    }
}

impl State {
    pub(crate) fn history_tab_addresses(&self) -> Vec<(HostId, SessionAddress)> {
        let mut addresses = Vec::new();
        let closed = self.tabs.closed.iter().flat_map(|closed| {
            closed
                .layout
                .as_ref()
                .map_or_else(|| vec![closed.tab.clone()], |layout| layout.panes())
        });
        for pane in self
            .tab_order()
            .iter()
            .flat_map(|tab| self.panes_of(tab))
            .chain(closed)
            .chain(self.last_selection.values().flatten().cloned())
        {
            if let Some((host, address)) = watched_address(&self.chat, &pane) {
                addresses.push((host.clone(), address.clone()));
                if let Some(native) = self.chat.native_tabs.get(&pane)
                    && let Ok(native) = SessionAddress::new(address.provider, native.clone())
                {
                    addresses.push((host.clone(), native));
                }
            }
        }
        addresses
    }

    // ---- What is read ----

    /// The root projection of `host_id`, as last read.
    pub fn snapshot(&self, host_id: &HostId) -> Option<&DesktopSnapshot> {
        Some(self.hosts.slot(host_id)?.read_model.snapshot()?.0)
    }

    /// The Host a new session without a project starts on: that of the session or draft
    /// shown, else the one Host the sidebar lists, else the one Settings manage
    /// ([`Hosts::settings_host`]).
    ///
    /// [`Hosts::settings_host`]: crate::hosts::Hosts::settings_host
    pub fn current_host(&self) -> Option<&HostId> {
        let shown = self.shown().map(|shown| shown.host_id);
        shown
            .filter(|host| self.hosts.slot(host).is_some())
            .or_else(|| self.scoped_id())
            .or(self.hosts.settings_host().map(|slot| &slot.host_id))
    }

    fn cached(&self, host_id: &HostId, key: &ResourceKey) -> Option<&ClientReplyPayload> {
        Some(
            self.hosts
                .slot(host_id)?
                .read_model
                .get(key)?
                .payload
                .as_ref(),
        )
    }

    pub(super) fn session_resource(
        &self,
        host_id: &HostId,
        address: &SessionAddress,
        resource: SessionResource,
    ) -> Option<&ClientReplyPayload> {
        let key = ResourceKey::Session {
            session: address.clone(),
            resource,
        };
        self.cached(host_id, &key)
    }

    pub fn summary(&self, host_id: &HostId, address: &SessionAddress) -> Option<&SessionSummary> {
        let snapshot = self.snapshot(host_id)?;
        snapshot.sessions.iter().find(|s| s.address == *address)
    }

    pub(super) fn tab_label(
        &self,
        host_id: &HostId,
        address: &SessionAddress,
    ) -> Option<&SessionSummary> {
        self.summary(host_id, address).or_else(|| {
            self.chat
                .tab_labels
                .get(&(host_id.clone(), address.clone()))
        })
    }

    pub(super) fn change_session_source_filter(
        &mut self,
        filter: meerkat_protocol::view::SessionSourceFilter,
    ) {
        // An open pane continues to use its direct conversation watch even if its session
        // is omitted from the index. Keep its label and project grouping from that index.
        let mut open: HashMap<HostId, HashSet<SessionAddress>> = HashMap::new();
        for pane in self.tab_order().iter().flat_map(|tab| self.panes_of(tab)) {
            if let Some((host, address)) = watched_address(&self.chat, &pane) {
                open.entry(host.clone())
                    .or_default()
                    .insert(address.clone());
            }
        }
        for (host, addresses) in open {
            let labels: Vec<_> = self
                .snapshot(&host)
                .into_iter()
                .flat_map(|snapshot| &snapshot.sessions)
                .filter(|session| addresses.contains(&session.address))
                .cloned()
                .collect();
            self.chat.tab_labels.extend(
                labels
                    .into_iter()
                    .map(|session| ((host.clone(), session.address.clone()), session)),
            );
        }
        self.hosts.set_session_source_filter(filter);
        self.toasts.clear_attention();
        self.pane_alerts.clear();
        self.chat.acknowledged = None;
    }

    fn marks_of(&self, host_id: &HostId, address: &SessionAddress) -> Option<&SessionMarks> {
        match self.session_resource(host_id, address, SessionResource::Marks)? {
            ClientReplyPayload::Marks(marks) => Some(marks),
            _ => None,
        }
    }

    pub fn attention(&self, host_id: &HostId) -> Option<&AttentionPage> {
        match self.cached(host_id, &ResourceKey::Global(GlobalResource::Attention))? {
            ClientReplyPayload::Attention(page) => Some(page),
            _ => None,
        }
    }

    pub fn history(&self, host_id: &HostId) -> Option<&HistoryStatus> {
        match self.cached(host_id, &ResourceKey::Global(GlobalResource::History))? {
            ClientReplyPayload::History(status) => Some(status),
            _ => None,
        }
    }

    /// The projects of `host_id`, as its root projection lists them.
    pub fn listed_projects(&self, host_id: &HostId) -> &[DesktopProject] {
        self.snapshot(host_id)
            .map_or(&[], |snapshot| snapshot.projects.as_slice())
    }

    pub fn models(&self, host_id: &HostId, provider: Provider) -> Option<&ModelOptionsView> {
        match self.cached(host_id, &ResourceKey::Models(provider))? {
            ClientReplyPayload::Models(models) => Some(models),
            _ => None,
        }
    }

    pub fn deferred_intent(&self) -> Option<&DeferredForkIntent> {
        let deferred = self.chat.deferred.as_ref()?;
        let key = ResourceKey::DeferredFork(deferred.intent_id.clone()?);
        match self.cached(&deferred.host_id, &key)? {
            ClientReplyPayload::DeferredFork(intent) => Some(intent),
            _ => None,
        }
    }

    /// Whether `host_id` is this machine's Host.
    pub fn is_local(&self, host_id: &HostId) -> bool {
        self.hosts.local_id() == Some(host_id)
    }

    /// What the window shows, as far as read.
    pub fn shown(&self) -> Option<Shown<'_>> {
        self.shown_of(
            self.chat
                .drawing
                .as_ref()
                .or(self.chat.selection.as_ref())?,
        )
    }

    /// What the pane `selection` shows, as far as read.
    pub fn shown_of<'a>(&'a self, selection: &'a Selection) -> Option<Shown<'a>> {
        let (host_id, address, draft) = match selection {
            Selection::Session { host_id, address } => (host_id, Some(address), None),
            Selection::Draft(id) => {
                let draft = self.chat.drafts.get(id)?;
                (&draft.host_id, None, Some(draft))
            }
        };
        let slot = self.hosts.slot(host_id);
        let watched = address.or(draft.and_then(|d| d.origin.source()));
        let resource = |resource| watched.and_then(|a| self.session_resource(host_id, a, resource));
        Some(Shown {
            host_id,
            address,
            summary: watched.and_then(|a| self.summary(host_id, a)),
            detail: match resource(SessionResource::Conversation) {
                Some(ClientReplyPayload::Conversation(detail)) => Some(detail),
                _ => None,
            },
            configuration: match resource(SessionResource::Configuration) {
                Some(ClientReplyPayload::SessionConfiguration(c)) if address.is_some() => Some(c),
                _ => None,
            },
            queue: match resource(SessionResource::Queue) {
                Some(ClientReplyPayload::Queue(queue)) if address.is_some() => Some(queue),
                _ => None,
            },
            draft,
            online: slot.is_some_and(|slot| {
                slot.connection_state == meerkat_client::ConnectionState::Connected
            }),
        })
    }

    /// The messages shown: the watched page, after the earlier pages read.
    pub fn transcript(&self) -> Option<Transcript<'_>> {
        self.transcript_of(
            self.chat
                .drawing
                .as_ref()
                .or(self.chat.selection.as_ref())?,
        )
    }

    /// The messages the pane `selection` shows.
    pub fn transcript_of<'a>(&'a self, selection: &'a Selection) -> Option<Transcript<'a>> {
        let shown = self.shown_of(selection)?;
        let detail = shown.detail?;
        let earlier = self
            .chat
            .earlier
            .get(&(shown.host_id.clone(), detail.session.clone()))
            .map(|earlier| {
                // Only pages that end where the next one starts.
                let mut pages: Vec<_> = Vec::new();
                let mut next = detail.transcript.start;
                for page in earlier.pages.iter().rev() {
                    if page.start + page.messages.len() as u64 != next {
                        break;
                    }
                    next = page.start;
                    pages.push(page);
                }
                pages.reverse();
                pages
            })
            .unwrap_or_default();
        Some(Transcript {
            earlier,
            latest: &detail.transcript,
        })
    }

    /// Image `id` of the session shown, once read; `None` while it is read or when it
    /// cannot be.
    #[cfg(test)]
    pub fn message_image(&self, id: &str) -> Option<meerkat_presentation::images::Image> {
        let shown = self.shown()?;
        self.message_image_in(&shown, id)
    }

    pub(crate) fn message_image_in(
        &self,
        shown: &Shown<'_>,
        id: &str,
    ) -> Option<meerkat_presentation::images::Image> {
        let session = &shown.detail?.session;
        match self
            .chat
            .images
            .get(&(shown.host_id.clone(), session.clone(), id.to_owned()))?
        {
            Fetched::Ready(image) => Some(image.clone()),
            _ => None,
        }
    }

    /// A single pass over this pane's images, avoiding a transcript scan per image.
    pub(crate) fn message_image_statuses_in(
        &self,
        key: &Selection,
    ) -> HashMap<String, (bool, bool)> {
        let Some(shown) = self.shown_of(key) else {
            return HashMap::new();
        };
        let Some(detail) = shown.detail else {
            return HashMap::new();
        };
        let Some(transcript) = self.transcript_of(key) else {
            return HashMap::new();
        };
        let mut statuses: HashMap<String, (bool, bool)> = HashMap::new();
        for (_, message) in transcript.messages() {
            for image in &message.images {
                let fetched = self.chat.images.get(&(
                    shown.host_id.clone(),
                    detail.session.clone(),
                    image.id.clone(),
                ));
                let loading = matches!(fetched, Some(Fetched::Reading(_)));
                let removed = (message.role == MessageRole::Assistant && image.metadata.is_none())
                    || matches!(fetched, Some(Fetched::Removed));
                let status = statuses.entry(image.id.clone()).or_default();
                status.0 |= loading;
                status.1 |= removed;
            }
        }
        statuses
    }

    /// Test convenience wrapper over the same pane image status snapshot GPUI reads.
    #[cfg(test)]
    pub fn message_image_loading(&self, id: &str) -> bool {
        self.chat.selection.as_ref().is_some_and(|key| {
            self.message_image_statuses_in(key)
                .get(id)
                .is_some_and(|status| status.0)
        })
    }

    pub fn message_image_removed(&self, id: &str) -> bool {
        self.chat
            .drawing
            .as_ref()
            .or(self.chat.selection.as_ref())
            .is_some_and(|key| self.message_image_removed_in(key, id))
    }

    pub(crate) fn message_image_removed_in(&self, key: &Selection, id: &str) -> bool {
        let Some(shown) = self.shown_of(key) else {
            return false;
        };
        let Some(detail) = shown.detail else {
            return false;
        };
        // Unavailable reply references arrive with the transcript, before an image read.
        // Use them on the first frame and after every desktop restart.
        if self.transcript_of(key).is_some_and(|transcript| {
            transcript.pages().any(|page| {
                page.messages.iter().any(|message| {
                    message.role == MessageRole::Assistant
                        && message
                            .images
                            .iter()
                            .any(|image| image.id == id && image.metadata.is_none())
                })
            })
        }) {
            return true;
        }
        matches!(
            self.chat
                .images
                .get(&(shown.host_id.clone(), detail.session.clone(), id.to_owned())),
            Some(Fetched::Removed)
        )
    }

    pub(super) fn retry_image(&mut self, id: &str) {
        if self.message_image_removed(id) {
            return;
        }
        let Some(shown) = self.shown() else { return };
        let Some(detail) = shown.detail else { return };
        let host = shown.host_id.clone();
        let session = detail.session.clone();
        if !self.transcript().is_some_and(|t| {
            t.pages().any(|p| {
                p.messages
                    .iter()
                    .any(|m| m.images.iter().any(|image| image.id == id))
            })
        }) {
            return;
        }
        let key = (host.clone(), session.clone(), id.to_owned());
        if matches!(self.chat.images.get(&key), Some(Fetched::Reading(_))) {
            return;
        }
        if let Ok(ticket) = self.hosts.submit(
            &host,
            ClientOperation::ReadImage {
                session,
                image_id: id.to_owned(),
            },
        ) {
            self.chat.images.insert(key, Fetched::Reading(ticket));
        }
    }

    /// The whole text of pending request `id` of the session shown, when it was read.
    pub fn pending_text(&self, id: &str) -> Option<&PendingText> {
        let shown = self.shown()?;
        let session = &shown.detail?.session;
        self.chat
            .pending_texts
            .get(&(shown.host_id.clone(), session.clone(), id.to_owned()))
    }

    /// The composer the window shows; an empty one when nothing was written in it yet.
    pub fn shown_composer(&self) -> &Composer {
        static EMPTY: Composer = Composer::EMPTY;
        self.chat
            .selection
            .as_ref()
            .and_then(|selection| self.chat.composers.get(selection))
            .unwrap_or(&EMPTY)
    }

    /// The folder of the session shown; empty when unknown.
    pub fn shown_cwd(&self) -> &str {
        self.shown().map_or("", |shown| {
            shown.summary.map_or("", |summary| summary.cwd.as_str())
        })
    }

    /// Whether the window shows something that takes a message here, and so images for its
    /// draft: not Settings, a draft or a session that takes one.
    pub fn takes_input(&self) -> bool {
        if self.settings_open {
            return false;
        }
        let Some(shown) = self.shown() else {
            return false;
        };
        if shown.draft.is_some() {
            return true;
        }
        let Some(summary) = shown.summary else {
            return false;
        };
        !shown.external()
            && !self.fork_offered(shown.host_id, summary)
            && (summary.capabilities.send
                || summary.capabilities.enqueue
                || shown.resumable()
                || self.offer_put_aside(shown.host_id, summary))
    }

    /// Whether the Host offers a Fork in place of `summary`'s session, held elsewhere, and
    /// the user has not put the offer aside.
    pub fn fork_offered(&self, host_id: &HostId, summary: &SessionSummary) -> bool {
        summary.presentation.as_ref().is_some_and(|p| p.fork_offer)
            && !self.offer_put_aside(host_id, summary)
    }

    /// Whether the user put aside the Host's Fork offer of `summary`'s session: the next
    /// message tries the session again, which the Host takes once nothing else holds it
    /// (it lists the session read-only until then) and refuses while something does.
    pub fn offer_put_aside(&self, host_id: &HostId, summary: &SessionSummary) -> bool {
        summary.presentation.as_ref().is_some_and(|p| p.fork_offer)
            && self
                .chat
                .dismissed
                .contains(&(host_id.clone(), summary.address.clone()))
    }

    // ---- Selection, watches and presence ----

    /// Shows `selection`: its session's resources are watched in place of the last one's.
    pub(super) fn select(&mut self, selection: Selection) {
        self.follow_host(&selection);
        self.select_in_place(selection);
    }

    /// Shows `selection` without moving the sidebar's Host: a tab chosen. Unless kept as a
    /// tab, it takes the preview's place.
    pub(super) fn select_in_place(&mut self, selection: Selection) {
        self.preview_selected(&selection);
        self.chat.selection = Some(selection);
        self.follow_selection();
    }

    /// Watches what every pane of the tab shown shows, and stops watching what no pane does.
    pub(super) fn follow_selection(&mut self) {
        self.retain_open_tabs();
        let panes = match self.active_tab() {
            Some(tab) => self.panes_of(&tab),
            None => self.chat.selection.iter().cloned().collect(),
        };
        let mut wanted: Vec<(HostId, Vec<ResourceKey>)> = Vec::new();
        for pane in &panes {
            if let Some((host, address)) = watched_address(&self.chat, pane) {
                let entry = (host.clone(), session_keys(address));
                if !wanted.contains(&entry) {
                    wanted.push(entry);
                }
            }
        }
        if wanted != self.chat.watched {
            let old = std::mem::take(&mut self.chat.watched);
            for (host, keys) in &old {
                if !wanted.contains(&(host.clone(), keys.clone())) {
                    self.hosts.unwatch(host, keys.clone());
                }
            }
            for (host, keys) in wanted {
                let kept = old.contains(&(host.clone(), keys.clone()));
                if kept || self.hosts.watch(&host, keys.clone()).is_ok() {
                    self.chat.watched.push((host, keys));
                }
            }
        }
        self.fetch_shown();
        // The model list follows the Agent of the selected pane.
        if let Some((host, provider)) = self.chat.models.clone()
            && self
                .chat
                .selection
                .as_ref()
                .and_then(|s| self.shown_of(s))
                .and_then(|s| Some((s.host_id.clone(), s.provider()?)))
                != Some((host.clone(), provider))
        {
            self.hosts
                .unwatch(&host, vec![ResourceKey::Models(provider)]);
            self.chat.models = None;
        }
    }

    /// Inactive tabs keep their last view, but only visible panes subscribe to updates.
    pub(super) fn retain_open_tabs(&mut self) {
        let wanted: Vec<_> = self
            .tabs
            .pinned
            .iter()
            .chain(self.tabs.preview.iter())
            .flat_map(|tab| self.panes_of(tab))
            .filter_map(|pane| {
                let (host, address) = watched_address(&self.chat, &pane)?;
                Some((host.clone(), session_keys(address)))
            })
            .collect();
        if !self.chat.tab_labels.is_empty() {
            let open: HashSet<_> = wanted
                .iter()
                .filter_map(|(host, keys)| match keys.first()? {
                    ResourceKey::Session { session, .. } => Some((host, session)),
                    _ => None,
                })
                .collect();
            self.chat
                .tab_labels
                .retain(|(host, address), _| open.contains(&(host, address)));
        }
        self.hosts.retain_tab_resources(&wanted);
    }

    /// Whether focusing this pane would reuse the existing model subscription.
    pub fn models_watched(&self, selection: &Selection) -> bool {
        self.shown_of(selection).is_some_and(|shown| {
            self.chat.models.as_ref().is_some_and(|(host, provider)| {
                host == shown.host_id && Some(*provider) == shown.provider()
            })
        })
    }

    /// The model list of the Agent shown is wanted: watched from now on, while it shows.
    pub(super) fn want_models(&mut self) {
        let Some((host, provider)) = self
            .shown()
            .and_then(|s| Some((s.host_id.clone(), s.provider()?)))
        else {
            return;
        };
        if self.chat.models == Some((host.clone(), provider)) {
            return;
        }
        if let Some((old, provider)) = self.chat.models.take() {
            self.hosts
                .unwatch(&old, vec![ResourceKey::Models(provider)]);
        }
        if self
            .hosts
            .watch(&host, vec![ResourceKey::Models(provider)])
            .is_ok()
        {
            self.chat.models = Some((host, provider));
        }
    }

    /// Tells each Host what changed of what it follows of this connection: the session
    /// shown, whether the list is open and Mission Control covers it, and the language.
    pub(super) fn tell_hosts(&mut self) {
        let hosts: Vec<HostId> = self.hosts.listed().map(|s| s.host_id.clone()).collect();
        let locale = client_locale(self.locale());
        for host in hosts {
            let presence = Presence {
                view: match &self.chat.selection {
                    Some(Selection::Session { host_id, address })
                        if *host_id == host && self.active_project_files().is_none() =>
                    {
                        Some(address.clone())
                    }
                    _ => None,
                },
                list_open: self.chat_open,
                notifications_open: self.mission.is_some(),
            };
            let sent = self.chat.presence.get(&host).cloned();
            if sent.as_ref().map(|s| &s.view) != Some(&presence.view)
                && self
                    .hosts
                    .submit(&host, ClientOperation::SetClientView(presence.view.clone()))
                    .is_err()
            {
                continue;
            }
            if sent.as_ref().is_none_or(|s| {
                (s.list_open, s.notifications_open)
                    != (presence.list_open, presence.notifications_open)
            }) {
                let _ = self.hosts.submit(
                    &host,
                    ClientOperation::SetClientPresence {
                        list_open: presence.list_open,
                        notifications_open: presence.notifications_open,
                    },
                );
            }
            self.chat.presence.insert(host.clone(), presence);
            if self.chat.locales.get(&host) != Some(&locale)
                && self
                    .hosts
                    .submit(&host, ClientOperation::SetClientLocale(locale))
                    .is_ok()
            {
                self.chat.locales.insert(host, locale);
            }
        }
    }

    /// What a Host's client reported, once the read model took it: a new connection is
    /// told again what this one looks at, and what changed is followed.
    /// What was told or watched of a Host that is gone from the desktop.
    pub(super) fn forget_host_views(&mut self, host_id: &HostId) {
        self.toasts.reset_host(host_id);
        self.chat.presence.remove(host_id);
        self.chat.locales.remove(host_id);
        self.chat.listing.remove(host_id);
    }

    pub(super) fn refresh_image_failures(
        &mut self,
        host: &HostId,
        event: &crate::hosts::ClientUpdate,
    ) {
        match event {
            crate::hosts::ClientUpdate::Connected { .. } => {
                self.chat
                    .images
                    .retain(|(h, _, _), value| h != host || !matches!(value, Fetched::Failed));
            }
            crate::hosts::ClientUpdate::Changed {
                resources: changes, ..
            } => {
                for (key, cached) in changes {
                    if let ResourceKey::Session {
                        session,
                        resource: SessionResource::Conversation,
                    } = key
                        && cached.is_some()
                    {
                        self.chat.images.retain(|(h, s, _), value| {
                            h != host || s != session || !matches!(value, Fetched::Failed)
                        });
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn client_changed(&mut self, host_id: &HostId, connected: bool) {
        if connected {
            self.recover_expired_tabs(host_id);
            self.toasts.reset_host(host_id);
            self.chat.presence.remove(host_id);
            self.chat.locales.remove(host_id);
            let owner = self.hosts.slot(host_id).is_some_and(|slot| {
                slot.client.role() == meerkat_protocol::view::DeviceRole::Owner
            });
            if self.chat.listing.insert(host_id.clone())
                && self.hosts.watch(host_id, listing_keys(owner)).is_err()
            {
                self.chat.listing.remove(host_id);
            }
        }
        self.follow_selection();
        self.read_viewed();
        self.deferred_changed();
        self.prune_answers();
    }

    // ---- Derived caches ----

    /// Reads the images and the cut-short pending requests of the session shown that are not
    /// read yet.
    fn fetch_shown(&mut self) {
        let panes = self
            .active_tab()
            .map(|tab| self.panes_of(&tab))
            .unwrap_or_else(|| self.chat.selection.iter().cloned().collect());
        for pane in panes {
            self.fetch_pane(&pane);
        }
    }

    fn fetch_pane(&mut self, pane: &Selection) {
        let Some(shown) = self.shown_of(pane) else {
            return;
        };
        let Some(detail) = shown.detail else {
            return;
        };
        if detail.reading {
            return;
        }
        let host = shown.host_id.clone();
        let session = detail.session.clone();
        let images: Vec<String> = self
            .transcript_of(pane)
            .into_iter()
            .flat_map(|t| {
                t.pages()
                    .flat_map(|p| p.messages.iter())
                    .collect::<Vec<_>>()
            })
            .flat_map(|message| {
                message.images.iter().filter(move |image| {
                    message.role != MessageRole::Assistant || image.metadata.is_some()
                })
            })
            .map(|image| image.id.clone())
            .collect();
        let pending: Vec<String> = detail
            .pending
            .iter()
            .filter(|pending| pending.detail_truncated)
            .map(|pending| pending.id.clone())
            .collect();
        for id in images {
            let key = (host.clone(), session.clone(), id.clone());
            if self.chat.images.contains_key(&key) {
                continue;
            }
            let operation = ClientOperation::ReadImage {
                session: session.clone(),
                image_id: id,
            };
            if let Ok(ticket) = self.hosts.submit(&host, operation) {
                self.chat.images.insert(key, Fetched::Reading(ticket));
            }
        }
        for id in pending {
            let key = (host.clone(), session.clone(), id);
            let text = self.chat.pending_texts.entry(key.clone()).or_default();
            if text.complete || text.reading.is_some() {
                continue;
            }
            text.text.clear();
            self.read_pending(&key, None);
        }
    }

    fn read_pending(&mut self, key: &(HostId, SessionAddress, String), cursor: Option<String>) {
        let operation = ClientOperation::ReadPendingDetail {
            session: key.1.clone(),
            pending_id: key.2.clone(),
            cursor,
            max_bytes: meerkat_protocol::view::MAX_DETAIL_CHUNK_BYTES,
        };
        if let Ok(ticket) = self.hosts.submit(&key.0, operation)
            && let Some(text) = self.chat.pending_texts.get_mut(key)
        {
            text.reading = Some(ticket);
        }
    }

    /// Reads earlier messages of the session shown, before those it shows.
    pub(super) fn read_earlier(&mut self) {
        let Some(shown) = self.shown() else {
            return;
        };
        let Some(before) = self.transcript().and_then(|t| t.before()) else {
            return;
        };
        let key = (
            shown.host_id.clone(),
            shown.detail.map(|d| d.session.clone()).unwrap(),
        );
        if self
            .chat
            .earlier
            .get(&key)
            .is_some_and(|e| e.reading.is_some())
        {
            return;
        }
        let operation = ClientOperation::ReadConversation {
            session: key.1.clone(),
            before: Some(before),
            limit: meerkat_protocol::view::MAX_DESKTOP_PAGE_ITEMS,
        };
        if let Ok(ticket) = self.hosts.submit(&key.0, operation) {
            self.chat.earlier.entry(key).or_default().reading = Some(ticket);
        }
    }

    /// The session viewed is marked read, and its finished turns' notices handled, once per
    /// change: the Host no longer follows what the desktop shows (see `tell_hosts`).
    pub(super) fn read_viewed(&mut self) {
        // The notification list opens over the session, which stays in view.
        let viewing =
            self.chat_open && !self.settings_open && self.active_project_files().is_none();
        let Some(Selection::Session { host_id, address }) = self.chat.selection.clone() else {
            return;
        };
        if !viewing {
            return;
        }
        if let Some(marks) = self.marks_of(&host_id, &address)
            && marks.unread
            && self.chat.marked_read != Some((host_id.clone(), address.clone(), marks.revision))
        {
            let operation = ClientOperation::Sessions(SessionOperation::SetMarks {
                session: address.clone(),
                expected_revision: marks.revision,
                archived: None,
                unread: Some(false),
            });
            let revision = marks.revision;
            if self.hosts.submit(&host_id, operation).is_ok() {
                self.chat.marked_read = Some((host_id.clone(), address.clone(), revision));
            }
        }
        let Some(page) = self.attention(&host_id) else {
            return;
        };
        if self.chat.acknowledged == Some((host_id.clone(), page.revision)) {
            return;
        }
        let ids: Vec<String> = page
            .notices
            .iter()
            .filter(|n| {
                n.session == address
                    && !n.handled
                    && matches!(n.kind, NoticeKind::Completed | NoticeKind::Failed)
            })
            .map(|n| n.id.clone())
            .collect();
        let revision = page.revision;
        if ids.is_empty() {
            return;
        }
        let operation = ClientOperation::Observe(ObservationOperation::AcknowledgeAttention {
            source_filter: self.config.external_sessions.source_filter(),
            expected_revision: revision,
            ids,
        });
        if self.hosts.submit(&host_id, operation).is_ok() {
            self.chat.acknowledged = Some((host_id, revision));
        }
    }

    // ---- Replies ----

    /// How a request ended, once `hosts` recorded it: a session the user waits for opens,
    /// a draft that did not go comes back, what was read is kept.
    pub(super) fn replied(&mut self, host_id: &HostId, ticket: Ticket) {
        let Some(status) = self.hosts.operation(ticket).map(|r| r.status.clone()) else {
            return;
        };
        if matches!(status, OperationStatus::Queued) {
            return;
        }
        if self.answer_replied(ticket, &status) {
            return;
        }
        let payload = match &status {
            OperationStatus::Replied(payload) => Some(payload.clone()),
            _ => None,
        };
        if let Some(at) = self
            .chat
            .sending
            .iter()
            .position(|s| s.step.ticket() == ticket)
        {
            return self.send_replied(at, status);
        }
        if let Some((host, opening, selection)) = self.chat.opening.clone()
            && opening == ticket
        {
            self.chat.opening = None;
            if let Some(payload) = &payload
                && let ClientReplyPayload::SessionOpened(opened) = payload.as_ref()
                && self.chat.selection.as_ref() == Some(&selection)
            {
                self.select(Selection::session(&host, &opened.session));
            }
            return;
        }
        if let Some((host, address, change)) = self.chat.marks.remove(&ticket) {
            if let Some(payload) = &payload
                && let ClientReplyPayload::Marks(marks) = payload.as_ref()
            {
                let operation = ClientOperation::Sessions(SessionOperation::SetMarks {
                    session: address,
                    expected_revision: marks.revision,
                    archived: change.archived,
                    unread: change.unread,
                });
                let _ = self.hosts.submit(&host, operation);
            }
            return;
        }
        if let Some(deferred) = &mut self.chat.deferred
            && deferred.asked == Some(ticket)
        {
            deferred.asked = None;
            match payload.as_deref() {
                Some(ClientReplyPayload::DeferredFork(intent)) => {
                    let id = intent.id.clone();
                    deferred.intent_id = Some(id.clone());
                    let host = deferred.host_id.clone();
                    let _ = self.hosts.watch(&host, vec![ResourceKey::DeferredFork(id)]);
                }
                _ => self.deferred_gone(),
            }
            return;
        }
        let image = self
            .chat
            .images
            .iter()
            .find(|(_, f)| matches!(f, Fetched::Reading(t) if *t == ticket))
            .map(|(key, _)| key.clone());
        if let Some(key) = image {
            let fetched = match payload.as_deref() {
                Some(ClientReplyPayload::Image(image)) => Fetched::Ready(
                    meerkat_presentation::images::Image::from_bytes(image.data.clone().into()),
                ),
                _ if matches!(&status, OperationStatus::Failed(error) if error.code == "image_removed") => {
                    Fetched::Removed
                }
                _ => Fetched::Failed,
            };
            self.chat.images.insert(key, fetched);
            return;
        }
        let pending = self
            .chat
            .pending_texts
            .iter()
            .find(|(_, text)| text.reading == Some(ticket))
            .map(|(key, _)| key.clone());
        if let Some(key) = pending {
            let mut next = None;
            if let Some(text) = self.chat.pending_texts.get_mut(&key) {
                text.reading = None;
                match payload.as_deref() {
                    Some(ClientReplyPayload::PendingDetail(page)) => {
                        let page: &PendingDetailPage = page;
                        text.text.push_str(&page.json_chunk);
                        match &page.next_cursor {
                            Some(cursor) => next = Some(cursor.clone()),
                            None => {
                                text.complete = true;
                                text.review_token = page.review_token.clone();
                            }
                        }
                    }
                    _ => text.complete = true,
                }
            }
            if let Some(cursor) = next {
                self.read_pending(&key, Some(cursor));
            }
            return;
        }
        let earlier = self
            .chat
            .earlier
            .iter()
            .find(|(_, e)| e.reading == Some(ticket))
            .map(|(key, _)| key.clone());
        if let Some(key) = earlier {
            if let Some(earlier) = self.chat.earlier.get_mut(&key) {
                earlier.reading = None;
                match (payload.as_deref(), &status) {
                    (Some(ClientReplyPayload::Conversation(detail)), _) => {
                        earlier.pages.insert(0, detail.transcript.clone());
                        earlier.error = None;
                    }
                    (_, OperationStatus::Failed(failure)) => earlier.error = Some(failure.clone()),
                    _ => {}
                }
            }
            self.fetch_shown();
            return;
        }
        self.preview_replied(host_id, ticket, payload);
    }

    // ---- Drafts and what carries them ----

    /// A new draft for `host_id`'s `provider` at `origin`, selected; what the composer of
    /// `from` holds comes along when `take` says so.
    pub(super) fn open_draft(
        &mut self,
        host_id: HostId,
        provider: Provider,
        origin: Origin,
    ) -> DraftId {
        let id = self.add_draft(host_id, provider, origin);
        self.select(Selection::Draft(id));
        id
    }

    /// A draft of a new session, not shown yet.
    pub(super) fn add_draft(
        &mut self,
        host_id: HostId,
        provider: Provider,
        origin: Origin,
    ) -> DraftId {
        self.chat.next_draft += 1;
        let id = DraftId(self.chat.next_draft);
        self.chat.drafts.insert(
            id,
            NewSession {
                host_id,
                provider,
                origin,
                permission: None,
                model: None,
                effort: None,
                worktree: false,
                sent: None,
            },
        );
        id
    }

    /// Where a new session starts: the project of the session shown, else its own folder,
    /// else the project of the newest session; the folder of its own the Host makes without.
    pub(super) fn new_location(&self, host: &HostId) -> (SessionLocation, Option<SessionAddress>) {
        use meerkat_protocol::view::DirectoryClass;
        let shown = self.shown().filter(|shown| shown.host_id == host);
        if let Some(summary) = shown.as_ref().and_then(|s| s.summary) {
            if let Some(project) = &summary.project_id {
                return (SessionLocation::Project(project.clone()), None);
            }
            let class = summary.presentation.as_ref().map(|p| p.directory_class);
            if class == Some(DirectoryClass::Other) && !summary.cwd.is_empty() {
                return (
                    SessionLocation::Directory(summary.cwd.clone()),
                    Some(summary.address.clone()),
                );
            }
            if summary.presentation.is_some() {
                return (SessionLocation::Default, None);
            }
        }
        if let Some(draft) = shown.and_then(|s| s.draft)
            && let Origin::New { location, source } = &draft.origin
        {
            return (location.clone(), source.clone());
        }
        let newest = self.snapshot(host).and_then(|snapshot| {
            snapshot
                .sessions
                .iter()
                .filter(|s| s.project_id.is_some())
                .max_by_key(|s| s.updated_ms)
                .and_then(|s| s.project_id.clone())
                .or_else(|| snapshot.projects.first().map(|p| p.id.clone()))
        });
        match newest {
            Some(project) => (SessionLocation::Project(project), None),
            None => (SessionLocation::Default, None),
        }
    }

    /// The Agent new sessions use, as the Host's settings say.
    pub(super) fn default_provider(&self, host_id: &HostId) -> Provider {
        self.hosts
            .slot(host_id)
            .and_then(|slot| slot.read_model.settings())
            .map_or(Provider::Claude, |(settings, _)| {
                settings.effective.default_provider
            })
    }

    /// A new session's draft, in `location` or where the session shown suggests. A draft not
    /// sent yet is reused rather than another opened beside it, with what was typed in it.
    pub(super) fn new_session(&mut self, project: Option<(HostId, String)>) {
        let (host, location, source) = match project {
            Some((host, id)) => (host, SessionLocation::Project(id), None),
            None => {
                let Some(host) = self.current_host().cloned() else {
                    return;
                };
                let (location, source) = self.new_location(&host);
                (host, location, source)
            }
        };
        let provider = self.default_provider(&host);
        // A draft not sent yet takes the place asked for: the one shown, else the preview's,
        // else one no tab keeps (what was typed in it is not lost).
        let unsent = |id: &DraftId| {
            self.chat.drafts.get(id).is_some_and(|draft| {
                draft.sent.is_none() && matches!(draft.origin, Origin::New { .. })
            })
        };
        let draft_of = |selection: Option<&Selection>| match selection {
            Some(Selection::Draft(id)) if unsent(id) => Some(*id),
            _ => None,
        };
        let unsent = draft_of(self.chat.selection.as_ref())
            .or_else(|| draft_of(self.tabs.preview.as_ref()))
            .or_else(|| {
                self.chat
                    .drafts
                    .keys()
                    .copied()
                    .find(|id| unsent(id) && self.tab_of(&Selection::Draft(*id)).is_none())
            });
        if let Some(id) = unsent {
            if let Some(draft) = self.chat.drafts.get_mut(&id) {
                if draft.host_id != host {
                    // Another Host's Agents and settings: what was picked for the other goes.
                    draft.host_id = host.clone();
                    draft.provider = provider;
                    draft.permission = None;
                    draft.model = None;
                    draft.effort = None;
                }
                draft.origin = Origin::New { location, source };
                draft.worktree = false;
            }
            self.select(Selection::Draft(id));
            return;
        }
        self.open_draft(host, provider, Origin::New { location, source });
    }

    /// The composer of what the window shows, to write in.
    pub(super) fn shown_composer_mut(&mut self) -> Option<&mut Composer> {
        let selection = self.chat.selection.clone()?;
        Some(self.chat.composers.entry(selection).or_default())
    }

    /// Takes the draft of `selection`'s composer away, with the queued message it edits
    /// put aside.
    fn take_draft(&mut self, selection: &Selection) -> Composer {
        let mut composer = self.chat.composers.remove(selection).unwrap_or_default();
        composer.editing = None;
        composer.notice = None;
        composer
    }

    /// Sends the draft shown: as the first message of a new session, the next turn (or one
    /// queued behind the running turn) of a session, or a history session resumed with it.
    pub(super) fn send_draft(&mut self, steer: bool) {
        let Some(selection) = self.chat.selection.clone() else {
            return;
        };
        let composer = self.shown_composer();
        // The images on their way go with the draft: it waits for them.
        if composer.is_empty() || !composer.preparing.is_empty() {
            return;
        }
        if composer.images.len() > meerkat_presentation::images::MAX_COUNT {
            if let Some(composer) = self.shown_composer_mut() {
                composer.attach_error = Some(crate::drafts::AttachError::too_many());
            }
            return;
        }
        let editing = composer.editing.clone();
        let Some(shown) = self.shown() else {
            return;
        };
        if !shown.online {
            if let Some(composer) = self.shown_composer_mut() {
                composer.notice = Some(Notice::Offline);
            }
            return;
        }
        let host = shown.host_id.clone();
        let what = match (&selection, shown.summary) {
            (Selection::Draft(id), _) => {
                if shown.draft.is_some_and(|d| d.sent.is_some()) {
                    return;
                }
                Send::Open(*id)
            }
            (Selection::Session { address, .. }, Some(summary)) => {
                if shown.external() || self.fork_offered(&host, summary) {
                    return;
                }
                let running = summary.state.running;
                if let Some(queue_id) = editing.filter(|_| running || summary.capabilities.enqueue)
                    && let Some(queue) = shown.queue
                {
                    Send::Edit {
                        address: address.clone(),
                        queue_id,
                        revision: queue.revision,
                    }
                } else if shown.resumable() {
                    Send::Resume(address.clone())
                } else if steer && running && summary.capabilities.steer {
                    Send::Input {
                        address: address.clone(),
                        mode: SubmitMode::Steer,
                    }
                } else if running && summary.capabilities.enqueue {
                    Send::Input {
                        address: address.clone(),
                        mode: SubmitMode::Enqueue,
                    }
                } else if !running
                    && (summary.capabilities.send || self.offer_put_aside(&host, summary))
                {
                    Send::Input {
                        address: address.clone(),
                        mode: SubmitMode::Send,
                    }
                } else {
                    return;
                }
            }
            (Selection::Session { .. }, None) => return,
        };
        // A Fork offer put aside is past once the session is tried again: the Host offers
        // it anew if the session is still held.
        if let Selection::Session { host_id, address } = &selection {
            self.chat
                .dismissed
                .remove(&(host_id.clone(), address.clone()));
        }
        // Writing to a preview keeps it: a session, or a draft whose session opens with
        // the reply, wherever the window is by then.
        if self.is_preview(&selection) {
            self.pin(selection.clone());
        }
        let composer = self.chat.composers.entry(selection.clone()).or_default();
        composer.attach_error = None;
        composer.notice = None;
        if matches!(what, Send::Edit { .. }) {
            composer.editing = None;
        }
        let mut prompt = composer.take();
        if matches!(
            what,
            Send::Input {
                mode: SubmitMode::Steer,
                ..
            }
        ) {
            prompt.text = prompt.text.trim().to_owned();
        }
        let sending = Sending {
            host_id: host,
            from: selection,
            prompt,
            what,
            step: Step::Sent(Ticket(0)),
        };
        self.go(sending, 0, Vec::new());
    }

    /// Sends `sending` on: its image `image` next, else the request itself.
    fn go(&mut self, mut sending: Sending, image: usize, uploaded: Vec<String>) {
        if let Some(next) = sending.prompt.images.get(image)
            && let Some(data) = &next.data
            && !matches!(sending.what, Send::Edit { .. })
        {
            let sha256 = sha256_hex(&data.bytes);
            let upload_id = format!("{}-{image}", &sha256[..16]);
            return self.upload(sending, image, upload_id, sha256, 0, uploaded);
        }
        let input = SubmittedPrompt {
            text: sending.prompt.assembled_text(),
            attachments: uploaded,
        };
        let operation = match &sending.what {
            Send::Input { address, mode } => ClientOperation::SubmitInput {
                session: address.clone(),
                text: input.text,
                attachments: input.attachments,
                mode: *mode,
            },
            Send::Resume(address) => ClientOperation::Sessions(SessionOperation::Resume {
                session: address.clone(),
                input: Some(input),
            }),
            Send::Edit {
                address,
                queue_id,
                revision,
            } => ClientOperation::EditQueued {
                session: address.clone(),
                queue_id: queue_id.clone(),
                expected_revision: *revision,
                text: input.text,
            },
            Send::Open(id) => {
                let Some(draft) = self.chat.drafts.get(id) else {
                    return self.give_back(sending, None);
                };
                match &draft.origin {
                    Origin::New { location, source } => {
                        ClientOperation::Sessions(SessionOperation::Create {
                            provider: draft.provider,
                            location: location.clone(),
                            source: source.clone(),
                            input,
                            permission: draft.permission,
                            model: draft.model.clone(),
                            effort: draft.effort.clone(),
                            worktree: draft.worktree,
                        })
                    }
                    Origin::Fork { source, through } => {
                        ClientOperation::Sessions(SessionOperation::Fork {
                            session: source.clone(),
                            through: through.clone(),
                            input,
                        })
                    }
                    Origin::Deferred {
                        intent_id,
                        revision,
                        ..
                    } => ClientOperation::Observe(ObservationOperation::CommitDeferredFork {
                        intent_id: intent_id.clone(),
                        expected_revision: *revision,
                        input,
                    }),
                }
            }
        };
        match self.hosts.submit(&sending.host_id, operation) {
            Ok(ticket) => {
                if let Send::Open(id) = &sending.what
                    && let Some(draft) = self.chat.drafts.get_mut(id)
                {
                    draft.sent = Some(ticket);
                }
                sending.step = Step::Sent(ticket);
                self.chat.sending.push(sending);
            }
            Err(_) => self.give_back(sending, Some(Notice::Offline)),
        }
    }

    fn upload(
        &mut self,
        mut sending: Sending,
        image: usize,
        upload_id: String,
        sha256: String,
        offset: u64,
        uploaded: Vec<String>,
    ) {
        let data = sending.prompt.images[image]
            .data
            .clone()
            .expect("checked by go");
        let start = offset as usize;
        let end =
            (start + meerkat_protocol::view::MAX_ATTACHMENT_CHUNK_BYTES).min(data.bytes.len());
        let operation = ClientOperation::Attachments(AttachmentOperation::Put {
            upload_id: upload_id.clone(),
            media_type: data.media_type.to_owned(),
            bytes: data.bytes.len() as u64,
            sha256: sha256.clone(),
            offset,
            chunk: data.bytes[start..end].to_vec(),
        });
        match self.hosts.submit(&sending.host_id, operation) {
            Ok(ticket) => {
                sending.step = Step::Uploading {
                    ticket,
                    image,
                    upload_id,
                    sha256,
                    uploaded,
                };
                self.chat.sending.push(sending);
            }
            Err(_) => self.give_back(sending, Some(Notice::Offline)),
        }
    }

    /// The request carrying `self.chat.sending[at]` ended with `status`.
    fn send_replied(&mut self, at: usize, status: OperationStatus) {
        let sending = self.chat.sending.remove(at);
        match (&sending.step, status) {
            (
                Step::Uploading {
                    image,
                    upload_id,
                    sha256,
                    uploaded,
                    ..
                },
                OperationStatus::Replied(payload),
            ) => {
                let (image, upload_id, sha256, mut uploaded) =
                    (*image, upload_id.clone(), sha256.clone(), uploaded.clone());
                let ClientReplyPayload::AttachmentUpload(result) = payload.as_ref() else {
                    return self.give_back(sending, Some(Notice::Unknown));
                };
                let total = sending.prompt.images[image]
                    .data
                    .as_ref()
                    .map_or(0, |data| data.bytes.len() as u64);
                if result.next_offset < total && result.photo.is_none() {
                    return self.upload(
                        sending,
                        image,
                        upload_id,
                        sha256,
                        result.next_offset,
                        uploaded,
                    );
                }
                uploaded.push(result.attachment_id.clone());
                self.go(sending, image + 1, uploaded)
            }
            (Step::Uploading { .. }, status) => self.give_back(sending, notice_of(&status)),
            (Step::Sent(_), OperationStatus::Replied(payload)) => self.sent(sending, &payload),
            (Step::Sent(_), OperationStatus::Resolved(input)) => {
                if matches!(input.status, InputState::Failed | InputState::Cancelled) {
                    let notice = input.error.clone().map(Notice::Refused);
                    self.give_back(sending, notice)
                } else if let Send::Open(id) = sending.what {
                    // Its session is known only by what the Host has listed since.
                    self.drop_draft(id);
                }
            }
            (Step::Sent(_), OperationStatus::Unknown { .. }) => {
                // Looked up by the worker: it comes back resolved, or stays unknown.
                self.chat.sending.insert(at, sending);
            }
            (Step::Sent(_), status) => self.give_back(sending, notice_of(&status)),
        }
    }

    /// The request carrying `sending` went: a session opened from a draft shows instead of
    /// it, with what was typed meanwhile.
    fn sent(&mut self, sending: Sending, payload: &ClientReplyPayload) {
        let Send::Open(id) = sending.what else {
            return;
        };
        let ClientReplyPayload::SessionOpened(opened) = payload else {
            return self.drop_draft(id);
        };
        let session = Selection::session(&sending.host_id, &opened.session);
        let typed = self.chat.composers.remove(&Selection::Draft(id));
        if let Some(typed) = typed {
            self.chat
                .composers
                .entry(session.clone())
                .or_default()
                .append(typed);
        }
        let shown = self.chat.selection == Some(Selection::Draft(id));
        self.draft_opened(id, session.clone());
        self.chat.drafts.remove(&id);
        if shown {
            self.select(session);
        } else {
            // A pane of the tab shown may hold it now.
            self.follow_selection();
        }
    }

    fn drop_draft(&mut self, id: DraftId) {
        self.draft_dropped(id);
        self.chat.drafts.remove(&id);
        self.chat.composers.remove(&Selection::Draft(id));
        if self.chat.selection == Some(Selection::Draft(id)) {
            self.chat.selection = None;
            self.follow_selection();
        }
    }

    /// `sending` did not go: its draft is back ahead of what was typed since, saying why.
    fn give_back(&mut self, sending: Sending, notice: Option<Notice>) {
        if let Send::Open(id) = &sending.what
            && let Some(draft) = self.chat.drafts.get_mut(id)
        {
            draft.sent = None;
        }
        let composer = self.chat.composers.entry(sending.from).or_default();
        composer.put_back(sending.prompt);
        if let Send::Edit { queue_id, .. } = sending.what {
            composer.editing = Some(queue_id);
        }
        composer.notice = notice;
    }

    // ---- Forks ----

    /// A Fork of `source` through `through`, as a draft: it opens with its first message.
    /// The draft of `take`'s composer goes with it.
    pub(super) fn fork(
        &mut self,
        host_id: HostId,
        source: SessionAddress,
        through: Option<String>,
        take: bool,
    ) {
        let from = Selection::session(&host_id, &source);
        let composer = take.then(|| self.take_draft(&from));
        let id = self.add_draft(host_id, source.provider, Origin::Fork { source, through });
        if let Some(composer) = composer {
            self.chat.composers.insert(Selection::Draft(id), composer);
        }
        // A tab of its own, kept until closed; a preview it came from stays.
        self.pin(Selection::Draft(id));
        self.select(Selection::Draft(id));
    }

    /// Asks the Host to keep a Fork of the session shown waiting for it to finish; the
    /// draft waits here.
    pub(super) fn fork_when_finished(&mut self) {
        if self.chat.deferred.is_some() {
            return;
        }
        let Some(Selection::Session { host_id, address }) = self.chat.selection.clone() else {
            return;
        };
        let operation = ClientOperation::Observe(ObservationOperation::DeferFork {
            session: address.clone(),
            through: None,
        });
        let Ok(ticket) = self.hosts.submit(&host_id, operation) else {
            return;
        };
        let composer = self.take_draft(&Selection::session(&host_id, &address));
        self.chat.deferred = Some(Deferred {
            host_id,
            source: address,
            intent_id: None,
            asked: Some(ticket),
            composer,
        });
    }

    /// Stops waiting to fork: the draft goes back to its composer.
    pub(super) fn cancel_deferred(&mut self) {
        let Some(deferred) = &self.chat.deferred else {
            return;
        };
        if let (Some(intent), Some(id)) = (self.deferred_intent(), &deferred.intent_id) {
            let operation = ClientOperation::Observe(ObservationOperation::CancelDeferredFork {
                intent_id: id.clone(),
                expected_revision: intent.revision,
            });
            let _ = self.hosts.submit(&deferred.host_id.clone(), operation);
        }
        self.deferred_gone();
    }

    /// The deferred Fork waits no more: its watch goes, its draft back to where it was.
    fn deferred_gone(&mut self) {
        let Some(deferred) = self.chat.deferred.take() else {
            return;
        };
        if let Some(id) = deferred.intent_id {
            self.hosts
                .unwatch(&deferred.host_id, vec![ResourceKey::DeferredFork(id)]);
        }
        let from = Selection::session(&deferred.host_id, &deferred.source);
        self.chat
            .composers
            .entry(from)
            .or_default()
            .append(deferred.composer);
    }

    /// The deferred Fork the Host made ready becomes a draft, shown when its original is.
    fn deferred_changed(&mut self) {
        let Some(intent) = self.deferred_intent().cloned() else {
            return;
        };
        match intent.state {
            DeferredForkState::Waiting => {}
            DeferredForkState::Ready => {
                let Some(deferred) = self.chat.deferred.take() else {
                    return;
                };
                self.hosts.unwatch(
                    &deferred.host_id,
                    vec![ResourceKey::DeferredFork(intent.id.clone())],
                );
                let viewing = self.chat.selection
                    == Some(Selection::session(&deferred.host_id, &deferred.source));
                let origin = Origin::Deferred {
                    source: deferred.source.clone(),
                    intent_id: intent.id,
                    revision: intent.revision,
                };
                let id = self.add_draft(deferred.host_id, deferred.source.provider, origin);
                self.chat
                    .composers
                    .insert(Selection::Draft(id), deferred.composer);
                // A tab of its own; shown only in its original's place.
                self.pin(Selection::Draft(id));
                if viewing {
                    self.select(Selection::Draft(id));
                }
            }
            _ => self.deferred_gone(),
        }
    }

    // ---- Marks, history and projects ----

    /// Archives or unarchives, or marks read, session `address` of `host_id`: from the
    /// revision of its marks, read first unless watched.
    pub(super) fn set_marks(
        &mut self,
        host_id: &HostId,
        address: &SessionAddress,
        archived: Option<bool>,
        unread: Option<bool>,
    ) {
        if let Some(marks) = self.marks_of(host_id, address) {
            let operation = ClientOperation::Sessions(SessionOperation::SetMarks {
                session: address.clone(),
                expected_revision: marks.revision,
                archived,
                unread,
            });
            let _ = self.hosts.submit(host_id, operation);
            return;
        }
        let read = ClientOperation::Sessions(SessionOperation::ReadMarks(address.clone()));
        if let Ok(ticket) = self.hosts.submit(host_id, read) {
            self.chat.marks.insert(
                ticket,
                (
                    host_id.clone(),
                    address.clone(),
                    MarksChange { archived, unread },
                ),
            );
        }
    }

    pub(super) fn notice(&self, host_id: &HostId, id: &str) -> Option<&AttentionNotice> {
        self.attention(host_id)?.notices.iter().find(|n| n.id == id)
    }
}

impl Step {
    fn ticket(&self) -> Ticket {
        match self {
            Self::Uploading { ticket, .. } | Self::Sent(ticket) => *ticket,
        }
    }
}

/// What the composer says of a request that ended with `status` without going.
fn notice_of(status: &OperationStatus) -> Option<Notice> {
    match status {
        OperationStatus::Failed(failure) if failure.code == "revision_conflict" => {
            Some(Notice::Changed)
        }
        OperationStatus::Failed(failure) => Some(Notice::Refused(failure.clone())),
        OperationStatus::NotSent(_) => Some(Notice::Offline),
        OperationStatus::Unresolved(_) | OperationStatus::Unknown { .. } => Some(Notice::Unknown),
        OperationStatus::Error(message) => Some(Notice::Refused(OperationFailure {
            code: "internal".into(),
            message: message.clone(),
        })),
        _ => None,
    }
}
