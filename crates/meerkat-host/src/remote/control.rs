//! Authenticated phone commands executed by the application's State/Action owner.
use crate::agent_chat::permission::Preset;
use meerkat_protocol::v1 as pb;
use meerkat_protocol::view::QuestionAnswer;
use std::sync::Arc;
use tokio::sync::oneshot;

/// A phone's control request: a read, or a change ([`Change`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Options {},
    /// Each Agent's account usage; `refresh` reads it again unless a read runs.
    AccountUsage {
        refresh: bool,
    },
    Attachment {
        epoch: String,
        request: super::attachments::Request,
    },
    PendingDetail {
        epoch: String,
        provider: String,
        session_id: String,
        pending_id: String,
        offset: usize,
        review_token: Option<String>,
    },
    Message {
        provider: String,
        session_id: String,
        message_id: String,
    },
    Conversation {
        provider: String,
        session_id: String,
        /// The messages the phone holds; the reply then sends only what follows them.
        since: Option<super::delta::Since>,
    },
    Change(Change),
}

/// Where a new conversation starts: a listed project, as phones and desktops start, or what
/// only a desktop is offered, as its new-conversation button does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(
    any(test, feature = "test-support"),
    derive(serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum CreatePlace {
    /// `project` is a listed project's folder.
    #[default]
    Listed,
    /// A folder of its own for a conversation without a project, made under the documents
    /// folder and named after its first message; `project` is empty.
    Projectless,
    /// `project` is the folder of the session the draft was started from, which the Host
    /// checked is that session's, there, and its user's.
    Source,
}

/// A change a phone asks for, under its idempotency `id` and the Host run's `epoch`.
/// Answered with a `Receipt`, or a `Failure` when it was read but not carried out.
///
/// Tests (and `test-support`) also read it from JSON written as `control.json` wrote it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(
    any(test, feature = "test-support"),
    derive(serde::Deserialize),
    serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)
)]
pub enum Change {
    Create {
        id: String,
        epoch: String,
        project: String,
        provider: String,
        text: String,
        /// The approval mode to start in, one of the provider's presets; left out, the
        /// Agent's own settings decide.
        #[cfg_attr(
            any(test, feature = "test-support"),
            serde(default, deserialize_with = "test_json::some_preset")
        )]
        permission: Option<Preset>,
        /// The model to start on, an `options.agents[].models[].id`; left out, the Agent's
        /// own settings decide.
        #[cfg_attr(any(test, feature = "test-support"), serde(default))]
        model: Option<String>,
        /// The reasoning effort to start at, one the model (`model`, else the Agent's
        /// default) takes; left out, the Agent's own settings decide.
        #[cfg_attr(any(test, feature = "test-support"), serde(default))]
        effort: Option<String>,
        /// Photos the first message carries, as `send` takes them.
        #[cfg_attr(any(test, feature = "test-support"), serde(default))]
        attachments: Vec<String>,
        /// Run the conversation in a new git worktree of the project; the project must be in
        /// a git repository (`options.projects[].git`).
        #[cfg_attr(any(test, feature = "test-support"), serde(default))]
        worktree: bool,
        /// What `project` is: a listed project's folder (all a phone can name), or what a
        /// desktop may start in besides. Never on the phone's wire.
        #[cfg_attr(any(test, feature = "test-support"), serde(default))]
        place: CreatePlace,
    },
    Send {
        id: String,
        epoch: String,
        provider: String,
        session_id: String,
        text: String,
        #[cfg_attr(any(test, feature = "test-support"), serde(default))]
        attachments: Vec<String>,
    },
    Resume {
        id: String,
        epoch: String,
        provider: String,
        session_id: String,
    },
    /// A new session branched off `session_id`, which `text` starts: through the message
    /// whose `fork_id` this is, else all of it.
    Fork {
        id: String,
        epoch: String,
        provider: String,
        session_id: String,
        #[cfg_attr(any(test, feature = "test-support"), serde(default))]
        fork_id: Option<String>,
        text: String,
    },
    Interrupt {
        id: String,
        epoch: String,
        provider: String,
        session_id: String,
    },
    Enqueue {
        id: String,
        epoch: String,
        provider: String,
        session_id: String,
        text: String,
        #[cfg_attr(any(test, feature = "test-support"), serde(default))]
        attachments: Vec<String>,
    },
    CancelQueued {
        id: String,
        epoch: String,
        provider: String,
        session_id: String,
        queue_id: String,
    },
    ResumeQueue {
        id: String,
        epoch: String,
        provider: String,
        session_id: String,
    },
    Steer {
        id: String,
        epoch: String,
        provider: String,
        session_id: String,
        queue_id: String,
    },
    EditQueued {
        id: String,
        epoch: String,
        provider: String,
        session_id: String,
        queue_id: String,
        text: String,
    },
    Respond {
        id: String,
        epoch: String,
        provider: String,
        session_id: String,
        pending_id: String,
        /// An `Operation` by its `respond` name: `approve`, `reject`, `start_auto`…
        operation: String,
        #[cfg_attr(any(test, feature = "test-support"), serde(default))]
        review_token: Option<String>,
        /// With `reject` on a plan: what to change, for the Agent to plan again.
        #[cfg_attr(any(test, feature = "test-support"), serde(default))]
        feedback: Option<String>,
        /// With `answer`: one per question of the pending, by its index.
        #[cfg_attr(
            any(test, feature = "test-support"),
            serde(default, deserialize_with = "test_json::answers")
        )]
        answers: Vec<QuestionAnswer>,
    },
    /// How the session's permission asks are decided from now on, one of the
    /// `permission.options`.
    SetPermission {
        id: String,
        epoch: String,
        provider: String,
        session_id: String,
        #[cfg_attr(
            any(test, feature = "test-support"),
            serde(deserialize_with = "test_json::preset")
        )]
        option: Preset,
    },
    /// The model the session runs from now on, an `options.agents[].models[].id`.
    SetModel {
        id: String,
        epoch: String,
        provider: String,
        session_id: String,
        option: String,
    },
    /// The reasoning effort the session runs at from now on, an `effort.options[]` level.
    SetEffort {
        id: String,
        epoch: String,
        provider: String,
        session_id: String,
        option: String,
    },
}

/// The `respond` operations by name.
const OPERATIONS: [(&str, pb::Operation); 6] = [
    ("approve", pb::Operation::Approve),
    ("reject", pb::Operation::Reject),
    ("start_auto", pb::Operation::StartAuto),
    ("start_accept_edits", pb::Operation::StartAcceptEdits),
    ("start", pb::Operation::Start),
    ("answer", pb::Operation::Answer),
];

/// The provider a request names: unset is `invalid_input`, one this Host doesn't know
/// `unsupported`.
pub(crate) fn provider_name(provider: i32) -> Result<String, &'static str> {
    match pb::Provider::try_from(provider) {
        Ok(pb::Provider::Claude) => Ok("claude".to_owned()),
        Ok(pb::Provider::Antigravity) => Ok("antigravity".to_owned()),
        Ok(pb::Provider::Codex) => Ok("codex".to_owned()),
        Ok(pb::Provider::Unspecified) => Err("invalid_input"),
        Err(_) => Err("unsupported"),
    }
}

/// `provider` as the wire names it; a name no provider has is unset.
fn provider_pb(provider: &str) -> i32 {
    let provider = match provider {
        "claude" => pb::Provider::Claude,
        "antigravity" => pb::Provider::Antigravity,
        "codex" => pb::Provider::Codex,
        _ => pb::Provider::Unspecified,
    };
    provider as i32
}

/// The preset a request names; unset, or one this Host doesn't know, is `invalid_input`,
/// as a preset of the other provider's is.
pub(crate) fn preset(id: i32) -> Result<Preset, &'static str> {
    use pb::PermissionId as Id;
    Ok(match Id::try_from(id).map_err(|_| "invalid_input")? {
        Id::Unspecified => return Err("invalid_input"),
        Id::Default => Preset::Manual,
        Id::AcceptEdits => Preset::AcceptEdits,
        Id::Plan => Preset::Plan,
        Id::Auto => Preset::Auto,
        Id::Ask => Preset::Ask,
        Id::AutoReview => Preset::AutoReview,
        Id::FullAccess => Preset::FullAccess,
        Id::Config => Preset::Config,
    })
}

/// `preset` as the wire names it.
pub(crate) fn permission_pb(preset: Preset) -> pb::PermissionId {
    match preset {
        Preset::Manual => pb::PermissionId::Default,
        Preset::AcceptEdits => pb::PermissionId::AcceptEdits,
        Preset::Plan => pb::PermissionId::Plan,
        Preset::Auto => pb::PermissionId::Auto,
        Preset::Ask => pb::PermissionId::Ask,
        Preset::AutoReview => pb::PermissionId::AutoReview,
        Preset::FullAccess => pb::PermissionId::FullAccess,
        Preset::Config => pb::PermissionId::Config,
    }
}

/// Tests write a preset by its `Preset::id`, as the desktop's settings do.
#[cfg(any(test, feature = "test-support"))]
mod test_json {
    use super::Preset;
    use crate::runtime::Provider;
    use serde::{Deserialize, Deserializer, de::Error};
    pub fn preset<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Preset, D::Error> {
        let id = String::deserialize(deserializer)?;
        [Provider::Claude, Provider::Codex]
            .into_iter()
            .find_map(|provider| Preset::from_id(provider, &id))
            .ok_or_else(|| D::Error::custom(format!("no preset is named {id}")))
    }
    pub fn some_preset<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Preset>, D::Error> {
        preset(deserializer).map(Some)
    }
    /// Answers as `control.json` writes them: `[{"index": 0, "answers": ["Blue"]}]`.
    pub fn answers<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<super::QuestionAnswer>, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Answer {
            index: u32,
            answers: Vec<String>,
        }
        let answers = Vec::<Answer>::deserialize(deserializer)?;
        Ok(answers
            .into_iter()
            .map(|a| super::QuestionAnswer {
                index: a.index,
                answers: a.answers,
            })
            .collect())
    }
}

impl TryFrom<pb::ControlRequest> for Request {
    type Error = &'static str;
    /// A request of a kind, or naming a provider or operation, this Host doesn't know is
    /// `unsupported`; an unset provider or operation is `invalid_input`.
    fn try_from(request: pb::ControlRequest) -> Result<Self, Self::Error> {
        use pb::control_request::Kind;
        let provider = provider_name;
        let size = |n: u64| usize::try_from(n).unwrap_or(usize::MAX);
        Ok(match request.kind.ok_or("unsupported")? {
            Kind::Conversation(r) => Self::Conversation {
                provider: provider(r.provider)?,
                session_id: r.session_id,
                since: r.since.map(Into::into),
            },
            Kind::Message(r) => Self::Message {
                provider: provider(r.provider)?,
                session_id: r.session_id,
                message_id: r.message_id,
            },
            Kind::PendingDetail(r) => Self::PendingDetail {
                epoch: r.epoch,
                provider: provider(r.provider)?,
                session_id: r.session_id,
                pending_id: r.pending_id,
                offset: size(r.offset),
                review_token: r.review_token,
            },
            Kind::Options(pb::Options {}) => Self::Options {},
            Kind::AccountUsage(r) => Self::AccountUsage { refresh: r.refresh },
            Kind::Attachment(pb::AttachmentRequest { epoch, kind }) => Self::Attachment {
                epoch,
                request: super::attachments::Request::from_pb(kind).ok_or("unsupported")?,
            },
            Kind::Create(r) => Change::Create {
                id: r.id,
                epoch: r.epoch,
                project: r.project,
                provider: provider(r.provider)?,
                text: r.text,
                permission: r.permission.map(preset).transpose()?,
                model: r.model,
                effort: r.effort,
                attachments: r.attachments,
                worktree: r.worktree,
                place: CreatePlace::Listed,
            }
            .into(),
            Kind::Resume(r) => Change::Resume {
                id: r.id,
                epoch: r.epoch,
                provider: provider(r.provider)?,
                session_id: r.session_id,
            }
            .into(),
            Kind::Fork(r) => Change::Fork {
                id: r.id,
                epoch: r.epoch,
                provider: provider(r.provider)?,
                session_id: r.session_id,
                fork_id: r.fork_id,
                text: r.text,
            }
            .into(),
            Kind::Send(r) => Change::Send {
                id: r.id,
                epoch: r.epoch,
                provider: provider(r.provider)?,
                session_id: r.session_id,
                text: r.text,
                attachments: r.attachments,
            }
            .into(),
            Kind::Enqueue(r) => Change::Enqueue {
                id: r.id,
                epoch: r.epoch,
                provider: provider(r.provider)?,
                session_id: r.session_id,
                text: r.text,
                attachments: r.attachments,
            }
            .into(),
            Kind::CancelQueued(r) => Change::CancelQueued {
                id: r.id,
                epoch: r.epoch,
                provider: provider(r.provider)?,
                session_id: r.session_id,
                queue_id: r.queue_id,
            }
            .into(),
            Kind::ResumeQueue(r) => Change::ResumeQueue {
                id: r.id,
                epoch: r.epoch,
                provider: provider(r.provider)?,
                session_id: r.session_id,
            }
            .into(),
            Kind::Steer(r) => Change::Steer {
                id: r.id,
                epoch: r.epoch,
                provider: provider(r.provider)?,
                session_id: r.session_id,
                queue_id: r.queue_id,
            }
            .into(),
            Kind::EditQueued(r) => Change::EditQueued {
                id: r.id,
                epoch: r.epoch,
                provider: provider(r.provider)?,
                session_id: r.session_id,
                queue_id: r.queue_id,
                text: r.text,
            }
            .into(),
            Kind::Interrupt(r) => Change::Interrupt {
                id: r.id,
                epoch: r.epoch,
                provider: provider(r.provider)?,
                session_id: r.session_id,
            }
            .into(),
            Kind::Respond(r) => {
                let operation = match pb::Operation::try_from(r.operation) {
                    Ok(pb::Operation::Unspecified) => return Err("invalid_input"),
                    Ok(operation) => OPERATIONS.iter().find(|(_, o)| *o == operation),
                    Err(_) => None,
                };
                Change::Respond {
                    id: r.id,
                    epoch: r.epoch,
                    provider: provider(r.provider)?,
                    session_id: r.session_id,
                    pending_id: r.pending_id,
                    operation: operation.ok_or("unsupported")?.0.to_owned(),
                    review_token: r.review_token,
                    feedback: r.feedback,
                    answers: r
                        .answers
                        .into_iter()
                        .map(QuestionAnswer::try_from)
                        .collect::<Result<_, _>>()
                        .map_err(|_| "invalid_input")?,
                }
                .into()
            }
            Kind::SetPermission(r) => Change::SetPermission {
                id: r.id,
                epoch: r.epoch,
                provider: provider(r.provider)?,
                session_id: r.session_id,
                option: preset(r.option)?,
            }
            .into(),
            Kind::SetModel(r) => Change::SetModel {
                id: r.id,
                epoch: r.epoch,
                provider: provider(r.provider)?,
                session_id: r.session_id,
                option: r.option,
            }
            .into(),
            Kind::SetEffort(r) => Change::SetEffort {
                id: r.id,
                epoch: r.epoch,
                provider: provider(r.provider)?,
                session_id: r.session_id,
                option: r.option,
            }
            .into(),
        })
    }
}

impl Request {
    pub(crate) fn visit_sources<E>(
        &self,
        add: &mut impl FnMut(&str) -> Result<(), E>,
    ) -> Result<(), E> {
        match self {
            Self::Options {} | Self::AccountUsage { .. } => {}
            Self::Attachment { epoch, .. } => add(epoch)?,
            Self::PendingDetail {
                epoch,
                provider,
                session_id,
                pending_id,
                review_token,
                ..
            } => {
                for s in [epoch, provider, session_id, pending_id] {
                    add(s)?;
                }
                if let Some(s) = review_token {
                    add(s)?;
                }
            }
            Self::Message {
                provider,
                session_id,
                message_id,
            } => {
                for s in [provider, session_id, message_id] {
                    add(s)?;
                }
            }
            Self::Conversation {
                provider,
                session_id,
                since,
            } => {
                add(provider)?;
                add(session_id)?;
                if let Some(since) = since {
                    for item in &since.tags {
                        add(item)?;
                    }
                }
            }
            Self::Change(c) => c.visit_sources(add)?,
        }
        Ok(())
    }
}
impl Change {
    fn visit_sources<E>(&self, add: &mut impl FnMut(&str) -> Result<(), E>) -> Result<(), E> {
        add(self.id())?;
        add(self.epoch())?;
        match self {
            Self::Create {
                project,
                provider,
                text,
                model,
                effort,
                attachments,
                ..
            } => {
                for s in [project, provider, text] {
                    add(s)?;
                }
                for s in [model, effort].into_iter().flatten() {
                    add(s)?;
                }
                for s in attachments {
                    add(s)?;
                }
            }
            Self::Send {
                provider,
                session_id,
                text,
                attachments,
                ..
            }
            | Self::Enqueue {
                provider,
                session_id,
                text,
                attachments,
                ..
            } => {
                for s in [provider, session_id, text] {
                    add(s)?;
                }
                for s in attachments {
                    add(s)?;
                }
            }
            Self::Fork {
                provider,
                session_id,
                fork_id,
                text,
                ..
            } => {
                for s in [provider, session_id, text] {
                    add(s)?;
                }
                if let Some(s) = fork_id {
                    add(s)?;
                }
            }
            Self::EditQueued {
                provider,
                session_id,
                queue_id,
                text,
                ..
            } => {
                for s in [provider, session_id, queue_id, text] {
                    add(s)?;
                }
            }
            Self::Respond {
                provider,
                session_id,
                pending_id,
                operation,
                review_token,
                feedback,
                answers,
                ..
            } => {
                for s in [provider, session_id, pending_id, operation] {
                    add(s)?;
                }
                for s in [review_token, feedback].into_iter().flatten() {
                    add(s)?;
                }
                for a in answers {
                    for s in &a.answers {
                        add(s)?;
                    }
                }
            }
            Self::SetModel {
                provider,
                session_id,
                option,
                ..
            }
            | Self::SetEffort {
                provider,
                session_id,
                option,
                ..
            } => {
                for s in [provider, session_id, option] {
                    add(s)?;
                }
            }
            Self::CancelQueued {
                provider,
                session_id,
                queue_id,
                ..
            }
            | Self::Steer {
                provider,
                session_id,
                queue_id,
                ..
            } => {
                for s in [provider, session_id, queue_id] {
                    add(s)?;
                }
            }
            Self::Resume {
                provider,
                session_id,
                ..
            }
            | Self::Interrupt {
                provider,
                session_id,
                ..
            }
            | Self::ResumeQueue {
                provider,
                session_id,
                ..
            }
            | Self::SetPermission {
                provider,
                session_id,
                ..
            } => {
                add(provider)?;
                add(session_id)?;
            }
        }
        Ok(())
    }
}

impl From<Change> for Request {
    fn from(change: Change) -> Self {
        Self::Change(change)
    }
}

impl Change {
    /// Whether it brings new work to an Agent, which a maintenance lease holds back;
    /// stopping, answering and editing what waits do not.
    pub fn starts_execution(&self) -> bool {
        matches!(
            self,
            Self::Create { .. }
                | Self::Send { .. }
                | Self::Resume { .. }
                | Self::Fork { .. }
                | Self::Enqueue { .. }
                | Self::ResumeQueue { .. }
                | Self::Steer { .. }
        )
    }
    /// The phone's idempotency key.
    pub fn id(&self) -> &str {
        let (id, _) = self.keys();
        id
    }
    /// The Host run it is for.
    pub fn epoch(&self) -> &str {
        let (_, epoch) = self.keys();
        epoch
    }
    fn keys(&self) -> (&str, &str) {
        match self {
            Self::Create { id, epoch, .. }
            | Self::Send { id, epoch, .. }
            | Self::Resume { id, epoch, .. }
            | Self::Fork { id, epoch, .. }
            | Self::Interrupt { id, epoch, .. }
            | Self::Enqueue { id, epoch, .. }
            | Self::CancelQueued { id, epoch, .. }
            | Self::ResumeQueue { id, epoch, .. }
            | Self::Steer { id, epoch, .. }
            | Self::EditQueued { id, epoch, .. }
            | Self::Respond { id, epoch, .. }
            | Self::SetPermission { id, epoch, .. }
            | Self::SetModel { id, epoch, .. }
            | Self::SetEffort { id, epoch, .. } => (id, epoch),
        }
    }
    /// The change as the phone sends it. Reading it back gives the same change; a provider or
    /// operation no wire value has is sent unset.
    pub fn to_pb(&self) -> pb::ControlRequest {
        use pb::control_request::Kind;
        let kind = match self.clone() {
            Self::Create {
                id,
                epoch,
                project,
                provider,
                text,
                permission,
                model,
                effort,
                attachments,
                worktree,
                place: _,
            } => Kind::Create(pb::Create {
                id,
                epoch,
                project,
                provider: provider_pb(&provider),
                text,
                permission: permission.map(|p| permission_pb(p) as i32),
                model,
                effort,
                attachments,
                worktree,
            }),
            Self::Resume {
                id,
                epoch,
                provider,
                session_id,
            } => Kind::Resume(pb::Resume {
                id,
                epoch,
                provider: provider_pb(&provider),
                session_id,
            }),
            Self::Fork {
                id,
                epoch,
                provider,
                session_id,
                fork_id,
                text,
            } => Kind::Fork(pb::Fork {
                id,
                epoch,
                provider: provider_pb(&provider),
                session_id,
                fork_id,
                text,
            }),
            Self::Send {
                id,
                epoch,
                provider,
                session_id,
                text,
                attachments,
            } => Kind::Send(pb::Send {
                id,
                epoch,
                provider: provider_pb(&provider),
                session_id,
                text,
                attachments,
            }),
            Self::Enqueue {
                id,
                epoch,
                provider,
                session_id,
                text,
                attachments,
            } => Kind::Enqueue(pb::Enqueue {
                id,
                epoch,
                provider: provider_pb(&provider),
                session_id,
                text,
                attachments,
            }),
            Self::CancelQueued {
                id,
                epoch,
                provider,
                session_id,
                queue_id,
            } => Kind::CancelQueued(pb::CancelQueued {
                id,
                epoch,
                provider: provider_pb(&provider),
                session_id,
                queue_id,
            }),
            Self::ResumeQueue {
                id,
                epoch,
                provider,
                session_id,
            } => Kind::ResumeQueue(pb::ResumeQueue {
                id,
                epoch,
                provider: provider_pb(&provider),
                session_id,
            }),
            Self::Steer {
                id,
                epoch,
                provider,
                session_id,
                queue_id,
            } => Kind::Steer(pb::Steer {
                id,
                epoch,
                provider: provider_pb(&provider),
                session_id,
                queue_id,
            }),
            Self::EditQueued {
                id,
                epoch,
                provider,
                session_id,
                queue_id,
                text,
            } => Kind::EditQueued(pb::EditQueued {
                id,
                epoch,
                provider: provider_pb(&provider),
                session_id,
                queue_id,
                text,
            }),
            Self::Interrupt {
                id,
                epoch,
                provider,
                session_id,
            } => Kind::Interrupt(pb::Interrupt {
                id,
                epoch,
                provider: provider_pb(&provider),
                session_id,
            }),
            Self::Respond {
                id,
                epoch,
                provider,
                session_id,
                pending_id,
                operation,
                review_token,
                feedback,
                answers,
            } => Kind::Respond(pb::Respond {
                id,
                epoch,
                provider: provider_pb(&provider),
                session_id,
                pending_id,
                operation: OPERATIONS
                    .iter()
                    .find(|(name, _)| *name == operation)
                    .map_or(pb::Operation::Unspecified, |(_, o)| *o)
                    as i32,
                review_token,
                feedback,
                answers: answers.into_iter().map(Into::into).collect(),
            }),
            Self::SetPermission {
                id,
                epoch,
                provider,
                session_id,
                option,
            } => Kind::SetPermission(pb::SetPermission {
                id,
                epoch,
                provider: provider_pb(&provider),
                session_id,
                option: permission_pb(option) as i32,
            }),
            Self::SetModel {
                id,
                epoch,
                provider,
                session_id,
                option,
            } => Kind::SetModel(pb::SetModel {
                id,
                epoch,
                provider: provider_pb(&provider),
                session_id,
                option,
            }),
            Self::SetEffort {
                id,
                epoch,
                provider,
                session_id,
                option,
            } => Kind::SetEffort(pb::SetEffort {
                id,
                epoch,
                provider: provider_pb(&provider),
                session_id,
                option,
            }),
        };
        pb::ControlRequest { kind: Some(kind) }
    }
    /// What a retry under the same id must repeat: the protobuf encoding of the whole request,
    /// `id` and `epoch` included. Both are the same for any request it is compared with (the
    /// id is the receipt's key, and a request of another epoch is refused first), so this
    /// compares the rest. Encoding the decoded request makes it canonical: field order and
    /// fields this Host doesn't know don't count.
    pub fn encoded(&self) -> Vec<u8> {
        prost::Message::encode_to_vec(&self.to_pb())
    }
}

/// What a control request is answered with.
// A snapshot makes `Control` large; a reply is made once and moved once, to the connection.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    /// `Reply.control`.
    Control(pb::ControlReply),
    /// Refused with the business error code: `Reply.error`.
    Refused(String),
}
impl From<pb::control_reply::Kind> for Reply {
    fn from(kind: pb::control_reply::Kind) -> Self {
        Self::Control(pb::ControlReply { kind: Some(kind) })
    }
}

/// `change` as the Host reads it off the wire: encoded, decoded and read back.
#[cfg(any(test, feature = "test-support"))]
pub fn through_wire(change: Change) -> Request {
    let bytes = change.encoded();
    let decoded: pb::ControlRequest = prost::Message::decode(bytes.as_slice()).expect("decodes");
    Request::try_from(decoded).expect("a change the Host reads")
}

/// A test's view of the answer to a change: its `Receipt`, its `Failure`, or the code the
/// request was refused with.
#[cfg(any(test, feature = "test-support"))]
#[derive(Clone, Debug, PartialEq)]
pub struct Answer(pub Reply);

#[cfg(any(test, feature = "test-support"))]
impl Answer {
    /// The code the change failed (`Failure`) or was refused (`Reply.error`) with; empty for
    /// a receipt.
    pub fn error(&self) -> &str {
        match &self.0 {
            Reply::Refused(code) => code,
            Reply::Control(pb::ControlReply {
                kind: Some(pb::control_reply::Kind::Failure(failure)),
            }) => &failure.code,
            _ => "",
        }
    }
    /// The code the request was refused with as such (`Reply.error`), not as a `Failure`.
    pub fn refused(&self) -> Option<&str> {
        match &self.0 {
            Reply::Refused(code) => Some(code),
            _ => None,
        }
    }
    /// The receipt's result (`accepted`, `queued`); `rejected` for a `Failure`, and empty
    /// for a refusal.
    pub fn result(&self) -> &str {
        match &self.0 {
            Reply::Control(pb::ControlReply {
                kind: Some(pb::control_reply::Kind::Failure(_)),
            }) => "rejected",
            Reply::Control(pb::ControlReply {
                kind: Some(pb::control_reply::Kind::Receipt(receipt)),
            }) => match receipt.result() {
                pb::ReceiptResult::Accepted => "accepted",
                pb::ReceiptResult::Queued => "queued",
                pb::ReceiptResult::Unspecified => "",
            },
            _ => "",
        }
    }
    /// The receipt; panics for anything else.
    pub fn receipt(&self) -> &pb::Receipt {
        match &self.0 {
            Reply::Control(pb::ControlReply {
                kind: Some(pb::control_reply::Kind::Receipt(receipt)),
            }) => receipt,
            other => panic!("not a receipt: {other:?}"),
        }
    }
    /// The snapshot the receipt carries.
    pub fn snapshot(&self) -> pb::Snapshot {
        self.receipt()
            .snapshot
            .clone()
            .expect("a receipt's snapshot")
    }
    /// The receipt's `message_id`; empty when it has none.
    pub fn message_id(&self) -> &str {
        self.receipt().message_id.as_deref().unwrap_or_default()
    }
    /// The receipt's `queue_id`; empty when it has none.
    pub fn queue_id(&self) -> &str {
        self.receipt().queue_id.as_deref().unwrap_or_default()
    }
}

/// The outcome in brief, for assertion messages: a snapshot is too long to print.
#[cfg(any(test, feature = "test-support"))]
impl std::fmt::Display for Answer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            Reply::Refused(code) => write!(f, "refused: {code}"),
            Reply::Control(pb::ControlReply {
                kind: Some(pb::control_reply::Kind::Failure(failure)),
            }) => write!(f, "failure: {failure:?}"),
            Reply::Control(pb::ControlReply {
                kind: Some(pb::control_reply::Kind::Receipt(receipt)),
            }) => write!(
                f,
                "receipt: {:?} revision {} message {:?}",
                receipt.result(),
                receipt.revision,
                receipt.message_id
            ),
            other => write!(f, "{other:?}"),
        }
    }
}

/// Single owner of the decoded payload and exchange lease while queued at the Host.
#[derive(Debug)]
pub struct Job {
    pub device: String,
    pub request: Request,
    reply: oneshot::Sender<(Reply, Option<meerkat_connectivity::budget::MemoryPermit>)>,
    permit: Option<meerkat_connectivity::budget::MemoryPermit>,
}
impl Job {
    pub fn pending(&self) -> bool {
        !self.reply.is_closed()
    }
    pub fn finish(self, value: impl Into<Reply>) {
        let Self {
            reply,
            permit,
            request,
            device,
        } = self;
        drop(request);
        drop(device);
        let _ = reply.send((value.into(), permit));
    }
    pub(crate) fn execute(
        self,
        f: impl FnOnce(&str, Request, crate::application::reply_budget::ReplyAllowance) -> Reply,
    ) {
        let Self {
            reply,
            permit,
            device,
            request,
        } = self;
        let value = f(
            &device,
            request,
            crate::application::reply_budget::ReplyAllowance::from_permit(permit.as_ref()),
        );
        // The callback consumed/dropped the request before its lease moves to the reply.
        let _ = reply.send((value, permit));
    }
}
#[derive(Clone)]
pub struct Handler(Arc<dyn Fn(Job) + Send + Sync>);
impl std::fmt::Debug for Handler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ControlHandler")
    }
}
impl Handler {
    pub fn new(callback: impl Fn(Job) + Send + Sync + 'static) -> Self {
        Self(Arc::new(callback))
    }
    pub async fn request(&self, device: String, request: Request) -> Reply {
        self.request_accounted(device, request, None).await.0
    }
    pub async fn request_accounted(
        &self,
        device: String,
        request: Request,
        permit: Option<meerkat_connectivity::budget::MemoryPermit>,
    ) -> (Reply, Option<meerkat_connectivity::budget::MemoryPermit>) {
        let (sender, receiver) = oneshot::channel();
        (self.0)(Job {
            device,
            request,
            reply: sender,
            permit,
        });
        match tokio::time::timeout(std::time::Duration::from_secs(6), receiver).await {
            Ok(Ok(reply)) => reply,
            _ => (Reply::Refused("control_timeout".into()), None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn send() -> Change {
        Change::Send {
            id: "s".into(),
            epoch: "e".into(),
            provider: "codex".into(),
            session_id: "sid".into(),
            text: "你好".into(),
            attachments: vec!["a".into()],
        }
    }
    #[test]
    fn changes_round_trip_through_protobuf() {
        let changes = [
            send(),
            Change::Create {
                id: "one".into(),
                epoch: "host".into(),
                project: "known".into(),
                provider: "claude".into(),
                text: "你好".into(),
                permission: Some(Preset::AcceptEdits),
                model: None,
                effort: Some("high".into()),
                attachments: Vec::new(),
                worktree: true,
                place: CreatePlace::Listed,
            },
            Change::SetPermission {
                id: "p".into(),
                epoch: "host".into(),
                provider: "codex".into(),
                session_id: "s".into(),
                option: Preset::FullAccess,
            },
            Change::Fork {
                id: "f".into(),
                epoch: "host".into(),
                provider: "claude".into(),
                session_id: "s".into(),
                fork_id: None,
                text: "branch".into(),
            },
            Change::Respond {
                id: "r".into(),
                epoch: "host".into(),
                provider: "codex".into(),
                session_id: "s".into(),
                pending_id: "p".into(),
                operation: "start_accept_edits".into(),
                review_token: Some("t".into()),
                feedback: None,
                answers: Vec::new(),
            },
            Change::Respond {
                id: "a".into(),
                epoch: "host".into(),
                provider: "claude".into(),
                session_id: "s".into(),
                pending_id: "p".into(),
                operation: "answer".into(),
                review_token: None,
                feedback: None,
                answers: vec![
                    QuestionAnswer {
                        index: 1,
                        answers: vec!["S".into(), "M, L".into()],
                    },
                    QuestionAnswer {
                        index: 0,
                        answers: vec!["Blue".into()],
                    },
                ],
            },
        ];
        for change in changes {
            let bytes = change.encoded();
            let decoded: pb::ControlRequest = prost::Message::decode(bytes.as_slice()).unwrap();
            assert_eq!(Request::try_from(decoded), Ok(Request::Change(change)));
        }
    }
    #[test]
    fn a_change_is_compared_by_its_encoding() {
        let mut other = send();
        assert_eq!(other.encoded(), send().encoded());
        if let Change::Send { text, .. } = &mut other {
            text.push('!');
        }
        assert_ne!(other.encoded(), send().encoded());
        assert_eq!((other.id(), other.epoch()), ("s", "e"));
    }
    #[test]
    fn providers_and_operations_this_host_does_not_know_are_refused() {
        let respond = |provider: i32, operation: i32| pb::ControlRequest {
            kind: Some(pb::control_request::Kind::Respond(pb::Respond {
                provider,
                operation,
                ..Default::default()
            })),
        };
        let claude = pb::Provider::Claude as i32;
        let approve = pb::Operation::Approve as i32;
        assert!(Request::try_from(respond(claude, approve)).is_ok());
        assert_eq!(Request::try_from(respond(0, approve)), Err("invalid_input"));
        assert_eq!(Request::try_from(respond(99, approve)), Err("unsupported"));
        assert_eq!(Request::try_from(respond(claude, 0)), Err("invalid_input"));
        assert_eq!(Request::try_from(respond(claude, 99)), Err("unsupported"));
    }
    #[test]
    fn answers_the_wire_cannot_carry_are_invalid() {
        let respond = |answers: Vec<pb::QuestionAnswer>| pb::ControlRequest {
            kind: Some(pb::control_request::Kind::Respond(pb::Respond {
                provider: pb::Provider::Claude as i32,
                operation: pb::Operation::Answer as i32,
                answers,
                ..Default::default()
            })),
        };
        let answer = |texts: &[&str]| pb::QuestionAnswer {
            index: 0,
            answers: texts.iter().map(|text| (*text).to_owned()).collect(),
        };
        assert!(Request::try_from(respond(vec![answer(&["Blue"])])).is_ok());
        for bad in [&[][..], &[" "], &["x".repeat(16385).as_str()]] {
            assert_eq!(
                Request::try_from(respond(vec![answer(bad)])),
                Err("invalid_input"),
                "{bad:?}"
            );
        }
    }
    #[test]
    fn permissions_unset_or_unknown_are_invalid() {
        let set = |option: i32| pb::ControlRequest {
            kind: Some(pb::control_request::Kind::SetPermission(
                pb::SetPermission {
                    provider: pb::Provider::Codex as i32,
                    option,
                    ..Default::default()
                },
            )),
        };
        let create = |permission: Option<i32>| pb::ControlRequest {
            kind: Some(pb::control_request::Kind::Create(pb::Create {
                provider: pb::Provider::Codex as i32,
                permission,
                ..Default::default()
            })),
        };
        assert!(Request::try_from(set(pb::PermissionId::Ask as i32)).is_ok());
        assert_eq!(Request::try_from(set(0)), Err("invalid_input"));
        assert_eq!(Request::try_from(set(99)), Err("invalid_input"));
        assert!(Request::try_from(create(None)).is_ok());
        assert_eq!(Request::try_from(create(Some(0))), Err("invalid_input"));
        assert_eq!(Request::try_from(create(Some(99))), Err("invalid_input"));
    }
    #[test]
    fn attachments_read_from_protobuf() {
        let delete = pb::ControlRequest {
            kind: Some(pb::control_request::Kind::Attachment(
                pb::AttachmentRequest {
                    epoch: "e".into(),
                    kind: Some(pb::attachment_request::Kind::Delete(
                        pb::attachment_request::Delete {
                            attachment_id: "a".into(),
                        },
                    )),
                },
            )),
        };
        let request = Request::try_from(delete).unwrap();
        assert_eq!(
            request,
            Request::Attachment {
                epoch: "e".into(),
                request: crate::remote::attachments::Request::Delete {
                    attachment_id: "a".into()
                },
            }
        );
        // A kind this Host doesn't know reads as unset.
        assert_eq!(
            Request::try_from(pb::ControlRequest { kind: None }),
            Err("unsupported")
        );
        let newer = pb::ControlRequest {
            kind: Some(pb::control_request::Kind::Attachment(
                pb::AttachmentRequest {
                    epoch: "e".into(),
                    kind: None,
                },
            )),
        };
        assert_eq!(Request::try_from(newer), Err("unsupported"));
    }
    #[tokio::test]
    async fn dispatches_with_authenticated_device() {
        let handler = Handler::new(|job| {
            assert_eq!(job.device, "paired-phone");
            job.finish(Reply::Refused("busy".into()));
        });
        assert_eq!(
            handler
                .request("paired-phone".into(), Request::Options {})
                .await,
            Reply::Refused("busy".into())
        );
    }
}
