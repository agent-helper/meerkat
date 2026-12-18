//! Construction allowance borrowed from a request's already-held exchange lease.
//!
//! This is passed explicitly to synchronous projections and deferred reply owners.
//! Source checks happen before allocating a projection. Plain IPC is unbounded.
use super::{Responder, failure};
use meerkat_protocol::view::{ClientReplyPayload, MAX_DESKTOP_REPLY_BYTES};

#[derive(Clone, Copy, Debug)]
pub(crate) struct ReplyAllowance {
    remaining: Option<usize>,
}
impl Responder {
    pub(crate) fn allowance(&self) -> ReplyAllowance {
        match self {
            Self::Plain(_) => ReplyAllowance::from_permit(None),
            Self::Accounted { permit, .. } => ReplyAllowance::from_permit(permit.as_ref()),
        }
    }
}
impl ReplyAllowance {
    pub(crate) fn from_permit(permit: Option<&meerkat_connectivity::budget::MemoryPermit>) -> Self {
        Self {
            remaining: permit.map(|p| {
                MAX_DESKTOP_REPLY_BYTES
                    .min(p.bytes() as usize / 2)
                    .saturating_sub(64 * 1024)
            }),
        }
    }

    pub(crate) fn image_limit(&self) -> Option<usize> {
        self.remaining.map(|n| n / 4)
    }
    pub(crate) fn bounded(&self) -> bool {
        self.remaining.is_some()
    }
    pub(crate) fn charge(&mut self, bytes: usize) -> Result<(), ClientReplyPayload> {
        if let Some(left) = &mut self.remaining {
            *left = left.checked_sub(bytes).ok_or_else(limited)?;
        }
        Ok(())
    }
    // Four source-sized buffers cover a projection, conversion scratch, growing JSON /
    // formatted strings and the DTO retained by the responder. The encoded frame has
    // its separate R share in the exchange lease. Per-item overhead covers small
    // generated strings and protobuf delimiters, not Rust object metadata.
    pub(crate) fn source(&mut self, bytes: usize) -> Result<(), ClientReplyPayload> {
        self.charge(bytes.saturating_mul(4).saturating_add(256))
    }
    pub(crate) fn text(&mut self, text: &str) -> Result<(), ClientReplyPayload> {
        self.source(text.len())
    }
    pub(crate) fn optional(&mut self, text: Option<&str>) -> Result<(), ClientReplyPayload> {
        if let Some(text) = text {
            self.text(text)?;
        }
        Ok(())
    }
    /// JSON sources are walked into a counting sink: no String/Vec is constructed.
    /// The serialized length includes escaping, keys and repeated entries, providing
    /// a conservative bound on source cloning and JSON expansion in pending details.
    pub(crate) fn json(&mut self, value: &impl serde::Serialize) -> Result<(), ClientReplyPayload> {
        if !self.bounded() {
            return Ok(());
        }
        struct Count {
            bytes: usize,
            limit: usize,
        }
        impl std::io::Write for Count {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.bytes = self.bytes.saturating_add(bytes.len());
                if self.bytes > self.limit {
                    return Err(std::io::Error::other("reply allowance"));
                }
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut count = Count {
            bytes: 0,
            limit: self.remaining.unwrap_or(0) / 4,
        };
        serde_json::to_writer(&mut count, value).map_err(|_| limited())?;
        self.source(count.bytes)
    }
}
pub(crate) fn limited() -> ClientReplyPayload {
    failure(
        "resource_limit",
        "Reply exceeds the reserved construction allowance",
    )
}

// Only the fields actually projected are counted: images in messages contribute
// references, never their persistent image data or parsed Markdown blocks.
pub(crate) fn message_sources(m: &crate::agent_history::Message) -> usize {
    use crate::agent_history::{Body, Notice};
    let mut bytes = m.text.len().saturating_add(256);
    let mut add = |s: &str| {
        bytes = bytes.saturating_add(s.len()).saturating_add(64);
    };
    for image in &m.images {
        add(&image.id);
        if let Some(d) = &image.data {
            add(d.media_type);
        }
    }
    for a in &m.annotations {
        add(&a.text);
        if let Some(c) = &a.comment {
            add(c);
        }
    }
    match &m.body {
        Body::Plain | Body::Markdown(_) => {}
        Body::Questions { id, questions } => {
            add(id);
            for q in questions {
                add(&q.title);
                for o in &q.options {
                    add(o);
                }
            }
        }
        Body::Answers(answers) => {
            for a in answers {
                if let Some((id, _)) = &a.to {
                    add(id);
                }
                add(&a.question);
                add(&a.answer);
            }
        }
        Body::Notice(n) => match n {
            Notice::Command { name, args } => {
                add(name);
                add(args);
            }
            Notice::Task(s) | Notice::Output(s) => add(s),
            Notice::Review(r) => {
                if let Some(s) = &r.rationale {
                    add(s);
                }
                add(&r.action);
            }
            Notice::Sessions(reports) => {
                for r in reports {
                    add(&r.title);
                    if let Some(s) = &r.branch {
                        add(s);
                    }
                    add(&r.report);
                }
            }
            Notice::Interrupted | Notice::Warning(_) => {}
        },
    }
    bytes
}

use crate::host_core::HostCore;
use meerkat_protocol::view::ClientOperation as O;

impl HostCore {
    pub(crate) fn preflight_mobile_control(
        &self,
        device: &str,
        request: &crate::remote::control::Request,
        mut a: ReplyAllowance,
    ) -> Result<(), ClientReplyPayload> {
        if !a.bounded() {
            return Ok(());
        }
        self.preflight_identity(&mut a)?;
        request.visit_sources(&mut |text| a.text(text))?;
        use crate::remote::control::{Change, Request};
        match request {
            Request::Options {} => {
                self.preflight_projects(&mut a)?;
                // Grouping the project choices stores one index per listed session.
                a.source(
                    self.agent_history
                        .sessions
                        .len()
                        .saturating_mul(size_of::<usize>()),
                )?;
                return self.preflight_models(&mut a);
            }
            Request::Change(
                change @ (Change::Send {
                    provider,
                    session_id,
                    ..
                }
                | Change::Enqueue {
                    provider,
                    session_id,
                    ..
                }),
            ) => {
                a.source(self.remote_receipts.projected_bytes(device, change.id()))?;
                let Ok(p) = crate::host_core::control::parse_provider(provider) else {
                    return Ok(());
                };
                self.preflight_models(&mut a)?;
                self.preflight_worktrees(&mut a)?;
                if let Ok(index) = self.control_index(provider, session_id) {
                    let chat = &self.agent_chat.sessions[index];
                    let native = chat.native_id.as_deref().unwrap_or(&chat.session.id);
                    self.preflight_matching_listing(&mut a, |provider, id| {
                        provider == p && id == native
                    })?;
                    return self.preflight_control_chat(index, &mut a);
                }
                // Resuming a listed session constructs its row and opens an empty transcript.
                return self.preflight_matching_listing(&mut a, |provider, id| {
                    provider == p && id == session_id
                });
            }
            Request::Conversation {
                provider,
                session_id,
                ..
            } => {
                if let Ok(index) = self.control_index(provider, session_id) {
                    let chat = &self.agent_chat.sessions[index];
                    a.text(&chat.session.id)?;
                    a.text(&chat.session.cwd)?;
                    a.text(&chat.session.title)?;
                    a.optional(chat.native_id.as_deref())?;
                    self.preflight_worktrees(&mut a)?;
                    self.preflight_models(&mut a)?;
                    return self.preflight_control_chat(index, &mut a);
                }
                let Ok(provider) = crate::host_core::control::parse_provider(provider) else {
                    return Ok(());
                };
                return self
                    .preflight_matching_listing(&mut a, |p, id| p == provider && id == session_id);
            }
            _ => {}
        }
        if let crate::remote::control::Request::Attachment { request, .. } = request {
            match request {
                crate::remote::attachments::Request::Put {
                    upload_id,
                    media_type,
                    sha256,
                    chunk,
                    ..
                } => {
                    a.text(upload_id)?;
                    a.text(media_type)?;
                    a.text(sha256)?;
                    a.source(chunk.len())?;
                }
                crate::remote::attachments::Request::Delete { attachment_id } => {
                    a.text(attachment_id)?
                }
            }
        }
        self.preflight_control(&mut a)?;
        self.preflight_listing(&mut a)?;
        self.preflight_projects(&mut a)?;
        match request {
            crate::remote::control::Request::AccountUsage { .. } => {
                for p in [
                    crate::runtime::Provider::Claude,
                    crate::runtime::Provider::Codex,
                ] {
                    let (_, usage, error) = self.account_usage.view(p);
                    a.optional(error)?;
                    if let Some(usage) = usage {
                        a.optional(usage.plan.as_deref())?;
                        for w in &usage.windows {
                            a.optional(w.scope.as_deref())?;
                        }
                    }
                }
            }
            crate::remote::control::Request::Change(change) => {
                a.source(self.remote_receipts.projected_bytes(device, change.id()))?
            }
            _ => {}
        }
        Ok(())
    }
    /// Every ordinary peer producer is admitted against its borrowed business sources.
    /// Conversation/image/file replies also check their late-arriving sources at the
    /// owner callback. IPC calls pass an unbounded allowance and retain their content.
    pub(crate) fn preflight_reply(
        &self,
        connection: super::ConnectionId,
        id: &str,
        operation: &O,
        mut allowance: ReplyAllowance,
    ) -> Result<ReplyAllowance, ClientReplyPayload> {
        if !allowance.bounded() {
            return Ok(allowance);
        }
        self.preflight_identity(&mut allowance)?;
        // A change can place request text into the snapshot its receipt constructs.
        // Admit those new sources before the business mutation, including deferred Fork.
        use meerkat_protocol::view::{ObservationOperation as B, SessionOperation as S};
        match operation {
            O::SubmitInput { text, .. } | O::EditQueued { text, .. } => allowance.text(text)?,
            O::Sessions(
                S::Create { input, .. }
                | S::Fork { input, .. }
                | S::Resume {
                    input: Some(input), ..
                },
            )
            | O::Observe(B::CommitDeferredFork { input, .. }) => allowance.text(&input.text)?,
            O::RespondAnswers { answers, .. } => {
                for answer in answers {
                    for text in &answer.answers {
                        allowance.text(text)?;
                    }
                }
            }
            O::RespondChoice { feedback, .. } => allowance.optional(feedback.as_deref())?,
            _ => {}
        }
        if let Some(c) = self.clients.get(connection) {
            allowance.source(
                self.remote_receipts
                    .projected_bytes(&c.context.principal.scope(), id),
            )?;
        }
        match operation {
            O::ReadSnapshot { .. } | O::ReadHistorySnapshot { .. } => {
                self.preflight_listing(&mut allowance)?;
                self.preflight_projects(&mut allowance)?;
                self.preflight_attention(&mut allowance)?;
                self.preflight_settings(&mut allowance)?;
            }
            O::Projects(meerkat_protocol::view::ProjectOperation::Workspace(_)) => {}
            O::Projects(_) => self.preflight_projects(&mut allowance)?,
            O::Worktrees(_) => self.preflight_worktrees(&mut allowance)?,
            O::Integrations(_) => self.preflight_integrations(&mut allowance)?,
            O::Remote(_) => self.preflight_remote(&mut allowance)?,
            O::ReadSettings | O::UpdateSettings { .. } => {
                self.preflight_settings(&mut allowance)?
            }
            O::ReadQueue { session, .. } => {
                if let Some(index) = self.conversation_index(session) {
                    let chat = &self.agent_chat.sessions[index];
                    for item in &chat.queue {
                        allowance.text(&item.id)?;
                        allowance.text(&item.prompt.text)?;
                        allowance.optional(item.error.as_deref())?;
                        for image in &item.prompt.images {
                            allowance.text(&image.id)?;
                            if let Some(d) = &image.data {
                                allowance.text(d.media_type)?;
                            }
                        }
                    }
                    if let Some(crate::agent_chat::Pause::Failed(e)) = &chat.paused {
                        allowance.optional(e.message())?;
                    }
                }
            }
            O::ReadModelOptions(_)
            | O::ReadSessionConfiguration(_)
            | O::SetPermission { .. }
            | O::SetModel { .. }
            | O::SetEffort { .. } => {
                self.preflight_models(&mut allowance)?;
                self.preflight_control(&mut allowance)?;
                for chat in &self.agent_chat.sessions {
                    allowance.optional(chat.model.as_deref())?;
                    allowance.optional(chat.model_choice.as_deref())?;
                    allowance.optional(chat.model_error.as_deref())?;
                    allowance.optional(chat.effort.as_deref())?;
                    allowance.optional(chat.effort_choice.as_deref())?;
                    allowance.optional(chat.effort_error.as_deref())?;
                    if let Some(crate::agent_chat::permission::PermissionError::Refused(s)) =
                        &chat.permission_error
                    {
                        allowance.text(s)?;
                    }
                }
            }
            O::ReadAccountUsage { .. } => {
                for p in [
                    crate::runtime::Provider::Claude,
                    crate::runtime::Provider::Codex,
                ] {
                    let (_, usage, error) = self.account_usage.view(p);
                    allowance.optional(error)?;
                    // Usage is a typed scalar record with bounded provider labels.
                    if let Some(usage) = usage {
                        allowance.optional(usage.plan.as_deref())?;
                        for w in &usage.windows {
                            allowance.optional(w.scope.as_deref())?;
                        }
                    }
                }
            }
            O::ReadHostMetrics => {
                // Fixed-size scalar metrics struct.
            }
            O::Observe(_) | O::Sessions(_) => {
                self.preflight_listing(&mut allowance)?;
                self.preflight_attention(&mut allowance)?;
                allowance.optional(self.agent_history.list_error.as_deref())?;
                allowance.optional(self.marks_error.as_deref())?;
                for input in &self.remote_inputs {
                    allowance.text(&input.id)?;
                    allowance.source(256)?;
                }
                self.preflight_control(&mut allowance)?;
            }
            O::Runtimes(_) => {
                for result in self.runtime_results.iter().flatten() {
                    match result {
                        Ok(r) => {
                            allowance.source(r.executable.as_os_str().len().saturating_mul(3))?;
                            allowance.text(&r.version)?;
                        }
                        Err(e) => allowance.text(e)?,
                    }
                }
                for result in self.host_tool_results.iter().flatten() {
                    match result {
                        Ok(r) => {
                            allowance.source(r.executable.as_os_str().len().saturating_mul(3))?;
                            allowance.text(&r.version)?;
                            match &r.auth {
                                crate::runtime::host_tools::HostToolAuth::NotApplicable => {}
                                crate::runtime::host_tools::HostToolAuth::Authenticated {
                                    account,
                                } => allowance.text(account)?,
                                crate::runtime::host_tools::HostToolAuth::Unauthenticated {
                                    note,
                                } => allowance.text(note)?,
                            }
                        }
                        Err(e) => allowance.text(&e.message)?,
                    }
                }
                self.preflight_settings(&mut allowance)?;
                if let crate::host_core::LoginEnvStatus::Fallback(e) = &self.login_env {
                    allowance.text(e)?;
                }
            }
            O::ReadConversation { .. }
            | O::ReadImage { .. }
            | O::ReadFilePreview { .. }
            | O::ReadFilePreviewImage { .. } => self.preflight_listing(&mut allowance)?,
            O::ReadPendingDetail { .. } => {
                self.preflight_listing(&mut allowance)?;
                self.preflight_control(&mut allowance)?;
            }
            O::Subscriptions(_) => {
                self.preflight_listing(&mut allowance)?;
                self.preflight_projects(&mut allowance)?;
                self.preflight_attention(&mut allowance)?;
                self.preflight_settings(&mut allowance)?;
                self.preflight_models(&mut allowance)?;
                self.preflight_worktrees(&mut allowance)?;
                self.preflight_remote(&mut allowance)?;
                self.preflight_integrations(&mut allowance)?;
                for (index, _) in self.agent_chat.sessions.iter().enumerate() {
                    self.preflight_chat(index, &mut allowance)?;
                }
            }
            O::ReadToolOutput { .. }
            | O::Attachments(_)
            | O::ResourceTransfer(_)
            | O::Maintenance(_)
            | O::Service(_)
            | O::SetClientLocale(_)
            | O::SetClientView(_)
            | O::SetClientPresence { .. } => {}
            O::SubmitInput { .. }
            | O::Interrupt(_)
            | O::RespondAnswers { .. }
            | O::RespondChoice { .. }
            | O::EditQueued { .. }
            | O::CancelQueued { .. }
            | O::SteerQueued { .. }
            | O::ResumeQueue { .. } => self.preflight_control(&mut allowance)?,
        }
        Ok(allowance)
    }
    fn preflight_control(&self, a: &mut ReplyAllowance) -> Result<(), ClientReplyPayload> {
        self.preflight_models(a)?;
        self.preflight_worktrees(a)?;
        for index in 0..self.agent_chat.sessions.len() {
            self.preflight_control_chat(index, a)?;
        }
        Ok(())
    }
    fn preflight_control_chat(
        &self,
        index: usize,
        a: &mut ReplyAllowance,
    ) -> Result<(), ClientReplyPayload> {
        let chat = &self.agent_chat.sessions[index];
        self.preflight_chat(index, a)?;
        a.optional(chat.model_choice.as_deref())?;
        a.optional(chat.effort.as_deref())?;
        a.optional(chat.effort_choice.as_deref())?;
        for m in chat.transcript.messages.iter().rev().take(100) {
            a.source(message_sources(m).saturating_add(m.anchor.as_ref().map_or(0, String::len)))?;
        }
        // Legacy mutation receipts build a phone snapshot before extracting the
        // typed receipt. Account its page/activity/plan/queue scratch as well.
        for activity in &chat.transcript.activity {
            a.json(&activity.steps)?;
        }
        for step in &chat.transcript.plan.steps {
            a.text(&step.text)?;
        }
        a.optional(chat.transcript.warning.as_deref())?;
        for (id, _) in chat.transcript.inflight.calls() {
            a.text(id)?;
        }
        for q in &chat.queue {
            a.text(&q.id)?;
            a.source(q.prompt.text.len().min(1024))?;
            a.optional(q.error.as_deref())?;
        }
        Ok(())
    }
    pub(crate) fn preflight_identity(
        &self,
        a: &mut ReplyAllowance,
    ) -> Result<(), ClientReplyPayload> {
        a.text(&self.service_version)?;
        a.text(&self.remote_control_epoch)?;
        a.source(self.config_dir.as_os_str().len().saturating_mul(3))
    }
    fn preflight_settings(&self, a: &mut ReplyAllowance) -> Result<(), ClientReplyPayload> {
        a.json(&self.settings)?;
        a.json(&self.settings_pending)?;
        a.optional(self.settings_error.as_deref())
    }
    fn preflight_models(&self, a: &mut ReplyAllowance) -> Result<(), ClientReplyPayload> {
        for p in [
            crate::runtime::Provider::Claude,
            crate::runtime::Provider::Codex,
            crate::runtime::Provider::Antigravity,
        ] {
            for m in self.agent_chat.models(p).unwrap_or_default() {
                a.text(&m.id)?;
                a.text(&m.name)?;
                a.text(&m.description)?;
                a.optional(m.resolved.as_deref())?;
                for e in &m.efforts {
                    a.text(e)?;
                }
            }
        }
        Ok(())
    }
    pub(crate) fn preflight_chat(
        &self,
        index: usize,
        a: &mut ReplyAllowance,
    ) -> Result<(), ClientReplyPayload> {
        let chat = &self.agent_chat.sessions[index];
        a.optional(
            chat.error
                .as_ref()
                .and_then(crate::agent_chat::ChatError::message),
        )?;
        if let Some(crate::agent_chat::ChatError::Directory { cwd, .. }) = &chat.error {
            a.text(cwd)?;
        }
        for (id, content) in &chat.approvals {
            // Approval ids can contain provider-owned strings; the serialization is
            // counted through their pending source, while key output is capped256.
            let _ = id;
            a.text(content)?;
        }
        for value in chat.pending_details.values() {
            a.json(value)?;
        }
        Ok(())
    }
    pub(crate) fn preflight_listing(
        &self,
        a: &mut ReplyAllowance,
    ) -> Result<(), ClientReplyPayload> {
        self.preflight_matching_listing(a, |_, _| true)
    }
    fn preflight_matching_listing(
        &self,
        a: &mut ReplyAllowance,
        matches: impl Fn(crate::runtime::Provider, &str) -> bool,
    ) -> Result<(), ClientReplyPayload> {
        use crate::runtime::Provider;
        // session_rows, all-table snapshot_revision, selected summary and final DTO
        // can coexist. Charge four additional copies of all string sources here.
        let mut size = 0usize;
        let mut add = |s: &str| {
            size = size.saturating_add(s.len()).saturating_add(256);
        };
        for s in self
            .agent_history
            .sessions
            .iter()
            .filter(|s| matches(s.provider, &s.id))
        {
            add(&s.id);
            add(&s.title);
            add(&s.cwd);
        }
        for s in self
            .agent_chat
            .sessions
            .iter()
            .filter(|s| matches(s.provider, s.native_id.as_deref().unwrap_or(&s.session.id)))
        {
            add(&s.session.id);
            add(&s.session.title);
            add(&s.session.cwd);
            if let Some(id) = &s.native_id {
                add(id);
            }
            if let Some(e) = s.shown_error() {
                if let Some(message) = e.message() {
                    add(message);
                }
                if let crate::agent_chat::ChatError::Directory { cwd, .. } = e {
                    add(cwd);
                }
            }
        }
        for s in self
            .live
            .claude
            .iter()
            .filter(|s| matches(Provider::Claude, &s.session_id))
        {
            add(&s.session_id);
            add(&s.cwd);
        }
        for s in self
            .live
            .codex
            .iter()
            .filter(|s| matches(Provider::Codex, &s.thread_id))
        {
            add(&s.thread_id);
            if let Some(s) = &s.session {
                add(&s.id);
                add(&s.title);
                add(&s.cwd);
            }
        }
        for s in self
            .daemon
            .threads
            .iter()
            .filter(|s| matches(Provider::Codex, &s.id))
        {
            add(&s.id);
            add(&s.cwd);
            add(&s.preview);
        }
        for (id, title) in self.codex_titles.iter() {
            if matches(Provider::Codex, id) {
                add(title);
            }
        }
        a.source(size.saturating_mul(4))
    }
    fn preflight_attention(&self, a: &mut ReplyAllowance) -> Result<(), ClientReplyPayload> {
        for n in self.attention.notifications() {
            a.text(&n.key.1)?;
            a.optional(n.agent.as_deref())?;
            a.text(&n.summary)?;
            a.text(&n.cwd)?;
        }
        for f in &self.deferred_forks {
            a.text(&f.id)?;
            a.text(&f.session.session_id)?;
            a.optional(f.through.as_deref())?;
        }
        Ok(())
    }
    fn preflight_projects(&self, a: &mut ReplyAllowance) -> Result<(), ClientReplyPayload> {
        // names() may expand names through all ancestors, then project_page copies
        // the selected page from the full projection.
        for p in self.projects.paths() {
            a.source(p.len().saturating_mul(4))?;
        }
        for name in self.projects.custom_names() {
            a.source(name.len().saturating_mul(3))?;
        }
        a.optional(self.projects_error.as_deref())?;
        if let Some(job) = &self.import_job {
            a.text(&job.id)?;
            a.optional(job.persistence_error.as_deref())?;
            if let Some(outcomes) = &job.outcomes {
                for o in outcomes {
                    if let Err(e) = &o.result {
                        a.text(e)?;
                    }
                }
            }
        }
        Ok(())
    }
    fn preflight_worktrees(&self, a: &mut ReplyAllowance) -> Result<(), ClientReplyPayload> {
        a.json(&self.worktrees.records())?;
        a.optional(self.worktrees_error.as_deref())?;
        for id in self.worktree_present.iter() {
            a.text(id)?;
        }
        fn removal(
            a: &mut ReplyAllowance,
            r: &crate::worktrees::Removal,
        ) -> Result<(), ClientReplyPayload> {
            if let crate::worktrees::Removal::Failed(e) = r {
                use crate::worktrees::git::RemoveError;
                match e {
                    RemoveError::Busy => {}
                    RemoveError::Dirty(s) | RemoveError::Unknown(s) | RemoveError::Git(s) => {
                        a.text(s)?
                    }
                }
            }
            Ok(())
        }
        for (id, r) in self.worktree_removals.iter() {
            a.text(id)?;
            removal(a, r)?;
        }
        if let Some(job) = &self.worktree_job {
            a.text(&job.id)?;
            a.optional(job.worktree_id.as_deref())?;
            if let Some(r) = &job.outcome {
                removal(a, r)?;
            }
        }
        Ok(())
    }
    fn preflight_integrations(&self, a: &mut ReplyAllowance) -> Result<(), ClientReplyPayload> {
        for s in self.integrations.iter().flatten() {
            if let crate::integrations::Status::Unavailable(e) = s {
                a.text(e)?;
            }
        }
        for s in self.integration_errors.iter().flatten() {
            a.text(s)?;
        }
        for s in self.integration_updates.iter().flatten() {
            if let crate::integrations::AutoUpdate::Failed(e)
            | crate::integrations::AutoUpdate::ForwarderFailed(e) = s
            {
                a.text(e)?;
            }
        }
        if let Some(job) = &self.integration_job {
            a.text(&job.id)?;
            if let Some(Some(e)) = &job.done {
                a.text(e)?;
            }
        }
        Ok(())
    }
    fn preflight_remote(&self, a: &mut ReplyAllowance) -> Result<(), ClientReplyPayload> {
        use crate::remote::PairingView;
        a.json(&self.remote.devices)?;
        if let Some(peer) = &self.remote.peer {
            a.optional(peer.bound_address.as_deref())?;
            for address in &peer.direct_addresses {
                a.text(&address.host)?;
            }
            for relay in &peer.relay_urls {
                a.text(relay)?;
            }
            if let Some(error) = &peer.error {
                a.text(&error.message)?;
            }
        }
        if let Some(e) = &self.remote.error {
            a.text(&e.message)?;
        }
        match &self.remote.pairing {
            PairingView::Showing { url, .. } => a.text(url)?,
            PairingView::Paired { name, model } => {
                a.text(name)?;
                a.text(model)?;
            }
            PairingView::Idle => {}
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use crate::agent_history::{Body, Message, Origin, Role, Session, Transcript};
    use crate::application::{ApplicationRequest, Principal, Responder};
    use crate::host_core::{CoreOptions, HostCore};
    use meerkat_connectivity::budget::{ConnectionBudget, GlobalControlBudget};
    use meerkat_protocol::view::{
        ClientOperation, ClientProfile, ClientReplyPayload, ClientRequest, Provider, SessionAddress,
    };
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;
    use std::sync::Arc;

    struct WatchingAllocator;
    thread_local! { static LARGEST: Cell<Option<usize>> = const { Cell::new(None) }; }
    #[global_allocator]
    static ALLOCATOR: WatchingAllocator = WatchingAllocator;
    unsafe impl GlobalAlloc for WatchingAllocator {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let _ = LARGEST.try_with(|largest| {
                if let Some(n) = largest.get() {
                    largest.set(Some(n.max(layout.size())));
                }
            });
            // SAFETY: delegates the unchanged allocation contract to System.
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            // SAFETY: each allocation originates from System with this layout.
            unsafe { System.dealloc(ptr, layout) }
        }
        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            let _ = LARGEST.try_with(|largest| {
                if let Some(n) = largest.get() {
                    largest.set(Some(n.max(size)));
                }
            });
            // SAFETY: delegates the unchanged reallocation contract to System.
            unsafe { System.realloc(ptr, layout, size) }
        }
    }
    pub(crate) fn watched<T>(f: impl FnOnce() -> T) -> (T, usize) {
        LARGEST.with(|n| n.set(Some(0)));
        let value = f();
        let largest = LARGEST.with(|n| n.replace(None).unwrap());
        (value, largest)
    }
    fn setup() -> (
        tempfile::TempDir,
        HostCore,
        crate::application::ConnectionId,
        SessionAddress,
        ConnectionBudget,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let mut core = HostCore::new(CoreOptions {
            config_dir: dir.path().join("config"),
            user_dir: dir.path().into(),
            settings: Default::default(),
            settings_error: None,
            documents: None,
            temp_dirs: vec![],
            locale: crate::language::Locale::English,
            worktree_root: dir.path().join("worktrees"),
        });
        let session = SessionAddress {
            provider: Provider::Claude,
            session_id: "history".into(),
        };
        core.agent_history.sessions = Arc::from([Session {
            provider: crate::runtime::Provider::Claude,
            id: "history".into(),
            title: "history".into(),
            cwd: dir.path().to_string_lossy().into(),
            source: None,
            source_raw: None,
            origin: Origin::File(dir.path().join("history.jsonl")),
            updated: std::time::SystemTime::UNIX_EPOCH,
        }]);
        let connection = core.connect(Principal::LocalUser, ClientProfile::Desktop);
        let budget = ConnectionBudget::new(
            GlobalControlBudget::isolated_for_test(),
            meerkat_protocol::connectivity::PeerCapabilities {
                max_frame_bytes: 128 * 1024 * 1024,
                max_bulk_streams: 4,
            },
        )
        .unwrap();
        (dir, core, connection, session, budget)
    }
    fn message(text: String) -> Arc<Message> {
        Arc::new(Message {
            role: Role::Assistant,
            text,
            body: Body::Plain,
            turn_start: false,
            anchor: None,
            images: vec![],
            annotations: vec![],
        })
    }
    fn request(
        core: &mut HostCore,
        connection: crate::application::ConnectionId,
        session: &SessionAddress,
        responder: Responder,
        id: &str,
    ) {
        core.apply(
            ApplicationRequest {
                connection,
                request: ClientRequest {
                    id: id.into(),
                    epoch: None,
                    operation: ClientOperation::ReadConversation {
                        session: session.clone(),
                        before: None,
                        limit: 100,
                    },
                },
            },
            responder,
        );
    }
    #[test]
    fn accounted_history_refuses_before_copy_and_skips_oversized_next_candidate() {
        for small_last in [false, true] {
            let (_dir, mut core, connection, session, budget) = setup();
            let runtime = tokio::runtime::Runtime::new().unwrap();
            let permit = runtime
                .block_on(budget.acquire_exchange(1024, 16 * 1024 * 1024))
                .unwrap();
            let (send, mut recv) = tokio::sync::oneshot::channel();
            request(
                &mut core,
                connection,
                &session,
                Responder::Accounted {
                    reply: send,
                    permit: Some(permit),
                },
                "large",
            );
            let jobs = core.deferred_reads.take_jobs();
            let crate::agent_history::Job::Detail(_, ticket, _) = &jobs[0] else {
                panic!("deferred owner")
            };
            let mut transcript = Transcript {
                messages: vec![message("x".repeat(48 * 1024 * 1024))],
                ..Default::default()
            };
            if small_last {
                transcript.messages.push(message("small".into()));
            }
            drop(runtime); // the asynchronous owner, rather than the network runtime, holds the allowance.
            let (_, largest) = watched(|| core.transcript_read(*ticket, Ok(transcript)));
            assert!(
                largest < 48 * 1024 * 1024,
                "projection copied oversized source: {largest}"
            );
            let (reply, permit) = recv.try_recv().unwrap();
            assert!(permit.is_some());
            match reply.payload {
                ClientReplyPayload::Failure(f) if !small_last => {
                    assert_eq!(f.code, "resource_limit")
                }
                ClientReplyPayload::Conversation(c) if small_last => {
                    assert_eq!(c.transcript.messages.len(), 1);
                    assert_eq!(c.transcript.messages[0].text, "small");
                }
                other => panic!("unexpected reply {other:?}"),
            }
        }
    }
    #[test]
    fn retained_actual_owner_replies_keep_their_shared_exchange_reservations() {
        let (_dir, mut core, _, session, budget) = setup();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let mut receivers = Vec::new();
        let mut held = 0usize;
        for index in 0..7 {
            let connection = core.connect(Principal::LocalUser, ClientProfile::Desktop);
            let permit = runtime
                .block_on(budget.acquire_exchange(1024, 16 * 1024 * 1024))
                .unwrap();
            held += permit.bytes() as usize;
            let (send, recv) = tokio::sync::oneshot::channel();
            request(
                &mut core,
                connection,
                &session,
                Responder::Accounted {
                    reply: send,
                    permit: Some(permit),
                },
                &format!("retained-{index}"),
            );
            receivers.push(recv);
        }
        let jobs = core.deferred_reads.take_jobs();
        assert_eq!(
            jobs.len(),
            1,
            "the actual deferred owner shares one history read"
        );
        let crate::agent_history::Job::Detail(_, ticket, _) = &jobs[0] else {
            panic!("history")
        };
        drop(runtime);
        assert_eq!(budget.snapshot().global_control_bytes as usize, held);
        let source = "x".repeat(1024 * 1024);
        let transcript = Transcript {
            messages: vec![message(source)],
            ..Default::default()
        };
        let (_, largest) = watched(|| core.transcript_read(*ticket, Ok(transcript)));
        assert!(
            largest <= 1024 * 1024,
            "unexpected unbounded scratch allocation {largest}"
        );
        // Leave all seven actual replies in their oneshot owners simultaneously.
        assert_eq!(budget.snapshot().global_control_bytes as usize, held);
        let mut replies = Vec::new();
        let mut buffers = 0usize;
        for mut receiver in receivers {
            let (reply, permit) = receiver.try_recv().unwrap();
            let ClientReplyPayload::Conversation(c) = &reply.payload else {
                panic!("conversation")
            };
            let capacity = c.transcript.messages[0].text.capacity();
            buffers += capacity;
            assert!(
                capacity * 2 <= permit.as_ref().unwrap().bytes() as usize,
                "reply plus its future encoding must be covered before either is retained"
            );
            replies.push((reply, permit));
        }
        assert_eq!(buffers, 7 * 1024 * 1024);
        assert!(buffers * 2 <= held);
        assert!(held <= meerkat_protocol::connectivity::GLOBAL_CONTROL_BYTES as usize);
        drop(replies);
        assert_eq!(budget.snapshot().global_control_bytes, 0);
    }

    #[test]
    fn plain_ipc_owner_keeps_the_oversized_first_message() {
        let (_dir, mut core, connection, session, _) = setup();
        let (send, mut recv) = tokio::sync::oneshot::channel();
        request(&mut core, connection, &session, send.into(), "plain");
        let jobs = core.deferred_reads.take_jobs();
        let crate::agent_history::Job::Detail(_, ticket, _) = &jobs[0] else {
            panic!("history")
        };
        core.transcript_read(
            *ticket,
            Ok(Transcript {
                messages: vec![message("x".repeat(48 * 1024 * 1024))],
                ..Default::default()
            }),
        );
        let ClientReplyPayload::Conversation(c) = recv.try_recv().unwrap().payload else {
            panic!("IPC conversation")
        };
        assert_eq!(c.transcript.messages[0].text.len(), 48 * 1024 * 1024);
    }

    #[test]
    fn ipc_accounted_without_a_peer_permit_is_unbounded() {
        let (_dir, mut core, connection, session, _) = setup();
        let (send, mut recv) = tokio::sync::oneshot::channel();
        request(
            &mut core,
            connection,
            &session,
            Responder::Accounted {
                reply: send,
                permit: None,
            },
            "ipc-accounted",
        );
        let jobs = core.deferred_reads.take_jobs();
        let crate::agent_history::Job::Detail(_, ticket, _) = &jobs[0] else {
            panic!("history")
        };
        core.transcript_read(
            *ticket,
            Ok(Transcript {
                messages: vec![message("x".repeat(48 * 1024 * 1024))],
                ..Default::default()
            }),
        );
        let (reply, permit) = recv.try_recv().unwrap();
        assert!(permit.is_none());
        let ClientReplyPayload::Conversation(c) = reply.payload else {
            panic!("IPC conversation")
        };
        assert_eq!(c.transcript.messages[0].text.len(), 48 * 1024 * 1024);
    }

    #[test]
    fn owned_conversation_refuses_before_the_large_projection_copy() {
        let (_dir, mut core, connection, session, budget) = setup();
        let saved = core.agent_history.sessions[0].clone();
        core.agent_chat.open_history(
            crate::runtime::Provider::Claude,
            &saved,
            Transcript {
                messages: vec![message("x".repeat(48 * 1024 * 1024))],
                ..Default::default()
            },
        );
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let permit = runtime
            .block_on(budget.acquire_exchange(1024, 16 * 1024 * 1024))
            .unwrap();
        let (send, mut recv) = tokio::sync::oneshot::channel();
        let (_, largest) = watched(|| {
            request(
                &mut core,
                connection,
                &session,
                Responder::Accounted {
                    reply: send,
                    permit: Some(permit),
                },
                "owned",
            )
        });
        assert!(
            largest < 48 * 1024 * 1024,
            "oversized owned projection copied {largest}"
        );
        let (reply, _) = recv.try_recv().unwrap();
        let ClientReplyPayload::Failure(f) = reply.payload else {
            panic!("bounded owner failure")
        };
        assert_eq!(f.code, "resource_limit");
    }

    #[test]
    fn streamed_revision_hashes_match_original_unicode_escaping_and_combined_state() {
        use super::super::sessions::{debug_hash, fingerprint};
        use prost::Message as _;
        let (_dir, mut core, _, _, _) = setup();
        let saved = core.agent_history.sessions[0].clone();
        let text = "中文 🦊 e\u{301} \"quoted\" \\slash\n\t\u{0}";
        let mut transcript = Transcript {
            messages: vec![message(text.into())],
            warning: Some(text.into()),
            ..Default::default()
        };
        transcript
            .activity
            .push(Arc::new(crate::agent_history::activity::Activity {
                after: 1,
                steps: vec![crate::agent_history::activity::Step::Command(
                    crate::agent_history::activity::Command {
                        command: text.into(),
                        description: Some(text.into()),
                        failed: true,
                    },
                )],
            }));
        transcript.plan.steps.push(
            crate::agent_history::plan::Step::new(
                text,
                crate::agent_history::plan::Status::InProgress,
            )
            .unwrap(),
        );
        let id = core
            .agent_chat
            .open_history(crate::runtime::Provider::Claude, &saved, transcript);
        let approval = crate::domain::ApprovalId::allocate();
        core.agent_chat.sessions[id.0]
            .approvals
            .push((approval.clone(), text.into()));
        core.agent_chat.sessions[id.0].pending_details.insert(approval, serde_json::json!({"tool": text, "input": { "command":text, "n":12, "array":[null, true, text] }}));
        core.agent_chat.sessions[id.0].error =
            Some(crate::agent_chat::ChatError::Agent(text.into()));
        let chat = &core.agent_chat.sessions[id.0];
        let t = &chat.transcript;
        let tail = |len: usize| len.saturating_sub(4);
        let original_transcript = fingerprint((
            t.messages
                .iter()
                .map(|m| (m.text.len(), m.images.len()))
                .collect::<Vec<_>>(),
            format!("{:?}", &t.messages[tail(t.messages.len())..]),
            t.activity
                .iter()
                .map(|a| (a.after, a.steps.len()))
                .collect::<Vec<_>>(),
            format!("{:?}", &t.activity[tail(t.activity.len())..]),
            t.context_window.map(|w| (w.used, w.capacity)),
            format!("{:?}", t.turns),
            format!("{:?}", t.plan),
            &t.warning,
            format!("{:?}", t.inflight),
        ));
        assert_eq!(
            super::super::details::transcript_fingerprint(t),
            original_transcript
        );
        let original_conversation = fingerprint((
            original_transcript,
            chat.approvals
                .iter()
                .map(|(id, content)| {
                    (
                        core.pending_key(0, id),
                        content.clone(),
                        format!("{:?}", chat.pending_details.get(id)),
                    )
                })
                .collect::<Vec<_>>(),
            format!("{:?}", chat.plan_starts()),
            chat.busy,
            core.turn_running(0),
            core.facts().conversation_alive(0),
            core.owned_control_states(0).encode_to_vec(),
            chat.error.as_ref().map(|e| format!("{e:?}")),
        ));
        assert_eq!(core.conversation_revision(0), original_conversation);
        for value in [
            serde_json::json!(text),
            serde_json::json!({"text":text,"array":[null,false,13]}),
        ] {
            assert_eq!(
                fingerprint(debug_hash(Some(&value))),
                fingerprint(format!("{:?}", Some(&value)))
            );
        }
    }
    #[test]
    fn snapshot_aggregate_is_checked_before_any_row_title_copy() {
        let (_dir, mut core, connection, _, budget) = setup();
        let saved = &core.agent_history.sessions[0];
        core.agent_history.sessions = (0..32)
            .map(|i| Session {
                id: format!("history-{i}"),
                title: "x".repeat(128 * 1024),
                ..saved.clone()
            })
            .collect::<Vec<_>>()
            .into();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let permit = runtime
            .block_on(budget.acquire_exchange(1024, 16 * 1024 * 1024))
            .unwrap();
        let (send, mut recv) = tokio::sync::oneshot::channel();
        let (_, largest) = watched(|| {
            core.apply(
                ApplicationRequest {
                    connection,
                    request: ClientRequest {
                        id: "snapshot".into(),
                        epoch: None,
                        operation: ClientOperation::ReadSnapshot {
                            source_filter: Default::default(),
                            cursor: None,
                            limit: 100,
                        },
                    },
                },
                Responder::Accounted {
                    reply: send,
                    permit: Some(permit),
                },
            )
        });
        assert!(
            largest < 128 * 1024,
            "a row was cloned before aggregate admission: {largest}"
        );
        let (reply, _) = recv.try_recv().unwrap();
        let ClientReplyPayload::Failure(f) = reply.payload else {
            panic!("snapshot refusal")
        };
        assert_eq!(f.code, "resource_limit");
    }

    #[test]
    fn pending_json_is_checked_before_expansion_and_projection() {
        let (_dir, mut core, connection, session, budget) = setup();
        let saved = core.agent_history.sessions[0].clone();
        let id = core.agent_chat.open_history(
            crate::runtime::Provider::Claude,
            &saved,
            Transcript::default(),
        );
        let approval = crate::domain::ApprovalId::allocate();
        core.agent_chat.sessions[id.0]
            .approvals
            .push((approval.clone(), "pending".into()));
        core.agent_chat.sessions[id.0].pending_details.insert(
            approval,
            serde_json::json!({"tool":"test","input":"x".repeat(48 * 1024 * 1024)}),
        );
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let permit = runtime
            .block_on(budget.acquire_exchange(1024, 16 * 1024 * 1024))
            .unwrap();
        let (send, mut recv) = tokio::sync::oneshot::channel();
        let (_, largest) = watched(|| {
            request(
                &mut core,
                connection,
                &session,
                Responder::Accounted {
                    reply: send,
                    permit: Some(permit),
                },
                "pending",
            )
        });
        assert!(
            largest < 48 * 1024 * 1024,
            "pending JSON was expanded before admission: {largest}"
        );
        let (reply, _) = recv.try_recv().unwrap();
        let ClientReplyPayload::Failure(f) = reply.payload else {
            panic!("pending refusal")
        };
        assert_eq!(f.code, "resource_limit");
    }

    #[test]
    fn mutation_refusal_precedes_control_for_existing_and_incoming_large_sources() {
        use meerkat_protocol::view::SubmitMode;
        for existing in [false, true] {
            let (_dir, mut core, connection, session, budget) = setup();
            let saved = core.agent_history.sessions[0].clone();
            let transcript = Transcript {
                messages: if existing {
                    vec![message("x".repeat(48 * 1024 * 1024))]
                } else {
                    vec![]
                },
                ..Default::default()
            };
            let chat =
                core.agent_chat
                    .open_history(crate::runtime::Provider::Claude, &saved, transcript);
            let operation = ClientOperation::SubmitInput {
                session,
                text: if existing {
                    "small".into()
                } else {
                    "x".repeat(48 * 1024 * 1024)
                },
                attachments: vec![],
                mode: SubmitMode::Send,
            };
            let epoch = core.identity().epoch;
            let runtime = tokio::runtime::Runtime::new().unwrap();
            let permit = runtime
                .block_on(budget.acquire_exchange(1024, 16 * 1024 * 1024))
                .unwrap();
            let (send, mut recv) = tokio::sync::oneshot::channel();
            let (_, largest) = watched(|| {
                core.apply(
                    ApplicationRequest {
                        connection,
                        request: ClientRequest {
                            id: "mutation".into(),
                            epoch: Some(epoch),
                            operation,
                        },
                    },
                    Responder::Accounted {
                        reply: send,
                        permit: Some(permit),
                    },
                )
            });
            assert!(
                largest < 48 * 1024 * 1024,
                "mutation copied an oversized source: {largest}"
            );
            let (reply, _) = recv.try_recv().unwrap();
            let ClientReplyPayload::Failure(f) = reply.payload else {
                panic!("mutation refusal")
            };
            assert_eq!(f.code, "resource_limit");
            assert!(
                core.remote_inputs.is_empty(),
                "refusal happened after control mutated inputs"
            );
            assert!(core.agent_chat.sessions[chat.0].queue.is_empty());
            assert_eq!(
                core.agent_chat.sessions[chat.0].transcript.messages.len(),
                usize::from(existing)
            );
        }
    }
    #[test]
    fn mobile_catalog_only_charges_transcripts_for_the_requested_detail() {
        use crate::remote::catalog::{Catalog, Entry, ReadRequest, Source, Summary};
        let (_dir, _core, _, _, budget) = setup();
        let catalog = Catalog::default();
        let large = Entry {
            summary: Summary {
                source: meerkat_protocol::view::SessionSource::Meerkat,
                source_info: None,
                provider: crate::runtime::Provider::Claude,
                session_id: "owned".into(),
                title: "small".into(),
                cwd: "/project".into(),
                updated: std::time::UNIX_EPOCH + std::time::Duration::from_secs(1),
                kind: "owned".into(),
                status: "done".into(),
                capabilities: Default::default(),
                states: Default::default(),
            },
            source: Source::Owned(Transcript {
                warning: Some("x".repeat(48 * 1024 * 1024)),
                ..Default::default()
            }),
            alive: false,
        };
        let mut summary = large.summary.clone();
        summary.session_id = "small".into();
        let small = Entry {
            summary,
            source: Source::Owned(Transcript::default()),
            alive: false,
        };
        catalog.publish(vec![large, small], false, None);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let permit = runtime
            .block_on(budget.acquire_exchange(1024, 16 * 1024 * 1024))
            .unwrap();
        let (reply, largest) = watched(|| {
            catalog.read_accounted(
                ReadRequest::Sessions {
                    offset: 0,
                    limit: 50,
                },
                super::ReplyAllowance::from_permit(Some(&permit)),
            )
        });
        assert!(reply.is_ok());
        assert!(largest < 128 * 1024);
        for request in [
            ReadRequest::Projects {
                offset: 0,
                limit: 1,
            },
            ReadRequest::ProjectSessions {
                project: "meerkat:temporary".into(),
                offset: 0,
                limit: 1,
            },
            ReadRequest::Detail {
                provider: crate::runtime::Provider::Claude,
                session_id: "small".into(),
                before: None,
                limit: 1,
                activity: true,
                since: None,
            },
        ] {
            let (reply, largest) = watched(|| {
                catalog.read_accounted(request, super::ReplyAllowance::from_permit(Some(&permit)))
            });
            assert!(reply.is_ok(), "{reply:?}");
            assert!(largest < 128 * 1024);
        }
        let (reply, largest) = watched(|| {
            catalog.read_accounted(
                ReadRequest::Detail {
                    provider: crate::runtime::Provider::Claude,
                    session_id: "owned".into(),
                    before: None,
                    limit: 1,
                    activity: true,
                    since: None,
                },
                super::ReplyAllowance::from_permit(Some(&permit)),
            )
        });
        assert_eq!(reply.unwrap_err(), "resource_limit");
        assert!(largest < 128 * 1024);
        drop(permit);
        assert_eq!(budget.snapshot().global_control_bytes, 0);
    }
    #[test]
    fn mobile_history_refresh_only_allocates_for_the_selected_row() {
        use crate::remote::control::{Reply, Request};
        let (_dir, mut core, _, _, _) = setup();
        let target = core.agent_history.sessions[0].clone();
        let mut unrelated = target.clone();
        unrelated.id = "elsewhere".into();
        unrelated.title = "x".repeat(512 * 1024);
        core.agent_history.sessions = Arc::from([unrelated, target]);
        let request = Request::Conversation {
            provider: "claude".into(),
            session_id: "history".into(),
            since: None,
        };
        let allowance = super::ReplyAllowance {
            remaining: Some(256 * 1024),
        };
        assert!(core.preflight_listing(&mut allowance.clone()).is_err());
        core.preflight_mobile_control("phone", &request, allowance)
            .unwrap();
        let (reply, largest) = watched(|| core.control("phone", request));
        assert!(largest < 512 * 1024);
        let Reply::Control(reply) = reply else {
            panic!("expected a control reply")
        };
        let Some(meerkat_protocol::v1::control_reply::Kind::Conversation(snapshot)) = reply.kind
        else {
            panic!("expected a conversation")
        };
        assert_eq!(snapshot.session.unwrap().title, "history");
    }

    #[test]
    fn mobile_reads_ignore_unrelated_transcripts() {
        use crate::remote::control::Request;
        let (_dir, mut core, _, _, _) = setup();
        let saved = core.agent_history.sessions[0].clone();
        core.agent_chat.open_history(
            crate::runtime::Provider::Claude,
            &saved,
            Transcript {
                messages: vec![message("x".repeat(512 * 1024))],
                ..Default::default()
            },
        );
        let allowance = super::ReplyAllowance {
            remaining: Some(256 * 1024),
        };
        let conversation = |id: String| Request::Conversation {
            provider: "claude".into(),
            session_id: id,
            since: None,
        };
        assert!(
            core.preflight_mobile_control("phone", &Request::Options {}, allowance)
                .is_ok()
        );
        assert!(
            core.preflight_mobile_control("phone", &conversation("other".into()), allowance)
                .is_ok()
        );
        let id = format!(
            "remote:{}:{}",
            core.remote_control_epoch, core.agent_chat.sessions[0].session.id
        );
        assert!(
            core.preflight_mobile_control("phone", &conversation(id), allowance)
                .is_err()
        );
    }

    #[test]
    fn mobile_photo_send_and_enqueue_ignore_unrelated_transcripts() {
        use crate::remote::control::{Change, Request};
        use crate::runtime::Provider;
        let (_dir, mut core, _, _, _) = setup();
        let mut target = core.agent_history.sessions[0].clone();
        core.agent_chat.open_history(
            Provider::Claude,
            &target,
            Transcript {
                messages: vec![message("x".repeat(512 * 1024))],
                ..Default::default()
            },
        );
        target.provider = Provider::Antigravity;
        target.id = "agy-session".into();
        let index = core
            .agent_chat
            .open_history(Provider::Antigravity, &target, Transcript::default())
            .0;
        let session_id = format!(
            "remote:{}:{}",
            core.remote_control_epoch, core.agent_chat.sessions[index].session.id
        );
        for change in [
            Change::Send {
                id: "send".into(),
                epoch: core.remote_control_epoch.clone(),
                provider: "antigravity".into(),
                session_id: session_id.clone(),
                text: "这是应用真实样式".into(),
                attachments: vec!["photo".into()],
            },
            Change::Enqueue {
                id: "queue".into(),
                epoch: core.remote_control_epoch.clone(),
                provider: "antigravity".into(),
                session_id: session_id.clone(),
                text: "这是应用真实样式".into(),
                attachments: vec!["photo".into()],
            },
        ] {
            core.preflight_mobile_control(
                "phone",
                &Request::Change(change),
                super::ReplyAllowance {
                    remaining: Some(256 * 1024),
                },
            )
            .unwrap();
        }
    }

    #[test]
    fn mobile_control_owner_checks_existing_and_incoming_sources_before_mutation_or_copy() {
        use crate::remote::control::{Change, Handler, Reply, Request};
        for existing in [false, true] {
            let (_dir, mut core, _, _, budget) = setup();
            if existing {
                let saved = core.agent_history.sessions[0].clone();
                core.agent_chat.open_history(
                    crate::runtime::Provider::Claude,
                    &saved,
                    Transcript {
                        messages: vec![message("x".repeat(48 * 1024 * 1024))],
                        ..Default::default()
                    },
                );
            }
            let request = Request::Change(Change::Send {
                id: "mobile-budget".into(),
                epoch: core.remote_control_epoch.clone(),
                provider: "claude".into(),
                session_id: "history".into(),
                text: if existing {
                    "small".into()
                } else {
                    "x".repeat(48 * 1024 * 1024)
                },
                attachments: Vec::new(),
            });
            let runtime = tokio::runtime::Runtime::new().unwrap();
            let permit = runtime
                .block_on(budget.acquire_exchange(
                    if existing { 1024 } else { 48 * 1024 * 1024 },
                    16 * 1024 * 1024,
                ))
                .unwrap();
            let (queued, receive) = std::sync::mpsc::channel();
            let handler = Handler::new(move |job| queued.send(job).unwrap());
            let result = runtime.spawn(async move {
                handler
                    .request_accounted("device".into(), request, Some(permit))
                    .await
            });
            let job = receive
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            let (_, largest) = watched(|| core.input(crate::host_core::Input::RemoteControl(job)));
            assert!(
                largest < 48 * 1024 * 1024,
                "mobile owner copied source before admission: {largest}"
            );
            assert!(core.remote_inputs.is_empty());
            let (reply, permit) = runtime.block_on(result).unwrap();
            assert!(matches!(reply, Reply::Refused(code) if code == "resource_limit"));
            assert!(permit.is_some());
            drop(permit);
            assert_eq!(budget.snapshot().global_control_bytes, 0);
        }
    }
    #[test]
    fn mobile_catalog_private_plan_id_is_admitted_before_snapshot_clone() {
        use crate::remote::catalog::{Catalog, Entry, ReadRequest, Source, Summary};
        let (_, _, _, _, budget) = setup();
        let mut plan = crate::agent_history::plan::Plan::default();
        plan.apply(crate::agent_history::plan::Update::Create {
            id: "x".repeat(48 * 1024 * 1024),
            text: "small".into(),
        });
        let catalog = Catalog::default();
        catalog.publish(
            vec![Entry {
                summary: Summary {
                    source: meerkat_protocol::view::SessionSource::Meerkat,
                    source_info: None,
                    provider: crate::runtime::Provider::Claude,
                    session_id: "owned".into(),
                    title: "small".into(),
                    cwd: "/project".into(),
                    updated: std::time::UNIX_EPOCH + std::time::Duration::from_secs(1),
                    kind: "owned".into(),
                    status: "done".into(),
                    capabilities: Default::default(),
                    states: Default::default(),
                },
                source: Source::Owned(Transcript {
                    plan,
                    ..Default::default()
                }),
                alive: false,
            }],
            false,
            None,
        );
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let permit = runtime
            .block_on(budget.acquire_exchange(1024, 16 * 1024 * 1024))
            .unwrap();
        let (result, largest) = watched(|| {
            catalog.read_accounted(
                ReadRequest::Detail {
                    provider: crate::runtime::Provider::Claude,
                    session_id: "owned".into(),
                    before: None,
                    activity: true,
                    since: None,
                    limit: 50,
                },
                super::ReplyAllowance::from_permit(Some(&permit)),
            )
        });
        assert!(
            largest < 128 * 1024,
            "private plan ID cloned before admission: {largest}"
        );
        assert_eq!(result.unwrap_err(), "resource_limit");
    }
    fn image_fixture(
        cached: bool,
        selected_warning: usize,
    ) -> (
        crate::remote::catalog::Catalog,
        crate::remote::catalog::ReadRequest,
    ) {
        use crate::remote::catalog::{Catalog, Entry, ReadRequest, Source, Summary};
        let catalog = Catalog::default();
        let image = meerkat_presentation::images::Image {
            id: "image".into(),
            data: Some(meerkat_presentation::images::ImageData {
                media_type: "image/png",
                bytes: vec![7; 128 * 1024].into(),
                width: 1,
                height: 1,
            }),
        };
        let mut m = (*message("small".into())).clone();
        m.images.push(image);
        let entry = |id: &str, source| Entry {
            summary: Summary {
                source: meerkat_protocol::view::SessionSource::Meerkat,
                source_info: None,
                provider: crate::runtime::Provider::Claude,
                session_id: id.into(),
                title: "small".into(),
                cwd: "/project".into(),
                updated: std::time::UNIX_EPOCH + std::time::Duration::from_secs(1),
                kind: "owned".into(),
                status: "done".into(),
                capabilities: Default::default(),
                states: Default::default(),
            },
            source,
            alive: false,
        };
        let request = || ReadRequest::Image {
            provider: crate::runtime::Provider::Claude,
            session_id: "selected".into(),
            index: 0,
            image_id: "image".into(),
            variant: crate::remote::images::Variant::Original,
            offset: 0,
        };
        if cached {
            catalog.publish(
                vec![entry(
                    "selected",
                    Source::Owned(Transcript {
                        messages: vec![Arc::new(m.clone())],
                        ..Default::default()
                    }),
                )],
                false,
                None,
            );
            catalog.read(request()).unwrap();
        }
        let mut unrelated_plan = crate::agent_history::plan::Plan::default();
        unrelated_plan.apply(crate::agent_history::plan::Update::Create {
            id: "p".repeat(8 * 1024 * 1024),
            text: "small".into(),
        });
        catalog.publish(
            vec![
                entry(
                    "selected",
                    Source::Owned(Transcript {
                        messages: vec![Arc::new(m)],
                        warning: Some("s".repeat(selected_warning)),
                        ..Default::default()
                    }),
                ),
                entry(
                    "unrelated",
                    Source::Owned(Transcript {
                        warning: Some("w".repeat(8 * 1024 * 1024)),
                        plan: unrelated_plan,
                        ..Default::default()
                    }),
                ),
            ],
            false,
            None,
        );
        (catalog, request())
    }
    #[test]
    fn mobile_cached_image_ignores_unrelated_and_selected_large_sources_without_cloning() {
        let (_, _, _, _, budget) = setup();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (catalog, request) = image_fixture(true, 8 * 1024 * 1024);
        let permit = runtime
            .block_on(budget.acquire_exchange(1024, 16 * 1024 * 1024))
            .unwrap();
        let (result, largest) = watched(|| {
            catalog.read_accounted(
                request.clone(),
                super::ReplyAllowance::from_permit(Some(&permit)),
            )
        });
        assert!(
            result.is_ok(),
            "unrelated cached-image source refused: {result:?}"
        );
        let Some(meerkat_protocol::v1::catalog_reply::Kind::Image(image)) =
            result.as_ref().unwrap().kind.as_ref()
        else {
            panic!("image")
        };
        assert_eq!(image.data.capacity(), 128 * 1024);
        eprintln!(
            "cached peer image: largest_allocation={largest}, chunk_capacity={}",
            image.data.capacity()
        );
        assert!(
            largest <= 128 * 1024,
            "cached image cloned unrelated source: {largest}"
        );
        let (legacy, largest) = watched(|| catalog.read(request.clone()));
        assert!(legacy.is_ok());
        eprintln!("cached legacy image: largest_allocation={largest}");
        assert!(
            largest <= 128 * 1024,
            "legacy cache hit cloned unrelated source: {largest}"
        );
        let small = runtime
            .block_on(budget.acquire_exchange(1, 256 * 1024))
            .unwrap();
        let (limited, largest) = watched(|| {
            catalog.read_accounted(request, super::ReplyAllowance::from_permit(Some(&small)))
        });
        assert_eq!(limited.unwrap_err(), "resource_limit");
        assert!(
            largest < 128 * 1024,
            "outgoing chunk was copied before its own admission: {largest}"
        );
    }
    #[test]
    fn mobile_image_cache_miss_clones_only_selected_source_and_admits_chunk_separately() {
        let (_, _, _, _, budget) = setup();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (catalog, request) = image_fixture(false, 512 * 1024);
        let permit = runtime
            .block_on(budget.acquire_exchange(1024, 16 * 1024 * 1024))
            .unwrap();
        let (result, largest) = watched(|| {
            catalog.read_accounted(request, super::ReplyAllowance::from_permit(Some(&permit)))
        });
        let result =
            result.unwrap_or_else(|code| panic!("unrelated image miss source refused: {code}"));
        eprintln!("image miss: selected_source_copy=524288, largest_allocation={largest}");
        assert_eq!(
            largest,
            512 * 1024,
            "only the selected warning should be cloned"
        );
        let Some(meerkat_protocol::v1::catalog_reply::Kind::Image(image)) = result.kind else {
            panic!("image")
        };
        assert_eq!(image.data.len(), 128 * 1024);
        let (catalog, request) = image_fixture(false, 8 * 1024 * 1024);
        let (limited, largest) = watched(|| {
            catalog.read_accounted(request, super::ReplyAllowance::from_permit(Some(&permit)))
        });
        assert_eq!(limited.unwrap_err(), "resource_limit");
        assert!(
            largest < 128 * 1024,
            "selected source was cloned before admission: {largest}"
        );
    }
}
