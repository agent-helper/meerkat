use super::SessionSourceFilter;
use super::{
    DeviceRole, Epoch, HistoryQuery, HostSettingsPatch, MAX_DETAIL_CHUNK_BYTES,
    PermissionSelection, ProjectOperation, ProtocolError, Provider, SessionAddress,
    WorktreeOperation, validate_text,
};
use crate::v1 as pb;

pub const MAX_DESKTOP_PAGE_ITEMS: u32 = 200;
/// The longest answer to a question, in UTF-8 bytes.
const MAX_ANSWER_BYTES: usize = 16384;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmitMode {
    Send,
    Enqueue,
    Steer,
}

impl TryFrom<i32> for SubmitMode {
    type Error = ProtocolError;

    fn try_from(value: i32) -> Result<Self, Self::Error> {
        match pb::SubmitMode::try_from(value) {
            Ok(pb::SubmitMode::Send) => Ok(Self::Send),
            Ok(pb::SubmitMode::Enqueue) => Ok(Self::Enqueue),
            Ok(pb::SubmitMode::Steer) => Ok(Self::Steer),
            _ => Err(ProtocolError::InvalidField("submit_mode")),
        }
    }
}

impl From<SubmitMode> for pb::SubmitMode {
    fn from(value: SubmitMode) -> Self {
        match value {
            SubmitMode::Send => Self::Send,
            SubmitMode::Enqueue => Self::Enqueue,
            SubmitMode::Steer => Self::Steer,
        }
    }
}

/// Resolved display language for a single authenticated connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientLocale {
    Chinese,
    English,
}

impl TryFrom<i32> for ClientLocale {
    type Error = ProtocolError;

    fn try_from(value: i32) -> Result<Self, Self::Error> {
        match pb::DesktopClientLocale::try_from(value) {
            Ok(pb::DesktopClientLocale::Chinese) => Ok(Self::Chinese),
            Ok(pb::DesktopClientLocale::English) => Ok(Self::English),
            _ => Err(ProtocolError::InvalidField("client_locale")),
        }
    }
}

impl From<ClientLocale> for pb::DesktopClientLocale {
    fn from(value: ClientLocale) -> Self {
        match value {
            ClientLocale::Chinese => Self::Chinese,
            ClientLocale::English => Self::English,
        }
    }
}

/// Normalized operations, independent of the Host's internal types and memory layout.
/// Additional operations from the coverage matrix are added as their DTOs land.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientOperation {
    ReadSettings,
    Attachments(super::AttachmentOperation),
    ResourceTransfer(super::ResourceTransfer),
    Remote(super::RemoteOperation),
    /// Owner-only lease before the Host shuts itself down.
    Maintenance(super::MaintenanceOperation),
    /// Owner-only: the Host's own OS service registration (start at login).
    Service(super::ServiceOperation),
    Subscriptions(super::SubscriptionOperation),
    Observe(super::ObservationOperation),
    Sessions(super::SessionOperation),
    ReadFilePreview {
        session: SessionAddress,
        target: String,
    },
    /// The image file a preview link points to, resolved as `ReadFilePreview` resolves it.
    ReadFilePreviewImage {
        session: SessionAddress,
        target: String,
    },
    Runtimes(super::RuntimeOperation),
    Integrations(super::IntegrationOperation),
    SetClientLocale(ClientLocale),
    SetClientPresence {
        list_open: bool,
        notifications_open: bool,
    },
    Worktrees(WorktreeOperation),
    Projects(ProjectOperation),
    ReadSessionConfiguration(SessionAddress),
    ReadModelOptions(Provider),
    /// The plan usage of the account `provider` is logged in with; `refresh` reads it again
    /// unless a read runs.
    ReadAccountUsage {
        provider: Provider,
        refresh: bool,
        visible: bool,
    },
    ReadHostMetrics,
    SetPermission {
        session: SessionAddress,
        expected_revision: u64,
        option: PermissionSelection,
    },
    SetModel {
        session: SessionAddress,
        expected_revision: u64,
        option: String,
    },
    SetEffort {
        session: SessionAddress,
        expected_revision: u64,
        option: String,
    },
    ReadQueue {
        session: SessionAddress,
        cursor: Option<String>,
        limit: u32,
    },
    EditQueued {
        session: SessionAddress,
        queue_id: String,
        expected_revision: u64,
        text: String,
    },
    CancelQueued {
        session: SessionAddress,
        queue_id: String,
        expected_revision: u64,
    },
    SteerQueued {
        session: SessionAddress,
        queue_id: String,
        expected_revision: u64,
    },
    ResumeQueue {
        session: SessionAddress,
        expected_revision: u64,
    },
    ReadSnapshot {
        cursor: Option<String>,
        limit: u32,
        source_filter: SessionSourceFilter,
    },
    ReadHistorySnapshot {
        cursor: Option<String>,
        limit: u32,
        source_filter: SessionSourceFilter,
        query: HistoryQuery,
    },
    UpdateSettings {
        expected_revision: u64,
        patch: HostSettingsPatch,
    },
    SetClientView(Option<SessionAddress>),
    ReadConversation {
        session: SessionAddress,
        before: Option<u64>,
        limit: u32,
    },
    SubmitInput {
        session: SessionAddress,
        text: String,
        attachments: Vec<String>,
        mode: SubmitMode,
    },
    Interrupt(SessionAddress),
    ReadToolOutput {
        session: SessionAddress,
        tool_id: String,
        cursor: Option<String>,
        max_bytes: u32,
    },
    ReadPendingDetail {
        session: SessionAddress,
        pending_id: String,
        cursor: Option<String>,
        max_bytes: u32,
    },
    ReadImage {
        session: SessionAddress,
        image_id: String,
    },
    /// One answer per question of a question pending, by its index in `questions`.
    RespondAnswers {
        session: SessionAddress,
        pending_id: String,
        answers: Vec<QuestionAnswer>,
    },
    RespondChoice {
        session: SessionAddress,
        pending_id: String,
        choice_id: String,
        review_token: Option<String>,
        feedback: Option<String>,
    },
}

fn check_resource_read(
    id: &str,
    field: &'static str,
    cursor: &Option<String>,
    max_bytes: u32,
) -> Result<(), ProtocolError> {
    validate_text(id, field, 256)?;
    if let Some(cursor) = cursor {
        validate_text(cursor, "cursor", 4096)?;
    }
    if !(1..=MAX_DETAIL_CHUNK_BYTES).contains(&max_bytes) {
        return Err(ProtocolError::InvalidField("chunk_limit"));
    }
    Ok(())
}

/// The answer to the question at `index` of a pending's `questions`: the labels of the options
/// picked, or the user's own text. Whether the count and the texts fit the question is the
/// Host's to check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestionAnswer {
    pub index: u32,
    pub answers: Vec<String>,
}
impl TryFrom<pb::QuestionAnswer> for QuestionAnswer {
    type Error = ProtocolError;
    fn try_from(v: pb::QuestionAnswer) -> Result<Self, Self::Error> {
        if v.answers.is_empty() {
            return Err(ProtocolError::InvalidField("unanswered_question"));
        }
        for answer in &v.answers {
            if answer.trim().is_empty() {
                return Err(ProtocolError::InvalidField("blank_answer"));
            }
            if answer.len() > MAX_ANSWER_BYTES {
                return Err(ProtocolError::InvalidField("answer_length"));
            }
        }
        Ok(Self {
            index: v.index,
            answers: v.answers,
        })
    }
}
impl From<QuestionAnswer> for pb::QuestionAnswer {
    fn from(v: QuestionAnswer) -> Self {
        Self {
            index: v.index,
            answers: v.answers,
        }
    }
}

impl ClientOperation {
    /// Required role, not a grant: authenticated role/capabilities are checked by Host.
    pub fn required_role(&self) -> DeviceRole {
        match self {
            Self::ReadSettings
            | Self::UpdateSettings { .. }
            | Self::Runtimes(_)
            | Self::Integrations(_) => DeviceRole::Owner,
            Self::Subscriptions(operation) => operation.required_role(),
            Self::Remote(_) | Self::Maintenance(_) | Self::Service(_) => DeviceRole::Owner,
            Self::Worktrees(operation) => operation.required_role(),
            Self::Projects(operation) => operation.required_role(),
            _ => DeviceRole::Controller,
        }
    }

    pub fn requires_epoch(&self) -> bool {
        if matches!(self, Self::ResourceTransfer(_)) {
            return true;
        }
        if let Self::Attachments(operation) = self {
            return operation.requires_epoch();
        }
        if let Self::Service(operation) = self {
            return operation.requires_epoch();
        }
        if let Self::Remote(operation) = self {
            return operation.requires_epoch();
        }
        if let Self::Observe(operation) = self {
            return operation.requires_epoch();
        }
        if let Self::Sessions(operation) = self {
            return operation.requires_epoch();
        }
        if let Self::Runtimes(operation) = self {
            return operation.requires_epoch();
        }
        if let Self::Integrations(operation) = self {
            return operation.requires_epoch();
        }
        if let Self::Projects(operation) = self {
            return operation.requires_epoch();
        }
        if let Self::Worktrees(operation) = self {
            return operation.requires_epoch();
        }
        matches!(
            self,
            Self::Maintenance(_)
                | Self::UpdateSettings { .. }
                | Self::SetPermission { .. }
                | Self::SetModel { .. }
                | Self::SetEffort { .. }
                | Self::EditQueued { .. }
                | Self::CancelQueued { .. }
                | Self::SteerQueued { .. }
                | Self::ResumeQueue { .. }
                | Self::SubmitInput { .. }
                | Self::Interrupt(_)
                | Self::RespondChoice { .. }
                | Self::RespondAnswers { .. }
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientRequest {
    pub id: String,
    pub epoch: Option<Epoch>,
    pub operation: ClientOperation,
}

fn session(value: Option<pb::SessionAddress>) -> Result<SessionAddress, ProtocolError> {
    value
        .ok_or(ProtocolError::InvalidField("session"))?
        .try_into()
}

impl TryFrom<pb::DesktopRequest> for ClientRequest {
    type Error = ProtocolError;

    fn try_from(value: pb::DesktopRequest) -> Result<Self, Self::Error> {
        use pb::desktop_request::Operation;
        validate_text(&value.id, "request_id", 256)?;
        let operation = match value
            .operation
            .ok_or(ProtocolError::InvalidField("operation"))?
        {
            Operation::ResourceTransfer(request) => {
                ClientOperation::ResourceTransfer(request.try_into()?)
            }
            Operation::Attachments(request) => ClientOperation::Attachments(request.try_into()?),
            Operation::Remote(request) => ClientOperation::Remote(request.try_into()?),
            Operation::Maintenance(request) => ClientOperation::Maintenance(request.try_into()?),
            Operation::Service(request) => ClientOperation::Service(request.try_into()?),
            Operation::Subscriptions(request) => {
                ClientOperation::Subscriptions(request.try_into()?)
            }
            Operation::Observe(request) => ClientOperation::Observe(request.try_into()?),
            Operation::Sessions(request) => ClientOperation::Sessions(request.try_into()?),
            Operation::ReadFilePreview(read) => {
                validate_text(&read.target, "preview_target", 32768)?;
                ClientOperation::ReadFilePreview {
                    session: session(read.session)?,
                    target: read.target,
                }
            }
            Operation::ReadFilePreviewImage(read) => {
                validate_text(&read.target, "preview_target", 32768)?;
                ClientOperation::ReadFilePreviewImage {
                    session: session(read.session)?,
                    target: read.target,
                }
            }
            Operation::Runtimes(request) => ClientOperation::Runtimes(request.try_into()?),
            Operation::Integrations(request) => ClientOperation::Integrations(request.try_into()?),
            Operation::SetLocale(set) => ClientOperation::SetClientLocale(set.locale.try_into()?),
            Operation::SetPresence(set) => ClientOperation::SetClientPresence {
                list_open: set.list_open,
                notifications_open: set.notifications_open,
            },
            Operation::ReadSettings(_) => ClientOperation::ReadSettings,
            Operation::Projects(request) => ClientOperation::Projects(request.try_into()?),
            Operation::Worktrees(request) => ClientOperation::Worktrees(request.try_into()?),
            Operation::ReadSessionConfiguration(read) => {
                ClientOperation::ReadSessionConfiguration(session(read.session)?)
            }
            Operation::ReadModelOptions(read) => {
                ClientOperation::ReadModelOptions(Provider::try_from(read.provider)?)
            }
            Operation::ReadAccountUsage(read) => ClientOperation::ReadAccountUsage {
                provider: Provider::try_from(read.provider)?,
                refresh: read.refresh,
                visible: read.visible,
            },
            Operation::ReadHostMetrics(_) => ClientOperation::ReadHostMetrics,
            Operation::SetPermission(set) => ClientOperation::SetPermission {
                session: session(set.session)?,
                expected_revision: set.expected_revision,
                option: PermissionSelection::try_from(set.option)?,
            },
            Operation::SetModel(set) => {
                validate_text(&set.option, "model_option", 256)?;
                ClientOperation::SetModel {
                    session: session(set.session)?,
                    expected_revision: set.expected_revision,
                    option: set.option,
                }
            }
            Operation::SetEffort(set) => {
                validate_text(&set.option, "effort_option", 256)?;
                ClientOperation::SetEffort {
                    session: session(set.session)?,
                    expected_revision: set.expected_revision,
                    option: set.option,
                }
            }
            Operation::ReadQueue(read) => {
                if !(1..=MAX_DESKTOP_PAGE_ITEMS).contains(&read.limit) {
                    return Err(ProtocolError::InvalidField("page_limit"));
                }
                if let Some(cursor) = &read.cursor {
                    validate_text(cursor, "cursor", 4096)?;
                }
                ClientOperation::ReadQueue {
                    session: session(read.session)?,
                    cursor: read.cursor,
                    limit: read.limit,
                }
            }
            Operation::EditQueued(edit) => {
                validate_text(&edit.queue_id, "queue_id", 256)?;
                ClientOperation::EditQueued {
                    session: session(edit.session)?,
                    queue_id: edit.queue_id,
                    expected_revision: edit.expected_revision,
                    text: edit.text,
                }
            }
            Operation::CancelQueued(cancel) => {
                validate_text(&cancel.queue_id, "queue_id", 256)?;
                ClientOperation::CancelQueued {
                    session: session(cancel.session)?,
                    queue_id: cancel.queue_id,
                    expected_revision: cancel.expected_revision,
                }
            }
            Operation::SteerQueued(steer) => {
                validate_text(&steer.queue_id, "queue_id", 256)?;
                ClientOperation::SteerQueued {
                    session: session(steer.session)?,
                    queue_id: steer.queue_id,
                    expected_revision: steer.expected_revision,
                }
            }
            Operation::ResumeQueue(resume) => ClientOperation::ResumeQueue {
                session: session(resume.session)?,
                expected_revision: resume.expected_revision,
            },
            Operation::ReadToolOutput(read) => {
                check_resource_read(&read.tool_id, "tool_id", &read.cursor, read.max_bytes)?;
                ClientOperation::ReadToolOutput {
                    session: session(read.session)?,
                    tool_id: read.tool_id,
                    cursor: read.cursor,
                    max_bytes: read.max_bytes,
                }
            }
            Operation::ReadPendingDetail(read) => {
                check_resource_read(&read.pending_id, "pending_id", &read.cursor, read.max_bytes)?;
                ClientOperation::ReadPendingDetail {
                    session: session(read.session)?,
                    pending_id: read.pending_id,
                    cursor: read.cursor,
                    max_bytes: read.max_bytes,
                }
            }
            Operation::ReadImage(read) => {
                validate_text(&read.image_id, "image_id", 256)?;
                ClientOperation::ReadImage {
                    session: session(read.session)?,
                    image_id: read.image_id,
                }
            }
            Operation::RespondChoice(answer) => {
                validate_text(&answer.pending_id, "pending_id", 256)?;
                validate_text(&answer.choice_id, "choice_id", 256)?;
                if let Some(token) = &answer.review_token {
                    validate_text(token, "review_token", 256)?;
                }
                if answer.feedback.as_ref().is_some_and(|f| f.len() > 16384) {
                    return Err(ProtocolError::InvalidField("feedback_length"));
                }
                ClientOperation::RespondChoice {
                    session: session(answer.session)?,
                    pending_id: answer.pending_id,
                    choice_id: answer.choice_id,
                    review_token: answer.review_token,
                    feedback: answer.feedback,
                }
            }
            Operation::RespondAnswers(response) => {
                validate_text(&response.pending_id, "pending_id", 256)?;
                let mut seen = std::collections::HashSet::new();
                if response.answers.is_empty() {
                    return Err(ProtocolError::InvalidField("empty_answers"));
                }
                let mut answers = Vec::with_capacity(response.answers.len());
                for answer in response.answers {
                    if !seen.insert(answer.index) {
                        return Err(ProtocolError::InvalidField("duplicate_answer"));
                    }
                    answers.push(answer.try_into()?);
                }
                ClientOperation::RespondAnswers {
                    session: session(response.session)?,
                    pending_id: response.pending_id,
                    answers,
                }
            }

            Operation::ReadSnapshot(read) => {
                if !(1..=MAX_DESKTOP_PAGE_ITEMS).contains(&read.limit) {
                    return Err(ProtocolError::InvalidField("page_limit"));
                }
                if let Some(cursor) = &read.cursor {
                    validate_text(cursor, "cursor", 4096)?;
                }
                let source_filter = SessionSourceFilter::from_wire(read.source_filter);
                match read.history {
                    Some(query) => ClientOperation::ReadHistorySnapshot {
                        cursor: read.cursor,
                        limit: read.limit,
                        source_filter,
                        query: query.try_into()?,
                    },
                    None => ClientOperation::ReadSnapshot {
                        cursor: read.cursor,
                        limit: read.limit,
                        source_filter,
                    },
                }
            }
            Operation::UpdateSettings(update) => ClientOperation::UpdateSettings {
                expected_revision: update.expected_revision,
                patch: update
                    .patch
                    .ok_or(ProtocolError::InvalidField("settings_patch"))?
                    .try_into()?,
            },
            Operation::SelectView(view) => ClientOperation::SetClientView(
                view.session.map(SessionAddress::try_from).transpose()?,
            ),
            Operation::ReadConversation(read) => {
                if !(1..=MAX_DESKTOP_PAGE_ITEMS).contains(&read.limit) {
                    return Err(ProtocolError::InvalidField("page_limit"));
                }
                ClientOperation::ReadConversation {
                    session: session(read.session)?,
                    before: read.before,
                    limit: read.limit,
                }
            }
            Operation::SubmitInput(input) => {
                if input.text.trim().is_empty() && input.attachments.is_empty() {
                    return Err(ProtocolError::InvalidField("empty_input"));
                }
                for id in &input.attachments {
                    validate_text(id, "attachment_id", 256)?;
                }
                ClientOperation::SubmitInput {
                    session: session(input.session)?,
                    text: input.text,
                    attachments: input.attachments,
                    mode: SubmitMode::try_from(input.mode)?,
                }
            }
            Operation::Interrupt(interrupt) => {
                ClientOperation::Interrupt(session(interrupt.session)?)
            }
        };
        let epoch = value.epoch.map(Epoch::new).transpose()?;
        if operation.requires_epoch() && epoch.is_none() {
            return Err(ProtocolError::InvalidField("epoch"));
        }
        Ok(Self {
            id: value.id,
            epoch,
            operation,
        })
    }
}

impl From<ClientRequest> for pb::DesktopRequest {
    fn from(value: ClientRequest) -> Self {
        use pb::desktop_request::Operation;
        let operation = match value.operation {
            ClientOperation::ResourceTransfer(operation) => {
                Operation::ResourceTransfer(operation.into())
            }
            ClientOperation::Attachments(operation) => Operation::Attachments(operation.into()),
            ClientOperation::Remote(operation) => Operation::Remote(operation.into()),
            ClientOperation::Maintenance(operation) => Operation::Maintenance(operation.into()),
            ClientOperation::Service(operation) => Operation::Service(operation.into()),
            ClientOperation::Subscriptions(operation) => Operation::Subscriptions(operation.into()),
            ClientOperation::Observe(operation) => Operation::Observe(operation.into()),
            ClientOperation::Sessions(operation) => Operation::Sessions(operation.into()),
            ClientOperation::ReadFilePreview { session, target } => {
                Operation::ReadFilePreview(pb::DesktopReadFilePreview {
                    session: Some(session.into()),
                    target,
                })
            }
            ClientOperation::ReadFilePreviewImage { session, target } => {
                Operation::ReadFilePreviewImage(pb::DesktopReadFilePreviewImage {
                    session: Some(session.into()),
                    target,
                })
            }
            ClientOperation::Runtimes(operation) => Operation::Runtimes(operation.into()),
            ClientOperation::Integrations(operation) => Operation::Integrations(operation.into()),
            ClientOperation::SetClientLocale(locale) => {
                Operation::SetLocale(pb::DesktopSetLocale {
                    locale: pb::DesktopClientLocale::from(locale) as i32,
                })
            }
            ClientOperation::SetClientPresence {
                list_open,
                notifications_open,
            } => Operation::SetPresence(pb::DesktopSetPresence {
                list_open,
                notifications_open,
            }),
            ClientOperation::ReadSettings => Operation::ReadSettings(pb::DesktopReadSettings {}),
            ClientOperation::Projects(operation) => Operation::Projects(operation.into()),
            ClientOperation::Worktrees(operation) => Operation::Worktrees(operation.into()),
            ClientOperation::ReadSessionConfiguration(session) => {
                Operation::ReadSessionConfiguration(pb::DesktopReadSessionConfiguration {
                    session: Some(session.into()),
                })
            }
            ClientOperation::ReadModelOptions(provider) => {
                Operation::ReadModelOptions(pb::DesktopReadModelOptions {
                    provider: pb::Provider::from(provider) as i32,
                })
            }
            ClientOperation::ReadAccountUsage {
                provider,
                refresh,
                visible,
            } => Operation::ReadAccountUsage(pb::DesktopReadAccountUsage {
                provider: pb::Provider::from(provider) as i32,
                refresh,
                visible,
            }),
            ClientOperation::ReadHostMetrics => {
                Operation::ReadHostMetrics(pb::DesktopReadHostMetrics {})
            }
            ClientOperation::SetPermission {
                session,
                expected_revision,
                option,
            } => Operation::SetPermission(pb::DesktopSetPermission {
                session: Some(session.into()),
                expected_revision,
                option: i32::from(option),
            }),
            ClientOperation::SetModel {
                session,
                expected_revision,
                option,
            } => Operation::SetModel(pb::DesktopSetModel {
                session: Some(session.into()),
                expected_revision,
                option,
            }),
            ClientOperation::SetEffort {
                session,
                expected_revision,
                option,
            } => Operation::SetEffort(pb::DesktopSetEffort {
                session: Some(session.into()),
                expected_revision,
                option,
            }),
            ClientOperation::ReadQueue {
                session,
                cursor,
                limit,
            } => Operation::ReadQueue(pb::DesktopReadQueue {
                session: Some(session.into()),
                cursor,
                limit,
            }),
            ClientOperation::EditQueued {
                session,
                queue_id,
                expected_revision,
                text,
            } => Operation::EditQueued(pb::DesktopEditQueued {
                session: Some(session.into()),
                queue_id,
                expected_revision,
                text,
            }),
            ClientOperation::CancelQueued {
                session,
                queue_id,
                expected_revision,
            } => Operation::CancelQueued(pb::DesktopCancelQueued {
                session: Some(session.into()),
                queue_id,
                expected_revision,
            }),
            ClientOperation::SteerQueued {
                session,
                queue_id,
                expected_revision,
            } => Operation::SteerQueued(pb::DesktopSteerQueued {
                session: Some(session.into()),
                queue_id,
                expected_revision,
            }),
            ClientOperation::ResumeQueue {
                session,
                expected_revision,
            } => Operation::ResumeQueue(pb::DesktopResumeQueue {
                session: Some(session.into()),
                expected_revision,
            }),
            ClientOperation::RespondAnswers {
                session,
                pending_id,
                answers,
            } => Operation::RespondAnswers(pb::DesktopRespondAnswers {
                session: Some(session.into()),
                pending_id,
                answers: answers.into_iter().map(Into::into).collect(),
            }),
            ClientOperation::ReadToolOutput {
                session,
                tool_id,
                cursor,
                max_bytes,
            } => Operation::ReadToolOutput(pb::DesktopReadToolOutput {
                session: Some(session.into()),
                tool_id,
                cursor,
                max_bytes,
            }),
            ClientOperation::ReadPendingDetail {
                session,
                pending_id,
                cursor,
                max_bytes,
            } => Operation::ReadPendingDetail(pb::DesktopReadPendingDetail {
                session: Some(session.into()),
                pending_id,
                cursor,
                max_bytes,
            }),
            ClientOperation::ReadImage { session, image_id } => {
                Operation::ReadImage(pb::DesktopReadImage {
                    session: Some(session.into()),
                    image_id,
                })
            }
            ClientOperation::RespondChoice {
                session,
                pending_id,
                choice_id,
                review_token,
                feedback,
            } => Operation::RespondChoice(pb::DesktopRespondChoice {
                session: Some(session.into()),
                pending_id,
                choice_id,
                review_token,
                feedback,
            }),
            ClientOperation::ReadSnapshot {
                cursor,
                limit,
                source_filter,
            } => Operation::ReadSnapshot(pb::DesktopReadSnapshot {
                cursor,
                limit,
                source_filter: source_filter.to_wire(),
                history: None,
            }),
            ClientOperation::ReadHistorySnapshot {
                cursor,
                limit,
                source_filter,
                query,
            } => Operation::ReadSnapshot(pb::DesktopReadSnapshot {
                cursor,
                limit,
                source_filter: source_filter.to_wire(),
                history: Some(query.into()),
            }),
            ClientOperation::UpdateSettings {
                expected_revision,
                patch,
            } => Operation::UpdateSettings(pb::DesktopUpdateSettings {
                expected_revision,
                patch: Some(patch.into()),
            }),
            ClientOperation::SetClientView(session) => {
                Operation::SelectView(pb::DesktopSelectView {
                    session: session.map(Into::into),
                })
            }
            ClientOperation::ReadConversation {
                session,
                before,
                limit,
            } => Operation::ReadConversation(pb::DesktopReadConversation {
                session: Some(session.into()),
                before,
                limit,
            }),
            ClientOperation::SubmitInput {
                session,
                text,
                attachments,
                mode,
            } => Operation::SubmitInput(pb::DesktopSubmitInput {
                session: Some(session.into()),
                text,
                attachments,
                mode: pb::SubmitMode::from(mode) as i32,
            }),
            ClientOperation::Interrupt(session) => Operation::Interrupt(pb::DesktopInterrupt {
                session: Some(session.into()),
            }),
        };
        Self {
            id: value.id,
            epoch: value.epoch.map(|e| e.as_str().to_owned()),
            operation: Some(operation),
        }
    }
}
