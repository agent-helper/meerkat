use super::worktrees::Parked;
use super::*;
use crate::agent_chat::{
    ChatError, Pause, PlanAnswer, Prompt, QUEUE_LIMIT, Queued,
    permission::{PermissionError, Preset},
};
use crate::remote::control::permission_pb;
use crate::remote::protocol::MAX_CONTENT_BYTES;
use crate::{
    domain::ModelOption,
    remote::{
        control::{Change, Reply, Request},
        delta::Since,
    },
    runtime::Provider,
};
use meerkat_protocol::v1 as pb;
use meerkat_protocol::view::{PendingQuestion, QuestionAnswer, QuestionOption};
use serde_json::{Value, json};

/// The ways a plan starts as `respond` operations name them, each under its preset.
pub(crate) const PLAN_STARTS: [(&str, Preset); 3] = [
    ("start_auto", Preset::Auto),
    ("start_accept_edits", Preset::AcceptEdits),
    ("start", Preset::Manual),
];

/// Where a read of a pending request's full text starts, under which review (none for the
/// first page), and the most of it one page holds, in JSON-escaped bytes.
pub(crate) struct DetailRead<'a> {
    pub offset: usize,
    pub review_token: Option<&'a str>,
    pub budget: usize,
}

/// The receipts of the changes carried out, under `(device, id)`, each with the SHA-256 of
/// the change's encoding ([`Change::encoded`]) that a retry under the id must repeat: never
/// the change itself, so a question's answers are not kept. The newest
/// [`Receipts::KEPT`] are kept, the oldest going to make room; a retry comes within seconds.
#[derive(Default)]
pub(crate) struct Receipts {
    by_id: std::collections::HashMap<(String, String), ([u8; 32], pb::Receipt)>,
    /// The keys, oldest first.
    order: std::collections::VecDeque<(String, String)>,
}
impl Receipts {
    const KEPT: usize = 2048;
    /// What tells a retry of `change` from another change under its id.
    fn digest(change: &Change) -> [u8; 32] {
        let digest = ring::digest::digest(&ring::digest::SHA256, &change.encoded());
        digest.as_ref().try_into().expect("SHA-256 is 32 bytes")
    }
    fn get(&self, key: &(String, String)) -> Option<&([u8; 32], pb::Receipt)> {
        self.by_id.get(key)
    }
    /// Keeps `receipt` of a change under `key`, which has none, letting the oldest go when
    /// full.
    fn insert(&mut self, key: (String, String), digest: [u8; 32], receipt: pb::Receipt) {
        if self.order.len() >= Self::KEPT
            && let Some(oldest) = self.order.pop_front()
        {
            self.by_id.remove(&oldest);
        }
        self.order.push_back(key.clone());
        self.by_id.insert(key, (digest, receipt));
    }
    /// The byte payload a deduplicated control receipt would copy, without cloning it.
    pub(crate) fn projected_bytes(&self, scope: &str, id: &str) -> usize {
        self.by_id
            .get(&(scope.to_owned(), id.to_owned()))
            .map_or(0, |(_, receipt)| prost::Message::encoded_len(receipt))
    }
    #[cfg(test)]
    pub(crate) fn values(&self) -> impl Iterator<Item = &([u8; 32], pb::Receipt)> {
        self.by_id.values()
    }
}

/// The receipt of a message the phone sent: what became of it. Waiting in the queue, the
/// message itself is the conversation's (`Conversation::queue`). Private to the Host.
pub struct RemoteInput {
    pub index: usize,
    pub id: String,
    pub text: String,
    /// What the phone attached, as it names them; their bytes went with the message.
    pub photos: Vec<crate::remote::attachments::Photo>,
    pub status: &'static str,
    pub error: Option<Failure>,
}

impl RemoteInput {
    /// Phone message `id` to conversation `index`, now `status`.
    fn new(
        index: usize,
        id: &str,
        text: &str,
        photos: Vec<crate::remote::attachments::Photo>,
        status: &'static str,
    ) -> Self {
        let photos = photos
            .into_iter()
            .map(|photo| crate::remote::attachments::Photo {
                content: Default::default(),
                ..photo
            })
            .collect();
        Self {
            index,
            id: id.to_owned(),
            text: text.to_owned(),
            photos,
            status,
            error: None,
        }
    }
}

/// The images of a message the phone sent, each under the id its bytes give, as the saved
/// session's copy will have.
fn photo_images(
    photos: &[crate::remote::attachments::Photo],
) -> Vec<meerkat_presentation::images::Image> {
    photos
        .iter()
        .map(|photo| meerkat_presentation::images::Image::from_bytes(photo.content.clone()))
        .collect()
}

/// Why a phone input or a turn failed, as the phone reads it: a stable code, and the
/// Agent's or Codex's own words when they said anything.
#[derive(Debug)]
pub struct Failure {
    code: &'static str,
    message: Option<String>,
}

impl Failure {
    fn code(code: &'static str) -> Self {
        Self {
            code,
            message: None,
        }
    }
    /// `{code, message}`, the message within `budget` bytes (empty when there is none).
    fn pb(&self, budget: usize) -> pb::Failure {
        failure_pb(self.code, self.message.as_deref(), budget)
    }
}

impl From<&crate::agent_chat::ChatError> for Failure {
    fn from(error: &crate::agent_chat::ChatError) -> Self {
        Self {
            code: error.code(),
            message: error.message().map(str::to_owned),
        }
    }
}

pub(crate) struct ApprovalReview {
    device: String,
    pending_id: String,
    payload: String,
    next_offset: usize,
    created: std::time::Instant,
}

impl HostCore {
    /// The answer to phone `device`'s control `request`. A request refused as such (a read
    /// that can't be answered, a stale epoch) is `Reply.error`; see [`Self::control_request`]
    /// for changes.
    pub(crate) fn control(&mut self, device: &str, request: Request) -> Reply {
        use pb::control_reply::Kind;
        let read = match request {
            Request::Options {} => return Kind::Options(self.control_options()).into(),
            Request::AccountUsage { refresh } => {
                return Kind::AccountUsage(self.control_account_usage(refresh)).into();
            }
            Request::Attachment { epoch, request } => {
                if epoch != self.remote_control_epoch {
                    return Reply::Refused("host_restarted".into());
                }
                self.remote_attachments
                    .request(device, &request)
                    .map(Kind::Attachment)
            }
            Request::Conversation {
                provider,
                session_id,
                since,
            } => self
                .control_conversation(&provider, &session_id, since.as_ref())
                .map(Kind::Conversation),
            Request::Message {
                provider,
                session_id,
                message_id,
            } => self
                .control_message(&provider, &session_id, &message_id)
                .map(Kind::Message),
            Request::PendingDetail {
                epoch,
                provider,
                session_id,
                pending_id,
                offset,
                review_token,
            } => {
                if epoch != self.remote_control_epoch {
                    return Reply::Refused("host_restarted".into());
                }
                self.control_pending_detail(
                    device,
                    &provider,
                    &session_id,
                    &pending_id,
                    DetailRead {
                        offset,
                        review_token: review_token.as_deref(),
                        budget: 8192,
                    },
                )
                .map(Kind::PendingDetail)
            }
            Request::Change(change) => return self.control_request(device, change),
        };
        match read {
            Ok(kind) => kind.into(),
            Err(code) => Reply::Refused(code.into()),
        }
    }
    /// Each Agent's account usage as the Host last read it, the reads it needs started (see
    /// [`AccountUsages`](crate::account_usage::AccountUsages)); while one runs, when to ask
    /// again for its outcome. The phone watches nothing: it asks while it shows the usage.
    fn control_account_usage(&mut self, refresh: bool) -> pb::AccountUsageResult {
        use crate::{account_usage::UsageState, runtime::Provider};
        let now = std::time::SystemTime::now();
        let mut reading = false;
        let agents = [Provider::Codex, Provider::Claude, Provider::Antigravity]
            .into_iter()
            .map(|provider| {
                self.account_usage.want(provider, refresh, now);
                let (state, usage, error) = self.account_usage.view(provider);
                reading |= state == UsageState::Loading;
                pb::AgentAccountUsage {
                    provider: match provider {
                        Provider::Claude => pb::Provider::Claude,
                        Provider::Antigravity => pb::Provider::Antigravity,
                        Provider::Codex => pb::Provider::Codex,
                    } as i32,
                    state: match state {
                        UsageState::Unknown => pb::AccountUsageState::Unspecified,
                        UsageState::Loading => pb::AccountUsageState::Loading,
                        UsageState::Ready => pb::AccountUsageState::Ready,
                        UsageState::Failed => pb::AccountUsageState::Failed,
                    } as i32,
                    usage: usage.cloned().map(Into::into),
                    error: error.map(|message| {
                        failure_pb("account_usage_unavailable", Some(message), 1024)
                    }),
                }
            })
            .collect();
        pb::AccountUsageResult {
            agents,
            poll_after_ms: if reading { 1_500 } else { 0 },
        }
    }
    /// What the phone may start sessions in and with: projects, Agents and their models,
    /// photo limits, and this run's epoch.
    fn control_options(&mut self) -> pb::OptionsResult {
        let mut projects = Vec::new();
        let mut bytes = 0;
        for (name, id) in self
            .facts()
            .listed_project_choices()
            .into_iter()
            .filter(|(_, cwd)| crate::agent_chat::usable_cwd(cwd))
            .take(100)
        {
            let git = crate::worktrees::project_repo(&id).is_some();
            let row = pb::ComposerProject {
                name: wire_clip(&name, 512),
                id,
                git,
            };
            let size = prost::Message::encoded_len(&row);
            if bytes + size > 40000 {
                break;
            }
            bytes += size;
            projects.push(row);
        }
        let agents = [
            (Provider::Claude, "Claude Code"),
            (Provider::Codex, "Codex"),
            (Provider::Antigravity, "Antigravity"),
        ]
        .into_iter()
        .map(|(provider, name)| {
            // Unset until read; the phone asks again.
            self.agent_chat.want_models(provider);
            pb::Agent {
                provider: provider_pb(provider) as i32,
                name: name.into(),
                models: self.control_model_options(provider),
            }
        })
        .collect();
        pb::OptionsResult {
            control_version: 1,
            approval_detail_version: 1,
            permission_version: 1,
            attachments: Some(crate::remote::attachments::capabilities()),
            poll_after_ms: 1000,
            epoch: self.remote_control_epoch.clone(),
            projects,
            agents,
        }
    }
    /// The models `provider` offers, at most 64; `None` until the Host has read them.
    fn control_model_options(&self, provider: Provider) -> Option<pb::ModelOptions> {
        let options = self.agent_chat.models(provider)?;
        Some(pb::ModelOptions {
            items: options
                .iter()
                .take(64)
                .map(|o| pb::ModelOption {
                    id: o.id.clone(),
                    name: wire_clip(&o.name, 128),
                    description: wire_clip(&o.description, 256),
                    efforts: o.efforts.iter().take(16).cloned().collect(),
                    default: o.default,
                })
                .collect(),
        })
    }
    /// The answer to phone `device`'s `change`: its `Receipt`, the first one again for a retry
    /// of the same id while it is kept (see [`Receipts`]), or a `Failure` when it was read but
    /// not carried out. Refused as a request (`Reply.error`): a stale epoch, an invalid id,
    /// and an id reused for another change.
    pub(crate) fn control_request(&mut self, device: &str, change: Change) -> Reply {
        use pb::control_reply::Kind;
        if change.epoch() != self.remote_control_epoch {
            return Reply::Refused("host_restarted".into());
        }
        let key = (device.to_owned(), change.id().to_owned());
        if key.1.is_empty() || key.1.len() > 128 {
            return Reply::Refused("invalid_input".into());
        }
        let digest = Receipts::digest(&change);
        if let Some((original, receipt)) = self.remote_receipts.get(&key) {
            return if *original == digest {
                Kind::Receipt(receipt.clone()).into()
            } else {
                Reply::Refused("id_conflict".into())
            };
        }
        if !self.admitting() && change.starts_execution() {
            return Kind::Failure(failure_pb("host_draining", None, 0)).into();
        }
        let (index, result) = match self.execute_control(device, &change) {
            Ok(done) => done,
            Err(code) => return Kind::Failure(failure_pb(code, None, 0)).into(),
        };
        self.remote_catalog_revision = self.remote_catalog_revision.wrapping_add(1);
        let mut snapshot = self.control_snapshot(index);
        snapshot.revision = self.remote_catalog_revision;
        // The phone's input, when the change is one: how it asks after it.
        let message_id = matches!(
            change,
            Change::Create { .. }
                | Change::Fork { .. }
                | Change::Send { .. }
                | Change::Enqueue { .. }
        )
        .then(|| format!("{device}:{}", change.id()));
        let queue_id = message_id
            .clone()
            .filter(|_| matches!(change, Change::Enqueue { .. }));
        let receipt = pb::Receipt {
            snapshot: Some(snapshot),
            result: result as i32,
            revision: self.remote_catalog_revision,
            message_id,
            queue_id,
        };
        // Only changes carried out are kept: a failure had no effect, so its id is free.
        self.remote_receipts.insert(key, digest, receipt.clone());
        Kind::Receipt(receipt).into()
    }
    /// Phone message `message_id` of the conversation, wherever it is now: queued, sent,
    /// done, or out of the snapshot's window.
    pub(crate) fn control_message(
        &self,
        provider: &str,
        session_id: &str,
        message_id: &str,
    ) -> Result<pb::MessageResult, &'static str> {
        let index = self.control_index(provider, session_id)?;
        let q = self
            .remote_inputs
            .iter()
            .find(|q| q.index == index && q.id == *message_id)
            .ok_or("message_not_found")?;
        Ok(pb::MessageResult {
            epoch: self.remote_control_epoch.clone(),
            revision: self.remote_catalog_revision,
            message: Some(pb::message_result::Input {
                id: q.id.clone(),
                attachments: q.photos.iter().map(Into::into).collect(),
                status: input_status(q.status) as i32,
                error: q.error.as_ref().map(|e| e.pb(2048)),
            }),
        })
    }
    /// The snapshot of the conversation a phone reads, only what follows what `since` holds
    /// of its messages; a session the Host has not joined, as the catalog lists it.
    fn control_conversation(
        &self,
        provider: &str,
        session_id: &str,
        since: Option<&Since>,
    ) -> Result<pb::Snapshot, &'static str> {
        if since.is_some_and(|since| !since.valid()) {
            return Err("invalid_input");
        }
        match self.control_index(provider, session_id) {
            Ok(index) => Ok(self.control_snapshot_since(index, since)),
            Err(_) => self.external_control_snapshot(provider, session_id),
        }
    }
    /// One page of the full text of pending request `pending_id`, which phone `device` reads
    /// as `read` says.
    pub(crate) fn control_pending_detail(
        &mut self,
        device: &str,
        provider: &str,
        session_id: &str,
        pending_id: &str,
        read: DetailRead<'_>,
    ) -> Result<pb::PendingDetailResult, &'static str> {
        let DetailRead {
            offset,
            review_token,
            budget,
        } = read;
        self.remote_approval_reviews
            .retain(|_, r| r.created.elapsed().as_secs() < 600);
        let index = self.control_index(provider, session_id)?;
        let chat = &self.agent_chat.sessions[index];
        if chat.elsewhere || chat.fork_offer {
            return Err("external_control_unsupported");
        }
        let (id, content) = chat
            .approvals
            .iter()
            .find(|(id, _)| self.pending_key(index, id) == *pending_id)
            .ok_or("stale_pending")?;
        let payload = json!({"content":content,"detail":chat.pending_details.get(id)}).to_string();
        if payload.len() > 262144 {
            return Err("pending_detail_too_large");
        }
        let token = if let Some(token) = review_token {
            let review = self
                .remote_approval_reviews
                .get(token)
                .ok_or("stale_review")?;
            if review.device != device
                || review.pending_id != *pending_id
                || review.payload != payload
            {
                return Err("stale_review");
            }
            token.to_owned()
        } else {
            if offset != 0 {
                return Err("invalid_offset");
            }
            // One active review per device and pending; bounded memory even for abandoned reads.
            self.remote_approval_reviews
                .retain(|_, r| r.device != device || r.pending_id != *pending_id);
            if self.remote_approval_reviews.len() >= 16 {
                return Err("review_capacity");
            }
            let token = crate::remote::protocol::random_token(24);
            self.remote_approval_reviews.insert(
                token.clone(),
                ApprovalReview {
                    device: device.into(),
                    pending_id: pending_id.to_owned(),
                    payload: payload.clone(),
                    next_offset: 0,
                    created: std::time::Instant::now(),
                },
            );
            token
        };
        let review = self.remote_approval_reviews.get_mut(&token).unwrap();
        if offset > review.next_offset
            || offset > payload.len()
            || !payload.is_char_boundary(offset)
        {
            return Err("invalid_offset");
        }
        let chunk = wire_clip(&payload[offset..], budget);
        let next_offset = offset + chunk.len();
        review.next_offset = review.next_offset.max(next_offset);
        let complete = next_offset == payload.len();
        let operations = if complete {
            let (id, content) = self.agent_chat.sessions[index]
                .approvals
                .iter()
                .find(|(id, _)| self.pending_key(index, id) == *pending_id)
                .unwrap();
            operations_pb(&self.pending_operations(index, id, content, true))
        } else {
            Vec::new()
        };
        Ok(pb::PendingDetailResult {
            epoch: self.remote_control_epoch.clone(),
            pending_id: pending_id.to_owned(),
            review_token: token,
            offset: offset as u64,
            next_offset: next_offset as u64,
            total_bytes: payload.len() as u64,
            chunk,
            complete,
            operations,
        })
    }
    /// The conversation a change was made to, and whether it was taken now (`ACCEPTED`) or
    /// waits in its queue (`QUEUED`).
    fn execute_control(
        &mut self,
        device: &str,
        change: &Change,
    ) -> Result<(usize, pb::ReceiptResult), &'static str> {
        match change {
            Change::Create {
                project,
                provider,
                text,
                id,
                permission,
                model,
                effort,
                attachments,
                worktree,
                place,
                ..
            } => {
                use crate::remote::control::CreatePlace;
                if attachments.is_empty() {
                    validate_text(text)?;
                } else if !text_fits(text) {
                    return Err("invalid_input");
                }
                let photos = self.remote_attachments.resolve(device, attachments)?;
                let id = &format!("{device}:{id}");
                if self.remote_inputs.len() >= 256 {
                    return Err("message_capacity");
                }
                let provider = parse_provider(provider)?;
                if provider == Provider::Antigravity && effort.is_some() {
                    return Err("operation_unsupported");
                }
                // A preset of the other Agent's is no choice of this one's.
                if permission.is_some_and(|preset| !Preset::of(provider).contains(&preset)) {
                    return Err("invalid_input");
                }
                let model = match model {
                    Some(option) => Some(self.model_option(provider, option)?),
                    None => None,
                };
                // Taken by the model chosen, else by the Agent's default.
                if let Some(level) = effort {
                    let options = match &model {
                        Some((_, options)) => options.clone(),
                        None => self.model_option_list(provider)?,
                    };
                    let target = match &model {
                        Some((option, _)) => Some(option),
                        None => options.iter().find(|o| o.default),
                    };
                    if !target.is_some_and(|o| o.efforts.contains(level)) {
                        return Err("invalid_input");
                    }
                }
                // A listed project; else what the desktop's dispatcher checked it may start in.
                let listed = match place {
                    CreatePlace::Listed => self
                        .facts()
                        .listed_project_choices()
                        .iter()
                        .any(|(_, id)| id == project),
                    CreatePlace::Source => true,
                    CreatePlace::Projectless => project.is_empty(),
                };
                let projectless = *place == CreatePlace::Projectless;
                if !listed || (!projectless && !crate::agent_chat::usable_cwd(project)) {
                    return Err("project_unavailable");
                }
                if *worktree && (projectless || crate::worktrees::project_repo(project).is_none()) {
                    return Err("not_a_git_repository");
                }
                let index = self.agent_chat.new_session(provider, project.clone()).0;
                // Its folder is named after the message it starts with, as the desktop's is.
                if projectless && !self.make_projectless_folder(ConversationId(index), text) {
                    self.agent_chat.sessions[index].dropped = true;
                    return Err("project_unavailable");
                }
                self.agent_chat.sessions[index].worktree_choice = *worktree;
                // Chosen before its first message: the worker launches with it.
                if let Some(preset) = *permission {
                    let chat = &mut self.agent_chat.sessions[index];
                    chat.set_permission(preset);
                    if let Some(error) = chat.permission_error.as_ref() {
                        chat.dropped = true;
                        return Err(error.code());
                    }
                }
                if let Some((option, options)) = &model {
                    self.agent_chat.sessions[index].set_model(option, options);
                }
                if let Some(level) = effort {
                    let options = self
                        .agent_chat
                        .models(provider)
                        .unwrap_or_default()
                        .to_vec();
                    self.agent_chat.sessions[index].set_effort(level, &options);
                }
                let prompt = Prompt {
                    text: text.clone(),
                    images: photo_images(&photos),
                };
                if let Err(error) = self.send_turn(index, Some(id.clone()), prompt) {
                    self.agent_chat.sessions[index].dropped = true;
                    return Err(error);
                }
                self.remote_inputs
                    .push(RemoteInput::new(index, id, text, photos, "accepted"));
                self.remote_catalog_revision = self.remote_catalog_revision.wrapping_add(1);
                Ok((index, pb::ReceiptResult::Accepted))
            }
            Change::Resume {
                provider,
                session_id,
                ..
            } => {
                let index = self.resume_control(provider, session_id)?;
                Ok((index, pb::ReceiptResult::Accepted))
            }
            Change::Fork {
                provider,
                session_id,
                fork_id,
                text,
                id,
                ..
            } => {
                validate_text(text)?;
                if fork_id.as_deref().is_some_and(|at| !valid_fork_id(at)) {
                    return Err("invalid_input");
                }
                let id = &format!("{device}:{id}");
                if self.remote_inputs.len() >= 256 {
                    return Err("message_capacity");
                }
                let fork = self.fork_control(provider, session_id, fork_id.as_deref())?;
                let prompt = Prompt {
                    text: text.clone(),
                    images: Vec::new(),
                };
                if let Err(error) = self.send_turn(fork, Some(id.clone()), prompt) {
                    self.agent_chat.sessions[fork].dropped = true;
                    return Err(error);
                }
                self.remote_inputs
                    .push(RemoteInput::new(fork, id, text, Vec::new(), "accepted"));
                self.remote_catalog_revision = self.remote_catalog_revision.wrapping_add(1);
                Ok((fork, pb::ReceiptResult::Accepted))
            }
            Change::Send {
                provider,
                session_id,
                text,
                attachments,
                id,
                ..
            } => {
                if attachments.is_empty() {
                    validate_text(text)?;
                } else if !text_fits(text) {
                    return Err("invalid_input");
                }
                let photos = self.remote_attachments.resolve(device, attachments)?;
                let id = &format!("{device}:{id}");
                if self.remote_inputs.len() >= 256 {
                    return Err("message_capacity");
                }
                // A session not joined yet is joined by its message, as `resume` joins it.
                let index = match self.control_index(provider, session_id) {
                    Err("read_only") => self.resume_control(provider, session_id)?,
                    index => index?,
                };
                let prompt = Prompt {
                    text: text.clone(),
                    images: photo_images(&photos),
                };
                // Joined on the shared daemon, it is still connecting: the message waits
                // in its queue, and goes once it is joined.
                if self.agent_chat.sessions[index].remote_connecting() {
                    self.agent_chat.sessions[index]
                        .enqueue(Queued::new(id.clone(), prompt))
                        .map_err(|_| "queue_full")?;
                    self.remote_inputs
                        .push(RemoteInput::new(index, id, text, photos, "queued"));
                    return Ok((index, pb::ReceiptResult::Queued));
                }
                self.send_turn(index, Some(id.clone()), prompt)?;
                self.remote_inputs
                    .push(RemoteInput::new(index, id, text, photos, "accepted"));
                Ok((index, pb::ReceiptResult::Accepted))
            }
            Change::Steer {
                provider,
                session_id,
                queue_id,
                ..
            } => {
                let index = self.control_index(provider, session_id)?;
                if self.agy_external_turn(index) {
                    return Err("external_control_unsupported");
                }
                if self.read_only(index) {
                    return Err("external_control_unsupported");
                }
                let chat = &self.agent_chat.sessions[index];
                if !chat.queue.iter().any(|item| item.id == *queue_id) {
                    return Err("queue_item_not_pending");
                }
                if chat.elsewhere || chat.fork_offer {
                    return Err("external_control_unsupported");
                }
                // Into the turn that runs, else as the next turn; one the worker does not
                // take stays in its place.
                if !self.steer_queued_in(index, queue_id) {
                    return Err("agent_unavailable");
                }
                Ok((index, pb::ReceiptResult::Accepted))
            }
            Change::EditQueued {
                provider,
                session_id,
                queue_id,
                text,
                ..
            } => {
                let index = self.control_index(provider, session_id)?;
                if self.read_only(index) {
                    return Err("external_control_unsupported");
                }
                let chat = &mut self.agent_chat.sessions[index];
                let Some(item) = chat.queue.iter().find(|item| item.id == *queue_id) else {
                    return Err("queue_item_not_pending");
                };
                if item.prompt.images.is_empty() {
                    validate_text(text)?;
                } else if !text_fits(text) {
                    return Err("invalid_input");
                }
                chat.replace_queued_text(queue_id, text.clone());
                Ok((index, pb::ReceiptResult::Accepted))
            }
            Change::Interrupt {
                provider,
                session_id,
                ..
            } => {
                let index = self.control_index(provider, session_id)?;
                if self.agent_chat.sessions[index].elsewhere
                    || self.agent_chat.sessions[index].fork_offer
                {
                    return Err("external_control_unsupported");
                }
                if !self.agent_chat.sessions[index].busy {
                    return Err("not_running");
                }
                if !self.agent_chat.sessions[index].remote_interrupt_available() {
                    return Err("control_unavailable");
                }
                // What is queued waits for the user to resume it.
                if !self.agent_chat.sessions[index].stop() {
                    return Err("control_unavailable");
                }
                self.cancel_unsent(index);
                Ok((index, pb::ReceiptResult::Accepted))
            }
            Change::Enqueue {
                provider,
                session_id,
                text,
                attachments,
                id,
                ..
            } => {
                if attachments.is_empty() {
                    validate_text(text)?;
                } else if !text_fits(text) {
                    return Err("invalid_input");
                }
                let photos = self.remote_attachments.resolve(device, attachments)?;
                let id = &format!("{device}:{id}");
                let index = match self.control_index(provider, session_id) {
                    Err("read_only") if parse_provider(provider)? == Provider::Antigravity => {
                        self.resume_control(provider, session_id)?
                    }
                    result => result?,
                };
                if self.read_only(index) {
                    return Err("external_control_unsupported");
                }
                if self.remote_inputs.len() >= 256 {
                    return Err("message_capacity");
                }
                // One queue with the desktop's: it goes on once this request is applied.
                let prompt = Prompt {
                    text: text.clone(),
                    images: photo_images(&photos),
                };
                let item = Queued::new(id.clone(), prompt);
                self.agent_chat.sessions[index]
                    .enqueue(item)
                    .map_err(|_| "queue_full")?;
                self.remote_inputs
                    .push(RemoteInput::new(index, id, text, photos, "queued"));
                Ok((index, pb::ReceiptResult::Queued))
            }
            Change::CancelQueued {
                provider,
                session_id,
                queue_id,
                ..
            } => {
                let index = self.control_index(provider, session_id)?;
                // The desktop's too: the phone lists them.
                self.agent_chat.sessions[index]
                    .remove_queued(queue_id)
                    .ok_or("queue_item_not_pending")?;
                self.cancel_receipt(index, queue_id);
                Ok((index, pb::ReceiptResult::Accepted))
            }
            Change::ResumeQueue {
                provider,
                session_id,
                ..
            } => {
                let index = self.control_index(provider, session_id)?;
                // It goes on once this request is applied.
                self.agent_chat.sessions[index].resume_queue();
                Ok((index, pb::ReceiptResult::Accepted))
            }
            Change::Respond {
                provider,
                session_id,
                pending_id,
                operation,
                review_token,
                feedback,
                answers,
                ..
            } => {
                let index = self.control_index(provider, session_id)?;
                // Answers go only with `answer`, which takes nothing else.
                if operation == "answer" {
                    if review_token.is_some() || feedback.is_some() {
                        return Err("invalid_input");
                    }
                    self.answer_pending(index, pending_id, answers)?;
                    return Ok((index, pb::ReceiptResult::Accepted));
                }
                if !answers.is_empty() {
                    return Err("invalid_input");
                }
                let chat = &self.agent_chat.sessions[index];
                if chat.elsewhere || chat.fork_offer {
                    return Err("external_control_unsupported");
                }
                let (id, _) = chat
                    .approvals
                    .iter()
                    .find(|(id, _)| self.pending_key(index, id) == *pending_id)
                    .ok_or("stale_pending")?;
                let id = id.clone();
                // A question is answered, never approved or rejected.
                if self.pending_question(index, &id) {
                    return Err("operation_unsupported");
                }
                let detail = chat.pending_details.get(&id);
                let content = chat
                    .approvals
                    .iter()
                    .find(|(p, _)| p == &id)
                    .unwrap()
                    .1
                    .as_str();
                let current_payload = json!({"content":content,"detail":detail}).to_string();
                let reviewed = review_token
                    .as_ref()
                    .and_then(|token| self.remote_approval_reviews.get(token))
                    .is_some_and(|r| {
                        r.created.elapsed().as_secs() < 600
                            && r.device == device
                            && r.pending_id == *pending_id
                            && r.next_offset == r.payload.len()
                            && r.payload == current_payload
                    });
                let plan = chat.plan(&id).is_some();
                // One of the Agent's own decisions, by its place among them, as a desktop
                // offers them; a plan is answered by its own choices.
                let option = match operation.strip_prefix("option:") {
                    Some(at) => Some(
                        at.parse::<usize>()
                            .ok()
                            .filter(|_| !plan)
                            .and_then(|at| {
                                chat.approval_options(&id, crate::language::Locale::English)
                                    .into_iter()
                                    .nth(at)
                            })
                            .map(|option| option.choice)
                            .ok_or("operation_unsupported")?,
                    ),
                    None => None,
                };
                // Starting a plan approves it too.
                let approving = match &option {
                    Some(choice) => choice.approves(),
                    None => operation != "reject",
                };
                if wire_clip(content, 1024) != content && approving && !reviewed {
                    return Err("pending_content_truncated");
                }
                if approving && review_token.is_some() && !reviewed {
                    return Err("stale_review");
                }
                // What to change goes only with keeping on planning.
                if feedback
                    .as_ref()
                    .is_some_and(|f| !plan || approving || f.len() > 16384)
                {
                    return Err("invalid_input");
                }
                if option.is_none()
                    && !self
                        .pending_operations(index, &id, content, reviewed)
                        .contains(&operation.as_str())
                {
                    return Err("operation_unsupported");
                }
                let chat = &mut self.agent_chat.sessions[index];
                let start = PLAN_STARTS.iter().find(|(name, _)| name == operation);
                let answered = match (operation.as_str(), start, option) {
                    (_, _, Some(choice)) => chat.answer_approval_choice(id.clone(), choice),
                    (_, Some(&(_, preset)), None) => {
                        chat.answer_plan(id.clone(), PlanAnswer::Start(preset))
                    }
                    ("reject", _, None) if plan => chat.answer_plan(
                        id.clone(),
                        PlanAnswer::KeepPlanning(feedback.clone().unwrap_or_default()),
                    ),
                    ("approve", _, None) => chat.answer_approval(id.clone(), true),
                    ("reject", _, None) => chat.answer_approval(id.clone(), false),
                    _ => return Err("operation_unsupported"),
                };
                if !answered {
                    return Err("control_unavailable");
                }
                self.note_answered(index);
                self.remote_approval_reviews
                    .retain(|_, r| r.pending_id != *pending_id);
                Ok((index, pb::ReceiptResult::Accepted))
            }
            Change::SetPermission {
                provider,
                session_id,
                option,
                ..
            } => {
                let index = self.control_index(provider, session_id).map_err(|error| {
                    if error == "read_only" {
                        "resume_required"
                    } else {
                        error
                    }
                })?;
                if self.read_only(index) {
                    return Err("external_control_unsupported");
                }
                let chat = &mut self.agent_chat.sessions[index];
                let preset = *option;
                if !Preset::of(chat.provider).contains(&preset) {
                    return Err("invalid_input");
                }
                // Refused before it is set, so the desktop shows no error the phone caused.
                if let Some((_, Some(why))) = chat
                    .permission_options()
                    .into_iter()
                    .find(|(p, _)| *p == preset)
                {
                    return Err(why.code());
                }
                if !chat.set_permission(preset) {
                    return Err("control_unavailable");
                }
                Ok((index, pb::ReceiptResult::Accepted))
            }
            Change::SetModel {
                provider,
                session_id,
                option,
                ..
            } => {
                let index = self.control_index(provider, session_id).map_err(|error| {
                    if error == "read_only" {
                        "resume_required"
                    } else {
                        error
                    }
                })?;
                if self.read_only(index) {
                    return Err("external_control_unsupported");
                }
                let provider = self.agent_chat.sessions[index].provider;
                let (option, options) = self.model_option(provider, option)?;
                self.agent_chat.sessions[index].set_model(&option, &options);
                Ok((index, pb::ReceiptResult::Accepted))
            }
            Change::SetEffort {
                provider,
                session_id,
                option,
                ..
            } => {
                if parse_provider(provider)? == Provider::Antigravity {
                    return Err("operation_unsupported");
                }
                let index = self.control_index(provider, session_id).map_err(|error| {
                    if error == "read_only" {
                        "resume_required"
                    } else {
                        error
                    }
                })?;
                if self.read_only(index) {
                    return Err("external_control_unsupported");
                }
                let provider = self.agent_chat.sessions[index].provider;
                let options = self.model_option_list(provider)?;
                let chat = &mut self.agent_chat.sessions[index];
                if !chat.effort_options(&options).contains(option) {
                    return Err("invalid_input");
                }
                chat.set_effort(option, &options);
                Ok((index, pb::ReceiptResult::Accepted))
            }
        }
    }
    /// The model option `id` of `provider`, with the whole list it is from.
    /// `models_loading` while the list is being read (it is read now unless known).
    fn model_option(
        &mut self,
        provider: Provider,
        id: &str,
    ) -> Result<(ModelOption, Vec<ModelOption>), &'static str> {
        let options = self.model_option_list(provider)?;
        let option = options.iter().find(|o| o.id == id).ok_or("invalid_input")?;
        Ok((option.clone(), options))
    }
    /// The models `provider` offers; `models_loading` while they are being read (they are
    /// read now unless known).
    fn model_option_list(&mut self, provider: Provider) -> Result<Vec<ModelOption>, &'static str> {
        self.agent_chat.want_models(provider);
        Ok(self
            .agent_chat
            .models(provider)
            .ok_or("models_loading")?
            .to_vec())
    }
    /// The worktree conversation `index` runs in or waits for, if any: its state
    /// (`creating`, `ready`, `failed`), branch and folder once there, and why it failed.
    fn control_worktree(&self, index: usize) -> Option<pb::Worktree> {
        use crate::worktrees::{RecordState, WorktreePending};
        let chat = &self.agent_chat.sessions[index];
        let worktree = |state: pb::WorktreeState| pb::Worktree {
            state: state as i32,
            ..Default::default()
        };
        match chat.worktree_pending.as_ref() {
            Some(WorktreePending::Creating) => Some(worktree(pb::WorktreeState::Creating)),
            Some(WorktreePending::Failed(message)) => Some(pb::Worktree {
                error: Some(failure_pb("worktree_failed", Some(message), 1024)),
                ..worktree(pb::WorktreeState::Failed)
            }),
            None => match self.worktrees.find(&chat.session.cwd) {
                Some(record) if record.state != RecordState::Removed => Some(pb::Worktree {
                    branch: Some(wire_clip(&record.branch, 256)),
                    path: Some(wire_clip(&record.path, 4096)),
                    ..worktree(pb::WorktreeState::Ready)
                }),
                _ => None,
            },
        }
    }
    /// Which model conversation `index` runs: the option in effect (none when unknown or
    /// none stands for it), the name to show (the Agent's own id when no option names it),
    /// one chosen and not in effect yet, when a choice takes effect, and why the last one
    /// did not.
    pub(crate) fn control_model(&self, index: usize) -> pb::Model {
        let chat = &self.agent_chat.sessions[index];
        let options = self.agent_chat.models(chat.provider).unwrap_or_default();
        let current = chat.model_current(options);
        let name = current.map(|o| &o.name).or(chat.model.as_ref());
        pb::Model {
            current: current.map(|o| o.id.clone()),
            name: name.map(|n| wire_clip(n, 128)),
            pending: chat.model_choice.clone(),
            applies: applies(chat.model_waits_for_turn()) as i32,
            error: chat
                .model_error
                .as_ref()
                .map(|message| failure_pb("model_refused", Some(message), 1024)),
        }
    }
    /// The reasoning effort conversation `index` runs at, as `control_model` says the model,
    /// with the levels it may be set to: those the model chosen or running takes.
    pub(crate) fn control_effort(&self, index: usize) -> pb::Effort {
        let chat = &self.agent_chat.sessions[index];
        let options = self.agent_chat.models(chat.provider).unwrap_or_default();
        // The desktop's default marker is not an Agent effort level on the wire.
        let pending = chat
            .effort_choice
            .as_deref()
            .filter(|level| !level.is_empty());
        pb::Effort {
            current: chat.effort.clone(),
            pending: pending.map(str::to_owned),
            applies: applies(chat.model_waits_for_turn()) as i32,
            options: chat.effort_options(options).to_vec(),
            error: chat
                .effort_error
                .as_ref()
                .map(|message| failure_pb("effort_refused", Some(message), 1024)),
        }
    }
    /// How conversation `index` decides permission asks, and what the phone may choose:
    /// the preset in effect (unspecified when unknown or none stands for it), one chosen and
    /// not in effect yet, when a choice takes effect, and why the last one did not.
    pub(crate) fn control_permission(&self, index: usize) -> pb::Permission {
        let chat = &self.agent_chat.sessions[index];
        let options = chat
            .permission_options()
            .into_iter()
            .map(|(preset, why)| pb::permission::Option {
                id: permission_pb(preset) as i32,
                available: why.is_none(),
                reason: why.as_ref().map(|why| why.code().to_owned()),
                risk: preset.risky(),
            })
            .collect();
        let error = chat.permission_error.as_ref().map(|error| {
            let message = match error {
                PermissionError::Refused(message) => Some(message.as_str()),
                _ => None,
            };
            failure_pb(error.code(), message, 1024)
        });
        let id =
            |preset: Option<Preset>| preset.map_or(pb::PermissionId::Unspecified, permission_pb);
        let current = chat.permission_current();
        // Show native modes and profiles that have no matching preset.
        let native_mode = match (&chat.permission, current) {
            (
                Some(
                    crate::domain::Permission::Claude(mode)
                    | crate::domain::Permission::Antigravity(mode),
                ),
                None,
            ) if !mode.trim().is_empty() => Some(wire_clip(mode, 256)),
            (Some(crate::domain::Permission::Codex(permission)), None) => permission
                .profile
                .as_deref()
                .or_else(|| permission.sandbox["type"].as_str())
                .map(|mode| wire_clip(mode, 256)),
            _ => None,
        };
        pb::Permission {
            current: id(current) as i32,
            pending: id(chat.permission_choice) as i32,
            applies: applies(chat.permission_waits_for_turn()) as i32,
            options,
            error,
            native_mode,
        }
    }
    pub(crate) fn control_id(&self, index: usize) -> String {
        let chat = &self.agent_chat.sessions[index];
        chat.native_id
            .clone()
            .unwrap_or_else(|| format!("remote:{}:{}", self.remote_control_epoch, chat.session.id))
    }
    pub(crate) fn pending_key(&self, index: usize, id: &crate::domain::ApprovalId) -> String {
        format!(
            "{}:{}:{}:{id:?}",
            self.remote_control_epoch, index, self.agent_chat.sessions[index].context.attempt
        )
    }
    pub(crate) fn owned_capabilities(&self, index: usize) -> pb::Capabilities {
        let chat = &self.agent_chat.sessions[index];
        let writable = !self.read_only(index);
        let agy_external = self.agy_external_turn(index);
        let send_reason = if !writable {
            Some("external_control_unsupported")
        } else if chat.busy || agy_external {
            Some("session_running")
        } else if chat.remote_connecting() || chat.closing() {
            Some("session_connecting")
        } else if !chat.approvals.is_empty() {
            Some("pending_approval")
        } else if self.remote_inputs.len() >= 256 {
            Some("message_capacity")
        } else if !crate::agent_chat::usable_cwd(&chat.session.cwd) {
            Some("project_unavailable")
        } else {
            None
        };
        let enqueue_reason = if !writable {
            Some("external_control_unsupported")
        } else if self.remote_inputs.len() >= 256 {
            Some("message_capacity")
        } else if chat.queue.len() >= QUEUE_LIMIT {
            Some("queue_full")
        } else {
            None
        };
        let interrupt_reason = if !writable {
            Some("external_control_unsupported")
        } else if !chat.busy {
            Some("not_running")
        } else if !chat.remote_interrupt_available() {
            Some("control_unavailable")
        } else {
            None
        };
        let approval_reason = if !writable {
            Some("external_control_unsupported")
        } else if !chat
            .approvals
            .iter()
            .any(|(id, _)| !self.pending_question(index, id))
        {
            Some("no_pending_approval")
        } else {
            None
        };
        let answer_reason = if !writable {
            Some("external_control_unsupported")
        } else if !chat
            .approvals
            .iter()
            .any(|(id, _)| self.pending_question(index, id))
        {
            Some("no_pending_question")
        } else {
            None
        };
        // A Fork takes what is saved, wherever the session runs.
        let fork_reason = if chat.provider == Provider::Antigravity
            || (chat.native_id.is_none() && chat.fork_from().is_none())
        {
            Some("fork_unavailable")
        } else {
            self.fork_reason(chat.provider, &chat.session.cwd)
        };
        // A mode is taken at once, at the next turn, or at the next launch: only a session
        // that takes nothing from the phone refuses it.
        let read_only = (!writable).then_some("external_control_unsupported");
        let effort_reason = read_only
            .or((chat.provider == Provider::Antigravity).then_some("operation_unsupported"));
        let reason = |reason: Option<&str>| reason.map(str::to_owned);
        pb::Capabilities {
            images: writable,
            image_reason: reason(read_only),
            send: send_reason.is_none(),
            resume: false,
            steer: writable && !agy_external,
            enqueue: enqueue_reason.is_none(),
            interrupt: interrupt_reason.is_none(),
            approve: approval_reason.is_none(),
            answer: answer_reason.is_none(),
            fork: fork_reason.is_none(),
            set_permission: writable,
            set_model: writable,
            set_effort: effort_reason.is_none(),
            reasons: Some(pb::Reasons {
                send: reason(send_reason),
                resume: reason(Some("already_managed")),
                steer: reason(read_only.or(agy_external.then_some("external_control_unsupported"))),
                enqueue: reason(enqueue_reason),
                interrupt: reason(interrupt_reason),
                approve: reason(approval_reason),
                answer: reason(answer_reason),
                fork: reason(fork_reason),
                set_permission: reason(read_only),
                set_model: reason(read_only),
                set_effort: reason(effort_reason),
            }),
        }
    }
    /// Why a session in `cwd` cannot be forked from the phone now, if it cannot.
    fn fork_reason(&self, provider: Provider, cwd: &str) -> Option<&'static str> {
        if provider == Provider::Antigravity {
            return Some("fork_unavailable");
        }
        if self.remote_inputs.len() >= 256 {
            Some("message_capacity")
        } else if !crate::agent_chat::usable_cwd(cwd) {
            Some("project_unavailable")
        } else {
            None
        }
    }
    /// What the phone may answer pending request `id` of conversation `index` with: a
    /// question's answers, else the approval's decisions it offers (`reviewed`: its whole
    /// text was read, which approving a long one needs).
    pub(crate) fn pending_operations(
        &self,
        index: usize,
        id: &crate::domain::ApprovalId,
        content: &str,
        reviewed: bool,
    ) -> Vec<&'static str> {
        if self.pending_question(index, id) {
            return vec!["answer"];
        }
        let chat = &self.agent_chat.sessions[index];
        if chat.provider == Provider::Antigravity {
            let can_allow = chat
                .approval_options(id, crate::language::Locale::English)
                .iter()
                .any(|option| {
                    matches!(
                        option.choice,
                        crate::agent_chat::approval::ApprovalChoice::Once(true)
                    )
                });
            return if can_allow && (reviewed || wire_clip(content, 1024) == content) {
                vec!["approve", "reject"]
            } else {
                vec!["reject"]
            };
        }
        let allowed = self.agent_chat.sessions[index]
            .pending_details
            .get(id)
            .and_then(|d| d["input"]["availableDecisions"].as_array());
        let supports = |value: &str| allowed.is_none_or(|a| a.iter().any(|v| v == value));
        let mut operations = Vec::new();
        if (reviewed || wire_clip(content, 1024) == content) && supports("accept") {
            // A plan starts under a mode of its own, the first the one to suggest; plain
            // `approve` (back to the mode before planning) stays for clients that draw no
            // plan.
            let chat = &self.agent_chat.sessions[index];
            if chat.plan(id).is_some() {
                let starts = chat.plan_starts();
                operations.extend(starts.iter().filter_map(|preset| {
                    PLAN_STARTS
                        .iter()
                        .find(|(_, p)| p == preset)
                        .map(|(name, _)| *name)
                }));
            }
            operations.push("approve");
        }
        if supports("decline") || supports("cancel") {
            operations.push("reject");
        }
        operations
    }
    /// Whether pending request `id` of conversation `index` asks the user questions.
    pub(crate) fn pending_question(&self, index: usize, id: &crate::domain::ApprovalId) -> bool {
        self.agent_chat.sessions[index]
            .pending_details
            .get(id)
            .is_some_and(asks_questions)
    }
    /// The questions pending request `id` of conversation `index` asks, in the Agent's
    /// order; none for an approval.
    pub(crate) fn pending_questions(
        &self,
        index: usize,
        id: &crate::domain::ApprovalId,
    ) -> Vec<PendingQuestion> {
        self.agent_chat.sessions[index]
            .pending_details
            .get(id)
            .map(questions)
            .unwrap_or_default()
            .into_iter()
            .map(|(_, question)| question)
            .collect()
    }
    /// Answers the questions of pending request `pending_id` of conversation `index`, as a
    /// desktop's `RespondAnswers` and a phone's `answer` do: one answer for each question,
    /// each within what its question takes. The answers go to the Agent by each question's
    /// key (see [`crate::agent_chat::Answers`]); what the conversation waits for is then
    /// listed again. Nothing is logged or kept of them.
    pub(crate) fn answer_pending(
        &mut self,
        index: usize,
        pending_id: &str,
        answers: &[QuestionAnswer],
    ) -> Result<(), &'static str> {
        let chat = &self.agent_chat.sessions[index];
        if chat.elsewhere || chat.fork_offer {
            return Err("external_control_unsupported");
        }
        let id = chat
            .approvals
            .iter()
            .map(|(id, _)| id)
            .find(|id| self.pending_key(index, id) == pending_id)
            .ok_or("stale_pending")?
            .clone();
        let detail = chat.pending_details.get(&id);
        if !detail.is_some_and(asks_questions) {
            return Err("not_a_question");
        }
        let asked = detail.map(questions).unwrap_or_default();
        let answers = checked_answers(&asked, answers)?;
        if !self.agent_chat.sessions[index].answer_question(id, answers) {
            return Err("control_unavailable");
        }
        self.note_answered(index);
        self.remote_approval_reviews
            .retain(|_, r| r.pending_id != pending_id);
        Ok(())
    }
    /// Whether conversation `index` takes nothing from the phone, as the desktop shows it
    /// read-only: its process yields the session to another, it offers a Fork, or it has
    /// ended while another process runs the session, not on the daemon.
    pub(crate) fn read_only(&self, index: usize) -> bool {
        let chat = &self.agent_chat.sessions[index];
        let elsewhere = |id: &str| {
            !self.on_daemon(chat.provider, id) && self.live.status(chat.provider, id).is_some()
        };
        chat.elsewhere
            || chat.fork_offer
            || (chat.provider != Provider::Antigravity
                && chat.ended()
                && chat.native_id.as_deref().is_some_and(elsewhere))
    }
    pub(crate) fn owned_control_states(&self, index: usize) -> pb::States {
        let chat = &self.agent_chat.sessions[index];
        let daemon = self
            .daemon
            .threads
            .iter()
            .filter(|_| chat.provider == Provider::Codex && self.daemon.connected)
            .find(|t| Some(t.id.as_str()) == chat.native_id.as_deref());
        let (approval, input) = match daemon.map(|t| t.status) {
            Some(codex_app_server::ThreadStatus::Active { approval, input }) => (approval, input),
            _ => (false, false),
        };
        // Continued by another process (a terminal): what runs there, as a session running
        // elsewhere says it, waiting on the user first.
        let elsewhere = chat
            .native_id
            .as_deref()
            .filter(|_| self.facts().continued_elsewhere(index));
        let waiting_there = elsewhere.is_some_and(|id| self.live.waiting(chat.provider, id));
        let running_there = !waiting_there
            && elsewhere.is_some_and(|id| self.live.status(chat.provider, id) == Some(true));
        let running = chat.busy || running_there || self.agy_external_turn(index);
        pb::States {
            running,
            background: !running
                && chat
                    .native_id
                    .as_deref()
                    .is_some_and(|id| self.live.background(chat.provider, id)),
            queued: !chat.queue.is_empty(),
            needs_approval: approval
                || chat
                    .approvals
                    .iter()
                    .any(|(id, _)| !self.pending_question(index, id)),
            needs_input: input
                || waiting_there
                || chat
                    .approvals
                    .iter()
                    .any(|(id, _)| self.pending_question(index, id)),
            read_only: self.read_only(index),
            running_since_ms: chat
                .running_since()
                .or_else(|| elsewhere.and_then(|id| self.live.turn_since(chat.provider, id)))
                .map(host_ms),
            waiting_since_ms: chat
                .waiting_since()
                .or_else(|| elsewhere.and_then(|id| self.live.waiting_since(chat.provider, id)))
                .map(host_ms),
            held_in: chat
                .native_id
                .as_deref()
                .filter(|_| self.read_only(index))
                .map_or(pb::Place::Unspecified, |id| {
                    place_pb(self.live.place(chat.provider, id))
                }) as i32,
        }
    }
    /// What the phone may do with a session the Host has not joined: send to it, which joins
    /// it (as `resume` does), unless something holds it; the rest once it is joined.
    pub(crate) fn external_capabilities(
        &self,
        provider: Provider,
        id: &str,
        cwd: &str,
    ) -> pb::Capabilities {
        let reason = self
            .external_control_reason(provider, id, cwd)
            .map(str::to_owned);
        let joins = reason.is_none();
        let queue =
            joins && provider == Provider::Antigravity && self.live.agy_running.contains(id);
        let fork_reason = self.fork_reason(provider, cwd).map(str::to_owned);
        let join_reason = reason
            .clone()
            .or_else(|| queue.then(|| "session_running".into()));
        let required = || Some("resume_required".to_owned());
        pb::Capabilities {
            images: joins,
            image_reason: reason.clone(),
            send: joins && !queue,
            resume: joins && !queue,
            steer: false,
            enqueue: queue,
            interrupt: false,
            approve: false,
            answer: false,
            fork: fork_reason.is_none(),
            set_permission: false,
            set_model: false,
            set_effort: false,
            reasons: Some(pb::Reasons {
                send: join_reason.clone(),
                resume: join_reason,
                steer: required(),
                enqueue: if queue { None } else { required() },
                interrupt: required(),
                approve: required(),
                answer: required(),
                fork: fork_reason,
                set_permission: required(),
                set_model: required(),
                set_effort: required(),
            }),
        }
    }
    pub(crate) fn external_control_states(
        &self,
        provider: Provider,
        id: &str,
        status: crate::session_list::RowStatus,
    ) -> pb::States {
        use codex_app_server::ThreadStatus;
        let native = self
            .daemon
            .threads
            .iter()
            .filter(|_| provider == Provider::Codex && self.daemon.connected)
            .find(|t| t.id == id);
        let (approval, input) = match native.map(|t| t.status) {
            Some(ThreadStatus::Active { approval, input }) => (approval, input),
            _ => (false, status == crate::session_list::RowStatus::NeedsInput),
        };
        let running = status == crate::session_list::RowStatus::Running
            || native.is_some_and(|t| matches!(t.status, ThreadStatus::Active { .. }));
        pb::States {
            read_only: !(provider == Provider::Antigravity && self.live.agy_running.contains(id)),
            running,
            background: !running && self.live.background(provider, id),
            queued: false,
            needs_approval: approval,
            needs_input: input,
            running_since_ms: self.live.turn_since(provider, id).map(host_ms),
            waiting_since_ms: self.live.waiting_since(provider, id).map(host_ms),
            held_in: place_pb(self.live.place(provider, id)) as i32,
        }
    }
    fn control_saved_session(
        &self,
        provider: Provider,
        id: &str,
        cwd: &str,
    ) -> Option<crate::agent_history::Session> {
        self.continued_session(provider, id, cwd).or_else(|| {
            self.daemon
                .threads
                .iter()
                .filter(|_| provider == Provider::Codex && self.daemon.connected)
                .find(|t| t.id == id)
                .and_then(|t| t.path.clone())
                .map(|path| crate::agent_history::Session {
                    provider,
                    id: id.into(),
                    cwd: cwd.into(),
                    title: String::new(),
                    source: None,
                    source_raw: None,
                    origin: crate::agent_history::Origin::File(path),
                    updated: std::time::SystemTime::now(),
                })
        })
    }
    pub(crate) fn external_agy_permission(
        &self,
        provider: Provider,
        id: &str,
    ) -> Option<pb::Permission> {
        if provider != Provider::Antigravity {
            return None;
        }
        Some(pb::Permission {
            native_mode: Some(self.agent_history.agy_modes.get(id)?.clone()),
            ..Default::default()
        })
    }

    fn external_control_snapshot(
        &self,
        provider: &str,
        id: &str,
    ) -> Result<pb::Snapshot, &'static str> {
        use crate::session_list::RowStatus;
        let p = parse_provider(provider)?;
        let row = self.control_session_row(p, id).ok_or("read_only")?;
        let title = if p == Provider::Codex {
            self.codex_titles.get(id).unwrap_or(&row.title)
        } else {
            &row.title
        };
        Ok(pb::Snapshot {
            epoch: self.remote_control_epoch.clone(),
            revision: self.remote_catalog_revision,
            session: Some(pb::snapshot::Session {
                provider: provider_pb(p) as i32,
                session_id: id.to_owned(),
                title: wire_clip(title, 512),
                cwd: wire_clip(&row.cwd, 4096),
                kind: pb::SessionKind::History as i32,
                status: pb::SessionStatus::ReadOnly as i32,
                updated_ms: host_ms(row.updated),
            }),
            messages_source: pb::MessagesSource::CatalogDetail as i32,
            running: row.status == RowStatus::Running,
            permission: self.external_agy_permission(p, id),
            capabilities: Some(self.external_capabilities(p, id, &row.cwd)),
            states: Some(self.external_control_states(p, id, row.status)),
            pending_unavailable_reason: (row.status == RowStatus::NeedsInput)
                .then(|| "provider_pending_unavailable".to_owned()),
            ..Default::default()
        })
    }
    pub(crate) fn external_control_reason(
        &self,
        provider: Provider,
        id: &str,
        cwd: &str,
    ) -> Option<&'static str> {
        use crate::occupancy::{self, Holder};
        // Gone, or the root: which of the two.
        if let Some(error) = crate::agent_chat::cwd_error(cwd, true) {
            return Some(error.code());
        }
        // Joined where it runs: the daemon's thread.
        if self.on_daemon(provider, id) {
            return None;
        }
        let Ok(root) = self.provider_root(provider) else {
            return Some("provider_unavailable");
        };
        let holder = match provider {
            Provider::Antigravity => return None,
            Provider::Claude => occupancy::claude(&root, id),
            Provider::Codex => occupancy::codex(&root, id),
        };
        if holder != Holder::Free || self.live.status(provider, id).is_some() {
            Some("external_control_unsupported")
        } else {
            None
        }
    }
    fn control_session_row(&self, p: Provider, id: &str) -> Option<crate::session_list::Row> {
        let facts = self.facts();
        crate::session_list::matching_rows(
            facts.sessions,
            facts.chats,
            facts.live,
            facts.daemon,
            facts.marks,
            facts.live_since,
            std::time::SystemTime::now(),
            |provider, session_id| provider == p && session_id == id,
        )
        .pop()
    }
    fn resume_control(&mut self, provider: &str, id: &str) -> Result<usize, &'static str> {
        if let Ok(index) = self.control_index(provider, id) {
            let chat = &self.agent_chat.sessions[index];
            if chat.elsewhere || chat.fork_offer {
                if let Some(reason) = self.external_control_reason(
                    chat.provider,
                    chat.native_id.as_deref().unwrap_or(id),
                    &chat.session.cwd,
                ) {
                    return Err(reason);
                }
                self.agent_chat.sessions[index].elsewhere = false;
                self.agent_chat.sessions[index].fork_offer = false;
            }
            // A thread on the shared daemon it has let go is joined again.
            self.rejoin(index, true);
            return Ok(index);
        }
        let p = parse_provider(provider)?;
        if !crate::agent_chat::valid_native_id(p, id) {
            return Err("invalid_input");
        }
        let row = self.control_session_row(p, id).ok_or("session_not_found")?;
        if let Some(reason) = self.external_control_reason(p, id, &row.cwd) {
            return Err(reason);
        }
        // A thread on the shared daemon: its rollout, titled by its listing or preview.
        let session = self
            .on_daemon(p, id)
            .then(|| self.daemon_session(id))
            .flatten()
            .or_else(|| self.control_saved_session(p, id, &row.cwd))
            .ok_or("history_unavailable")?;
        let index = if self.on_daemon(p, id) {
            self.agent_chat.attach_remote(p, &session).0
        } else {
            let index = self
                .agent_chat
                .open_history(p, &session, crate::agent_history::Transcript::default())
                .0;
            // Read as saved: the phone and the desktop now show the conversation, not the file.
            self.agent_chat.reread(index, session);
            index
        };
        Ok(index)
    }
    /// Opens a Fork of the phone's session `id`, through the message whose `fork_id` is
    /// `at`, else all of it. A session running a turn forks only through a turn that has
    /// ended: what the rest of it saves is not known yet.
    fn fork_control(
        &mut self,
        provider: &str,
        id: &str,
        at: Option<&str>,
    ) -> Result<usize, &'static str> {
        use crate::session_list::RowStatus;
        if parse_provider(provider)? == Provider::Antigravity {
            return Err("fork_unavailable");
        }
        if let Ok(index) = self.control_index(provider, id) {
            let chat = &self.agent_chat.sessions[index];
            if chat.native_id.is_none() && chat.fork_from().is_none() {
                return Err("fork_unavailable");
            }
            if !crate::agent_chat::usable_cwd(&chat.session.cwd) {
                return Err("project_unavailable");
            }
            let running = self.turn_running(index);
            // While a turn runs, a Fork with no place named keeps what has ended.
            let at = match at {
                None if running => Some(
                    chat.transcript
                        .fork_points(false)
                        .last()
                        .map(|(_, at)| at.to_owned())
                        .ok_or("fork_unavailable")?,
                ),
                at => at.map(str::to_owned),
            };
            return match at.as_deref() {
                None => Ok(self.agent_chat.fork(index).0),
                Some(at) => {
                    if !chat.transcript.fork_points(!running).any(|(_, a)| a == at) {
                        return Err("fork_point_unavailable");
                    }
                    self.agent_chat
                        .fork_through(index, at)
                        .map(|fork| fork.0)
                        .ok_or("fork_point_unavailable")
                }
            };
        }
        let p = parse_provider(provider)?;
        if !crate::agent_chat::valid_native_id(p, id) {
            return Err("invalid_input");
        }
        let row = self
            .session_rows(std::time::SystemTime::now())
            .into_iter()
            .find(|r| r.key.0 == p && r.key.1 == id)
            .ok_or("session_not_found")?;
        if !crate::agent_chat::usable_cwd(&row.cwd) {
            return Err("project_unavailable");
        }
        let running = matches!(row.status, RowStatus::Running | RowStatus::NeedsInput);
        let session = self
            .control_saved_session(p, id, &row.cwd)
            .ok_or("history_unavailable")?;
        // Its first send reads the session as saved, and shows it through `at`, which must
        // end a turn by then; while a turn runs, with no place named, through the last turn
        // that has ended.
        Ok(match at {
            None if running => self.agent_chat.fork_session_through_ended(p, &session).0,
            None => {
                let transcript = crate::agent_history::Transcript::default();
                self.agent_chat
                    .fork_session(p, &session, transcript, None)
                    .0
            }
            Some(at) => {
                let at = at.to_owned();
                self.agent_chat
                    .fork_session_through(p, &session, at, !running)
                    .0
            }
        })
    }
    /// Whether conversation `index`'s session runs a turn: meerkat's, or another process's.
    fn agy_external_turn(&self, index: usize) -> bool {
        let chat = &self.agent_chat.sessions[index];
        chat.provider == Provider::Antigravity
            && !chat.busy
            && chat
                .native_id
                .as_ref()
                .is_some_and(|id| self.live.agy_running.contains(id))
    }
    pub(crate) fn turn_running(&self, index: usize) -> bool {
        self.facts().turn_running(index)
    }
    /// Sends `prompt` as conversation `index`'s next turn, when it can take one now. `id`: the
    /// client's input, which the delivery is reported under; `None` for a message no receipt
    /// follows.
    pub(super) fn send_turn(
        &mut self,
        index: usize,
        id: Option<String>,
        prompt: Prompt,
    ) -> Result<(), &'static str> {
        // Taken while the login environment is captured: its worker starts once that is
        // known (see `take_agent_chat_jobs`).
        let chat = &self.agent_chat.sessions[index];
        // Its first message waits for its worktree: nothing goes before it.
        if chat.busy || self.agy_external_turn(index) || chat.worktree_creating() {
            return Err("session_busy");
        }
        if chat.remote_connecting() {
            return Err("session_connecting");
        }
        if !chat.approvals.is_empty() {
            return Err("pending_approval");
        }
        if chat.elsewhere || chat.fork_offer {
            return Err("external_control_unsupported");
        }
        if !crate::agent_chat::usable_cwd(&chat.session.cwd) {
            return Err("project_unavailable");
        }
        // A first message in a new worktree waits for it: it goes once git has made it.
        let parked = Parked { id, prompt };
        let Some(Parked { id, prompt }) = self.begin_worktree(ConversationId(index), parked) else {
            return Ok(());
        };
        let chat = &self.agent_chat.sessions[index];
        let provider = chat.provider;
        // A Fork not sent yet reads its original, as the desktop's does.
        let saved = chat
            .native_id
            .as_deref()
            .or(chat.fork_from())
            .and_then(|id| self.control_saved_session(provider, id, &chat.session.cwd));
        if let Some(id) = chat.native_id.as_ref() {
            // Check occupancy even if the live scanner has not caught up yet. Worker checks again.
            if chat.ended()
                && let Some(reason) = self.external_control_reason(provider, id, &chat.session.cwd)
            {
                return Err(reason);
            }
        }
        let root = self
            .provider_root(provider)
            .map_err(|_| "provider_unavailable")?;
        let runtimes = (
            self.settings.runtime_paths.clone(),
            self.settings.runtime_cache.clone(),
        );
        if !self
            .agent_chat
            .send_remote(index, id, prompt, runtimes, root, saved)
        {
            return Err("send_failed");
        }
        // Sent, a new turn: what the session waited for is past.
        let chat = &self.agent_chat.sessions[index];
        if chat.busy
            && let Some(id) = chat.native_id.clone()
        {
            self.attention.settle(&(chat.provider, id));
        }
        Ok(())
    }
    /// Sends `item`, just taken from conversation `index`'s queue, as its next turn, under its
    /// id when a client's receipt follows it (which then says accepted). Refused, it goes back
    /// first in the queue, which waits for the user, saying why; its receipt says queued
    /// again, with the reason.
    fn dispatch_queued(&mut self, index: usize, item: Queued) -> Result<(), &'static str> {
        let receipt = self
            .remote_inputs
            .iter()
            .position(|q| q.index == index && q.id == item.id);
        let id = receipt.map(|_| item.id.clone());
        match self.send_turn(index, id, item.prompt.clone()) {
            Ok(()) => {
                if let Some(at) = receipt {
                    self.remote_inputs[at].status = "accepted";
                    self.remote_inputs[at].error = None;
                }
                Ok(())
            }
            Err(reason) => {
                let chat = &mut self.agent_chat.sessions[index];
                // The turn before's failure stays the error shown.
                let why = chat
                    .error
                    .take()
                    .unwrap_or_else(|| refusal_error(chat, reason));
                chat.put_back_queued(item, Some(Pause::Failed(why)));
                if let Some(at) = receipt {
                    self.remote_inputs[at].status = "queued";
                    self.remote_inputs[at].error = Some(Failure::code(reason));
                }
                Err(reason)
            }
        }
    }
    /// Phone message `id`, queued in conversation `index`, left the queue without going (the
    /// user deleted it, or took it to edit): its receipt says cancelled.
    pub(crate) fn cancel_receipt(&mut self, index: usize, id: &str) {
        if let Some(input) = self
            .remote_inputs
            .iter_mut()
            .find(|q| q.index == index && q.id == id && q.status == "queued")
        {
            input.status = "cancelled";
        }
    }
    /// Phone message `id` of conversation `index`, accepted and not sent, does not go for
    /// `message`: its receipt says failed, with `code`.
    pub(super) fn fail_receipt(
        &mut self,
        index: usize,
        id: &str,
        code: &'static str,
        message: String,
    ) {
        if let Some(input) = self
            .remote_inputs
            .iter_mut()
            .find(|q| q.index == index && q.id == id && q.status == "accepted")
        {
            input.status = "failed";
            input.error = Some(Failure {
                code,
                message: Some(message),
            });
        }
    }
    /// A stop of conversation `index` came before its send went (the send waited for a read
    /// or for a closing process): the phone's message is cancelled. One the queue sent is
    /// back in the queue instead, and queued again (see [`advance_queues`](Self::advance_queues)).
    pub(crate) fn cancel_unsent(&mut self, index: usize) {
        if self.agent_chat.sessions[index].busy {
            return;
        }
        for input in self
            .remote_inputs
            .iter_mut()
            .filter(|q| q.index == index && q.status == "accepted")
        {
            input.status = "cancelled";
        }
    }
    /// Phone message `id` of conversation `index` was steered into the turn running: on its
    /// way to the Agent, unless it waits first in the queue instead.
    pub(crate) fn steer_receipt(&mut self, index: usize, id: &str) {
        let chat = &self.agent_chat.sessions[index];
        if chat.queue.iter().any(|item| item.id == id) {
            return;
        }
        if let Some(input) = self
            .remote_inputs
            .iter_mut()
            .find(|q| q.index == index && q.id == id && q.status == "queued")
        {
            input.status = "accepted";
            input.error = None;
        }
    }
    pub(crate) fn observe_remote_input(&mut self, input: &Input) {
        use crate::domain::ProviderEvent;
        let event = match input {
            Input::AgentEvent(e) | Input::AgentUpdate(crate::agent_chat::Update::Event(e)) => {
                Some(e)
            }
            _ => None,
        };
        if let Some(event) = event {
            let terminal = match event {
                ProviderEvent::TurnResult {
                    context, payload, ..
                } => Some((
                    context,
                    match crate::agent_chat::TurnEnd::of(payload) {
                        crate::agent_chat::TurnEnd::Failed => "failed",
                        crate::agent_chat::TurnEnd::Interrupted => "interrupted",
                        crate::agent_chat::TurnEnd::Completed => "completed",
                    },
                )),
                ProviderEvent::Failure { context, .. }
                | ProviderEvent::ProcessExited { context, .. } => Some((context, "failed")),
                _ => None,
            };
            if let Some((context, status)) = terminal
                && let Some(index) = self.agent_chat.attempt_of(context)
            {
                // A message steered and not answered yet may still come back to the queue.
                let chat = &self.agent_chat.sessions[index];
                for input in self.remote_inputs.iter_mut().filter(|q| {
                    q.index == index
                        && matches!(q.status, "accepted" | "sent")
                        && !chat.steering(&q.id)
                }) {
                    input.status = status;
                    input.error = (status == "failed").then(|| Failure {
                        code: "provider_execution_failed",
                        message: match event {
                            ProviderEvent::Failure { message, .. } => Some(message.clone()),
                            _ => None,
                        },
                    });
                }
            }
        }
        if let Input::AgentUpdate(crate::agent_chat::Update::RemoteDelivery { context, id, error }) =
            input
            && let Some(index) = self.agent_chat.attempt_of(context)
            && let Some(input) = self
                .remote_inputs
                .iter_mut()
                .find(|q| q.index == index && q.id == *id && q.status == "accepted")
        {
            input.status = if error.is_some() { "failed" } else { "sent" };
            input.error = error.clone().map(|message| Failure {
                code: "send_failed",
                message: Some(message),
            });
        }
        // Steered into the turn, the phone's message is the Agent's.
        if let Input::AgentUpdate(crate::agent_chat::Update::Steered { context, id }) = input
            && let Some(index) = self.agent_chat.attempt_of(context)
            && let Some(input) = self
                .remote_inputs
                .iter_mut()
                .find(|q| q.index == index && q.id == *id && q.status == "accepted")
        {
            input.status = "sent";
        }
    }
    /// Brings what the phone's receipts say up to date, then sends the next queued message
    /// of each conversation that can take one now: no turn runs, no worker closes or
    /// connects, no request waits for an answer, and the login environment is known (see
    /// [`next_queued`](crate::agent_chat::Conversation::next_queued) for what the queue
    /// itself waits for). Run after every command and input.
    pub(crate) fn advance_queues(&mut self) {
        let mut receipts_changed = false;
        // Back in the queue (refused before it went, steered and refused, withdrawn by a
        // stop, or left by a worker that went), the phone's message is queued again.
        for input in &mut self.remote_inputs {
            let chat = &self.agent_chat.sessions[input.index];
            let Some(item) = chat.queue.iter().find(|item| item.id == input.id) else {
                continue;
            };
            if input.status == "queued" {
                continue;
            }
            receipts_changed = true;
            input.status = "queued";
            input.error = match (&item.error, &chat.paused) {
                (Some(message), _) => Some(Failure::from(&ChatError::Agent(message.clone()))),
                (None, Some(Pause::Failed(error))) => Some(Failure::from(error)),
                (None, _) => None,
            };
        }
        for input in &mut self.remote_inputs {
            if input.status == "accepted" || input.status == "sent" {
                let chat = &self.agent_chat.sessions[input.index];
                // A first message waiting for its worktree has not gone yet.
                if !chat.busy && !chat.steering(&input.id) && !chat.worktree_creating() {
                    receipts_changed = true;
                    input.status = if chat.error.is_some() || chat.fork_offer {
                        "failed"
                    } else {
                        "completed"
                    };
                    input.error = if chat.fork_offer {
                        Some(Failure::code("external_control_unsupported"))
                    } else {
                        chat.error.as_ref().map(Failure::from)
                    };
                }
            }
        }
        if receipts_changed {
            self.remote_catalog_revision = self.remote_catalog_revision.wrapping_add(1);
        }
        // While a maintenance lease holds admission closed nothing new starts.
        if self.login_env == LoginEnvStatus::Pending || !self.admitting() {
            return;
        }
        for index in 0..self.agent_chat.sessions.len() {
            if !self.agent_chat.sessions[index].busy {
                self.agent_chat.sessions[index].remote_input = None;
            }
            if self.agy_external_turn(index) {
                continue;
            }
            let chat = &mut self.agent_chat.sessions[index];
            if !chat.busy
                && !chat.closing()
                && !chat.remote_connecting()
                && chat.approvals.is_empty()
                && let Some(item) = chat.take_next_queued()
            {
                // Refused, it waits first in the queue for the user to resume it.
                let _refused = self.dispatch_queued(index, item);
                self.remote_catalog_revision = self.remote_catalog_revision.wrapping_add(1);
            }
            // The turn before ended unseen, and nothing runs after it after all.
            if self.agent_chat.sessions[index].unlisted_end() {
                self.list_turn_end(index);
            }
        }
    }
    pub(crate) fn control_index(&self, provider: &str, id: &str) -> Result<usize, &'static str> {
        let provider = parse_provider(provider)?;
        self.agent_chat
            .sessions
            .iter()
            .position(|chat| {
                chat.provider == provider
                    && !chat.dropped
                    && (format!("remote:{}:{}", self.remote_control_epoch, chat.session.id) == id
                        || chat.native_id.as_deref() == Some(id))
            })
            .ok_or("read_only")
    }
    pub(crate) fn control_snapshot(&self, index: usize) -> pb::Snapshot {
        self.control_snapshot_since(index, None)
    }
    /// Conversation `index`'s queue as the phone lists it: every message waiting to go, in
    /// the order it goes, the desktop's too; then what became of the phone's messages that
    /// left it, the newest first.
    fn control_queue(&self, index: usize) -> Vec<pb::QueueItem> {
        let chat = &self.agent_chat.sessions[index];
        let receipt = |id: &str| {
            self.remote_inputs
                .iter()
                .find(|q| q.index == index && q.id == id)
        };
        let waiting = chat.queue.iter().map(|item| {
            let receipt = receipt(&item.id);
            let error = match &item.error {
                Some(message) => Some(Failure::from(&ChatError::Agent(message.clone())).pb(256)),
                None => receipt.and_then(|q| q.error.as_ref()).map(|e| e.pb(256)),
            };
            let text = wire_clip(&item.prompt.text, 4096);
            let images = if item.prompt.images.is_empty() {
                receipt.map_or(0, |q| q.photos.len())
            } else {
                item.prompt.images.len()
            };
            pb::QueueItem {
                id: item.id.clone(),
                text_truncated: text.len() < item.prompt.text.len(),
                text,
                image_count: images as u32,
                status: pb::InputStatus::Queued as i32,
                error,
            }
        });
        let queued = |id: &str| chat.queue.iter().any(|item| item.id == id);
        let past = self
            .remote_inputs
            .iter()
            .filter(|q| q.index == index && q.status != "queued" && !queued(&q.id))
            .rev()
            .map(|q| {
                let text = wire_clip(&q.text, 256);
                pb::QueueItem {
                    id: q.id.clone(),
                    text_truncated: text.len() < q.text.len(),
                    text,
                    image_count: q.photos.len() as u32,
                    status: input_status(q.status) as i32,
                    error: q.error.as_ref().map(|e| e.pb(256)),
                }
            });
        waiting.chain(past).collect()
    }
    /// The snapshot of conversation `index` a phone reads: its messages tagged, and only
    /// those after what `since` holds of them.
    fn control_snapshot_since(&self, index: usize, since: Option<&Since>) -> pb::Snapshot {
        let mut snapshot = self.control_state(index);
        let start = snapshot.messages_start.unwrap_or_default() as usize;
        let items = std::mem::take(&mut snapshot.messages);
        let (from, sent) = crate::remote::delta::window(start, items, since);
        snapshot.messages_from = Some(from as u64);
        snapshot.messages = sent;
        snapshot
    }
    /// Conversation `index` as the phone reads it, its messages untagged: what changes
    /// whenever the snapshot does.
    pub(crate) fn control_state(&self, index: usize) -> pb::Snapshot {
        let chat = &self.agent_chat.sessions[index];
        let ended = !self.turn_running(index);
        let fork_ids: std::collections::HashMap<_, _> =
            chat.transcript.fork_points(ended).collect();
        let mut messages = Vec::new();
        let mut bytes = 0;
        for (position, message) in chat.transcript.messages.iter().enumerate().rev().take(100) {
            let item = pb::Item {
                index: position as u64,
                kind: Some(pb::item::Kind::Message(crate::remote::catalog::message_pb(
                    message,
                    &chat.transcript,
                    position,
                    fork_ids.get(&position).copied(),
                    ended,
                ))),
                ..Default::default()
            };
            // As sent: tagged.
            let size = crate::remote::catalog::framed_item_len(&item);
            // A reply too large to send alone leaves the window empty: the rest of the
            // snapshot still goes, and a receipt never stands in for an error.
            if bytes + size > MAX_CONTENT_BYTES {
                break;
            }
            bytes += size;
            messages.push(item);
        }
        messages.reverse();
        let start = chat.transcript.messages.len() - messages.len();
        let states = self.owned_control_states(index);
        let alive = self.facts().conversation_alive(index);
        let status = if chat.busy {
            pb::SessionStatus::Running
        } else if !chat.approvals.is_empty() {
            pb::SessionStatus::NeedsInput
        } else {
            pb::SessionStatus::Done
        };
        let mut queue = self.control_queue(index);
        let queue_truncated = queue.len() > 16;
        queue.truncate(16);
        let approval_results = chat
            .approval_outcomes
            .iter()
            .rev()
            .take(8)
            .map(|(id, error)| pb::ApprovalResult {
                pending_id: self.pending_key(index, id),
                status: if error.is_some() {
                    pb::ApprovalStatus::Failed
                } else {
                    pb::ApprovalStatus::Resolved
                } as i32,
                error: error.as_ref().map(|e| wire_clip(e, 256)),
            })
            .collect();
        let pending = chat
            .approvals
            .iter()
            .take(4)
            .map(|(id, content)| {
                let detail = chat.pending_details.get(id);
                let question = self.pending_question(index, id);
                let shown = wire_clip(content, 1024);
                // A plan stays an approval, which clients that draw no plan can still answer.
                pb::Pending {
                    id: self.pending_key(index, id),
                    kind: if question {
                        pb::PendingKind::Question
                    } else {
                        pb::PendingKind::Approval
                    } as i32,
                    plan: chat.plan(id).is_some(),
                    truncated: shown != *content,
                    content: shown,
                    detail: detail.map(|d| listed_detail(d).to_string()),
                    operations: operations_pb(&self.pending_operations(index, id, content, false)),
                    reason: None,
                    questions: self
                        .pending_questions(index, id)
                        .into_iter()
                        .map(Into::into)
                        .collect(),
                }
            })
            .collect();
        let writable = !self.read_only(index);
        let pending_unavailable_reason = (chat.approvals.is_empty()
            && (states.needs_input || states.needs_approval))
            .then(|| "provider_pending_unavailable".to_owned());
        // Dated as its session-list row: the listing may know of turns a terminal added since.
        let native_id = chat.native_id.as_deref().unwrap_or(&chat.session.id);
        let updated = self
            .agent_history
            .sessions
            .iter()
            .find(|saved| saved.provider == chat.provider && saved.id == native_id)
            .map_or(chat.session.updated, |saved| {
                saved.updated.max(chat.session.updated)
            });
        pb::Snapshot {
            epoch: self.remote_control_epoch.clone(),
            revision: self.remote_catalog_revision,
            session: Some(pb::snapshot::Session {
                provider: provider_pb(chat.provider) as i32,
                session_id: self.control_id(index),
                title: wire_clip(&chat.session.title, 512),
                cwd: wire_clip(&chat.session.cwd, 4096),
                kind: pb::SessionKind::Owned as i32,
                status: status as i32,
                updated_ms: host_ms(updated),
            }),
            messages,
            messages_start: Some(start as u64),
            messages_from: None,
            subagents: Some(crate::agent_history::subagents::snapshot(
                &chat.transcript.activity,
                alive,
            )),
            plan: crate::agent_history::plan::wire(
                &chat.transcript,
                self.turn_running(index),
                alive,
            ),
            messages_source: pb::MessagesSource::Snapshot as i32,
            truncated: start > 0,
            running: chat.busy,
            notice: (!chat.approvals.is_empty()).then(|| "有待处理请求，请查看 pending".to_owned()),
            execution_error: chat.error.as_ref().map(|e| Failure::from(e).pb(2048)),
            capabilities: Some(self.owned_capabilities(index)),
            states: Some(states),
            permission: writable.then(|| self.control_permission(index)),
            model: writable.then(|| self.control_model(index)),
            effort: writable.then(|| self.control_effort(index)),
            worktree: writable.then(|| self.control_worktree(index)).flatten(),
            queue,
            queue_truncated,
            queue_paused: chat.paused.is_some(),
            queue_pause: match &chat.paused {
                None => None,
                Some(Pause::Stopped) => Some(failure_pb("stopped", None, 0)),
                Some(Pause::Failed(error)) => Some(Failure::from(error).pb(256)),
            },
            pending,
            approval_results,
            pending_unavailable_reason,
        }
    }
}
fn provider_pb(provider: Provider) -> pb::Provider {
    match provider {
        Provider::Claude => pb::Provider::Claude,
        Provider::Antigravity => pb::Provider::Antigravity,
        Provider::Codex => pb::Provider::Codex,
    }
}
fn place_pb(place: crate::live::Place) -> pb::Place {
    match place {
        crate::live::Place::Unknown => pb::Place::Unspecified,
        crate::live::Place::ClaudeDesktop => pb::Place::ClaudeDesktop,
        crate::live::Place::Terminal => pb::Place::Terminal,
    }
}
/// A failure with `code` and `message`, clipped to `budget` bytes; none is empty.
fn failure_pb(code: &str, message: Option<&str>, budget: usize) -> pb::Failure {
    pb::Failure {
        code: code.to_owned(),
        message: message.map(|m| wire_clip(m, budget)).unwrap_or_default(),
    }
}
/// A phone input's status as the snapshot carries it.
fn input_status(status: &str) -> pb::InputStatus {
    match status {
        "queued" => pb::InputStatus::Queued,
        "accepted" => pb::InputStatus::Accepted,
        "sent" => pb::InputStatus::Sent,
        "completed" => pb::InputStatus::Completed,
        "interrupted" => pb::InputStatus::Interrupted,
        "failed" => pb::InputStatus::Failed,
        "cancelled" => pb::InputStatus::Cancelled,
        _ => pb::InputStatus::Unspecified,
    }
}
/// When a choice made now takes effect: at once, or with the next message.
fn applies(next_turn: bool) -> pb::Applies {
    if next_turn {
        pb::Applies::NextTurn
    } else {
        pb::Applies::Now
    }
}
/// `operations`, as `respond` names them, as the snapshot lists them.
fn operations_pb(operations: &[&str]) -> Vec<i32> {
    operations
        .iter()
        .map(|operation| match *operation {
            "approve" => pb::Operation::Approve,
            "reject" => pb::Operation::Reject,
            "start_auto" => pb::Operation::StartAuto,
            "start_accept_edits" => pb::Operation::StartAcceptEdits,
            "start" => pb::Operation::Start,
            "answer" => pb::Operation::Answer,
            _ => pb::Operation::Unspecified,
        } as i32)
        .collect()
}
/// Whether pending request `detail` (`{"tool","input","request"}`) asks the user questions.
fn asks_questions(detail: &Value) -> bool {
    crate::agent_chat::approval::asks_questions(detail["tool"].as_str().unwrap_or_default())
}

/// The questions pending request `detail` asks, in the Agent's order, each with the key its
/// answer goes back under: Claude's `AskUserQuestion` by its text, Codex's
/// `item/tool/requestUserInput` by its id. Claude takes words of the user's own for any
/// question and never masks one; Codex asks for one answer each, takes the user's own words
/// where it says so (`isOther`) or lists no option, and masks a secret one. Texts are
/// clipped as the wire carries them; an answer names an option by its label as shown.
fn questions(detail: &Value) -> Vec<(String, PendingQuestion)> {
    let codex = detail["tool"] == "item/tool/requestUserInput";
    let asked = if codex {
        &detail["request"]["questions"]
    } else {
        &detail["input"]["questions"]
    };
    let text = |value: &Value, budget| wire_clip(value.as_str().unwrap_or_default(), budget);
    let asked = asked.as_array().map(Vec::as_slice).unwrap_or(&[]);
    asked
        .iter()
        .map(|q| {
            let options: Vec<_> = q["options"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[])
                .iter()
                .map(|o| QuestionOption {
                    label: text(&o["label"], 1024),
                    description: text(&o["description"], 2048),
                })
                .collect();
            let (key, multi_select, other, secret) = if codex {
                let other = q["isOther"] == true || options.is_empty();
                (&q["id"], false, other, q["isSecret"] == true)
            } else {
                (&q["question"], q["multiSelect"] == true, true, false)
            };
            let question = PendingQuestion {
                header: text(&q["header"], 256),
                question: text(&q["question"], 4096),
                options,
                multi_select,
                other,
                secret,
            };
            (key.as_str().unwrap_or_default().to_owned(), question)
        })
        .collect()
}

/// `answers`, checked against the questions `asked`, as the Agent takes them: in the order
/// it asked, each by its question's key. `invalid_input` unless each question has exactly
/// one answer (by index, none twice, none past the last), of non-blank texts of at most
/// 16384 bytes each, one alone unless several may be picked, each an option's label unless
/// the question takes words of the user's own.
fn checked_answers(
    asked: &[(String, PendingQuestion)],
    answers: &[QuestionAnswer],
) -> Result<crate::agent_chat::Answers, &'static str> {
    const LONGEST: usize = 16384;
    if answers.is_empty() {
        return Err("invalid_input");
    }
    let mut by_question: Vec<Option<&[String]>> = vec![None; asked.len()];
    for answer in answers {
        let slot = by_question
            .get_mut(answer.index as usize)
            .filter(|slot| slot.is_none())
            .ok_or("invalid_input")?;
        *slot = Some(&answer.answers);
    }
    asked
        .iter()
        .zip(by_question)
        .map(|((key, question), texts)| {
            let texts = texts.filter(|t| !t.is_empty()).ok_or("invalid_input")?;
            if texts.len() > 1 && !question.multi_select {
                return Err("invalid_input");
            }
            for text in texts {
                let listed = question.options.iter().any(|o| o.label == *text);
                if text.trim().is_empty() || text.len() > LONGEST || !(listed || question.other) {
                    return Err("invalid_input");
                }
            }
            Ok((key.clone(), texts.to_vec()))
        })
        .collect()
}

pub(crate) fn parse_provider(value: &str) -> Result<Provider, &'static str> {
    match value {
        "claude" => Ok(Provider::Claude),
        "antigravity" => Ok(Provider::Antigravity),
        "codex" => Ok(Provider::Codex),
        _ => Err("invalid_input"),
    }
}
fn validate_text(text: &str) -> Result<(), &'static str> {
    if text.trim().is_empty() || !text_fits(text) {
        Err("invalid_input")
    } else {
        Ok(())
    }
}
/// A `fork_id` as messages carry it: a native id, never a flag or a control character.
fn valid_fork_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 256 && !id.starts_with('-') && !id.chars().any(char::is_control)
}
fn text_fits(text: &str) -> bool {
    text.len() <= MAX_CONTENT_BYTES
        && serde_json::to_string(text).is_ok_and(|wire| wire.len() <= MAX_CONTENT_BYTES)
}
pub(crate) fn wire_clip(text: &str, budget: usize) -> String {
    let mut bytes = 0;
    text.chars()
        .take_while(|c| {
            bytes += match c {
                '\"' | '\\' | '\n' | '\r' | '\t' => 2,
                '\u{0000}'..='\u{001f}' => 6,
                _ => c.len_utf8(),
            };
            bytes <= budget
        })
        .collect()
}

/// A pending request's detail as the list carries it: all of it within 1500 bytes; else its
/// tool and input, without `request`, which repeats the input; else the tool and what a card
/// shows of the input (what it runs or touches, where and why), each clipped and then ending
/// in `…`. `pending_detail` still reads it all.
pub(crate) fn listed_detail(detail: &Value) -> Value {
    const BUDGET: usize = 1500;
    if detail.to_string().len() <= BUDGET {
        return detail.clone();
    }
    let brief = json!({"tool":detail["tool"],"input":detail["input"]});
    if brief.to_string().len() <= BUDGET {
        return brief;
    }
    let input = &detail["input"];
    let text = |field: &str| input[field].as_str().filter(|text| !text.is_empty());
    let subject = [
        "command",
        "file_path",
        "notebook_path",
        "grantRoot",
        "url",
        "query",
        "path",
        "pattern",
    ]
    .into_iter()
    .find(|field| text(field).is_some());
    let mut shown = serde_json::Map::new();
    let fields = subject.map(|field| (field, 640)).into_iter();
    for (field, budget) in fields.chain([("cwd", 160), ("reason", 200), ("description", 200)]) {
        if let Some(text) = text(field) {
            let clipped = wire_clip(text, budget);
            let clipped = if clipped.len() < text.len() {
                clipped + "…"
            } else {
                clipped
            };
            shown.insert(field.into(), json!(clipped));
        }
    }
    json!({"tool":detail["tool"],"input":shown})
}

/// Why `send_turn` said `reason` when the send itself gave no error: the folder's own
/// problem for an unavailable project, else that it was not tried.
pub(super) fn refusal_error(chat: &crate::agent_chat::Conversation, reason: &str) -> ChatError {
    match reason {
        "project_unavailable" => crate::agent_chat::cwd_error(&chat.session.cwd, chat.started)
            .unwrap_or(ChatError::Unavailable),
        _ => ChatError::Unavailable,
    }
}
/// `t` in unix milliseconds, as the snapshot's states carry times; 0 before the epoch.
fn host_ms(t: std::time::SystemTime) -> i64 {
    i64::try_from(unix_ms(t)).unwrap_or(i64::MAX)
}
/// `t` in unix milliseconds; 0 before the epoch.
pub(super) fn unix_ms(t: std::time::SystemTime) -> u64 {
    t.duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// What clients are told of `error`, as phones are.
pub(crate) fn chat_failure(error: &ChatError) -> pb::Failure {
    Failure::from(error).pb(4096)
}
