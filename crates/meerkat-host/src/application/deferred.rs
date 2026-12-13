//! Requests answered once slow work is done off the Host's thread: the transcript of a
//! listed session the Host has not opened, read by the history worker
//! as one read (nothing is selected, opened, joined or resumed for it), and
//! a file preview, read as a file read, and the image file a
//! preview links to, read whole within the preview's limit. The request waits here
//! with its reply channel; when the work reports back (an
//! [`Input`](crate::host_core::Input)), the Host builds the reply as it builds it from what
//! it holds, under the original request ID and the Host's identity.
//!
//! Bounded: at most [`MAX_DEFERRED_PER_CONNECTION`] requests wait per connection and
//! [`MAX_DEFERRED`] in all, and at most [`MAX_READS_OUT`] reads are out at once, each on a
//! thread of its own; beyond them a read is refused `read_capacity` at once, which a client
//! retries. Requests for the same transcript share one read. The last
//! [`CACHED_TRANSCRIPTS`] transcripts of saved history (sessions nothing runs) are kept while
//! their listing stands and for at most [`CACHE_AGE`], so paging back and a page's images
//! read the file once. A connection that closes drops what waits for it; a Host that stops
//! answers what waits that it does ([`HostCore::stop_deferred`]).

use super::reply_budget::ReplyAllowance;
use super::{ConnectionId, Responder, failure};
use crate::agent_history::{Job, Origin, Session, Transcript};
use crate::host_core::{FileRead, FileReadKind, HostCore};
use crate::preview::RawPreview;
use crate::runtime::Provider;
use crate::session_list::RowKind;
use meerkat_protocol::view::{ClientOperation, ClientReplyPayload, ClientRequest, SessionAddress};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// The most requests one connection may have waiting: room for a page, its images and a
/// preview while the connection's other requests go on.
pub const MAX_DEFERRED_PER_CONNECTION: usize = 4;
/// The most requests the Host has waiting, all connections together.
pub const MAX_DEFERRED: usize = 32;
/// The most reads out at once, each on a thread of its own (a Codex app-server read starts
/// a process); one that hangs on a stalled file system holds its slot until it returns.
pub const MAX_READS_OUT: usize = 16;
/// Transcripts kept after they were read.
const CACHED_TRANSCRIPTS: usize = 4;
/// The most sessions running elsewhere whose last whole read is kept, to tell a read that
/// lost the file's end (see [`cut_short`]).
const LAST_READS: usize = 8;
/// How long a kept transcript answers, though its listing has not moved.
const CACHE_AGE: Duration = Duration::from_secs(30);

/// What a transcript read reads: a session as the session list has it now, and as often as
/// its followed transcript has changed (see `transcripts`). A listing that moved on is read
/// again, and so is a transcript written since a read of it went out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Listed {
    provider: Provider,
    id: String,
    origin: Origin,
    updated: SystemTime,
    changes: u64,
}

/// What waits on a transcript read.
#[derive(Clone, Debug)]
pub(crate) enum Page {
    Conversation {
        session: SessionAddress,
        before: Option<u64>,
        limit: u32,
    },
    Image {
        session: SessionAddress,
        image_id: String,
        limit: Option<usize>,
    },
}

/// What a request waits for, and what it is answered with once done.
pub(crate) enum Deferral {
    /// A transcript the history worker reads; `settled`: saved history nothing runs, kept
    /// after it is read.
    Transcript {
        listed: Listed,
        read: Box<Session>,
        settled: bool,
        page: Page,
    },
    /// A file a link of `session`'s points to, found from `base`; `image`: its bytes, for
    /// an image file, else its preview.
    Preview {
        session: SessionAddress,
        target: String,
        base: String,
        image: bool,
    },
}

struct Waiting<T> {
    connection: ConnectionId,
    id: String,
    ticket: u64,
    then: T,
    reply: Responder,
}

/// A read out, by its ticket.
struct Out {
    ticket: u64,
    /// The transcript it reads, and whether it is kept once read; `None` for a file.
    transcript: Option<(Listed, bool)>,
}

struct Cached {
    listed: Listed,
    read: Instant,
    transcript: Arc<Transcript>,
}

#[derive(Default)]
pub(crate) struct DeferredReads {
    pages: Vec<Waiting<Page>>,
    previews: Vec<Waiting<SessionAddress>>,
    images: Vec<Waiting<SessionAddress>>,
    out: Vec<Out>,
    /// History reads not handed to the worker yet.
    jobs: Vec<Job>,
    tickets: u64,
    /// The most recently read first.
    cache: VecDeque<Cached>,
    /// Sessions running elsewhere, by provider and id: their last read that lost nothing,
    /// the most recent first.
    last_reads: VecDeque<(Provider, String, Arc<Transcript>)>,
}

impl DeferredReads {
    pub(crate) fn cancel_resource(
        &mut self,
        connection: ConnectionId,
        id: &str,
    ) -> Option<Responder> {
        let index = self
            .pages
            .iter()
            .position(|w| w.connection == connection && w.id == id)?;
        Some(self.pages.remove(index).reply)
    }

    pub(crate) fn take_jobs(&mut self) -> Vec<Job> {
        std::mem::take(&mut self.jobs)
    }

    /// Drops what waits for `connection`; its reads still come back, to nobody.
    pub(crate) fn release(&mut self, connection: ConnectionId) {
        self.pages.retain(|w| w.connection != connection);
        self.previews.retain(|w| w.connection != connection);
        self.images.retain(|w| w.connection != connection);
    }

    fn waiting(&self) -> usize {
        self.pages.len() + self.previews.len() + self.images.len()
    }

    fn waiting_for(&self, connection: ConnectionId) -> usize {
        let pages = self.pages.iter().filter(|w| w.connection == connection);
        let previews = self.previews.iter().filter(|w| w.connection == connection);
        let images = self.images.iter().filter(|w| w.connection == connection);
        pages.count() + previews.count() + images.count()
    }

    /// The transcript `listed` names, read recently enough.
    fn cached(&mut self, listed: &Listed) -> Option<Arc<Transcript>> {
        self.cache.retain(|c| c.read.elapsed() < CACHE_AGE);
        let at = self.cache.iter().position(|c| c.listed == *listed)?;
        let cached = self.cache.remove(at)?;
        let transcript = cached.transcript.clone();
        self.cache.push_front(cached);
        Some(transcript)
    }

    fn keep(&mut self, listed: Listed, transcript: Arc<Transcript>) {
        self.cache
            .retain(|c| (c.listed.provider, &c.listed.id) != (listed.provider, &listed.id));
        self.cache.push_front(Cached {
            listed,
            read: Instant::now(),
            transcript,
        });
        self.cache.truncate(CACHED_TRANSCRIPTS);
    }

    /// What a read of a session running elsewhere shows: `read`, unless it lost the end of
    /// the last one (emptied or cut short while its process rewrote the file), which then
    /// shows again, said to be stale.
    fn whole(
        &mut self,
        provider: Provider,
        id: &str,
        read: Arc<Transcript>,
    ) -> (Arc<Transcript>, bool) {
        let at = self
            .last_reads
            .iter()
            .position(|(p, i, _)| *p == provider && i == id);
        if let Some(at) = at {
            let (_, _, last) = &self.last_reads[at];
            if cut_short(last, &read) {
                return (last.clone(), true);
            }
            self.last_reads.remove(at);
        }
        self.last_reads
            .push_front((provider, id.to_owned(), read.clone()));
        self.last_reads.truncate(LAST_READS);
        (read, false)
    }

    /// The read under `ticket` is back: no longer out. `None` when it was not this Host's.
    fn finish(&mut self, ticket: u64) -> Option<Out> {
        let at = self.out.iter().position(|out| out.ticket == ticket)?;
        Some(self.out.remove(at))
    }
}

fn take<T>(waiting: &mut Vec<Waiting<T>>, ticket: u64) -> Vec<Waiting<T>> {
    let (done, rest) = std::mem::take(waiting)
        .into_iter()
        .partition(|w| w.ticket == ticket);
    *waiting = rest;
    done
}

impl HostCore {
    /// What `request` waits for when answering it would block the Host's thread: a page or
    /// image of a listed session the Host has not opened, or any file preview of a session
    /// it knows. `None` for anything answered at once, refusals included.
    pub(super) fn deferral(
        &self,
        connection: ConnectionId,
        request: &ClientRequest,
    ) -> Option<Deferral> {
        self.admitted(connection, request.epoch.as_ref(), &request.operation)
            .ok()?;
        let page = match &request.operation {
            ClientOperation::ReadConversation {
                session,
                before,
                limit,
            } => Page::Conversation {
                session: session.clone(),
                before: *before,
                limit: *limit,
            },
            ClientOperation::ReadImage { session, image_id } => Page::Image {
                session: session.clone(),
                image_id: image_id.clone(),
                limit: self.resource_image_limit(connection, &request.id),
            },
            ClientOperation::ReadFilePreview { session, target } => {
                return Some(Deferral::Preview {
                    session: session.clone(),
                    target: target.clone(),
                    base: self.preview_base(session)?,
                    image: false,
                });
            }
            ClientOperation::ReadFilePreviewImage { session, target } => {
                return Some(Deferral::Preview {
                    session: session.clone(),
                    target: target.clone(),
                    base: self.preview_base(session)?,
                    image: true,
                });
            }
            _ => return None,
        };
        let (Page::Conversation { session, .. } | Page::Image { session, .. }) = &page;
        // What the Host holds is paged from memory, at once.
        if self.conversation_index(session).is_some() {
            return None;
        }
        let row = self.history_row(session)?;
        // Read as a view: running elsewhere, from the file that
        // process writes; else as listed.
        let read = self.viewable_session(&row.key)?;
        Some(Deferral::Transcript {
            listed: Listed {
                provider: row.key.0,
                id: row.key.1,
                origin: read.origin.clone(),
                updated: row.updated,
                changes: self.transcript_changes(session),
            },
            read: Box::new(read),
            settled: row.kind == RowKind::Ended,
            page,
        })
    }

    /// Answers request `id` of `connection` once `deferral` is done, or at once from a
    /// transcript kept, or refuses it when too much waits already.
    pub(super) fn defer(
        &mut self,
        connection: ConnectionId,
        id: String,
        deferral: Deferral,
        reply: Responder,
    ) {
        // Kept only while nothing runs the session: one running elsewhere is read anew.
        if let Deferral::Transcript {
            listed,
            page,
            settled: true,
            ..
        } = &deferral
            && let Some(transcript) = self.deferred_reads.cached(listed)
        {
            let desktop = self.desktop_profile(connection);
            let payload = self.page_reply(
                page.clone(),
                Ok(&transcript),
                false,
                desktop,
                reply.allowance(),
            );
            let payload = self.finish_resource(connection, &id, payload);
            let _ = reply.send(self.reply(id, payload));
            return;
        }
        let reads = &self.deferred_reads;
        // A read out for the same listing serves this request too.
        let shared = match &deferral {
            Deferral::Transcript { listed, .. } => reads
                .out
                .iter()
                .find(|out| out.transcript.as_ref().is_some_and(|(l, _)| l == listed))
                .map(|out| out.ticket),
            Deferral::Preview { .. } => None,
        };
        if reads.waiting_for(connection) >= MAX_DEFERRED_PER_CONNECTION
            || reads.waiting() >= MAX_DEFERRED
            || (shared.is_none() && reads.out.len() >= MAX_READS_OUT)
        {
            let refused = failure("read_capacity", "Too many reads wait on this Host");
            let refused = self.finish_resource(connection, &id, refused);
            let _ = reply.send(self.reply(id, refused));
            return;
        }
        let ticket = shared.unwrap_or_else(|| {
            self.deferred_reads.tickets += 1;
            self.deferred_reads.tickets
        });
        match deferral {
            Deferral::Transcript {
                listed,
                read,
                settled,
                page,
            } => {
                if shared.is_none() {
                    self.deferred_reads
                        .jobs
                        .push(Job::Detail(listed.provider, ticket, *read));
                    self.deferred_reads.out.push(Out {
                        ticket,
                        transcript: Some((listed, settled)),
                    });
                }
                self.deferred_reads.pages.push(Waiting {
                    connection,
                    id,
                    ticket,
                    then: page,
                    reply,
                });
            }
            Deferral::Preview {
                session,
                target,
                base,
                image,
            } => {
                self.file_reads.push(FileRead {
                    id: ticket,
                    target,
                    base,
                    home: self.home.clone(),
                    kind: if image {
                        FileReadKind::Image
                    } else {
                        FileReadKind::Preview
                    },
                });
                self.deferred_reads.out.push(Out {
                    ticket,
                    transcript: None,
                });
                let waiting = Waiting {
                    connection,
                    id,
                    ticket,
                    then: session,
                    reply,
                };
                if image {
                    self.deferred_reads.images.push(waiting);
                } else {
                    self.deferred_reads.previews.push(waiting);
                }
            }
        }
    }

    /// `page` of the transcript read, or why it could not be read. A session opened
    /// meanwhile is answered as the Host holds it now, which is newer.
    /// `stale`: the transcript is an earlier read, the latest having lost its end.
    fn page_reply(
        &self,
        page: Page,
        read: Result<&Transcript, &str>,
        stale: bool,
        desktop: bool,
        mut allowance: ReplyAllowance,
    ) -> ClientReplyPayload {
        if let Err(refused) = self
            .preflight_identity(&mut allowance)
            .and_then(|()| self.preflight_listing(&mut allowance))
        {
            return refused;
        }
        let session = match &page {
            Page::Conversation { session, .. } | Page::Image { session, .. } => session,
        };
        let held = self.conversation_index(session).is_some();
        match (page, read) {
            (
                Page::Conversation {
                    session,
                    before,
                    limit,
                },
                _,
            ) if held => {
                self.read_conversation_budgeted(session, before, limit, desktop, allowance)
            }
            (
                Page::Image {
                    session,
                    image_id,
                    limit,
                },
                _,
            ) if held => self.read_image_limited(
                session,
                &image_id,
                limit.or_else(|| allowance.image_limit()),
            ),
            (_, Err(error)) => match allowance.text(error) {
                Ok(()) => failure("read_failed", error),
                Err(refused) => refused,
            },
            (
                Page::Conversation {
                    session,
                    before,
                    limit,
                },
                Ok(t),
            ) => self.history_conversation_budgeted(session, t, before, limit, stale, allowance),
            (
                Page::Image {
                    session,
                    image_id,
                    limit,
                },
                Ok(t),
            ) => self.history_image_limited(
                session,
                t,
                &image_id,
                limit.or_else(|| allowance.image_limit()),
            ),
        }
    }

    /// The history worker read the transcript under `ticket`: what waits on it is answered.
    pub(crate) fn transcript_read(&mut self, ticket: u64, result: Result<Transcript, String>) {
        let Some(out) = self.deferred_reads.finish(ticket) else {
            return;
        };
        let mut result = result.map(Arc::new);
        let mut stale = false;
        match (&result, out.transcript) {
            (Ok(transcript), Some((listed, true))) => {
                self.deferred_reads.keep(listed, transcript.clone());
            }
            // Running elsewhere: a read that lost the file's end is not the session's end.
            (Ok(transcript), Some((listed, false))) => {
                let (shown, cut) =
                    self.deferred_reads
                        .whole(listed.provider, &listed.id, transcript.clone());
                (result, stale) = (Ok(shown), cut);
            }
            _ => {}
        }
        for waiting in take(&mut self.deferred_reads.pages, ticket) {
            let read = result.as_deref().map_err(String::as_str);
            let desktop = self.desktop_profile(waiting.connection);
            let payload = self.page_reply(
                waiting.then,
                read,
                stale,
                desktop,
                waiting.reply.allowance(),
            );
            let payload = self.finish_resource(waiting.connection, &waiting.id, payload);
            let _ = waiting.reply.send(self.reply(waiting.id, payload));
        }
    }

    /// The file preview under `ticket` was read: its request is answered.
    pub(crate) fn preview_read(&mut self, ticket: u64, read: RawPreview) {
        if self.deferred_reads.finish(ticket).is_none() {
            return;
        }
        for waiting in take(&mut self.deferred_reads.previews, ticket) {
            let mut allowance = waiting.reply.allowance();
            let admitted = self.preflight_identity(&mut allowance).and_then(|()| {
                allowance.text(&read.path)?;
                match &read.content {
                    crate::preview::Raw::Text { text, language, .. } => {
                        allowance.text(text)?;
                        allowance.text(language)?;
                    }
                    crate::preview::Raw::Failed(e) => allowance.text(e)?,
                    _ => {}
                }
                Ok(())
            });
            let payload = match admitted {
                Ok(()) => self.preview_reply(waiting.then, read.clone()),
                Err(refused) => refused,
            };
            let _ = waiting.reply.send(self.reply(waiting.id, payload));
        }
    }

    /// The image file under `ticket` was read: its request is answered with its bytes, or why
    /// there are none.
    pub(crate) fn preview_image_read(&mut self, ticket: u64, read: crate::preview::ImageFile) {
        use crate::preview::ImageFile;
        if self.deferred_reads.finish(ticket).is_none() {
            return;
        }
        for waiting in take(&mut self.deferred_reads.images, ticket) {
            let payload = match &read {
                ImageFile::Read { image, .. } => self.image_reply_limited(
                    waiting.then,
                    Some(image),
                    waiting.reply.allowance().image_limit(),
                ),
                ImageFile::Missing => failure("not_found", "No such file on this Host"),
                ImageFile::NotAnImage => failure("not_an_image", "That link is no image file"),
                ImageFile::TooLarge => failure(
                    "image_too_large",
                    "The image is larger than a preview reads (1 MiB)",
                ),
                ImageFile::Failed(error) => match waiting.reply.allowance().text(error) {
                    Ok(()) => failure("read_failed", error),
                    Err(refused) => refused,
                },
            };
            let _ = waiting.reply.send(self.reply(waiting.id, payload));
        }
    }

    /// The Host stops: each request still waiting is told so, rather than left to find its
    /// channel dropped. Reads still out come back to nobody.
    pub fn stop_deferred(&mut self) {
        let reads = &mut self.deferred_reads;
        let mut stopped: Vec<_> = std::mem::take(&mut reads.pages)
            .into_iter()
            .map(|w| (w.id, w.reply))
            .collect();
        stopped.extend(
            std::mem::take(&mut reads.previews)
                .into_iter()
                .chain(std::mem::take(&mut reads.images))
                .map(|w| (w.id, w.reply)),
        );
        for (id, reply) in stopped {
            let payload = failure("shutting_down", "The Host is shutting down");
            let _ = reply.send(self.reply(id, payload));
        }
    }
}

/// Whether `read` lost the end of `before`: fewer messages, all of them starting it. A
/// session rewound and continued differs, and is taken as read.
fn cut_short(before: &Transcript, read: &Transcript) -> bool {
    read.messages.len() < before.messages.len() && before.messages.starts_with(&read.messages)
}
