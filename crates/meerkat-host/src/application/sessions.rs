//! Session, project, history and attachment operations: each runs the Host's rule for it
//! and answers with what the DTO defines.

use super::failure;
use crate::host_core::HostCore;
use crate::remote::control::{Reply, Request};
use crate::session_marks::Mark;
use meerkat_protocol::v1 as pb;
use meerkat_protocol::view::{
    self as wire, AttachmentLimits, AttachmentOperation, AttachmentUploadResult,
    ClientReplyPayload, HistoryRefreshJob, HistoryStatus, InputRecord, InputState,
    ManagementJobState, OperationAcknowledged, OperationFailure, ProjectOperation, ProjectPage,
    ResourceContext, SessionAddress, SessionMarks, SessionOpened, SubmissionDisposition,
    SubmissionReceipt,
};
use std::hash::{Hash, Hasher};

/// The history refresh a client asked for: its ID is that request's, read only by the
/// principal that asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryJob {
    pub scope: String,
    pub id: String,
}

/// What a change's receipt becomes for the client: the session it opened, the input it
/// took, or the revision it left.
pub(crate) enum Receipt {
    Opened,
    Input(SessionAddress),
    Plain,
}

pub(super) fn host_provider(provider: wire::Provider) -> crate::runtime::Provider {
    match provider {
        wire::Provider::Claude => crate::runtime::Provider::Claude,
        wire::Provider::Antigravity => crate::runtime::Provider::Antigravity,
        wire::Provider::Codex => crate::runtime::Provider::Codex,
    }
}

fn operation_failure(code: &str, message: &str) -> OperationFailure {
    OperationFailure {
        code: code.into(),
        message: message.into(),
    }
}

pub(super) fn fingerprint(value: impl Hash) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    value.hash(&mut hasher);
    // Zero is what a client that never read sends.
    hasher.finish().max(1)
}

/// Hashes the exact bytes `format!("{value:?}")` would produce, without allocating
/// that String. The trailing marker is the same one `str::hash` writes, so existing
/// revision and cursor values stay unchanged.
pub(super) fn debug_hash<T: std::fmt::Debug>(value: T) -> impl Hash {
    struct DebugHash<T>(T);
    impl<T: std::fmt::Debug> Hash for DebugHash<T> {
        fn hash<H: Hasher>(&self, state: &mut H) {
            struct Writer<'a, H>(&'a mut H);
            impl<H: Hasher> std::fmt::Write for Writer<'_, H> {
                fn write_str(&mut self, text: &str) -> std::fmt::Result {
                    self.0.write(text.as_bytes());
                    Ok(())
                }
            }
            std::fmt::write(&mut Writer(state), format_args!("{:?}", self.0))
                .expect("hash writer is infallible");
            state.write_u8(0xff);
        }
    }
    DebugHash(value)
}

/// A fingerprint of everything `value` shows, as its `Debug` form writes it, hashed as it is
/// written rather than built as one string first.
pub(super) fn shown_fingerprint(value: &impl std::fmt::Debug) -> u64 {
    struct Hashing(std::hash::DefaultHasher);
    impl std::fmt::Write for Hashing {
        fn write_str(&mut self, text: &str) -> std::fmt::Result {
            self.0.write(text.as_bytes());
            Ok(())
        }
    }
    let mut hashing = Hashing(std::hash::DefaultHasher::new());
    let _ = std::fmt::write(&mut hashing, format_args!("{value:?}"));
    hashing.0.finish().max(1)
}

impl HostCore {
    /// The marks' key for a protocol address: the native session it names.
    pub(super) fn marks_key(&self, session: &SessionAddress) -> Option<crate::session_marks::Key> {
        let provider = host_provider(session.provider);
        match self.conversation_index(session) {
            Some(index) => self.agent_chat.sessions[index]
                .native_id
                .clone()
                .map(|id| (provider, id)),
            None => Some((provider, session.session_id.clone())),
        }
        .filter(|key| !crate::session_marks::placeholder(key))
    }

    pub(super) fn session_marks(
        &self,
        session: SessionAddress,
        key: &crate::session_marks::Key,
    ) -> SessionMarks {
        let archived = self.marks.archived.contains(key);
        let unread = self.marks.unread.contains(key);
        SessionMarks {
            context: ResourceContext {
                identity: self.identity(),
                session,
            },
            revision: fingerprint((archived, unread)),
            archived,
            unread,
            error: self
                .marks_error
                .as_deref()
                .map(|m| operation_failure("marks_unsaved", m)),
        }
    }

    pub(crate) fn read_marks(&self, session: SessionAddress) -> ClientReplyPayload {
        match self.marks_key(&session) {
            Some(key) => ClientReplyPayload::Marks(Box::new(self.session_marks(session, &key))),
            None => failure("not_found", "This session has no marks yet"),
        }
    }

    /// Archives, unarchives or marks a session read or unread.
    pub(crate) fn set_marks(
        &mut self,
        session: SessionAddress,
        expected_revision: u64,
        archived: Option<bool>,
        unread: Option<bool>,
    ) -> ClientReplyPayload {
        let Some(key) = self.marks_key(&session) else {
            return failure("not_found", "This session has no marks yet");
        };
        if self.session_marks(session.clone(), &key).revision != expected_revision {
            return failure(
                "revision_conflict",
                "The marks changed since they were read",
            );
        }
        if let Some(archived) = archived {
            self.change_marks(key.clone(), Mark::Archived, archived);
            self.after_change(true);
        }
        if let Some(unread) = unread {
            if unread {
                self.mark_unread(key.clone());
            } else {
                self.mark_read(key.clone());
            }
            self.after_change(true);
        }
        ClientReplyPayload::Marks(Box::new(self.session_marks(session, &key)))
    }

    pub(super) fn projects_revision(&self) -> u64 {
        fingerprint(self.projects.as_ref())
    }

    fn project_page(&self, cursor: Option<String>, limit: u32) -> ClientReplyPayload {
        let revision = self.projects_revision();
        let offset = match super::projection::page_offset(cursor.as_deref(), "p", revision) {
            Ok(offset) => offset,
            Err(reply) => return reply,
        };
        let all = self.desktop_projects();
        let end = all.len().min(offset.saturating_add(limit as usize));
        let projects = all.get(offset..end).unwrap_or_default().to_vec();
        ClientReplyPayload::Projects(Box::new(ProjectPage {
            identity: self.identity(),
            revision,
            next_cursor: (end < all.len() && !projects.is_empty())
                .then(|| super::projection::page_cursor("p", revision, end)),
            projects,
            error: self
                .projects_error
                .as_deref()
                .map(|m| operation_failure("projects_unsaved", m)),
        }))
    }

    /// The project list: read by controllers, changed by the owner against the revision read.
    pub(crate) fn project_operation(
        &mut self,
        scope: &str,
        id: String,
        operation: ProjectOperation,
    ) -> ClientReplyPayload {
        use crate::projects::Refusal;
        let stale = || {
            failure(
                "revision_conflict",
                "The projects changed since they were read",
            )
        };
        match operation {
            ProjectOperation::Workspace(_) => {
                unreachable!("workspace requests are deferred before dispatch")
            }
            ProjectOperation::Read { cursor, limit } => self.project_page(cursor, limit),
            ProjectOperation::Add {
                path,
                name,
                expected_revision,
            } => {
                if expected_revision != self.projects_revision() {
                    return stale();
                }
                // Refused to this client alone: the desktop's notice is the desktop's.
                if let Some(refusal) = self.project_refusal(&path) {
                    let code = match refusal {
                        Refusal::Empty => "project_empty",
                        Refusal::Home => "project_home",
                        Refusal::Root => "project_root",
                        Refusal::Projectless => "project_projectless",
                        Refusal::Worktree => "project_worktree",
                    };
                    return failure(code, "This folder cannot be a project");
                }
                self.change_projects(true, |list| list.add_named(&path, name));
                self.remote_catalog_revision = self.remote_catalog_revision.wrapping_add(1);
                self.project_page(None, wire::MAX_DESKTOP_PAGE_ITEMS)
            }
            ProjectOperation::Remove {
                project_id,
                expected_revision,
            } => {
                if expected_revision != self.projects_revision() {
                    return stale();
                }
                if !self.projects.contains(&project_id) {
                    return failure("not_found", "No such project");
                }
                // Only the record goes; the folder stays.
                self.change_projects(true, |list| list.remove(&project_id));
                self.remote_catalog_revision = self.remote_catalog_revision.wrapping_add(1);
                self.project_page(None, wire::MAX_DESKTOP_PAGE_ITEMS)
            }
            ProjectOperation::Import {
                sources,
                expected_revision,
            } => self.import_projects(scope, id, sources, expected_revision),
            ProjectOperation::ReadImport { job_id } => self.read_import(scope, &job_id),
        }
    }

    /// The history status's revision: a fingerprint of what it shows.
    pub(super) fn history_revision(&self) -> u64 {
        fingerprint((
            self.agent_history.first_loading(),
            self.agent_history.refreshing(),
            self.agent_history.truncated(),
            &self.agent_history.list_error,
            &self.marks_error,
        ))
    }

    pub(crate) fn history_status(&self) -> ClientReplyPayload {
        ClientReplyPayload::History(Box::new(HistoryStatus {
            identity: self.identity(),
            revision: self.history_revision(),
            first_loading: self.agent_history.first_loading(),
            refreshing: self.agent_history.refreshing(),
            truncated: self.agent_history.truncated(),
            error: self
                .agent_history
                .list_error
                .as_deref()
                .map(|m| operation_failure("history_unreadable", m)),
            marks_error: self
                .marks_error
                .as_deref()
                .map(|m| operation_failure("marks_unsaved", m)),
        }))
    }

    /// Lists both Agents' history again; other clients'
    /// caches are not cleared, they read the new listing when told it changed.
    pub(crate) fn refresh_history(&mut self, scope: String, id: String) -> ClientReplyPayload {
        self.agent_history.refresh();
        self.after_change(true);
        self.history_job = Some(HistoryJob {
            scope,
            id: id.clone(),
        });
        self.history_job_reply(id)
    }

    pub(crate) fn read_history_job(&self, scope: &str, id: String) -> ClientReplyPayload {
        match &self.history_job {
            Some(job) if job.scope == scope && job.id == id => self.history_job_reply(id),
            _ => failure("not_found", "No such history refresh"),
        }
    }

    fn history_job_reply(&self, id: String) -> ClientReplyPayload {
        let error = self
            .agent_history
            .list_error
            .as_deref()
            .map(|m| operation_failure("history_unreadable", m));
        let state = if self.agent_history.refreshing() {
            ManagementJobState::Running
        } else if error.is_some() {
            ManagementJobState::Failed
        } else {
            ManagementJobState::Succeeded
        };
        ClientReplyPayload::HistoryJob(Box::new(HistoryRefreshJob {
            identity: self.identity(),
            id,
            revision: self.remote_catalog_revision,
            error: (state == ManagementJobState::Failed)
                .then_some(error)
                .flatten(),
            state,
        }))
    }

    /// Photos staged for a message, under the phone's rules: only the principal that
    /// uploaded one references or deletes it.
    pub(crate) fn attachment_operation(
        &mut self,
        scope: &str,
        operation: AttachmentOperation,
    ) -> ClientReplyPayload {
        use pb::attachment_request::Kind;
        let kind = match operation {
            AttachmentOperation::ReadCapabilities => {
                return match AttachmentLimits::try_from(crate::remote::attachments::capabilities())
                {
                    Ok(limits) => ClientReplyPayload::AttachmentCapabilities(Box::new(limits)),
                    Err(error) => failure("internal", &error.to_string()),
                };
            }
            AttachmentOperation::Begin {
                upload_id,
                media_type,
                bytes,
                sha256,
            } => {
                return match self.remote_attachments.begin(
                    scope,
                    &upload_id,
                    &media_type,
                    bytes as usize,
                    &sha256,
                ) {
                    Ok(put) => {
                        ClientReplyPayload::AttachmentUpload(Box::new(AttachmentUploadResult {
                            attachment_id: put.attachment_id,
                            next_offset: put.next_offset,
                            photo: put
                                .attachment
                                .and_then(|p| wire::UploadedPhoto::try_from(p).ok()),
                        }))
                    }
                    Err(code) => failure(code, code),
                };
            }
            AttachmentOperation::Put {
                upload_id,
                media_type,
                bytes,
                sha256,
                offset,
                chunk,
            } => Kind::Put(pb::attachment_request::Put {
                upload_id,
                media_type,
                bytes,
                sha256,
                offset,
                chunk,
            }),
            AttachmentOperation::Delete { attachment_id } => {
                Kind::Delete(pb::attachment_request::Delete { attachment_id })
            }
        };
        let epoch = self.remote_control_epoch.clone();
        let Some(request) = crate::remote::attachments::Request::from_pb(Some(kind)) else {
            return failure("invalid_input", "This attachment request is incomplete");
        };
        match self.control(scope, Request::Attachment { epoch, request }) {
            Reply::Control(pb::ControlReply {
                kind:
                    Some(pb::control_reply::Kind::Attachment(pb::AttachmentResult {
                        kind: Some(pb::attachment_result::Kind::Put(put)),
                    })),
            }) => {
                let photo = match put
                    .attachment
                    .map(wire::UploadedPhoto::try_from)
                    .transpose()
                {
                    Ok(photo) => photo,
                    Err(error) => return failure("internal", &error.to_string()),
                };
                ClientReplyPayload::AttachmentUpload(Box::new(AttachmentUploadResult {
                    attachment_id: put.attachment_id,
                    next_offset: put.next_offset,
                    photo,
                }))
            }
            reply => super::operations::reply_payload(reply),
        }
    }

    /// Registers what a connection wants to hear changed; it goes with the connection.
    /// Delivering the invalidations is the transport's (each connection's own send queue).
    pub(crate) fn subscription_operation(
        &mut self,
        connection: super::ConnectionId,
        operation: wire::SubscriptionOperation,
    ) -> ClientReplyPayload {
        use wire::SubscriptionOperation as S;
        let revision = self.remote_catalog_revision;
        let identity = self.identity();
        let Some(client) = self.clients.get_mut(connection) else {
            return failure("connection_closed", "This connection is closed");
        };
        match operation {
            S::Subscribe {
                subscription_id,
                resources,
                after: _,
                source_filter,
            } => {
                if !client.subscriptions.contains_key(&subscription_id)
                    && client.subscriptions.len() >= wire::MAX_SUBSCRIPTIONS_PER_CONNECTION
                {
                    return failure("subscription_limit", "Too many subscriptions");
                }
                client
                    .subscriptions
                    .insert(subscription_id.clone(), resources.clone());
                // Deltas start from here, contiguous per subscription (see `publication`).
                let revision = self.publication_subscribed(
                    connection,
                    &subscription_id,
                    &resources,
                    source_filter,
                );
                ClientReplyPayload::Subscription(Box::new(wire::SubscriptionReady {
                    identity,
                    subscription_id,
                    revision,
                }))
            }
            S::Unsubscribe { subscription_id } => {
                match client.subscriptions.remove(&subscription_id) {
                    Some(_) => acknowledged(revision),
                    None => failure("not_found", "No such subscription"),
                }
            }
        }
    }

    fn runtime_probes(&self) -> Vec<wire::RuntimeProbe> {
        [
            (wire::Provider::Claude, &self.runtime_results[1]),
            (wire::Provider::Codex, &self.runtime_results[0]),
            (wire::Provider::Antigravity, &self.runtime_results[2]),
        ]
        .into_iter()
        .map(|(provider, result)| wire::RuntimeProbe {
            provider,
            busy: self.runtime_busy || self.runtime_requested,
            result: result.as_ref().map(|result| match result {
                Ok(found) => Ok(wire::ResolvedRuntime {
                    executable: found.executable.to_string_lossy().into_owned(),
                    source: match found.source {
                        crate::runtime::RuntimeSource::Custom => wire::RuntimeSource::Custom,
                        crate::runtime::RuntimeSource::Cached => wire::RuntimeSource::Cached,
                        crate::runtime::RuntimeSource::Path => wire::RuntimeSource::Path,
                        crate::runtime::RuntimeSource::Installed => wire::RuntimeSource::Installed,
                        crate::runtime::RuntimeSource::Desktop => wire::RuntimeSource::Desktop,
                    },
                    version: found.version.clone(),
                }),
                Err(message) => Err(operation_failure("runtime_not_found", message)),
            }),
        })
        .collect()
    }

    fn host_tool_probes(&self) -> Vec<wire::HostToolProbe> {
        use crate::runtime::host_tools::{HostTool, HostToolAuth};
        let busy = self.runtime_busy || self.runtime_requested;
        HostTool::ALL
            .into_iter()
            .map(|tool| {
                let wire_tool = match tool {
                    HostTool::Git => wire::HostTool::Git,
                    HostTool::Gh => wire::HostTool::Gh,
                    HostTool::Ssh => wire::HostTool::Ssh,
                };
                wire::HostToolProbe {
                    tool: wire_tool,
                    busy,
                    result: self.host_tool_results[tool.index()].as_ref().map(
                        |result| match result {
                            Ok(found) => {
                                let (auth, account, note) = match &found.auth {
                                    HostToolAuth::NotApplicable => (
                                        wire::HostToolAuthState::NotApplicable,
                                        String::new(),
                                        String::new(),
                                    ),
                                    HostToolAuth::Authenticated { account } => (
                                        wire::HostToolAuthState::Authenticated,
                                        account.clone(),
                                        String::new(),
                                    ),
                                    HostToolAuth::Unauthenticated { note } => (
                                        wire::HostToolAuthState::Unauthenticated,
                                        String::new(),
                                        note.clone(),
                                    ),
                                };
                                Ok(wire::ResolvedHostTool {
                                    executable: found.executable.to_string_lossy().into_owned(),
                                    version: found.version.clone(),
                                    auth,
                                    account,
                                    note,
                                })
                            }
                            Err(error) => Err(operation_failure(error.code, &error.message)),
                        },
                    ),
                }
            })
            .collect()
    }

    pub(super) fn runtime_revision(&self) -> u64 {
        fingerprint((
            self.runtime_generation,
            self.runtime_busy,
            debug_hash(&self.runtime_results),
            debug_hash(&self.host_tool_results),
        ))
    }

    /// The Agents' runtimes as the Host finds them, in its own environment.
    pub(crate) fn runtime_operation(
        &mut self,
        scope: String,
        id: String,
        operation: wire::RuntimeOperation,
    ) -> ClientReplyPayload {
        use crate::host_core::LoginEnvStatus;
        match operation {
            wire::RuntimeOperation::Read => {
                let (login_env, login_env_error) = match &self.login_env {
                    LoginEnvStatus::Pending => (wire::LoginEnvironmentState::Pending, None),
                    LoginEnvStatus::Ready => (wire::LoginEnvironmentState::Ready, None),
                    LoginEnvStatus::Fallback(message) => (
                        wire::LoginEnvironmentState::Fallback,
                        Some(operation_failure("login_env_fallback", message)),
                    ),
                };
                ClientReplyPayload::Runtimes(Box::new(wire::RuntimeSnapshot {
                    identity: self.identity(),
                    revision: self.runtime_revision(),
                    login_env,
                    login_env_error,
                    probes: self.runtime_probes(),
                    host_tools: self.host_tool_probes(),
                }))
            }
            wire::RuntimeOperation::Detect => {
                // One detection at a time: a request meanwhile joins the one running.
                self.detect_runtimes();
                self.after_change(false);
                self.runtime_job = Some(HistoryJob {
                    scope,
                    id: id.clone(),
                });
                self.runtime_job_reply(id)
            }
            wire::RuntimeOperation::ReadJob { job_id } => match &self.runtime_job {
                Some(job) if job.scope == scope && job.id == job_id => {
                    self.runtime_job_reply(job_id)
                }
                _ => failure("not_found", "No such runtime detection"),
            },
        }
    }

    fn runtime_job_reply(&self, id: String) -> ClientReplyPayload {
        let outcomes = self.runtime_probes();
        let state = if self.runtime_busy || self.runtime_requested {
            ManagementJobState::Running
        } else if outcomes.iter().all(|p| matches!(p.result, Some(Ok(_)))) {
            ManagementJobState::Succeeded
        } else {
            ManagementJobState::Failed
        };
        ClientReplyPayload::RuntimeJob(Box::new(wire::RuntimeDetectionJob {
            identity: self.identity(),
            id,
            revision: self.runtime_revision(),
            error: (state == ManagementJobState::Failed).then(|| {
                operation_failure("runtime_not_found", "An Agent's runtime was not found")
            }),
            state,
            outcomes,
        }))
    }

    /// The typed answer to a change the phone's rules carried out.
    pub(crate) fn receipt_payload(&self, receipt: Receipt, reply: Reply) -> ClientReplyPayload {
        let Reply::Control(pb::ControlReply {
            kind: Some(pb::control_reply::Kind::Receipt(done)),
        }) = &reply
        else {
            return super::operations::reply_payload(reply);
        };
        let queued = done.result == pb::ReceiptResult::Queued as i32;
        let session = done
            .snapshot
            .as_ref()
            .and_then(|s| s.session.as_ref())
            .and_then(|s| {
                let provider = wire::Provider::try_from(s.provider).ok()?;
                SessionAddress::new(provider, s.session_id.clone()).ok()
            })
            // The phone names a bound session by its native ID; clients keep the Host's.
            .map(|session| match self.conversation_index(&session) {
                Some(index) => SessionAddress {
                    session_id: self.service_session_id(index),
                    ..session
                },
                None => session,
            });
        match receipt {
            Receipt::Opened => match session {
                Some(session) => ClientReplyPayload::SessionOpened(Box::new(SessionOpened {
                    identity: self.identity(),
                    session,
                    revision: done.revision,
                    input: done.message_id.clone().map(|input_id| SubmissionReceipt {
                        input_id,
                        disposition: if queued {
                            SubmissionDisposition::Queued
                        } else {
                            SubmissionDisposition::Accepted
                        },
                        queue_id: done.queue_id.clone(),
                    }),
                })),
                None => acknowledged(done.revision),
            },
            Receipt::Input(asked) => match done.message_id.clone() {
                Some(id) => ClientReplyPayload::Input(Box::new(InputRecord {
                    context: ResourceContext {
                        identity: self.identity(),
                        session: session.unwrap_or(asked),
                    },
                    id,
                    revision: done.revision,
                    status: if queued {
                        InputState::Queued
                    } else {
                        InputState::Accepted
                    },
                    queue_id: done.queue_id.clone(),
                    native_turn_id: None,
                    error: None,
                })),
                None => acknowledged(done.revision),
            },
            Receipt::Plain => acknowledged(done.revision),
        }
    }
}

fn acknowledged(revision: u64) -> ClientReplyPayload {
    ClientReplyPayload::Acknowledged(Box::new(OperationAcknowledged {
        revision: Some(revision),
    }))
}
